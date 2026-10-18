#include "pch.h"
#include "platform/ShellIcons.h"
#include <commctrl.h>
// The C++ body of IImageList lives in commoncontrols.h; commctrl.h only forward-declares it,
// which is enough for the handle casts below but not for Release() or __uuidof().
#include <commoncontrols.h>
#include <shellapi.h>
#include <filesystem>
#include <system_error>
#include <utility>

// ASCII only: the labels here are read by the probe harness as well as by a person.
namespace omni::platform
{
namespace
{
    // ASCII-only folding on purpose.  The shell already matches extensions case-insensitively, so
    // the fold exists purely to keep .DOCX and .docx in one cache entry; a non-ASCII extension is
    // left alone rather than folded through a locale the daemon and the launcher may not share.
    void FoldAsciiLower(std::wstring& text)
    {
        for (wchar_t& value : text) {
            if (value >= L'A' && value <= L'Z') {
                value = static_cast<wchar_t>(value - L'A' + L'a');
            }
        }
    }

    // The icon SHGetFileInfo returns is owned by the caller, as are the two surfaces GetIconInfo
    // reports.  Both guards exist so the early returns below cannot leak a GDI handle, which a
    // streaming result list would accumulate row after row.
    struct IconGuard
    {
        explicit IconGuard(HICON value) : icon{ value } {}
        IconGuard(IconGuard const&) = delete;
        IconGuard& operator=(IconGuard const&) = delete;
        ~IconGuard()
        {
            if (icon != nullptr) {
                DestroyIcon(icon);
            }
        }

        HICON icon;
    };

    // SHGetImageList hands back the shell-owned list, so the reference goes down but the list
    // itself is never destroyed.
    struct ImageListGuard
    {
        explicit ImageListGuard(IImageList* value) : list{ value } {}
        ImageListGuard(ImageListGuard const&) = delete;
        ImageListGuard& operator=(ImageListGuard const&) = delete;
        ~ImageListGuard()
        {
            if (list != nullptr) {
                list->Release();
            }
        }

        IImageList* list;
    };

    struct SurfaceGuard
    {
        explicit SurfaceGuard(ICONINFO const& info) : color{ info.hbmColor }, mask{ info.hbmMask } {}
        SurfaceGuard(SurfaceGuard const&) = delete;
        SurfaceGuard& operator=(SurfaceGuard const&) = delete;
        ~SurfaceGuard()
        {
            if (color != nullptr) {
                DeleteObject(color);
            }
            if (mask != nullptr) {
                DeleteObject(mask);
            }
        }

        HBITMAP color;
        HBITMAP mask;
    };

