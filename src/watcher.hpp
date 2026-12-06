#pragma once

#include "unique_fd.hpp"

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <unordered_map>
#include <vector>

struct inotify_event;

namespace indexer {

struct WatchEvent {
    enum class Kind {
        Written, // a file was closed after being written, or moved in from outside the tree
        Removed, // a file or directory was deleted, or moved out of the tree
        Moved,   // a file or directory was renamed within the tree (`path` -> `to`)
        // A directory was created in the tree or moved in from outside. It may already contain
        // files that produced no events of their own, so the subtree must be walked.
        DirAdded,
        // The kernel dropped events. `path` is the watch root; the whole tree must be walked.
        Overflow,
    };
    Kind kind;
    std::filesystem::path path;
    std::filesystem::path to; // Moved only
    bool is_dir = false;
};

// Recursively watches a directory tree with inotify. Where file-level events can't be trusted to
// be complete (a new directory, a queue overflow), it reports the directory to walk instead.
class Watcher {
  public:
    // `root` must be canonical. Throws if the root itself can't be watched.
    explicit Watcher(std::filesystem::path root);

    // Poll this for readability, then call read_events().
    int fd() const { return fd_.get(); }

    // Drains all queued events, in order. May wait a few ms for the second half of a rename.
    // Throws std::runtime_error if the root is deleted, moved, or unmounted.
    std::vector<WatchEvent> read_events();

    std::size_t watch_count() const { return dirs_.size(); }

  private:
    struct PendingMove {
        std::size_t index;    // position of the provisional Removed event in the output
        std::vector<int> wds; // watches under the moved directory (empty for files)
    };

    int add_watch(const std::filesystem::path& dir);
    int add_tree(const std::filesystem::path& dir);
    void rebuild();
    std::vector<int> subtree_wds(const std::filesystem::path& dir) const;
    void handle(const inotify_event& ev, std::vector<WatchEvent>& out);
    void finish_pending_moves();

    std::filesystem::path root_;
    UniqueFd fd_;
    int root_wd_ = -1;
    std::unordered_map<int, std::filesystem::path> dirs_;          // wd -> absolute directory path
    std::unordered_map<std::uint32_t, PendingMove> pending_moves_; // cookie -> IN_MOVED_FROM
};

} // namespace indexer
