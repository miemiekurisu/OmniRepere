#include "pch.h"
#include "insights/Insights.h"
#include "insights/KindGlyph.h"
#include "insights/SearchMatchHighlight.h"
#include "platform/NetworkPath.h"

#include <algorithm>
#include <cmath>
#include <ctime>

namespace omni::insights
{
    namespace
    {
        wchar_t const* const Dash = L"—";

        bool IsSeparator(wchar_t value)
        {
            return value == L'\\' || value == L'/';
        }

        std::wstring FileExtension(std::wstring const& name)
        {
            const std::size_t dot = name.find_last_of(L'.');
            if (dot == std::wstring::npos || dot == 0 || dot + 1 >= name.size()) {
                return std::wstring{};
            }
            // A name without any separator yields npos here, and npos is greater than
            // every real index: comparing blindly made the common case ("report.md")
            // look like a dotted directory segment and dropped the extension row.
            const std::size_t separator = name.find_last_of(L"\\/");
            if (separator != std::wstring::npos && separator > dot) {
                return std::wstring{};
            }
            std::wstring extension = name.substr(dot + 1);
            if (extension.size() > 16) {
                return std::wstring{};
            }
            std::transform(extension.begin(), extension.end(), extension.begin(),
                [](wchar_t value) { return (value >= L'A' && value <= L'Z')
                    ? static_cast<wchar_t>(value + 32) : value; });
            return extension;
        }

        // RC doc preview PR-1: the document families the backend actually parses
        // (ps-engine content.rs plaintext list plus the office/pdf/epub adapters).  A
        // body excerpt is named after the container it came from, so the inspector can
        // say "PDF 正文" where the backend only sent the generic evidence kind.  An
        // unknown extension returns nullptr: a plain file is never dressed up as a
        // document.
        // Legacy binary Office (.doc/.ppt/.xls) is OLE2, not an OOXML zip.  The daemon
        // has no OLE2 text adapter, so those files fall through to the lossy plaintext
        // lane; the inspector must never ask for them as document bodies.  Only the
        // OOXML families below are actually parsed (ps-engine office.rs OFFICE_FORMATS).
        wchar_t const* DocumentBodyLabel(std::wstring const& path)
        {
            std::wstring const extension = FileExtension(path);
            if (extension == L"pdf") {
                return L"PDF 正文";
            }
            if (extension == L"docx") {
                return L"Word 文档正文";
            }
            if (extension == L"pptx") {
                return L"演示文稿文本";
            }
            if (extension == L"xlsx") {
                return L"电子表格内容";
            }
            if (extension == L"epub") {
                return L"电子书正文";
            }
            if (extension == L"htm" || extension == L"html") {
                return L"网页正文";
            }
            if (extension == L"txt" || extension == L"md" || extension == L"log" || extension == L"srt") {
                return L"正文";
            }
            return nullptr;
        }

        wchar_t const* KindLabel(std::wstring const& kind, std::wstring const& path)
        {
            if (IsDirectoryHit(kind, path)) return L"文件夹";
            if (kind == L"file") return L"文件";
            if (kind == L"document") return L"文档";
            if (kind == L"image" || kind == L"photo") return L"图片";
            if (kind == L"video") return L"视频";
            if (kind == L"audio") return L"音频";
            if (kind == L"note") return L"笔记";
            if (kind == L"bookmark") return L"网址";
            if (kind == L"collection") return L"集合";
            if (kind == L"schedule") return L"日程";
            return L"项目";
        }

        bool IsImageKind(std::wstring const& kind)
        {
            return kind == L"image" || kind == L"photo";
        }

        // Whether a hit is to be shown as a picture.  The business kind only says a hit landed in the
        // photo plane; the extension says what the file is, which is the question the preview asks.
        // One table with the row glyph and the inspector type name, so the list can never advertise a
        // picture the column then refuses to render.
        bool PresentsAsImage(std::wstring const& kind, std::wstring const& path)
        {
            return IsImageKind(kind) || HasImageExtension(path);
        }

        bool IsMediaKind(std::wstring const& kind)
        {
            return kind == L"video" || kind == L"audio";
        }

        std::wstring DecimalString(std::uint64_t value)
        {
            return std::to_wstring(value);
        }

        void AppendLimited(std::wstring& target, std::wstring const& addition, std::size_t limit)
        {
            if (target.size() >= limit) {
                return;
            }
            target += addition.substr(0, limit - target.size());
        }


        bool EqualsInsensitive(std::wstring const& left, std::wstring const& right)
        {
            if (left.size() != right.size()) {
                return false;
            }
            for (std::size_t index = 0; index < left.size(); ++index) {
                wchar_t a = left[index];
                wchar_t b = right[index];
                if (a >= L'A' && a <= L'Z') {
                    a = static_cast<wchar_t>(a + 32);
                }
                if (b >= L'A' && b <= L'Z') {
                    b = static_cast<wchar_t>(b + 32);
                }
                if (a != b) {
                    return false;
                }
            }
            return true;
        }

        bool StartsWithInsensitive(std::wstring const& path, std::wstring const& prefix)
        {
            if (path.size() < prefix.size()) {
                return false;
            }
            return EqualsInsensitive(path.substr(0, prefix.size()), prefix);
        }

        std::wstring TrimTrailingSeparators(std::wstring value)
        {
            while (!value.empty() && IsSeparator(value.back())) {
                value.pop_back();
            }
            return value;
        }

        bool IsAsciiLetter(wchar_t value)
        {
            return (value >= L'A' && value <= L'Z') || (value >= L'a' && value <= L'z');
        }

