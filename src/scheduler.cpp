#include "scheduler.hpp"

#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <spawn.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include <yaml-cpp/yaml.h>

#include <algorithm>
#include <cerrno>
#include <climits>
#include <cstdio>
#include <format>
#include <print>
#include <stdexcept>
#include <string_view>
#include <system_error>
#include <utility>

// glibc's <sys/pidfd.h> (2.44) is missing __BEGIN_DECLS, so included as-is from C++ its
// functions get C++ linkage and fail to link. Its own includes are already pulled in above.
extern "C" {
#include <sys/pidfd.h>
}

extern char** environ;

namespace indexer {

namespace fs = std::filesystem;

namespace {

constexpr int kDescribeTimeoutMs = 10'000;
constexpr int kInitTimeoutMs = 60'000;
constexpr std::chrono::seconds kRunTimeout{600};
constexpr int kShutdownGraceMs = 2'000;
constexpr std::int64_t kMaxAttempts = 3;
constexpr std::size_t kErrorTailBytes = 2048;
constexpr std::size_t kDescribeMaxBytes = 64 * 1024;
// How many pending jobs pump() considers at once. Jobs whose file is mid-write are skipped and
// stay pending, so this only needs to be comfortably larger than max_running.
constexpr std::int64_t kCandidateBatch = 64;

struct Child {
    pid_t pid = -1;
    UniqueFd pidfd;
};

// Starts `exe args...` in its own process group, with stdin on /dev/null and stdout/stderr on
// the given fds. Signals blocked in this process (for signalfd) are unblocked in the child.
Child spawn(const fs::path& exe, const std::vector<std::string>& args, int out_fd, int err_fd) {
    std::vector<std::string> argv_strings{exe.string()};
    argv_strings.insert(argv_strings.end(), args.begin(), args.end());
    std::vector<char*> argv;
    for (std::string& s : argv_strings) {
        argv.push_back(s.data());
    }
    argv.push_back(nullptr);

    posix_spawn_file_actions_t actions;
    posix_spawn_file_actions_init(&actions);
    posix_spawn_file_actions_addopen(&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0);
    posix_spawn_file_actions_adddup2(&actions, out_fd, STDOUT_FILENO);
    posix_spawn_file_actions_adddup2(&actions, err_fd, STDERR_FILENO);

    posix_spawnattr_t attr;
    posix_spawnattr_init(&attr);
    sigset_t none;
    sigemptyset(&none);
    posix_spawnattr_setsigmask(&attr, &none);
    sigset_t defaults;
    sigemptyset(&defaults);
    sigaddset(&defaults, SIGINT);
    sigaddset(&defaults, SIGTERM);
    sigaddset(&defaults, SIGPIPE);
    posix_spawnattr_setsigdefault(&attr, &defaults);
    // Its own group, so a timeout can kill everything it started, and a Ctrl-C in a terminal
    // reaches only the indexer, which then shuts drivers down itself.
    posix_spawnattr_setpgroup(&attr, 0);
    posix_spawnattr_setflags(&attr, POSIX_SPAWN_SETSIGMASK | POSIX_SPAWN_SETSIGDEF |
                                        POSIX_SPAWN_SETPGROUP);

    int pidfd = -1;
    const int rc = pidfd_spawn(&pidfd, exe.c_str(), &actions, &attr, argv.data(), environ);
    posix_spawnattr_destroy(&attr);
    posix_spawn_file_actions_destroy(&actions);
    if (rc != 0) {
        throw std::system_error(rc, std::generic_category(), std::format("spawn {}", exe.string()));
    }
    return {.pid = pidfd_getpid(pidfd), .pidfd = UniqueFd(pidfd)};
}

// Collects an exited child. Returns {si_code, si_status}: CLD_EXITED with the exit status, or
// CLD_KILLED/CLD_DUMPED with the signal number.
std::pair<int, int> reap(const UniqueFd& pidfd) {
    siginfo_t info{};
    while (::waitid(P_PIDFD, static_cast<id_t>(pidfd.get()), &info, WEXITED) != 0) {
        if (errno != EINTR) {
            throw std::system_error(errno, std::generic_category(), "waitid");
        }
    }
    return {info.si_code, info.si_status};
}

bool succeeded(int code, int status) {
    return code == CLD_EXITED && status == 0;
}

std::string exit_text(int code, int status) {
    if (code == CLD_EXITED) {
        return std::format("exit status {}", status);
    }
    const char* name = sigabbrev_np(status);
    return std::format("killed by SIG{}", name != nullptr ? name : std::to_string(status));
}

UniqueFd make_memfd(const char* name) {
    UniqueFd fd(memfd_create(name, MFD_CLOEXEC));
    if (!fd) {
        throw std::system_error(errno, std::generic_category(), "memfd_create");
    }
    return fd;
}

// The last `max` bytes written to a memfd, without trailing newlines.
std::string read_tail(const UniqueFd& fd, std::size_t max) {
    struct stat st{};
    if (::fstat(fd.get(), &st) != 0) {
        return {};
    }
    const auto size = static_cast<std::size_t>(st.st_size);
    const std::size_t start = size > max ? size - max : 0;
    std::string out(size - start, '\0');
    const ssize_t n = ::pread(fd.get(), out.data(), out.size(), static_cast<off_t>(start));
    out.resize(n > 0 ? static_cast<std::size_t>(n) : 0);
    while (!out.empty() && (out.back() == '\n' || out.back() == '\r')) {
        out.pop_back();
    }
    return out;
}

struct SyncResult {
    bool ok = false;
    std::string out;
    std::string error; // set when !ok
};

// Runs a driver subcommand to completion, killing it after `timeout_ms`.
SyncResult run_sync(const fs::path& exe, const std::vector<std::string>& args, int timeout_ms) {
    const UniqueFd out = make_memfd("driver-stdout");
    const UniqueFd err = make_memfd("driver-stderr");
    const Child child = spawn(exe, args, out.get(), err.get());

    pollfd p{.fd = child.pidfd.get(), .events = POLLIN, .revents = 0};
    int ready = 0;
    do {
        ready = ::poll(&p, 1, timeout_ms);
    } while (ready < 0 && errno == EINTR);
    const bool timed_out = ready == 0;
    if (timed_out) {
        ::killpg(child.pid, SIGKILL);
    }
    const auto [code, status] = reap(child.pidfd);

    SyncResult result;
    result.ok = !timed_out && succeeded(code, status);
    result.out = read_tail(out, kDescribeMaxBytes);
    if (!result.ok) {
        result.error =
            timed_out ? std::format("timed out after {} ms", timeout_ms) : exit_text(code, status);
        if (const std::string tail = read_tail(err, kErrorTailBytes); !tail.empty()) {
            result.error += ": " + tail;
        }
    }
    return result;
}

// "type/subtype", "type/*", or "*/*".
bool valid_pattern(std::string_view p) {
    const auto slash = p.find('/');
    if (slash == std::string_view::npos || slash == 0 || slash + 1 == p.size() ||
        p.find('/', slash + 1) != std::string_view::npos) {
        return false;
    }
    return p.substr(0, slash) != "*" || p.substr(slash + 1) == "*";
}

bool mime_matches(std::string_view pattern, std::string_view mime) {
    const auto ps = pattern.find('/');
    const auto ms = mime.find('/');
    if (ms == std::string_view::npos) {
        return false;
    }
    const std::string_view type = pattern.substr(0, ps);
    const std::string_view subtype = pattern.substr(ps + 1);
    return (type == "*" || type == mime.substr(0, ms)) &&
           (subtype == "*" || subtype == mime.substr(ms + 1));
}

bool valid_name(std::string_view name) {
    if (name.empty() || name[0] < 'a' || name[0] > 'z') {
        return false;
    }
    return std::ranges::all_of(
        name, [](char c) { return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_'; });
}

// Parses `describe` output. Throws std::runtime_error (or YAML::Exception) with the reason.
Driver parse_describe(const std::string& text) {
    const YAML::Node root = YAML::Load(text);
    if (!root.IsMap()) {
        throw std::runtime_error("expected a mapping with name, version and mime");
    }
    for (const auto& kv : root) {
        const std::string& key = kv.first.Scalar();
        if (key != "name" && key != "version" && key != "mime") {
            throw std::runtime_error(std::format("unknown key '{}'", key));
        }
    }

    Driver d;
    const YAML::Node name = root["name"];
    if (!name || !name.IsScalar() || !valid_name(name.Scalar())) {
        throw std::runtime_error("'name' must match [a-z][a-z0-9_]*");
    }
    d.name = name.Scalar();

    const YAML::Node version = root["version"];
    if (!version || !version.IsScalar()) {
        throw std::runtime_error("missing 'version'");
    }
    d.version = version.as<std::int64_t>();
    if (d.version < 1) {
        throw std::runtime_error("'version' must be a positive integer");
    }

    const YAML::Node mime = root["mime"];
    if (!mime || !mime.IsSequence() || mime.size() == 0) {
        throw std::runtime_error("'mime' must be a non-empty list");
    }
    for (const auto& m : mime) {
        if (!m.IsScalar() || !valid_pattern(m.Scalar())) {
            throw std::runtime_error(
                std::format("invalid mime pattern '{}'", m.IsScalar() ? m.Scalar() : "?"));
        }
        d.mime.push_back(m.Scalar());
    }
    return d;
}

void run(SQLite::Statement& stmt) {
    stmt.exec();
    stmt.reset();
}

} // namespace

Scheduler::Scheduler(Database& db, const std::vector<fs::path>& drivers, fs::path watch_dir,
                     fs::path db_path, std::size_t max_running)
    : db_(db), watch_dir_(std::move(watch_dir)), db_path_(std::move(db_path)),
      max_running_(max_running),
      reset_running_(db_.handle(), "UPDATE jobs SET status = 'pending', updated_at = unixepoch() "
                                   "WHERE status = 'running'"),
      // The WHERE skips content that a later event in the same batch already deleted.
      insert_job_(db_.handle(), R"sql(
          INSERT INTO jobs (content_id, driver, version)
          SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM content WHERE content_id = ?1)
          ON CONFLICT (content_id, driver) DO NOTHING)sql"),
      mark_running_(db_.handle(), R"sql(
          UPDATE jobs SET status = 'running', version = ?3, updated_at = unixepoch()
          WHERE content_id = ?1 AND driver = ?2)sql"),
      job_attempts_(db_.handle(), "SELECT attempts FROM jobs "
                                  "WHERE content_id = ?1 AND driver = ?2 AND status = 'running'"),
      set_status_(db_.handle(), R"sql(
          UPDATE jobs SET status = ?3, attempts = ?4, error = ?5, updated_at = unixepoch()
          WHERE content_id = ?1 AND driver = ?2)sql") {
    load_drivers(drivers);

