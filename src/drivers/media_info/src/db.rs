//! The driver's tables, and writing one file's results to them.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde_json::{Map, Value};

use crate::media::{Detail, Info, Tags, tag};
use crate::photo::Exposure;
use crate::probe::Probe;

const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// `media_info` has a row for every file. The others hang off it, so deleting content cascades
/// through all of them: `media_info_av` for audio and video, with its streams and chapters, and
/// `media_info_photo` for images with EXIF.
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS media_info (
    content_id      INTEGER PRIMARY KEY REFERENCES content(content_id) ON DELETE CASCADE,
    kind            TEXT    NOT NULL CHECK (kind IN ('video', 'audio', 'image')),
    width           INTEGER,
    height          INTEGER,
    created         TEXT,
    latitude        REAL,
    longitude       REAL,
    altitude        REAL,
    make            TEXT,
    model           TEXT,
    tags            TEXT    NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS media_info_av (
    content_id      INTEGER PRIMARY KEY REFERENCES media_info(content_id) ON DELETE CASCADE,
    format          TEXT    NOT NULL,
    format_name     TEXT,
    duration        REAL,
    bit_rate        INTEGER,
    title           TEXT,
    artist          TEXT,
    album           TEXT,
    date            TEXT
) STRICT;

CREATE TABLE IF NOT EXISTS media_info_streams (
    content_id      INTEGER NOT NULL REFERENCES media_info_av(content_id) ON DELETE CASCADE,
    stream          INTEGER NOT NULL,
    type            TEXT    NOT NULL,
    codec           TEXT,
    profile         TEXT,
    bit_rate        INTEGER,
    duration        REAL,
    frames          INTEGER,
    language        TEXT,
    title           TEXT,
    disposition     TEXT    NOT NULL,
    width           INTEGER,
    height          INTEGER,
    sample_aspect_ratio TEXT,
    rotation        INTEGER,
    frame_rate      REAL,
    pix_fmt         TEXT,
    bit_depth       INTEGER,
    color_range     TEXT,
    color_space     TEXT,
    color_primaries TEXT,
    color_transfer  TEXT,
    hdr             TEXT,
    sample_rate     INTEGER,
    channels        INTEGER,
    channel_layout  TEXT,
    sample_fmt      TEXT,
    tags            TEXT    NOT NULL,
    PRIMARY KEY (content_id, stream)
) STRICT;

CREATE TABLE IF NOT EXISTS media_info_chapters (
    content_id      INTEGER NOT NULL REFERENCES media_info_av(content_id) ON DELETE CASCADE,
    chapter         INTEGER NOT NULL,
    start_time      REAL    NOT NULL,
    end_time        REAL,
    title           TEXT,
    PRIMARY KEY (content_id, chapter)
) STRICT;

CREATE TABLE IF NOT EXISTS media_info_photo (
    content_id      INTEGER PRIMARY KEY REFERENCES media_info(content_id) ON DELETE CASCADE,
    lens            TEXT,
    exposure_time   REAL,
    f_number        REAL,
    iso             INTEGER,
    focal_length    REAL,
    focal_length_35mm INTEGER,
    exposure_bias   REAL,
    flash           INTEGER,
    orientation     INTEGER,
    software        TEXT
) STRICT;

CREATE INDEX IF NOT EXISTS media_info_created ON media_info(created);
"#;

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    // READ_WRITE without CREATE: a wrong path is an error, not a new empty database.
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(BUSY_TIMEOUT)?;
    db.pragma_update(None, "foreign_keys", true)?;
    Ok(db)
}

pub fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(SCHEMA)
}

/// The content's MIME type, or None if the content is gone (or has none).
pub fn mime(db: &Connection, content_id: i64) -> rusqlite::Result<Option<String>> {
    // query_row finishes the statement before returning, so no read transaction is left open to
    // block the write later.
    db.query_row(
        "SELECT mime FROM content WHERE content_id = ?1",
        [content_id],
        |r| r.get(0),
    )
    .optional()
    .map(Option::flatten)
}