        // End of a "\\server\share" form measured from the first character after the leading
        // separators.  A share that never ends resolves to the end of the string, which keeps the
        // helper total: a truncated UNC path is still presentation input, not an error.
        std::size_t UncRootLength(std::wstring const& path, std::size_t begin)
        {
            std::size_t index = begin;
            while (index < path.size() && !IsSeparator(path[index])) {
                ++index;
            }
            if (index >= path.size()) {
                return path.size();
            }
            ++index;
            while (index < path.size() && !IsSeparator(path[index])) {
                ++index;
            }
            return index;
        }

        // Length of the prefix that names a filesystem root: "C:\", "/", "\\server\share" and the
        // device-namespace forms "\\?\C:" and "\\?\UNC\server\share".  Zero means the path is
        // relative, so every separator it carries belongs to a directory name.  Everything after
        // this prefix is what the folder/file rules have to reason about, which is why the root is
        // computed once instead of being re-guessed by each caller.
        bool IsUncToken(std::wstring const& path, std::size_t index);

        std::size_t RootPrefixLength(std::wstring const& path)
        {
            const std::size_t length = path.size();
            if (length == 0u) {
                return 0u;
            }
            if (!IsSeparator(path[0])) {
                if (length >= 2u && path[1] == L':' && IsAsciiLetter(path[0])) {
                    return (length >= 3u && IsSeparator(path[2])) ? 3u : 2u;
                }
                return 0u;
            }
            std::size_t leading = 0u;
            while (leading < length && IsSeparator(path[leading])) {
                ++leading;
            }
            if (leading >= length) {
                return length;
            }
            if (leading == 1u) {
                return 1u;
            }
            if (length > leading + 1u && (path[leading] == L'?' || path[leading] == L'.')
                && IsSeparator(path[leading + 1u])) {
                const std::size_t body = leading + 2u;
                if (body + 1u < length && path[body + 1u] == L':') {
                    return body + 2u;
                }
                if (body + 3u < length && IsUncToken(path, body)
                    && IsSeparator(path[body + 3u])) {
                    return UncRootLength(path, body + 4u);
                }
            }
            return UncRootLength(path, leading);
        }

        // "UNC" in any case, at a position already proven to hold three characters.
        bool IsUncToken(std::wstring const& path, std::size_t index)
        {
            const wchar_t first = path[index];
            const wchar_t second = path[index + 1u];
            const wchar_t third = path[index + 2u];
            return (first == L'U' || first == L'u') && (second == L'N' || second == L'n')
                && (third == L'C' || third == L'c');
        }

        // The name a row shows for a path: the last component with no trailing separator.  A drive
        // root has no component of its own, so it keeps its own text ("C:"); a path made of
        // separators alone ("\\", "\\\\") names nothing and reports empty.
        std::wstring LeafName(std::wstring const& path)
        {
            const std::wstring trimmed = TrimTrailingSeparators(path);
            if (trimmed.empty()) {
                return std::wstring{};
            }
            const std::size_t separator = trimmed.find_last_of(L"\\/");
            return separator == std::wstring::npos ? trimmed : trimmed.substr(separator + 1u);
        }
    }

    std::wstring Clamp(std::wstring const& text, std::size_t limit)
    {
        if (text.size() <= limit) {
            return text;
        }
        if (limit == 0u) {
            return std::wstring{};
        }
        // The ellipsis is part of the budget: callers declare a hard cap, so the rendered value
        // must never come back one character longer than it.
        std::size_t cut = limit - 1u;
        if (cut > 0 && text[cut - 1] >= 0xD800 && text[cut - 1] <= 0xDBFF) {
            --cut;
        }
        std::wstring trimmed = text.substr(0, cut);
        trimmed += L"…";
        return trimmed;
    }

    std::wstring ParentDirectory(std::wstring const& path)
    {
        const std::wstring trimmed = TrimTrailingSeparators(path);
        if (trimmed.empty()) {
            return std::wstring{};
        }
        const std::size_t root = RootPrefixLength(trimmed);
        if (root >= trimmed.size()) {
            return std::wstring{};
        }
        const std::size_t separator = trimmed.find_last_of(L"\\/");
        if (separator == std::wstring::npos) {
            return std::wstring{};
        }
        std::wstring parent;
        if (separator < root) {
            // The only separator is the root's own: the parent is the root, and it keeps the
            // separator, because "C:" and "\\?\C:" name a volume rather than a directory.
            parent = trimmed.substr(0, root);
        }
        else {
            parent = TrimTrailingSeparators(trimmed.substr(0, separator));
        }
        if (!parent.empty() && parent.back() == L':') {
            parent.push_back(L'\\');
        }
        return parent;
    }

    bool IsDirectoryHit(std::wstring const& kind, std::wstring const& path)
    {
        return kind == L"folder" || (!path.empty() && IsSeparator(path.back()));
    }

    ResultPathPresentation PresentResultPath(std::wstring const& kind, std::wstring const& name,
        std::wstring const& path)
    {
        ResultPathPresentation presentation;
        presentation.directory = IsDirectoryHit(kind, path);
        presentation.parent = ParentDirectory(path);
        const std::wstring leaf = LeafName(path);
        presentation.title = presentation.directory || name.empty() ? leaf : name;
        if (presentation.title.empty()) {
            presentation.title = name;
        }
        return presentation;
    }

