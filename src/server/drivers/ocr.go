package drivers

import (
	"context"
	"database/sql"
)

// The ocr driver: the text in an image, and where each line of it is. Coordinates are pixels of
// the upright image (EXIF orientation applied), whose size is width x height.

type ocr struct {
	Width  int64     `json:"width" db:"width"`
	Height int64     `json:"height" db:"height"`
	Text   string    `json:"text" db:"text"` // every line, in reading order; "" if none
	Lines  []ocrLine `json:"lines"`
}

type ocrLine struct {
	Text  string  `json:"text" db:"text"`
	Score float64 `json:"score" db:"score"` // mean per-character confidence, 0 to 1
	X     int64   `json:"x" db:"x"`         // axis-aligned bounding box
	Y     int64   `json:"y" db:"y"`
	W     int64   `json:"w" db:"w"`
	H     int64   `json:"h" db:"h"`
	Quad  JSON    `json:"quad" db:"quad"` // [[x,y] x4], from the text's own top-left, clockwise
}

func init() {
	register("ocr", Driver{
		Load: func(ctx context.Context, db *sql.DB, c Content) (any, error) {
			o, err := selectOne[ocr](ctx, db, "SELECT %s FROM ocr WHERE content_id = ?", c.ID)
			if o == nil || err != nil {
				return nil, err // an untyped nil, so the result has no data rather than null
			}
			o.Lines, err = selectAll[ocrLine](ctx, db,
				"SELECT %s FROM ocr_lines WHERE content_id = ? ORDER BY line", c.ID)
			return o, err
		},
	})
}
