# API routes

Served on `listen` from config.yaml (default `127.0.0.1:8080`). No authentication. Every `path` is
relative to `watch_dir`, with `/` separators and no `.`, `..`, leading or trailing slash. Errors are
plain text with a 4xx/5xx status.

| Route | Source | Returns |
| --- | --- | --- |
| `GET /api/list?path=<dir>` | disk | A directory's entries, sorted by name. Omit `path` for the top. |
| `GET /api/file?path=<file>[&download=1]` | disk | The file's bytes. |
| `PUT /api/file?path=<file>` | disk | Uploads the body as a new file. |
| `DELETE /api/file?path=<file>` | disk | Deletes a file or symlink. |
| `POST /api/dir?path=<dir>` | disk | Creates a directory. |
| `DELETE /api/dir?path=<dir>[&recursive=1]` | disk | Deletes a directory. |
| `POST /api/move?from=<path>&to=<path>` | disk | Moves or renames a file, directory or symlink. |
| `GET /api/info?path=<file>` | database | What the indexer knows about a file. |
| `GET /api/search?path=<dir>&q=<terms>&...` | database | Files anywhere under a directory that match terms and filters. |
| `GET /api/drivers` | config | The loaded drivers. |
| `GET /api/thumbnail/{hash}` | database | A file's thumbnail, by content hash. Only if the `thumbnail` driver is loaded. |

Nothing follows symlinks. `/api/list` reports a symlink as an entry, but a path through one is
refused (400).

## `GET /api/list`

```json
{ "path": "photos", "entries": [
  { "name": "a.jpg", "type": "file", "size": 12345, "mtime": "2026-12-06T23:59:02Z",
    "thumbnail": "/api/thumbnail/<hash>" },
  { "name": "trip", "type": "dir", "mtime": "..." } ] }
```

- `type` is `file`, `dir`, `symlink` or `other`. `size` is given for files only.
- `thumbnail` is given for files that have one: it needs the thumbnail driver loaded, and that
  driver has to have processed the file. The entries come from disk, but the thumbnails come from
  the database, so a new file has none at first.

## `GET /api/file`

- Supports ranges (single, suffix, multi-range, `If-Range`), HEAD, and `If-Modified-Since` (304).
- `Content-Type` comes from the extension, or from sniffing when there's no extension.
- `Cache-Control: no-cache`, so the browser always revalidates.
- `download=1` adds `Content-Disposition: attachment` with the file's name.
- Responses carry `Content-Security-Policy: sandbox` and `nosniff`. Uploaded HTML or SVG still
  renders, but its scripts can't reach the API.

## Changing the tree

`PUT /api/file`, `DELETE /api/file`, `POST /api/dir`, `DELETE /api/dir` and `POST /api/move`
change the disk only.
The indexer picks the changes up through inotify the same way it does any other change, so
`/api/info` and `/api/search` catch up shortly after. These routes never overwrite or edit a file,
and like the rest of the API they never go through a symlink.

| Route | Success | Notes |
| --- | --- | --- |
| `PUT /api/file` | 201 `{ "path": "a/b.txt", "size": 5 }` | The request body is the file, sent as raw bytes rather than multipart: `fetch(url, { method: "PUT", body: file })`. The parent directory must already exist. If the upload is cut off, the partial file is deleted and you get a 400. The file is synced to disk before the 201. |
| `DELETE /api/file` | 204 | Deletes a file. On a symlink it deletes the link, not what the link points to. On a directory it gives a 409. |
| `POST /api/dir` | 201 `{ "path": "a/new" }` | The parent directory must already exist. |
| `DELETE /api/dir` | 204 | The directory must be empty, unless you add `recursive=1`. That deletes everything inside it, removing any symlinks without following them. The watched directory itself can't be deleted. |
| `POST /api/move` | 204 | Works for files, directories and symlinks; a moved symlink keeps pointing where it did. The directory `to` goes into must already exist, and nothing can already be at `to` (409): the check is atomic, so a file is never replaced. A directory can't be moved into itself, and nothing can be moved to another filesystem (400). The indexer records it as a move, so hashes and driver results carry over without being worked out again. |

