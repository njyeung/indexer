#include "content.hpp"

#include "unique_fd.hpp"

#include <blake3.h>
#include <fcntl.h>
#include <magic.h>
#include <sys/stat.h>
#include <unistd.h>

#include <cerrno>
#include <format>
#include <stdexcept>
#include <vector>

// The compiled magic database (magic.mgc from the libmagic build), embedded so the static binary
// doesn't depend on the host's /usr/share/file. libmagic reads it in place, never writes it.
asm(".pushsection .rodata\n"
    ".balign 16\n"
    "indexer_magic_mgc:\n"
    ".incbin \"" INDEXER_MAGIC_MGC "\"\n"
    "indexer_magic_mgc_end:\n"
    ".popsection\n");
extern "C" const unsigned char indexer_magic_mgc[];
extern "C" const unsigned char indexer_magic_mgc_end[];

namespace indexer {

namespace {

constexpr std::size_t kReadSize = 1 << 20;

} // namespace

ContentProbe::ContentProbe() : magic_(magic_open(MAGIC_MIME_TYPE)) {
    if (magic_ == nullptr) {
        throw std::runtime_error("magic_open failed");
    }
    // magic_load_buffers takes non-const pointers but doesn't modify a native-endian database.
    void* buf = const_cast<unsigned char*>(indexer_magic_mgc);
    std::size_t size = static_cast<std::size_t>(indexer_magic_mgc_end - indexer_magic_mgc);
    if (magic_load_buffers(magic_, &buf, &size, 1) != 0) {
        const std::string err = magic_error(magic_);
        magic_close(magic_);
        throw std::runtime_error(std::format("cannot load magic database: {}", err));
    }
}

ContentProbe::~ContentProbe() {
    magic_close(magic_);
}

std::optional<ContentInfo> ContentProbe::probe(const std::filesystem::path& path,
                                               const FileRecord& expected) {
    const UniqueFd fd(::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_CLOEXEC));
    struct stat st{};
    if (!fd || ::fstat(fd.get(), &st) != 0 || !stat_matches(st, expected)) {
        return std::nullopt;
    }

    blake3_hasher hasher;
    blake3_hasher_init(&hasher);
    std::vector<char> buf(kReadSize);
    for (;;) {
        const ssize_t n = ::read(fd.get(), buf.data(), buf.size());
        if (n == 0) {
            break;
        }
        if (n < 0) {
            if (errno == EINTR) {
                continue;
            }
            return std::nullopt;
        }
        blake3_hasher_update(&hasher, buf.data(), static_cast<std::size_t>(n));
    }

    // A writer that got in while we were reading means the hash may be of a mix of versions.
    if (::fstat(fd.get(), &st) != 0 || !stat_matches(st, expected)) {
        return std::nullopt;
    }

    ContentInfo info{};
    blake3_hasher_finalize(&hasher, info.hash.data(), info.hash.size());

    if (::lseek(fd.get(), 0, SEEK_SET) == 0) {
        if (const char* mime = magic_descriptor(magic_, fd.get())) {
            info.mime = mime;
        }
    }
    return info;
}

} // namespace indexer
