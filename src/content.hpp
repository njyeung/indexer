#pragma once

#include "file_record.hpp"

#include <array>
#include <cstdint>
#include <filesystem>
#include <optional>
#include <string>

struct magic_set;

namespace indexer {

struct ContentInfo {
    std::array<std::uint8_t, 32> hash; // BLAKE3
    std::string mime;
};

// Hashes files and detects their MIME type from magic bytes.
class ContentProbe {
  public:
    // Loads the system magic database. Throws std::runtime_error on failure.
    ContentProbe();
    ~ContentProbe();
    ContentProbe(const ContentProbe&) = delete;
    ContentProbe& operator=(const ContentProbe&) = delete;

    // Reads `path` once. Returns nullopt if it can't be opened, isn't the file `expected`
    // describes, or changed while being read (a later write event will retry it).
    std::optional<ContentInfo> probe(const std::filesystem::path& path, const FileRecord& expected);

  private:
    magic_set* magic_;
};

} // namespace indexer
