//! What's stored for every file, whatever its kind: the `media_info` row.
//!
//! Videos and photos share the questions people ask of both: how big is it, when and where was
//! it taken, and with what. Phones record all of that in their videos as well as their photos.

use crate::photo::Exposure;
use crate::probe::{Probe, Stream};

/// Metadata tags in file order. Keys are as the file spells them.
pub type Tags = Vec<(String, String)>;

/// Bounds on what's kept from a file's tags, which are attacker-chosen and can be large (lyrics,
/// or binary junk in a misused field).
pub const MAX_TAGS: usize = 256;
pub const MAX_TAG_KEY: usize = 256;
pub const MAX_TAG_VALUE: usize = 16 * 1024;

pub struct Info {
    /// `video`, `audio` or `image`.
    pub kind: &'static str,
    /// As displayed: rotation and (for video) sample aspect ratio applied.
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub capture: Capture,
    pub tags: Tags,
    pub detail: Detail,
}

pub enum Detail {
    Av(Probe),
    /// The exposure settings, if the image has EXIF.
    Photo(Option<Exposure>),
}

/// When, where and with what a photo or video was taken.
#[derive(Default)]
pub struct Capture {
    pub created: Option<Timestamp>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// Metres above sea level.
    pub altitude: Option<f64>,
    pub make: Option<String>,
    pub model: Option<String>,
}

impl Capture {
    /// Sets the position if it's a plausible one. Many devices write 0, 0 when they have no fix.
    pub fn set_position(&mut self, lat: f64, lon: f64, alt: Option<f64>) {
        let valid = lat.is_finite()
            && lon.is_finite()
            && lat.abs() <= 90.0
            && lon.abs() <= 180.0
            && (lat, lon) != (0.0, 0.0);
        if valid {
            self.latitude = Some(lat);
            self.longitude = Some(lon);
            self.altitude = alt.filter(|a| a.is_finite() && a.abs() < 100_000.0);
        }
    }
}

/// A date and time as the file gives it: local time, with its UTC offset when known.
pub struct Timestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: Option<u16>,
    /// Minutes east of UTC.
    pub offset: Option<i16>,
}

impl Timestamp {
    /// None if any field is out of range, or the year is a placeholder like 0000.
    pub fn new(
        (year, month, day): (u16, u8, u8),
        (hour, minute, second): (u8, u8, u8),
        millis: Option<u16>,
        offset: Option<i16>,
    ) -> Option<Self> {
        let valid = (1800..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
            && hour < 24
            && minute < 60
            && second <= 60
            && millis.is_none_or(|m| m < 1000)
            && offset.is_none_or(|o| o.abs() <= 18 * 60);
        valid.then_some(Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
            millis,
            offset,
        })
    }

    /// Parses the forms containers use: `2024-05-01T12:00:00.000000Z` (MP4 creation_time) and
    /// `2024-05-01T05:00:00-0700` (Apple's local creationdate), with `T` or a space, and an
    /// optional fraction and offset.
    pub fn parse_iso(s: &str) -> Option<Self> {
        let b = s.trim().as_bytes();
        let num = |r: std::ops::Range<usize>| -> Option<u16> {
            let d = b.get(r)?;
            d.iter()
                .all(u8::is_ascii_digit)
                .then(|| d.iter().fold(0u16, |n, c| n * 10 + u16::from(c - b'0')))
        };
        let sep = |i: usize, c: &[u8]| b.get(i).is_some_and(|x| c.contains(x));
        if !(sep(4, b"-") && sep(7, b"-") && sep(10, b"T ") && sep(13, b":") && sep(16, b":")) {
            return None;
        }
        let mut i = 19;
        let mut millis = None;
        if sep(i, b".") {
            let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
            let frac = &b[i + 1..i + 1 + digits];
            // Milliseconds, from however many digits there are.
            let ms = (0..3).fold(0u16, |n, k| {
                n * 10 + frac.get(k).map_or(0, |c| u16::from(c - b'0'))
            });
            millis = (digits > 0).then_some(ms);
            i += 1 + digits;
        }
        let offset = match b.get(i) {
            None => None,
            Some(b'Z') if i + 1 == b.len() => Some(0),
            Some(&sign @ (b'+' | b'-')) => {
                let (h, m) = match b.len() - i {
                    6 if sep(i + 3, b":") => (num(i + 1..i + 3)?, num(i + 4..i + 6)?),
                    5 => (num(i + 1..i + 3)?, num(i + 3..i + 5)?),
                    3 => (num(i + 1..i + 3)?, 0),
                    _ => return None,
                };
                let o = i16::try_from(h * 60 + m).ok()?;
                Some(if sign == b'-' { -o } else { o })
            }
            _ => return None,
        };
        Self::new(
            (num(0..4)?, num(5..7)? as u8, num(8..10)? as u8),
            (num(11..13)? as u8, num(14..16)? as u8, num(17..19)? as u8),
            millis,
            offset,
        )
    }
}

