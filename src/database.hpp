#pragma once

#include "content.hpp"
#include "file_record.hpp"

#include <SQLiteCpp/Database.h>
#include <SQLiteCpp/Statement.h>
#include <SQLiteCpp/Transaction.h>

#include <cstdint>
#include <filesystem>
#include <string>
#include <string_view>
#include <vector>

namespace indexer {

struct NewContent {
    std::int64_t content_id;
    std::string mime; // empty if libmagic couldn't tell
};

// The indexer's SQLite database. Opening it creates the file and the core tables if needed and
// configures the connection (WAL, foreign keys, busy timeout).
//
// Path helpers take paths relative to watch_dir. A path names a file or a directory; operations
// on a directory apply to every file under it. The empty path means the watch root.
//
// The helpers keep `content` in step with `files`: a file is hashed and linked to its content
// row when it is new or changed, and a content row is deleted once no file refers to it.
class Database {
  public:
    // `path`'s parent directory must exist. Throws SQLite::Exception on failure.
    Database(const std::filesystem::path& path, std::filesystem::path watch_dir);

    SQLite::Database& handle() { return db_; }

    // Wrap a batch of helper calls in one transaction; it rolls back unless committed.
    //
    // IMMEDIATE takes the write lock up front. A deferred transaction would read first and
    // upgrade to a write later, and if a driver commits in between, SQLite fails that upgrade
    // with "database is locked" at once instead of waiting out the busy timeout.
    SQLite::Transaction transaction() {
        return SQLite::Transaction(db_, SQLite::TransactionBehavior::IMMEDIATE);
    }

    // Insert or update a file. If it is new, or its dev, ino, size, or mtime changed, it is
    // hashed and linked to a content row. Unchanged, already-hashed files are left alone.
    void upsert_file(const FileRecord& file);

    // Forget a file, or a directory and everything under it.
    void remove_path(std::string_view path);

    // Rename a file or directory. Anything already at `to` is replaced.
    void move_path(std::string_view from, std::string_view to);

    // Make the rows under `dir` match `files` exactly: upsert each one and delete the rest.
    void replace_subtree(std::string_view dir, const std::vector<FileRecord>& files);

    // Content rows created by the helpers since the last call, in order. Some may already have
    // been deleted again by a later helper call in the same batch.
    std::vector<NewContent> take_new_content();

    // The files currently holding this content, by path.
    std::vector<FileRecord> files_for_content(std::int64_t content_id);

  private:
    // Returns the content_id for `info`, inserting a content row if it is new.
    std::int64_t intern_content(const ContentInfo& info, std::int64_t size);
    // Deletes content `id` if no file refers to it any more.
    void release_content(std::int64_t id);
    // Runs a DELETE ... RETURNING content_id and releases every content it unlinked.
    void delete_and_release(SQLite::Statement& stmt);

    std::filesystem::path watch_dir_;
    ContentProbe probe_;
    SQLite::Database db_;
    SQLite::Statement select_file_;
    SQLite::Statement upsert_file_;
    SQLite::Statement find_content_;
    SQLite::Statement insert_content_;
    SQLite::Statement files_for_content_;
    SQLite::Statement release_content_;
    SQLite::Statement remove_path_;
    SQLite::Statement move_path_;
    SQLite::Statement list_subtree_;
    SQLite::Statement list_all_;
    SQLite::Statement remove_file_;
    std::vector<NewContent> new_content_;
};

} // namespace indexer