    if (!drivers_.empty()) {
        // Jobs for drivers that aren't loaded (dropped from the config, or failed to load) are
        // left alone rather than run or deleted.
        std::string placeholders;
        for (std::size_t i = 0; i < drivers_.size(); ++i) {
            placeholders += std::format("{}?{}", i == 0 ? "" : ", ", i + 2);
        }
        pending_jobs_.emplace(db_.handle(),
                              std::format("SELECT content_id, driver FROM jobs "
                                          "WHERE status = 'pending' AND driver IN ({}) "
                                          "ORDER BY updated_at, content_id LIMIT ?1",
                                          placeholders));
        // Bindings survive reset(), so these are set once.
        pending_jobs_->bind(1, kCandidateBatch);
        for (std::size_t i = 0; i < drivers_.size(); ++i) {
            pending_jobs_->bind(static_cast<int>(i + 2), drivers_[i].name);
        }
    }

    // Anything still `running` was cut off when the previous process stopped.
    run(reset_running_);
}

Scheduler::~Scheduler() {
    try {
        shutdown();
    } catch (const std::exception& e) {
        std::println(stderr, "scheduler shutdown: {}", e.what());
    }
}

void Scheduler::load_drivers(const std::vector<fs::path>& exes) {
    for (const fs::path& exe : exes) {
        const std::string label = exe.filename().string();
        const SyncResult described = run_sync(exe, {"describe"}, kDescribeTimeoutMs);
        if (!described.ok) {
            std::println(stderr, "driver {}: describe failed ({}); skipped", label,
                         described.error);
            continue;
        }
        Driver driver;
        try {
            driver = parse_describe(described.out);
        } catch (const std::exception& e) {
            std::println(stderr, "driver {}: bad describe output ({}); skipped", label, e.what());
            continue;
        }
        driver.exe = exe;
        if (std::ranges::any_of(drivers_, [&](const Driver& d) { return d.name == driver.name; })) {
            std::println(stderr, "driver {}: name '{}' is already taken; skipped", label,
                         driver.name);
            continue;
        }

        const SyncResult inited = run_sync(exe, {"init", db_path_.string()}, kInitTimeoutMs);
        if (!inited.ok) {
            std::println(stderr, "driver {}: init failed ({}); skipped", label, inited.error);
            continue;
        }

        std::string patterns;
        for (const std::string& p : driver.mime) {
            patterns += (patterns.empty() ? "" : " ") + p;
        }
        std::println("driver {} v{} loaded from {} ({})", driver.name, driver.version, label,
                     patterns);
        drivers_.push_back(std::move(driver));
    }
}

void Scheduler::enqueue(std::int64_t content_id, const std::string& mime) {
    for (const Driver& driver : drivers_) {
        if (std::ranges::none_of(driver.mime,
                                 [&](const std::string& p) { return mime_matches(p, mime); })) {
            continue;
        }
        insert_job_.bind(1, content_id);
        insert_job_.bind(2, driver.name);
        insert_job_.bind(3, driver.version);
        run(insert_job_);
    }
}

void Scheduler::pump() {
    if (!pending_jobs_ || running_.size() >= max_running_) {
        return;
    }
    // Read the candidates out first; start() writes to the jobs table.
    std::vector<std::pair<std::int64_t, std::string>> candidates;
    while (pending_jobs_->executeStep()) {
        candidates.emplace_back(pending_jobs_->getColumn(0).getInt64(),
                                pending_jobs_->getColumn(1).getString());
    }
    pending_jobs_->reset();

    for (const auto& [content_id, name] : candidates) {
        if (running_.size() >= max_running_) {
            break;
        }
        const auto driver =
            std::ranges::find_if(drivers_, [&](const Driver& d) { return d.name == name; });
        start(*driver, content_id);
    }
}

void Scheduler::start(const Driver& driver, std::int64_t content_id) {
    const std::vector<FileRecord> files = db_.files_for_content(content_id);
    if (files.empty()) {
        // Content is deleted with its last file, so this shouldn't happen.
        set_status(driver, content_id, "failed", 0, "no file holds this content");
        return;
    }

    for (const FileRecord& rec : files) {
        // Hold the file open for the run: fstat on this fd at the end shows whether the bytes
        // changed, even if the file is renamed in the meantime.
        const fs::path path = watch_dir_ / rec.path;
        UniqueFd file(::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC));
        struct stat st{};
        if (!file || ::fstat(file.get(), &st) != 0 || !stat_matches(st, rec)) {
            continue; // being written or replaced; its event will update the database
        }

        UniqueFd output = make_memfd("driver-output");
        Child child;
        try {
            child = spawn(driver.exe,
                          {"run", db_path_.string(), std::to_string(content_id), path.string()},
                          output.get(), output.get());
        } catch (const std::system_error& e) {
            std::println(stderr, "job {} {}: {}", driver.name, content_id, e.what());
            set_status(driver, content_id, "failed", 0, e.what());
            return;
        }

        mark_running_.bind(1, content_id);
        mark_running_.bind(2, driver.name);
        mark_running_.bind(3, driver.version);
        run(mark_running_);

        std::println("job {} {} started: {}", driver.name, content_id, rec.path);
        running_.push_back({
            .driver = &driver,
            .content_id = content_id,
            .pid = child.pid,
            .pidfd = std::move(child.pidfd),
            .output = std::move(output),
            .file = std::move(file),
            .snapshot = rec,
            .path = path,
            .deadline = Clock::now() + kRunTimeout,
        });
        return;
    }
    // Every copy is mid-change: leave the job pending for a later pump.
}

