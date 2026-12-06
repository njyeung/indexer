#include "watcher.hpp"

#include <poll.h>
#include <sys/inotify.h>

#include <algorithm>
#include <array>
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <format>
#include <print>
#include <stdexcept>
#include <system_error>

namespace indexer {

namespace fs = std::filesystem;

namespace {

constexpr std::uint32_t kDirMask = IN_CLOSE_WRITE | IN_CREATE | IN_DELETE | IN_MOVED_FROM |
                                   IN_MOVED_TO | IN_DELETE_SELF | IN_MOVE_SELF | IN_ONLYDIR |
                                   IN_DONT_FOLLOW | IN_EXCL_UNLINK;

// How long to wait for IN_MOVED_TO after an IN_MOVED_FROM at the end of the queue before deciding
// the entry left the tree. The kernel queues both halves together, so this rarely matters.
constexpr int kMovePairGraceMs = 10;

bool is_within(const fs::path& p, const fs::path& base) {
    return std::mismatch(base.begin(), base.end(), p.begin(), p.end()).first == base.end();
}

} // namespace

Watcher::Watcher(fs::path root)
    : root_(std::move(root)), fd_(inotify_init1(IN_NONBLOCK | IN_CLOEXEC)) {
    if (!fd_) {
        throw std::system_error(errno, std::generic_category(), "inotify_init1");
    }
    root_wd_ = add_tree(root_);
    if (root_wd_ < 0) {
        throw std::runtime_error(std::format("cannot watch {}", root_.string()));
    }
}

int Watcher::add_watch(const fs::path& dir) {
    const int wd = inotify_add_watch(fd_.get(), dir.c_str(), kDirMask);
    if (wd < 0) {
        const int err = errno;
        if (err == ENOSPC) {
            std::println(stderr,
                         "inotify watch limit reached (raise fs.inotify.max_user_watches); "
                         "{} is not watched",
                         dir.string());
        } else if (err != ENOENT && err != ENOTDIR) { // those mean it vanished: a benign race
            std::println(stderr, "cannot watch {}: {}", dir.string(), std::strerror(err));
        }
        return -1;
    }
    dirs_[wd] = dir;
    return wd;
}

int Watcher::add_tree(const fs::path& dir) {
    // Watch before listing, so anything created meanwhile is either listed or reported.
    const int wd = add_watch(dir);
    if (wd < 0) {
        return wd;
    }
    std::error_code ec;
    for (fs::directory_iterator it(dir, ec), end; !ec && it != end; it.increment(ec)) {
        std::error_code entry_ec;
        // symlink_status: never descend through symlinks.
        if (it->symlink_status(entry_ec).type() == fs::file_type::directory) {
            add_tree(it->path());
        }
    }
    return wd;
}

void Watcher::rebuild() {
    for (const auto& [wd, _] : dirs_) {
        inotify_rm_watch(fd_.get(), wd);
    }
    dirs_.clear();
    pending_moves_.clear();
    root_wd_ = add_tree(root_);
    if (root_wd_ < 0) {
        throw std::runtime_error(std::format("cannot re-watch {}", root_.string()));
    }
}

std::vector<int> Watcher::subtree_wds(const fs::path& dir) const {
    std::vector<int> wds;
    for (const auto& [wd, path] : dirs_) {
        if (is_within(path, dir)) {
            wds.push_back(wd);
        }
    }
    return wds;
}

std::vector<WatchEvent> Watcher::read_events() {
    std::vector<WatchEvent> out;
    alignas(inotify_event) std::array<char, 64 * 1024> buf;
    bool waited_for_moves = false;

    for (;;) {
        const ssize_t n = ::read(fd_.get(), buf.data(), buf.size());
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            if (errno != EAGAIN) {
                throw std::system_error(errno, std::generic_category(), "read(inotify)");
            }
            // Queue drained. Give an unpaired rename one short chance to complete.
            if (!pending_moves_.empty() && !waited_for_moves) {
                waited_for_moves = true;
                pollfd pfd{.fd = fd_.get(), .events = POLLIN, .revents = 0};
                if (::poll(&pfd, 1, kMovePairGraceMs) > 0) {
                    continue;
                }
            }
            break;
        }
        for (std::size_t off = 0; off < static_cast<std::size_t>(n);) {
            const auto* ev = reinterpret_cast<const inotify_event*>(buf.data() + off);
            handle(*ev, out);
            off += sizeof(inotify_event) + ev->len;
        }
    }

