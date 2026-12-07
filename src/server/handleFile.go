package main

import (
	"errors"
	"io/fs"
	"mime"
	"net/http"
	"os"
	"path"
)

var errNotFile = errors.New("not a regular file")

// GET /api/file?path=<file relative to the watched directory>[&download=1]: the file's bytes, read
// straight from the filesystem. Range requests (one or several ranges, with If-Range),
// conditional requests and HEAD are handled by http.ServeContent. The Content-Type comes from the
// extension, or from sniffing the first bytes when there's no extension.
//
// Like /api/list, it never goes through a symlink, and a file that is a symlink is refused too.
//
// The files are whatever was uploaded over WebDAV, and they're served from the same origin as the
// API. So the response is sandboxed: an HTML or SVG file still renders, but its scripts run in an
// opaque origin and can't call the API. With download=1 the browser saves the file instead.
func (a *api) handleFile(w http.ResponseWriter, r *http.Request) {
	p := r.URL.Query().Get("path")
	if p == "" {
		http.Error(w, "missing ?path=", http.StatusBadRequest)
		return
	}
	if !fs.ValidPath(p) {
		http.Error(w, "path must be relative to the watched directory, without '.' or '..'",
			http.StatusBadRequest)
		return
	}

	f, info, err := a.openFile(p)
	if err != nil {
		fileError(w, p, err)
		return
	}
	defer f.Close()

	h := w.Header()
	h.Set("X-Content-Type-Options", "nosniff")
	h.Set("Content-Security-Policy", "sandbox")
	// Files change under us, so have the browser revalidate; ServeContent answers with 304 when
	// the modification time still matches.
	h.Set("Cache-Control", "no-cache")
	if r.URL.Query().Get("download") == "1" {
		h.Set("Content-Disposition",
			mime.FormatMediaType("attachment", map[string]string{"filename": info.Name()}))
	}
	http.ServeContent(w, r, info.Name(), info.ModTime(), f)
}

// openFile opens the regular file at `p`, failing if it or any directory above it is a symlink.
// The file is checked by lstat before it's opened and by fstat after, and both have to describe
// the same file, so swapping in a symlink in between can't get one followed.
func (a *api) openFile(p string) (*os.File, fs.FileInfo, error) {
	if dir := path.Dir(p); dir != "." {
		if err := a.checkDirPath(dir); err != nil {
			return nil, nil, err
		}
	}
	before, err := a.root.Lstat(p)
	if err != nil {
		return nil, nil, err
	}
	if before.Mode()&fs.ModeSymlink != 0 {
		return nil, nil, errSymlink
	}
	if !before.Mode().IsRegular() {
		return nil, nil, errNotFile
	}
	f, err := a.root.Open(p)
	if err != nil {
		return nil, nil, err
	}
	after, err := f.Stat()
	if err != nil {
		f.Close()
		return nil, nil, err
	}
	if !os.SameFile(before, after) {
		f.Close()
		return nil, nil, fs.ErrNotExist // replaced while we looked; treat it as gone
	}
	return f, after, nil
}

func fileError(w http.ResponseWriter, p string, err error) {
	switch {
	case errors.Is(err, fs.ErrNotExist):
		http.Error(w, "no such file", http.StatusNotFound)
	case errors.Is(err, errSymlink), errors.Is(err, errNotDir), errors.Is(err, errNotFile):
		http.Error(w, err.Error(), http.StatusBadRequest)
	case errors.Is(err, fs.ErrPermission):
		http.Error(w, "permission denied", http.StatusForbidden)
	default:
		serverError(w, "file "+p, err)
	}
}
