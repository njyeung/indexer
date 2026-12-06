package drivers

import (
	"context"
	"database/sql"
)

// The media_info driver: what's in every photo, video and audio file. Everything a photo and a
// video have in common is at the top level; `photo` is set for images with EXIF, and `av` for
// audio and video, with its streams and chapters. A field is null when the file doesn't say.

type mediaInfo struct {
	Kind      string   `json:"kind" db:"kind"` // image, video or audio
	Width     *int64   `json:"width" db:"width"`
	Height    *int64   `json:"height" db:"height"`   // as displayed (orientation applied)
	Created   *string  `json:"created" db:"created"` // ISO 8601, in the local time of the shot
	Latitude  *float64 `json:"latitude" db:"latitude"`
	Longitude *float64 `json:"longitude" db:"longitude"`
	Altitude  *float64 `json:"altitude" db:"altitude"` // metres
	Make      *string  `json:"make" db:"make"`
	Model     *string  `json:"model" db:"model"`
	Tags      JSON     `json:"tags" db:"tags"` // EXIF for photos, container tags otherwise

	Photo *mediaPhoto `json:"photo,omitempty"`
	AV    *mediaAV    `json:"av,omitempty"`
}

type mediaPhoto struct {
	Lens            *string  `json:"lens" db:"lens"`
	ExposureTime    *float64 `json:"exposure_time" db:"exposure_time"` // seconds
	FNumber         *float64 `json:"f_number" db:"f_number"`
	ISO             *int64   `json:"iso" db:"iso"`
	FocalLength     *float64 `json:"focal_length" db:"focal_length"` // mm
	FocalLength35mm *int64   `json:"focal_length_35mm" db:"focal_length_35mm"`
	ExposureBias    *float64 `json:"exposure_bias" db:"exposure_bias"` // EV
	Flash           *int64   `json:"flash" db:"flash"`                 // fired: 0 or 1
	Orientation     *int64   `json:"orientation" db:"orientation"`     // EXIF, 1-8
	Software        *string  `json:"software" db:"software"`
}

type mediaAV struct {
	Format     string   `json:"format" db:"format"`
	FormatName *string  `json:"format_name" db:"format_name"`
	Duration   *float64 `json:"duration" db:"duration"` // seconds
	BitRate    *int64   `json:"bit_rate" db:"bit_rate"`
	Title      *string  `json:"title" db:"title"`
	Artist     *string  `json:"artist" db:"artist"`
	Album      *string  `json:"album" db:"album"`
	Date       *string  `json:"date" db:"date"` // release date, as tagged

	Streams  []mediaStream  `json:"streams"`
	Chapters []mediaChapter `json:"chapters"`
}

type mediaStream struct {
	Stream            int64    `json:"stream" db:"stream"`
	Type              string   `json:"type" db:"type"`
	Codec             *string  `json:"codec" db:"codec"`
	Profile           *string  `json:"profile" db:"profile"`
	BitRate           *int64   `json:"bit_rate" db:"bit_rate"`
	Duration          *float64 `json:"duration" db:"duration"`
	Frames            *int64   `json:"frames" db:"frames"`
	Language          *string  `json:"language" db:"language"`
	Title             *string  `json:"title" db:"title"`
	Disposition       JSON     `json:"disposition" db:"disposition"`
	Width             *int64   `json:"width" db:"width"` // as stored
	Height            *int64   `json:"height" db:"height"`
	SampleAspectRatio *string  `json:"sample_aspect_ratio" db:"sample_aspect_ratio"`
	Rotation          *int64   `json:"rotation" db:"rotation"`
	FrameRate         *float64 `json:"frame_rate" db:"frame_rate"`
	PixFmt            *string  `json:"pix_fmt" db:"pix_fmt"`
	BitDepth          *int64   `json:"bit_depth" db:"bit_depth"`
	ColorRange        *string  `json:"color_range" db:"color_range"`
	ColorSpace        *string  `json:"color_space" db:"color_space"`
	ColorPrimaries    *string  `json:"color_primaries" db:"color_primaries"`
	ColorTransfer     *string  `json:"color_transfer" db:"color_transfer"`
	HDR               *string  `json:"hdr" db:"hdr"`
	SampleRate        *int64   `json:"sample_rate" db:"sample_rate"`
	Channels          *int64   `json:"channels" db:"channels"`
	ChannelLayout     *string  `json:"channel_layout" db:"channel_layout"`
	SampleFmt         *string  `json:"sample_fmt" db:"sample_fmt"`
	Tags              JSON     `json:"tags" db:"tags"`
}

type mediaChapter struct {
	Start float64  `json:"start" db:"start_time"` // seconds
	End   *float64 `json:"end" db:"end_time"`
	Title *string  `json:"title" db:"title"`
}

func init() {
	register("media_info", Driver{Load: loadMediaInfo})
}

func loadMediaInfo(ctx context.Context, db *sql.DB, c Content) (any, error) {
	m, err := selectOne[mediaInfo](ctx, db, "SELECT %s FROM media_info WHERE content_id = ?", c.ID)
	if m == nil || err != nil {
		return nil, err
	}
	if m.Photo, err = selectOne[mediaPhoto](ctx, db,
		"SELECT %s FROM media_info_photo WHERE content_id = ?", c.ID); err != nil {
		return nil, err
	}
	if m.AV, err = selectOne[mediaAV](ctx, db,
		"SELECT %s FROM media_info_av WHERE content_id = ?", c.ID); err != nil || m.AV == nil {
		return m, err
	}
	if m.AV.Streams, err = selectAll[mediaStream](ctx, db,
		"SELECT %s FROM media_info_streams WHERE content_id = ? ORDER BY stream", c.ID); err != nil {
		return nil, err
	}
	if m.AV.Chapters, err = selectAll[mediaChapter](ctx, db,
		"SELECT %s FROM media_info_chapters WHERE content_id = ? ORDER BY chapter", c.ID); err != nil {
		return nil, err
	}
	return m, nil
}
