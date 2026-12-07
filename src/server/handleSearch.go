package main

import (
	"database/sql"
	"fmt"
	"io/fs"
	"log"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"time"

	"indexer/server/drivers"
)

const (
	defaultSearchLimit = 100
	maxSearchLimit     = 1000
	maxSearchTerms     = 16
)

// A place a search term can match, and how much a match there counts for when ranking. `match` is
// an SQL expression over the file `f`, true when it matches the LIKE pattern put in for {t}.
// Driver tables are looked up by content_id, their primary key (or its prefix), so each check is a
// single index probe per file.
type searchField struct {
	name   string // as listed in a result's "matched"
	driver string // the driver whose tables it reads, or "" for the files table
	weight int
	match  string
}

// basename(f.path): rtrim strips every trailing character that isn't '/', leaving the directory.
const fileDir = `rtrim(f.path, replace(f.path, '/', ''))`

var searchFields = []searchField{
	{"name", "", 10, `substr(f.path, length(` + fileDir + `) + 1) LIKE {t} ESCAPE '\'`},
	// The directories between the scope and the file, so the scope itself doesn't match every term.
	{"folder", "", 4, `{dir} LIKE {t} ESCAPE '\'`},
	{"image_tags", "image_tags", 6, `EXISTS (SELECT 1 FROM image_tags
		WHERE content_id = f.content_id AND tag LIKE {t} ESCAPE '\')`},
	{"keywords", "keywords", 6, `EXISTS (SELECT 1 FROM keywords
		WHERE content_id = f.content_id AND keyword LIKE {t} ESCAPE '\')`},
	{"media", "media_info", 6, `EXISTS (SELECT 1 FROM media_info_av WHERE content_id = f.content_id
		AND (title LIKE {t} ESCAPE '\' OR artist LIKE {t} ESCAPE '\' OR album LIKE {t} ESCAPE '\'))`},
	{"camera", "media_info", 3, `EXISTS (SELECT 1 FROM media_info WHERE content_id = f.content_id
		AND (make LIKE {t} ESCAPE '\' OR model LIKE {t} ESCAPE '\'))`},
	{"ocr", "ocr", 3, `EXISTS (SELECT 1 FROM ocr
		WHERE content_id = f.content_id AND text LIKE {t} ESCAPE '\')`},
}

// A date as after= and before= take it: any prefix of an ISO 8601 local time, from the year on.
var datePrefix = regexp.MustCompile(`^\d{4}(-\d{2}(-\d{2}(T\d{2}(:\d{2}(:\d{2})?)?)?)?)?$`)

type searchResponse struct {
	Path    string         `json:"path"`
	Results []searchResult `json:"results"`
	More    bool           `json:"more"` // there are results past this page
}

type searchResult struct {
	Path      string   `json:"path"`
	Size      int64    `json:"size"`
	Mtime     string   `json:"mtime"` // RFC 3339, UTC
	Mime      *string  `json:"mime"`  // null until hashed, or if libmagic couldn't tell
	Thumbnail *string  `json:"thumbnail,omitempty"`
	Score     int      `json:"score,omitempty"`   // only with q=; higher is better
	Matched   []string `json:"matched,omitempty"` // only with q=: the fields any term matched
}

