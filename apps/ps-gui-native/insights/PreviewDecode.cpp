#include "pch.h"
#include "insights/PreviewDecode.h"
#include <wincodec.h>
#include <wincodec.h>
#include <ole2.h>
#include <utility>

namespace omni::insights
{
    namespace
    {
        // Owns one COM pointer without pulling a second smart-pointer family into the project.
        // Release-on-destruct and release-on-reassign are the two rules; nothing here is shared
        // across threads, so there is no reference-count subtlety beyond that.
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
            T* operator->() const noexcept { return pointer_; }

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

        // The preview worker is a plain std::thread with no apartment of its own and WIC is a COM
        // component.  Initialising on entry and unwinding on exit keeps the call self-contained; a
        // thread that already has an apartment (RPC_E_CHANGED_MODE) is left exactly as it was,
        // which is why only a successful init is allowed to uninitialise.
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
        // One factory for the life of the process.  Creating it activates a DLL, and WIC's factory
        // is free-threaded, so every worker can share it.  It is deliberately never released: a
        // process-lifetime singleton held by a static is exactly the case where tearing it down
        // during static destruction is a worse idea than holding one small object forever.
        IWICImagingFactory* SharedFactory()
        {
            static IWICImagingFactory* const factory = []
            {
                ApartmentGuard apartment;
                IWICImagingFactory* created = nullptr;
                if (FAILED(::CoCreateInstance(CLSID_WICImagingFactory, nullptr,
                    CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&created)))) {
                    return static_cast<IWICImagingFactory*>(nullptr);
                }
                return created;
            }();
            return factory;
        }