impl Timestamp {
    /// A container's zero timestamp, which means "not set": ASF's and QuickTime's come out as
    /// the Unix epoch or QuickTime's own, 1904.
    fn is_unset_epoch(&self) -> bool {
        matches!((self.year, self.month, self.day), (1970 | 1904, 1, 1))
            && (self.hour, self.minute, self.second) == (0, 0, 0)
            && matches!(self.offset, None | Some(0))
    }
}

/// ISO 8601: `2024-05-01T12:00:00`, then `.123` if there are milliseconds, then `Z` or `+09:00`
/// if the offset is known.
impl std::fmt::Display for Timestamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )?;
        if let Some(ms) = self.millis.filter(|&ms| ms > 0) {
            write!(f, ".{ms:03}")?;
        }
        match self.offset {
            None => Ok(()),
            Some(0) => f.write_str("Z"),
            Some(o) => {
                let sign = if o < 0 { '-' } else { '+' };
                write!(f, "{sign}{:02}:{:02}", o.abs() / 60, o.abs() % 60)
            }
        }
    }
}

/// Parses the decimal-degree form of ISO 6709 that phones write, such as `+37.7749-122.4194/`
/// or `+35.0116+135.7681+045.300/` (latitude, longitude, altitude in metres).
pub fn parse_iso6709(s: &str) -> Option<(f64, f64, Option<f64>)> {
    let s = s.trim().trim_end_matches('/');
    // Split before each sign. The degrees-minutes forms (+3546.0+13945.0) have more than three
    // integer digits and are rejected below rather than misread.
    let mut parts = Vec::new();
    let mut start = 0;
    for (i, c) in s.char_indices().skip(1) {
        if c == '+' || c == '-' {
            parts.push(&s[start..i]);
            start = i;
        }
    }
    parts.push(&s[start..]);
    let num = |p: &str, max_int_digits: usize| -> Option<f64> {
        let body = p.strip_prefix(['+', '-'])?;
        let int_digits = body.split('.').next()?.len();
        (int_digits <= max_int_digits)
            .then(|| p.parse::<f64>().ok())
            .flatten()
    };
    match parts[..] {
        [lat, lon] => Some((num(lat, 2)?, num(lon, 3)?, None)),
        [lat, lon, alt] => Some((num(lat, 2)?, num(lon, 3)?, num(alt, 6))),
        _ => None,
    }
}

/// The first of `keys` present, matched without regard to case as FFmpeg does, and not blank.
pub fn tag<'t>(tags: &'t Tags, keys: &[&str]) -> Option<&'t str> {
    keys.iter().find_map(|key| {
        tags.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    })
}

pub fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

impl Info {
    pub fn from_probe(mut probe: Probe, mime: &str) -> Self {
        let tags = std::mem::take(&mut probe.tags);
        let picture = main_picture(&probe.streams);
        let kind = if picture.is_some() {
            "video"
        } else if probe.streams.iter().any(|s| s.kind == "audio") || mime.starts_with("audio/") {
            "audio"
        } else {
            "video"
        };
        let (width, height) = picture.and_then(display_size).unzip();

        let mut capture = Capture {
            // Apple's is local time with its offset; creation_time is UTC.
            created: tag(
                &tags,
                &["com.apple.quicktime.creationdate", "creation_time"],
            )
            .and_then(|v| values(v).find_map(Timestamp::parse_iso))
            .filter(|t| !t.is_unset_epoch()),
            make: tag(
                &tags,
                &[
                    "com.apple.quicktime.make",
                    "com.android.manufacturer",
                    "make",
                ],
            )
            .and_then(|v| values(v).next())
            .map(str::to_owned),
            model: tag(
                &tags,
                &["com.apple.quicktime.model", "com.android.model", "model"],
            )
            .and_then(|v| values(v).next())
            .map(str::to_owned),
            ..Capture::default()
        };
        let location = [
            "com.apple.quicktime.location.ISO6709",
            "location",
            "location-eng",
        ];
        let position = tag(&tags, &location).and_then(|v| values(v).find_map(parse_iso6709));
        if let Some((lat, lon, alt)) = position {
            capture.set_position(lat, lon, alt);
        }
        Self {
            kind,
            width,
            height,
            capture,
            tags,
            detail: Detail::Av(probe),
        }
    }
}