// GET /api/search?path=<dir>&q=<terms>&...: the indexed files anywhere under a directory that
// match every term and filter, best first, then by path. With no terms or filters, every file
// under the directory. Read from the database, so it lags the disk like the rest of the index.
func (a *api) handleSearch(w http.ResponseWriter, r *http.Request) {
	query := r.URL.Query()
	scope := query.Get("path")
	if scope != "" && !fs.ValidPath(scope) {
		http.Error(w, "path must be relative to the watched directory, without '.' or '..'",
			http.StatusBadRequest)
		return
	}
	limit, err := intParam(query.Get("limit"), defaultSearchLimit, 1, maxSearchLimit)
	if err != nil {
		http.Error(w, "limit: "+err.Error(), http.StatusBadRequest)
		return
	}
	offset, err := intParam(query.Get("offset"), 0, 0, -1)
	if err != nil {
		http.Error(w, "offset: "+err.Error(), http.StatusBadRequest)
		return
	}
	terms := searchTerms(query.Get("q"))
	if len(terms) > maxSearchTerms {
		http.Error(w, fmt.Sprintf("at most %d terms", maxSearchTerms), http.StatusBadRequest)
		return
	}

	var args sqlArgs
	var where []string
	if scope != "" {
		p := args.add(scope)
		where = append(where, fmt.Sprintf("(f.path >= %[1]s || '/' AND f.path < %[1]s || '0')", p))
	}
	if msg := a.searchFilters(query, &args, &where); msg != "" {
		http.Error(w, msg, http.StatusBadRequest)
		return
	}
	cond := "1"
	if len(where) > 0 {
		cond = strings.Join(where, "\n\t\tAND ")
	}

	var fields []searchField
	for _, f := range searchFields {
		if f.driver == "" || a.loaded(f.driver) {
			fields = append(fields, f)
		}
	}

	limitP, offsetP := args.add(limit+1), args.add(offset)
	var stmt string
	if len(terms) == 0 {
		stmt = fmt.Sprintf(`
			SELECT f.path, f.size, f.mtime_ns, c.mime, 0, 0
			FROM files AS f LEFT JOIN content AS c USING (content_id)
			WHERE %s
			ORDER BY f.path LIMIT %s OFFSET %s`, cond, limitP, offsetP)
	} else {
		stmt = rankedSearch(terms, fields, scope, cond, &args, limitP, offsetP)
	}

	ctx := r.Context()
	rows, err := a.db.QueryContext(ctx, stmt, args...)
	if err != nil {
		serverError(w, "search "+scope, err)
		return
	}
	defer rows.Close()
	out := searchResponse{Path: scope, Results: []searchResult{}}
	for rows.Next() {
		var res searchResult
		var mtimeNs, mask int64
		if err := rows.Scan(&res.Path, &res.Size, &mtimeNs, &res.Mime, &mask, &res.Score); err != nil {
			serverError(w, "search "+scope, err)
			return
		}
		res.Mtime = time.Unix(0, mtimeNs).UTC().Format(time.RFC3339Nano)
		for i, f := range fields {
			if mask&(1<<i) != 0 {
				res.Matched = append(res.Matched, f.name)
			}
		}
		out.Results = append(out.Results, res)
	}
	if err := rows.Err(); err != nil {
		serverError(w, "search "+scope, err)
		return
	}
	if len(out.Results) > limit {
		out.Results, out.More = out.Results[:limit], true
	}
	a.addSearchThumbnails(r, out.Results)
	writeJSON(w, out)
}

// rankedSearch builds the query for one or more terms. Every file in scope that passes the filters
// gets a bitmask per term of the fields that term matched, worked out once in a materialized CTE so
// SQLite doesn't evaluate the lookups again for the filter and the score. A file must match every
// term somewhere; its score is the sum, over the terms, of the weights of the fields each matched.
func rankedSearch(terms []string, fields []searchField, scope, cond string, args *sqlArgs,
	limitP, offsetP string) string {
	dir := fileDir // the file's directory, relative to the scope
	if scope != "" {
		dir = fmt.Sprintf("substr(%s, length(%s) + 2)", fileDir, args.add(scope))
	}
	masks := make([]string, len(terms))
	var nonZero, union, score []string
	for i, term := range terms {
		t := args.add("%" + likeEscaper.Replace(term) + "%")
		bits := make([]string, len(fields))
		for j, f := range fields {
			expr := strings.NewReplacer("{t}", t, "{dir}", dir).Replace(f.match)
			bits[j] = fmt.Sprintf("((%s) << %d)", expr, j)
			score = append(score, fmt.Sprintf("((m%d >> %d) & 1) * %d", i, j, f.weight))
		}
		masks[i] = fmt.Sprintf("%s AS m%d", strings.Join(bits, "\n\t\t\t| "), i)
		nonZero = append(nonZero, fmt.Sprintf("m%d != 0", i))
		union = append(union, fmt.Sprintf("m%d", i))
	}
	return fmt.Sprintf(`
		WITH hits AS MATERIALIZED (
			SELECT f.path, f.size, f.mtime_ns, c.mime,
				%s
			FROM files AS f LEFT JOIN content AS c USING (content_id)
			WHERE %s
		)
		SELECT path, size, mtime_ns, mime, %s, %s AS score
		FROM hits
		WHERE %s
		ORDER BY score DESC, path LIMIT %s OFFSET %s`,
		strings.Join(masks, ",\n\t\t\t\t"), cond, strings.Join(union, " | "),
		strings.Join(score, " + "), strings.Join(nonZero, " AND "), limitP, offsetP)
}

