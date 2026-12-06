//! Reads a media file's container and stream headers with FFmpeg.
//!
//! This is the only module allowed `unsafe`. Everything FFmpeg hands back is copied into the plain
//! Rust values below before [`probe`] returns, so no pointer into FFmpeg's memory escapes it.
//!
//! FFmpeg reads the file through read and seek callbacks over an already-open [`File`], never by
//! name, and the FFmpeg it links (`ffmpeg_info` in CMakeLists.txt) has no decoders: demuxers and
//! parsers fill in the stream parameters, so no pixels or samples are ever decoded.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::marker::PhantomData;
use std::os::unix::fs::FileExt;
use std::ptr::{self, NonNull};
use std::{fmt, io, slice};

use crate::media::{MAX_TAG_KEY, MAX_TAG_VALUE, MAX_TAGS, Tags, truncate};

#[allow(
    dead_code,
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    unnecessary_transmutes,
    clippy::all
)]
mod sys {
    include!(concat!(env!("OUT_DIR"), "/ffmpeg.rs"));
}
use sys::*;

const IO_BUFFER_SIZE: usize = 64 * 1024;
/// The most memory FFmpeg may allocate in one piece. A demuxer sizes its tables from the file, so
/// a crafted header could otherwise ask for gigabytes.
const MAX_ALLOC: usize = 256 << 20;

// Function-like macros, which bindgen can't translate.
const fn averror(errno: c_int) -> c_int {
    -errno
}
const fn fferrtag(tag: &[u8; 4]) -> c_int {
    -(tag[0] as c_int | (tag[1] as c_int) << 8 | (tag[2] as c_int) << 16 | (tag[3] as c_int) << 24)
}
const ERROR_EOF: c_int = fferrtag(b"EOF ");
const NOPTS_VALUE: i64 = i64::MIN;
const TIME_BASE: f64 = 1_000_000.0;

#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn error(context: &str, err: c_int) -> Error {
    let mut buf = [0 as c_char; 128];
    // SAFETY: av_strerror writes at most buf.len() bytes, NUL-terminated, even for unknown codes.
    unsafe { av_strerror(err, buf.as_mut_ptr(), buf.len()) };
    // SAFETY: as above, buf holds a NUL-terminated string.
    let msg = unsafe { CStr::from_ptr(buf.as_ptr()) };
    Error(format!("{context}: {}", msg.to_string_lossy()))
}

fn oom() -> Error {
    Error("out of memory".into())
}

pub struct Probe {
    /// FFmpeg's demuxer name, such as `mov,mp4,m4a,3gp,3g2,mj2` or `matroska,webm`.
    pub format: String,
    pub format_name: Option<String>,
    /// Seconds.
    pub duration: Option<f64>,
    /// Bits per second, over the whole file.
    pub bit_rate: Option<i64>,
    pub tags: Tags,
    pub streams: Vec<Stream>,
    pub chapters: Vec<Chapter>,
}

#[derive(Default)]
pub struct Stream {
    pub index: i64,
    /// `video`, `audio`, `subtitle`, `data`, `attachment` or `unknown`.
    pub kind: &'static str,
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub bit_rate: Option<i64>,
    pub duration: Option<f64>,
    pub frames: Option<i64>,
    /// FFmpeg's names for the disposition flags set, such as `default` or `attached_pic`.
    pub disposition: Vec<String>,
    pub tags: Tags,

    pub width: Option<i64>,
    pub height: Option<i64>,
    /// Reduced, as (num, den).
    pub sample_aspect_ratio: Option<(i64, i64)>,
    /// Degrees clockwise to turn the picture to display it upright: 0, 90, 180 or 270.
    pub rotation: Option<i64>,
    pub frame_rate: Option<f64>,
    pub pix_fmt: Option<String>,
    /// Bits per sample, for both video (per component) and audio.
    pub bit_depth: Option<i64>,
    pub color_range: Option<String>,
    pub color_space: Option<String>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    /// `dolby_vision`, `pq` (HDR10 and HDR10+) or `hlg`.
    pub hdr: Option<&'static str>,

    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub channel_layout: Option<String>,
    pub sample_fmt: Option<String>,
}

