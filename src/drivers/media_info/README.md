# media_info driver

Stores what's in every photo, video and audio file: its size, when and where it was taken and
with what camera, plus each kind's own details. For photos that's the lens and exposure; for audio
and video it's the container, duration and each stream's codec, resolution, frame rate, HDR,
sample rate and so on. Nothing is decoded.

## Tables

Every file gets a row in `media_info`, with what applies to photos and videos alike. Phones record
the time, place and camera in their videos as well as their photos, so one query covers both.
The other tables hold what only applies to one kind.

| Table | One row per | Columns |
|---|---|---|
| `media_info` | file | `kind` (`image`, `video` or `audio`), `width`, `height` (as displayed), `created`, `latitude`, `longitude`, `altitude` (m), `make`, `model`, and all its `tags` as a JSON object (EXIF for photos, container tags otherwise) |
| `media_info_photo` | image with EXIF | `lens`, `exposure_time` (s), `f_number`, `iso`, `focal_length` (mm), `focal_length_35mm`, `exposure_bias` (EV), `flash` (fired, 0 or 1), `orientation` (EXIF, 1-8), `software` |
| `media_info_av` | audio or video file | `format`, `format_name`, `duration` (s), `bit_rate`, `title`, `artist`, `album`, `date` (release date, as tagged) |
| `media_info_streams` | stream | `type`, `codec`, `profile`, `width`, `height` (as stored), `rotation`, `frame_rate`, `pix_fmt`, `bit_depth`, `color_*`, `hdr`, `sample_rate`, `channels`, `channel_layout`, `language`, `disposition` (JSON array), `tags` (JSON) |
| `media_info_chapters` | chapter | `start_time`, `end_time` (s), `title` |

Everything hangs off `media_info`, which references `content`, so deleting content cascades
through all of them. A column is NULL when the file doesn't say. The full schema is at the top of
[db.rs](src/db.rs).

- **`width` and `height`** in `media_info` are the picture as it's shown: EXIF orientation (or
  HEIF's own rotation) applied for photos; for video, the main stream's rotation applied and
  non-square pixels stretched as players do. `media_info_streams` keeps the stored size.
- **`created`** is ISO 8601 in the local time of the shot, with its UTC offset when the file gives
  one: `2024-04-06T14:03:11+09:00`, `2024-07-14T10:00:00Z`, or `2008-10-22T16:28:39` with no
  offset (older cameras). For photos it's when the photo was taken (DateTimeOriginal); for video,
  Apple's local creation date if present, else the container's UTC creation time. Placeholder dates
  (1970 and 1904 epochs, `0000:00:00`) are left out.
- **Positions** of 0, 0, which many devices write when they have no fix, are left out.

```sql
-- Everything shot in one place, photos and videos together
SELECT f.path, m.kind, m.created FROM media_info m JOIN files f USING (content_id)
WHERE m.latitude BETWEEN 34.9 AND 35.1 AND m.longitude BETWEEN 135.6 AND 135.9
ORDER BY m.created;

-- Everything from one camera
SELECT f.path, m.kind FROM media_info m JOIN files f USING (content_id)
WHERE m.model = 'iPhone 15 Pro';

-- Portrait photos and videos
SELECT f.path FROM media_info m JOIN files f USING (content_id) WHERE m.height > m.width;

-- Fast-lens photos
SELECT f.path, p.lens, p.f_number FROM media_info_photo p JOIN files f USING (content_id)
WHERE p.f_number <= 2;

-- 4K HDR videos
SELECT f.path, s.hdr FROM media_info_streams s JOIN files f USING (content_id)
WHERE s.type = 'video' AND s.width >= 3840 AND s.hdr IS NOT NULL;

-- Hi-res audio
SELECT f.path, s.sample_rate, s.bit_depth FROM media_info_streams s JOIN files f USING (content_id)
WHERE s.type = 'audio' AND s.bit_depth >= 24;

-- Any tag
SELECT f.path, json_extract(m.tags, '$.BodySerialNumber') FROM media_info m JOIN files f USING (content_id);
```

