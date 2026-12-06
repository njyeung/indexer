//! Photos and other still images, read entirely in safe Rust: no FFmpeg and no C.
//!
//! Dimensions come from the image's own headers (the `imagesize` crate, or the TIFF, RAF and CR3
//! readers below for camera RAW), and everything else from EXIF (`kamadak-exif`).
//!
//! Formats, told apart by their first bytes rather than the MIME type:
//!
//! | Format | Dimensions | EXIF |
//! |---|---|---|
//! | JPEG, PNG, WebP, GIF, BMP | header | JPEG APP1, PNG eXIf, WebP EXIF |
//! | HEIC, HEIF, AVIF | primary item (`ispe`, `irot`) | Exif item |
//! | JPEG XL | codestream header | `Exif` box |
//! | TIFF, DNG, NEF, ARW, CR2 | TIFF IFDs (see [`tiff_size`]) | TIFF |
//! | ORF, RW2 | likewise | TIFF, with a non-standard magic number |
//! | RAF | RAF header | the embedded JPEG |
//! | CR3 | EXIF | the `CMT1`-`CMT4` boxes |

use std::fs::File;
use std::io::{Cursor, Read};

use exif::{Context, DateTime, In, Reader, Tag, Value};

use crate::media::{Capture, Detail, Info, MAX_TAG_VALUE, MAX_TAGS, Tags, Timestamp, truncate};

/// How much is read first. That's the whole file for most photos, and enough for the headers of
/// a RAW, which are at the start. If anything points past it, the whole file is read instead.
const FIRST_READ: u64 = 8 << 20;
/// The most read in all. Past this, only FIRST_READ is used.
const MAX_READ: u64 = 256 << 20;
/// Limits on walking a TIFF's IFDs, whose offsets and counts come from the file.
const MAX_IFDS: usize = 64;
const MAX_IFD_ENTRIES: usize = 4096;