pub struct Chapter {
    /// Seconds.
    pub start: f64,
    pub end: Option<f64>,
    pub title: Option<String>,
}

/// Reads the headers of the media file open as `file`.
pub fn probe(file: &File) -> Result<Probe, Error> {
    // SAFETY: plain setters of global state, called before FFmpeg does anything else.
    unsafe {
        av_log_set_level(AV_LOG_ERROR as c_int);
        av_max_alloc(MAX_ALLOC);
    }
    let size = file
        .metadata()
        .map_err(|e| Error(format!("stat: {e}")))?
        .len();
    let mut source = Source {
        file,
        size: i64::try_from(size).unwrap_or(i64::MAX),
        pos: 0,
    };
    // Each borrows the one before, so the compiler enforces that they're freed in reverse order.
    let io = Io::new(&mut source)?;
    let input = Input::open(&io)?;
    Ok(input.read())
}

/// The file, as FFmpeg's read and seek callbacks see it.
struct Source<'f> {
    file: &'f File,
    size: i64,
    pos: i64,
}

unsafe extern "C" fn read_packet(opaque: *mut c_void, buf: *mut u8, buf_size: c_int) -> c_int {
    // SAFETY: opaque is the Source given to avio_alloc_context, which Io's borrow keeps alive and
    // otherwise untouched until the context is freed.
    let source = unsafe { &mut *opaque.cast::<Source>() };
    let Ok(len) = usize::try_from(buf_size) else {
        return averror(libc::EINVAL);
    };
    if len == 0 {
        return 0;
    }
    // SAFETY: FFmpeg passes a buffer valid for buf_size bytes, which it doesn't touch meanwhile.
    let buf = unsafe { slice::from_raw_parts_mut(buf, len) };
    let Ok(pos) = u64::try_from(source.pos) else {
        return averror(libc::EINVAL);
    };
    loop {
        match source.file.read_at(buf, pos) {
            Ok(0) => return ERROR_EOF,
            Ok(n) => {
                // n <= len, which fits in c_int.
                source.pos = source.pos.saturating_add(n as i64);
                return n as c_int;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return averror(e.raw_os_error().unwrap_or(libc::EIO)),
        }
    }
}

unsafe extern "C" fn seek(opaque: *mut c_void, offset: i64, whence: c_int) -> i64 {
    // SAFETY: as in read_packet.
    let source = unsafe { &mut *opaque.cast::<Source>() };
    let base = match whence & !(AVSEEK_FORCE as c_int) {
        w if w == AVSEEK_SIZE as c_int => return source.size,
        libc::SEEK_SET => 0,
        libc::SEEK_CUR => source.pos,
        libc::SEEK_END => source.size,
        _ => return averror(libc::EINVAL).into(),
    };
    match base.checked_add(offset) {
        Some(pos) if pos >= 0 => {
            source.pos = pos;
            pos
        }
        _ => averror(libc::EINVAL).into(),
    }
}

/// An AVIOContext reading from a Source.
struct Io<'s> {
    ctx: NonNull<AVIOContext>,
    _source: PhantomData<&'s mut Source<'s>>,
}

impl<'s> Io<'s> {
    fn new(source: &'s mut Source<'_>) -> Result<Self, Error> {
        // SAFETY: a plain allocation.
        let buf = unsafe { av_malloc(IO_BUFFER_SIZE) }.cast::<u8>();
        if buf.is_null() {
            return Err(oom());
        }
        // SAFETY: buf is av_malloc'd and IO_BUFFER_SIZE long. The context takes ownership of it.
        // The opaque pointer stays valid as long as Self, which holds the borrow of source.
        let ctx = unsafe {
            avio_alloc_context(
                buf,
                IO_BUFFER_SIZE as c_int,
                0,
                ptr::from_mut(source).cast(),
                Some(read_packet),
                None,
                Some(seek),
            )
        };
        match NonNull::new(ctx) {
            Some(ctx) => Ok(Self {
                ctx,
                _source: PhantomData,
            }),
            None => {
                // SAFETY: buf came from av_malloc and the failed call didn't take it.
                unsafe { av_free(buf.cast()) };
                Err(oom())
            }
        }
    }
}

