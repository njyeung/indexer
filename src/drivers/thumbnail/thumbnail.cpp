#include "thumbnail.hpp"

#include <sys/stat.h>
#include <unistd.h>

#include <algorithm>
#include <cerrno>
#include <cmath>
#include <cstddef>
#include <cstring>
#include <format>
#include <memory>
#include <string>

extern "C" {
#include <libavcodec/avcodec.h>
#include <libavcodec/exif.h>
#include <libavformat/avformat.h>
#include <libavutil/imgutils.h>
#include <libswscale/swscale.h>
#include <webp/encode.h>
}

namespace thumbnail {

namespace {

constexpr int kIoBufferSize = 64 * 1024;
// A file whose first frame takes more packets than this to come out is treated as undecodable.
constexpr int kMaxPackets = 5000;

std::string av_error(int err) {
    char buf[AV_ERROR_MAX_STRING_SIZE] = {};
    av_strerror(err, buf, sizeof buf);
    return buf;
}

template <auto Fn>
struct Deleter {
    template <typename T>
    void operator()(T* p) const {
        Fn(&p);
    }
};
using FormatPtr = std::unique_ptr<AVFormatContext, Deleter<avformat_close_input>>;
using CodecPtr = std::unique_ptr<AVCodecContext, Deleter<avcodec_free_context>>;
using FramePtr = std::unique_ptr<AVFrame, Deleter<av_frame_free>>;
using PacketPtr = std::unique_ptr<AVPacket, Deleter<av_packet_free>>;
struct SwsDeleter {
    void operator()(SwsContext* p) const { sws_free_context(&p); }
};
using SwsPtr = std::unique_ptr<SwsContext, SwsDeleter>;

// FFmpeg reads the file through these callbacks rather than opening it by name, so no protocol
// or filename parsing is involved (and none is compiled in).
struct FdSource {
    int fd;
    std::int64_t size;
    std::int64_t pos = 0;

    static int read(void* opaque, std::uint8_t* buf, int size) {
        auto* self = static_cast<FdSource*>(opaque);
        for (;;) {
            const ssize_t n = ::pread(self->fd, buf, static_cast<std::size_t>(size), self->pos);
            if (n < 0 && errno == EINTR) {
                continue;
            }
            if (n < 0) {
                return AVERROR(errno);
            }
            if (n == 0) {
                return AVERROR_EOF;
            }
            self->pos += n;
            return static_cast<int>(n);
        }
    }

