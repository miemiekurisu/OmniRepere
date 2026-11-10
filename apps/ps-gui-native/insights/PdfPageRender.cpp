#include "pch.h"
#include "insights/PdfPageRender.h"

#include <winrt/Windows.Data.Pdf.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Storage.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.UI.h>
#include <wincodec.h>
#include <ole2.h>

#include <chrono>
#include <cmath>
#include <filesystem>
#include <system_error>
#include <thread>
#include <utility>
#include <vector>

namespace omni::insights
{
    namespace
    {
        // Every COM pointer this unit creates is owned by exactly one of these; the PDF worker
        // owns its own values and passes nothing across threads, so release-on-destruct is the
        // whole rule.  The same shape as PreviewDecode.cpp -- see the audit note that records the
        // accepted duplication: exporting these helpers would widen a header for one new caller.
        template <typename T>
        class ComHandle
        {
        public:
            ComHandle() = default;
            ComHandle(ComHandle const&) = delete;
            ComHandle& operator=(ComHandle const&) = delete;
            ~ComHandle()
            {
                Reset();
            }

            T** AddressOf() noexcept
            {
                Reset();
                return &pointer_;
            }
            T* Get() const noexcept { return pointer_; }
            explicit operator bool() const noexcept { return pointer_ != nullptr; }

        private:
            void Reset() noexcept
            {
                if (pointer_ != nullptr) {
                    pointer_->Release();
                    pointer_ = nullptr;
                }
            }

            T* pointer_{};
        };

        // The PDF worker is a plain std::thread.  Windows.Data.Pdf and WIC both live behind COM,
        // so the apartment must exist before either is touched; a thread that already has one is
        // left alone because only a successful init may uninitialise.
        class ApartmentGuard
        {
        public:
            ApartmentGuard() noexcept : initialised_(
                SUCCEEDED(::CoInitializeEx(nullptr, COINIT_MULTITHREADED)))
            {
            }
            ApartmentGuard(ApartmentGuard const&) = delete;
            ApartmentGuard& operator=(ApartmentGuard const&) = delete;
            ~ApartmentGuard()
            {
                if (initialised_) {
                    ::CoUninitialize();
                }
            }

        private:
            bool initialised_{};
        };

        // WinRT's own answer to "how long may this take" is a timeout that keeps the caller
        // alive; .get() has none.  This polls the status, checks the cancel flag and the shared
        // deadline every 10 ms, and cancels the operation when it gives up, so a stuck decoder
        // thread does not hold the worker past the budget the inspector promised.  Sleep-based
        // polling is deliberate: a completion callback would need a second apartment and an
        // event object for a wait that the worker already serialises.
        template <typename Async>
        bool WaitForAsync(Async const& operation, std::atomic<bool> const* cancel,
            std::chrono::steady_clock::time_point deadline, bool& cancelled)
        {
            using winrt::Windows::Foundation::AsyncStatus;
            for (;;) {
                if (cancel != nullptr && cancel->load(std::memory_order_relaxed)) {
                    operation.Cancel();
                    cancelled = true;
                    return false;
                }
                const AsyncStatus status = operation.Status();
                if (status == AsyncStatus::Completed) {
                    return true;
                }
                if (status == AsyncStatus::Canceled) {
                    cancelled = true;
                    return false;
                }
                if (status == AsyncStatus::Error) {
                    return false;
                }
                if (std::chrono::steady_clock::now() >= deadline) {
                    operation.Cancel();
                    cancelled = true;
                    return false;
                }
                std::this_thread::sleep_for(std::chrono::milliseconds(10));
            }
        }