impl Drop for Io<'_> {
    fn drop(&mut self) {
        let mut ctx = self.ctx.as_ptr();
        // SAFETY: ctx is live and nothing else refers to it any more (Input, which did, borrows
        // self and so is already gone). FFmpeg may have replaced the buffer, so free the current
        // one, not the one passed in.
        unsafe {
            av_freep(ptr::addr_of_mut!((*ctx).buffer).cast());
            avio_context_free(&mut ctx);
        }
    }
}

/// An opened AVFormatContext, with its stream info read.
struct Input<'io> {
    ctx: NonNull<AVFormatContext>,
    _io: PhantomData<&'io Io<'io>>,
}

impl<'io> Input<'io> {
    fn open(io: &'io Io<'_>) -> Result<Self, Error> {
        // SAFETY: a plain allocation.
        let mut ctx = unsafe { avformat_alloc_context() };
        if ctx.is_null() {
            return Err(oom());
        }
        // SAFETY: ctx is a fresh context. With pb set beforehand, FFmpeg marks the I/O as the
        // caller's (AVFMT_FLAG_CUSTOM_IO) and never frees it; Io does.
        let err = unsafe {
            (*ctx).pb = io.ctx.as_ptr();
            avformat_open_input(&mut ctx, ptr::null(), ptr::null(), ptr::null_mut())
        };
        if err < 0 {
            // avformat_open_input has freed ctx.
            return Err(error("unrecognised format", err));
        }
        let ctx = NonNull::new(ctx).ok_or_else(oom)?;
        let input = Self {
            ctx,
            _io: PhantomData,
        };
        // SAFETY: ctx is open.
        let err = unsafe { avformat_find_stream_info(input.ctx.as_ptr(), ptr::null_mut()) };
        if err < 0 {
            return Err(error("cannot read stream info", err));
        }
        Ok(input)
    }

    fn read(&self) -> Probe {
        let found = self.rescan();
        // SAFETY: ctx is open, and FFmpeg doesn't change it while no call into it is running.
        let ctx = unsafe { self.ctx.as_ref() };
        // SAFETY: an opened context always has its input format.
        let iformat = unsafe { &*ctx.iformat };
        Probe {
            // SAFETY: (both) static strings, or null.
            format: unsafe { string(iformat.name) }.unwrap_or_default(),
            format_name: unsafe { string(iformat.long_name) },
            duration: (ctx.duration != NOPTS_VALUE && ctx.duration > 0)
                .then(|| ctx.duration as f64 / TIME_BASE),
            bit_rate: positive(ctx.bit_rate),
            // SAFETY: (all three) the context's own dictionary and arrays, of the stated length.
            tags: unsafe { tags(ctx.metadata) },
            streams: unsafe { array(ctx.streams, ctx.nb_streams) }
                .iter()
                .enumerate()
                // SAFETY: each entry is a live stream. (A stream the rescan added has no entry
                // in parsed.)
                .map(|(i, &st)| stream(unsafe { &*st }, found.get(i).copied().unwrap_or_default()))
                .collect(),
            chapters: unsafe { array(ctx.chapters, ctx.nb_chapters) }
                .iter()
                // SAFETY: each entry is a live chapter.
                .map(|&ch| chapter(unsafe { &*ch }))
                .collect(),
        }
    }
}

