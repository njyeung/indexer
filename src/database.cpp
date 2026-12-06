#include "database.hpp"

#include <format>
#include <optional>
#include <string>
#include <unordered_set>
#include <utility>

namespace indexer {

namespace {

// Drivers write to the same file from their own processes, so waiting on their write locks is
// normal. Five seconds is far longer than any single write transaction should take.
constexpr int kBusyTimeoutMs = 5000;

constexpr const char* kSchema = R"sql(
CREATE TABLE IF NOT EXISTS content (
    -- AUTOINCREMENT: ids are never reused, so a driver row left behind for deleted content
    -- can't attach itself to new content.
    content_id  INTEGER PRIMARY KEY AUTOINCREMENT,
    hash        BLOB    NOT NULL UNIQUE CHECK (length(hash) = 32),  -- BLAKE3
    size        INTEGER NOT NULL,
    mime        TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS files (
    path        TEXT    PRIMARY KEY,  -- relative to watch_dir
    content_id  INTEGER REFERENCES content(content_id) ON DELETE SET NULL,  -- NULL until hashed
    dev         INTEGER NOT NULL,
    ino         INTEGER NOT NULL,
    size        INTEGER NOT NULL,
    mtime_ns    INTEGER NOT NULL
) STRICT;

CREATE INDEX IF NOT EXISTS files_content ON files(content_id);

CREATE TABLE IF NOT EXISTS jobs (
    content_id  INTEGER NOT NULL REFERENCES content(content_id) ON DELETE CASCADE,
    driver      TEXT    NOT NULL,
    version     INTEGER NOT NULL,
    status      TEXT    NOT NULL DEFAULT 'pending'
                CHECK (status IN ('pending', 'running', 'done', 'failed')),
    attempts    INTEGER NOT NULL DEFAULT 0,
    error       TEXT,
    updated_at  INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (content_id, driver)
) STRICT;

CREATE INDEX IF NOT EXISTS jobs_status ON jobs(status);
)sql";

// Matches ?1 itself and everything under it. '0' is the character after '/', so the range
// covers exactly the paths that start with "?1/" and can use the primary key index.
constexpr const char* kUnderPath = "(path = ?1 OR (path >= ?1 || '/' AND path < ?1 || '0'))";

SQLite::Database open(const std::filesystem::path& path) {
    SQLite::Database db(path.string(), SQLite::OPEN_READWRITE | SQLite::OPEN_CREATE,
                        kBusyTimeoutMs);
    // WAL lets the frontend and drivers read while someone writes. The mode is stored in the
    // file, but asking every time is harmless and catches filesystems that can't do it.
    const std::string mode = db.execAndGet("PRAGMA journal_mode = WAL").getString();
    if (mode != "wal") {
        throw SQLite::Exception(std::format("could not enable WAL (journal_mode is '{}')", mode));
    }
    // NORMAL is durable across process crashes in WAL mode; only a power loss can drop the
    // last few commits.
    db.exec("PRAGMA synchronous = NORMAL");
    // Off by default and per connection; needed for ON DELETE actions.
    db.exec("PRAGMA foreign_keys = ON");

    SQLite::Transaction tx(db);
    db.exec(kSchema);
    tx.commit();
    return db;
}

// Run a cached write statement once and leave it ready for reuse.
void run(SQLite::Statement& stmt) {
    stmt.exec();
    stmt.reset();
}

} // namespace

Database::Database(const std::filesystem::path& path, std::filesystem::path watch_dir)
    : watch_dir_(std::move(watch_dir)), db_(open(path)),
      select_file_(db_, "SELECT content_id, dev, ino, size, mtime_ns FROM files WHERE path = ?1"),
      upsert_file_(db_, R"sql(
          INSERT INTO files (path, content_id, dev, ino, size, mtime_ns)
          VALUES (?1, ?2, ?3, ?4, ?5, ?6)
          ON CONFLICT (path) DO UPDATE SET
              content_id = excluded.content_id,
              dev = excluded.dev, ino = excluded.ino,
              size = excluded.size, mtime_ns = excluded.mtime_ns)sql"),
      find_content_(db_, "SELECT content_id FROM content WHERE hash = ?1"),
      insert_content_(db_, "INSERT INTO content (hash, size, mime) VALUES (?1, ?2, ?3) "
                           "RETURNING content_id"),
      files_for_content_(db_, "SELECT path, dev, ino, size, mtime_ns FROM files "
                              "WHERE content_id = ?1 ORDER BY path"),
      release_content_(db_, R"sql(
          DELETE FROM content WHERE content_id = ?1
          AND NOT EXISTS (SELECT 1 FROM files WHERE content_id = ?1))sql"),
      remove_path_(db_, std::format("DELETE FROM files WHERE {} RETURNING content_id", kUnderPath)),
      move_path_(db_, std::format("UPDATE files SET path = ?2 || substr(path, length(?1) + 1) "
                                  "WHERE {}",
                                  kUnderPath)),
      list_subtree_(db_, std::format("SELECT path FROM files WHERE {}", kUnderPath)),
      list_all_(db_, "SELECT path FROM files"),
      remove_file_(db_, "DELETE FROM files WHERE path = ?1 RETURNING content_id") {}

void Database::upsert_file(const FileRecord& file) {
    std::optional<std::int64_t> old_content;
    bool unchanged = false;
    select_file_.bind(1, file.path);
    if (select_file_.executeStep()) {
        if (!select_file_.isColumnNull(0)) {
            old_content = select_file_.getColumn(0).getInt64();
        }
        unchanged = select_file_.getColumn(1).getInt64() == file.dev &&
                    select_file_.getColumn(2).getInt64() == file.ino &&
                    select_file_.getColumn(3).getInt64() == file.size &&
                    select_file_.getColumn(4).getInt64() == file.mtime_ns;
    }
    select_file_.reset();
    if (unchanged && old_content) {
        return; // already hashed, and nothing suggests it changed
    }

    // If the probe fails the row is still recorded, unhashed; the next write event retries.
    std::optional<std::int64_t> new_content;
    if (const auto info = probe_.probe(watch_dir_ / file.path, file)) {
        new_content = intern_content(*info, file.size);
    }

    upsert_file_.bind(1, file.path);
    if (new_content) {
        upsert_file_.bind(2, *new_content);
    } else {
        upsert_file_.bind(2); // NULL
    }
    upsert_file_.bind(3, file.dev);
    upsert_file_.bind(4, file.ino);
    upsert_file_.bind(5, file.size);
    upsert_file_.bind(6, file.mtime_ns);
    run(upsert_file_);

    if (old_content && old_content != new_content) {
        release_content(*old_content);
    }
}

std::int64_t Database::intern_content(const ContentInfo& info, std::int64_t size) {
    find_content_.bind(1, info.hash.data(), static_cast<int>(info.hash.size()));
    const bool found = find_content_.executeStep();
    const std::int64_t existing = found ? find_content_.getColumn(0).getInt64() : 0;
    find_content_.reset();
    if (found) {
        return existing;
    }

    insert_content_.bind(1, info.hash.data(), static_cast<int>(info.hash.size()));
    insert_content_.bind(2, size);
    if (info.mime.empty()) {
        insert_content_.bind(3); // NULL
    } else {
        insert_content_.bind(3, info.mime);
    }
    insert_content_.executeStep();
    const std::int64_t id = insert_content_.getColumn(0).getInt64();
    insert_content_.reset();
    new_content_.push_back({.content_id = id, .mime = info.mime});
    return id;
}

std::vector<NewContent> Database::take_new_content() {
    return std::exchange(new_content_, {});
}

std::vector<FileRecord> Database::files_for_content(std::int64_t content_id) {
    std::vector<FileRecord> files;
    files_for_content_.bind(1, content_id);
    while (files_for_content_.executeStep()) {
        files.push_back({
            .path = files_for_content_.getColumn(0).getString(),
            .dev = files_for_content_.getColumn(1).getInt64(),
            .ino = files_for_content_.getColumn(2).getInt64(),
            .size = files_for_content_.getColumn(3).getInt64(),
            .mtime_ns = files_for_content_.getColumn(4).getInt64(),
        });
    }
    files_for_content_.reset();
    return files;
}

void Database::release_content(std::int64_t id) {
    release_content_.bind(1, id);
    run(release_content_);
}

void Database::delete_and_release(SQLite::Statement& stmt) {
    // Collect first: release_content queries `files`, so the delete must be finished.
    std::unordered_set<std::int64_t> unlinked;
    while (stmt.executeStep()) {
        if (!stmt.isColumnNull(0)) {
            unlinked.insert(stmt.getColumn(0).getInt64());
        }
    }
    stmt.reset();
    for (const std::int64_t id : unlinked) {
        release_content(id);
    }
}

void Database::remove_path(std::string_view path) {
    remove_path_.bind(1, std::string(path));
    delete_and_release(remove_path_);
}

void Database::move_path(std::string_view from, std::string_view to) {
    // A rename replaces whatever was at the destination (a file, or an empty directory).
    remove_path(to);
    move_path_.bind(1, std::string(from));
    move_path_.bind(2, std::string(to));
    run(move_path_);
}

void Database::replace_subtree(std::string_view dir, const std::vector<FileRecord>& files) {
    SQLite::Statement& list = dir.empty() ? list_all_ : list_subtree_;
    if (!dir.empty()) {
        list.bind(1, std::string(dir));
    }
    std::unordered_set<std::string> stale;
    while (list.executeStep()) {
        stale.insert(list.getColumn(0).getString());
    }
    list.reset();

    for (const FileRecord& file : files) {
        upsert_file(file);
        stale.erase(file.path);
    }
    for (const std::string& path : stale) {
        remove_file_.bind(1, path);
        delete_and_release(remove_file_);
    }
}

} // namespace indexer