    std::wstring FormatSeconds(std::uint32_t seconds)
    {
        const std::uint32_t hours = seconds / 3600u;
        const std::uint32_t minutes = (seconds % 3600u) / 60u;
        const std::uint32_t rest = seconds % 60u;
        auto Pair = [](std::uint32_t value) {
            std::wstring text = std::to_wstring(value);
            return text.size() < 2u ? std::wstring{ L"0" } + text : text;
        };
        if (hours == 0u) {
            return Pair(minutes) + L":" + Pair(rest);
        }
        return std::to_wstring(hours) + L":" + Pair(minutes) + L":" + Pair(rest);
    }

    std::vector<BreadcrumbSegment> Breadcrumb(std::wstring const& path)
    {
        std::vector<BreadcrumbSegment> segments;
        if (path.empty()) {
            return segments;
        }

        struct Component
        {
            std::wstring label;
            std::wstring path;
        };
        std::vector<Component> components;
        // A component list is derived at most from a bounded path length; the daemon
        // caps stored paths well below this, so the loop can never spin unboundedly.
        std::size_t index = 0;
        std::size_t consumed = 0;
        const std::size_t uncOffset = path.starts_with(L"\\\\") ? 2u : 0u;
        while (index < path.size() && consumed < 4096u) {
            std::size_t start = index;
            if (index == 0 && path.size() > 1 && path[1] == L':') {
                index = std::min<std::size_t>(2, path.size());
            }
            while (index < path.size() && !IsSeparator(path[index])) {
                ++index;
            }
            if (index > start) {
                std::wstring const label = path.substr(start, index - start);
                std::wstring built = path.substr(0, index);
                if (uncOffset == 2u && components.empty() && index >= 2u) {
                    // "\\server" alone is not addressable; merge server and share into
                    // one root segment so every rendered path stays openable.
                    std::size_t const next = path.find_first_of(L"\\/", index + 1u);
                    if (next != std::wstring::npos) {
                        built = path.substr(0, next);
                        index = next;
                    }
                }
                components.push_back(Component{ label, TrimTrailingSeparators(built) });
                ++consumed;
            }
            while (index < path.size() && IsSeparator(path[index])) {
                ++index;
            }
        }

        // The file itself is not a location; the Inspector shows it as the headline.
        if (components.size() > 1u) {
            components.pop_back();
        }
        else if (components.size() == 1u && !path.ends_with(L"\\") && !path.ends_with(L"/")) {
            const bool driveOnly = components[0].label.size() == 2u && components[0].label[1] == L':';
            if (!driveOnly) {
                components.clear();
            }
        }

        if (components.size() > MaxBreadcrumbSegments) {
            std::vector<Component> shortened;
            shortened.push_back(components.front());
            shortened.push_back(Component{ L"…", std::wstring{} });
            const std::size_t tail = MaxBreadcrumbSegments - 2u;
            for (std::size_t skip = components.size() - tail; skip < components.size(); ++skip) {
                shortened.push_back(components[skip]);
            }
            components.swap(shortened);
        }

        segments.reserve(components.size());
        for (auto const& component : components) {
            segments.push_back(BreadcrumbSegment{ Clamp(component.label, 256u), component.path });
        }
        return segments;
    }

    std::wstring EvidenceSourceLabel(omni::ipc::SearchResult const& hit)
    {
        // Only a body hit is re-typed.  A name/path/extension/OCR hit keeps its own label:
        // calling it "PDF 正文" would claim the excerpt came from the page body when it did
        // not.  An empty label counts as a body hit only when a snippet exists, so a silent
        // hit never invents a provenance it does not have.
        const bool bodyKind = hit.evidenceLabel == L"正文"
            || (hit.evidenceLabel.empty() && !hit.evidenceSnippet.empty());
        if (!bodyKind) {
            return hit.evidenceLabel;
        }
        wchar_t const* const typed = DocumentBodyLabel(hit.path);
        return typed != nullptr ? std::wstring{ typed } : hit.evidenceLabel;
    }

    std::vector<MatchEntry> BuildMatches(omni::ipc::SearchResult const& hit)
    {
        std::vector<MatchEntry> entries;
        if (!hit.evidenceSnippet.empty()) {
            MatchEntry entry;
            entry.source = EvidenceSourceLabel(hit);
            if (entry.source.empty()) {
                entry.source = L"内容";
            }
            if (hit.page.has_value()) {
                entry.locator = L"第 " + std::to_wstring(*hit.page) + L" 页";
            }
            else if (hit.slide.has_value()) {
                entry.locator = L"第 " + std::to_wstring(*hit.slide) + L" 张幻灯片";
            }
            else if (hit.bestTimestampSeconds.has_value()) {
                entry.locator = FormatSeconds(*hit.bestTimestampSeconds);
            }
            entry.snippet = Clamp(hit.evidenceSnippet, MaxSnippetChars);
            entries.push_back(std::move(entry));
        }

        std::size_t scenes = 0;
        for (auto const& scene : hit.scenes) {
            if (entries.size() >= MaxMatchEntries || scenes >= MaxScenesRendered) {
                break;
            }
            ++scenes;
            if (scene.text.empty()) {
                continue;
            }
            MatchEntry entry;
            entry.source = scene.label.empty() ? std::wstring{ L"片段" } : Clamp(scene.label, 64u);
            entry.locator = FormatSeconds(scene.startSeconds);
            entry.snippet = Clamp(scene.text, MaxSnippetChars);
            entries.push_back(std::move(entry));
        }

        if (hit.extraMatches > 0u && entries.size() < MaxMatchEntries) {
            MatchEntry entry;
            entry.source = L"更多";
            entry.locator = std::to_wstring(hit.extraMatches);
            entry.snippet = L"另有 " + std::to_wstring(hit.extraMatches) + L" 处匹配";
            entries.push_back(std::move(entry));
        }

        if (entries.empty()) {
            MatchEntry entry;
            std::wstring const label = EvidenceSourceLabel(hit);
            entry.snippet = label.empty()
                ? std::wstring{ L"这个结果没有可展示的正文命中。" }
                : label + L"命中，没有保存正文片段。";
            entries.push_back(std::move(entry));
        }
        return entries;
    }