impl Input<'_> {
    /// What packets reveal about each stream that its parameters don't: see [`Found`].
    ///
    /// find_stream_info runs the parsers, but for MPEG-TS and PS it then reads the end of the
    /// file to estimate the duration and closes every parser, losing what they found. DV's size
    /// is only ever set by its decoder. If a video stream is left without its format or size that
    /// way, go back to the start and read packets, through fresh parsers, until each has them or
    /// MAX_RESCAN_PACKETS have gone by. Nothing is decoded.
    fn rescan(&self) -> Vec<Found> {
        const MAX_RESCAN_PACKETS: usize = 1000;
        let ctx = self.ctx.as_ptr();
        let streams = || {
            // SAFETY: ctx is open, and its streams array is only replaced by calls into FFmpeg,
            // none of which run while the slice is in use.
            let ctx = unsafe { &*ctx };
            unsafe { array(ctx.streams, ctx.nb_streams) }
        };
        let parser_formats = |found: &mut [Found]| {
            for (f, &st) in found.iter_mut().zip(streams()) {
                if f.format < 0 {
                    // SAFETY: a live stream, whose parser is null or live.
                    f.format =
                        unsafe { av_stream_get_parser(st).as_ref() }.map_or(-1, |p| p.format);
                }
            }
        };
        // A video stream still missing something a rescan would find. For the format, that's
        // only codecs whose parsers set one; other parsers never do, and reading would be wasted.
        let missing = |found: &[Found]| {
            found.iter().zip(streams()).any(|(f, &st)| {
                // SAFETY: a live stream, with codec parameters.
                let (st, par) = unsafe { (&*st, &*(*st).codecpar) };
                let picture = par.codec_type == AVMEDIA_TYPE_VIDEO
                    && st.disposition & AV_DISPOSITION_ATTACHED_PIC as c_int == 0;
                let no_format = f.format < 0
                    && par.format < 0
                    && matches!(
                        par.codec_id,
                        AV_CODEC_ID_H264
                            | AV_CODEC_ID_HEVC
                            | AV_CODEC_ID_MPEG1VIDEO
                            | AV_CODEC_ID_MPEG2VIDEO
                            | AV_CODEC_ID_VC1
                            | AV_CODEC_ID_VP8
                            | AV_CODEC_ID_AV1
                    )
                    && header_pix_fmt(par, hevc_config(extradata(par)).as_ref()) < 0;
                let no_dv = par.codec_id == AV_CODEC_ID_DVVIDEO && par.width <= 0 && f.dv.is_none();
                picture && (no_format || no_dv)
            })
        };

        let mut found = vec![Found::default(); streams().len()];
        parser_formats(&mut found);
        if !missing(&found) {
            return found;
        }
        // SAFETY: ctx is open. A seek flushes the demuxer's buffered packets and its parsers.
        if unsafe { av_seek_frame(ctx, -1, 0, AVSEEK_FLAG_BYTE as c_int) } < 0 {
            return found;
        }
        // SAFETY: a plain allocation, freed below.
        let mut pkt = unsafe { av_packet_alloc() };
        if pkt.is_null() {
            return found;
        }
        for _ in 0..MAX_RESCAN_PACKETS {
            // SAFETY: ctx is open and pkt is a blank packet, which this unreferences after use.
            if unsafe { av_read_frame(ctx, pkt) } < 0 {
                break;
            }
            // SAFETY: av_read_frame filled pkt in; data is null or holds size bytes.
            let (index, data, size) = unsafe { ((*pkt).stream_index, (*pkt).data, (*pkt).size) };
            let stream = usize::try_from(index)
                .ok()
                .and_then(|i| Some((i, *streams().get(i)?)));
            if let (Some((i, st)), Ok(size)) = (stream, u32::try_from(size))
                && !data.is_null()
                // SAFETY: a live stream, with codec parameters.
                && unsafe { (*(*st).codecpar).codec_id } == AV_CODEC_ID_DVVIDEO
                && let Some(f) = found.get_mut(i).filter(|f| f.dv.is_none())
            {
                // SAFETY: data holds size bytes; the function checks there are enough to read
                // the header, and returns null or a static profile.
                f.dv =
                    unsafe { av_dv_frame_profile(ptr::null(), data, size).as_ref() }.map(Dv::from);
            }
            // SAFETY: pkt holds a packet from av_read_frame.
            unsafe { av_packet_unref(pkt) };
            // Streams can appear mid-file in MPEG-TS; any added now just aren't counted.
            parser_formats(&mut found);
            if !missing(&found) {
                break;
            }
        }
        // SAFETY: pkt came from av_packet_alloc.
        unsafe { av_packet_free(&mut pkt) };
        found
    }
}

