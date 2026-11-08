#pragma once

// The six type tabs under the query box.  Tabs 1..4 (document / image / video / audio) also
// travel to the daemon as one extension set -- same-field extension predicates OR -- so a tab
// shows its whole type rather than whatever slice the previous top-K batch happened to hold.
// The classification still lives here because a row belongs to exactly one named tab, and
// because the backend cannot express the catch-all: that tab is every kind and extension the
// four named sets do not claim, and negation is prefix-only.  The counts are therefore the
// histogram of the last unfiltered batch, the only batch that can speak for all six tabs, so
// stepping through the tabs never moves a number.
// Everything in this header is pure and free of the IPC row type so LogicProbe can drive it
// without a window.
#include <array>
#include <cstddef>
#include <cstdint>
#include <cwctype>
#include <span>
#include <string>
#include <string_view>

namespace omni::insights
{
    inline constexpr std::uint32_t TypeFilterCount = 6;

    // The tab that shows every row of the batch, and the catch-all a row falls into when neither a
    // business kind nor a known extension names it.
    inline constexpr std::uint32_t TypeFilterAll = 0u;
    inline constexpr std::uint32_t TypeFilterOther = TypeFilterCount - 1u;

    inline constexpr std::size_t MaxTypeFilterExtensionChars = 64;

    inline std::uint32_t NormalizeTypeFilterIndex(std::uint32_t filterIndex)
    {
        return filterIndex % TypeFilterCount;
    }

    // Tab / Shift+Tab step the selection.  The tabs are a switch, not a focus ring, so the step
    // wraps in both directions and always lands on a real tab.
    inline std::uint32_t StepTypeFilterIndex(std::uint32_t filterIndex, bool forward)
    {
        const std::uint32_t selected = NormalizeTypeFilterIndex(filterIndex);
        return forward ? (selected + 1u) % TypeFilterCount
            : (selected + TypeFilterCount - 1u) % TypeFilterCount;
    }


    inline std::wstring_view TypeFilterName(std::uint32_t filterIndex)
    {
        static constexpr std::wstring_view names[]{
            L"全部", L"文档", L"图片", L"视频", L"音频", L"其他",
        };
        return names[NormalizeTypeFilterIndex(filterIndex)];
    }

    // The bare tab name, for the moment a count would be a lie: while a type tab narrows the
    // answer, or the histogram belongs to a different query, the other tabs have no honest number.
    inline std::wstring TypeFilterTabName(std::uint32_t filterIndex)
    {
        return std::wstring{ TypeFilterName(filterIndex) };
    }

    inline std::span<wchar_t const* const> TypeFilterExtensions(std::uint32_t filterIndex)
    {
        static constexpr wchar_t const* document[]{
            L"pdf", L"docx", L"doc", L"txt", L"md", L"xlsx", L"pptx",
            L"csv", L"rtf", L"ofd", L"log", L"htm", L"html", L"srt", L"epub",
        };
        static constexpr wchar_t const* image[]{
            L"png", L"jpg", L"jpeg", L"webp", L"bmp", L"gif", L"svg",
            L"heic", L"tif", L"tiff",
        };
        static constexpr wchar_t const* video[]{
            L"mp4", L"mkv", L"mov", L"avi", L"webm", L"wmv",
        };
        static constexpr wchar_t const* audio[]{
            L"mp3", L"flac", L"m4a", L"wav", L"aac", L"ogg",
        };
        static constexpr std::span<wchar_t const* const> empty{};
        switch (NormalizeTypeFilterIndex(filterIndex)) {
        case 1u: return document;
        case 2u: return image;
        case 3u: return video;
        case 4u: return audio;
        default: return empty;
        }
    }