        // The rendered page arrives as a PNG at the size the options asked for, but the options
        // are a request, not a guarantee: a decoder that answers with another size is scaled to
        // the declared target here so the surface handed to the compositor is exactly the one the
        // cache was charged for.
        bool CopyFrameAtSize(IWICImagingFactory* factory, IWICBitmapFrameDecode* frame,
            std::uint32_t width, std::uint32_t height, PreviewSurface& out)
        {
            if (factory == nullptr || frame == nullptr || width == 0 || height == 0) {
                return false;
            }
            ComHandle<IWICFormatConverter> converter;
            if (FAILED(factory->CreateFormatConverter(converter.AddressOf())) || !converter) {
                return false;
            }
            if (FAILED(converter.Get()->Initialize(frame, GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone, nullptr, 0.0, WICBitmapPaletteTypeCustom))) {
                return false;
            }
            ComHandle<IWICBitmapScaler> scaler;
            if (FAILED(factory->CreateBitmapScaler(scaler.AddressOf())) || !scaler) {
                return false;
            }
            if (FAILED(scaler.Get()->Initialize(converter.Get(), width, height,
                WICBitmapInterpolationModeFant))) {
                return false;
            }
            WICPixelFormatGUID written{};
            if (FAILED(scaler.Get()->GetPixelFormat(&written))
                || !(written == GUID_WICPixelFormat32bppPBGRA)) {
                return false;
            }
            // Same two ceilings the image path uses: one surface, one bounded allocation, every
            // number derived from the target this module chose rather than from the file.
            if (width > MaxPreviewSurfaceEdge || height > MaxPreviewSurfaceEdge) {
                return false;
            }
            const std::size_t stride = static_cast<std::size_t>(width) * 4ull;
            const std::uint64_t bytes64 = static_cast<std::uint64_t>(stride)
                * static_cast<std::uint64_t>(height);
            if (bytes64 == 0 || bytes64 > MaxPreviewSurfaceBytes) {
                return false;
            }
            const std::size_t bytes = static_cast<std::size_t>(bytes64);
            PreviewSurface surface;
            surface.width = width;
            surface.height = height;
            try {
                surface.pixels.assign(bytes, 0);
            }
            catch (...) {
                return false;
            }
            if (FAILED(scaler.Get()->CopyPixels(nullptr, static_cast<UINT>(stride),
                static_cast<UINT>(bytes), surface.pixels.data()))) {
                return false;
            }
            out = std::move(surface);
            return true;
        }
    }

    bool PdfPageNumberValid(std::uint32_t page, std::uint32_t pageCount)
    {
        return pageCount != 0 && page >= 1 && page <= pageCount;
    }

    bool PdfRenderTargetSize(double pageWidth, double pageHeight, std::uint32_t requestedWidth,
        std::uint32_t& outWidth, std::uint32_t& outHeight)
    {
        outWidth = 0;
        outHeight = 0;
        if (!(std::isfinite(pageWidth) && std::isfinite(pageHeight))
            || pageWidth <= 0.0 || pageHeight <= 0.0) {
            return false;
        }
        std::uint32_t width = requestedWidth;
        if (width < PdfRenderMinWidth) {
            width = PdfRenderMinWidth;
        }
        if (width > PdfRenderMaxWidth) {
            width = PdfRenderMaxWidth;
        }
        if (width == 0) {
            return false;
        }
        // Height follows the page's own aspect ratio.  A page so thin that the height truncates
        // to zero still gets one row: the inspector can show a sliver, but it never divides by
        // zero or hands a zero-height bitmap to a compositor.
        double targetWidth = static_cast<double>(width);
        double targetHeight = targetWidth * (pageHeight / pageWidth);
        if (!std::isfinite(targetHeight) || targetHeight < 1.0) {
            targetHeight = 1.0;
        }
        // The declared band is the preference; the two hard ceilings win.  Scaling both edges
        // together keeps the page's shape when a poster is taller than a megapixel allows.
        double scale = 1.0;
        if (targetHeight > static_cast<double>(MaxPreviewSurfaceEdge)) {
            scale = std::min(scale, static_cast<double>(MaxPreviewSurfaceEdge) / targetHeight);
        }
        if (targetWidth > static_cast<double>(MaxPreviewSurfaceEdge)) {
            scale = std::min(scale, static_cast<double>(MaxPreviewSurfaceEdge) / targetWidth);
        }
        const double pixels = targetWidth * targetHeight * scale * scale;
        if (pixels > static_cast<double>(PdfRenderMaxPixels)) {
            scale = std::min(scale, std::sqrt(
                static_cast<double>(PdfRenderMaxPixels) / (targetWidth * targetHeight)));
        }
        targetWidth *= scale;
        targetHeight *= scale;
        std::uint32_t widthOut = static_cast<std::uint32_t>(targetWidth);
        std::uint32_t heightOut = static_cast<std::uint32_t>(targetHeight);
        if (widthOut == 0) {
            widthOut = 1;
        }
        if (heightOut == 0) {
            heightOut = 1;
        }
        // Truncation cannot exceed the ceiling, but this is the boundary the caller trusts, so it
        // is checked rather than argued about.
        if (widthOut > MaxPreviewSurfaceEdge || heightOut > MaxPreviewSurfaceEdge) {
            return false;
        }
        if (static_cast<std::uint64_t>(widthOut) * static_cast<std::uint64_t>(heightOut)
            > PdfRenderMaxPixels) {
            return false;
        }
        outWidth = widthOut;
        outHeight = heightOut;
        return true;
    }