/// What reading a stream's packets showed about it.
#[derive(Clone, Copy)]
struct Found {
    /// The pixel or sample format its parser worked out, or -1.
    format: c_int,
    dv: Option<Dv>,
}

impl Default for Found {
    fn default() -> Self {
        Self {
            format: -1,
            dv: None,
        }
    }
}

/// A DV frame's profile: the only source of its size and format without a decoder.
#[derive(Clone, Copy)]
struct Dv {
    width: c_int,
    height: c_int,
    pix_fmt: c_int,
    /// One frame's duration; the frame rate is its inverse.
    time_base: AVRational,
}

impl From<&AVDVProfile> for Dv {
    fn from(p: &AVDVProfile) -> Self {
        Self {
            width: p.width,
            height: p.height,
            pix_fmt: p.pix_fmt,
            time_base: p.time_base,
        }
    }
}

impl Drop for Input<'_> {
    fn drop(&mut self) {
        let mut ctx = self.ctx.as_ptr();
        // SAFETY: ctx is open, and closing it leaves the caller's pb alone.
        unsafe { avformat_close_input(&mut ctx) };
    }
}

fn stream(st: &AVStream, found: Found) -> Stream {
    // SAFETY: every stream has codec parameters.
    let par = unsafe { &*st.codecpar };
    let kind = match par.codec_type {
        AVMEDIA_TYPE_VIDEO => "video",
        AVMEDIA_TYPE_AUDIO => "audio",
        AVMEDIA_TYPE_SUBTITLE => "subtitle",
        AVMEDIA_TYPE_DATA => "data",
        AVMEDIA_TYPE_ATTACHMENT => "attachment",
        _ => "unknown",
    };
    let codec = (par.codec_id != AV_CODEC_ID_NONE)
        // SAFETY: returns a static string for any id.
        .then(|| unsafe { string(avcodec_get_name(par.codec_id)) })
        .flatten();
    let hevc = (par.codec_id == AV_CODEC_ID_HEVC)
        .then(|| hevc_config(extradata(par)))
        .flatten();
    let profile = match (par.profile, &hevc) {
        (AV_PROFILE_UNKNOWN, Some(h)) => h.profile,
        (p, _) => p,
    };
    let profile = (profile != AV_PROFILE_UNKNOWN)
        // SAFETY: returns a static string, or null if the codec has no such profile.
        .then(|| unsafe { string(avcodec_profile_name(par.codec_id, profile)) })
        .flatten();
    let disposition = (0..c_int::BITS)
        .map(|bit| 1 << bit)
        .filter(|flag| st.disposition & flag != 0)
        // SAFETY: returns a static string, or null for a flag it doesn't know.
        .filter_map(|flag| unsafe { string(av_disposition_to_string(flag)) })
        .collect::<Vec<_>>();
    // SAFETY: the stream's own dictionary.
    let tags = unsafe { tags(st.metadata) };
    // Only a decoder sets the pixel or sample format in the parameters. Parsers work it out from
    // the stream headers (an H.264 SPS, an AV1 sequence header) but avformat doesn't copy it over,
    // so take it from the stream's parser (see Input::parse_formats). MP4 and Matroska don't run
    // a parser on HEVC at all; for that, read the hvcC record.
    let format = [
        par.format,
        found.format,
        found.dv.map_or(-1, |dv| dv.pix_fmt),
        if par.codec_type == AVMEDIA_TYPE_VIDEO {
            header_pix_fmt(par, hevc.as_ref())
        } else {
            -1
        },
    ]
    .into_iter()
    .find(|&f| f >= 0)
    .unwrap_or(-1);

    let mut out = Stream {
        index: st.index.into(),
        kind,
        codec,
        profile,
        bit_rate: positive(par.bit_rate),
        duration: (st.duration != NOPTS_VALUE && st.duration > 0)
            .then(|| seconds(st.duration, st.time_base))
            .flatten(),
        frames: positive(st.nb_frames),
        disposition,
        tags,
        ..Stream::default()
    };

    if par.codec_type == AVMEDIA_TYPE_VIDEO {
        let attached_pic = st.disposition & AV_DISPOSITION_ATTACHED_PIC as c_int != 0;
        out.width = positive(par.width.into());
        out.height = positive(par.height.into());
        out.sample_aspect_ratio = sample_aspect_ratio(st, par);
        out.rotation = Some(rotation(par));
        if !attached_pic {
            out.frame_rate = rate(st.avg_frame_rate).or_else(|| rate(st.r_frame_rate));
        }
        // DV's frame profile is authoritative where the parameters are blank; its frame rate
        // replaces the demuxer's guess, which is a multiple of the real one.
        if let Some(dv) = found.dv.filter(|_| out.width.is_none()) {
            out.width = positive(dv.width.into());
            out.height = positive(dv.height.into());
            let fps = AVRational {
                num: dv.time_base.den,
                den: dv.time_base.num,
            };
            out.frame_rate = rate(fps).or(out.frame_rate);
        }
        if format >= 0 {
            // SAFETY: (both) return a static string or descriptor, or null for an unknown format.
            out.pix_fmt = unsafe { string(av_get_pix_fmt_name(format)) };
            let desc = unsafe { av_pix_fmt_desc_get(format) };
            // SAFETY: a static descriptor, which always has at least one component.
            out.bit_depth = unsafe { desc.as_ref() }
                .filter(|d| d.nb_components > 0)
                .and_then(|d| positive(d.comp[0].depth.into()));
        }
        // SAFETY: (all four) return a static string, or null for a value out of range.
        if par.color_range != AVCOL_RANGE_UNSPECIFIED {
            out.color_range = unsafe { string(av_color_range_name(par.color_range)) };
        }
        if par.color_space != AVCOL_SPC_UNSPECIFIED {
            out.color_space = unsafe { string(av_color_space_name(par.color_space)) };
        }
        if par.color_primaries != AVCOL_PRI_UNSPECIFIED {
            out.color_primaries = unsafe { string(av_color_primaries_name(par.color_primaries)) };
        }
        if par.color_trc != AVCOL_TRC_UNSPECIFIED {
            out.color_transfer = unsafe { string(av_color_transfer_name(par.color_trc)) };
        }
        out.hdr = if side_data(par, AV_PKT_DATA_DOVI_CONF).is_some() {
            Some("dolby_vision")
        } else {
            match par.color_trc {
                AVCOL_TRC_SMPTE2084 => Some("pq"),
                AVCOL_TRC_ARIB_STD_B67 => Some("hlg"),
                _ => None,
            }
        };
    } else if par.codec_type == AVMEDIA_TYPE_AUDIO {
        out.sample_rate = positive(par.sample_rate.into());
        out.channels = positive(par.ch_layout.nb_channels.into());
        if par.ch_layout.order != AV_CHANNEL_ORDER_UNSPEC && par.ch_layout.nb_channels > 0 {
            let mut buf = [0 as c_char; 256];
            // SAFETY: writes at most buf.len() bytes, NUL-terminated, truncating if need be.
            let n =
                unsafe { av_channel_layout_describe(&par.ch_layout, buf.as_mut_ptr(), buf.len()) };
            if n > 0 {
                // SAFETY: as above.
                out.channel_layout = unsafe { string(buf.as_ptr()) };
            }
        }
        if format >= 0 {
            // SAFETY: returns a static string, or null for an unknown format.
            out.sample_fmt = unsafe { string(av_get_sample_fmt_name(format)) };
        }
        // Another thing only a decoder sets. PCM's sample size is the coded size, and FLAC's is
        // in its STREAMINFO header.
        out.bit_depth = positive(par.bits_per_raw_sample.into()).or_else(|| match par.codec_id {
            AV_CODEC_ID_FLAC => flac_bit_depth(extradata(par)),
            _ if out.codec.as_deref().is_some_and(|c| c.starts_with("pcm_")) => {
                positive(par.bits_per_coded_sample.into())
            }
            _ => None,
        });
    }
    out
}

