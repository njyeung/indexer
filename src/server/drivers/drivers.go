// Package drivers knows each indexer driver's tables. Every driver the backend understands has a
// file here that registers how to load its results for a piece of content, and optionally any
// routes of its own (such as the thumbnail images). The API aggregates them without knowing what
// any of them contain.
package drivers

import (
	"context"
	"database/sql"
	"encoding/json"
	"fmt"
	"net/http"
	"reflect"
	"strings"
)

// Content is the piece of content whose results are being loaded.
type Content struct {
	ID   int64
	Hash string // BLAKE3, lower-case hex
	Mime *string
}

// Driver is what the backend knows about one indexer driver.
type Driver struct {
	// Load returns the driver's results for `c`, ready to marshal as JSON, or nil, nil if it has
	// none: the driver hasn't got to `c` yet, doesn't handle its type, or stored nothing for it.
	Load func(ctx context.Context, db *sql.DB, c Content) (any, error)

	// Routes, if set, adds the driver's own endpoints. Called once, at startup, and only if the
	// driver is loaded.
	Routes func(mux *http.ServeMux, db *sql.DB)
}

var registry = map[string]Driver{}

// register is called from each driver file's init.
func register(name string, d Driver) {
	if _, dup := registry[name]; dup {
		panic("drivers: " + name + " registered twice")
	}
	registry[name] = d
}

// Lookup returns the driver registered under `name`, the name its `describe` reports.
func Lookup(name string) (Driver, bool) {
	d, ok := registry[name]
	return d, ok
}

// JSON is a TEXT column holding JSON, passed through as it is. Text that isn't valid JSON is sent
// as a string rather than breaking the response.
type JSON json.RawMessage

func (j *JSON) Scan(src any) error {
	var b []byte
	switch v := src.(type) {
	case nil:
		*j = nil
		return nil
	case string:
		b = []byte(v)
	case []byte:
		b = append([]byte(nil), v...) // database/sql reuses the buffer
	default:
		return fmt.Errorf("JSON column: unexpected %T", src)
	}
	if !json.Valid(b) {
		b, _ = json.Marshal(string(b))
	}
	*j = b
	return nil
}

func (j JSON) MarshalJSON() ([]byte, error) {
	if j == nil {
		return []byte("null"), nil
	}
	return j, nil
}

// selectAll runs `query`, which must contain one %s where the column list goes, and scans each
// row into a T. The columns are T's fields tagged `db:"column"`, in field order. Nullable
// columns go in pointer fields, which marshal as null.
func selectAll[T any](ctx context.Context, db *sql.DB, query string, args ...any) ([]T, error) {
	cols, fieldIdx := columnsOf[T]()
	rows, err := db.QueryContext(ctx, fmt.Sprintf(query, strings.Join(cols, ", ")), args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()

	out := []T{} // marshals as [], not null
	dest := make([]any, len(fieldIdx))
	for rows.Next() {
		var t T
		v := reflect.ValueOf(&t).Elem()
		for i, fi := range fieldIdx {
			dest[i] = v.Field(fi).Addr().Interface()
		}
		if err := rows.Scan(dest...); err != nil {
			return nil, err
		}
		out = append(out, t)
	}
	return out, rows.Err()
}

// selectOne is selectAll for a query that returns at most one row. It returns nil if there's none.
func selectOne[T any](ctx context.Context, db *sql.DB, query string, args ...any) (*T, error) {
	all, err := selectAll[T](ctx, db, query, args...)
	if err != nil || len(all) == 0 {
		return nil, err
	}
	return &all[0], nil
}

// nonEmpty passes on the result of selectAll, but as nil if there were no rows, so a driver with
// nothing for the content is left out of the response rather than shown as [].
func nonEmpty[T any](rows []T, err error) (any, error) {
	if len(rows) == 0 || err != nil {
		return nil, err
	}
	return rows, nil
}

func columnsOf[T any]() (cols []string, fieldIdx []int) {
	t := reflect.TypeFor[T]()
	for i := range t.NumField() {
		if col := t.Field(i).Tag.Get("db"); col != "" {
			cols = append(cols, col)
			fieldIdx = append(fieldIdx, i)
		}
	}
	return cols, fieldIdx
}
