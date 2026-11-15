#pragma once

#include <atomic>
#include <chrono>
#include <cstdint>
#include <string_view>

#include "insights/PreviewDecode.h"

namespace omni::insights
{
    // The renderer version is part of the preview cache key.  Bump it whenever the pixels a given
    // (file, page, width) produces can change -- a different PDF rasterizer, a different output
    // format, a different default background -- so a surface cached by an older build is never
    // handed back for a page this build would draw differently.
    inline constexpr std::uint32_t PdfRendererVersion = 1;

    // The inspector's right-hand page column is about 300 dp wide at 150% DPI, so a 640-768 px
    // raster is already two device pixels per layout pixel.  The floor keeps a narrow window from
    // producing a page that is unreadable when stretched; the ceiling keeps the raster inside one
    // megapixel, which is the size at which a cached page costs 4 MiB and a repaint stays a memcpy.
    inline constexpr std::uint32_t PdfRenderMinWidth = 640;
    inline constexpr std::uint32_t PdfRenderMaxWidth = 768;
    inline constexpr std::uint64_t PdfRenderMaxPixels = 1024ull * 1024ull;

    // A page raster is a bounded, cancellable unit of work.  The worker is asked to give up after
    // this many milliseconds and the UI falls back to the text half rather than blocking a row.
    // 2.5 s is the plan's interaction budget: the row keeps its text evidence, and a slow NAS or
    // rotated scan never holds the preview column past the point the person has moved on.
    inline constexpr std::uint32_t PdfRenderTimeoutMs = 2500;

    // The file is opened as a random-access stream and handed to the PDF loader directly, so a
    // 500 MiB scan is never read into memory as one buffer.  The constant documents the largest
    // source this path is expected to serve and is used as a guard before opening.
    inline constexpr std::uint64_t PdfRenderMaxSourceBytes = 512ull << 20;

    // The backend reports a 1-based page for a hit.  A page count of zero means the document was
    // not parsed, and no page is valid then.  Page 0 is never valid: the wire uses 0 as "no page".
    bool PdfPageNumberValid(std::uint32_t page, std::uint32_t pageCount);

    // Aspect-preserving target size for one page.  requestedWidth is clamped to the declared
    // band; the height follows the page's own aspect ratio, and both edges are then held below
    // MaxPreviewSurfaceEdge and the whole raster below PdfRenderMaxPixels.  A page dimension that
    // is zero, negative or not finite is refused rather than guessed at.
    bool PdfRenderTargetSize(double pageWidth, double pageHeight, std::uint32_t requestedWidth,
        std::uint32_t& outWidth, std::uint32_t& outHeight);

    // Half-open deadline check, kept as a pure function so the probe can drive it without sleeping.
    bool PdfRenderTimedOut(std::chrono::steady_clock::time_point started,
        std::chrono::steady_clock::time_point now, std::uint32_t timeoutMs);

    struct PdfPageOutcome
    {
        PreviewSurface surface;
        bool ok{};
        // The first step that refused, as a small stable number the trace can name:
        // 1 open, 2 load, 3 page index, 4 dimensions/options, 5 render, 6 decode, 7 copy.
        int step{};
        bool cancelled{};
    };

    // Renders one 1-based PDF page to a premultiplied BGRA surface.  Runs on the PDF worker and
    // never throws: every WinRT call is inside one boundary, every asynchronous wait is a status
    // poll with cancellation and a deadline instead of an unbounded wait, and the source file is
    // opened as a stream rather than read whole.  `cancel` is polled between steps and during a
    // pending operation; a cancelled or failed page yields an empty surface.
    PdfPageOutcome RenderPdfPage(std::wstring_view path, std::uint32_t page,
        std::uint32_t renderWidth, std::atomic<bool> const* cancel);
}