    std::vector<InfoRow> BuildInfo(omni::ipc::SearchResult const& hit)
    {
        std::vector<InfoRow> rows;
        auto Push = [&rows](wchar_t const* label, std::wstring value,
            FilterAction action, std::wstring actionValue) {
            if (value.empty() || rows.size() >= MaxInfoRows) {
                return;
            }
            rows.push_back(InfoRow{ label, Clamp(value, 512u), action, std::move(actionValue) });
        };

        const bool directory = IsDirectoryHit(hit.kind, hit.path);
        // A folder offers no kind filter yet: the wire's filter set has no directory family, and
        // offering a value the daemon rejects would turn "filter by this" into a failed query.
        Push(L"类型", KindLabel(hit.kind, hit.path),
            directory ? FilterAction::None : FilterAction::Kind, hit.kind);
        std::wstring const parent = ParentDirectory(hit.path);
        if (!parent.empty()) {
            //  The facet value is what the user reads; the action value stays the physical
            //  parent so filtering and opening keep talking to the engine in its own spelling.
            Push(L"位置", Clamp(omni::platform::network::DisplayPathForUnc(parent), 512u),
                FilterAction::Folder, parent);
        }
        // A folder's dots belong to its name ("v1.0"), never to a file extension.
        std::wstring const extension = directory
            ? std::wstring{} : FileExtension(hit.name.empty() ? hit.path : hit.name);
        if (!extension.empty()) {
            Push(L"扩展名", extension, FilterAction::Extension, extension);
        }
        // A folder's byte count is the sum of its children, which the index never stores for a
        // directory hit; the row would either show a dash or a misleading total, so it is omitted
        // and the inspector keeps the same rule the detail panel already applies.
        if (!directory) {
            Push(L"大小", FormatByteSize(hit.indexedSize), FilterAction::None, std::wstring{});
        }
        // Doc 59.3: the modification-time row is the entry point for the same-day
        // filter, so it carries the raw epoch milliseconds as its action payload.
        Push(L"修改时间", FormatEpochMs(hit.indexedMtimeMs),
            FilterAction::SameDay,
            hit.indexedMtimeMs.has_value() ? DecimalString(*hit.indexedMtimeMs) : std::wstring{});
        if (hit.duplicates > 0u) {
            Push(L"相同内容", L"另有 " + std::to_wstring(hit.duplicates) + L" 份",
                FilterAction::None, std::wstring{});
        }
        if (hit.indexedSize.has_value() || hit.indexedMtimeMs.has_value()) {
            Push(L"元数据来源", L"索引记录", FilterAction::None, std::wstring{});
        }
        return rows;
    }

    std::vector<InfoRow> BuildPersonalRows(bool favorite, std::vector<std::wstring> const& tags,
        bool hasNote)
    {
        std::vector<InfoRow> rows;
        if (favorite && rows.size() < MaxInfoRows) {
            rows.push_back(InfoRow{ L"收藏", L"已收藏", FilterAction::None, std::wstring{} });
        }
        std::wstring joined;
        for (auto const& tag : tags) {
            if (rows.size() >= MaxInfoRows || joined.size() >= 256u) {
                break;
            }
            if (!joined.empty()) {
                joined += L"、";
            }
            AppendLimited(joined, Clamp(tag, 64u), 256u);
        }
        if (!joined.empty()) {
            rows.push_back(InfoRow{ L"标签", std::move(joined), FilterAction::None, std::wstring{} });
        }
        if (hasNote && rows.size() < MaxInfoRows) {
            rows.push_back(InfoRow{ L"笔记", L"已有笔记", FilterAction::None, std::wstring{} });
        }
        return rows;
    }

    bool NoteFitsEditor(std::wstring const& body)
    {
        return body.size() <= MaxNoteEditorChars;
    }

    bool NoteDraftIsBlank(std::wstring const& draft)
    {
        for (wchar_t const character : draft) {
            if (character > L' ') {
                return false;
            }
        }
        return true;
    }

    wchar_t const* FavoriteActionLabel(bool favorite)
    {
        return favorite ? L"取消固定" : L"固定这个结果";
    }

    std::wstring NoteTitleFor(std::wstring const& storedTitle, std::wstring const& name,
        std::wstring const& path)
    {
        if (!storedTitle.empty()) {
            return storedTitle;
        }
        if (!name.empty()) {
            return name;
        }
        std::size_t end = path.size();
        while (end > 0 && (path[end - 1] == L'\\' || path[end - 1] == L'/')) {
            --end;
        }
        if (end == 0) {
            return {};
        }
        // Only the part before the trimmed tail counts, so a path that is nothing but
        // separators yields an empty title rather than a stray separator.
        const std::size_t separator = path.find_last_of(L"\\/", end - 1);
        if (separator == std::wstring::npos) {
            return path.substr(0, end);
        }
        return path.substr(separator + 1, end - separator - 1);
    }