    static std::int64_t seek(void* opaque, std::int64_t offset, int whence) {
        auto* self = static_cast<FdSource*>(opaque);
        switch (whence & ~AVSEEK_FORCE) {
        case AVSEEK_SIZE:
            return self->size;
        case SEEK_SET:
            break;
        case SEEK_CUR:
            offset += self->pos;
            break;
        case SEEK_END:
            offset += self->size;
            break;
        default:
            return AVERROR(EINVAL);
        }
        if (offset < 0) {
            return AVERROR(EINVAL);
        }
        self->pos = offset;
        return offset;
    }
};

struct IoDeleter {
    void operator()(AVIOContext* io) const {
        av_freep(static_cast<void*>(&io->buffer));
        avio_context_free(&io);
    }
};
using IoPtr = std::unique_ptr<AVIOContext, IoDeleter>;

IoPtr open_io(FdSource& source) {
    auto* buf = static_cast<std::uint8_t*>(av_malloc(kIoBufferSize));
    if (buf == nullptr) {
        throw Error("out of memory");
    }
    AVIOContext* io = avio_alloc_context(buf, kIoBufferSize, 0, &source, &FdSource::read, nullptr,
                                         &FdSource::seek);
    if (io == nullptr) {
        av_free(buf);
        throw Error("out of memory");
    }
    return IoPtr(io);
}

// The first real video stream: not cover art or another attached picture.
AVStream* pick_stream(AVFormatContext* fmt) {
    AVStream* picked = nullptr;
    for (unsigned i = 0; i < fmt->nb_streams; ++i) {
        AVStream* st = fmt->streams[i];
        if (picked == nullptr && st->codecpar->codec_type == AVMEDIA_TYPE_VIDEO &&
            (st->disposition & AV_DISPOSITION_ATTACHED_PIC) == 0) {
            picked = st;
        } else {
            st->discard = AVDISCARD_ALL;
        }
    }
    if (picked == nullptr) {
        throw Error("no video stream");
    }
    return picked;
}

CodecPtr open_decoder(const AVStream* st, const Options& options, bool allow_lowres) {
    const AVCodec* codec = avcodec_find_decoder(st->codecpar->codec_id);
    if (codec == nullptr) {
        throw Error(std::format("no decoder for {}", avcodec_get_name(st->codecpar->codec_id)));
    }
    CodecPtr ctx(avcodec_alloc_context3(codec));
    if (!ctx) {
        throw Error("out of memory");
    }
    if (const int err = avcodec_parameters_to_context(ctx.get(), st->codecpar); err < 0) {
        throw Error(std::format("decoder setup: {}", av_error(err)));
    }
    ctx->max_pixels = options.max_pixels;
    // Slice threads only: frame threading would decode several frames to return the first one.
    ctx->thread_type = FF_THREAD_SLICE;
    ctx->thread_count = 0;
    // JPEG can decode straight to 1/2, 1/4 or 1/8 size, which makes large photos much cheaper.
    // Stop while the result is still at least twice the thumbnail size, for a clean downscale.
    if (allow_lowres && codec->id == AV_CODEC_ID_MJPEG) {
        const int longest = std::max(st->codecpar->width, st->codecpar->height);
        while (ctx->lowres < codec->max_lowres &&
               (longest >> (ctx->lowres + 1)) >= 2 * options.max_side) {
            ++ctx->lowres;
        }
    }
    if (const int err = avcodec_open2(ctx.get(), codec, nullptr); err < 0) {
        throw Error(std::format("cannot open {} decoder: {}", codec->name, av_error(err)));
    }
    return ctx;
}

// Reads and decodes until the stream's first frame comes out. Returns null at end of file.
FramePtr decode_one(AVFormatContext* fmt, AVCodecContext* ctx, int stream) {
    PacketPtr pkt(av_packet_alloc());
    FramePtr frame(av_frame_alloc());
    if (!pkt || !frame) {
        throw Error("out of memory");
    }
    int last_error = 0;
    bool flushing = false;
    for (int packets = 0;;) {
        int err = avcodec_receive_frame(ctx, frame.get());
        if (err == 0) {
            return frame;
        }
        if (err == AVERROR_EOF) {
            if (last_error != 0) {
                throw Error(std::format("decode: {}", av_error(last_error)));
            }
            return nullptr;
        }
        if (err != AVERROR(EAGAIN)) {
            throw Error(std::format("decode: {}", av_error(err)));
        }
        if (flushing) {
            continue; // receive_frame drains, then reports EOF
        }

        err = av_read_frame(fmt, pkt.get());
        if (err == AVERROR_EOF) {
            avcodec_send_packet(ctx, nullptr);
            flushing = true;
            continue;
        }
        if (err < 0) {
            throw Error(std::format("read: {}", av_error(err)));
        }
        if (pkt->stream_index == stream) {
            if (++packets > kMaxPackets) {
                throw Error(std::format("no frame decoded after {} packets", kMaxPackets));
            }
            // A damaged packet in a video isn't fatal; a later one may decode. If nothing does,
            // the last error is what gets reported.
            err = avcodec_send_packet(ctx, pkt.get());
            if (err < 0 && err != AVERROR(EAGAIN)) {
                last_error = err;
            }
        }
        av_packet_unref(pkt.get());
    }
}

// EXIF orientation (1-8) that makes the frame upright: from the frame itself (images carry their
// EXIF tag as a display matrix), else from the stream (rotated phone videos).
int orientation(const AVFrame* frame, const AVStream* st) {
    const std::int32_t* matrix = nullptr;
    if (const AVFrameSideData* sd = av_frame_get_side_data(frame, AV_FRAME_DATA_DISPLAYMATRIX)) {
        matrix = reinterpret_cast<const std::int32_t*>(sd->data);
    } else if (const AVPacketSideData* psd = av_packet_side_data_get(
                   st->codecpar->coded_side_data, st->codecpar->nb_coded_side_data,
                   AV_PKT_DATA_DISPLAYMATRIX)) {
        matrix = reinterpret_cast<const std::int32_t*>(psd->data);
    }
    const int o = matrix != nullptr ? av_exif_matrix_to_orientation(matrix) : 1;
    return o >= 1 && o <= 8 ? o : 1;
}

struct Rgba {
    int width;
    int height;
    std::vector<std::uint8_t> px; // tightly packed, 4 bytes per pixel
};

Rgba scale(const AVFrame* frame, double display_aspect, int max_side) {
    // Fit the displayed shape (which differs from the stored one for anamorphic video) in the
    // box, shrinking only.
    const double w = frame->height * display_aspect;
    const double h = frame->height;
    const double factor = std::min({1.0, max_side / w, max_side / h});
    const int out_w = std::max(1, static_cast<int>(std::lround(w * factor)));
    const int out_h = std::max(1, static_cast<int>(std::lround(h * factor)));

    FramePtr dst(av_frame_alloc());
    SwsPtr sws(sws_alloc_context());
    if (!dst || !sws) {
        throw Error("out of memory");
    }
    dst->width = out_w;
    dst->height = out_h;
    dst->format = AV_PIX_FMT_RGBA;
    dst->color_range = AVCOL_RANGE_JPEG;
    sws->flags = SWS_LANCZOS | SWS_ACCURATE_RND;
    if (const int err = sws_scale_frame(sws.get(), dst.get(), frame); err < 0) {
        throw Error(std::format("scale: {}", av_error(err)));
    }

    const std::size_t row = static_cast<std::size_t>(out_w) * 4;
    Rgba out{out_w, out_h, std::vector<std::uint8_t>(row * static_cast<std::size_t>(out_h))};
    for (int y = 0; y < out_h; ++y) {
        std::memcpy(out.px.data() + row * static_cast<std::size_t>(y),
                    dst->data[0] + static_cast<std::ptrdiff_t>(y) * dst->linesize[0], row);
    }
    return out;
}

// Byte offset of pixel (x, y) in a packed RGBA image `width` pixels wide.
std::size_t pixel(int x, int y, int width) {
    return (static_cast<std::size_t>(y) * static_cast<std::size_t>(width) +
            static_cast<std::size_t>(x)) *
           4;
}

// Applies an EXIF orientation: 2 mirror, 3 rotate 180, 4 flip, 5 transpose, 6 rotate 90
// clockwise, 7 transverse, 8 rotate 90 counter-clockwise.
Rgba orient(Rgba src, int o) {
    if (o == 1) {
        return src;
    }
    const int w = src.width;
    const int h = src.height;
    const bool swap = o >= 5;
    Rgba dst{swap ? h : w, swap ? w : h, std::vector<std::uint8_t>(src.px.size())};
    for (int y = 0; y < h; ++y) {
        for (int x = 0; x < w; ++x) {
            int dx = x;
            int dy = y;
            switch (o) {
            case 2:
                dx = w - 1 - x;
                break;
            case 3:
                dx = w - 1 - x;
                dy = h - 1 - y;
                break;
            case 4:
                dy = h - 1 - y;
                break;
            case 5:
                dx = y;
                dy = x;
                break;
            case 6:
                dx = h - 1 - y;
                dy = x;
                break;
            case 7:
                dx = h - 1 - y;
                dy = w - 1 - x;
                break;
            case 8:
                dx = y;
                dy = w - 1 - x;
                break;
            default:
                break;
            }
            std::memcpy(&dst.px[pixel(dx, dy, dst.width)], &src.px[pixel(x, y, w)], 4);
        }
    }
    return dst;
}

std::vector<std::uint8_t> encode_webp(const Rgba& img, float quality) {
    // libwebp leaves out the alpha channel by itself when every pixel is opaque.
    std::uint8_t* out = nullptr;
    const std::size_t size =
        WebPEncodeRGBA(img.px.data(), img.width, img.height, img.width * 4, quality, &out);
    if (size == 0) {
        WebPFree(out);
        throw Error("WebP encoding failed");
    }
    std::vector<std::uint8_t> bytes(out, out + size);
    WebPFree(out);
    return bytes;
}

Thumbnail make_once(int fd, const Options& options, bool allow_lowres, bool& used_lowres) {
    struct stat st{};
    if (::fstat(fd, &st) != 0) {
        throw Error(std::format("stat: {}", std::strerror(errno)));
    }
    FdSource source{.fd = fd, .size = st.st_size};
    IoPtr io = open_io(source);

    AVFormatContext* raw = avformat_alloc_context();
    if (raw == nullptr) {
        throw Error("out of memory");
    }
    raw->pb = io.get();
    if (const int err = avformat_open_input(&raw, nullptr, nullptr, nullptr); err < 0) {
        throw Error(std::format("unrecognised format: {}", av_error(err))); // raw is freed
    }
    FormatPtr fmt(raw);
    if (const int err = avformat_find_stream_info(fmt.get(), nullptr); err < 0) {
        throw Error(std::format("cannot read stream info: {}", av_error(err)));
    }

    AVStream* stream = pick_stream(fmt.get());
    CodecPtr ctx = open_decoder(stream, options, allow_lowres);
    used_lowres = ctx->lowres > 0;

    // Seek partway into a video to skip intros and black leaders. Seeking lands on the keyframe
    // before the target, which is the frame we take. If that yields nothing (short, damaged, or
    // badly indexed files), start over from the beginning.
    FramePtr frame;
    if (options.video && fmt->duration > 0 &&
        av_seek_frame(fmt.get(), -1,
                      static_cast<std::int64_t>(static_cast<double>(fmt->duration) * options.seek),
                      AVSEEK_FLAG_BACKWARD) >= 0) {
        try {
            frame = decode_one(fmt.get(), ctx.get(), stream->index);
        } catch (const Error&) {
        }
        if (!frame) {
            avcodec_flush_buffers(ctx.get());
            av_seek_frame(fmt.get(), -1, 0, AVSEEK_FLAG_BACKWARD);
        }
    }
    if (!frame) {
        frame = decode_one(fmt.get(), ctx.get(), stream->index);
    }
    if (!frame) {
        throw Error("no frame could be decoded");
    }

    const AVRational sar = av_guess_sample_aspect_ratio(fmt.get(), stream, frame.get());
    double aspect = static_cast<double>(frame->width) / frame->height;
    if (sar.num > 0 && sar.den > 0) {
        aspect *= av_q2d(sar);
    }
    Rgba img =
        orient(scale(frame.get(), aspect, options.max_side), orientation(frame.get(), stream));
    return Thumbnail{
        .width = img.width, .height = img.height, .webp = encode_webp(img, options.quality)};
}

} // namespace

Thumbnail make(int fd, const Options& options) {
    bool used_lowres = false;
    try {
        return make_once(fd, options, true, used_lowres);
    } catch (const Error&) {
        // Some JPEGs (lossless, or unusual chroma subsampling) can't be decoded at reduced size.
        if (!used_lowres) {
            throw;
        }
    }
    return make_once(fd, options, false, used_lowres);
}

} // namespace thumbnail