/// Exposure settings, from EXIF. Make, model, time and place are in [`Capture`].
#[derive(Default)]
pub struct Exposure {
    pub lens: Option<String>,
    /// Seconds.
    pub exposure_time: Option<f64>,
    pub f_number: Option<f64>,
    pub iso: Option<i64>,
    /// Millimetres.
    pub focal_length: Option<f64>,
    pub focal_length_35mm: Option<i64>,
    /// EV.
    pub exposure_bias: Option<f64>,
    pub flash: Option<bool>,
    /// EXIF orientation, 1 to 8.
    pub orientation: Option<i64>,
    pub software: Option<String>,
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

/// Reads the image open as `file`.
pub fn read(file: &File) -> Result<Info, Error> {
    let size = file
        .metadata()
        .map_err(|e| Error(format!("stat: {e}")))?
        .len();
    let first = read_up_to(file, FIRST_READ)?;
    let parsed = parse(first);
    if parsed.complete || size <= FIRST_READ || size > MAX_READ {
        return parsed.into_info();
    }
    parse(read_up_to(file, size)?).into_info()
}

fn read_up_to(file: &File, n: u64) -> Result<Vec<u8>, Error> {
    let mut data = Vec::new();
    // Read through a fresh handle onto the same open file, from the start.
    let mut reader = file.try_clone().map_err(|e| Error(format!("read: {e}")))?;
    std::io::Seek::rewind(&mut reader).map_err(|e| Error(format!("read: {e}")))?;
    reader
        .take(n)
        .read_to_end(&mut data)
        .map_err(|e| Error(format!("read: {e}")))?;
    Ok(data)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Format {
    Jpeg,
    Png,
    Webp,
    Gif,
    Bmp,
    Heif,
    Jxl,
    /// TIFF and the RAW formats built on it (DNG, NEF, ARW, CR2).
    Tiff,
    Orf,
    Rw2,
    Raf,
    Cr3,
}

impl Format {
    fn detect(d: &[u8]) -> Option<Self> {
        Some(match d {
            [0xff, 0xd8, 0xff, ..] => Self::Jpeg,
            [0x89, b'P', b'N', b'G', ..] => Self::Png,
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => Self::Webp,
            [b'G', b'I', b'F', b'8', ..] => Self::Gif,
            [b'B', b'M', ..] => Self::Bmp,
            [b'I', b'I', b'*', 0, ..] | [b'M', b'M', 0, b'*', ..] => Self::Tiff,
            [b'I', b'I', b'R', b'O' | b'S', ..] | [b'M', b'M', b'O', b'R', ..] => Self::Orf,
            [b'I', b'I', b'U', 0, ..] => Self::Rw2,
            [0xff, 0x0a, ..] | [0, 0, 0, 0x0c, b'J', b'X', b'L', b' ', ..] => Self::Jxl,
            _ if d.starts_with(b"FUJIFILMCCD-RAW ") => Self::Raf,
            [
                _,
                _,
                _,
                _,
                b'f',
                b't',
                b'y',
                b'p',
                b'c',
                b'r',
                b'x',
                b' ',
                ..,
            ] => Self::Cr3,
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => Self::Heif,
            _ => return None,
        })
    }

    /// Whether the size from the image's own header is already upright: HEIF's `irot` and JPEG
    /// XL's orientation field are part of the image, and imagesize applies them. Every other
    /// format is turned by its EXIF orientation.
    fn upright(self) -> bool {
        matches!(self, Self::Heif | Self::Jxl)
    }
}

struct Parsed {
    format: Option<Format>,
    /// Stored size, before EXIF orientation (unless format.upright()).
    size: Option<(u32, u32)>,
    fields: Option<Fields>,
    /// False if something pointed past the data read, so reading the whole file may do better.
    complete: bool,
}

fn parse(data: Vec<u8>) -> Parsed {
    let format = Format::detect(&data);
    let mut complete = true;
    let mut size = None;
    let mut exif = Err(Error("no EXIF".into()));
    match format {
        None => {}
        Some(Format::Raf) => {
            let raf = raf(&data);
            complete &= raf.is_some();
            if let Some(raf) = raf {
                size = raf.cropped_size;
                exif = container_exif(raf.jpeg);
            }
        }
        Some(Format::Cr3) => exif = cr3_exif(&data),
        Some(f @ (Format::Tiff | Format::Orf | Format::Rw2)) => {
            let walked = tiff_size(&data, f);
            complete &= !walked.truncated;
            size = walked.size;
            // Put the standard TIFF magic in place of ORF's and RW2's, which only differ there.
            let mut data = data;
            if f != Format::Tiff {
                let magic = if data[0] == b'I' {
                    [0x2a, 0]
                } else {
                    [0, 0x2a]
                };
                data[2..4].copy_from_slice(&magic);
            }
            exif = Reader::new()
                .read_raw(data)
                .map(|e| Fields::from_exif(&e, None))
                .map_err(exif_error);
            // RAW sizes in EXIF are the developed image's, as are DNG's crop size and RW2's
            // borders, and are preferred to the sensor's; tiff_size worked that out.
            if let (Some(PreferExif), Ok(fields)) = (walked.prefer, &exif) {
                size = fields.pixel_dimensions().or(size);
            }
        }
        Some(Format::Jxl) => {
            size = imagesize::blob_size(&data).ok().map(dims);
            exif = jxl_exif(&data);
        }
        Some(_) => {
            size = imagesize::blob_size(&data).ok().map(dims);
            exif = container_exif(&data);
        }
    }
    if format == Some(Format::Cr3) {
        // CR3's own headers don't give the size simply; EXIF does.
        size = exif.as_ref().ok().and_then(Fields::pixel_dimensions);
    }
    if format.is_some() && format != Some(Format::Raf) && format != Some(Format::Cr3) {
        complete &= size.is_some();
    }
    let fields = match exif {
        Ok(f) => Some(f),
        Err(e) => {
            complete &= e.0 == "no EXIF";
            None
        }
    };
    Parsed {
        format,
        size,
        fields,
        complete,
    }
}

fn dims(s: imagesize::ImageSize) -> (u32, u32) {
    let clamp = |v: usize| u32::try_from(v).unwrap_or(u32::MAX);
    (clamp(s.width), clamp(s.height))
}

fn exif_error(e: exif::Error) -> Error {
    match e {
        exif::Error::NotFound(_) => Error("no EXIF".into()),
        e => Error(format!("EXIF: {e}")),
    }
}

fn container_exif(data: &[u8]) -> Result<Fields, Error> {
    Reader::new()
        .read_from_container(&mut Cursor::new(data))
        .map(|e| Fields::from_exif(&e, None))
        .map_err(exif_error)
}

impl Parsed {
    fn into_info(self) -> Result<Info, Error> {
        let Some(format) = self.format else {
            return Err(Error("not an image format this driver reads".into()));
        };
        if self.size.is_none() && self.fields.is_none() {
            return Err(Error(format!("{format:?}: no size or EXIF found")));
        }
        let orientation = self.fields.as_ref().and_then(|f| f.uint(Tag::Orientation));
        let (mut width, mut height) = self.size.map(|(w, h)| (i64::from(w), i64::from(h))).unzip();
        // Orientations 5 to 8 turn the picture a quarter turn.
        if !format.upright() && matches!(orientation, Some(5..=8)) {
            (width, height) = (height, width);
        }
        let (capture, exposure, tags) = match &self.fields {
            Some(f) => (f.capture(), Some(f.exposure()), f.tags()),
            None => (Capture::default(), None, Tags::new()),
        };
        Ok(Info {
            kind: "image",
            width,
            height,
            capture,
            tags,
            detail: Detail::Photo(exposure),
        })
    }
}

/// The primary image's EXIF fields (not the thumbnail's).
struct Fields(Vec<(Tag, Value)>);

impl Fields {
    /// `context` overrides the context of every field: CR3 stores the Exif and GPS IFDs as
    /// separate TIFFs, where they look like the main IFD.
    fn from_exif(exif: &exif::Exif, context: Option<Context>) -> Self {
        Self(
            exif.fields()
                .filter(|f| f.ifd_num == In::PRIMARY)
                .map(|f| {
                    (
                        context.map_or(f.tag, |c| Tag(c, f.tag.number())),
                        f.value.clone(),
                    )
                })
                .collect(),
        )
    }

    fn get(&self, tag: Tag) -> Option<&Value> {
        self.0.iter().find(|(t, _)| *t == tag).map(|(_, v)| v)
    }

    fn ascii(&self, tag: Tag) -> Option<String> {
        let Some(Value::Ascii(parts)) = self.get(tag) else {
            return None;
        };
        let s = String::from_utf8_lossy(parts.first()?);
        let s = s.trim_matches(|c: char| c == '\0' || c.is_whitespace());
        (!s.is_empty()).then(|| truncate(s.to_owned(), MAX_TAG_VALUE))
    }

    fn bytes(&self, tag: Tag) -> Option<&[u8]> {
        match self.get(tag)? {
            Value::Ascii(parts) => parts.first().map(Vec::as_slice),
            _ => None,
        }
    }

    fn uint(&self, tag: Tag) -> Option<i64> {
        self.get(tag)?.get_uint(0).map(i64::from)
    }

    fn real(&self, tag: Tag) -> Option<f64> {
        let v = match self.get(tag)? {
            Value::Rational(r) => r.first()?.to_f64(),
            Value::SRational(r) => r.first()?.to_f64(),
            v => f64::from(v.get_uint(0)?),
        };
        v.is_finite().then_some(v)
    }

    fn pixel_dimensions(&self) -> Option<(u32, u32)> {
        let w = self.get(Tag::PixelXDimension)?.get_uint(0)?;
        let h = self.get(Tag::PixelYDimension)?.get_uint(0)?;
        (w > 0 && h > 0).then_some((w, h))
    }

    fn capture(&self) -> Capture {
        let mut c = Capture {
            created: self.created(),
            make: self.ascii(Tag::Make),
            model: self.ascii(Tag::Model),
            ..Capture::default()
        };
        if let (Some(lat), Some(lon)) = (
            self.degrees(Tag::GPSLatitude, Tag::GPSLatitudeRef, b'S'),
            self.degrees(Tag::GPSLongitude, Tag::GPSLongitudeRef, b'W'),
        ) {
            let below_sea = self.uint(Tag::GPSAltitudeRef) == Some(1);
            let alt = self
                .real(Tag::GPSAltitude)
                .map(|a| if below_sea { -a } else { a });
            c.set_position(lat, lon, alt);
        }
        c
    }

    /// A GPS coordinate in degrees, from degrees, minutes and seconds.
    fn degrees(&self, tag: Tag, reference: Tag, negative: u8) -> Option<f64> {
        let Value::Rational(dms) = self.get(tag)? else {
            return None;
        };
        let part = |i: usize| {
            dms.get(i)
                .map_or(Some(0.0), |r| (r.denom != 0).then(|| r.to_f64()))
        };
        let deg = part(0)? + part(1)? / 60.0 + part(2)? / 3600.0;
        // A missing reference is read as N or E, rather than losing the position.
        let south_or_west = self.bytes(reference).and_then(<[u8]>::first) == Some(&negative);
        let sign = if south_or_west { -1.0 } else { 1.0 };
        (!dms.is_empty()).then_some(sign * deg)
    }

    /// When the photo was taken, falling back to when it was digitized, then last modified.
    fn created(&self) -> Option<Timestamp> {
        [
            (
                Tag::DateTimeOriginal,
                Tag::SubSecTimeOriginal,
                Tag::OffsetTimeOriginal,
            ),
            (
                Tag::DateTimeDigitized,
                Tag::SubSecTimeDigitized,
                Tag::OffsetTimeDigitized,
            ),
            (Tag::DateTime, Tag::SubSecTime, Tag::OffsetTime),
        ]
        .into_iter()
        .find_map(|(time, subsec, offset)| {
            let mut dt = DateTime::from_ascii(self.bytes(time)?).ok()?;
            if let Some(s) = self.bytes(subsec) {
                dt.parse_subsec(s).ok();
            }
            if let Some(o) = self.bytes(offset) {
                dt.parse_offset(o).ok();
            }
            Timestamp::new(
                (dt.year, dt.month, dt.day),
                (dt.hour, dt.minute, dt.second),
                dt.nanosecond
                    .and_then(|ns| u16::try_from(ns / 1_000_000).ok()),
                dt.offset,
            )
        })
    }

    fn exposure(&self) -> Exposure {
        // 65535 means "too high to fit", and the real value is in another tag.
        let iso = self
            .uint(Tag::PhotographicSensitivity)
            .filter(|&i| i > 0 && i < 65535);
        Exposure {
            lens: self.ascii(Tag::LensModel),
            exposure_time: self.real(Tag::ExposureTime).filter(|&t| t > 0.0),
            f_number: self.real(Tag::FNumber).filter(|&f| f > 0.0),
            iso: iso
                .or_else(|| self.uint(Tag::ISOSpeed))
                // Panasonic RW2 keeps it in IFD 0, as tag 0x17, rather than in EXIF.
                .or_else(|| self.uint(Tag(Context::Tiff, 0x17)))
                .filter(|&i| i > 0 && i < 65535),
            focal_length: self.real(Tag::FocalLength).filter(|&f| f > 0.0),
            focal_length_35mm: self.uint(Tag::FocalLengthIn35mmFilm).filter(|&f| f > 0),
            exposure_bias: self.real(Tag::ExposureBiasValue),
            flash: self.uint(Tag::Flash).map(|f| f & 1 == 1),
            orientation: self.uint(Tag::Orientation).filter(|o| (1..=8).contains(o)),
            software: self.ascii(Tag::Software),
        }
    }

    /// Every field, by name, as exif's display formatting gives it. MakerNote and other large
    /// binary values are left out: they're opaque and can be hundreds of kilobytes.
    fn tags(&self) -> Tags {
        self.0
            .iter()
            .filter(|(tag, value)| {
                *tag != Tag::MakerNote && !matches!(value, Value::Undefined(b, _) if b.len() > 256)
            })
            .filter_map(|(tag, value)| {
                // Text as it is (exif's display would quote it), and blank text left out.
                let shown = match value {
                    Value::Ascii(parts) => parts
                        .iter()
                        .map(|p| String::from_utf8_lossy(p))
                        .map(|p| {
                            p.trim_matches(|c: char| c == '\0' || c.is_whitespace())
                                .to_owned()
                        })
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>()
                        .join(", "),
                    v => v.display_as(*tag).to_string(),
                };
                (!shown.is_empty()).then(|| (tag.to_string(), truncate(shown, MAX_TAG_VALUE)))
            })
            .take(MAX_TAGS)
            .collect()
    }
}

/// Marks a TIFF whose size is best taken from EXIF's PixelXDimension when present.
#[derive(Clone, Copy)]
struct PreferExif;

/// Width and height.
type Size = (u32, u32);

struct TiffSize {
    size: Option<Size>,
    prefer: Option<PreferExif>,
    truncated: bool,
}

/// The developed image's size, from a TIFF's IFDs. RAW files carry a small preview as IFD 0 and
/// the full image in a later IFD or a SubIFD, and include border pixels the developed image
/// leaves out. In order:
///
/// 1. DNG's DefaultCropSize (also in ARW), the developed size exactly.
/// 2. RW2's sensor borders.
/// 3. For other RAW, EXIF's PixelXDimension, which is the size the camera's own JPEG would be.
///    (The caller does that, as it has the EXIF.)
/// 4. The largest full-resolution IFD's ImageWidth and ImageLength. For a plain TIFF that's the
///    image itself.
fn tiff_size(data: &[u8], format: Format) -> TiffSize {
    let le = data.starts_with(b"II");
    let u16_at = |o: usize| -> Option<u16> {
        let b = data.get(o..o.checked_add(2)?)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let b: [u8; 4] = data.get(o..o.checked_add(4)?)?.try_into().ok()?;
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };

    let mut truncated = false;
    let mut raw = matches!(format, Format::Orf | Format::Rw2) || data.get(8..10) == Some(b"CR");
    // The largest full-resolution IFD so far: its size, and its DefaultCropSize.
    let mut best: Option<(Size, Option<Size>)> = None;
    let mut rw2_borders = [None::<u32>; 4];
    let mut visited = Vec::new();
    let mut queue: Vec<(usize, u8)> = u32_at(4).map(|o| vec![(o as usize, 0)]).unwrap_or_default();

    while let Some((offset, depth)) = queue.pop() {
        if offset == 0 || visited.contains(&offset) || visited.len() >= MAX_IFDS {
            continue;
        }
        visited.push(offset);
        let Some(count) = u16_at(offset).map(usize::from) else {
            truncated = true;
            continue;
        };
        let (mut subfile, mut width, mut height, mut crop) = (0, None, None, None);
        for i in 0..count.min(MAX_IFD_ENTRIES) {
            let entry = offset + 2 + 12 * i;
            let (Some(tag), Some(kind), Some(n)) =
                (u16_at(entry), u16_at(entry + 2), u32_at(entry + 4))
            else {
                truncated = true;
                break;
            };
            let unit: usize = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            };
            let len = unit.saturating_mul(n as usize);
            let at = if len <= 4 {
                entry + 8
            } else {
                u32_at(entry + 8).map_or(usize::MAX, |o| o as usize)
            };
            // The i-th value as an unsigned integer; a RATIONAL is rounded.
            let value = |i: usize| -> Option<u32> {
                if i >= n as usize {
                    return None;
                }
                let o = at.checked_add(i.checked_mul(unit)?)?;
                match kind {
                    1 | 7 => data.get(o).map(|&b| u32::from(b)),
                    3 => u16_at(o).map(u32::from),
                    4 | 13 => u32_at(o),
                    5 => {
                        let (num, den) = (u32_at(o)?, u32_at(o.checked_add(4)?)?);
                        (den != 0).then(|| (f64::from(num) / f64::from(den)).round() as u32)
                    }
                    _ => None,
                }
            };
            let mut need = |v: Option<u32>| {
                truncated |= v.is_none() && at != usize::MAX && at >= data.len();
                v
            };
            match tag {
                0xfe => subfile = need(value(0)).unwrap_or(0),
                0x100 => width = need(value(0)),
                0x101 => height = need(value(0)),
                0x106 if matches!(need(value(0)), Some(32803 | 34892)) => raw = true, // CFA, LinearRaw
                0xc620 => crop = need(value(0)).zip(value(1)),
                0x14a if depth < 2 => {
                    for j in 0..(n as usize).min(16) {
                        if let Some(o) = need(value(j)) {
                            queue.push((o as usize, depth + 1));
                        }
                    }
                }
                // RW2's SensorTopBorder, SensorLeftBorder, SensorBottomBorder, SensorRightBorder.
                0x04..=0x07 if format == Format::Rw2 && depth == 0 => {
                    rw2_borders[usize::from(tag - 4)] = need(value(0));
                }
                _ => {}
            }
        }
        // Bit 0 of NewSubfileType marks a reduced-resolution copy, such as a preview.
        if subfile & 1 == 0
            && let (Some(w), Some(h)) = (width.filter(|&w| w > 0), height.filter(|&h| h > 0))
        {
            let area = |(w, h): (u32, u32)| u64::from(w) * u64::from(h);
            if best.is_none_or(|(size, _)| area((w, h)) > area(size)) {
                best = Some(((w, h), crop.filter(|&(w, h)| w > 0 && h > 0)));
            }
        }
        match u32_at(offset + 2 + 12 * count) {
            Some(next) => queue.push((next as usize, depth)),
            None => truncated = true,
        }
    }

    let rw2 = match rw2_borders {
        [Some(top), Some(left), Some(bottom), Some(right)] if bottom > top && right > left => {
            Some((right - left, bottom - top))
        }
        _ => None,
    };
    let crop = best.and_then(|(_, crop)| crop).or(rw2);
    TiffSize {
        size: crop.or(best.map(|(size, _)| size)),
        prefer: (raw && crop.is_none()).then_some(PreferExif),
        truncated,
    }
}

struct Raf<'a> {
    jpeg: &'a [u8],
    cropped_size: Option<(u32, u32)>,
}

