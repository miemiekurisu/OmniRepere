#pragma once
// Result-row icon mapping, shared by the launcher list and the Full Search list.
//
// The mapping used to be a file-local helper inside MainWindow.cpp, which meant a second
// results list had either to copy the table or render different icons for the same file.
// Like the rest of insights/, this depends on nothing but the standard library, so it is
// reviewable line by line and executable by the native probe without XAML or a window.
#include <cstdint>
#include <string>

namespace omni::insights
{
    // Segoe Fluent icon for one result.  A known business kind wins over the extension, and an
    // unknown kind falls back to the generic document glyph: every input renders a glyph, so a
    // row never loses its leading icon column.  The returned pointer is a static literal and
    // stays valid for the lifetime of the process.  The extension is read through
    // std::filesystem::path so a dot in a directory name, a dotfile and a multi-dot name all
    // behave exactly as they did when this table lived in the launcher.
    wchar_t const* ResultGlyph(std::wstring const& kind, std::wstring const& path);

    // Chip colour for the same classification, so a row says "PDF" or "spreadsheet" at a glance
    // the way documents/效果图 does instead of leaving every glyph a bare outline.  The value is
    // 0x00RRGGBB: the alpha byte is deliberately zero because the caller owns the alpha it draws
    // with, which keeps this table reviewable as pure colour data and testable without XAML.
    // Unknown input falls through to the neutral grey rather than to a family colour, so a new
    // extension can never silently claim to be a Word document.
    std::uint32_t ResultGlyphTint(std::wstring const& kind, std::wstring const& path);

    // Human-readable type for the same classification, because documents/效果图 writes
    // "Microsoft Word 文档 (.docx)" in the inspector while the backend only ever reports the
    // business kind `file` plus an extension.  A known business kind wins over the extension, the
    // extension wins over the generic fallback, and every input yields a non-empty name so the
    // inspector can never render a bare " .docx".  Static literal, valid for the process.
    wchar_t const* ResultTypeName(std::wstring const& kind, std::wstring const& path);

    // True when the path names a picture by extension, whatever business kind the backend reported.
    // The photo plane is a separate index and reports most pictures as the generic `file`, so a
    // decision that read only the kind would never ask for a bitmap for exactly the rows the list
    // already draws with a picture glyph.  The glyph, the type name and the preview read this one
    // table, so the three cannot disagree about what a file is.
    bool HasImageExtension(std::wstring const& path);

    // True when the path names a video container the ingest plane samples
    // keyframes from.  The preview column uses it to ask for the cached
    // first-frame cover, and the row glyph uses the same table, so the two
    // cannot disagree about what counts as a video.
    bool HasVideoExtension(std::wstring const& path);

    // True when the path names a PDF.  The inspector asks this before it commits to a page
    // raster: the backend reports a page for a PDF hit, but the same extension table that draws
    // the row glyph has to agree, or a row would claim a page the rasteriser never opens.
    bool IsPdfPath(std::wstring const& path);
}