## Formats

Each MIME type is listed in `MIME` in [main.rs](src/main.rs), rather than matching `video/*` and
`audio/*`. Those patterns also cover playlists, MIDI, tracker modules and the like, which can never
be read and would each fail three times.

- **Photos:** JPEG, HEIC/HEIF, AVIF, PNG, WebP, GIF, BMP, TIFF, JPEG XL, and camera RAW: DNG
  (including iPhone and Pixel ProRAW), Canon CR2 and CR3, Nikon NEF, Sony ARW, Fujifilm RAF,
  Olympus ORF and Panasonic RW2.
- **Video:** MP4/MOV, Matroska/WebM, AVI, MPEG-TS/PS (including `.m2ts` and VOB), FLV, Ogg, ASF,
  IVF, DV, MXF and RealMedia.
- **Audio:** MP3, FLAC, Ogg (Vorbis, Opus, Speex), M4A/M4B, WAV/W64, AIFF, AAC, AC-3, APE, DSF,
  DSDIFF, Musepack, AU, AMR and RealAudio. CAF, WavPack and TTA are read too, but libmagic doesn't
  identify them, so the indexer never sends them.

The bundled libmagic doesn't know CR3 or RW2 either. [src/magic/raw](../../magic/raw) adds them,
and CMake appends it to libmagic's `images` fragment when it builds `magic.mgc`.

## How it works

`main.rs` reads the content's MIME type from the database. Images go to [photo.rs](src/photo.rs);
everything else to [probe.rs](src/probe.rs).

### Photos

