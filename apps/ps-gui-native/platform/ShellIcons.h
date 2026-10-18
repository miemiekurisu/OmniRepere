#pragma once
// Shell file-type icons for the result rows (doc 57 P5e).
//
// The guide authorises exactly two sources for the leading row icon: line 51 "the plain result
// list only draws the system file-type icon or a cached icon" and section 5 "the file type icon
// may use an OS/cached icon".  screenshots/02_results_preview_off.png draws the real Explorer
// icon per family, so the launcher asks the shell instead of inventing a glyph.  The coloured
// chip from insights/KindGlyph stays as the fallback for every frame the shell refuses, so a row
// can never lose its leading icon column (section 5).
//
// Like the rest of platform/ no Win32 type escapes this header (doc 80): a frame is plain bytes,
// which also keeps the classification helpers executable by the native probe without XAML, a
// window or a daemon.
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace omni::platform
{
    // One decoded icon frame.  The bytes are straight (not premultiplied) BGRA, which is what
    // GetDIBits hands back for a 32-bit colour depth and what a SoftwareBitmap created with
    // BitmapAlphaMode::Straight expects, so nobody downstream has to guess at the contract.
    struct ShellIconFrame
    {
        std::uint32_t width{};
        std::uint32_t height{};
        // Bytes per row.  Fixed at 4 * width: the frame is always converted to 32 bpp on the way
        // out, so a consumer can index (y * stride + x * 4) without a format switch.
        std::uint32_t stride{};
        std::vector<std::uint8_t> pixels;

        bool IsEmpty() const noexcept
        {
            return pixels.empty() || width == 0u || height == 0u;
        }
    };

    // Rows that point at a folder have no extension to key on, and the shell only reports the
    // folder icon when it is told the object is a directory.  The key carries that fact instead of
    // a second field travelling with it, so one string stays the whole cache key.
    inline constexpr wchar_t const* ShellIconDirectoryKey = L"*directory";
    // Longer than any real extension by a wide margin; refused rather than truncated, because a
    // truncated extension would render a different file type.
    inline constexpr std::size_t MaxShellIconKeyChars = 16;
    // The Win32 path budget.  Longer input is refused before the shell sees it (repo rule 1).
    inline constexpr std::size_t MaxShellIconPathChars = 32000;
    // Jumbo icons are 256 px today and the launcher draws 32 dp.  The cap exists so a third-party
    // icon handler cannot provoke an unbounded allocation through a result row (repo rule 6).
    inline constexpr std::uint32_t MaxShellIconEdgePx = 256;
    // The byte bound that goes with the edge cap: 256 * 256 * 4.  A frame above it is refused.
    inline constexpr std::size_t MaxShellIconFrameBytes = std::size_t{ MaxShellIconEdgePx }
        * MaxShellIconEdgePx * 4u;

    // Pure: the cache key for one result path.  An extension folds to ASCII lower case so .PDF and
    // .pdf share one frame; an extension-less file gets the empty key, which is the shell's own
    // generic-document bucket; a trailing separator gets ShellIconDirectoryKey.  A path with no
    // usable leaf, a separator inside the extension and anything over the two limits are refused
    // so the caller keeps the chip instead of guessing.
    bool NormalizeShellIconKey(std::wstring const& path, std::wstring& key);

    // Pure: is this a key TryLoadShellIcon accepts?  Empty (generic document), the directory
    // sentinel, or a dot-prefixed extension of at most MaxShellIconKeyChars characters.
    bool IsShellIconKey(std::wstring const& key);

    // Pure: bytes the frame occupies, which is what a caller bounds its cache with.  Reported from
    // the buffer, not from width * height * 4, so a half-filled frame can never look small.
    std::size_t ShellIconFrameBytes(ShellIconFrame const& frame) noexcept;

    // Pure: does the frame carry alpha at all?  A frame whose alpha byte is zero everywhere is a
    // legacy colour-keyed icon: the launcher refuses it rather than painting the colour key as a
    // black box behind the row, because the AND mask that would fix it is not reliable across the
    // icon formats the shell returns.  A fully opaque frame (alpha 255 everywhere) is fine.
    bool ShellIconFrameHasAlpha(ShellIconFrame const& frame) noexcept;

    // Pure: copy a straight-alpha frame into a premultiplied BGRA surface, which is what a
    // WriteableBitmap holds and what the compositor blends without a second multiply per pixel.
    // Every bound is checked before the first write, so a refusal never leaves a half-painted
    // surface: the destination has to be exactly the frame byte count, and a frame whose pitch is
    // not 4 * width is refused rather than silently resampled.  Nothing is written on a refusal.
    bool CopyShellIconFramePremultiplied(
        ShellIconFrame const& frame,
        std::uint8_t* destination,
        std::size_t destinationBytes) noexcept;

    // Win32.  Resolved from the extension alone (SHGFI_USEFILEATTRIBUTES): the file itself is
    // never opened, so a removable disk, a dead share or a deleted row cannot stall or poison the
    // lookup.  The extra-large system image list is preferred (48 px, which is what a 32 dp row
    // needs at 150 %) with the GDI large icon behind it.  Never throws; every failure leaves frame
    // empty and the caller on the chip.  Callable from a worker thread, which is the only place it
    // is used.
    bool TryLoadShellIcon(std::wstring const& key, ShellIconFrame& frame);
}
