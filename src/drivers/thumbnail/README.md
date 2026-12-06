# thumbnail driver

Makes a WebP preview, at most 256×256, of every image and video, and stores it in
`thumbnail(content_id, width, height, mime, data)`. The thumbnail is kept in the database itself,
and nothing is written to disk.

To get one:

```sql
SELECT data FROM thumbnail
JOIN files USING (content_id)
WHERE files.path = 'photos/2024/beach.jpg';
```

It reads JPEG, PNG, GIF, WebP, BMP and TIFF images, and any video whose container and codec are
compiled in (see [Formats](#formats)).

## How it works

An image is treated as a video with one frame, so FFmpeg decodes both the same way.

- **Video frame:** it seeks 10% into the video to skip intros and black leaders, and takes the
  keyframe there. If that fails (short, damaged or badly indexed files), it starts over and takes
  the first frame.
- **Large JPEGs** are decoded straight to ½, ¼ or ⅛ size. A 48-megapixel photo is never fully
  decoded. The reduced size stays at least twice the thumbnail size, so the final downscale is
  still clean. A few JPEGs can't be decoded at reduced size (lossless ones, or unusual chroma
  subsampling), and those are retried at full size.
- **Orientation:** the thumbnail is turned upright, using the EXIF orientation for photos and the
  rotation metadata for phone videos.
- **Shape:** anamorphic video is scaled to its displayed shape, not its stored one.
- **Scaling and encoding:** it uses Lanczos scaling, then WebP at quality 75. Transparency is kept,
  and libwebp drops the alpha channel by itself when every pixel is opaque.

## Limits

| Limit | Value | Why |
|---|---|---|
| Image size | 100 megapixels | Larger frames are refused before decoding. |
| Packets before the first frame | 5000 | Past this, the file is treated as undecodable rather than read to the end. |
| Run time | 120 s | The driver's own alarm, well inside the scheduler's 10 minutes, so a stuck decode reports itself. |

## Security

Image and video decoders are a common target for crafted files, so the build keeps FFmpeg small:

- **No protocols:** FFmpeg never opens anything by name. The driver opens the file itself
  (`O_NOFOLLOW`) and hands FFmpeg read and seek callbacks over that fd, so path tricks have nothing
  to work on.
- **No network.**
- **Nothing autodetected from the host.**
- **Only the components the driver needs:** demuxers, decoders and parsers are each listed by name.

Keep `third_party/ffmpeg`, `third_party/libwebp` and `third_party/zlib` up to date.

## Building and deploying

It builds as part of the main build, or on its own:

```sh
cmake --build --preset release --target thumbnail
```

The first build compiles FFmpeg and zlib, which takes a few minutes. The result is one static
binary, `drivers/thumbnail`, with no runtime dependencies, so deploying it is just copying it into
`drivers_dir`.

## Formats

The `describe` output and the FFmpeg build have to agree. To add a format, change both:

1. **CMakeLists.txt:** add the demuxer to `FFMPEG_DEMUXERS`, the decoder to `FFMPEG_DECODERS`,
   and the parser to `FFMPEG_PARSERS`. A codec missing from the build fails with
   `no decoder for ...`.
2. **main.cpp:** add the MIME type, as libmagic reports it, to `kMime`. Video is matched as
   `video/*`, so new video codecs only need step 1.

Images are listed type by type, because a failed job is retried three times. A pattern broader than
what the build decodes wastes those runs.