    // 全部 and 其他 have no extension set: the first takes every row, the second is derived as
    // everything the four named sets do not claim -- a business kind (note, bookmark, collection,
    // schedule) or a file whose extension is unknown, missing, or too long to be one.
    inline std::uint32_t TypeFilterIndexForHit(std::wstring_view kind,
        std::wstring_view path)
    {
        if (kind != L"file") {
            return TypeFilterOther;
        }

        const std::size_t lastSeparator = path.find_last_of(L"\\/");
        const std::size_t lastDot = path.find_last_of(L'.');
        if (lastDot == std::wstring_view::npos
            || (lastSeparator != std::wstring_view::npos && lastDot < lastSeparator)) {
            return TypeFilterOther;
        }
        const std::size_t extensionLength = path.size() - lastDot - 1u;
        if (extensionLength == 0u || extensionLength > MaxTypeFilterExtensionChars) {
            return TypeFilterOther;
        }

        std::wstring lowered;
        lowered.reserve(extensionLength);
        for (std::size_t index = lastDot + 1u; index < path.size(); ++index) {
            const wchar_t character = path[index];
            // Indexed rather than substr so the fold copies nothing, and ASCII folded from two
            // comparisons because this runs per hit per projection: std::towlower reads the
            // locale on every call.  Above U+007F the Unicode fold is unchanged.
            lowered.push_back(character >= L'A' && character <= L'Z'
                ? static_cast<wchar_t>(character + (L'a' - L'A'))
                : (character < 0x80 ? character : static_cast<wchar_t>(std::towlower(character))));
        }

        for (std::uint32_t filterIndex = 1u; filterIndex < TypeFilterCount; ++filterIndex) {
            for (wchar_t const* const extension : TypeFilterExtensions(filterIndex)) {
                const std::wstring_view expected{ extension };
                if (expected == lowered) {
                    return filterIndex;
                }
            }
        }
        return TypeFilterOther;
    }

    // Whether a row is on screen under the selected tab.  全部 keeps every row, so the batch the
    // person is reading and the batch the counts describe are always the same batch.
    inline bool MatchesTypeFilter(std::uint32_t filterIndex, std::wstring_view kind,
        std::wstring_view path)
    {
        const std::uint32_t selected = NormalizeTypeFilterIndex(filterIndex);
        return selected == TypeFilterAll
            || TypeFilterIndexForHit(kind, path) == selected;
    }

    // The tab a row belongs to.  全部 is a view over the batch rather than a classification of a
    // row, so a stray all-index belongs to the catch-all rather than being counted twice, and an
    // index outside the named tabs goes there too because that tab is the one defined as whatever
    // the named sets do not claim.  A selection wraps since a wrap still names a real tab; a row
    // must not wrap, or a stray value would be counted as a picture it never was.
    inline std::uint32_t NormalizeTypeFilterHitIndex(std::uint32_t hitFilterIndex)
    {
        return hitFilterIndex >= 1u && hitFilterIndex <= TypeFilterOther ? hitFilterIndex
            : TypeFilterOther;
    }

    // Histogram over the tabs from the per-row indexes the caller already read off its own rows,
    // which keeps this header free of the IPC row type.  Element 0 counts every row and elements
    // 1..5 partition them, so counts[0] is the sum of the rest for any input -- which is exactly
    // the arithmetic the mock shows: 全部 (9) at the same time as 图片 (4) is the tab on screen.
    // The input length is bounded by the batch the render path already caps, so no ceiling is
    // added here (AGENTS.md 1).
    inline std::array<std::size_t, TypeFilterCount> TypeFilterHistogram(
        std::span<const std::uint32_t> hitFilterIndexes)
    {
        std::array<std::size_t, TypeFilterCount> counts{};
        counts[TypeFilterAll] = hitFilterIndexes.size();
        for (const std::uint32_t hitFilterIndex : hitFilterIndexes) {
            ++counts[NormalizeTypeFilterHitIndex(hitFilterIndex)];
        }
        return counts;
    }

    // "图片 (4)" -- the count is exact, because a rounded count would break the sum above.
    inline std::wstring TypeFilterTabLabel(std::uint32_t filterIndex, std::size_t count)
    {
        return std::wstring{ TypeFilterName(filterIndex) } + L" ("
            + std::to_wstring(count) + L")";
    }

    // "文档 (12+)" -- the batch behind it is only PART of the answer, so every count is a lower
    // bound: the daemon reported rows beyond the batch, or the batch filled the top-K cap with no
    // reported total.  A sum of lower bounds is still a lower bound of the sum, so the six tabs
    // keep describing one batch, and a bare "12" no longer claims the index holds twelve documents
    // when the answer merely stopped at the first page.
    //
    // A lower bound of zero is not a number: "0+" says only "we know nothing", and it was read as
    // "this tab is empty" right next to a tab that answered with rows of exactly that type.  A tab
    // with no counted rows therefore falls back to its bare name, the same blank a tab with no
    // counts at all uses.
    inline std::wstring TypeFilterTabLabelMore(std::uint32_t filterIndex, std::size_t count)
    {
        if (count == 0u) {
            return TypeFilterTabName(filterIndex);
        }
        return std::wstring{ TypeFilterName(filterIndex) } + L" ("
            + std::to_wstring(count) + L"+)";
    }

}