    // Copy the colour surface of an icon into straight BGRA.  Every refusal here is deliberate: a
    // frame the launcher is not sure about loses its row icon and falls back to the tinted chip,
    // which is a visibly wrong icon, never a black box or a corrupt frame.
    bool ReadIconFrame(HICON icon, ShellIconFrame& frame)
    {
        ICONINFO iconInfo{};
        if (GetIconInfo(icon, &iconInfo) == 0) {
            return false;
        }
        SurfaceGuard surfaces{ iconInfo };
        if (iconInfo.hbmColor == nullptr) {
            // A monochrome icon has no colour surface; its bitmap is the 1 bpp mask whose two
            // halves are the AND and XOR planes.  Reading it would mean trusting the orientation of
            // a legacy format for a row that already has a good chip.
            return false;
        }

        BITMAP bitmap{};
        if (GetObjectW(iconInfo.hbmColor, sizeof(bitmap), &bitmap) == 0) {
            return false;
        }
        if (bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0) {
            return false;
        }
        // Checked before the allocation: the size comes from an icon handler, not from this process.
        if (bitmap.bmWidth > static_cast<LONG>(MaxShellIconEdgePx)
            || bitmap.bmHeight > static_cast<LONG>(MaxShellIconEdgePx)) {
            return false;
        }
        const std::uint32_t width = static_cast<std::uint32_t>(bitmap.bmWidth);
        const std::uint32_t height = static_cast<std::uint32_t>(bitmap.bmHeight);
        // width and height are both at most MaxShellIconEdgePx, so the product cannot wrap and the
        // allocation is bounded by MaxShellIconFrameBytes before it happens.
        std::vector<std::uint8_t> pixels(std::size_t{ width } * static_cast<std::size_t>(height)
            * 4u, 0u);

        BITMAPINFO header{};
        header.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        header.bmiHeader.biWidth = bitmap.bmWidth;
        // Negative requests a top-down DIB, so buffer row 0 is the top of the icon and the stride
        // arithmetic downstream matches what XAML draws.  32 bpp asks GDI to convert a 16 or 24 bpp
        // surface instead of leaving the caller to decode an unknown mask layout.
        header.bmiHeader.biHeight = -bitmap.bmHeight;
        header.bmiHeader.biPlanes = 1;
        header.bmiHeader.biBitCount = 32;
        header.bmiHeader.biCompression = BI_RGB;

        HDC const screen = GetDC(nullptr);
        const int scanned = GetDIBits(screen, iconInfo.hbmColor, 0u, height, pixels.data(), &header,
            DIB_RGB_COLORS);
        if (screen != nullptr) {
            ReleaseDC(nullptr, screen);
        }
        if (scanned <= 0 || static_cast<std::uint32_t>(scanned) != height) {
            return false;
        }

        ShellIconFrame candidate;
        candidate.width = width;
        candidate.height = height;
        candidate.stride = width * 4u;
        candidate.pixels = std::move(pixels);
        if (ShellIconFrameBytes(candidate) > MaxShellIconFrameBytes) {
            return false;
        }
        if (!ShellIconFrameHasAlpha(candidate)) {
            return false;
        }
        frame = std::move(candidate);
        return true;
    }
}

bool NormalizeShellIconKey(std::wstring const& path, std::wstring& key)
{
    key.clear();
    if (path.empty() || path.size() > MaxShellIconPathChars) {
        return false;
    }
    // A trailing separator is how the backend spells a folder row, and the shell only answers with
    // the folder icon when it is told the object is a directory.
    if (wchar_t const last = path.back(); last == L'\\' || last == L'/') {
        key = ShellIconDirectoryKey;
        return true;
    }
    std::wstring extension;
    try {
        // Same reader the glyph table uses, so a dot in a directory name, a dotfile and a multi-dot
        // name classify identically here and in the chip.
        extension = std::filesystem::path{ path }.extension().wstring();
    }
    catch (...) {
        return false;
    }
    if (extension.empty()) {
        // Legitimate bucket: the empty key is the shell's generic document icon, and a dotfile
        // legitimately lands there too.
        return true;
    }
    if (extension.size() > MaxShellIconKeyChars || extension.front() != L'.') {
        return false;
    }
    for (wchar_t const value : extension) {
        if (value == L'\\' || value == L'/' || value == L':' || value == L'\0') {
            return false;
        }
    }
    FoldAsciiLower(extension);
    key = std::move(extension);
    return true;
}

bool IsShellIconKey(std::wstring const& key)
{
    if (key.empty() || key == ShellIconDirectoryKey) {
        return true;
    }
    if (key.size() < 2u || key.size() > MaxShellIconKeyChars || key.front() != L'.') {
        return false;
    }
    for (wchar_t const value : key) {
        // The wildcards are refused so no caller can smuggle a glob into the shell lookup; the
        // directory sentinel is the only star that survives, and it returned above.
        if (value == L'\\' || value == L'/' || value == L':' || value == L'*' || value == L'?'
            || value == L'\0') {
            return false;
        }
    }
    return true;
}

std::size_t ShellIconFrameBytes(ShellIconFrame const& frame) noexcept
{
    return frame.pixels.size();
}

bool ShellIconFrameHasAlpha(ShellIconFrame const& frame) noexcept
{
    if (frame.IsEmpty()) {
        return false;
    }
    for (std::size_t offset = 3u; offset < frame.pixels.size(); offset += 4u) {
        if (frame.pixels[offset] != 0u) {
            return true;
        }
    }
    return false;
}

bool CopyShellIconFramePremultiplied(
    ShellIconFrame const& frame,
    std::uint8_t* destination,
    std::size_t destinationBytes) noexcept
{
    const std::size_t rowBytes = std::size_t{ frame.width } * 4u;
    const std::size_t needed = std::size_t{ frame.height } * frame.stride;
    if (destination == nullptr || frame.IsEmpty() || frame.width > MaxShellIconEdgePx
        || frame.height > MaxShellIconEdgePx || frame.stride != rowBytes
        || needed != destinationBytes || frame.pixels.size() < needed) {
        return false;
    }
    for (std::size_t offset = 0; offset < needed; offset += 4u) {
        const std::uint32_t alpha = frame.pixels[offset + 3u];
        // Straight alpha to premultiplied.  255 * 255 fits a widened int, and truncating the
        // rounding is invisible at the 32 dp the row actually draws.
        destination[offset] = static_cast<std::uint8_t>(frame.pixels[offset] * alpha / 255u);
        destination[offset + 1u] = static_cast<std::uint8_t>(frame.pixels[offset + 1u] * alpha / 255u);
        destination[offset + 2u] = static_cast<std::uint8_t>(frame.pixels[offset + 2u] * alpha / 255u);
        destination[offset + 3u] = static_cast<std::uint8_t>(alpha);
    }
    return true;
}

bool TryLoadShellIcon(std::wstring const& key, ShellIconFrame& frame)
{
    frame = ShellIconFrame{};
    if (!IsShellIconKey(key)) {
        return false;
    }
    // SHGFI_USEFILEATTRIBUTES classifies from the extension and the attributes alone: the name is a
    // label rather than a path, so nothing is opened and a removed disk or a dead share cannot
    // stall a row.  SHGFI_LARGEICON follows the system icon size, which is the scaled size a
    // per-monitor-aware process draws, so 32 dp stays crisp without a second request.
    std::wstring probe{ L"OmniRepereProbe" };
    DWORD attributes = FILE_ATTRIBUTE_NORMAL;
    if (key == ShellIconDirectoryKey) {
        attributes = FILE_ATTRIBUTE_DIRECTORY;
    }
    else if (!key.empty()) {
        probe += key;
    }

    // Preferred: the extra-large list.  The row slot is 32 dp, which is 48 physical pixels at the
    // 150 % scaling this product is designed for, so a 48 px frame lands 1:1 instead of being
    // upscaled out of the 32 px system icon and drawn soft.  Icon indices are shared across the
    // size variants of the system image list, so the index the large lookup reports is the index
    // the extra-large list stores for the same family.
    SHFILEINFOW indexed{};
    const DWORD_PTR indexedList = SHGetFileInfoW(probe.c_str(), attributes, &indexed, sizeof(indexed),
        SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX | SHGFI_LARGEICON);
    if (indexedList != 0) {
        IImageList* list = nullptr;
        if (SUCCEEDED(SHGetImageList(SHIL_EXTRALARGE, IID_PPV_ARGS(&list))) && list != nullptr) {
            ImageListGuard guard{ list };
            HICON const icon = ImageList_GetIcon(
                IImageListToHIMAGELIST(list), indexed.iIcon, ILD_TRANSPARENT);
            if (icon != nullptr) {
                IconGuard owned{ icon };
                if (ReadIconFrame(icon, frame)) {
                    return true;
                }
            }
        }
    }

    // Fallback: the icon GDI builds for the large size (32 px at 100 %).  A softer row icon beats a
    // missing one, and comctl32 is a hard dependency of the shell rather than of this process.
    frame = ShellIconFrame{};
    SHFILEINFOW info{};
    const DWORD_PTR listed = SHGetFileInfoW(probe.c_str(), attributes, &info, sizeof(info),
        SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | SHGFI_LARGEICON);
    if (listed == 0 || info.hIcon == nullptr) {
        return false;
    }
    IconGuard guard{ info.hIcon };
    return ReadIconFrame(info.hIcon, frame);
}
}