/// A Fujifilm RAF: a fixed header pointing at an embedded JPEG (which carries the EXIF) and at a
/// directory of RAF records, one of which is the developed image's size.
fn raf(data: &[u8]) -> Option<Raf<'_>> {
    let be16 = |o: usize| data.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let be32 = |o: usize| -> Option<usize> {
        let b: [u8; 4] = data.get(o..o + 4)?.try_into().ok()?;
        Some(u32::from_be_bytes(b) as usize)
    };
    let (jpeg_at, jpeg_len, dir_at) = (be32(84)?, be32(88)?, be32(92)?);
    let jpeg = data.get(jpeg_at..jpeg_at.checked_add(jpeg_len)?)?;

    // Records are a big-endian count, then (tag, size, data) each. 0x111 is RawImageCroppedSize:
    // height, then width.
    let mut cropped_size = None;
    let records = be32(dir_at)?;
    let mut at = dir_at + 4;
    for _ in 0..records.min(1024) {
        let (tag, len) = (be16(at)?, usize::from(be16(at + 2)?));
        if tag == 0x111 && len >= 4 {
            let (h, w) = (be16(at + 4)?, be16(at + 6)?);
            cropped_size = (w > 0 && h > 0).then_some((u32::from(w), u32::from(h)));
            break;
        }
        at += 4 + len;
    }
    Some(Raf { jpeg, cropped_size })
}

