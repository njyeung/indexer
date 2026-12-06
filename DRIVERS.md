# Writing a driver

A driver is a separate program that the indexer runs on files to produce information about them, such as thumbnails or text. It can be written in any language. The indexer runs it as a child process, and the driver writes its results into the indexer's SQLite database itself.

The indexer and a driver talk only through three things:

- the command-line arguments,
- the exit status, and
- the database.

There is no other channel between them.

The [thumbnail driver](src/drivers/thumbnail/main.cpp) is a complete example. The [keywords driver](src/drivers/keywords/keywords.py) is one in Python, run with uv. The [media_info driver](src/drivers/media_info/src/main.rs) is one in Rust, built with cargo through CMake. [testdriver](testdriver) is a minimal shell driver that's handy for testing the scheduler.

## Loading

The indexer loads only the drivers listed under `drivers` in its config, in the order given. Each entry is a file name in `drivers_dir`:

```yaml
drivers_dir: /usr/local/lib/indexer/drivers
drivers: [thumbnail, keywords]
```

Other files in `drivers_dir`, such as a lock file or a driver you've switched off, are never run. The config is rejected at startup if an entry isn't a regular, executable file in `drivers_dir`, contains a `/`, starts with `.`, or is listed twice. Use `drivers: []` to run none.

For each listed driver, it runs `describe` and then `init`. A driver that fails either step is logged and skipped, and the indexer runs without it. A driver whose `name` is already taken by an earlier one is skipped too.

The config refers to drivers by file name, but the indexer identifies them by the `name` that `describe` prints. Jobs of a driver you remove from the list are kept and continue once you add it back.

## Commands

### `<driver> describe`

Print YAML to stdout and exit 0. The output has exactly these keys:

```yaml
name: thumbnail
version: 1
mime: ["image/jpeg", "image/png", "video/*"]
```

| Key | Rules |
|---|---|
| `name` | Must match `[a-z][a-z0-9_]*`. It's the driver's identity in the `jobs` table, so don't change it. |
| `version` | An integer of at least 1. It's recorded on each job. Raising it does **not** reprocess content that's already been done. |
| `mime` | A non-empty list of patterns: `type/subtype`, `type/*` or `*/*`. Matching is case-sensitive, against the MIME type libmagic reports. Quote any pattern that starts with `*`, because an unquoted `*` starts a YAML alias. |

The limits are 10 seconds and 64 KiB of output. Unknown keys are an error.

List only types you can actually handle. A job that fails is retried, so a pattern that's too broad wastes runs.

### `<driver> init <db>`

Create or migrate your tables, then exit 0. `<db>` is the absolute path of the database. This runs at every indexer start, so it must be safe to repeat; use `CREATE TABLE IF NOT EXISTS` and check before migrating. The time limit is 60 seconds.

### `<driver> run <db> <content_id> <path>`

Process one piece of content and store the result.

- `<content_id>` is the row in `content` to process.
- `<path>` is an absolute path to a file that currently holds that content.
- **Exit 0** means done.
- **Any other exit** means failure.

## How runs happen

**Jobs**
- The indexer stores one job per piece of content and driver.
- A job is created when content with new bytes appears and its MIME type matches one of your patterns.
- Renaming or copying a file doesn't create a job, because its bytes haven't changed.
- Editing a file creates new content, and so a new job.

**Concurrency**
- At most 4 runs happen at once, across all drivers.
- Your driver may run on several pieces of content at the same time.

**Process environment**
- stdin is `/dev/null`.
- stdout and stderr are captured together. On failure, their last 2 KiB are stored in `jobs.error`, so make the final line of output say what went wrong.
- The environment and working directory are inherited from the indexer. Under systemd the working directory is `/`, so use absolute paths.
- Each run is in its own process group, so killing it also kills any helper processes it started.

**Results**