/// A tag's values. FFmpeg joins them with `;` when a file stores the same key twice (an MP4's
/// creation_time in both its movie header and its metadata keys).
fn values(v: &str) -> impl Iterator<Item = &str> {
    v.split(';').map(str::trim).filter(|s| !s.is_empty())
}

/// The video stream a player would show: not cover art, and the default one if several.
fn main_picture(streams: &[Stream]) -> Option<&Stream> {
    let pictures = || {
        streams.iter().filter(|s| {
            s.kind == "video"
                && !s.disposition.iter().any(|d| d == "attached_pic")
                && s.width.is_some()
                && s.height.is_some()
        })
    };
    pictures()
        .find(|s| s.disposition.iter().any(|d| d == "default"))
        .or_else(|| pictures().next())
}

/// The picture's size as a player shows it: non-square pixels stretched horizontally (as
/// ffprobe's display_aspect_ratio does), then turned upright.
fn display_size(s: &Stream) -> Option<(i64, i64)> {
    let (mut w, mut h) = (s.width?, s.height?);
    if let Some((num, den)) = s
        .sample_aspect_ratio
        .filter(|&(n, d)| n > 0 && d > 0 && n != d)
    {
        w = (w as f64 * num as f64 / den as f64).round() as i64;
    }
    if matches!(s.rotation, Some(90 | 270)) {
        (w, h) = (h, w);
    }
    Some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iso(s: &str) -> Option<String> {
        Timestamp::parse_iso(s).map(|t| t.to_string())
    }

    #[test]
    fn timestamps() {
        assert_eq!(
            iso("2024-05-01T12:00:00.000000Z").as_deref(),
            Some("2024-05-01T12:00:00Z")
        );
        assert_eq!(
            iso("2024-05-01T05:00:00-0700").as_deref(),
            Some("2024-05-01T05:00:00-07:00")
        );
        assert_eq!(
            iso("2024-05-01 05:00:00+09:30").as_deref(),
            Some("2024-05-01T05:00:00+09:30")
        );
        assert_eq!(
            iso("2024-05-01T05:00:00.25").as_deref(),
            Some("2024-05-01T05:00:00.250")
        );
        assert_eq!(
            iso("2024-05-01T05:00:00+05").as_deref(),
            Some("2024-05-01T05:00:00+05:00")
        );
        for bad in [
            "2019",
            "",
            "0000-00-00T00:00:00Z",
            "2024-13-01T00:00:00",
            "2024-05-01T05:00:00X",
            "2024-05-01T05:00:00Zjunk",
            "2024-05-01T25:00:00",
            "２０２４-05-01T05:00:00",
        ] {
            assert_eq!(iso(bad), None, "{bad}");
        }
    }

    #[test]
    fn iso6709() {
        assert_eq!(
            parse_iso6709("+37.7749-122.4194/"),
            Some((37.7749, -122.4194, None))
        );
        assert_eq!(
            parse_iso6709("+35.0116+135.7681+045.300/"),
            Some((35.0116, 135.7681, Some(45.3)))
        );
        assert_eq!(
            parse_iso6709("-33.8688+151.2093-002.000/"),
            Some((-33.8688, 151.2093, Some(-2.0)))
        );
        // Degrees and minutes, which this doesn't read.
        assert_eq!(parse_iso6709("+3546.0+13945.0/"), None);
        assert_eq!(parse_iso6709(""), None);
        assert_eq!(parse_iso6709("+1+2+3+4/"), None);
        assert_eq!(parse_iso6709("north"), None);
    }

    #[test]
    fn positions() {
        let mut c = Capture::default();
        c.set_position(0.0, 0.0, None);
        assert_eq!(c.latitude, None);
        c.set_position(91.0, 10.0, None);
        assert_eq!(c.latitude, None);
        c.set_position(f64::NAN, 10.0, None);
        assert_eq!(c.latitude, None);
        c.set_position(35.0, 135.0, Some(f64::INFINITY));
        assert_eq!(
            (c.latitude, c.longitude, c.altitude),
            (Some(35.0), Some(135.0), None)
        );
    }
}
