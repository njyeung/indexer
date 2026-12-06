#pragma once

#include "config.hpp"
#include "scheduler.hpp"

#include <span>

namespace indexer {

// The web backend (the Go package in src/server, linked in as a static archive). Constructing it
// binds cfg.listen and starts serving in the background on Go's own threads; destroying it stops
// the server, giving in-flight requests a moment to finish. Only one may exist at a time.
//
// The Go runtime starts its threads before main, so the process must block any signal it means
// to handle itself (as main.cpp does for its signalfd) in a constructor that runs before Go's.
class WebServer {
  public:
    // `drivers` are the ones that loaded; the server copies what it needs, so neither argument
    // has to outlive the call. Throws std::runtime_error if the server can't start, such as when
    // the port is taken.
    WebServer(const Config& cfg, std::span<const Driver> drivers);
    ~WebServer();
    WebServer(const WebServer&) = delete;
    WebServer& operator=(const WebServer&) = delete;
};

} // namespace indexer
