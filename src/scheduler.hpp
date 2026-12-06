#pragma once

#include "database.hpp"
#include "file_record.hpp"
#include "unique_fd.hpp"

#include <SQLiteCpp/Statement.h>
#include <sys/types.h>

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <optional>
#include <string>
#include <vector>

struct pollfd;

namespace indexer {

// A driver as reported by `<exe> describe`.
struct Driver {
    std::filesystem::path exe;
    std::string name;
    std::int64_t version = 0;
    std::vector<std::string> mime; // patterns: "type/subtype", "type/*", or "*/*"
};

// Runs driver processes for content, at most `max_running` at a time, and is the only code that
// reads or writes the `jobs` table. Single-threaded: the event loop polls the fds from
// `add_poll_fds`, sleeps no longer than `timeout_ms`, and calls `on_poll` with the results.
//
// Driver contract:
//   <exe> describe                          YAML {name, version, mime} on stdout
//   <exe> init <db>                         create or migrate the driver's own tables
//   <exe> run  <db> <content_id> <path>     process one file; exit 0 on success
class Scheduler {
  public:
    // Loads each driver executable in `drivers`, in order (describe, then init), skipping any
    // that fail, and resets jobs left `running` by a previous process. `watch_dir` and `db_path`
    // are absolute.
    Scheduler(Database& db, const std::vector<std::filesystem::path>& drivers,
              std::filesystem::path watch_dir, std::filesystem::path db_path,
              std::size_t max_running);
    ~Scheduler();
    Scheduler(const Scheduler&) = delete;
    Scheduler& operator=(const Scheduler&) = delete;

    const std::vector<Driver>& drivers() const { return drivers_; }

    // Creates a pending job for every driver whose patterns match `mime`. Call inside the
    // transaction that created the content; content already deleted again is skipped.
    void enqueue(std::int64_t content_id, const std::string& mime);

    // Starts pending jobs until `max_running` are running. Call after committing new jobs.
    void pump();

    // Appends one pollfd per running driver.
    void add_poll_fds(std::vector<pollfd>& fds) const;

    // Milliseconds until the next running driver's deadline, or -1 if nothing is running.
    int timeout_ms() const;

    // Reaps drivers whose pollfd is ready, kills overdue ones, records results, and refills.
    void on_poll(const std::vector<pollfd>& fds);

    // Stops all running drivers (SIGTERM, then SIGKILL) and puts their jobs back to pending.
    void shutdown();

  private:
    using Clock = std::chrono::steady_clock;

    struct Running {
        const Driver* driver;
        std::int64_t content_id;
        pid_t pid;
        UniqueFd pidfd;
        UniqueFd output;     // driver's stdout + stderr (a memfd)
        UniqueFd file;       // the input, held open to detect changes made during the run
        FileRecord snapshot; // what `file` looked like when the job started
        std::filesystem::path path;
        Clock::time_point deadline;
        bool timed_out = false;
    };

    void load_drivers(const std::vector<std::filesystem::path>& exes);
    void start(const Driver& driver, std::int64_t content_id);
    void finish(const Running& job, int code, int status);
    void set_status(const Driver& driver, std::int64_t content_id, const char* status,
                    std::int64_t attempts, const std::optional<std::string>& error);

    Database& db_;
    std::filesystem::path watch_dir_;
    std::filesystem::path db_path_;
    std::size_t max_running_;
    std::vector<Driver> drivers_;
    std::vector<Running> running_;

    SQLite::Statement reset_running_;
    SQLite::Statement insert_job_;
    std::optional<SQLite::Statement> pending_jobs_; // depends on the loaded drivers
    SQLite::Statement mark_running_;
    SQLite::Statement job_attempts_;
    SQLite::Statement set_status_;
};

} // namespace indexer