/// ISO base media file format boxes in `data`, as (type, payload). Stops at the first malformed
/// box. A `uuid` box's payload starts with its 16-byte UUID.
fn boxes(data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = data;
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(rest.get(0..4)?.try_into().ok()?);
        let kind: [u8; 4] = rest.get(4..8)?.try_into().ok()?;
        let (header, size) = match size {
            0 => (8, rest.len()),
            1 => (
                16,
                usize::try_from(u64::from_be_bytes(rest.get(8..16)?.try_into().ok()?)).ok()?,
            ),
            n => (8, n as usize),
        };
        let payload = rest.get(header..size)?;
        rest = &rest[size..];
        Some((kind, payload))
    })
}

/// Canon's CR3 keeps its EXIF as four TIFFs in boxes inside its `moov`: CMT1 is IFD 0, CMT2 the
/// Exif IFD, CMT3 the maker notes (skipped), and CMT4 the GPS IFD.
fn cr3_exif(data: &[u8]) -> Result<Fields, Error> {
    const CANON: [u8; 16] = *b"\x85\xc0\xb6\x87\x82\x0f\x11\xe0\x81\x11\xf4\xce\x46\x2b\x6a\x48";
    let canon = boxes(data)
        .find(|(kind, _)| kind == b"moov")
        .and_then(|(_, moov)| {
            boxes(moov).find(|(kind, payload)| kind == b"uuid" && payload.starts_with(&CANON))
        })
        .ok_or_else(|| Error("CR3: metadata boxes not found".into()))?;
    let mut fields = Vec::new();
    for (kind, payload) in boxes(&canon.1[16..]) {
        let context = match &kind {
            b"CMT1" => Context::Tiff,
            b"CMT2" => Context::Exif,
            b"CMT4" => Context::Gps,
            _ => continue,
        };
        let exif = Reader::new()
            .read_raw(payload.to_vec())
            .map_err(exif_error)?;
        fields.extend(Fields::from_exif(&exif, Some(context)).0);
    }
    if fields.is_empty() {
        return Err(Error("no EXIF".into()));
    }
    Ok(Fields(fields))
}