    finish_pending_moves();
    return out;
}

void Watcher::finish_pending_moves() {
    // Anything still unpaired was moved out of the tree; its provisional Removed event stands.
    // A directory's watches follow its inode, so drop them explicitly.
    for (const auto& [_, pending] : pending_moves_) {
        for (const int wd : pending.wds) {
            inotify_rm_watch(fd_.get(), wd);
            dirs_.erase(wd);
        }
    }
    pending_moves_.clear();
}

void Watcher::handle(const inotify_event& ev, std::vector<WatchEvent>& out) {
    using Kind = WatchEvent::Kind;

    if ((ev.mask & IN_Q_OVERFLOW) != 0) {
        // Events were dropped, so the watch table may be stale too. Start over.
        std::println(stderr, "inotify queue overflowed; rescanning {}", root_.string());
        rebuild();
        out.push_back({.kind = Kind::Overflow, .path = root_, .to = {}, .is_dir = true});
        return;
    }

    const auto dir_it = dirs_.find(ev.wd);
    if (dir_it == dirs_.end()) {
        return; // a watch we already removed
    }

    if ((ev.mask & (IN_IGNORED | IN_DELETE_SELF | IN_MOVE_SELF | IN_UNMOUNT)) != 0) {
        if (ev.wd == root_wd_) {
            throw std::runtime_error(
                std::format("watch root {} was deleted, moved, or unmounted", root_.string()));
        }
        if ((ev.mask & IN_IGNORED) != 0) {
            dirs_.erase(dir_it);
        }
        return; // subdirectory changes are reported through the parent's watch
    }

    if (ev.len == 0) {
        return;
    }
    const fs::path path = dir_it->second / ev.name;
    const bool is_dir = (ev.mask & IN_ISDIR) != 0;

    if ((ev.mask & IN_CLOSE_WRITE) != 0) {
        out.push_back({.kind = Kind::Written, .path = path, .to = {}, .is_dir = false});
    } else if ((ev.mask & IN_CREATE) != 0) {
        // Files are reported on IN_CLOSE_WRITE. A new directory may already have contents.
        if (is_dir) {
            add_tree(path);
            out.push_back({.kind = Kind::DirAdded, .path = path, .to = {}, .is_dir = true});
        }
    } else if ((ev.mask & IN_DELETE) != 0) {
        out.push_back({.kind = Kind::Removed, .path = path, .to = {}, .is_dir = is_dir});
    } else if ((ev.mask & IN_MOVED_FROM) != 0) {
        // Provisionally a removal; upgraded in place to a Moved if the IN_MOVED_TO arrives.
        pending_moves_[ev.cookie] = {.index = out.size(),
                                     .wds = is_dir ? subtree_wds(path) : std::vector<int>{}};
        out.push_back({.kind = Kind::Removed, .path = path, .to = {}, .is_dir = is_dir});
    } else if ((ev.mask & IN_MOVED_TO) != 0) {
        if (auto node = pending_moves_.extract(ev.cookie)) {
            WatchEvent& moved = out[node.mapped().index];
            for (const int wd : node.mapped().wds) {
                if (auto it = dirs_.find(wd); it != dirs_.end()) {
                    const fs::path rel = it->second.lexically_relative(moved.path);
                    it->second = rel == "." ? path : path / rel;
                }
            }
            moved.kind = Kind::Moved;
            moved.to = path;
        } else if (is_dir) { // moved in from outside the tree
            add_tree(path);
            out.push_back({.kind = Kind::DirAdded, .path = path, .to = {}, .is_dir = true});
        } else {
            out.push_back({.kind = Kind::Written, .path = path, .to = {}, .is_dir = false});
        }
    }
}

} // namespace indexer