    bool PdfRenderTimedOut(std::chrono::steady_clock::time_point started,
        std::chrono::steady_clock::time_point now, std::uint32_t timeoutMs)
    {
        const auto elapsed = now - started;
        if (elapsed < decltype(elapsed)::zero()) {
            // A clock that stepped backwards is not evidence of a deadline; refusing to call it
            // expired keeps a time adjustment from cancelling a page that is still working.
            return false;
        }
        return elapsed >= std::chrono::milliseconds(timeoutMs);
    }

    PdfPageOutcome RenderPdfPage(std::wstring_view path, std::uint32_t page,
        std::uint32_t renderWidth, std::atomic<bool> const* cancel)
    {
        PdfPageOutcome outcome;
        ApartmentGuard apartment;
        const auto cancelledNow = [cancel]
        {
            return cancel != nullptr && cancel->load(std::memory_order_relaxed);
        };
        const auto deadline = std::chrono::steady_clock::now()
            + std::chrono::milliseconds(PdfRenderTimeoutMs);

        outcome.step = 1;
        if (path.empty() || cancelledNow()) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }
        {
            std::error_code error;
            const auto size = std::filesystem::file_size(
                std::filesystem::path{std::wstring{path}}, error);
            if (!error && size > PdfRenderMaxSourceBytes) {
                return outcome;
            }
        }

        using winrt::Windows::Storage::FileAccessMode;
        using winrt::Windows::Storage::Streams::FileRandomAccessStream;
        using winrt::Windows::Data::Pdf::PdfDocument;
        using winrt::Windows::Data::Pdf::PdfPage;
        using winrt::Windows::Data::Pdf::PdfPageRenderOptions;
        using winrt::Windows::Storage::Streams::InMemoryRandomAccessStream;