Photos never reach FFmpeg. They're read in safe Rust, with no C and no `unsafe`:
[`imagesize`](https://crates.io/crates/imagesize) for dimensions,
[`kamadak-exif`](https://crates.io/crates/kamadak-exif) for EXIF, and small parsers here for what
those don't cover.

- **Dimensions come from the image's own header, not EXIF.** EXIF's PixelXDimension goes stale
  when a photo is edited: one iPhone sample cropped to 2566×3313 still says 4032×3024 there.
- **RAW sizes are the developed image's,** not the sensor's, which includes border pixels. In
  order: DNG's DefaultCropSize (also in ARW), RW2's sensor borders, RAF's cropped size, EXIF's
  PixelXDimension (the size the camera's own JPEG would be), and lastly the largest
  full-resolution TIFF IFD (NEF and ORF, which can be a few pixels larger than the developed image).
  The TIFF walker skips previews (NewSubfileType bit 0) and follows SubIFDs.
- **Containers:** RAF keeps its EXIF in an embedded JPEG, and CR3 in four TIFFs inside its `moov`
  box. ORF and RW2 are TIFF with a different magic number, which is patched before parsing.
- **Reading:** the first 8 MiB, which is a whole photo or a RAW's headers. If anything points past
  that, the whole file is read, up to 256 MiB. A 131 MB RW2 takes about 10 ms.

### Audio and video

FFmpeg's demuxers read the container headers, and its parsers read the codec headers in the
stream (an H.264 SPS, an AV1 sequence header and so on). **Nothing is decoded.** The FFmpeg this
driver links has no decoders at all. Reading a 1.3 GB, 2¾-hour AV1 file takes about 60 ms.

A few things ffprobe reports come only from a decoder, so the driver gets them another way:

- **Pixel format and bit depth:** it takes these from the stream's parser, which FFmpeg works out
  but never copies into the stream parameters. For MPEG-TS and PS, FFmpeg closes its parsers after
  estimating the duration, so the driver rescans up to 1000 packets from the start, still without
  decoding. MP4 and Matroska don't run a parser on HEVC at all, so for HEVC it reads the `hvcC`
  record (profile, chroma format, bit depth). VP9 profile 0 is 8-bit 4:2:0 by definition.
- **DV's size, format and frame rate** come from the first frame's DV profile header.
- **FLAC bit depth** comes from the STREAMINFO header, and **PCM** bit depth from the coded size.
- **`hdr`** is `dolby_vision` (Dolby Vision configuration present), `pq` (HDR10 and HDR10+) or
  `hlg`, from the transfer characteristic.

Some things stay NULL without a decoder: the AAC profile, `sample_fmt` for most audio,
`channel_layout` when the container gives only a channel count (`channels` is still set), and the
size of embedded cover art.

## Memory safety

- **Photos are safe Rust end to end.** `kamadak-exif`'s one `unsafe` is a cast to a
  `#[repr(transparent)]` wrapper; `imagesize` has none. The TIFF, RAF and CR3 readers here use
  bounds-checked access throughout, and cap what a file can make them do: 64 IFDs, 4096 entries
  each, 16 SubIFDs, and no IFD visited twice.
- **Audio and video parsing is FFmpeg, which is C.** Rust protects the driver's own code, and the
  process boundary contains the rest. To keep the C side small:
  - **No decoders.** Only demuxers and parsers are compiled in, and each is listed by name.
  - **No protocols, network or host autodetection.** The driver opens the file itself
    (`O_NOFOLLOW`) and gives FFmpeg read and seek callbacks over it.
  - **A separate FFmpeg build** (`ffmpeg_info` in CMakeLists.txt), so what's added here doesn't
    reach the thumbnail driver.
  - **`av_max_alloc`** caps any single FFmpeg allocation at 256 MiB.
- **All `unsafe` is in [probe.rs](src/probe.rs).** The crate is `#![deny(unsafe_code)]`, and only
  that module opts out. Its one entry point, `probe(&File) -> Probe`, copies everything into owned
  Rust values, so no pointer into FFmpeg escapes it. Each `unsafe` block states why it holds.
  Lifetimes make the format context, I/O context and file come down in the right order. The
  bindings are generated from the headers actually linked, with C enums as plain integers.
- **Tags are bounded:** at most 256 per file or stream, keys up to 256 bytes, values up to 16 KiB,
  invalid UTF-8 replaced, and EXIF MakerNote and other large binary fields left out.
- **Overflow checks** stay on in release builds.

It was run against 49,000 mutated and truncated files without a crash or panic. They were seeded
with 30 real photos (JPEG, HEIC and every RAW format above, from about 20 cameras and phones) and
with audio and video in every supported format.

## Limits

| Limit | Value | Why |
|---|---|---|
| Photo read | 8 MiB, then up to 256 MiB | RAW headers are at the start; a TIFF's IFDs can be anywhere. |
| Single FFmpeg allocation | 256 MiB | A demuxer sizes its tables from the file's own header. |
| Packets rescanned | 1000 | For a parser's pixel format, or DV's profile. The first keyframe carries them. |
| Run time | 60 s | The driver's own watchdog, well inside the scheduler's 10 minutes. |

## Building and deploying

It needs Rust 1.89 or newer, and libclang for bindgen. Both are only needed to build it.

```sh
cmake --build --preset release --target media_info
```

CMake builds `ffmpeg_info` first, then runs cargo with `FFMPEG_DIR` and `ZLIB_DIR` pointing at the
static libraries, and copies the result to `drivers/media_info`. The first build downloads the
crates pinned in `Cargo.lock`. The binary is fully static, like the C++ drivers, so deploying is
just copying it into `drivers_dir`. Rebuild the indexer too (`--target indexer`) after changing
[src/magic/raw](../../magic/raw), since `magic.mgc` is compiled into it.

To pick up security fixes, keep `third_party/ffmpeg` up to date and run `cargo update` here.

## Adding a format

The `MIME` list in main.rs and what the driver can read have to agree.

- **Audio or video:** add the demuxer to `FFMPEG_INFO_DEMUXERS` in CMakeLists.txt, a parser for
  any new codec to `FFMPEG_INFO_PARSERS`, and the MIME type to `MIME`.
- **Image:** teach `Format::detect` in photo.rs its first bytes, and how to find its size and
  EXIF, then add the MIME type.
- **A type libmagic doesn't recognise:** add a rule to src/magic/raw.
