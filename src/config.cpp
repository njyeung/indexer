#include "config.hpp"

#include <unistd.h>
#include <yaml-cpp/yaml.h>

#include <algorithm>
#include <format>
#include <string>
#include <string_view>
#include <system_error>
#include <vector>

namespace indexer {

namespace fs = std::filesystem;

namespace {

constexpr std::string_view kKnownKeys[] = {"watch_dir", "database", "drivers_dir", "drivers",
                                         "listen"};

[[noreturn]] void fail(const fs::path& file, std::string_view msg) {
    throw ConfigError(std::format("{}: {}", file.string(), msg));
}

std::string require_string(const YAML::Node& root, const fs::path& file, std::string_view key) {
    const YAML::Node node = root[std::string(key)];
    if (!node) {
        fail(file, std::format("missing required key '{}'", key));
    }
    if (node.IsNull()) {
        fail(file, std::format("'{}' has no value", key));
    }
    if (!node.IsScalar() || node.Scalar().empty()) {
        fail(file,
             std::format("line {}: '{}' must be a non-empty string", node.Mark().line + 1, key));
    }
    return node.Scalar();
}

fs::path require_absolute_dir(const fs::path& file, std::string_view key, const fs::path& dir) {
    if (!dir.is_absolute()) {
        fail(file, std::format("{} '{}' must be an absolute path", key, dir.string()));
    }
    std::error_code ec;
    fs::path canonical = fs::canonical(dir, ec);
    if (ec) {
        fail(file, std::format("{} '{}': {}", key, dir.string(), ec.message()));
    }
    if (!fs::is_directory(canonical, ec)) {
        fail(file, std::format("{} '{}' is not a directory", key, canonical.string()));
    }
    return canonical;
}

// The file itself may not exist yet, but its directory must.
fs::path require_absolute_file(const fs::path& file, std::string_view key, const fs::path& path) {
    if (!path.is_absolute()) {
        fail(file, std::format("{} '{}' must be an absolute path", key, path.string()));
    }
    if (!path.has_filename()) {
        fail(file, std::format("{} '{}' must name a file", key, path.string()));
    }
    std::error_code ec;
    const fs::path dir = fs::canonical(path.parent_path(), ec);
    if (ec || !fs::is_directory(dir, ec)) {
        fail(file, std::format("{} '{}': directory '{}' does not exist", key, path.string(),
                               path.parent_path().string()));
    }
    return dir / path.filename();
}

bool is_within(const fs::path& p, const fs::path& base) {
    return std::mismatch(base.begin(), base.end(), p.begin(), p.end()).first == base.end();
}

// `drivers` is a list of file names in `drivers_dir`, each a regular, executable file. Returns
// their paths in list order.
std::vector<fs::path> require_drivers(const YAML::Node& root, const fs::path& file,
                                      const fs::path& drivers_dir) {
    const YAML::Node node = root["drivers"];
    if (!node) {
        fail(file, "missing required key 'drivers' (a list of file names in drivers_dir; "
                   "use [] for none)");
    }
    if (!node.IsSequence()) {
        fail(file, std::format("line {}: 'drivers' must be a list of file names",
                               node.Mark().line + 1));
    }

    std::vector<fs::path> exes;
    for (const YAML::Node& item : node) {
        const int line = item.Mark().line + 1;
        if (!item.IsScalar() || item.Scalar().empty()) {
            fail(file, std::format("line {}: each entry in 'drivers' must be a file name", line));
        }
        const std::string& name = item.Scalar();
        if (name.contains('/') || name.starts_with('.')) {
            fail(file, std::format("line {}: driver '{}' must be a file name in drivers_dir, "
                                   "without '/' or a leading '.'",
                                   line, name));
        }
        const fs::path exe = drivers_dir / name;
        if (std::ranges::find(exes, exe) != exes.end()) {
            fail(file, std::format("line {}: driver '{}' is listed twice", line, name));
        }
        std::error_code ec;
        if (!fs::is_regular_file(exe, ec)) {
            fail(file, std::format("line {}: driver '{}' is not a file in '{}'", line, name,
                                   drivers_dir.string()));
        }
        if (::access(exe.c_str(), X_OK) != 0) {
            fail(file, std::format("line {}: driver '{}' is not executable", line, exe.string()));
        }
        exes.push_back(exe);
    }
    return exes;
}

// `listen` is host:port, as Go's net.Listen takes it: an empty host means every interface, and an
// IPv6 host goes in brackets. Checked here so a typo names its line instead of failing at bind.
std::string require_listen(const YAML::Node& root, const fs::path& file) {
    std::string value = require_string(root, file, "listen");
    const int line = root["listen"].Mark().line + 1;
    const auto bad = [&](std::string_view why) {
        fail(file, std::format("line {}: listen '{}' {} (expected host:port, e.g. "
                               "127.0.0.1:8080, [::1]:8080 or :8080 for all interfaces)",
                               line, value, why));
    };

    const std::size_t colon = value.rfind(':');
    if (colon == std::string::npos) {
        bad("has no port");
    }
    const std::string_view host = std::string_view(value).substr(0, colon);
    const std::string_view port = std::string_view(value).substr(colon + 1);

    if (port.empty() || port.size() > 5 || !std::ranges::all_of(port, [](char c) {
            return c >= '0' && c <= '9';
        })) {
        bad("has an invalid port");
    }
    const int port_num = std::stoi(std::string(port));
    if (port_num < 1 || port_num > 65535) {
        bad("has a port outside 1-65535");
    }
    if (host.contains(':') && !(host.starts_with('[') && host.ends_with(']'))) {
        bad("has an IPv6 host without brackets");
    }
    return value;
}

} // namespace

Config load_config(const fs::path& file) {
    std::error_code ec;
    if (!fs::exists(file, ec)) {
        fail(file, ec ? ec.message() : "file does not exist");
    }

    YAML::Node root;
    try {
        root = YAML::LoadFile(file.string());
    } catch (const YAML::BadFile&) {
        fail(file, "cannot open file");
    } catch (const YAML::ParserException& e) {
        fail(file,
             std::format("line {}, column {}: {}", e.mark.line + 1, e.mark.column + 1, e.msg));
    }

    if (!root.IsMap()) {
        fail(file, "expected a mapping of settings at the top level");
    }
    for (const auto& kv : root) {
        const std::string& key = kv.first.Scalar();
        if (std::ranges::find(kKnownKeys, key) == std::end(kKnownKeys)) {
            fail(file, std::format("line {}: unknown key '{}'", kv.first.Mark().line + 1, key));
        }
    }

    Config cfg;
    cfg.watch_dir =
        require_absolute_dir(file, "watch_dir", require_string(root, file, "watch_dir"));
    cfg.database = require_absolute_file(file, "database", require_string(root, file, "database"));
    if (is_within(cfg.database, cfg.watch_dir)) {
        fail(file, std::format("database '{}' must not be inside watch_dir '{}'",
                               cfg.database.string(), cfg.watch_dir.string()));
    }
    cfg.drivers_dir =
        require_absolute_dir(file, "drivers_dir", require_string(root, file, "drivers_dir"));
    cfg.drivers = require_drivers(root, file, cfg.drivers_dir);
    if (root["listen"]) {
        cfg.listen = require_listen(root, file);
    }
    return cfg;
}

} // namespace indexer
