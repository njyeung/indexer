//! Media info driver: what's in every photo, video and audio file.
//!
//! Results go in tables this driver owns (see db.rs for the full schema):
//!
//!     media_info(content_id, kind, width, height, created, latitude, longitude, make, model, ...)
//!     media_info_av(content_id, format, duration, bit_rate, title, artist, album, date)
//!     media_info_streams(content_id, stream, type, codec, width, height, sample_rate, ...)
//!     media_info_chapters(content_id, chapter, start_time, end_time, title)
//!     media_info_photo(content_id, lens, exposure_time, f_number, iso, focal_length, ...)
//!
//!     media_info describe
//!     media_info init <db>
//!     media_info run  <db> <content_id> <path>
//!
//! Audio and video are read with FFmpeg, reached only through the `probe` module, the one place
//! `unsafe` is allowed. Images are read in safe Rust by the `photo` module.
#![deny(unsafe_code)]

mod db;
mod media;
mod photo;
mod probe;

use std::error::Error;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;
use std::{env, process, thread};

use rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY;

use crate::media::{Detail, Info};

const NAME: &str = "media_info";
const VERSION: u32 = 2;
/// Each type as libmagic names it. They're listed one by one rather than as video/* and audio/*,
/// which also cover playlists, MIDI, tracker modules and the like: those can never be read, and
/// each would fail three times.
const MIME: &[&str] = &[
    // Video. MXF and RealMedia are application/ to libmagic.
    "video/mp4",
    "video/quicktime",
    "video/x-m4v",
    "video/3gpp",
    "video/3gpp2",
    "video/x-matroska",
    "video/webm",
    "video/x-msvideo",
    "video/vnd.avi",
    "video/mpeg",
    "video/mp2p",
    "video/MP2T",
    "video/mp2t",
    "video/x-flv",
    "video/ogg",
    "video/x-ms-asf",
    "video/x-ivf",
    "video/x-dv",
    "video/h264",
    "application/mxf",
    "application/vnd.rn-realmedia",
    // Audio.
    "audio/mpeg",
    "audio/flac",
    "audio/ogg",
    "audio/x-wav",
    "audio/vnd.wave",
    "audio/x-w64",
    "audio/x-aiff",
    "audio/aiff",
    "audio/x-m4a",
    "audio/mp4",
    "audio/x-hx-aac-adts",
    "audio/vnd.dolby.dd-raw",
    "audio/x-ape",
    "audio/x-dsf",
    "audio/x-dff",
    "audio/x-musepack",
    "audio/basic",
    "audio/AMR",
    "audio/AMR-WB",
    "audio/x-pn-realaudio",
    // Images, including camera RAW. CR3 and RW2 come from src/magic/raw.
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/x-ms-bmp",
    "image/tiff",
    "image/heic",
    "image/heif",
    "image/avif",
    "image/jxl",
    "image/x-canon-cr2",
    "image/x-canon-cr3",
    "image/x-fuji-raf",
    "image/x-olympus-orf",
    "image/x-panasonic-rw2",
];
/// Our own limit, well inside the scheduler's, so a stuck run reports itself. Reading headers
/// takes well under a second, even for files of many gigabytes.
const TIMEOUT: Duration = Duration::from_secs(60);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn describe() {
    println!("name: {NAME}");
    println!("version: {VERSION}");
    println!("mime:");
    for m in MIME {
        println!("  - {m}");
    }
}

fn init(db_path: &Path) -> Result<()> {
    db::init(&db::open(db_path)?)?;
    Ok(())
}

fn run(db_path: &Path, content_id: i64, path: &Path) -> Result<()> {
    let mut db = db::open(db_path)?;
    let Some(mime) = db::mime(&db, content_id)? else {
        return Err(format!("content {content_id} no longer exists").into());
    };
    let file: File = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let info = if mime.starts_with("image/") {
        photo::read(&file)?
    } else {
        Info::from_probe(probe::probe(&file)?, &mime)
    };

    match db::store(&mut db, content_id, &info) {
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.extended_code == SQLITE_CONSTRAINT_FOREIGNKEY =>
        {
            return Err(format!("content {content_id} was removed while running").into());
        }
        r => r?,
    }
    println!("{}", summary(&info));
    Ok(())
}

/// The result in a line, such as `video 1080x1920, 2024-05-01T05:00:00-07:00, Apple iPhone 15,
/// mov,mp4,m4a,3gp,3g2,mj2, 12.0 s, hevc 1920x1080, aac 44100 Hz`.
fn summary(info: &Info) -> String {
    let c = &info.capture;
    let mut parts = vec![match (info.width, info.height) {
        (Some(w), Some(h)) => format!("{} {w}x{h}", info.kind),
        _ => info.kind.to_owned(),
    }];
    parts.extend(c.created.as_ref().map(ToString::to_string));
    let camera: Vec<&str> = [&c.make, &c.model]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    if !camera.is_empty() {
        parts.push(camera.join(" "));
    }
    if let (Some(lat), Some(lon)) = (c.latitude, c.longitude) {
        parts.push(format!("{lat:.4},{lon:.4}"));
    }
    if let Detail::Av(p) = &info.detail {
        parts.push(p.format.clone());
        parts.extend(p.duration.map(|d| format!("{d:.1} s")));
        parts.extend(p.streams.iter().map(|s| {
            let mut out = s.codec.clone().unwrap_or_else(|| s.kind.into());
            if let (Some(w), Some(h)) = (s.width, s.height) {
                out += &format!(" {w}x{h}");
            }
            if let Some(r) = s.sample_rate {
                out += &format!(" {r} Hz");
            }
            out
        }));
    }
    parts.join(", ")
}

enum Command {
    Describe,
    Init {
        db: OsString,
    },
    Run {
        db: OsString,
        content_id: i64,
        path: OsString,
    },
}

/// Paths are taken as raw bytes: a file name needn't be UTF-8.
fn parse(mut args: Vec<OsString>) -> Option<Command> {
    let command = args.first()?.to_str()?.to_owned();
    match (command.as_str(), args.len()) {
        ("describe", 1) => Some(Command::Describe),
        ("init", 2) => Some(Command::Init { db: args.pop()? }),
        ("run", 4) => {
            let path = args.pop()?;
            let id = args.pop()?;
            let id = id.to_str()?;
            // Digits only: parse() would also take a leading '+'.
            let content_id = id
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| id.parse::<i64>().ok())
                .flatten()
                .filter(|&id| id > 0)?;
            Some(Command::Run {
                db: args.pop()?,
                content_id,
                path,
            })
        }
        _ => None,
    }
}

fn main() -> ExitCode {
    let argv0 = env::args_os().next().unwrap_or_else(|| NAME.into());
    let Some(command) = parse(env::args_os().skip(1).collect()) else {
        eprintln!(
            "usage: {} describe | init <db> | run <db> <content_id> <path>",
            argv0.to_string_lossy()
        );
        return ExitCode::from(2);
    };
    let result = match command {
        Command::Describe => {
            describe();
            Ok(())
        }
        Command::Init { db } => init(Path::new(&db)),
        Command::Run {
            db,
            content_id,
            path,
        } => {
            thread::spawn(|| {
                thread::sleep(TIMEOUT);
                eprintln!("{NAME}: timed out after {} s", TIMEOUT.as_secs());
                process::exit(1);
            });
            run(Path::new(&db), content_id, Path::new(&path))
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{NAME}: {e}");
            ExitCode::FAILURE
        }
    }
}
