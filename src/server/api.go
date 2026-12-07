package main

import (
	"database/sql"
	"encoding/json"
	"log"
	"net/http"
	"os"
	"slices"

	"indexer/server/drivers"
	"indexer/server/web"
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
	mux.HandleFunc("GET /api/info", a.handleInfo)
	mux.HandleFunc("GET /api/list", a.handleList)
	mux.HandleFunc("GET /api/file", a.handleFile)
	mux.HandleFunc("PUT /api/file", a.handleUpload)
	mux.HandleFunc("DELETE /api/file", a.handleDeleteFile)
	mux.HandleFunc("POST /api/dir", a.handleMkdir)
	mux.HandleFunc("DELETE /api/dir", a.handleRmdir)
	mux.HandleFunc("POST /api/move", a.handleMove)
	mux.HandleFunc("GET /api/search", a.handleSearch)
	for _, d := range cfg.Drivers {
		if drv, ok := drivers.Lookup(d.Name); ok && drv.Routes != nil {
			drv.Routes(mux, db)
		}
	}
	web.Routes(mux)
	return mux
}

// loaded reports whether the indexer loaded the driver called `name`.
func (a *api) loaded(name string) bool {
	return slices.ContainsFunc(a.cfg.Drivers, func(d driver) bool { return d.Name == name })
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
	writeJSONStatus(w, http.StatusOK, v)
}

func writeJSONStatus(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	if err := json.NewEncoder(w).Encode(v); err != nil {
		log.Printf("server: writing response: %v", err)
	}
}

// Logs the error and sends a 500 without its details.
func serverError(w http.ResponseWriter, what string, err error) {
	log.Printf("server: %s: %v", what, err)
	http.Error(w, "internal error", http.StatusInternalServerError)
}