/// The fields of an HEVC decoder configuration record (hvcC, ISO/IEC 14496-15 8.3.3.1) that only
/// the decoder would otherwise report.
struct HevcConfig {
    /// general_profile_idc, which is also FFmpeg's HEVC profile number.
    profile: c_int,
    /// chroma_format_idc: 0 monochrome, 1 4:2:0, 2 4:2:2, 3 4:4:4.
    chroma_format: u8,
    bit_depth: u8,
}

fn hevc_config(hvcc: &[u8]) -> Option<HevcConfig> {
    // configurationVersion is 1. Extradata in Annex B form (start codes) is no record.
    if hvcc.len() < 23 || hvcc[0] != 1 {
        return None;
    }
    Some(HevcConfig {
        profile: (hvcc[1] & 0x1f).into(),
        chroma_format: hvcc[16] & 0x03,
        bit_depth: (hvcc[17] & 0x07) + 8,
    })
}

/// A video pixel format worked out from the codec's headers, or -1.
fn header_pix_fmt(par: &AVCodecParameters, hevc: Option<&HevcConfig>) -> c_int {
    let name = match (par.codec_id, hevc) {
        // Named as FFmpeg's HEVC decoder would output it.
        (AV_CODEC_ID_HEVC, Some(h)) => {
            let base = ["gray", "yuv420p", "yuv422p", "yuv444p"][usize::from(h.chroma_format)];
            match h.bit_depth {
                8 => base.to_owned(),
                d => format!("{base}{d}le"),
            }
        }
        // VP9 profile 0 is 8-bit 4:2:0 and nothing else.
        (AV_CODEC_ID_VP9, _) if par.profile == AV_PROFILE_VP9_0 as c_int => "yuv420p".to_owned(),
        _ => return -1,
    };
    let Ok(name) = std::ffi::CString::new(name) else {
        return -1;
    };
    // SAFETY: a lookup by name, which returns AV_PIX_FMT_NONE (-1) for an unknown one.
    unsafe { av_get_pix_fmt(name.as_ptr()) }
}

