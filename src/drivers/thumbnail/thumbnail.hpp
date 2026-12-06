#pragma once

#include <cstdint>
#include <stdexcept>
#include <vector>

namespace thumbnail {

struct Thumbnail {
    int width = 0;
    int height = 0;
    std::vector<std::uint8_t> webp;
};

struct Options {
    int max_side = 256;           // fit within max_side x max_side; never enlarge
    float quality = 75.0F;        // WebP quality, 0-100
    bool video = false;           // take a frame from partway in rather than the first one
    double seek = 0.10;           // for video: how far in, as a fraction of the duration
    int max_pixels = 100'000'000; // refuse to decode anything larger
};

class Error : public std::runtime_error {
    using std::runtime_error::runtime_error;
};

// Decodes the first video stream of the file open at `fd` (an image is a one-frame video) and
// returns it upright, scaled to fit, as WebP. The file is read with pread, so the fd's offset
// doesn't matter and isn't changed.
Thumbnail make(int fd, const Options& options);

} // namespace thumbnail