void Scheduler::add_poll_fds(std::vector<pollfd>& fds) const {
    for (const Running& job : running_) {
        fds.push_back({.fd = job.pidfd.get(), .events = POLLIN, .revents = 0});
    }
}

int Scheduler::timeout_ms() const {
    std::optional<Clock::time_point> earliest;
    for (const Running& job : running_) {
        if (!job.timed_out && (!earliest || job.deadline < *earliest)) {
            earliest = job.deadline;
        }
    }
    if (!earliest) {
        return -1; // nothing to wait for but exits, which the pidfds report
    }
    const auto ms = std::chrono::ceil<std::chrono::milliseconds>(*earliest - Clock::now()).count();
    return static_cast<int>(std::clamp<std::int64_t>(ms, 0, INT_MAX));
}

void Scheduler::on_poll(const std::vector<pollfd>& fds) {
    const auto now = Clock::now();
    for (Running& job : running_) {
        if (!job.timed_out && now >= job.deadline) {
            // The pidfd becomes readable once it's dead; it's reaped below or next time.
            job.timed_out = true;
            ::killpg(job.pid, SIGKILL);
        }
    }

    for (const pollfd& p : fds) {
        if ((p.revents & (POLLIN | POLLHUP)) == 0) {
            continue;
        }
        const auto it =
            std::ranges::find_if(running_, [&](const Running& j) { return j.pidfd.get() == p.fd; });
        if (it == running_.end()) {
            continue; // not one of ours (inotify, signalfd)
        }
        const auto [code, status] = reap(it->pidfd);
        finish(*it, code, status);
        running_.erase(it);
    }

    pump();
}