/// Bits per sample, from a FLAC STREAMINFO block (with or without the `fLaC` marker and block
/// header in front, as containers differ).
fn flac_bit_depth(extradata: &[u8]) -> Option<i64> {
    let info = extradata
        .strip_prefix(b"fLaC")
        .map_or(extradata, |rest| rest.get(4..).unwrap_or(&[]));
    if info.len() < 34 {
        return None;
    }
    // Block sizes (16 + 16 bits), frame sizes (24 + 24), sample rate (20), channels - 1 (3),
    // then bits per sample - 1 (5), which straddles bytes 12 and 13.
    Some(i64::from((((info[12] & 1) << 4) | (info[13] >> 4)) + 1))
}

/// The codec's out-of-band configuration (avcC, STREAMINFO and so on).
fn extradata(par: &AVCodecParameters) -> &[u8] {
    let len = u32::try_from(par.extradata_size).unwrap_or(0);
    // SAFETY: extradata is null or holds extradata_size bytes, owned by the parameters.
    unsafe { array(par.extradata, len) }
}

fn chapter(ch: &AVChapter) -> Chapter {
    Chapter {
        start: seconds(ch.start, ch.time_base).unwrap_or(0.0),
        end: (ch.end != NOPTS_VALUE && ch.end > ch.start)
            .then(|| seconds(ch.end, ch.time_base))
            .flatten(),
        // SAFETY: the chapter's own dictionary.
        title: unsafe { tags(ch.metadata) }
            .into_iter()
            .find_map(|(k, v)| k.eq_ignore_ascii_case("title").then_some(v)),
    }
}