        // The last step of both paths: the source already answers at the size wanted, so all that
        // is left is a tight top-down buffer.  Every number here comes from a size this module
        // chose, which is what makes the byte ceiling a real bound rather than a hope.
        bool CopyAtSize(IWICBitmapSource& source, std::uint32_t width, std::uint32_t height,
            PreviewSurface& out)
        {
            const std::size_t stride = static_cast<std::size_t>(width) * 4ull;
            const std::size_t bytes = stride * static_cast<std::size_t>(height);
            if (width == 0 || height == 0 || bytes == 0 || bytes > MaxPreviewSurfaceBytes) {
                return false;
            }
            PreviewSurface surface;
            surface.width = width;
            surface.height = height;
            try {
                surface.pixels.assign(bytes, 0);
            }
            catch (...) {
                // A refused allocation is a preview that does not appear, not a window that closes.
                return false;
            }
            if (FAILED(source.CopyPixels(nullptr, static_cast<UINT>(stride),
                static_cast<UINT>(bytes), surface.pixels.data()))) {
                return false;
            }
            out = std::move(surface);
            return true;
        }
        // The path that matters for a photograph.  IWICBitmapSourceTransform lets a JPEG decoder
        // stop at 1/2, 1/4 or 1/8 of the DCT grid instead of building the whole raster and
        // shrinking it afterwards, which is the difference between tens of milliseconds and a
        // 24-megapixel decode.  The contract is strict about the numbers: CopyPixels documents that
        // uiWidth and uiHeight "must equal the value obtainable through GetClosestSize" and that
        // the destination format must be one obtained through GetClosestPixelFormat, so both are
        // asked for and both are honoured rather than assumed.
        //
        // The size that comes back is therefore WIC's, not ours: on a JPEG it is the native factor
        // nearest the request, which can be somewhat larger than the request.  That is accepted --
        // a 500 px surface under a 392 px box costs nothing to blend -- but a codec that answers
        // with more than twice the request is not down-scaling in the DCT at all (a PNG transform
        // reports the natural size), and for those the scaler path is the honest one.
        bool DecodeThroughTransform(IWICBitmapFrameDecode* frame, std::uint32_t targetWidth,
            std::uint32_t targetHeight, PreviewSurface& out)
        {
            ComHandle<IWICBitmapSourceTransform> transform;
            if (FAILED(frame->QueryInterface(IID_PPV_ARGS(transform.AddressOf()))) || !transform) {
                return false;
            }
            WICPixelFormatGUID format = GUID_WICPixelFormat32bppPBGRA;
            if (FAILED(transform->GetClosestPixelFormat(&format))
                || !(format == GUID_WICPixelFormat32bppPBGRA)) {
                return false;
            }
            UINT width = targetWidth;
            UINT height = targetHeight;
            if (FAILED(transform->GetClosestSize(&width, &height))) {
                return false;
            }
            const std::uint64_t limitWidth = static_cast<std::uint64_t>(targetWidth) * 2ull;
            const std::uint64_t limitHeight = static_cast<std::uint64_t>(targetHeight) * 2ull;
            if (width == 0 || height == 0
                || static_cast<std::uint64_t>(width) > limitWidth
                || static_cast<std::uint64_t>(height) > limitHeight) {
                return false;
            }
            const std::size_t stride = static_cast<std::size_t>(width) * 4ull;
            const std::size_t bytes = stride * static_cast<std::size_t>(height);
            if (bytes == 0 || bytes > MaxPreviewSurfaceBytes) {
                return false;
            }
            PreviewSurface surface;
            surface.width = static_cast<std::uint32_t>(width);
            surface.height = static_cast<std::uint32_t>(height);
            try {
                surface.pixels.assign(bytes, 0);
            }
            catch (...) {
                return false;
            }
            const HRESULT result = transform->CopyPixels(nullptr, width, height, &format,
                WICBitmapTransformRotate0, static_cast<UINT>(stride),
                static_cast<UINT>(bytes), surface.pixels.data());
            // The format is in/out: whatever the codec actually wrote is recorded there, and a
            // surface that is not the premultiplied BGRA the surface type promises is refused
            // rather than handed to a compositor that would blend it wrong.
            if (FAILED(result) || !(format == GUID_WICPixelFormat32bppPBGRA)) {
                return false;
            }
            out = std::move(surface);
            return true;
        }
        // Every codec WIC will not scale natively -- BMP, GIF, TIFF, PNG, and any JPEG the
        // transform refused -- arrives here.  Two documented pieces in the order that keeps the
        // raster lazy: convert to the one pixel format the surface type means, then scale, so the
        // scaler reads through the converter strip by strip instead of materialising the source.
        // The scaler produces exactly the size it was given, which is what the transform path
        // cannot promise.
        bool DecodeThroughScaler(IWICImagingFactory* factory, IWICBitmapFrameDecode* frame,
            std::uint32_t width, std::uint32_t height, PreviewSurface& out)
        {
            ComHandle<IWICFormatConverter> converter;
            if (FAILED(factory->CreateFormatConverter(converter.AddressOf())) || !converter) {
                return false;
            }
            if (FAILED(converter->Initialize(frame, GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone, nullptr, 0.0, WICBitmapPaletteTypeCustom))) {
                return false;
            }
            ComHandle<IWICBitmapScaler> scaler;
            if (FAILED(factory->CreateBitmapScaler(scaler.AddressOf())) || !scaler) {
                return false;
            }
            if (FAILED(scaler->Initialize(converter.Get(), width, height,
                WICBitmapInterpolationModeFant))) {
                return false;
            }
            WICPixelFormatGUID written{};
            if (FAILED(scaler->GetPixelFormat(&written))
                || !(written == GUID_WICPixelFormat32bppPBGRA)) {
                return false;
            }
            return CopyAtSize(*scaler.Get(), width, height, out);
        }
    }
    void PreviewScaledSize(std::uint32_t sourceWidth, std::uint32_t sourceHeight,
        std::uint32_t maxEdge, std::uint32_t& width, std::uint32_t& height)
    {
        width = 0;
        height = 0;
        if (sourceWidth == 0 || sourceHeight == 0 || maxEdge == 0) {
            return;
        }
        if (sourceWidth <= maxEdge && sourceHeight <= maxEdge) {
            width = sourceWidth;
            height = sourceHeight;
            return;
        }
        // Fixed point, rounded up, so a thin panorama never collapses to a zero-height row and a
        // six-digit source dimension never goes through a float on the way to an answer.
        const std::uint64_t longEdge = sourceWidth > sourceHeight
            ? static_cast<std::uint64_t>(sourceWidth)
            : static_cast<std::uint64_t>(sourceHeight);
        const std::uint64_t shortEdge = sourceWidth > sourceHeight
            ? static_cast<std::uint64_t>(sourceHeight)
            : static_cast<std::uint64_t>(sourceWidth);
        std::uint64_t shortTarget = (static_cast<std::uint64_t>(maxEdge) * shortEdge
            + longEdge - 1ull) / longEdge;
        if (shortTarget == 0) {
            shortTarget = 1;
        }
        if (shortTarget > maxEdge) {
            shortTarget = maxEdge;
        }
        if (sourceWidth > sourceHeight) {
            width = maxEdge;
            height = static_cast<std::uint32_t>(shortTarget);
        }
        else {
            width = static_cast<std::uint32_t>(shortTarget);
            height = maxEdge;
        }
    }

    bool DecodePreviewSurface(wchar_t const* path, std::uint32_t maxEdge, PreviewSurface& out)
    {
        if (path == nullptr || path[0] == L'\0' || maxEdge == 0
            || maxEdge > MaxPreviewSurfaceEdge) {
            return false;
        }
        ApartmentGuard apartment;
        IWICImagingFactory* const factory = SharedFactory();
        if (factory == nullptr) {
            return false;
        }
        ComHandle<IWICBitmapDecoder> decoder;
        if (FAILED(factory->CreateDecoderFromFilename(path, nullptr, GENERIC_READ,
            WICDecodeMetadataCacheOnDemand, decoder.AddressOf())) || !decoder) {
            return false;
        }
        ComHandle<IWICBitmapFrameDecode> frame;
        if (FAILED(decoder->GetFrame(0, frame.AddressOf())) || !frame) {
            return false;
        }
        // The natural size is asked for because the target depends on it, never to refuse a large
        // photograph: what gets allocated is derived from the target, so a hundred-megapixel source
        // is decoded at a fraction of its size rather than declined.
        UINT naturalWidth = 0;
        UINT naturalHeight = 0;
        if (FAILED(frame->GetSize(&naturalWidth, &naturalHeight))
            || naturalWidth == 0 || naturalHeight == 0) {
            return false;
        }
        std::uint32_t targetWidth = 0;
        std::uint32_t targetHeight = 0;
        PreviewScaledSize(naturalWidth, naturalHeight, maxEdge, targetWidth, targetHeight);
        if (targetWidth == 0 || targetHeight == 0) {
            return false;
        }
        if (DecodeThroughTransform(frame.Get(), targetWidth, targetHeight, out)) {
            return true;
        }
        return DecodeThroughScaler(factory, frame.Get(), targetWidth, targetHeight, out);
    }

    int WarmPreviewDecoder()
    {
        ApartmentGuard apartment;
        IWICImagingFactory* const factory = SharedFactory();
        if (factory == nullptr) {
            return 1;
        }
        // One black tile, encoded by WIC itself so the warm-up reads no file and trusts no fixture
        // on disk.  The bytes travel through an HGLOBAL-backed IStream rather than the fixed
        // buffer IWICStream::InitializeFromMemory would accept: that contract keeps the caller's
        // buffer at its declared size and reports no written length back, which is the wrong shape
        // for "encode something here, then read whatever came out of it".
        constexpr UINT side = 8;
        // cbStride is a row, not a pixel: WIC rejects anything under width x
        // bytes-per-pixel and demands a multiple of four, so an 8x8 24bpp tile is
        // 24 bytes a row and 192 for the buffer. Passing 3 here (bytes per pixel)
        // made the very first call fail with E_INVALIDARG, which is why every
        // warm-up reported failure and the first picture kept paying for the codec.
        constexpr UINT rowBytes = side * 3;
        std::uint8_t pixels[side * side * 3] = {};
        ComHandle<IWICBitmap> source;
        if (FAILED(factory->CreateBitmapFromMemory(side, side, GUID_WICPixelFormat24bppBGR, rowBytes,
                static_cast<UINT>(sizeof(pixels)), pixels, source.AddressOf()))
            || !source) {
            return 2;
        }
        ComHandle<IStream> bytes;
        if (FAILED(::CreateStreamOnHGlobal(nullptr, TRUE, bytes.AddressOf())) || !bytes) {
            return 3;
        }
        ComHandle<IWICBitmapEncoder> encoder;
        if (FAILED(factory->CreateEncoder(GUID_ContainerFormatJpeg, nullptr,
                encoder.AddressOf()))
            || !encoder) {
            return 4;
        }
        // NoCache is the only option the JPEG encoder honours: asking WIC to cache
        // the frame in memory before writing fails Initialize outright, which is how
        // this warm-up reported stage 5 while looking like a codec problem. The bytes
        // still land in the HGLOBAL stream, written as the encoder produces them.
        if (FAILED(encoder->Initialize(bytes.Get(), WICBitmapEncoderNoCache))) {
            return 5;
        }
        ComHandle<IWICBitmapFrameEncode> encodedFrame;
        if (FAILED(encoder->CreateNewFrame(encodedFrame.AddressOf(), nullptr)) || !encodedFrame) {
            return 6;
        }
        if (FAILED(encodedFrame->Initialize(nullptr))) {
            return 7;
        }
        GUID frameFormat = GUID_WICPixelFormat24bppBGR;
        if (FAILED(encodedFrame->SetPixelFormat(&frameFormat))) {
            return 8;
        }
        if (FAILED(encodedFrame->WriteSource(source.Get(), nullptr))) {
            return 9;
        }
        if (FAILED(encodedFrame->Commit()) || FAILED(encoder->Commit())) {
            return 10;
        }
        // Reading the bytes back is the half that matters: the JPEG decoder is a separate
        // activation from the encoder, and it is the decoder every real preview needs.  The commit
        // above leaves the cursor at the end of the stream and WIC decodes from the cursor, so the
        // stream has to go back to the start -- without this the decoder is handed zero bytes, the
        // warm-up fails, and the first picture still pays for the codec.
        LARGE_INTEGER const start{};
        if (FAILED(bytes->Seek(start, STREAM_SEEK_SET, nullptr))) {
            return 11;
        }
        ComHandle<IWICBitmapDecoder> decoder;
        if (FAILED(factory->CreateDecoderFromStream(bytes.Get(), nullptr,
                WICDecodeMetadataCacheOnLoad, decoder.AddressOf()))
            || !decoder) {
            return 12;
        }
        ComHandle<IWICBitmapFrameDecode> frame;
        if (FAILED(decoder->GetFrame(0, frame.AddressOf())) || !frame) {
            return 13;
        }
        UINT naturalWidth = 0;
        UINT naturalHeight = 0;
        if (FAILED(frame->GetSize(&naturalWidth, &naturalHeight))
            || naturalWidth == 0 || naturalHeight == 0) {
            return 14;
        }
        std::uint32_t targetWidth = 0;
        std::uint32_t targetHeight = 0;
        PreviewScaledSize(naturalWidth, naturalHeight, side, targetWidth, targetHeight);
        if (targetWidth == 0 || targetHeight == 0) {
            return 15;
        }
        PreviewSurface surface;
        if (DecodeThroughTransform(frame.Get(), targetWidth, targetHeight, surface)) {
            return 0;
        }
        return DecodeThroughScaler(factory, frame.Get(), targetWidth, targetHeight, surface) ? 0 : 99;
    }

    bool CopyPreviewSurfaceTo(PreviewSurface const& surface, std::uint8_t* destination,
        std::size_t destinationBytes) noexcept
    {
        if (destination == nullptr || surface.IsEmpty()) {
            return false;
        }
        // Recomputed from the width rather than trusted from the field, so a surface whose two
        // disagree is refused instead of copying a short row over the next one.
        const std::size_t rowBytes = static_cast<std::size_t>(surface.width) * 4ull;
        const std::size_t needed = rowBytes * static_cast<std::size_t>(surface.height);
        if (needed != destinationBytes || surface.pixels.size() < needed
            || needed > MaxPreviewSurfaceBytes) {
            return false;
        }
        std::memcpy(destination, surface.pixels.data(), needed);
        return true;
    }
}