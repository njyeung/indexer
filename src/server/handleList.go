package main

import (
	"context"
	"errors"
	"io/fs"
	"log"
	"net/http"
	"slices"
	"strings"
	"time"

	"indexer/server/drivers"
)

type listing struct {
	Path    string  `json:"path"` // relative to the watched directory; "" is the top
	Entries []entry `json:"entries"`
}

type entry struct {
	Name  string `json:"name"`
	Type  string `json:"type"`           // file, dir, symlink or other
	Size  *int64 `json:"size,omitempty"` // files only
	Mtime string `json:"mtime"`          // RFC 3339, UTC
	// Files only, once the thumbnail driver has made one. From the database, so it lags the disk.
	Thumbnail *string `json:"thumbnail,omitempty"`
}

// GET /api/list?path=<directory relative to the watched directory>: what's in one directory, read
// straight from the filesystem, sorted by name. Omit path, or leave it empty, for the top.
//
// Every path goes through `root`, an os.Root on the watched directory, which refuses anything
// that would leave it, by ".." or by a symlink, even if the tree changes under us. Like the
// indexer, it never goes through a symlink: one is listed as a symlink but can't be opened.
func (a *api) handleList(w http.ResponseWriter, r *http.Request) {
	path := r.URL.Query().Get("path")
	dir := path
	if dir == "" {
		dir = "."
	}
	// Rejects "..", ".", absolute paths, empty elements and trailing slashes, so a bad path gets a
	// clear 400 rather than whatever error the filesystem gives.
	if !fs.ValidPath(dir) {
		http.Error(w, "path must be relative to the watched directory, without '.' or '..'",
			http.StatusBadRequest)
		return
	}
	if err := a.checkDirPath(path); err != nil {
		listError(w, path, err)
		return
	}

	f, err := a.root.Open(dir)
	if err != nil {
		listError(w, path, err)
		return
	}
	defer f.Close()
	dirents, err := f.ReadDir(-1)
	if err != nil {
		listError(w, path, err)
		return
	}

	out := listing{Path: path, Entries: make([]entry, 0, len(dirents))}
	for _, d := range dirents {
		info, err := d.Info() // lstat: a symlink is described, not followed
		if err != nil {
			continue // removed since ReadDir
		}
		e := entry{Name: d.Name(), Mtime: info.ModTime().UTC().Format(time.RFC3339Nano)}
		switch mode := info.Mode(); {
		case mode.IsRegular():
			e.Type = "file"
			size := info.Size()
			e.Size = &size
		case mode.IsDir():
			e.Type = "dir"
		case mode&fs.ModeSymlink != 0:
			e.Type = "symlink"
		default:
			e.Type = "other"
		}
		out.Entries = append(out.Entries, e)
	}
	slices.SortFunc(out.Entries, func(a, b entry) int { return strings.Compare(a.Name, b.Name) })
	a.addThumbnails(r.Context(), path, out.Entries)
	writeJSON(w, out)
}

// addThumbnails fills in each file's thumbnail URL, if the thumbnail driver is loaded. The listing
// comes from disk and stands on its own, so a database error only costs the thumbnails.
func (a *api) addThumbnails(ctx context.Context, dir string, entries []entry) {
	if !a.loaded("thumbnail") {
		return
	}
	paths := []string{}
	idx := map[string]int{}
	for i, e := range entries {
		if e.Type != "file" {
			continue
		}
		p := e.Name
		if dir != "" {
			p = dir + "/" + e.Name
		}
		paths = append(paths, p)
		idx[p] = i
	}
	urls, err := drivers.ThumbnailURLs(ctx, a.db, paths)
	if err != nil {
		log.Printf("server: list %s: thumbnails: %v", dir, err)
		return
	}
	for p, url := range urls {
		entries[idx[p]].Thumbnail = &url
	}
}

var (
	errSymlink = errors.New("path goes through a symlink")
	errNotDir  = errors.New("not a directory")
)

// checkDirPath fails if any element of `path` is a symlink or isn't a directory.
func (a *api) checkDirPath(path string) error {
	if path == "" {
		return nil
	}
	elems := strings.Split(path, "/")
	for i := range elems {
		info, err := a.root.Lstat(strings.Join(elems[:i+1], "/"))
		if err != nil {
			return err
		}
		if info.Mode()&fs.ModeSymlink != 0 {
			return errSymlink
		}
		if !info.IsDir() {
			return errNotDir
		}
	}
	return nil
}

func listError(w http.ResponseWriter, path string, err error) {
	switch {
	case errors.Is(err, fs.ErrNotExist):
		http.Error(w, "no such directory", http.StatusNotFound)
	case errors.Is(err, errSymlink), errors.Is(err, errNotDir):
		http.Error(w, err.Error(), http.StatusBadRequest)
	case errors.Is(err, fs.ErrPermission):
		http.Error(w, "permission denied", http.StatusForbidden)
	default:
		serverError(w, "list "+path, err)
	}
}
