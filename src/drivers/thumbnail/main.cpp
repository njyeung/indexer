// Thumbnail driver: a WebP preview, at most 256x256, for every image and video.
//
// Thumbnails are stored in the indexer database, in a table this driver owns:
//
//     thumbnail(content_id, width, height, mime, data)
//
// `content_id` references `content` with ON DELETE CASCADE, so when the indexer releases content
// its thumbnail goes with it. Nothing is written outside the database.
//
//     thumbnail describe
//     thumbnail init <db>
//     thumbnail run  <db> <content_id> <path>

#include "thumbnail.hpp"
#include "unique_fd.hpp"

#include <SQLiteCpp/Database.h>
#include <SQLiteCpp/Statement.h>
#include <fcntl.h>
#include <signal.h>
#include <sqlite3.h>
#include <unistd.h>

#include <cerrno>
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <exception>
#include <format>
#include <print>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

extern "C" {
#include <libavutil/log.h>
}

namespace {

constexpr std::string_view kName = "thumbnail";
constexpr int kVersion = 1;
// Images this build can decode, as libmagic names them. Video is matched broadly; a codec that
// isn't compiled in fails with "no decoder for ...".
constexpr std::string_view kMime =
    R"(["image/jpeg", "image/png", "image/gif", "image/webp", "image/bmp", "image/x-ms-bmp", )"
    R"("image/tiff", "video/*"])";
// Our own limit, well inside the scheduler's, so a stuck decode reports itself.
constexpr unsigned kTimeoutSeconds = 120;
constexpr int kBusyTimeoutMs = 30'000;

constexpr const char* kSchema = R"sql(
CREATE TABLE IF NOT EXISTS thumbnail (
    content_id  INTEGER PRIMARY KEY REFERENCES content(content_id) ON DELETE CASCADE,
    width       INTEGER NOT NULL,
    height      INTEGER NOT NULL,
    mime        TEXT    NOT NULL,
    data        BLOB    NOT NULL
) STRICT;
)sql";

class UsageError : public std::exception {};

SQLite::Database open_db(const std::string& path) {
    // OPEN_READWRITE without OPEN_CREATE: a wrong path is an error, not a new empty database.
    SQLite::Database db(path, SQLite::OPEN_READWRITE, kBusyTimeoutMs);
    db.exec("PRAGMA foreign_keys = ON");
    return db;
}

void describe() {
    std::println("name: {}", kName);
    std::println("version: {}", kVersion);
    std::println("mime: {}", kMime);
}

void init(const std::string& db_path) {
    open_db(db_path).exec(kSchema);
}

void run(const std::string& db_path, std::int64_t content_id, const std::string& path) {
    SQLite::Database db = open_db(db_path);
    std::string mime;
    {
        // Scoped so the statement is finalized here: a statement left open keeps its read
        // transaction, and SQLite won't upgrade a stale read to a write (it fails with "database
        // is locked" at once, without waiting) once the indexer has committed in the meantime.
        SQLite::Statement query(db, "SELECT mime FROM content WHERE content_id = ?");
        query.bind(1, content_id);
        if (!query.executeStep()) {
            throw std::runtime_error(std::format("content {} no longer exists", content_id));
        }
        mime = query.getColumn(0).getString();
    }

    const indexer::UniqueFd fd(::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_CLOEXEC));
    if (!fd) {
        throw std::runtime_error(std::format("{}: {}", path, std::strerror(errno)));
    }
    const thumbnail::Thumbnail thumb =
        thumbnail::make(fd.get(), {.video = mime.starts_with("video/")});

    SQLite::Statement insert(db, R"sql(
        INSERT INTO thumbnail (content_id, width, height, mime, data)
        VALUES (?1, ?2, ?3, 'image/webp', ?4)
        ON CONFLICT (content_id) DO UPDATE SET
            width = excluded.width, height = excluded.height,
            mime = excluded.mime, data = excluded.data
    )sql");
    insert.bind(1, content_id);
    insert.bind(2, thumb.width);
    insert.bind(3, thumb.height);
    insert.bind(4, thumb.webp.data(), static_cast<int>(thumb.webp.size()));
    try {
        insert.exec();
    } catch (const SQLite::Exception& e) {
        if (e.getExtendedErrorCode() == SQLITE_CONSTRAINT_FOREIGNKEY) {
            throw std::runtime_error(
                std::format("content {} was removed while running", content_id));
        }
        throw;
    }
    std::println("{}x{}, {} bytes", thumb.width, thumb.height, thumb.webp.size());
}

void on_timeout(int /*sig*/) {
    static constexpr char kMsg[] = "thumbnail: timed out\n";
    [[maybe_unused]] const ssize_t n = ::write(STDERR_FILENO, kMsg, sizeof kMsg - 1);
    ::_exit(1);
}

std::int64_t parse_id(std::string_view s) {
    std::int64_t id = 0;
    const auto [end, ec] = std::from_chars(s.data(), s.data() + s.size(), id);
    if (ec != std::errc() || end != s.data() + s.size() || id <= 0) {
        throw UsageError();
    }
    return id;
}

} // namespace

int main(int argc, char** argv) {
    const std::vector<std::string> args(argv + 1, argv + argc);
    av_log_set_level(AV_LOG_ERROR);
    try {
        if (args.size() == 1 && args[0] == "describe") {
            describe();
        } else if (args.size() == 2 && args[0] == "init") {
            init(args[1]);
        } else if (args.size() == 4 && args[0] == "run") {
            const std::int64_t content_id = parse_id(args[2]);
            ::signal(SIGALRM, on_timeout);
            ::alarm(kTimeoutSeconds);
            run(args[1], content_id, args[3]);
        } else {
            throw UsageError();
        }
    } catch (const UsageError&) {
        std::println(stderr, "usage: {} describe | init <db> | run <db> <content_id> <path>",
                     argv[0]);
        return 2;
    } catch (const std::exception& e) {
        std::println(stderr, "{}: {}", kName, e.what());
        return 1;
    }
    return 0;
}
