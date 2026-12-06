#include "config.hpp"
#include "database.hpp"
#include "scheduler.hpp"
#include "unique_fd.hpp"
#include "watcher.hpp"
#include "web_server.hpp"

#include <poll.h>
#include <signal.h>
#include <sys/signalfd.h>
#include <sys/stat.h>
#include <unistd.h>

#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <exception>
#include <filesystem>
#include <optional>
#include <print>
#include <string>
#include <string_view>
#include <system_error>
#include <vector>

namespace {

namespace fs = std::filesystem;

constexpr std::size_t kMaxRunningDrivers = 2;

// The signals that stop the indexer, handled in the event loop through a signalfd.
sigset_t shutdown_signals() {
    sigset_t mask;
    sigemptyset(&mask);
    sigaddset(&mask, SIGINT);
    sigaddset(&mask, SIGTERM);
    return mask;
}

// A signalfd only works if every thread blocks its signals. The Go runtime linked in for the web
// backend starts its threads from a constructor, before main, and leaves SIGINT and SIGTERM at
// their default action, so one of its threads would take the signal and kill the process without
// a clean shutdown. Blocking them here, in a constructor that runs before Go's (101 is the
// earliest priority not reserved for the implementation), means every thread inherits the mask.
[[gnu::constructor(101)]] void block_shutdown_signals() {
    const sigset_t mask = shutdown_signals();
    sigprocmask(SIG_BLOCK, &mask, nullptr);
}

std::string_view kind_name(indexer::WatchEvent::Kind kind) {
    using Kind = indexer::WatchEvent::Kind;
    switch (kind) {
    case Kind::Written:
        return "written";
    case Kind::Removed:
        return "removed";
    case Kind::Moved:
        return "moved";
    case Kind::DirAdded:
        return "dir-added";
    case Kind::Overflow:
        return "overflow";
    }
    return "?";
}

void print_event(const indexer::WatchEvent& e, const std::filesystem::path& root) {
    const auto rel = [&](const std::filesystem::path& p) {
        return p.lexically_relative(root).string() + (e.is_dir ? "/" : "");
    };
    if (e.kind == indexer::WatchEvent::Kind::Moved) {
        std::println("{:9} {} -> {}", kind_name(e.kind), rel(e.path), rel(e.to));
    } else {
        std::println("{:9} {}", kind_name(e.kind), rel(e.path));
    }
}

// Path relative to the watch root, with the root itself as "".
std::string rel_path(const fs::path& p, const fs::path& root) {
    const fs::path rel = p.lexically_relative(root);
    return rel == "." ? std::string() : rel.string();
}

// nullopt if the path is gone or isn't a regular file (symlinks are not followed).
std::optional<indexer::FileRecord> stat_file(const fs::path& p, const fs::path& root) {
    struct stat st{};
    if (::lstat(p.c_str(), &st) != 0 || !S_ISREG(st.st_mode)) {
        return std::nullopt;
    }
    return indexer::FileRecord{
        .path = rel_path(p, root),
        .dev = static_cast<std::int64_t>(st.st_dev),
        .ino = static_cast<std::int64_t>(st.st_ino),
        .size = st.st_size,
        .mtime_ns = st.st_mtim.tv_sec * 1'000'000'000 + st.st_mtim.tv_nsec,
    };
}

// Every regular file under `dir`. A directory that vanished yields nothing.
std::vector<indexer::FileRecord> walk(const fs::path& dir, const fs::path& root) {
    std::vector<indexer::FileRecord> files;
    std::error_code ec;
    for (fs::recursive_directory_iterator
             it(dir, fs::directory_options::skip_permission_denied, ec),
         end;
         !ec && it != end; it.increment(ec)) {
        if (auto rec = stat_file(it->path(), root)) {
            files.push_back(std::move(*rec));
        }
    }
    return files;
}

// Applies a batch of watcher events in one transaction, queueing driver jobs for any content they
// created in that same transaction (so a crash can't leave content without its jobs).
void apply_events(indexer::Database& db, indexer::Scheduler& scheduler, const fs::path& root,
                  const std::vector<indexer::WatchEvent>& events) {
    using Kind = indexer::WatchEvent::Kind;
    auto tx = db.transaction();
    for (const auto& e : events) {
        print_event(e, root);
        switch (e.kind) {
        case Kind::Written:
            // A file deleted right after being written is gone already; its Removed follows.
            if (auto rec = stat_file(e.path, root)) {
                db.upsert_file(*rec);
            }
            break;
        case Kind::Removed:
            db.remove_path(rel_path(e.path, root));
            break;
        case Kind::Moved:
            db.move_path(rel_path(e.path, root), rel_path(e.to, root));
            break;
        case Kind::DirAdded:
        case Kind::Overflow:
            db.replace_subtree(rel_path(e.path, root), walk(e.path, root));
            break;
        }
    }
    for (const indexer::NewContent& content : db.take_new_content()) {
        scheduler.enqueue(content.content_id, content.mime);
    }
    tx.commit();
}

// Blocks SIGINT/SIGTERM and returns an fd that becomes readable when one arrives, so shutdown is
// handled in the event loop rather than in an async signal handler.
indexer::UniqueFd make_signal_fd() {
    const sigset_t mask = shutdown_signals();
    if (sigprocmask(SIG_BLOCK, &mask, nullptr) != 0) {
        return {};
    }
    return indexer::UniqueFd(signalfd(-1, &mask, SFD_CLOEXEC));
}

int run(const indexer::Config& cfg) {
    const indexer::UniqueFd sigfd = make_signal_fd();
    if (!sigfd) {
        std::println(stderr, "signalfd: {}", std::strerror(errno));
        return 1;
    }

    indexer::Database db(cfg.database, cfg.watch_dir);
    std::println("database {}", cfg.database.string());

    indexer::Scheduler scheduler(db, cfg.drivers, cfg.watch_dir, cfg.database, kMaxRunningDrivers);
    std::println("{} of {} driver(s) loaded from {}", scheduler.drivers().size(),
                 cfg.drivers.size(), cfg.drivers_dir.string());

    indexer::Watcher watcher(cfg.watch_dir);
    std::println("watching {} ({} directories)", cfg.watch_dir.string(), watcher.watch_count());

    // Started once the database and the drivers' tables exist, so the first request finds them.
    const indexer::WebServer web(cfg, scheduler.drivers());
    std::println("serving on http://{}", cfg.listen);

    // Resume jobs left pending by a previous run.
    scheduler.pump();

    std::vector<pollfd> fds;
    for (;;) {
        fds.clear();
        fds.push_back({.fd = watcher.fd(), .events = POLLIN, .revents = 0});
        fds.push_back({.fd = sigfd.get(), .events = POLLIN, .revents = 0});
        scheduler.add_poll_fds(fds);

        if (::poll(fds.data(), fds.size(), scheduler.timeout_ms()) < 0) {
            if (errno == EINTR) {
                continue;
            }
            std::println(stderr, "poll: {}", std::strerror(errno));
            return 1;
        }
        if ((fds[1].revents & POLLIN) != 0) {
            signalfd_siginfo info{};
            if (::read(sigfd.get(), &info, sizeof info) == sizeof info) {
                std::println("received {}, shutting down",
                             sigabbrev_np(static_cast<int>(info.ssi_signo)));
            }
            scheduler.shutdown();
            return 0;
        }
        if ((fds[0].revents & POLLIN) != 0) {
            apply_events(db, scheduler, cfg.watch_dir, watcher.read_events());
        }
        // Reaps finished drivers, kills overdue ones, and starts queued jobs (including any
        // just created above).
        scheduler.on_poll(fds);
    }
}

} // namespace

int main(int argc, char** argv) {
    // stdout is a pipe under systemd (the journal), which would otherwise be block-buffered.
    std::setvbuf(stdout, nullptr, _IOLBF, 0);

    const std::filesystem::path config_path = argc == 2 ? argv[1] : "";
    if (!config_path.is_absolute()) {
        std::println(stderr, "usage: {} /absolute/path/to/config.yaml", argv[0]);
        return 2;
    }

    indexer::Config cfg;
    try {
        cfg = indexer::load_config(config_path);
    } catch (const indexer::ConfigError& e) {
        std::println(stderr, "config error: {}", e.what());
        return 1;
    }

    try {
        return run(cfg);
    } catch (const std::exception& e) {
        std::println(stderr, "fatal: {}", e.what());
        return 1;
    }
}
