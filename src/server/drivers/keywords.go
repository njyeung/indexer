package drivers

import (
	"context"
	"database/sql"
)

// The keywords driver: the 10 phrases that best describe a document, best first.

type keyword struct {
	Keyword string  `json:"keyword" db:"keyword"`
	Score   float64 `json:"score" db:"score"` // cosine similarity to the document, -1 to 1
}

func init() {
	register("keywords", Driver{
		Load: func(ctx context.Context, db *sql.DB, c Content) (any, error) {
			return nonEmpty(selectAll[keyword](ctx, db,
				"SELECT %s FROM keywords WHERE content_id = ? ORDER BY rank", c.ID))
		},
	})
}