/// JPEG XL's `Exif` box: a 4-byte offset to the TIFF header, then the TIFF. A bare codestream
/// has no box, and so no EXIF.
fn jxl_exif(data: &[u8]) -> Result<Fields, Error> {
    let tiff = boxes(data)
        .find(|(kind, _)| kind == b"Exif")
        .and_then(|(_, p)| {
            let skip = u32::from_be_bytes(p.get(0..4)?.try_into().ok()?) as usize;
            p.get(4usize.checked_add(skip)?..)
        })
        .ok_or_else(|| Error("no EXIF".into()))?;
    Reader::new()
        .read_raw(tiff.to_vec())
        .map(|e| Fields::from_exif(&e, None))
        .map_err(exif_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_formats() {
        let cases: &[(&[u8], Option<Format>)] = &[
            (b"\xff\xd8\xff\xe1", Some(Format::Jpeg)),
            (b"II*\0\x08\0\0\0", Some(Format::Tiff)),
            (b"MM\0*\0\0\0\x08", Some(Format::Tiff)),
            (b"IIRO\x08\0\0\0", Some(Format::Orf)),
            (b"IIU\0\x08\0\0\0", Some(Format::Rw2)),
            (b"FUJIFILMCCD-RAW 0201", Some(Format::Raf)),
            (b"\0\0\0\x18ftypcrx \0\0\0\x01", Some(Format::Cr3)),
            (b"\0\0\0\x18ftypheic\0\0\0\0", Some(Format::Heif)),
            (b"\0\0\0\x0cJXL \r\n\x87\n", Some(Format::Jxl)),
            (b"\xff\x0a", Some(Format::Jxl)),
            (b"hello", None),
            (b"", None),
        ];
        for (data, want) in cases {
            assert_eq!(Format::detect(data), *want, "{data:?}");
        }
    }

    #[test]
    fn boxes_stop_at_malformed() {
        let mut d = Vec::new();
        d.extend_from_slice(b"\0\0\0\x0cabcdXYZW");
        d.extend_from_slice(b"\0\0\0\x09efgh!");
        d.extend_from_slice(b"\0\0\x10\0ijkl"); // claims 4096 bytes
        let got: Vec<_> = boxes(&d).collect();
        assert_eq!(got, vec![(*b"abcd", &b"XYZW"[..]), (*b"efgh", &b"!"[..])]);
        assert_eq!(boxes(b"\0\0\0\x04abcd").count(), 0); // smaller than its own header
        assert_eq!(
            boxes(b"\0\0\0\x01abcd\xff\xff\xff\xff\xff\xff\xff\xff").count(),
            0
        );
    }

    #[test]
    fn tiff_ifd_loops_and_truncation() {
        // IFD 0 at 8, with one entry (ImageWidth = 100) and a next-IFD pointer back to itself.
        let mut d = b"II*\0\x08\0\0\0\x01\0".to_vec();
        d.extend_from_slice(&[0x00, 0x01, 3, 0, 1, 0, 0, 0, 100, 0, 0, 0]);
        d.extend_from_slice(&8u32.to_le_bytes());
        let t = tiff_size(&d, Format::Tiff);
        assert!(!t.truncated);
        assert_eq!(t.size, None); // no height
        // Cut off mid-entry.
        let t = tiff_size(&d[..14], Format::Tiff);
        assert!(t.truncated);
        // IFD offset far past the end.
        let t = tiff_size(b"II*\0\xff\xff\xff\x7f", Format::Tiff);
        assert!(t.truncated);
    }
}