        winrt::Windows::Storage::Streams::IRandomAccessStream stream{nullptr};
        try {
            const auto opened = FileRandomAccessStream::OpenAsync(winrt::hstring{path},
                FileAccessMode::Read);
            if (!WaitForAsync(opened, cancel, deadline, outcome.cancelled)) {
                return outcome;
            }
            stream = opened.GetResults();
        }
        catch (...) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }

        outcome.step = 2;
        PdfDocument document{nullptr};
        try {
            const auto loaded = PdfDocument::LoadFromStreamAsync(stream);
            if (!WaitForAsync(loaded, cancel, deadline, outcome.cancelled)) {
                return outcome;
            }
            document = loaded.GetResults();
        }
        catch (...) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }

        outcome.step = 3;
        PdfPage pdfPage{nullptr};
        try {
            if (!PdfPageNumberValid(page, document.PageCount())) {
                return outcome;
            }
            pdfPage = document.GetPage(page - 1u);
        }
        catch (...) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }

        outcome.step = 4;
        std::uint32_t targetWidth = 0;
        std::uint32_t targetHeight = 0;
        try {
            const auto box = pdfPage.Dimensions().MediaBox();
            if (!PdfRenderTargetSize(box.Width, box.Height, renderWidth,
                targetWidth, targetHeight)) {
                return outcome;
            }
        }
        catch (...) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }

        outcome.step = 5;
        InMemoryRandomAccessStream rendered{nullptr};
        try {
            rendered = InMemoryRandomAccessStream{};
            PdfPageRenderOptions options;
            options.DestinationWidth(targetWidth);
            options.DestinationHeight(targetHeight);
            // A transparent PDF background would blend into the inspector's grey and read as a
            // page with holes; white is what a reader shows and what the text half expects.
            options.BackgroundColor(winrt::Windows::UI::Color{255, 255, 255, 255});
            // BitmapEncoderId is deliberately not set.  On this Windows build every value --
            // PNG, JPEG and BMP alike -- makes RenderToStreamAsync answer E_FAIL, while the
            // default encoder succeeds; the decoder at step 6 sniffs the format from the bytes,
            // so nothing below depends on which one the renderer picked.
            const auto drawing = pdfPage.RenderToStreamAsync(rendered, options);
            if (!WaitForAsync(drawing, cancel, deadline, outcome.cancelled)) {
                return outcome;
            }
            drawing.GetResults();
            // CreateStreamOverRandomAccessStream reads from the current position, and the
            // renderer leaves it at the end of the PNG.
            rendered.Seek(0);
        }
        catch (...) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }

        outcome.step = 6;
        try {
            // The WinRT stream is copied into bounded memory and handed to WIC as an IWICStream.
            // CreateStreamOverRandomAccessStream would avoid the copy but lives in the SDK's
            // winrt include directory, which the project's C++/WinRT package does not export;
            // the copy is at most MaxEncodedPngBytes and happens once per rendered page.
            constexpr std::uint32_t MaxEncodedPngBytes = 16u * 1024u * 1024u;
            std::vector<std::uint8_t> encoded;
            {
                const std::uint64_t encodedSize = rendered.Size();
                if (encodedSize == 0 || encodedSize > MaxEncodedPngBytes) {
                    return outcome;
                }
                winrt::Windows::Storage::Streams::DataReader reader{
                    rendered.GetInputStreamAt(0)};
                const auto loading = reader.LoadAsync(
                    static_cast<std::uint32_t>(encodedSize));
                if (!WaitForAsync(loading, cancel, deadline, outcome.cancelled)) {
                    return outcome;
                }
                const std::uint32_t available = loading.GetResults();
                // LoadAsync may answer with less than the stream declared; the decoder reads only
                // what actually arrived, so a short answer is not padded with invented bytes.
                if (available == 0 || available > MaxEncodedPngBytes) {
                    return outcome;
                }
                encoded.assign(available, 0);
                winrt::array_view<std::uint8_t> view(encoded.data(),
                    encoded.data() + encoded.size());
                reader.ReadBytes(view);
            }

            // The factory is created inside this apartment and released with it.  A static
            // factory would outlive the CoUninitialize above and be handed to a later thread
            // whose apartment never created it -- a cross-apartment COM pointer by accident.
            ComHandle<IWICImagingFactory> factory;
            if (FAILED(::CoCreateInstance(CLSID_WICImagingFactory, nullptr,
                CLSCTX_INPROC_SERVER, IID_PPV_ARGS(factory.AddressOf()))) || !factory) {
                return outcome;
            }
            ComHandle<IWICStream> bytes;
            if (FAILED(factory.Get()->CreateStream(bytes.AddressOf())) || !bytes) {
                return outcome;
            }
            // MaxEncodedPngBytes is below DWORD::MAX, so the narrowing conversion cannot wrap.
            if (FAILED(bytes.Get()->InitializeFromMemory(encoded.data(),
                static_cast<DWORD>(encoded.size())))) {
                return outcome;
            }
            ComHandle<IWICBitmapDecoder> decoder;
            if (FAILED(factory.Get()->CreateDecoderFromStream(bytes.Get(), nullptr,
                WICDecodeMetadataCacheOnDemand, decoder.AddressOf())) || !decoder) {
                return outcome;
            }
            ComHandle<IWICBitmapFrameDecode> frame;
            if (FAILED(decoder.Get()->GetFrame(0, frame.AddressOf())) || !frame) {
                return outcome;
            }
            outcome.step = 7;
            if (!CopyFrameAtSize(factory.Get(), frame.Get(), targetWidth, targetHeight,
                outcome.surface)) {
                return outcome;
            }
        }
        catch (...) {
            outcome.cancelled = cancelledNow();
            return outcome;
        }

        outcome.ok = true;
        outcome.step = 0;
        return outcome;
    }
}