/// Replaces whatever is stored for `content_id` with `info`, in one transaction.
pub fn store(db: &mut Connection, content_id: i64, info: &Info) -> rusqlite::Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Deleting cascades to every other table, so a rerun starts clean.
    tx.execute("DELETE FROM media_info WHERE content_id = ?1", [content_id])?;
    let c = &info.capture;
    tx.execute(
        "INSERT INTO media_info (content_id, kind, width, height, created, latitude, longitude,
                                 altitude, make, model, tags)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            content_id,
            info.kind,
            info.width,
            info.height,
            c.created.as_ref().map(ToString::to_string),
            c.latitude,
            c.longitude,
            c.altitude,
            c.make,
            c.model,
            json_tags(&info.tags),
        ],
    )?;
    match &info.detail {
        Detail::Av(probe) => store_av(&tx, content_id, probe, &info.tags)?,
        Detail::Photo(Some(e)) => store_photo(&tx, content_id, e)?,
        Detail::Photo(None) => {}
    }
    tx.commit()
}

fn store_av(tx: &Connection, content_id: i64, probe: &Probe, tags: &Tags) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO media_info_av (content_id, format, format_name, duration, bit_rate, title,
                                    artist, album, date)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            content_id,
            probe.format,
            probe.format_name,
            probe.duration,
            probe.bit_rate,
            tag(tags, &["title"]),
            tag(tags, &["artist", "album_artist"]),
            tag(tags, &["album"]),
            tag(tags, &["date"]),
        ],
    )?;

    let mut insert = tx.prepare(
        "INSERT INTO media_info_streams (content_id, stream, type, codec, profile, bit_rate,
             duration, frames, language, title, disposition, width, height, sample_aspect_ratio,
             rotation, frame_rate, pix_fmt, bit_depth, color_range, color_space, color_primaries,
             color_transfer, hdr, sample_rate, channels, channel_layout, sample_fmt, tags)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)",
    )?;
    for s in &probe.streams {
        // "und" is the container's way of saying no language was set.
        let language = tag(&s.tags, &["language"]).filter(|l| *l != "und");
        insert.execute(params![
            content_id,
            s.index,
            s.kind,
            s.codec,
            s.profile,
            s.bit_rate,
            s.duration,
            s.frames,
            language,
            tag(&s.tags, &["title"]),
            Value::from(s.disposition.clone()).to_string(),
            s.width,
            s.height,
            s.sample_aspect_ratio.map(|(n, d)| format!("{n}:{d}")),
            s.rotation,
            s.frame_rate,
            s.pix_fmt,
            s.bit_depth,
            s.color_range,
            s.color_space,
            s.color_primaries,
            s.color_transfer,
            s.hdr,
            s.sample_rate,
            s.channels,
            s.channel_layout,
            s.sample_fmt,
            json_tags(&s.tags),
        ])?;
    }

    let mut insert = tx.prepare(
        "INSERT INTO media_info_chapters (content_id, chapter, start_time, end_time, title)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (i, c) in probe.chapters.iter().enumerate() {
        insert.execute(params![content_id, i as i64, c.start, c.end, c.title])?;
    }
    Ok(())
}

fn store_photo(tx: &Connection, content_id: i64, e: &Exposure) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO media_info_photo (content_id, lens, exposure_time, f_number, iso,
             focal_length, focal_length_35mm, exposure_bias, flash, orientation, software)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            content_id,
            e.lens,
            e.exposure_time,
            e.f_number,
            e.iso,
            e.focal_length,
            e.focal_length_35mm,
            e.exposure_bias,
            e.flash,
            e.orientation,
            e.software,
        ],
    )?;
    Ok(())
}

/// Tags as a JSON object. If a key repeats, the first value is kept.
fn json_tags(tags: &Tags) -> String {
    let mut map = Map::new();
    for (k, v) in tags {
        map.entry(k.clone())
            .or_insert_with(|| Value::from(v.clone()));
    }
    Value::Object(map).to_string()
}