void Scheduler::finish(const Running& job, int code, int status) {
    const Driver& driver = *job.driver;

    job_attempts_.bind(1, job.content_id);
    job_attempts_.bind(2, driver.name);
    const bool exists = job_attempts_.executeStep();
    std::int64_t attempts = exists ? job_attempts_.getColumn(0).getInt64() : 0;
    job_attempts_.reset();
    if (!exists) {
        // The content was deleted while the driver ran, and its jobs with it.
        std::println("job {} {}: content was removed while running; result ignored", driver.name,
                     job.content_id);
        return;
    }

    struct stat st{};
    if (::fstat(job.file.get(), &st) != 0 || !stat_matches(st, job.snapshot)) {
        // The driver may have read a mix of old and new bytes. If those bytes are now different
        // content, this content is still held elsewhere (or the job would be gone): rerun it.
        set_status(driver, job.content_id, "pending", attempts, std::nullopt);
        std::println("job {} {}: input changed while running; requeued", driver.name,
                     job.content_id);
        return;
    }

    if (!job.timed_out && succeeded(code, status)) {
        set_status(driver, job.content_id, "done", attempts, std::nullopt);
        std::println("job {} {} done", driver.name, job.content_id);
        return;
    }

    std::string error = job.timed_out ? std::format("timed out after {}s", kRunTimeout.count())
                                      : exit_text(code, status);
    if (const std::string tail = read_tail(job.output, kErrorTailBytes); !tail.empty()) {
        error += ": " + tail;
    }
    ++attempts;
    const bool give_up = attempts >= kMaxAttempts;
    set_status(driver, job.content_id, give_up ? "failed" : "pending", attempts, error);
    std::println(stderr, "job {} {} failed (attempt {}/{}{}): {}", driver.name, job.content_id,
                 attempts, kMaxAttempts, give_up ? ", giving up" : "", error);
}