Errors:
- **400:** the path is malformed, goes through a symlink, or has a file where a directory is
  needed.
- **404:** the path, or for create routes its parent directory, doesn't exist.
- **409:** the path (or `to`) is already taken, or the directory isn't empty.
- **403:** permission denied.
- **507:** out of disk space.

## `GET /api/info`

404 if the indexer hasn't recorded the file.

```json
{ "path": "photos/a.jpg", "size": 12345, "mtime": "...",
  "content": { "id": 7, "hash": "<blake3 hex>", "mime": "image/jpeg" },
  "also_at": ["backup/a.jpg"],
  "drivers": { "thumbnail": { "url": "/api/thumbnail/<hash>", "width": 320, "height": 240, "mime": "image/webp" },
               "media_info": { ... }, "ocr": { ... }, "image_tags": [ ... ], "keywords": [ ... ] } }
```

- `content` is `null` until the file is hashed. `mime` is libmagic's result, or `null`.
- `also_at` lists up to 100 other paths with the same content.
- `drivers` has an entry for each loaded driver with results for this content. The shapes are
  defined in `src/server/drivers/<name>.go`.

## `GET /api/search`

Searches every indexed file anywhere under `path` (omit it for the whole tree), best match first.
With no `q` and no filters, it returns every file under `path`, sorted by path. Results come from
the database, so new files only show up once the indexer has recorded them.

```json
{ "path": "photos", "more": false, "results": [
  { "path": "photos/trip/beach.jpg", "size": 12345, "mtime": "...", "mime": "image/jpeg",
    "thumbnail": "/api/thumbnail/<hash>", "score": 16, "matched": ["name", "image_tags"] } ] }
```

| Parameter | Matches |
| --- | --- |
| `q` | Terms separated by spaces, with `"quoted phrases"` kept together. A file has to match every term in at least one field (see below). Matching is by case-insensitive substring, ASCII only. |
| `mime` | The libmagic type, exactly or as `image/*`. Repeat it to allow any of several. |
| `tag` | An exact `image_tags` tag. Repeat it to require all of them. |
| `keyword` | An exact `keywords` phrase. Repeat it to require all of them. |
| `camera` | A substring of the `media_info` make or model. |
| `after`, `before` | When a photo or video was taken, in its own local time. Without that, the file's mtime in the server's local time. Any prefix works, from `2024` to `2024-06-01T12:00:00`: `after` includes the period it names and `before` excludes it, so `after=2024-06&before=2024-07` is June. |
| `limit`, `offset` | Paging: `limit` is 1 to 1000 (default 100). `more` is true when there are results past this page. |

Each term can match these fields, which are worth the listed points per term:

| Field | Weight | What's checked |
| --- | --- | --- |
| `name` | 10 | The file name. |
| `folder` | 4 | The directories between `path` and the file, not `path` itself, which every result is in. With `path=photos`, `photos/trip/japan/beach.jpg` matches `japan` but not `photos`. |
| `image_tags`, `keywords` | 6 | The tags and keywords those drivers produced. |
| `media` | 6 | Title, artist and album. |
| `camera` | 3 | Make and model. |
| `ocr` | 3 | Text found in the image. |

A field whose driver isn't loaded is skipped. A filter whose driver isn't loaded is a 400. `score`
and `matched` appear only when `q` is given. Results are sorted by score, and ties by path.

## `GET /api/drivers`

```json
[ { "name": "thumbnail", "version": 1, "mime": ["image/*", "video/*"] } ]
```

In config order. Only drivers that loaded are listed.

## `GET /api/thumbnail/{hash}`

The thumbnail image (WebP), looked up by content hash. Use the URL `/api/list` or `/api/info` gives. A hash always names the
same bytes, so the response is cached as immutable. 404 if there's no thumbnail for that hash.
