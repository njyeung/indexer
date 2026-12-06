#pragma once

#include <filesystem>
#include <stdexcept>
#include <vector>

namespace indexer {

struct Config {
    // Canonical absolute path to the directory tree being indexed.
    std::filesystem::path watch_dir;
    // Absolute path to the SQLite database file. Its directory exists; it is outside watch_dir.
    std::filesystem::path database;
    // Canonical absolute path to the directory of driver executables.
    std::filesystem::path drivers_dir;
    // The drivers to load, in config order: executable regular files directly in drivers_dir.
    std::vector<std::filesystem::path> drivers;
};

struct ConfigError : std::runtime_error {
    using std::runtime_error::runtime_error;
};

// Loads and validates a YAML config file. Paths inside the file must be absolute. Throws
// ConfigError naming the file and the problem.
Config load_config(const std::filesystem::path& file);

} // namespace indexer