    std::vector<RelatedSection> BuildRelated(
        omni::ipc::SearchResult const& origin,
        std::vector<omni::ipc::SearchResult> const& duplicates,
        std::vector<omni::ipc::SearchResult> const& similar,
        std::vector<omni::ipc::SearchResult> const& timeNeighbors,
        std::vector<std::wstring> const& tags,
        bool favorite,
        bool hasNote,
        std::wstring const& unavailableReason)
    {
        std::vector<RelatedSection> sections;
        std::vector<std::uint64_t> seen{ origin.objectId };

        auto Fill = [&](wchar_t const* title, std::vector<omni::ipc::SearchResult> const& source,
            std::wstring const& emptyReason, bool withDistance) {
            if (sections.size() >= MaxRelatedSections) {
                return;
            }
            RelatedSection section;
            section.title = title;
            for (auto const& hit : source) {
                if (section.items.size() >= MaxRelatedItems) {
                    break;
                }
                if (std::find(seen.begin(), seen.end(), hit.objectId) != seen.end()) {
                    continue;
                }
                if (hit.path.empty()) {
                    continue;
                }
                seen.push_back(hit.objectId);
                RelatedItem item;
                item.objectId = hit.objectId;
                item.name = Clamp(hit.name.empty() ? hit.path : hit.name, 256u);
                item.path = hit.path;
                if (withDistance) {
                    // Doc 63 forbids mixing similarity notions into one percentage, so the
                    // number is rendered as the distance it actually is.
                    long double const distance = static_cast<long double>(hit.score);
                    if (std::isfinite(distance) && distance >= 0.0L && distance <= 64.0L) {
                        item.detail = L"距离 " + std::to_wstring(
                            static_cast<std::uint32_t>(distance < 0.5L ? 0.0L : distance + 0.5L));
                    }
                }
                section.items.push_back(std::move(item));
            }
            if (section.items.empty()) {
                section.emptyReason = emptyReason.empty() ? unavailableReason : emptyReason;
                if (!withDistance && !tags.empty() && section.emptyReason.empty()) {
                    return;
                }
                if (section.emptyReason.empty()) {
                    return;
                }
            }
            sections.push_back(std::move(section));
        };

        std::wstring duplicatesReason = unavailableReason;
        if (duplicatesReason.empty() && origin.duplicates > 0u) {
            duplicatesReason = L"后端尚未返回这份内容的其他副本。";
        }
        else if (duplicatesReason.empty()) {
            duplicatesReason = L"没有其他副本。";
        }
        Fill(L"相同内容", duplicates, duplicatesReason, false);
        Fill(L"相似内容", similar,
            unavailableReason.empty() ? std::wstring{ L"没有找到相似内容。" } : unavailableReason,
            true);
        Fill(L"同时间附近", timeNeighbors,
            unavailableReason.empty() ? std::wstring{ L"附近时间没有其它已索引文件。" } : unavailableReason,
            false);

        if (sections.size() < MaxRelatedSections && (favorite || hasNote || !tags.empty())) {
            RelatedSection section;
            section.title = L"标记";
            std::wstring detail;
            if (favorite) {
                detail += L"已收藏";
            }
            for (auto const& tag : tags) {
                if (detail.size() > 128u) {
                    break;
                }
                if (!detail.empty()) {
                    detail += L" · ";
                }
                AppendLimited(detail, Clamp(tag, 64u), 160u);
            }
            if (hasNote) {
                if (!detail.empty()) {
                    detail += L" · ";
                }
                detail += L"有笔记";
            }
            section.items.push_back(RelatedItem{ origin.objectId, Clamp(origin.name, 256u),
                origin.path, std::move(detail) });
            sections.push_back(std::move(section));
        }
        return sections;
    }

    QuickLookContent BuildQuickLook(
        omni::ipc::SearchResult const& hit,
        std::wstring cachedPreviewPath,
        bool cachedPreviewExists)
    {
        constexpr std::size_t BodyLimit = 4000u;
        QuickLookContent content;
        content.headline = Clamp(hit.name.empty() ? hit.path : hit.name, 512u);
        content.playable = IsMediaKind(hit.kind);

        const bool picture = PresentsAsImage(hit.kind, hit.path);
        const bool video = HasVideoExtension(hit.path);
        if ((picture || video) && cachedPreviewExists) {
            content.imagePath = std::move(cachedPreviewPath);
            content.footnote = video ? L"视频首帧" : L"缓存预览图";
        }

        if (!hit.scenes.empty()) {
            std::size_t rendered = 0;
            for (auto const& scene : hit.scenes) {
                if (rendered >= MaxScenesRendered) {
                    break;
                }
                ++rendered;
                if (scene.text.empty()) {
                    continue;
                }
                AppendLimited(content.body, FormatSeconds(scene.startSeconds) + L"  ", BodyLimit);
                AppendLimited(content.body, Clamp(scene.text, 200u) + L"\n", BodyLimit);
            }
            if (hit.bestTimestampSeconds.has_value()) {
                content.footnote = L"命中位置 " + FormatSeconds(*hit.bestTimestampSeconds);
            }
        }
        if (content.body.empty() && !hit.evidenceSnippet.empty()) {
            // RC doc preview PR-1: the excerpt is introduced by the same label the result row
            // shows, so the list and the inspector never disagree about where the text came
            // from.  The prefix and the quotes spend part of the snippet budget instead of
            // growing the body past MaxSnippetChars.
            std::wstring const label = EvidenceSourceLabel(hit);
            if (label.empty()) {
                AppendLimited(content.body, Clamp(hit.evidenceSnippet, MaxSnippetChars), BodyLimit);
            }
            else {
                const std::size_t overhead = label.size() + 3u;
                const std::size_t budget = MaxSnippetChars > overhead
                    ? MaxSnippetChars - overhead : 0u;
                AppendLimited(content.body, label + L"：“", BodyLimit);
                AppendLimited(content.body, Clamp(hit.evidenceSnippet, budget), BodyLimit);
                AppendLimited(content.body, L"”", BodyLimit);
            }
        }
        if (content.body.empty() && content.imagePath.empty()) {
            content.body = picture
                ? std::wstring{ L"这张图片还没有可用的缓存预览。" }
                : video
                    ? std::wstring{ L"这个视频还没有可用的首帧预览。" }
                    : DocumentBodyLabel(hit.path) != nullptr
                        ? std::wstring{ L"这个文档还没有可显示的正文片段。" }
                        : std::wstring{ L"这个项目没有可显示的预览内容。" };
        }
        if (content.footnote.empty()) {
            std::wstring const parent = ParentDirectory(hit.path);
            if (!parent.empty()) {
                content.footnote = Clamp(
                    omni::platform::network::DisplayPathForUnc(parent), 256u);
            }
        }
        return content;
    }

