package drivers

import (
	"context"
	"database/sql"
)

// The image_tags driver: up to 6 words for what's in a photo, best first. Its embeddings
// (image_tags_embedding) are only useful for search, so they're never sent.

type imageTag struct {
	Tag   string  `json:"tag" db:"tag"`
	Score float64 `json:"score" db:"score"` // SigLIP logit: 0 is a 50% match, higher is surer
}

func init() {
	register("image_tags", Driver{
		Load: func(ctx context.Context, db *sql.DB, c Content) (any, error) {
			return nonEmpty(selectAll[imageTag](ctx, db,
				"SELECT %s FROM image_tags WHERE content_id = ? ORDER BY rank", c.ID))
		},
	})
}
