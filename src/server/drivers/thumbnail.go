package drivers

import (
	"bytes"
	"context"
	"database/sql"
	"encoding/hex"
	"encoding/json"
	"errors"
	"log"
	"net/http"
	"time"
)

// The thumbnail driver: a WebP preview of every image and video. The image itself is served by its
// own endpoint, addressed by content hash, so it's cached by the browser and kept out of the JSON.

type thumbnail struct {
	URL    string `json:"url"`
	Width  int64  `json:"width" db:"width"`
	Height int64  `json:"height" db:"height"`
	Mime   string `json:"mime" db:"mime"`
}

func thumbnailURL(hash string) string { return "/api/thumbnail/" + hash }

func init() {
	register("thumbnail", Driver{
		Load: func(ctx context.Context, db *sql.DB, c Content) (any, error) {
			t, err := selectOne[thumbnail](ctx, db,
				"SELECT %s FROM thumbnail WHERE content_id = ?", c.ID)
			if t == nil || err != nil {
				return nil, err
			}
			t.URL = thumbnailURL(c.Hash)
			return t, nil
		},
		Routes: func(mux *http.ServeMux, db *sql.DB) {
			mux.HandleFunc("GET /api/thumbnail/{hash}", func(w http.ResponseWriter, r *http.Request) {
				serveThumbnail(w, r, db)
			})
		},
	})
}

// ThumbnailURLs returns the thumbnail URL of each of `paths` (relative to the watched directory)
// that has one, keyed by path, in one query. Only call it if the thumbnail driver is loaded, since
// its table may not exist otherwise.
func ThumbnailURLs(ctx context.Context, db *sql.DB, paths []string) (map[string]string, error) {
	out := map[string]string{}
	if len(paths) == 0 {
		return out, nil
	}
	list, err := json.Marshal(paths)
	if err != nil {
		return nil, err
	}
	// Each path is looked up by the primary key, so this costs the same at the top of a large tree
	// as anywhere else.
	rows, err := db.QueryContext(ctx, `
		SELECT f.path, c.hash
		FROM files AS f JOIN content AS c USING (content_id) JOIN thumbnail AS t USING (content_id)
		WHERE f.path IN (SELECT value FROM json_each(?))`, string(list))
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	for rows.Next() {
		var path string
		var hash []byte
		if err := rows.Scan(&path, &hash); err != nil {
			return nil, err
		}
		out[path] = thumbnailURL(hex.EncodeToString(hash))
	}
	return out, rows.Err()
}

// A content hash always names the same bytes, and so the same thumbnail: it can be cached forever.
func serveThumbnail(w http.ResponseWriter, r *http.Request, db *sql.DB) {
	hash, err := hex.DecodeString(r.PathValue("hash"))
	if err != nil || len(hash) != 32 {
		http.Error(w, "not a content hash", http.StatusBadRequest)
		return
	}
	var mime string
	var data []byte
	err = db.QueryRowContext(r.Context(), `
		SELECT t.mime, t.data FROM thumbnail AS t JOIN content AS c USING (content_id)
		WHERE c.hash = ?`, hash).Scan(&mime, &data)
	if errors.Is(err, sql.ErrNoRows) {
		http.Error(w, "no thumbnail", http.StatusNotFound)
		return
	}
	if err != nil {
		log.Printf("server: thumbnail: %v", err)
		http.Error(w, "database error", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", mime)
	w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
	w.Header().Set("ETag", `"`+r.PathValue("hash")+`"`)
	http.ServeContent(w, r, "", time.Time{}, bytes.NewReader(data))
}
