// Package main is the indexer's HTTP backend. It is built with -buildmode=c-archive and linked into
// the indexer, whose main.cpp starts and stops it through the two exported functions below. The
// server runs on its own goroutines; the C++ event loop never calls into it except to start and
// stop it.
package main

/*
#include <stddef.h>
#include <stdint.h>

// These types end up in the generated header, for the indexer to fill in. Everything is copied
// into Go memory before IndexerServerStart returns, so it only has to live for the call.

// A loaded driver, as its `describe` reported it.
typedef struct {
    const char* name;
    int64_t version;
    const char* const* mime; // MIME patterns, as describe printed them
    size_t mime_count;
} IndexerDriver;

typedef struct {
    const char* listen;    // host:port
    const char* database;  // absolute path of the SQLite database
    const char* watch_dir; // absolute, canonical path of the indexed tree
    const IndexerDriver* drivers; // in config order
    size_t driver_count;
} IndexerServerConfig;
*/
import "C"

import (
	"context"
	"database/sql"
	"errors"
	"log"
	"net"
	"net/http"
	"os"
	"sync"
	"time"
	"unsafe"
)

// What the indexer told us at startup. Read-only after IndexerServerStart.
type Config struct {
	Listen   string
	Database string
	WatchDir string
	Drivers  []driver // the ones that loaded; each owns the tables named after it
}

type driver struct {
	Name    string   `json:"name"`
	Version int64    `json:"version"`
	Mime    []string `json:"mime"`
}

// Copies the indexer's config out of C memory.
func goConfig(c *C.IndexerServerConfig) Config {
	cfg := Config{
		Listen:   C.GoString(c.listen),
		Database: C.GoString(c.database),
		WatchDir: C.GoString(c.watch_dir),
		Drivers:  make([]driver, 0, c.driver_count),
	}
	for _, d := range unsafe.Slice(c.drivers, c.driver_count) {
		mime := make([]string, 0, d.mime_count)
		for _, m := range unsafe.Slice(d.mime, d.mime_count) {
			mime = append(mime, C.GoString(m))
		}
		cfg.Drivers = append(cfg.Drivers,
			driver{Name: C.GoString(d.name), Version: int64(d.version), Mime: mime})
	}
	return cfg
}

var (
	mu     sync.Mutex
	server *http.Server
	db     *sql.DB
	root   *os.Root      // the watched directory; every filesystem access goes through it
	done   chan struct{} // closed when Serve returns
)

// IndexerServerStart binds cfg->listen and serves on it in the background. The bind happens before it
// returns, so a port that's taken is reported here rather than lost in a goroutine. Returns NULL on
// success, or an error message the caller must free().
//
//export IndexerServerStart
func IndexerServerStart(c *C.IndexerServerConfig) *C.char {
	mu.Lock()
	defer mu.Unlock()
	if server != nil {
		return C.CString("server already started")
	}

	cfg := goConfig(c)
	var err error
	if db, err = openDB(cfg.Database); err != nil {
		return C.CString("opening database: " + err.Error())
	}
	if root, err = os.OpenRoot(cfg.WatchDir); err != nil {
		closeResources()
		return C.CString(err.Error())
	}
	ln, err := net.Listen("tcp", cfg.Listen)
	if err != nil {
		closeResources()
		return C.CString(err.Error())
	}

	server = &http.Server{
		Handler:           routes(cfg, db, root),
		ReadHeaderTimeout: 10 * time.Second,
	}
	done = make(chan struct{})
	go func(s *http.Server, done chan<- struct{}) {
		defer close(done)
		if err := s.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
			log.Printf("server: %v", err)
		}
	}(server, done)
	return nil
}

// IndexerServerStop stops accepting connections, gives in-flight requests up to `timeoutMs` to
// finish, then closes whatever is left. Safe to call if the server never started.
//
//export IndexerServerStop
func IndexerServerStop(timeoutMs C.int) {
	mu.Lock()
	defer mu.Unlock()
	if server == nil {
		return
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(timeoutMs)*time.Millisecond)
	defer cancel()
	if err := server.Shutdown(ctx); err != nil {
		server.Close()
	}
	<-done
	closeResources()
	server = nil
}

func closeResources() {
	if root != nil {
		root.Close()
		root = nil
	}
	if db != nil {
		db.Close()
		db = nil
	}
}

// Required by -buildmode=c-archive; never called.
func main() {}