    bool KindWantsPreviewImage(std::wstring const& kind, std::wstring const& path)
    {
        // Videos only ever ask for the cached first-frame cover; the worker
        // never decodes a video source in-process.
        return PresentsAsImage(kind, path) || HasVideoExtension(path);
    }

    bool KindWantsDocumentPreview(std::wstring const& kind, std::wstring const& path)
    {
        // A directory can be named anything, including "notes.txt", and the daemon has no text
        // store row for it.  The extension table is the same one the Quick Look body uses, so the
        // two can never disagree about which families are actually parsed by the backend.
        return !IsDirectoryHit(kind, path) && DocumentBodyLabel(path) != nullptr;
    }

    std::wstring FormatDocumentPreview(omni::ipc::DocumentPreviewContent const& content)
    {
        using omni::ipc::DocumentPreviewLocatorKind;
        using omni::ipc::DocumentPreviewStatus;
        switch (content.status) {
        case DocumentPreviewStatus::NotIndexed:
            return L"该文件不在当前索引中。";
        case DocumentPreviewStatus::Stale:
            return L"文件已变化，索引内容已过期；请稍后重试或重新索引。";
        case DocumentPreviewStatus::NoText:
            return L"该格式没有可提取的正文。";
        case DocumentPreviewStatus::ExtractSkipped:
            // Never blame the file: the index skipped or failed extraction.
            return L"该文件因索引限制或解析失败未能提取正文；可用原程序打开。";
        case DocumentPreviewStatus::Unsupported:
            return L"暂不支持该预览模式。";
        case DocumentPreviewStatus::Ok:
            break;
        default:
            // A newer peer's status this build does not know is not a body; it degrades to the
            // same sentence as an unsupported mode instead of rendering an empty column.
            return L"暂不支持该预览模式。";
        }
        std::wstring body;
        bool wrote = false;
        // PR-2 fallback honesty: the RC daemon can only read a bounded body prefix, which is
        // not proven to contain the matched passage.  Say so instead of presenting the first
        // page of the file as the hit context.
        if (content.source.has_value()
            && *content.source == omni::ipc::DocumentPreviewSource::BodyPrefix) {
            body = L"正文开头（未定位命中片段）";
            wrote = true;
        }
        for (omni::ipc::DocumentPreviewSegment const& segment : content.segments) {
            if (segment.text.empty()) {
                continue;
            }
            if (wrote) {
                body += L"\n\n";
            }
            // Only a locator the engine proved is rendered.  A page or slide number invented from
            // the row order would be worse than no position at all, which is why None is silence.
            switch (segment.locator.kind) {
            case DocumentPreviewLocatorKind::Page:
                body += L"第 " + std::to_wstring(segment.locator.page) + L" 页 · ";
                break;
            case DocumentPreviewLocatorKind::Slide:
                body += L"第 " + std::to_wstring(segment.locator.slide) + L" 张幻灯片 · ";
                break;
            case DocumentPreviewLocatorKind::Section:
                if (!segment.locator.section.empty()) {
                    body += Clamp(segment.locator.section, 128u) + L" · ";
                }
                break;
            case DocumentPreviewLocatorKind::None:
                break;
            default:
                break;
            }
            body += segment.text;
            wrote = true;
        }
        if (!wrote) {
            return L"该文档没有可显示的正文片段。";
        }
        // The wire budget bounds the text the daemon sent; the prefixes and the trailer are ours,
        // so the rendered value is clamped again rather than trusting the sum of the parts.  The
        // trailer is reserved out of the budget before the body is cut: a long body truncates in
        // the middle and still says how much more the daemon held, instead of the count vanishing
        // with the tail of the text.
        std::wstring trailer;
        if (content.moreSegments > 0) {
            trailer = L"\n另有 " + std::to_wstring(content.moreSegments) + L" 处相关片段";
        }
        const std::size_t budget = omni::ipc::MaxDocumentPreviewChars + 256u;
        const std::size_t bodyBudget = budget > trailer.size() ? budget - trailer.size() : 0u;
        if (body.size() > bodyBudget) {
            body = Clamp(body, bodyBudget);
        }
        return body + trailer;
    }