void Scheduler::set_status(const Driver& driver, std::int64_t content_id, const char* status,
                           std::int64_t attempts, const std::optional<std::string>& error) {
    set_status_.bind(1, content_id);
    set_status_.bind(2, driver.name);
    set_status_.bind(3, status);
    set_status_.bind(4, attempts);
    if (error) {
        set_status_.bind(5, *error);
    } else {
        set_status_.bind(5); // NULL
    }
    run(set_status_);
}

void Scheduler::shutdown() {
    if (running_.empty()) {
        return;
    }
    std::println("stopping {} running driver(s)", running_.size());
    for (const Running& job : running_) {
        ::killpg(job.pid, SIGTERM);
    }
    const auto deadline = Clock::now() + std::chrono::milliseconds(kShutdownGraceMs);
    for (const Running& job : running_) {
        const auto left = std::chrono::ceil<std::chrono::milliseconds>(deadline - Clock::now());
        pollfd p{.fd = job.pidfd.get(), .events = POLLIN, .revents = 0};
        if (::poll(&p, 1, static_cast<int>(std::max<std::int64_t>(left.count(), 0))) <= 0) {
            ::killpg(job.pid, SIGKILL);
        }
        reap(job.pidfd);
    }
    running_.clear();
    // Interrupted, not failed: they run again, without counting an attempt.
    run(reset_running_);
}

} // namespace indexer
