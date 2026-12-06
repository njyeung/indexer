package main

import (
	"database/sql"
	"net/url"

	// Built with the libsqlite3 tag, so it calls the SQLite already linked into the indexer (the
	// SQLiteCpp amalgamation, with FTS5) rather than bringing a second copy.
	_ "github.com/mattn/go-sqlite3"
)

// openDB opens the indexer's database read-only: the indexer and the drivers are the only
// writers. It must already exist; the indexer creates it before starting the server.
func openDB(path string) (*sql.DB, error) {
	// A file: URI, so SQLite honours mode=ro. go-sqlite3 opens with SQLITE_OPEN_CREATE, which
	// mode=ro overrides, so a wrong path is an error rather than a new empty file. In WAL mode a
	// reader rarely waits, but a checkpoint can hold it up briefly.
	u := url.URL{Scheme: "file", Path: path, RawQuery: "mode=ro&_busy_timeout=5000"}
	db, err := sql.Open("sqlite3", u.String())
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(8)
	if err := db.Ping(); err != nil {
		db.Close()
		return nil, err
	}
	return db, nil
}
