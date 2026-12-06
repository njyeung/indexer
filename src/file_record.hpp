#pragma once

#include <sys/stat.h>

#include <cstdint>
#include <string>

namespace indexer {

// A regular file as seen on disk. `path` is relative to watch_dir, with no leading "./".
struct FileRecord {
    std::string path;
    std::int64_t dev = 0;
    std::int64_t ino = 0;
    std::int64_t size = 0;
    std::int64_t mtime_ns = 0;
};

// True if `st` describes the same file, unchanged, as `rec`.
inline bool stat_matches(const struct stat& st, const FileRecord& rec) {
    return static_cast<std::int64_t>(st.st_dev) == rec.dev &&
           static_cast<std::int64_t>(st.st_ino) == rec.ino && st.st_size == rec.size &&
           st.st_mtim.tv_sec * 1'000'000'000 + st.st_mtim.tv_nsec == rec.mtime_ns;
}

} // namespace indexer