    DocumentPreviewView BuildDocumentPreviewView(omni::ipc::DocumentPreviewContent const& content)
    {
        using omni::ipc::DocumentPreviewLocatorKind;
        using omni::ipc::DocumentPreviewStatus;
        DocumentPreviewView view;
        // Every status that carries no text is a lone sentence, exactly the wording
        // FormatDocumentPreview uses, so the two renderings can never disagree about a state.
        switch (content.status) {
        case DocumentPreviewStatus::NotIndexed:
            view.status = L"该文件不在当前索引中。";
            return view;
        case DocumentPreviewStatus::Stale:
            view.status = L"文件已变化，索引内容已过期；请稍后重试或重新索引。";
            return view;
        case DocumentPreviewStatus::NoText:
            view.status = L"该格式没有可提取的正文。";
            return view;
        case DocumentPreviewStatus::ExtractSkipped:
            // Identical wording to FormatDocumentPreview so the two renderings
            // can never disagree about this state.
            view.status = L"该文件因索引限制或解析失败未能提取正文；可用原程序打开。";
            return view;
        case DocumentPreviewStatus::Unsupported:
            view.status = L"暂不支持该预览模式。";
            return view;
        case DocumentPreviewStatus::Ok:
            break;
        default:
            view.status = L"暂不支持该预览模式。";
            return view;
        }
        bool const bodyPrefix = content.source.has_value()
            && *content.source == omni::ipc::DocumentPreviewSource::BodyPrefix;
        view.bodyPrefix = bodyPrefix;
        if (bodyPrefix) {
            view.notice = L"正文开头（未定位命中片段）";
        }
        if (content.moreSegments > 0u) {
            view.footer = L"另有 " + std::to_wstring(content.moreSegments) + L" 处相关片段";
        }
        // The daemon bounds its text by the wire budget; the labels and the footer are chrome this
        // side adds, so they are paid for out of the same cap.  The public formatter reserves the
        // trailer out of the budget; this view does the same before a single excerpt is admitted.
        const std::size_t budget = omni::ipc::MaxDocumentPreviewChars + 256u;
        std::size_t remaining = budget > view.footer.size() ? budget - view.footer.size() : 0u;
        for (omni::ipc::DocumentPreviewSegment const& segment : content.segments) {
            if (view.pieces.size() >= MaxPreviewPieces || remaining == 0u) {
                break;
            }
            if (segment.text.empty()) {
                continue;
            }
            DocumentPreviewPiece piece;
            // Only a locator the engine proved is rendered; None stays silent, so a row order can
            // never manufacture a page number.
            switch (segment.locator.kind) {
            case DocumentPreviewLocatorKind::Page:
                piece.label = L"第 " + std::to_wstring(segment.locator.page) + L" 页";
                break;
            case DocumentPreviewLocatorKind::Slide:
                piece.label = L"第 " + std::to_wstring(segment.locator.slide) + L" 张幻灯片";
                break;
            case DocumentPreviewLocatorKind::Section:
                if (!segment.locator.section.empty()) {
                    piece.label = Clamp(segment.locator.section, 128u);
                }
                break;
            case DocumentPreviewLocatorKind::None:
                break;
            default:
                break;
            }
            const std::size_t labelCost = piece.label.empty() ? 0u : piece.label.size() + 2u;
            // A label that would leave no room for its excerpt ends the body: a heading with
            // nothing under it is worse than stopping at the previous piece.
            if (labelCost >= remaining) {
                break;
            }
            piece.text = Clamp(segment.text, remaining - labelCost);
            remaining -= labelCost + piece.text.size();
            view.pieces.push_back(std::move(piece));
        }
        if (view.pieces.empty()) {
            if (view.notice.empty()) {
                // Ok with nothing to show is a sentence, not an empty column, and the trailer is
                // dropped with the body it would have annotated.
                view.footer.clear();
                view.status = L"该文档没有可显示的正文片段。";
            }
        }
        return view;
    }

    void LocateDocumentPreviewMatch(DocumentPreviewView& view, std::wstring_view query)
    {
        // Only the unverified opening needs this: a Segment answer already names a passage the
        // engine proved, and cropping it would throw away the locator context the daemon sent.
        if (!view.bodyPrefix || view.pieces.empty() || query.empty()) {
            return;
        }
        bool matched = false;
        for (DocumentPreviewPiece& piece : view.pieces) {
            if (piece.text.empty()) {
                continue;
            }
            MatchCropResult crop = CropToFirstMatch(piece.text, query, true);
            if (!crop.matched) {
                continue;
            }
            piece.text = std::move(crop.text);
            matched = true;
        }
        if (matched) {
            // The daemon still did not prove where the hit is, so the caption must not claim it
            // did.  It only reports what this side can see: the hit word is now on screen.
            view.notice = L"正文片段（命中词已标出，位置未验证）";
        }
    }

    std::int64_t NeighborWindowMs(std::uint32_t scopeIndex)
    {
        switch (scopeIndex) {
        case 1u: return 3600LL * 1000LL;
        case 2u: return 24LL * 3600LL * 1000LL;
        case 3u: return 7LL * 24LL * 3600LL * 1000LL;
        default: return 0LL;
        }
    }

    wchar_t const* NeighborScopeLabel(std::uint32_t scopeIndex)
    {
        switch (scopeIndex) {
        case 1u: return L"±1 小时";
        case 2u: return L"当天";
        case 3u: return L"本周";
        default: return L"关闭";
        }
    }

    bool IsBlankQuery(std::wstring_view const query)
    {
        // White_Space, expressed over UTF-16 units.  Every member of the set lives in
        // the BMP, so a surrogate pair can never be mistaken for a space and always
        // reports as "not blank", which is what a user typing an emoji expects.
        for (wchar_t const unit : query) {
            const unsigned code = static_cast<unsigned>(unit);
            const bool space = (code >= 0x0009u && code <= 0x000Du)
                || code == 0x0020u || code == 0x0085u || code == 0x00A0u || code == 0x1680u
                || (code >= 0x2000u && code <= 0x200Au)
                || code == 0x2028u || code == 0x2029u || code == 0x202Fu || code == 0x205Fu
                || code == 0x3000u;
            if (!space) {
                return false;
            }
        }
        return true;
    }