| Outcome | What happens to the job |
|---|---|
| Exit 0 | `done` |
| Non-zero exit or signal | Retried straight away, up to 3 attempts in total, then marked `failed` |
| Still running after 10 minutes | The process group is killed with SIGKILL, and it counts as a failed attempt |
| The input file changed during the run | Back to `pending`, and run again on the current file (no attempt counted) |
| The content was deleted during the run | Result ignored, because the job is gone along with the content |
| The indexer is stopping | SIGTERM, then SIGKILL after 2 seconds. The job goes back to `pending` and runs again next start. |

As a result, **`run` must be safe to repeat** for the same content: write with an upsert, not a plain insert. It must also cope with being killed at any point, which a single database transaction handles for you.

## Database rules

The database is shared by the indexer and every driver, so a driver has to follow these rules:

1. **Only write to your own tables.**
   - Name them after your driver: `thumbnail`, `thumbnail_frames`, and so on.
   - You may read `content` (`content_id`, `hash`, `size`, `mime`) and `files` (`path`, relative to the watched directory).
   - Never write to `content`, `files` or `jobs`.
2. **Key your rows on content, and let deletion cascade:**
   ```sql
   content_id INTEGER PRIMARY KEY REFERENCES content(content_id) ON DELETE CASCADE
   ```
   When the last file holding some content is deleted, the indexer deletes the `content` row, and your rows go with it. Content ids are never reused.
3. **Run `PRAGMA foreign_keys = ON`** on your connection. With it, a write for content that was deleted mid-run fails instead of leaving an orphaned row.
4. **Open the existing database, and never create one.** Use `SQLITE_OPEN_READWRITE` without `SQLITE_OPEN_CREATE`, or `?mode=rw` in a URI. That way a wrong path is an error, not a new empty file.
5. **Use a busy timeout of 30 seconds or more.** The indexer holds the write lock while it hashes a batch of new files, and a lock error counts as a failed attempt.
6. **Keep writes short, and don't turn a read into a write.**
   - Do the slow work first, then write in one short transaction.
   - Finish any SELECT (reset or finalize it) before writing. A write in a transaction that's still holding an old read fails with "database is locked" immediately, without waiting out the busy timeout.
   - For a write that takes several statements, use `BEGIN IMMEDIATE`.
7. **Leave the connection settings alone.** The indexer has already put the database in WAL mode.
8. **SQLite 3.37 or newer** is needed, because the indexer's tables are `STRICT`. Using `STRICT` for your own tables too is recommended.

## The input file

- **Read only.** Never modify, move or delete the file.
- **It may change or vanish while you run.** The indexer notices and handles it, as described under Results. Just fail cleanly if a read fails.
- **The path is untrusted.** Anyone who can write to the watched directory chooses the file name, and it may contain spaces, quotes, newlines, a leading `-`, or `[...]`, which some tools read as options. So:
  - Never build a shell command from the path.
  - Open the file yourself, or pass it to tools in a way they won't reinterpret, such as on stdin.
- **The contents are untrusted too.** Decoders for images, video and documents get attacked through crafted files, so keep the parsing libraries a driver uses up to date.

## Skeleton

```sh
#!/bin/sh
set -eu
case "${1:-}" in
describe)
    printf 'name: example\nversion: 1\nmime: ["text/plain"]\n' ;;
init)
    sqlite3 "$2" 'CREATE TABLE IF NOT EXISTS example (
        content_id INTEGER PRIMARY KEY REFERENCES content(content_id) ON DELETE CASCADE,
        lines INTEGER NOT NULL) STRICT' ;;
run)
    n=$(wc -l < "$4")
    sqlite3 -cmd '.timeout 30000' "$2" "PRAGMA foreign_keys = ON;
        INSERT INTO example VALUES ($3, $n)
        ON CONFLICT (content_id) DO UPDATE SET lines = excluded.lines" ;;
*)
    echo "usage: $0 describe | init <db> | run <db> <content_id> <path>" >&2; exit 2 ;;
esac
```

This skeleton depends on the `sqlite3` command-line tool being installed. It is safe to put `$3` and `$n` straight into the SQL because both are always integers. Never do that with the path or any other text.
