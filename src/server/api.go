package main

import (
	"database/sql"
	"encoding/json"
	"log"
	"net/http"
	"os"

	"indexer/server/drivers"
)

type api struct {
	cfg  Config
	db   *sql.DB
	root *os.Root // the watched directory
}

func routes(cfg Config, db *sql.DB, root *os.Root) http.Handler {
	a := &api{cfg: cfg, db: db, root: root}
	mux := http.NewServeMux()
	mux.HandleFunc("GET /api/drivers", a.handleDrivers)
	mux.HandleFunc("GET /api/file", a.handleFile)
	mux.HandleFunc("GET /api/list", a.handleList)
	for _, d := range cfg.Drivers {
		if drv, ok := drivers.Lookup(d.Name); ok && drv.Routes != nil {
			drv.Routes(mux, db)
		}
	}
	return mux
}

type fileInfo struct {
	Path    string         `json:"path"` // relative to the watched directory
	Size    int64          `json:"size"`
	Mtime   string         `json:"mtime"`   // RFC 3339, UTC
	Content *contentInfo   `json:"content"` // null until the file has been hashed
	AlsoAt  []string       `json:"also_at"` // other paths with the same content
	Drivers map[string]any `json:"drivers"` // each loaded driver's results, by name, once it has some
}

type contentInfo struct {
	ID   int64   `json:"id"`
	Hash string  `json:"hash"` // BLAKE3, hex
	Mime *string `json:"mime"` // null if libmagic couldn't tell
}

func writeJSON(w http.ResponseWriter, v any) {
	w.Header().Set("Content-Type", "application/json")
	if err := json.NewEncoder(w).Encode(v); err != nil {
		log.Printf("server: writing response: %v", err)
	}
}

// Logs the error and sends a 500 without its details.
func serverError(w http.ResponseWriter, what string, err error) {
	log.Printf("server: %s: %v", what, err)
	http.Error(w, "internal error", http.StatusInternalServerError)
}