    std::optional<std::size_t> Utf8Length(std::wstring_view const query)
    {
        // Length only: no allocation, so the gate is safe on every keystroke.  The
        // count cannot overflow because the input itself occupies at least one
        // UTF-16 unit per byte it can produce.
        std::size_t bytes = 0;
        for (std::size_t index = 0; index < query.size(); ++index) {
            const unsigned code = static_cast<unsigned>(query[index]);
            if (code < 0x0080u) {
                bytes += 1u;
            }
            else if (code < 0x0800u) {
                bytes += 2u;
            }
            else if (code >= 0xD800u && code <= 0xDBFFu) {
                if (index + 1u >= query.size()) {
                    return std::nullopt;
                }
                const unsigned trail = static_cast<unsigned>(query[index + 1u]);
                if (trail < 0xDC00u || trail > 0xDFFFu) {
                    return std::nullopt;
                }
                bytes += 4u;
                ++index;
            }
            else if (code >= 0xDC00u && code <= 0xDFFFu) {
                return std::nullopt;
            }
            else {
                bytes += 3u;
            }
        }
        return bytes;
    }

    std::int64_t ResolveRootId(
        std::wstring const& path,
        std::vector<omni::ipc::RootInfo> const& roots)
    {
        if (path.empty()) {
            return 0;
        }
        std::int64_t best = 0;
        std::size_t bestLength = 0;
        const std::size_t limit = std::min<std::size_t>(roots.size(), 64u);
        for (std::size_t index = 0; index < limit; ++index) {
            auto const& root = roots[index];
            if (!root.enabled || root.id <= 0 || root.path.empty()) {
                continue;
            }
            std::wstring const trimmed = TrimTrailingSeparators(root.path);
            if (trimmed.empty() || !StartsWithInsensitive(path, trimmed)) {
                continue;
            }
            if (path.size() > trimmed.size() && !IsSeparator(path[trimmed.size()])) {
                continue;
            }
            if (trimmed.size() > bestLength) {
                bestLength = trimmed.size();
                best = root.id;
            }
        }
        return best;
    }

    std::wstring FormatByteSize(std::optional<std::uint64_t> bytes)
    {
        if (!bytes.has_value()) {
            return std::wstring{ Dash };
        }
        long double value = static_cast<long double>(*bytes);
        wchar_t const* units[] = { L"B", L"KB", L"MB", L"GB", L"TB" };
        std::size_t unit = 0;
        while (value >= 1024.0L && unit + 1u < std::size(units)) {
            value /= 1024.0L;
            ++unit;
        }
        if (unit == 0u) {
            return std::to_wstring(*bytes) + L" B";
        }
        // One decimal, rendered without the C locale dependency of std::format/wsprintf.
        unsigned long long const scaled = static_cast<unsigned long long>(value * 10.0L + 0.5L);
        std::wstring text = std::to_wstring(scaled / 10ull) + L"."
            + std::to_wstring(scaled % 10ull) + L" " + units[unit];
        return text;
    }

    std::wstring FormatEpochMs(std::optional<std::uint64_t> milliseconds)
    {
        if (!milliseconds.has_value()) {
            return std::wstring{};
        }
        // 9999-12-31T23:59:59Z; anything above this is corrupt metadata, not a date.
        constexpr std::uint64_t MaxEpochMs = 253402300799000ull;
        if (*milliseconds > MaxEpochMs) {
            return std::wstring{ L"时间超出范围" };
        }
        auto seconds = static_cast<std::time_t>(*milliseconds / 1000ull);
        std::tm local{};
        if (localtime_s(&local, &seconds) != 0) {
            return std::wstring{ L"时间超出范围" };
        }
        auto Pad = [](int value) {
            std::wstring text = std::to_wstring(static_cast<unsigned int>(value));
            return text.size() < 2u ? std::wstring{ L"0" } + text : text;
        };
        std::wstring year = std::to_wstring(static_cast<unsigned int>(local.tm_year + 1900));
        if (year.size() < 4u) {
            year = std::wstring(4u - year.size(), L'0') + year;
        }
        return year + L"-" + Pad(local.tm_mon + 1) + L"-" + Pad(local.tm_mday)
            + L" " + Pad(local.tm_hour) + L":" + Pad(local.tm_min);
    }

    bool FileBuffer::Add(std::uint64_t objectId)
    {
        if (Contains(objectId) || ids.size() >= MaxBufferItems) {
            return false;
        }
        ids.push_back(objectId);
        return true;
    }

    bool FileBuffer::Remove(std::uint64_t objectId)
    {
        auto const found = std::find(ids.begin(), ids.end(), objectId);
        if (found == ids.end()) {
            return false;
        }
        ids.erase(found);
        return true;
    }

    bool FileBuffer::Toggle(std::uint64_t objectId)
    {
        if (Contains(objectId)) {
            Remove(objectId);
            return false;
        }
        return Add(objectId);
    }

    bool FileBuffer::Contains(std::uint64_t objectId) const
    {
        return std::find(ids.begin(), ids.end(), objectId) != ids.end();
    }

    void FileBuffer::Clear()
    {
        ids.clear();
    }

    std::size_t FileBuffer::Size() const
    {
        return ids.size();
    }

    bool FileBuffer::Full() const
    {
        return ids.size() >= MaxBufferItems;
    }

    std::vector<std::uint64_t> FileBuffer::Snapshot() const
    {
        return ids;
    }
}
