package main

import (
	"context"
	"database/sql"
	"encoding/hex"
	"errors"
	"fmt"
	"indexer/server/drivers"
	"net/http"
	"time"
)

// How many other paths with the same content to list.
const maxAlsoAt = 100

// GET /api/info?path=<path relative to the watched directory>: everything known about one file,
// with every loaded driver's results for its content.
func (a *api) handleInfo(w http.ResponseWriter, r *http.Request) {
	path := r.URL.Query().Get("path")
	if path == "" {
		http.Error(w, "missing ?path=", http.StatusBadRequest)
		return
	}
	ctx := r.Context()

	info := fileInfo{Path: path, AlsoAt: []string{}, Drivers: map[string]any{}}
	var contentID sql.Null[int64]
	var mtimeNs int64
	var hash []byte
	var mime *string
	err := a.db.QueryRowContext(ctx, `
		SELECT f.size, f.mtime_ns, f.content_id, c.hash, c.mime
		FROM files AS f LEFT JOIN content AS c USING (content_id)
		WHERE f.path = ?`, path).Scan(&info.Size, &mtimeNs, &contentID, &hash, &mime)
	if errors.Is(err, sql.ErrNoRows) {
		http.Error(w, "no such file", http.StatusNotFound)
		return
	}
	if err != nil {
		serverError(w, "file "+path, err)
		return
	}
	info.Mtime = time.Unix(0, mtimeNs).UTC().Format(time.RFC3339Nano)
	if !contentID.Valid {
		writeJSON(w, info)
		return
	}
	c := drivers.Content{ID: contentID.V, Hash: hex.EncodeToString(hash), Mime: mime}
	info.Content = &contentInfo{ID: c.ID, Hash: c.Hash, Mime: c.Mime}

	if info.AlsoAt, err = queryStrings(ctx, a.db, `
		SELECT path FROM files WHERE content_id = ? AND path != ? ORDER BY path LIMIT ?`,
		c.ID, path, maxAlsoAt); err != nil {
		serverError(w, "file "+path, err)
		return
	}
	for _, d := range a.cfg.Drivers {
		drv, ok := drivers.Lookup(d.Name)
		if !ok {
			continue
		}
		data, err := drv.Load(ctx, a.db, c)
		if err != nil {
			serverError(w, fmt.Sprintf("file %s: %s", path, d.Name), err)
			return
		}
		if data != nil {
			info.Drivers[d.Name] = data
		}
	}
	writeJSON(w, info)
}

func queryStrings(ctx context.Context, db *sql.DB, query string, args ...any) ([]string, error) {
	rows, err := db.QueryContext(ctx, query, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := []string{}
	for rows.Next() {
		var s string
		if err := rows.Scan(&s); err != nil {
			return nil, err
		}
		out = append(out, s)
	}
	return out, rows.Err()
}