// searchFilters adds a condition to `where` for each structured filter in `query`. Returns a
// message for the client if one is malformed or needs a driver that isn't loaded.
func (a *api) searchFilters(query url.Values, args *sqlArgs, where *[]string) string {
	// mime=: any of them, exactly, or "type/*" for every subtype.
	if mimes := query["mime"]; len(mimes) > 0 {
		var anyOf []string
		for _, m := range mimes {
			if base, ok := strings.CutSuffix(m, "/*"); ok {
				anyOf = append(anyOf, fmt.Sprintf(`c.mime LIKE %s ESCAPE '\'`,
					args.add(likeEscaper.Replace(base)+"/%")))
			} else {
				anyOf = append(anyOf, "c.mime = "+args.add(m))
			}
		}
		*where = append(*where, "("+strings.Join(anyOf, " OR ")+")")
	}

	// tag= and keyword=: all of them, exactly (as /api/info shows them).
	exact := []struct{ param, driver, table, column string }{
		{"tag", "image_tags", "image_tags", "tag"},
		{"keyword", "keywords", "keywords", "keyword"},
	}
	for _, e := range exact {
		for _, v := range query[e.param] {
			if !a.loaded(e.driver) {
				return e.param + "= needs the " + e.driver + " driver, which isn't loaded"
			}
			*where = append(*where, fmt.Sprintf(
				"EXISTS (SELECT 1 FROM %s WHERE content_id = f.content_id AND %s = %s)",
				e.table, e.column, args.add(v)))
		}
	}

	// camera=: a substring of the make or model.
	if cam := query.Get("camera"); cam != "" {
		if !a.loaded("media_info") {
			return "camera= needs the media_info driver, which isn't loaded"
		}
		p := args.add("%" + likeEscaper.Replace(cam) + "%")
		*where = append(*where, fmt.Sprintf(`EXISTS (SELECT 1 FROM media_info
			WHERE content_id = f.content_id AND (make LIKE %[1]s ESCAPE '\' OR model LIKE %[1]s ESCAPE '\'))`, p))
	}

	// after= and before=: when a photo or video was taken, in its own local time, or failing that
	// when the file was last modified, in the server's. Both compare as text, so a prefix stands
	// for its whole period: after=2024-06 includes all of June, and before=2024-06 excludes it.
	date := `strftime('%Y-%m-%dT%H:%M:%S', f.mtime_ns / 1000000000, 'unixepoch', 'localtime')`
	if a.loaded("media_info") {
		date = fmt.Sprintf("coalesce((SELECT created FROM media_info WHERE content_id = f.content_id), %s)", date)
	}
	for _, d := range []struct{ param, op string }{{"after", ">="}, {"before", "<"}} {
		v := query[d.param]
		if len(v) == 0 {
			continue
		}
		if !datePrefix.MatchString(v[0]) {
			return d.param + "= must be a date like 2024, 2024-06, 2024-06-01 or 2024-06-01T12:00"
		}
		*where = append(*where, fmt.Sprintf("%s %s %s", date, d.op, args.add(v[0])))
	}
	return ""
}

func (a *api) addSearchThumbnails(r *http.Request, results []searchResult) {
	if !a.loaded("thumbnail") || len(results) == 0 {
		return
	}
	paths := make([]string, len(results))
	for i, res := range results {
		paths[i] = res.Path
	}
	urls, err := drivers.ThumbnailURLs(r.Context(), a.db, paths)
	if err != nil {
		log.Printf("server: search: thumbnails: %v", err)
		return
	}
	for i := range results {
		if url, ok := urls[results[i].Path]; ok {
			results[i].Thumbnail = &url
		}
	}
}

// searchTerms splits `q` on spaces, keeping "quoted phrases" whole. An unclosed quote runs to the end.
func searchTerms(q string) []string {
	var terms []string
	for i, part := range strings.Split(q, `"`) {
		if i%2 == 1 {
			if phrase := strings.Join(strings.Fields(part), " "); phrase != "" {
				terms = append(terms, phrase)
			}
		} else {
			terms = append(terms, strings.Fields(part)...)
		}
	}
	return terms
}

// Makes text match itself literally in a LIKE pattern with ESCAPE '\'.
var likeEscaper = strings.NewReplacer(`\`, `\\`, `%`, `\%`, `_`, `\_`)

// sqlArgs collects named parameters as a query is built.
type sqlArgs []any

// add appends `v` and returns the placeholder to put in the SQL.
func (a *sqlArgs) add(v any) string {
	name := fmt.Sprintf("p%d", len(*a))
	*a = append(*a, sql.Named(name, v))
	return ":" + name
}

// intParam parses an optional integer in [min, max]; a max of -1 means no upper bound.
func intParam(s string, def, min, max int) (int, error) {
	if s == "" {
		return def, nil
	}
	n, err := strconv.Atoi(s)
	if err != nil || n < min || (max >= 0 && n > max) {
		if max >= 0 {
			return 0, fmt.Errorf("must be a whole number from %d to %d", min, max)
		}
		return 0, fmt.Errorf("must be a whole number, at least %d", min)
	}
	return n, nil
}
