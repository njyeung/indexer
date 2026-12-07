package main

import (
	"errors"
	"io"
	"io/fs"
	"log"
	"net/http"
	"os"
	"path"
	"strings"
	"syscall"

	"golang.org/x/sys/unix"
)

// The routes that change the watched tree: upload and delete a file, create and delete a directory,
// and move either.
// Nothing here touches the database. The indexer sees each change through inotify, like a change
// made any other way, and the database catches up on its own.
//
// Like the read routes, these go through `root` and never through a symlink. Nothing is ever
// replaced: there's no editing, so a path that's taken is a 409.

var errIsDir = errors.New("is a directory; use DELETE /api/dir")

type created struct {
	Path string `json:"path"`
	Size *int64 `json:"size,omitempty"` // files only
}

// PUT /api/file?path=<file>: the request body, as a new file. Its directory must already exist.
//
// The file is created at its final path with O_EXCL, so it never replaces anything, even with two
// uploads racing for the same name. The indexer only reads a file once it's closed after writing,
// so it hashes the whole upload once. An upload that fails part way is deleted, and a 201 means the
// file has been synced to disk.
func (a *api) handleUpload(w http.ResponseWriter, r *http.Request) {
	p, ok := mutationParam(w, r, "path")
	if !ok {
		return
	}
	if err := a.checkParent(p); err != nil {
		mutateError(w, "upload "+p, err)
		return
	}
	f, err := a.root.OpenFile(p, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
	if err != nil {
		mutateError(w, "upload "+p, err)
		return
	}
	body := &readErrTracker{r: r.Body}
	n, err := io.Copy(f, body)
	if err == nil {
		err = f.Sync()
	}
	if cerr := f.Close(); err == nil {
		err = cerr
	}
	if err != nil {
		if rerr := a.root.Remove(p); rerr != nil && !errors.Is(rerr, fs.ErrNotExist) {
			log.Printf("server: upload %s: removing the partial file: %v", p, rerr)
		}
		if body.err != nil { // the client went away, or sent less than it said it would
			http.Error(w, "upload interrupted", http.StatusBadRequest)
			return
		}
		mutateError(w, "upload "+p, err)
		return
	}
	writeJSONStatus(w, http.StatusCreated, created{Path: p, Size: &n})
}

// DELETE /api/file?path=<file>: deletes a file, or a symlink (the link, not what it points to).
// A directory is refused; DELETE /api/dir removes those.
func (a *api) handleDeleteFile(w http.ResponseWriter, r *http.Request) {
	p, ok := mutationParam(w, r, "path")
	if !ok {
		return
	}
	if err := a.checkParent(p); err != nil {
		mutateError(w, "delete "+p, err)
		return
	}
	info, err := a.root.Lstat(p)
	if err == nil && info.IsDir() {
		err = errIsDir
	}
	if err == nil {
		err = a.root.Remove(p)
	}
	if err != nil {
		mutateError(w, "delete "+p, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// POST /api/dir?path=<dir>: creates a directory. Its parent must already exist.
func (a *api) handleMkdir(w http.ResponseWriter, r *http.Request) {
	p, ok := mutationParam(w, r, "path")
	if !ok {
		return
	}
	err := a.checkParent(p)
	if err == nil {
		err = a.root.Mkdir(p, 0o755)
	}
	if err != nil {
		mutateError(w, "mkdir "+p, err)
		return
	}
	writeJSONStatus(w, http.StatusCreated, created{Path: p})
}

// DELETE /api/dir?path=<dir>[&recursive=1]: deletes a directory. It must be empty unless
// recursive=1, which deletes everything in it too. Symlinks inside are removed, not followed. The
// watched directory itself can't be deleted, since path can't be empty.
func (a *api) handleRmdir(w http.ResponseWriter, r *http.Request) {
	p, ok := mutationParam(w, r, "path")
	if !ok {
		return
	}
	err := a.checkDirPath(p) // p and everything above it: real directories, not symlinks
	if err == nil {
		if r.URL.Query().Get("recursive") == "1" {
			err = a.root.RemoveAll(p)
		} else {
			err = a.root.Remove(p)
		}
	}
	if err != nil {
		mutateError(w, "rmdir "+p, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// POST /api/move?from=<path>&to=<path>: moves or renames a file, directory or symlink. The
// destination's directory must already exist, and nothing may be at the destination itself.
//
// os.Root.Rename would replace a file at the destination, so this calls renameat2 with
// RENAME_NOREPLACE on the two parent directories, opened through `root`: the kernel refuses an
// existing destination atomically. Both names are single path elements, and a symlink being moved
// is renamed, not followed. The indexer sees the rename as a move and updates its paths, keeping
// every hash and driver result.
func (a *api) handleMove(w http.ResponseWriter, r *http.Request) {
	from, ok := mutationParam(w, r, "from")
	if !ok {
		return
	}
	to, ok := mutationParam(w, r, "to")
	if !ok {
		return
	}
	// The kernel refuses this too, but with an EINVAL that could mean other things.
	if to == from || strings.HasPrefix(to, from+"/") {
		http.Error(w, "can't move a path into itself", http.StatusBadRequest)
		return
	}
	what := "move " + from + " to " + to
	fromDir, err := a.openParent(from)
	if err != nil {
		mutateError(w, what, err)
		return
	}
	defer fromDir.Close()
	toDir, err := a.openParent(to)
	if err != nil {
		mutateError(w, what, err)
		return
	}
	defer toDir.Close()
	err = unix.Renameat2(int(fromDir.Fd()), path.Base(from), int(toDir.Fd()), path.Base(to),
		unix.RENAME_NOREPLACE)
	if err != nil {
		mutateError(w, what, err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// openParent opens the directory `p` is in, after checking it's reached without symlinks.
func (a *api) openParent(p string) (*os.File, error) {
	if err := a.checkParent(p); err != nil {
		return nil, err
	}
	return a.root.Open(path.Dir(p))
}

// mutationParam returns the query parameter `name`, or answers 400 if it's missing or not a clean
// relative path.
func mutationParam(w http.ResponseWriter, r *http.Request, name string) (string, bool) {
	p := r.URL.Query().Get(name)
	if p == "" {
		http.Error(w, "missing ?"+name+"=", http.StatusBadRequest)
		return "", false
	}
	if !fs.ValidPath(p) {
		http.Error(w, "path must be relative to the watched directory, without '.' or '..'",
			http.StatusBadRequest)
		return "", false
	}
	return p, true
}

// checkParent fails unless the directory `p` is in is a directory, reached without symlinks.
func (a *api) checkParent(p string) error {
	if dir := path.Dir(p); dir != "." {
		return a.checkDirPath(dir)
	}
	return nil
}

func mutateError(w http.ResponseWriter, what string, err error) {
	switch {
	case errors.Is(err, fs.ErrNotExist):
		http.Error(w, "no such file or directory", http.StatusNotFound)
	case errors.Is(err, syscall.ENOTEMPTY): // before ErrExist, which it also counts as
		http.Error(w, "directory isn't empty; add recursive=1 to delete what's in it",
			http.StatusConflict)
	case errors.Is(err, fs.ErrExist):
		http.Error(w, "already exists", http.StatusConflict)
	case errors.Is(err, errIsDir):
		http.Error(w, err.Error(), http.StatusConflict)
	case errors.Is(err, syscall.EXDEV):
		http.Error(w, "can't move between filesystems", http.StatusBadRequest)
	case errors.Is(err, errSymlink), errors.Is(err, errNotDir), errors.Is(err, syscall.ENAMETOOLONG),
		errors.Is(err, syscall.ENOTDIR):
		http.Error(w, err.Error(), http.StatusBadRequest)
	case errors.Is(err, fs.ErrPermission), errors.Is(err, syscall.EROFS):
		http.Error(w, "permission denied", http.StatusForbidden)
	case errors.Is(err, syscall.ENOSPC), errors.Is(err, syscall.EDQUOT):
		http.Error(w, "out of disk space", http.StatusInsufficientStorage)
	default:
		serverError(w, what, err)
	}
}

// readErrTracker remembers a failure reading the request body, to tell a client that went away
// from a disk that couldn't take the data.
type readErrTracker struct {
	r   io.Reader
	err error
}

func (t *readErrTracker) Read(b []byte) (int, error) {
	n, err := t.r.Read(b)
	if err != nil && err != io.EOF {
		t.err = err
	}
	return n, err
}