/// The stream's sample aspect ratio, preferring the container's to the codec's, as
/// av_guess_sample_aspect_ratio does.
fn sample_aspect_ratio(st: &AVStream, par: &AVCodecParameters) -> Option<(i64, i64)> {
    let valid = |r: AVRational| r.num > 0 && r.den > 0;
    let sar = [st.sample_aspect_ratio, par.sample_aspect_ratio]
        .into_iter()
        .find(|&r| valid(r))?;
    let (mut a, mut b) = (sar.num, sar.den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Some(((sar.num / a).into(), (sar.den / a).into()))
}

/// Degrees clockwise to display the picture upright, from the stream's display matrix.
fn rotation(par: &AVCodecParameters) -> i64 {
    let Some(sd) = side_data(par, AV_PKT_DATA_DISPLAYMATRIX) else {
        return 0;
    };
    if sd.size < 9 * size_of::<i32>() {
        return 0;
    }
    // SAFETY: the data holds the nine int32s the function reads, as just checked.
    let ccw = unsafe { av_display_rotation_get(sd.data.cast()) };
    if !ccw.is_finite() {
        return 0;
    }
    // A display matrix is rotated counter-clockwise; round to the nearest quarter turn.
    ((-ccw / 90.0).round() as i64).rem_euclid(4) * 90
}

fn side_data(par: &AVCodecParameters, kind: AVPacketSideDataType) -> Option<&AVPacketSideData> {
    // SAFETY: the parameters' own side data array, of the stated length. Returns null if absent,
    // else an entry of that array.
    unsafe { av_packet_side_data_get(par.coded_side_data, par.nb_coded_side_data, kind).as_ref() }
}

/// The entries of a dictionary, bounded by MAX_TAGS and friends.
///
/// # Safety
/// `dict` must be null or a live dictionary.
unsafe fn tags(dict: *const AVDictionary) -> Tags {
    let mut out = Tags::new();
    let mut entry: *const AVDictionaryEntry = ptr::null();
    while out.len() < MAX_TAGS {
        // SAFETY: dict is null or live, and entry is null or its previous entry.
        entry = unsafe { av_dict_iterate(dict, entry) };
        // SAFETY: null, or an entry of the dictionary.
        let Some(e) = (unsafe { entry.as_ref() }) else {
            break;
        };
        // SAFETY: an entry's key and value are NUL-terminated strings.
        let (Some(k), Some(v)) = (unsafe { string(e.key) }, unsafe { string(e.value) }) else {
            continue;
        };
        out.push((truncate(k, MAX_TAG_KEY), truncate(v, MAX_TAG_VALUE)));
    }
    out
}

/// A C array as a slice; empty if the pointer is null.
///
/// # Safety
/// `p` must be null or point to `len` initialized elements that outlive the slice.
unsafe fn array<'a, T>(p: *const T, len: u32) -> &'a [T] {
    if p.is_null() {
        &[]
    } else {
        // SAFETY: as the caller promises.
        unsafe { slice::from_raw_parts(p, len as usize) }
    }
}

/// An owned copy of a C string, with any invalid UTF-8 replaced.
///
/// # Safety
/// `p` must be null or a NUL-terminated string.
unsafe fn string(p: *const c_char) -> Option<String> {
    // SAFETY: as the caller promises.
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

fn positive(v: i64) -> Option<i64> {
    (v > 0).then_some(v)
}

fn rate(r: AVRational) -> Option<f64> {
    (r.num > 0 && r.den > 0).then(|| f64::from(r.num) / f64::from(r.den))
}

fn seconds(ts: i64, tb: AVRational) -> Option<f64> {
    (tb.num > 0 && tb.den > 0).then(|| ts as f64 * f64::from(tb.num) / f64::from(tb.den))
}
