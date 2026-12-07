// Package web serves the frontend (src/web), built into dist/ and embedded in the binary. The build
// runs before the server's (see CMakeLists.txt); dist/ isn't checked in, so a bare `go build`
// needs `npm run build` in src/web first.
package web

import (
	"embed"
	"io/fs"
	"net/http"
	"strings"
)

//go:embed all:dist
var dist embed.FS

// Routes adds the frontend's pages and assets:
//
//   - GET /browse/... is the app, for any path below it: the app reads the path itself.
//   - GET /static/... are the built assets. Their names carry a content hash, so they're cached
//     for good.
//   - GET / sends the browser to /browse/.
func Routes(mux *http.ServeMux) {
	files, err := fs.Sub(dist, "dist")
	if err != nil {
		panic(err)
	}
	index, err := fs.ReadFile(files, "index.html")
	if err != nil {
		panic("web: index.html missing from the embedded build: " + err.Error())
	}

	mux.HandleFunc("GET /browse/", func(w http.ResponseWriter, r *http.Request) {
		h := w.Header()
		h.Set("Content-Type", "text/html; charset=utf-8")
		h.Set("Cache-Control", "no-cache")
		h.Set("X-Content-Type-Options", "nosniff")
		h.Set("Content-Security-Policy", "default-src 'self'; style-src 'self' 'unsafe-inline'; "+
			"img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
		w.Write(index)
	})

	assets := http.FileServerFS(files)
	mux.HandleFunc("GET /static/", func(w http.ResponseWriter, r *http.Request) {
		if strings.HasSuffix(r.URL.Path, "/") {
			http.NotFound(w, r) // no directory listings
			return
		}
		w.Header().Set("Cache-Control", "public, max-age=31536000, immutable")
		assets.ServeHTTP(w, r)
	})

	mux.HandleFunc("GET /{$}", func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, "/browse/", http.StatusFound)
	})
}
