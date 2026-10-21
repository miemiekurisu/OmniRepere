#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace omni::insights
{
    // The preview column used to hand XAML a file URI and let the image pipeline decode it.  That
    // pipeline is asynchronous: the card measured itself before the pixels existed, the compositor
    // presented a second time when they arrived, and a reopened row paid for the whole decode again
    // because nothing on the query plane proved the old surface was still valid.  The answer is to
    // decode here, on a worker thread, into a surface whose size is known before the UI thread
    // ever hears about it -- one layout pass, no second present, and a bitmap the cache can hold.
    //
    // The surface is premultiplied BGRA because that is exactly what WriteableBitmap backs its
    // backbuffer with and exactly what the compositor blends without a per-pixel multiply.
    struct PreviewSurface
    {
        std::vector<std::uint8_t> pixels; // top-down, stride = width * 4
        std::uint32_t width{};
        std::uint32_t height{};

        bool IsEmpty() const
        {
            return width == 0 || height == 0 || pixels.empty();
        }

        std::size_t Stride() const
        {
            return static_cast<std::size_t>(width) * 4ull;
        }
    };

    // Hard ceiling on one decoded surface, declared so a decoder that reports an absurd size is
    // refused rather than allocating on its word (AGENTS 26).  At the width the preview column
    // asks for a surface is a quarter of a megabyte, so this only ever fires on garbage.
    inline constexpr std::size_t MaxPreviewSurfaceBytes = 64ull * 1024ull * 1024ull;
    inline constexpr std::uint32_t MaxPreviewSurfaceEdge = 4096;

    // Aspect-preserving target size with the long edge capped.  A dimension that is already
    // smaller is left alone -- upscaling a preview that arrived at 120 px to 256 px would buy
    // nothing but bytes.  Zero in, zero out; the caller treats zero as "decline".
    void PreviewScaledSize(std::uint32_t sourceWidth, std::uint32_t sourceHeight,
        std::uint32_t maxEdge, std::uint32_t& width, std::uint32_t& height);

    // Decodes an image file into a premultiplied BGRA surface whose long edge is at most
    // `maxEdge` -- except that a codec scaling in its own compressed domain (JPEG answers at 1/2,
    // 1/4 or 1/8 of its grid) may land a little above the request, never more than twice it.
    // Returns false -- and leaves `out` untouched -- for anything WIC will not open,
    // will not scale, or reports at a size this module refuses to allocate.  Never throws, never
    // blocks longer than one picture, and safe to call from a thread with no COM apartment of its
    // own: it initialises one for the duration of the call.
    bool DecodePreviewSurface(wchar_t const* path, std::uint32_t maxEdge, PreviewSurface& out);

    // Copies a decoded surface into the backbuffer of a WriteableBitmap.  The two agree exactly --
    // top-down, 4 bytes a pixel, stride = width * 4 -- so this is a bounds check and one memcpy,
    // and it is the only reason the UI thread touches the pixels at all.  Refuses rather than
    // clips: a destination one byte short would otherwise be an overrun inside someone else's
    // allocation, and a surface whose stride disagrees with its width is a bug worth losing.
    // Takes the first-decode cost off the first picture.
    //
    // The first WIC call a thread makes is not free: it activates the codec DLL, creates the
    // imaging factory and instantiates a decoder, measured here at 8-9 ms -- which the user used to
    // pay as an empty preview column on the first image they ever selected.  This makes a one-pixel
    // JPEG in memory with WIC's own encoder and reads it back through the same
    // transform-then-copy path a real preview uses, so the codec is warm before the first real
    // request instead of during it.  It depends on no file, allocates no more than its declared
    // buffer, and a non-zero result names the step that refused -- the same step
    // the next real decode would fail at.
    // Returns 0 when the codec is warm, otherwise the number of the step that
    // refused, so a failing warm-up says where instead of only that it failed.
    int WarmPreviewDecoder();

    bool CopyPreviewSurfaceTo(PreviewSurface const& surface, std::uint8_t* destination,
        std::size_t destinationBytes) noexcept;
}
