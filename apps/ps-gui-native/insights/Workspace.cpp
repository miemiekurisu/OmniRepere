#include "pch.h"
#include "insights/Workspace.h"

#include "platform/NetworkPath.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>

namespace omni::insights
{
    namespace
    {
        // Trims a display string to a hard character budget without splitting a surrogate
        // pair.  The ellipsis is inside the budget, so a declared cap is never exceeded.
        std::wstring ClampText(std::wstring const& text, std::size_t limit)
        {
            if (text.size() <= limit) {
                return text;
            }
            if (limit == 0u) {
                return std::wstring{};
            }
            std::size_t cut = limit - 1u;
            if (cut > 0u && text[cut - 1u] >= 0xD800 && text[cut - 1u] <= 0xDBFF) {
                --cut;
            }
            std::wstring trimmed = text.substr(0, cut);
            trimmed += L"…";
            return trimmed;
        }

        wchar_t LowerAscii(wchar_t value)
        {
            return (value >= L'A' && value <= L'Z')
                ? static_cast<wchar_t>(value + 32)
                : value;
        }

        bool EqualsInsensitive(std::wstring const& left, wchar_t const* right)
        {
            std::size_t index = 0;
            for (; index < left.size(); ++index) {
                wchar_t const a = LowerAscii(left[index]);
                wchar_t const b = LowerAscii(right[index]);
                if (b == L'\0' || a != b) {
                    return false;
                }
            }
            return right[index] == L'\0';
        }

        // Ordinal, case-insensitive for ASCII, by code unit otherwise.  Deterministic on
        // every platform, which is what a stable sort needs.
        bool LessName(std::wstring const& left, std::wstring const& right)
        {
            std::size_t index = 0;
            while (index < left.size() && index < right.size()) {
                wchar_t const a = LowerAscii(left[index]);
                wchar_t const b = LowerAscii(right[index]);
                if (a != b) {
                    return a < b;
                }
                ++index;
            }
            return left.size() < right.size();
        }

        // A hostile or buggy peer can only ever reach the GUI through f64 fields, and NaN
        // would break the strict weak ordering a sort requires, so it collapses to neutral.
        double SafeScore(omni::ipc::SearchResult const& hit)
        {
            return std::isfinite(hit.score) ? hit.score : 0.0;
        }

        // Accumulates a facet count without a hash map and without letting the number of
        // distinct keys grow with the data: overflow keys fold into the remainder bucket.
        struct FacetCounter
        {
            std::wstring key;
            std::uint32_t count{};
        };

        bool AddFacetCount(std::vector<FacetCounter>& counters, std::wstring key)
        {
            for (FacetCounter& counter : counters) {
                if (counter.key == key) {
                    if (counter.count != std::numeric_limits<std::uint32_t>::max()) {
                        ++counter.count;
                    }
                    return true;
                }
            }
            constexpr std::size_t MaxKeys = 64;
            if (counters.size() >= MaxKeys) {
                return false;
            }
            counters.push_back(FacetCounter{ std::move(key), 1u });
            return true;
        }

        // Sorts by count descending, then by label, keeps the first `capacity` entries and
        // folds everything else, including the rows whose key never fit into the bounded
        // key table (`hidden`), into one "其他" row so a facet never exceeds its cap and never
        // silently drops a row from the counts.
        std::vector<FacetItem> ProjectFacet(
            std::vector<FacetCounter> counters,
            std::size_t capacity,
            std::wstring const& selected,
            std::wstring const& otherLabel,
            std::uint32_t hidden)
        {
            std::sort(counters.begin(), counters.end(), [](FacetCounter const& a, FacetCounter const& b) {
                if (a.count != b.count) {
                    return a.count > b.count;
                }
                return LessName(a.key, b.key);
            });
            std::vector<FacetItem> items;
            std::uint32_t other = hidden;
            for (std::size_t index = 0; index < counters.size(); ++index) {
                // Everything past the cap folds into one remainder row.  A selection that
                // fell out of the top ranks cannot be shown as on, which is correct: the
                // window re-queries with that facet, so it comes back ranked first.
                if (items.size() < capacity) {
                    FacetItem item;
                    item.value = ClampText(counters[index].key, MaxFacetLabelChars);
                    item.label = item.value;
                    item.count = counters[index].count;
                    item.selected = !selected.empty() && item.value == selected;
                    items.push_back(std::move(item));
                    continue;
                }
                if (other != std::numeric_limits<std::uint32_t>::max()) {
                    other += counters[index].count;
                }
            }
            if (other != 0u) {
                FacetItem item;
                item.label = otherLabel;
                item.count = other;
                items.push_back(std::move(item));
            }
            return items;
        }

        std::uint64_t AgeMs(std::uint64_t nowMs, std::uint64_t modifiedMs)
        {
            return modifiedMs > nowMs ? 0ull : nowMs - modifiedMs;
        }

        std::wstring RootLabelForPath(
            std::wstring const& path,
            std::vector<omni::ipc::RootInfo> const& roots)
        {
            const std::int64_t rootId = ResolveRootId(path, roots);
            if (rootId == 0) {
                return std::wstring{};
            }
            for (omni::ipc::RootInfo const& root : roots) {
                if (root.id != rootId) {
                    continue;
                }
                //  A source row names the root the way a person opens it, so a share added
                //  through its UNC target reads as the drive letter.
                return root.label.empty()
                    ? omni::platform::network::DisplayPathForUnc(root.path) : root.label;
            }
            return std::wstring{};
        }
        // Floor division: a pre-epoch instant seen through a negative offset still has to land in
        // the calendar day it belongs to, and truncating division gets that wrong by one day.
        std::int64_t FloorDiv(std::int64_t const value, std::int64_t const divisor)
        {
            std::int64_t quotient = value / divisor;
            if (value % divisor != 0 && (value < 0) != (divisor < 0)) {
                --quotient;
            }
            return quotient;
        }

        struct CivilDate
        {
            std::int32_t year{};
            std::int32_t month{};
            std::int32_t day{};
        };

        // Days since 1970-01-01 to a proleptic-Gregorian calendar date.  No locale, no allocator,
        // no system clock, so the same instant groups the same way in a probe and on a machine
        // (repository instructions 11), and there is no DST step to be wrong about: the only
        // timezone input is the offset the caller injects.
        CivilDate CivilFromDays(std::int64_t days)
        {
            days += 719468;                                        // shift the epoch to 0000-03-01
            std::int64_t const era = FloorDiv(days, 146097);
            std::int64_t const dayOfEra = days - era * 146097;      // [0, 146096]
            std::int64_t const yearOfEra = (dayOfEra - dayOfEra / 1460
                + dayOfEra / 36524 - dayOfEra / 146096) / 365;
            std::int64_t const shiftedYear = yearOfEra + era * 400;
            // 1461*yoe/4 == 365*yoe + yoe/4 for every yoe in range, so this is the canonical
            // "days since the era year started", and the month index inverts the (153*mp+2)/5 day
            // offset in the other direction: (5*doy+2)/153.
            std::int64_t const dayOfYear = dayOfEra - (1461 * yearOfEra / 4 - yearOfEra / 100);
            std::int64_t const shiftedMonth = (5 * dayOfYear + 2) / 153;   // [0, 11], March first
            CivilDate date;
            date.month = static_cast<std::int32_t>(shiftedMonth + (shiftedMonth < 10 ? 3 : -9));
            date.day = static_cast<std::int32_t>(dayOfYear - (153 * shiftedMonth + 2) / 5 + 1);
            date.year = static_cast<std::int32_t>(shiftedYear + (date.month <= 2 ? 1 : 0));
            return date;
        }

        // 2100-01-01T00:00:00Z.  Past any real file timestamp: beyond it a value is corrupt index
        // data or a hostile frame, and the honest answer is "unknown", not a wrapped year.
        constexpr std::uint64_t MaxCalendarTimestampMs = 4107456000000ull;

        // The local calendar day of an instant.  The offset is clamped to the range real zones use,
        // so a bogus frame cannot push a date an arbitrary number of days.
        std::optional<std::int64_t> LocalDay(std::uint64_t const ms, std::int32_t const offsetMinutes)
        {
            if (ms > MaxCalendarTimestampMs) {
                return std::nullopt;
            }
            std::int32_t offset = offsetMinutes;
            if (offset > 840) {
                offset = 840;
            }
            else if (offset < -840) {
                offset = -840;
            }
            const std::int64_t minutes = static_cast<std::int64_t>(ms / 60000ull) + offset;
            return FloorDiv(minutes, 1440);
        }

        // Monday-first week start (doc 58 "This Week").  1970-01-01 was a Thursday.
        std::int64_t WeekStartDay(std::int64_t const days)
        {
            std::int64_t const weekday = ((days % 7) + 7) % 7;
            return days - ((weekday + 3) % 7);
        }

        // The whole 32-byte version-family token, hex.  Truncating it would merge two families on a
        // coincidence, and a header that lies about which files are the same version of each other
        // is worse than a long token the user never reads.
        std::wstring HexToken(std::array<std::uint8_t, 32> const& token)
        {
            static constexpr wchar_t digits[] = L"0123456789abcdef";
            std::wstring text;
            text.reserve(token.size() * 2u);
            for (std::uint8_t const byte : token) {
                text.push_back(digits[byte >> 4]);
                text.push_back(digits[byte & 0x0Fu]);
            }
            return text;
        }

        // A collapse token has to distinguish keys, not read well, so it carries the length of the
        // raw key plus a much larger budget than the header label: two keys collide only when they
        // are the same length and agree on the first MaxGroupTokenChars characters, which is not a
        // case that exists among the paths and kinds this window is handed.
        std::wstring GroupTokenKey(std::wstring_view prefix, std::wstring const& raw)
        {
            std::wstring token(prefix);
            token += std::to_wstring(raw.size());
            token.push_back(L':');
            token += ClampText(raw, MaxGroupTokenChars);
            return token;
        }

        // The directory a path names.  The trailing separator of a root is kept so "C:\" reads as a
        // location instead of a bare drive letter, and an empty result means the row genuinely does
        // not name a parent rather than naming the root.
        std::wstring ParentFolderLabel(std::wstring const& path)
        {
            std::size_t end = path.size();
            while (end > 0u && (path[end - 1u] == L'\\' || path[end - 1u] == L'/')) {
                --end;
            }
            if (end == 0u) {
                return std::wstring{};
            }
            std::size_t cut = end;
            while (cut > 0u && path[cut - 1u] != L'\\' && path[cut - 1u] != L'/') {
                --cut;
            }
            if (cut == 0u) {
                // Either a filesystem root ("/file") or a bare relative name with no parent at all.
                return path[0] == L'\\' || path[0] == L'/' ? path.substr(0, 1) : std::wstring{};
            }
            std::size_t parentEnd = cut;
            while (parentEnd > 0u
                && (path[parentEnd - 1u] == L'\\' || path[parentEnd - 1u] == L'/')) {
                --parentEnd;
            }
            if (parentEnd == 0u) {
                return path.substr(0, cut);      // the parent is nothing but a separator run
            }
            std::wstring parent = path.substr(0, parentEnd);
            if (parent.size() == 2u && parent[1] == L':') {
                parent.push_back(L'\\');
            }
            return parent;
        }

        // The only token shape a saved snapshot may carry.  The daemon's filter vocabulary
        // is ASCII and closed, and the snapshot has no escape mechanism, so a value with
        // anything else in it is refused on both sides instead of being written as text no
        // decoder could read back unambiguously.
        bool IsSavedFilterToken(std::wstring const& text)
        {
            if (text.empty() || text.size() > 32) {
                return false;
            }
            for (wchar_t const character : text) {
                const bool keeps = (character >= L'a' && character <= L'z')
                    || (character >= L'A' && character <= L'Z')
                    || (character >= L'0' && character <= L'9');
                if (!keeps) {
                    return false;
                }
            }
            return true;
        }
    }

    wchar_t const* ViewModeLabel(ViewMode const mode)
    {
        switch (mode) {
        case ViewMode::Details: return L"详情表";
        case ViewMode::Gallery: return L"画廊";
        case ViewMode::Timeline: return L"时间线";
        case ViewMode::List:
        default: return L"列表";
        }
    }

    wchar_t const* SortModeLabel(SortMode const mode)
    {
        switch (mode) {
        case SortMode::Name: return L"名称";
        case SortMode::Size: return L"大小";
        case SortMode::Modified: return L"修改时间";
        case SortMode::Relevance:
        default: return L"相关度";
        }
    }

    wchar_t const* InspectorTabLabel(InspectorTab const tab)
    {
        switch (tab) {
        case InspectorTab::Matches: return L"匹配";
        case InspectorTab::Info: return L"信息";
        case InspectorTab::Related: return L"相关";
        case InspectorTab::Preview:
        default: return L"预览";
        }
    }

    wchar_t const* LensKindLabel(LensKind const kind)
    {
        switch (kind) {
        case LensKind::Location: return L"同一位置";
        case LensKind::Time: return L"同一时间";
        case LensKind::Versions: return L"版本与副本";
        case LensKind::Similar: return L"相似";
        case LensKind::Usage: return L"同一使用";
        case LensKind::None:
        default: return L"搜索";
        }
    }

    wchar_t const* SimilarDimensionLabel(SimilarDimension const dimension)
    {
        switch (dimension) {
        case SimilarDimension::Picture: return L"相似画面（CLIP 图像向量）";
        case SimilarDimension::Text: return L"相似文本（正文语义向量）";
        case SimilarDimension::NearDuplicate: return L"近似重复（simhash 指纹）";
        case SimilarDimension::Content:
        default: return L"相似内容（对象语义向量）";
        }
    }

    wchar_t const* DateBucketLabel(std::uint32_t const bucket)
    {
        switch (bucket) {
        case DateBucketDay: return L"最近 24 小时";
        case DateBucketWeek: return L"最近 7 天";
        case DateBucketMonth: return L"最近 30 天";
        case DateBucketEarlier: return L"更早";
        case DateBucketAny:
        default: return L"不限时间";
        }
    }

    ViewMode ViewModeFromIndex(std::uint32_t const index)
    {
        return index < 4u ? static_cast<ViewMode>(index) : ViewMode::List;
    }

    wchar_t const* ViewModeToken(ViewMode const mode)
    {
        switch (mode) {
        case ViewMode::Details: return L"details";
        case ViewMode::Gallery: return L"gallery";
        case ViewMode::Timeline: return L"timeline";
        case ViewMode::List:
        default: return L"list";
        }
    }

    ViewMode ViewModeFromToken(std::wstring const& token)
    {
        if (token == L"details") {
            return ViewMode::Details;
        }
        if (token == L"gallery") {
            return ViewMode::Gallery;
        }
        if (token == L"timeline") {
            return ViewMode::Timeline;
        }
        return ViewMode::List;
    }

    std::uint32_t ViewModeIndex(ViewMode const mode)
    {
        switch (mode) {
        case ViewMode::Details: return 1u;
        case ViewMode::Gallery: return 2u;
        case ViewMode::Timeline: return 3u;
        case ViewMode::List:
        default: return 0u;
        }
    }

    SortMode SortModeFromIndex(std::uint32_t const index)
    {
        return index < 4u ? static_cast<SortMode>(index) : SortMode::Relevance;
    }

    InspectorTab InspectorTabFromIndex(std::uint32_t const index)
    {
        return index < 4u ? static_cast<InspectorTab>(index) : InspectorTab::Preview;
    }

    bool KindIsVisual(std::wstring const& kind)
    {
        return EqualsInsensitive(kind, L"image") || EqualsInsensitive(kind, L"photo")
            || EqualsInsensitive(kind, L"video");
    }

    void SortHits(std::vector<omni::ipc::SearchResult>& hits, SortMode const mode)
    {
        std::stable_sort(hits.begin(), hits.end(), [mode](omni::ipc::SearchResult const& a,
            omni::ipc::SearchResult const& b) {
            // A folder row always leads a file row, whichever column the person
            // sorted by.  Inside each group the selected mode still decides the
            // order, so "size" compares folders with folders and files with
            // files rather than mixing a directory's zero byte count into the
            // file ranking.
            const bool aFolder = IsDirectoryHit(a.kind, a.path);
            const bool bFolder = IsDirectoryHit(b.kind, b.path);
            if (aFolder != bFolder) {
                return aFolder;
            }
            switch (mode) {
            case SortMode::Name: {
                const bool forward = LessName(a.name, b.name);
                const bool backward = LessName(b.name, a.name);
                if (forward != backward) {
                    return forward;
                }
                break;
            }
            case SortMode::Size:
                if (a.indexedSize && b.indexedSize) {
                    if (*a.indexedSize != *b.indexedSize) {
                        return *a.indexedSize > *b.indexedSize;
                    }
                }
                else if (a.indexedSize.has_value() != b.indexedSize.has_value()) {
                    // A row whose size the index does not know goes to the bottom.
                    return a.indexedSize.has_value();
                }
                break;
            case SortMode::Modified:
                if (a.indexedMtimeMs && b.indexedMtimeMs) {
                    if (*a.indexedMtimeMs != *b.indexedMtimeMs) {
                        return *a.indexedMtimeMs > *b.indexedMtimeMs;
                    }
                }
                else if (a.indexedMtimeMs.has_value() != b.indexedMtimeMs.has_value()) {
                    return a.indexedMtimeMs.has_value();
                }
                break;
            case SortMode::Relevance:
            default:
                if (SafeScore(a) != SafeScore(b)) {
                    return SafeScore(a) > SafeScore(b);
                }
                break;
            }
            return a.objectId < b.objectId;
        });
    }

    std::wstring ResultCountLabel(std::size_t const resultCount, bool const moreResults)
    {
        std::wstring text = std::to_wstring(resultCount);
        if (moreResults) {
            text += L"+";
        }
        text += L" 条结果";
        return text;
    }

    std::wstring StatusLine(StatusInput const& input)
    {
        std::wstring line;
        auto const append = [&line](std::wstring const& part) {
            if (part.empty()) {
                return;
            }
            if (!line.empty()) {
                line += L" · ";
            }
            line += part;
        };
        append(L"缓冲区 " + std::to_wstring(input.bufferCount));
        append(ResultCountLabel(input.resultCount, input.moreResults));
        append(input.semanticRefined ? std::wstring{ L"已语义精炼" } : std::wstring{ L"仅词法匹配" });
        append(input.indexReady ? std::wstring{ L"索引就绪" } : std::wstring{ L"索引建立中" });
        if (input.elapsedMs) {
            append(std::to_wstring(*input.elapsedMs) + L" ms");
        }
        return ClampText(line, MaxStatusChars);
    }

    wchar_t const* LensExplanation()
    {
        return L"上下文透视是原查询派生出的临时搜索，条件不会被自动保留；保存之后才会成为固定检索。";
    }

    bool PushLens(std::vector<LensEntry>& stack, LensEntry const& entry)
    {
        if (entry.kind == LensKind::None || stack.size() >= MaxLensDepth) {
            return false;
        }
        LensEntry next;
        next.kind = entry.kind;
        next.argument = ClampText(entry.argument, MaxLensArgumentChars);
        if (!stack.empty()) {
            if (stack.back().kind == next.kind && stack.back().argument == next.argument) {
                return false;
            }
        }
        stack.push_back(std::move(next));
        return true;
    }

    bool PopLens(std::vector<LensEntry>& stack)
    {
        if (stack.empty()) {
            return false;
        }
        stack.pop_back();
        return true;
    }

    std::wstring LensSegment(LensEntry const& entry)
    {
        if (entry.kind == LensKind::None) {
            return std::wstring{};
        }
        std::wstring const label{ entry.kind == LensKind::Similar
            ? L"相似于" : LensKindLabel(entry.kind) };
        if (entry.argument.empty()) {
            return std::wstring{ label };
        }
        return std::wstring{ label } + L"“" + ClampText(entry.argument, MaxLensArgumentChars) + L"”";
    }

    std::wstring LensBreadcrumb(std::wstring_view query, std::vector<LensEntry> const& stack)
    {
        std::wstring crumb{ L"搜索：" };
        crumb += ClampText(std::wstring{ query }, MaxLensArgumentChars);
        for (LensEntry const& entry : stack) {
            if (crumb.size() >= MaxCrumbChars) {
                break;
            }
            std::wstring const segment = LensSegment(entry);
            if (segment.empty()) {
                continue;
            }
            crumb += L" > ";
            crumb += segment;
        }
        return ClampText(crumb, MaxCrumbChars);
    }

    std::wstring SavedSearchTitle(std::wstring const& query, std::wstring const& filterSnapshot)
    {
        // ClampText keeps a cut off a surrogate pair boundary and puts its ellipsis inside
        // the budget, so a clamped title stays encodable as UTF-8 and therefore addressable
        // as the daemon's upsert key (repo rules 34).  The probe locks that assumption with
        // saved.title_never_splits_a_surrogate_pair.
        std::wstring const title = ClampText(query, MaxFacetLabelChars);
        if (title.empty()) {
            return title;
        }
        if (title == query && filterSnapshot.empty()) {
            return title;
        }
        // FNV-1a over both halves of the definition.  The wrapping multiply is the
        // algorithm, not an arithmetic accident: the value is a discriminator, never a
        // quantity, so no checked variant belongs here (repo rules 4/Integer).
        std::uint32_t hash = 2166136261u;
        auto const mix = [&hash](std::wstring const& text)
        {
            for (wchar_t const character : text) {
                hash ^= static_cast<std::uint32_t>(static_cast<std::uint16_t>(character));
                hash *= 16777619u;
            }
            // A separator, so ("ab","") and ("a","b") cannot collide.
            hash ^= 0x1Fu;
            hash *= 16777619u;
        };
        mix(query);
        mix(filterSnapshot);
        static constexpr wchar_t const Digits[] = L"0123456789abcdef";
        std::wstring suffix{ L" · " };
        for (int shift = 12; shift >= 0; shift -= 4) {
            suffix += Digits[(hash >> static_cast<unsigned int>(shift)) & 0xFu];
        }
        return title + suffix;
    }

    bool SavedSearchDeleteTarget(std::vector<omni::ipc::SavedSearch> const& saved,
        std::wstring const& title, std::int64_t& id)
    {
        // Zero on every path that returns false, so a caller that ignored the answer still
        // cannot name a row: the daemon refuses a non-positive id on its side too.
        id = 0;
        if (title.empty()) {
            return false;
        }
        for (omni::ipc::SavedSearch const& row : saved) {
            if (row.title != title) {
                continue;
            }
            // A row whose id did not survive the wire is reported as absent rather than
            // guessed at: 0 and a negative id are both outside the identity space the daemon
            // accepts, and deleting a different row than the one shown would be worse than
            // deleting nothing.
            if (row.id <= 0) {
                return false;
            }
            id = row.id;
            return true;
        }
        return false;
    }

    std::wstring EncodeSavedFilters(omni::ipc::SearchFilters const& filters)
    {
        std::wstring kinds;
        std::size_t writtenKinds{};
        for (std::wstring const& kind : filters.kinds) {
            if (!IsSavedFilterToken(kind)) {
                // A kind the wire vocabulary does not contain is not applied to the running
                // search either (PlanSearchFilters drops it), so it has nothing to persist.
                continue;
            }
            // The reader stops at MaxSavedFilterKinds, so writing one more kind would
            // produce a snapshot that refuses to open -- and a definition whose saved
            // scope silently disappears on replay is worse than one saved without a
            // scope.  Refusing here is what makes Decode(Encode(x)) defined for every
            // snapshot this function is willing to produce.
            if (writtenKinds == MaxSavedFilterKinds) {
                return std::wstring{};
            }
            ++writtenKinds;
            kinds += kinds.empty() ? L"\"" : L",\"";
            kinds += kind;
            kinds += L"\"";
            if (kinds.size() > MaxSavedFilterChars) {
                return std::wstring{};
            }
        }
        std::wstring text{ L"{" };
        if (!kinds.empty()) {
            text += L"\"kind\":[";
            text += kinds;
            text += L"]";
        }
        if (filters.rootId && *filters.rootId != 0ull) {
            text += text.size() == 1u ? L"\"root\":" : L",\"root\":";
            text += std::to_wstring(*filters.rootId);
        }
        if (filters.modifiedAfterMs != 0ull) {
            text += text.size() == 1u ? L"\"after\":" : L",\"after\":";
            text += std::to_wstring(filters.modifiedAfterMs);
        }
        if (filters.modifiedBeforeMs) {
            text += text.size() == 1u ? L"\"before\":" : L",\"before\":";
            text += std::to_wstring(*filters.modifiedBeforeMs);
        }
        if (text.size() == 1u) {
            return std::wstring{};
        }
        text += L"}";
        // Over-long is refused, never truncated: half a restored window would answer a
        // different question than the one the saved search was asked with.
        return text.size() <= MaxSavedFilterChars ? text : std::wstring{};
    }

    bool DecodeSavedFilters(std::wstring const& text, omni::ipc::SearchFilters& filters)
    {
        if (text.empty() || text.size() > MaxSavedFilterChars) {
            return false;
        }
        omni::ipc::SearchFilters restored;
        std::size_t index = 0;
        auto const literal = [&text, &index](wchar_t const expected)
        {
            if (index >= text.size() || text[index] != expected) {
                return false;
            }
            ++index;
            return true;
        };
        // A quoted ASCII token, used for both the key and each kind.  The bound is the
        // same one the writer used, so a hand-edited snapshot cannot smuggle in a value
        // the encoder would never have produced.
        auto const token = [&text, &index, &literal](std::wstring& value)
        {
            if (!literal(L'\"')) {
                return false;
            }
            const std::size_t start = index;
            while (index < text.size() && text[index] != L'\"') {
                ++index;
            }
            if (index >= text.size()) {
                return false;
            }
            value = text.substr(start, index - start);
            ++index;
            return IsSavedFilterToken(value);
        };
        // Checked decimal accumulation: a corrupt length must fail, not wrap into a
        // plausible-looking epoch or root id.
        auto const number = [&text, &index](std::uint64_t& value)
        {
            if (index >= text.size() || text[index] < L'0' || text[index] > L'9') {
                return false;
            }
            std::uint64_t parsed = 0;
            while (index < text.size() && text[index] >= L'0' && text[index] <= L'9') {
                const std::uint64_t digit = static_cast<std::uint64_t>(text[index] - L'0');
                if (parsed > (std::numeric_limits<std::uint64_t>::max() - digit) / 10ull) {
                    return false;
                }
                parsed = parsed * 10ull + digit;
                ++index;
            }
            value = parsed;
            return true;
        };
        // The writer emits every key at most once, so a repeat is by construction not our
        // own snapshot.  Reading it anyway would let a later copy silently win over the
        // first, which is exactly the silent-fallback class this decoder exists to avoid.
        bool seenKind{};
        bool seenRoot{};
        bool seenAfter{};
        bool seenBefore{};
        if (!literal(L'{')) {
            return false;
        }
        while (true) {
            std::wstring key;
            if (!token(key) || !literal(L':')) {
                return false;
            }
            if (key == L"kind") {
                if (seenKind) {
                    return false;
                }
                seenKind = true;
                // An empty array is never written, so one here is not our own snapshot.
                if (!literal(L'[') || literal(L']')) {
                    return false;
                }
                while (true) {
                    std::wstring kind;
                    if (!token(kind) || restored.kinds.size() >= MaxSavedFilterKinds) {
                        return false;
                    }
                    restored.kinds.push_back(std::move(kind));
                    if (literal(L']')) {
                        break;
                    }
                    if (!literal(L',')) {
                        return false;
                    }
                }
            }
            else if (key == L"root") {
                if (seenRoot) {
                    return false;
                }
                seenRoot = true;
                std::uint64_t rootId = 0;
                if (!number(rootId) || rootId == 0ull) {
                    // The daemon rejects root id 0 outright, so a snapshot naming it is
                    // unreadable rather than a scope.
                    return false;
                }
                restored.rootId = rootId;
            }
            else if (key == L"after") {
                if (seenAfter) {
                    return false;
                }
                seenAfter = true;
                std::uint64_t after = 0;
                if (!number(after) || after == 0ull) {
                    // The writer omits the key rather than recording a zero, so a zero is
                    // not a readable snapshot.  before:0 stays legal because Some(0) is a
                    // value the daemon accepts and the encoder does write.
                    return false;
                }
                restored.modifiedAfterMs = after;
            }
            else if (key == L"before") {
                if (seenBefore) {
                    return false;
                }
                seenBefore = true;
                std::uint64_t before = 0;
                if (!number(before)) {
                    return false;
                }
                restored.modifiedBeforeMs = before;
            }
            else {
                return false;
            }
            if (literal(L'}')) {
                break;
            }
            if (!literal(L',')) {
                return false;
            }
        }
        if (index != text.size()) {
            return false;
        }
        filters = std::move(restored);
        return true;
    }

    std::vector<FacetGroup> BuildFacets(
        std::vector<omni::ipc::SearchResult> const& hits,
        std::vector<omni::ipc::RootInfo> const& roots,
        std::uint64_t const nowMs,
        FacetSelection const& selection,
        std::vector<omni::ipc::SavedSearch> const& saved)
    {
        std::vector<FacetCounter> kinds;
        std::vector<FacetCounter> sources;
        std::array<std::uint32_t, DateBucketCount> buckets{};
        std::uint32_t hiddenKinds{};
        std::uint32_t hiddenSources{};

        for (omni::ipc::SearchResult const& hit : hits) {
            // A full key table rejects the key, not the row: the row still has to show up in
            // the remainder so the facet counts add up to the rows on screen.
            // A folder row is a presentation hit the engine folded out of path-only matches;
            // the daemon's kind filter does not accept "folder", so it must never become a
            // clickable type facet. It is still counted, into the remainder bucket.
            if (!hit.kind.empty()) {
                if (hit.kind == L"folder" || !AddFacetCount(kinds, hit.kind)) {
                    if (hiddenKinds != std::numeric_limits<std::uint32_t>::max()) {
                        ++hiddenKinds;
                    }
                }
            }
            std::wstring const label = RootLabelForPath(hit.path, roots);
            if (!label.empty() && !AddFacetCount(sources, label)
                && hiddenSources != std::numeric_limits<std::uint32_t>::max()) {
                ++hiddenSources;
            }
            if (hit.indexedMtimeMs) {
                std::uint64_t const age = AgeMs(nowMs, *hit.indexedMtimeMs);
                std::uint32_t bucket = DateBucketEarlier;
                if (age <= MillisecondsPerDay) {
                    bucket = DateBucketDay;
                }
                else if (age <= MillisecondsPerDay * 7ull) {
                    bucket = DateBucketWeek;
                }
                else if (age <= MillisecondsPerDay * 30ull) {
                    bucket = DateBucketMonth;
                }
                if (buckets[bucket] != std::numeric_limits<std::uint32_t>::max()) {
                    ++buckets[bucket];
                }
            }
        }

        std::vector<FacetGroup> groups;
        groups.reserve(MaxFacetGroups);

        FacetGroup typeGroup;
        typeGroup.title = L"类型";
        typeGroup.items = ProjectFacet(kinds, MaxFacetItems, selection.kind, L"其他类型", hiddenKinds);
        if (typeGroup.items.empty()) {
            typeGroup.emptyReason = L"这批结果没有可用的类型信息。";
        }
        groups.push_back(std::move(typeGroup));

        FacetGroup timeGroup;
        timeGroup.title = L"时间";
        for (std::uint32_t bucket = DateBucketDay; bucket < DateBucketCount; ++bucket) {
            if (buckets[bucket] == 0u) {
                continue;
            }
            FacetItem item;
            item.label = DateBucketLabel(bucket);
            item.value = std::to_wstring(bucket);
            item.count = buckets[bucket];
            item.selected = selection.dateBucket == bucket;
            timeGroup.items.push_back(std::move(item));
        }
        if (timeGroup.items.empty()) {
            timeGroup.emptyReason = L"这批结果没有可用的修改时间。";
        }
        groups.push_back(std::move(timeGroup));

        FacetGroup sourceGroup;
        sourceGroup.title = L"来源";
        sourceGroup.items = ProjectFacet(sources, MaxFacetItems, selection.rootLabel, L"其他位置", hiddenSources);
        if (sourceGroup.items.empty()) {
            sourceGroup.emptyReason = L"这批结果都不在已启用的扫描位置内。";
        }
        groups.push_back(std::move(sourceGroup));

        // doc 56: a saved search is a persisted query definition, so its rows are not
        // counted over the current page -- the list is the same no matter what is on
        // screen, and clicking one replays the definition instead of filtering it.
        FacetGroup savedGroup;
        savedGroup.title = L"已存搜索";
        for (omni::ipc::SavedSearch const& search : saved) {
            if (savedGroup.items.size() >= MaxFacetItems) {
                break;
            }
            if (search.title.empty() || search.query.empty()) {
                // A definition without a query has nothing to replay, and a row without a
                // title cannot be recognised, so neither is offered as a button.
                continue;
            }
            FacetItem item;
            item.label = ClampText(search.title, MaxFacetLabelChars);
            // The title is the daemon's upsert key, so handing it back names exactly one
            // definition even when two saved searches share a keyword.
            item.value = search.title;
            item.selected = search.title == selection.savedTitle;
            savedGroup.items.push_back(std::move(item));
        }
        if (savedGroup.items.empty()) {
            savedGroup.emptyReason = L"还没有保存的搜索。填好关键词后按「保存搜索」，之后可以在这里一键重放。";
        }
        groups.push_back(std::move(savedGroup));

        // Exactly the four documented groups, always, so the REFINE column never has to
        // guess how many groups arrived.
        return groups;
    }

    namespace
    {
        // Doc 54: the escaping the pinned-session codec uses.  Everything that is not a plainly
        // readable ASCII character becomes "^" plus four hex digits, so a stored value never
        // carries a field separator, a raw control character or a surrogate the settings writer
        // could not encode, and the reader tells its fields apart without a quoting rule.  The
        // alphabet is ASCII on purpose: the value travels as text and nothing downstream has to
        // guess an encoding.
        bool SessionCharNeedsEscape(wchar_t value)
        {
            if ((value >= L'a' && value <= L'z') || (value >= L'A' && value <= L'Z')
                || (value >= L'0' && value <= L'9')) {
                return false;
            }
            switch (value) {
            case L' ':
            case L'.':
            case L'_':
            case L'-':
            case L'/':
            case L':':
                return false;
            default:
                return true;
            }
        }

        void AppendSessionEscaped(std::wstring& out, std::wstring const& value)
        {
            static wchar_t const* const hexDigits = L"0123456789ABCDEF";
            for (wchar_t const symbol : value) {
                if (!SessionCharNeedsEscape(symbol)) {
                    out.push_back(symbol);
                    continue;
                }
                out.push_back(L'^');
                for (int shift = 12; shift >= 0; shift -= 4) {
                    out.push_back(hexDigits[(static_cast<std::uint32_t>(symbol)
                        >> static_cast<unsigned>(shift)) & 0xFu]);
                }
            }
        }

        // Exactly four hex digits, or false.  Lower case is accepted on the way in because a person
        // may well hand-edit the value; the writer only ever produces upper case.
        bool ReadSessionHex(std::wstring const& field, std::size_t& index, unsigned int& value)
        {
            unsigned int parsed = 0;
            for (std::size_t seen = 0; seen < 4u; ++seen) {
                if (index >= field.size()) {
                    return false;
                }
                wchar_t const symbol = field[index];
                unsigned int digit = 0;
                if (symbol >= L'0' && symbol <= L'9') {
                    digit = static_cast<unsigned int>(symbol - L'0');
                }
                else if (symbol >= L'A' && symbol <= L'F') {
                    digit = static_cast<unsigned int>(symbol - L'A') + 10u;
                }
                else if (symbol >= L'a' && symbol <= L'f') {
                    digit = static_cast<unsigned int>(symbol - L'a') + 10u;
                }
                else {
                    return false;
                }
                parsed = (parsed << 4u) | digit;
                ++index;
            }
            value = parsed;
            return true;
        }

        // A stored value is UTF-16 text the window hands straight to the query box and to the
        // wire, and the wire counts UTF-8 bytes.  A lone surrogate survives the settings round trip
        // and only fails at that gate, which would leave a restored tab showing a keyword it cannot
        // search for, so the reader refuses it here.  Paired surrogates -- every emoji a person can
        // type -- stay legal, which is why this is a well-formedness test rather than a ban.
        bool IsWellFormedUtf16(std::wstring const& text)
        {
            for (std::size_t index = 0; index < text.size(); ++index) {
                unsigned const code = static_cast<unsigned>(text[index]);
                if (code >= 0xD800u && code <= 0xDBFFu) {
                    if (index + 1u >= text.size()) {
                        return false;
                    }
                    unsigned const trail = static_cast<unsigned>(text[index + 1u]);
                    if (trail < 0xDC00u || trail > 0xDFFFu) {
                        return false;
                    }
                    ++index;
                }
                else if (code >= 0xDC00u && code <= 0xDFFFu) {
                    return false;
                }
            }
            return true;
        }

        // One field back to its text.  A truncated escape or a non-hex digit refuses the whole
        // value: half a restored query would search for something the person never typed.  A legal
        // escape of any code point round-trips, including the separators and control characters,
        // because Decode accepts exactly what Encode is able to write.
        bool UnescapeSessionField(std::wstring const& field, std::wstring& value)
        {
            value.clear();
            for (std::size_t index = 0; index < field.size(); ) {
                wchar_t const symbol = field[index];
                if (symbol != L'^') {
                    value.push_back(symbol);
                    ++index;
                    continue;
                }
                ++index;
                unsigned int parsed = 0;
                if (!ReadSessionHex(field, index, parsed)) {
                    return false;
                }
                value.push_back(static_cast<wchar_t>(parsed));
            }
            return IsWellFormedUtf16(value);
        }

        // Decimal with an optional leading '-', checked at every digit so a corrupt id fails instead
        // of wrapping into a plausible-looking object id.  int64 minimum is produced from its
        // magnitude, which is the only way to name it without negating it.
        bool ReadSessionSigned(std::wstring const& field, std::int64_t& value)
        {
            constexpr std::uint64_t MaxNegativeMagnitude = 9223372036854775808ull;
            if (field.empty() || field.size() > 20u) {
                return false;
            }
            std::size_t index = 0;
            bool const negative = field[0] == L'-';
            if (negative) {
                index = 1;
            }
            if (index >= field.size()) {
                return false;
            }
            std::uint64_t magnitude = 0;
            for (; index < field.size(); ++index) {
                wchar_t const symbol = field[index];
                if (symbol < L'0' || symbol > L'9') {
                    return false;
                }
                std::uint64_t const digit = static_cast<std::uint64_t>(symbol - L'0');
                if (magnitude > (std::numeric_limits<std::uint64_t>::max() - digit) / 10ull) {
                    return false;
                }
                magnitude = magnitude * 10ull + digit;
            }
            if (negative) {
                if (magnitude > MaxNegativeMagnitude) {
                    return false;
                }
                value = magnitude == MaxNegativeMagnitude
                    ? std::numeric_limits<std::int64_t>::min()
                    : -static_cast<std::int64_t>(magnitude);
                return true;
            }
            if (magnitude > static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max())) {
                return false;
            }
            value = static_cast<std::int64_t>(magnitude);
            return true;
        }

        // A single documented enum index.  Anything else is not a value Encode wrote, and reading it
        // anyway would put the view or sort ComboBox in a state the model does not define.
        bool ReadSessionEnum(std::wstring const& field, std::uint32_t const limit,
            std::uint32_t& value)
        {
            if (field.size() != 1u || field[0] < L'0'
                || static_cast<std::uint32_t>(field[0] - L'0') >= limit) {
                return false;
            }
            value = static_cast<std::uint32_t>(field[0] - L'0');
            return true;
        }
    }

    std::wstring SessionLabel(SessionState const& session)
    {
        // Every run of blanks collapses into one space: the label lives on a single line in the
        // bar, and a query with a pasted newline would otherwise push the other tabs out of the
        // row.  Trailing whitespace goes with it, so an all-blank query is the untitled session.
        std::wstring label;
        bool pendingSpace = false;
        for (wchar_t const symbol : session.query) {
            if (symbol <= L' ') {
                pendingSpace = !label.empty();
                continue;
            }
            if (pendingSpace) {
                label.push_back(L' ');
                pendingSpace = false;
            }
            label.push_back(symbol);
        }
        if (label.empty()) {
            return L"未命名搜索";
        }
        return ClampText(label, MaxSessionLabelChars);
    }

    std::wstring SessionBarLabel(std::size_t total, std::size_t activeIndex, bool pinned)
    {
        if (total == 0u) {
            // The state right after the last tab was closed.  The bar says so instead of inventing a
            // number nobody can click.
            return L"没有搜索会话";
        }
        std::wstring text{ L"Session " };
        text += std::to_wstring(activeIndex < total ? activeIndex + 1u : total);
        text += L" / ";
        text += std::to_wstring(total);
        if (pinned) {
            text += L" · 已固定";
        }
        return text;
    }

    bool NewSession(std::vector<SessionState>& sessions, std::size_t& activeIndex)
    {
        if (sessions.size() >= MaxSearchSessions) {
            return false;
        }
        // A new session continues from where the person is working, so it goes in next to the
        // active tab rather than at the end of the bar.
        std::size_t const at = !sessions.empty() && activeIndex < sessions.size()
            ? activeIndex + 1u
            : sessions.size();
        sessions.insert(sessions.begin()
            + static_cast<std::ptrdiff_t>(at), SessionState{});
        activeIndex = at;
        return true;
    }

    bool CloseSession(std::vector<SessionState>& sessions, std::size_t index,
        std::size_t& activeIndex, bool& windowCloses)
    {
        windowCloses = false;
        if (index >= sessions.size()) {
            return false;
        }
        sessions.erase(sessions.begin() + static_cast<std::ptrdiff_t>(index));
        if (sessions.empty()) {
            activeIndex = 0;
            windowCloses = true;
            return true;
        }
        // Erasing shifts every later tab one slot left, so the active index follows the session it
        // named when it sat to the right of the closed one.  When the active session itself closed,
        // the index already points at the next tab; when that was the last tab, it lands one short
        // and the clamp below moves it onto the previous tab.
        if (activeIndex > index) {
            activeIndex -= 1u;
        }
        if (activeIndex >= sessions.size()) {
            activeIndex = sessions.size() - 1u;
        }
        return true;
    }

    std::wstring EncodeSession(SessionState const& session)
    {
        // Encode is total: whatever it emits, DecodeSession accepts.  A query longer than the
        // session bound is text the window would never have run, and writing it out would produce
        // a pinned value that only fails when somebody tries to restore it, so it is refused here
        // along with an over-long saved-definition marker.
        if (session.query.size() > MaxSessionQueryChars
            || session.selection.savedTitle.size() > MaxSessionSavedTitleChars) {
            return std::wstring{};
        }
        // The filter set that is on screen is the one the last step applied; the lens history that
        // led to it is transient, and a restored session is allowed to re-derive its own breadcrumb.
        omni::ipc::SearchFilters applied;
        if (!session.steps.empty()) {
            applied = session.steps.back().filters;
        }
        std::wstring const filterText = EncodeSavedFilters(applied);
        std::wstring encoded{ L"v1|" };
        AppendSessionEscaped(encoded, session.query);
        encoded += L'|';
        AppendSessionEscaped(encoded, filterText);
        encoded += L'|';
        encoded += std::to_wstring(static_cast<std::uint32_t>(session.view));
        encoded += L'|';
        encoded += std::to_wstring(static_cast<std::uint32_t>(session.sort));
        encoded += L'|';
        encoded += std::to_wstring(session.selectedId);
        encoded += L'|';
        encoded += session.pinned ? L'1' : L'0';
        encoded += L'|';
        AppendSessionEscaped(encoded, session.selection.savedTitle);
        // Over-long is refused, never truncated: half a restored session would answer a different
        // question than the one the person pinned, and the window reports the refusal instead.
        return encoded.size() <= MaxSessionEncodedChars ? encoded : std::wstring{};
    }

    bool DecodeSession(std::wstring const& text, SessionState& session)
    {
        if (text.empty() || text.size() > MaxSessionEncodedChars) {
            return false;
        }
        // Encode never writes a raw separator inside a field, so a field count other than the fixed
        // eight is not this module's own value.  The loop stops as soon as it has one field too
        // many, so a hostile value cannot make the reader grow.
        std::vector<std::wstring> fields;
        std::size_t start = 0;
        while (true) {
            std::size_t const stop = text.find(L'|', start);
            fields.push_back(stop == std::wstring::npos
                ? text.substr(start)
                : text.substr(start, stop - start));
            if (stop == std::wstring::npos) {
                break;
            }
            start = stop + 1u;
            if (fields.size() > SessionCodecFields) {
                return false;
            }
        }
        if (fields.size() != static_cast<std::size_t>(SessionCodecFields)
            || fields[0] != L"v1") {
            return false;
        }
        // Everything lands in a local value first: a refusal part-way through must leave the caller's
        // session exactly as it was.
        SessionState restored;
        if (!UnescapeSessionField(fields[1], restored.query)
            || restored.query.size() > MaxSessionQueryChars) {
            return false;
        }
        std::wstring filterText;
        if (!UnescapeSessionField(fields[2], filterText)) {
            return false;
        }
        if (!filterText.empty()) {
            omni::ipc::SearchFilters filters;
            if (!DecodeSavedFilters(filterText, filters)) {
                return false;
            }
            SessionStep step;
            step.filters = std::move(filters);
            restored.steps.push_back(std::move(step));
        }
        std::uint32_t view = 0;
        std::uint32_t sort = 0;
        // The codec stores each enum's own index, so the limit below is not a guess: it is the
        // cardinality of both enums, asserted so that a fifth view or order has to come back here.
        static_assert(static_cast<std::uint32_t>(ViewMode::Timeline) == 3u,
            "the session codec writes the view index");
        static_assert(static_cast<std::uint32_t>(SortMode::Modified) == 3u,
            "the session codec writes the sort index");
        if (!ReadSessionEnum(fields[3], 4u, view) || !ReadSessionEnum(fields[4], 4u, sort)) {
            return false;
        }
        // Through the module's own mapping rather than a cast: the two helpers are what the rest of
        // the GUI uses, so a value the codec has never written cannot produce an enum the model does
        // not define even if the cardinality above ever changes.
        restored.view = ViewModeFromIndex(view);
        restored.sort = SortModeFromIndex(sort);
        if (!ReadSessionSigned(fields[5], restored.selectedId)) {
            return false;
        }
        if (fields[6] != L"0" && fields[6] != L"1") {
            return false;
        }
        restored.pinned = fields[6] == L"1";
        if (!UnescapeSessionField(fields[7], restored.selection.savedTitle)
            || restored.selection.savedTitle.size() > MaxSessionSavedTitleChars) {
            return false;
        }
        session = std::move(restored);
        return true;
    }

    namespace
    {
        // Parses one unsigned field of the layout codec.  Only ASCII digits, no leading zero
        // except the single "0", and the value has to stay inside `limit` -- which the callers
        // set to the largest value they can accept, so an oversized number is refused where it
        // is read rather than truncated into a width or an id (repo rules 6.4, 6.6).
        bool ReadDetailsNumber(std::wstring_view const text, std::uint32_t const limit,
            std::uint32_t& value)
        {
            if (text.empty() || text.size() > 10u) {
                return false;
            }
            if (text.size() > 1u && text[0] == L'0') {
                return false;
            }
            std::uint32_t parsed = 0;
            for (wchar_t const character : text) {
                if (character < L'0' || character > L'9') {
                    return false;
                }
                const std::uint32_t digit = static_cast<std::uint32_t>(character - L'0');
                // Checked before the subtraction below: an unsigned limit smaller than the digit
                // would otherwise wrap and let the value through.
                if (digit > limit || parsed > (limit - digit) / 10u) {
                    return false;
                }
                parsed = parsed * 10u + digit;
            }
            value = parsed;
            return true;
        }

        std::wstring_view SliceAfter(std::wstring_view& text, wchar_t const separator)
        {
            const std::size_t at = text.find(separator);
            std::wstring_view const head = at == std::wstring_view::npos
                ? text : text.substr(0, at);
            text = at == std::wstring_view::npos
                ? std::wstring_view{} : text.substr(at + 1u);
            return head;
        }
    }

    wchar_t const* DetailsColumnLabel(DetailsColumn const column)
    {
        switch (column) {
        case DetailsColumn::Kind: return L"类型";
        case DetailsColumn::Path: return L"路径";
        case DetailsColumn::Modified: return L"修改时间";
        case DetailsColumn::Size: return L"大小";
        case DetailsColumn::Source: return L"来源";
        case DetailsColumn::Duplicates: return L"重复";
        case DetailsColumn::Name:
        default: return L"名称";
        }
    }

    std::uint32_t DetailsColumnDefaultWidth(DetailsColumn const column)
    {
        switch (column) {
        case DetailsColumn::Kind: return 88u;
        case DetailsColumn::Path: return 360u;
        case DetailsColumn::Modified: return 140u;
        case DetailsColumn::Size: return 96u;
        case DetailsColumn::Source: return 148u;
        case DetailsColumn::Duplicates: return 72u;
        case DetailsColumn::Name:
        default: return 260u;
        }
    }

    bool DetailsColumnIsIdentity(DetailsColumn const column)
    {
        return column == DetailsColumn::Name;
    }

    bool DetailsColumnFromIndex(std::uint32_t const index, DetailsColumn& column)
    {
        if (index >= static_cast<std::uint32_t>(MaxDetailsColumns)) {
            return false;
        }
        column = static_cast<DetailsColumn>(index);
        return true;
    }

    std::optional<SortMode> DetailsColumnSort(DetailsColumn const column)
    {
        switch (column) {
        case DetailsColumn::Name: return SortMode::Name;
        case DetailsColumn::Size: return SortMode::Size;
        case DetailsColumn::Modified: return SortMode::Modified;
        // The remaining columns have no order the GUI computes over a batch, so doc 57.2 keeps
        // them out of immediate sorting instead of inventing a fourth SortMode here.
        default: return std::nullopt;
        }
    }

    std::vector<DetailsColumnView> DefaultDetailsLayout()
    {
        // Identity first, then the columns a comparison is actually made on, then the two a
        // person opens when they need them: the path is already under the title in the list
        // row, and a duplicate count of zero says nothing.
        struct Seed
        {
            DetailsColumn column;
            bool visible;
        };
        const Seed seeds[] = {
            { DetailsColumn::Name, true },
            { DetailsColumn::Kind, true },
            { DetailsColumn::Size, true },
            { DetailsColumn::Modified, true },
            { DetailsColumn::Source, true },
            { DetailsColumn::Path, false },
            { DetailsColumn::Duplicates, false },
        };
        std::vector<DetailsColumnView> layout;
        layout.reserve(std::size(seeds));
        for (Seed const& seed : seeds) {
            DetailsColumnView view;
            view.column = seed.column;
            view.width = DetailsColumnDefaultWidth(seed.column);
            view.visible = seed.visible;
            layout.push_back(view);
        }
        return layout;
    }

    std::wstring EncodeDetailsLayout(std::vector<DetailsColumnView> const& layout)
    {
        if (layout.size() != MaxDetailsColumns) {
            return std::wstring{};
        }
        std::wstring text{ L"d1:" };
        bool seen[MaxDetailsColumns]{};
        bool first = true;
        for (DetailsColumnView const& entry : layout) {
            const auto id = static_cast<std::uint32_t>(entry.column);
            if (id >= static_cast<std::uint32_t>(MaxDetailsColumns) || seen[id]) {
                return std::wstring{};
            }
            seen[id] = true;
            // A width the model cannot hand back would make the writer produce a value its own
            // reader refuses, so it is a reason to write nothing at all.
            if (entry.width < MinDetailsColumnWidth || entry.width > MaxDetailsColumnWidth) {
                return std::wstring{};
            }
            if (!first) {
                text += L";";
            }
            first = false;
            text += std::to_wstring(id);
            text += L":";
            text += std::to_wstring(entry.width);
            text += L":";
            text += entry.visible ? L"1" : L"0";
        }
        if (text.size() > MaxDetailsLayoutChars) {
            return std::wstring{};
        }
        return text;
    }

    bool DecodeDetailsLayout(std::wstring const& text, std::vector<DetailsColumnView>& layout)
    {
        std::wstring_view rest{ text };
        if (SliceAfter(rest, L':') != std::wstring_view{ L"d1" }) {
            return false;
        }
        std::vector<DetailsColumnView> restored;
        bool seen[MaxDetailsColumns]{};
        while (!rest.empty()) {
            const bool hasNext = rest.find(L';') != std::wstring_view::npos;
            std::wstring_view const field = SliceAfter(rest, L';');
            std::wstring_view entry{ field };
            std::wstring_view const idText = SliceAfter(entry, L':');
            std::wstring_view const widthText = SliceAfter(entry, L':');
            std::wstring_view const flagText = SliceAfter(entry, L':');
            if (!entry.empty()
                || (flagText != std::wstring_view{ L"0" }
                    && flagText != std::wstring_view{ L"1" })) {
                return false;
            }
            std::uint32_t id = 0;
            std::uint32_t width = 0;
            if (!ReadDetailsNumber(idText, static_cast<std::uint32_t>(MaxDetailsColumns) - 1u,
                    id)
                || !ReadDetailsNumber(widthText, MaxDetailsColumnWidth, width)) {
                return false;
            }
            if (seen[id] || restored.size() >= MaxDetailsColumns) {
                return false;
            }
            seen[id] = true;
            DetailsColumnView view;
            view.column = static_cast<DetailsColumn>(id);
            view.width = width;
            view.visible = flagText == L"1";
            restored.push_back(view);
            if (!hasNext) {
                break;
            }
            if (rest.empty()) {
                // "d1:0:260:1;" ends in a separator with no entry after it, which is not a value
                // Encode can produce.
                return false;
            }
        }
        if (restored.empty()) {
            return false;
        }
        // A value written by an older build, or hand-edited, may name fewer columns.  The ones it
        // does not name come back hidden in the canonical order rather than gone for good.
        for (DetailsColumnView const& seed : DefaultDetailsLayout()) {
            if (!seen[static_cast<std::size_t>(seed.column)]) {
                DetailsColumnView view;
                view.column = seed.column;
                view.width = DetailsColumnDefaultWidth(seed.column);
                view.visible = false;
                restored.push_back(view);
            }
        }
        // The identity column is the first slot by rule, and it is always rendered: a table a
        // decoded value had turned either of those inside out is repaired, not refused, because
        // the order of the other six is still information the person set.
        for (std::size_t index = 0; index < restored.size(); ++index) {
            if (restored[index].column == DetailsColumn::Name) {
                std::swap(restored[index], restored[0]);
                break;
            }
        }
        restored[0].visible = true;
        layout = std::move(restored);
        return true;
    }

    namespace
    {
        std::size_t FindDetailsColumn(
            std::vector<DetailsColumnView> const& layout, DetailsColumn const column)
        {
            for (std::size_t index = 0; index < layout.size(); ++index) {
                if (layout[index].column == column) {
                    return index;
                }
            }
            return layout.size();
        }
    }

    bool MoveDetailsColumn(
        std::vector<DetailsColumnView>& layout, DetailsColumn const column, bool const forward)
    {
        if (DetailsColumnIsIdentity(column)) {
            return false;
        }
        const std::size_t index = FindDetailsColumn(layout, column);
        if (index >= layout.size()) {
            return false;
        }
        const std::size_t target = forward ? index + 1u : index - 1u;
        if (index == 0u || (forward && target >= layout.size())) {
            // Index 0 is the identity slot, which nothing moves into; the last slot has nothing
            // after it.  Both are "already at the edge", not a failure to hide.
            return false;
        }
        if (DetailsColumnIsIdentity(layout[target].column)) {
            // Moving backwards would hand slot 0 to the neighbour and swap the identity column out
            // of the place the row renderer and the saved layout both assume for it.  A later start
            // repairs that silently, so the edit is refused where it happens instead.  The target is
            // in range here: the out-of-range case returned above.
            return false;
        }
        std::swap(layout[index], layout[target]);
        return true;
    }

    bool ResizeDetailsColumn(
        std::vector<DetailsColumnView>& layout, DetailsColumn const column, bool const wider)
    {
        // Unlike move and hide, resize accepts the identity column: the row renders it at an
        // explicit width, so wanting a narrower name cell is a legitimate request.
        const std::size_t index = FindDetailsColumn(layout, column);
        if (index >= layout.size()) {
            return false;
        }
        DetailsColumnView& entry = layout[index];
        if (!entry.visible) {
            // A hidden column has no width the person can see, so nudging it would change a
            // number that renders as nothing.  Show it first.
            return false;
        }
        if (entry.width < MinDetailsColumnWidth) {
            // A width a previous build wrote below today's floor is repaired on the first nudge
            // in either direction rather than staying unusable.
            entry.width = MinDetailsColumnWidth;
            return true;
        }
        if (wider) {
            if (entry.width >= MaxDetailsColumnWidth) {
                return false;
            }
            const std::uint64_t grown = static_cast<std::uint64_t>(entry.width)
                + DetailsColumnWidthStep;
            entry.width = grown > MaxDetailsColumnWidth
                ? MaxDetailsColumnWidth : static_cast<std::uint32_t>(grown);
            return true;
        }
        if (entry.width <= MinDetailsColumnWidth) {
            return false;
        }
        // Above: width > MinDetailsColumnWidth >= DetailsColumnWidthStep, so the subtraction
        // below cannot wrap.
        static_assert(MinDetailsColumnWidth > DetailsColumnWidthStep,
            "one step has to fit inside the floor for the narrowing subtraction to be safe");
        entry.width = entry.width - DetailsColumnWidthStep < MinDetailsColumnWidth
            ? MinDetailsColumnWidth : entry.width - DetailsColumnWidthStep;
        return true;
    }

    bool SetDetailsColumnVisible(
        std::vector<DetailsColumnView>& layout, DetailsColumn const column, bool const visible)
    {
        if (DetailsColumnIsIdentity(column)) {
            return false;
        }
        const std::size_t index = FindDetailsColumn(layout, column);
        if (index >= layout.size() || layout[index].visible == visible) {
            return false;
        }
        layout[index].visible = visible;
        return true;
    }

    std::optional<std::uint32_t> DetailsColumnSlot(
        std::vector<DetailsColumnView> const& layout, DetailsColumn const column)
    {
        const std::size_t index = FindDetailsColumn(layout, column);
        if (index >= layout.size()) {
            return std::nullopt;
        }
        return static_cast<std::uint32_t>(index);
    }

    std::uint32_t PackDetailsColumnCommand(
        DetailsColumn const column, DetailsColumnCommand const command)
    {
        const auto id = static_cast<std::uint32_t>(column);
        const auto op = static_cast<std::uint32_t>(command);
        // Both inputs come from this module's own enums, so the shifts cannot collide; the mask
        // keeps the packed value inside a uint32_t the XAML Tag can carry.
        return (id & 0xFFu) | ((op & 0xFFu) << 8);
    }

    bool UnpackDetailsColumnCommand(
        std::uint32_t const tag, DetailsColumn& column, DetailsColumnCommand& command)
    {
        if ((tag & 0xFFFF0000u) != 0u) {
            return false;
        }
        const std::uint32_t id = tag & 0xFFu;
        const std::uint32_t op = (tag >> 8u) & 0xFFu;
        if (id >= static_cast<std::uint32_t>(MaxDetailsColumns)
            || op >= MaxDetailsColumnCommands) {
            return false;
        }
        column = static_cast<DetailsColumn>(id);
        command = static_cast<DetailsColumnCommand>(op);
        return true;
    }

    std::wstring DetailsSourceLabel(
        std::wstring const& path, std::vector<omni::ipc::RootInfo> const& roots)
    {
        return ClampText(RootLabelForPath(path, roots), MaxFacetLabelChars);
    }

    NoMatchView EvaluateNoMatch(NoMatchInput const& input)
    {
        NoMatchView view;
        if (!input.answered || input.busy || input.matchedCount != 0 || !input.queryHasToken) {
            return view;
        }
        view.visible = true;
        // Doc 34: an index that has not caught up gets the sentence that explains the gap instead
        // of a bare "no match".  The affordances stay offered either way -- relaxing a filter is
        // worth trying against a partial index too -- and doc 34 asks for nothing else: the rows a
        // partial index already produced are kept because nothing here clears them.
        view.hint = input.indexReady ? NoMatchHint::NoMatch : NoMatchHint::IndexIncomplete;
        view.clearFiltersEnabled = input.filtersActive;
        view.relaxTimeEnabled = input.timeFilterActive;
        return view;
    }

    wchar_t const* NoMatchTitle()
    {
        return L"没有找到匹配内容";
    }

    wchar_t const* NoMatchHintLabel(NoMatchHint const hint)
    {
        switch (hint) {
        case NoMatchHint::NoMatch:
            return L"可以尝试清除筛选或放宽时间范围";
        case NoMatchHint::IndexIncomplete:
            return L"当前索引仍在完善，文档内容/图片理解尚未全部完成";
        default:
            return L"";
        }
    }

    bool TimeFilterIsActive(omni::ipc::SearchFilters const& filters)
    {
        return filters.modifiedAfterMs != 0u || filters.modifiedBeforeMs.has_value();
    }

    bool FiltersAreActive(omni::ipc::SearchFilters const& filters)
    {
        return !filters.extensions.empty() || !filters.kinds.empty()
            || (filters.rootId && *filters.rootId != 0u)
            || !filters.pathPrefix.empty()
            || TimeFilterIsActive(filters);
    }

    wchar_t const* GroupModeLabel(GroupMode const mode)
    {
        switch (mode) {
        case GroupMode::Kind: return L"类型";
        case GroupMode::Date: return L"时间";
        case GroupMode::Source: return L"来源";
        case GroupMode::ParentFolder: return L"上级文件夹";
        case GroupMode::ContentIdentity: return L"版本家族";
        case GroupMode::Tag: return L"标签";
        case GroupMode::None:
        default: return L"不分组";
        }
    }

    wchar_t const* GroupModeToken(GroupMode const mode)
    {
        switch (mode) {
        case GroupMode::Kind: return L"kind";
        case GroupMode::Date: return L"date";
        case GroupMode::Source: return L"source";
        case GroupMode::ParentFolder: return L"folder";
        case GroupMode::ContentIdentity: return L"identity";
        case GroupMode::Tag: return L"tag";
        case GroupMode::None:
        default: return L"none";
        }
    }

    GroupMode GroupModeFromToken(std::wstring const& token)
    {
        if (token == L"kind") {
            return GroupMode::Kind;
        }
        if (token == L"date") {
            return GroupMode::Date;
        }
        if (token == L"source") {
            return GroupMode::Source;
        }
        if (token == L"folder") {
            return GroupMode::ParentFolder;
        }
        if (token == L"identity") {
            return GroupMode::ContentIdentity;
        }
        if (token == L"tag") {
            return GroupMode::Tag;
        }
        return GroupMode::None;
    }

    std::uint32_t GroupModeIndex(GroupMode const mode)
    {
        switch (mode) {
        case GroupMode::Kind: return 1u;
        case GroupMode::Date: return 2u;
        case GroupMode::Source: return 3u;
        case GroupMode::ParentFolder: return 4u;
        case GroupMode::ContentIdentity: return 5u;
        case GroupMode::Tag: return 6u;
        case GroupMode::None:
        default: return 0u;
        }
    }

    GroupMode GroupModeFromIndex(std::uint32_t const index)
    {
        return index < GroupModeCount ? static_cast<GroupMode>(index) : GroupMode::None;
    }

    wchar_t const* GroupDateBucketLabel(std::uint32_t const bucket)
    {
        switch (bucket) {
        case GroupDateToday: return L"今天";
        case GroupDateWeek: return L"本周";
        case GroupDateMonth: return L"本月";
        case GroupDateYear: return L"本年";
        case GroupDateEarlier: return L"更早";
        case GroupDateUnknown: return L"时间未知";
        default: return L"";
        }
    }

    bool RecordGroupTag(GroupContext& context, std::wstring const& path, std::wstring const& label)
    {
        if (path.empty()) {
            return false;
        }
        for (GroupTagEntry& entry : context.tags) {
            if (entry.path == path) {
                entry.label = label;
                return true;
            }
        }
        if (context.tags.size() >= MaxGroupTagEntries) {
            return false;
        }
        context.tags.push_back(GroupTagEntry{ path, label });
        return true;
    }

    std::uint32_t DateGroupBucket(
        std::optional<std::uint64_t> const& modifiedMs, GroupContext const& context)
    {
        if (!modifiedMs) {
            return GroupDateUnknown;
        }
        std::optional<std::int64_t> const today = LocalDay(context.nowMs, context.offsetMinutes);
        std::optional<std::int64_t> const day = LocalDay(*modifiedMs, context.offsetMinutes);
        if (!today || !day) {
            // Without a usable clock there is no fact of the matter about what "today" is, so the
            // row is not filed under a calendar claim the GUI cannot support.
            return GroupDateUnknown;
        }
        if (*day >= *today) {
            // Clock skew puts a timestamp in the future; it joins today rather than vanishing.
            return GroupDateToday;
        }
        if (*day >= WeekStartDay(*today)) {
            return GroupDateWeek;
        }
        CivilDate const date = CivilFromDays(*day);
        CivilDate const now = CivilFromDays(*today);
        if (date.year == now.year && date.month == now.month) {
            return GroupDateMonth;
        }
        return date.year == now.year ? GroupDateYear : GroupDateEarlier;
    }

    std::optional<GroupKey> GroupKeyFor(
        omni::ipc::SearchResult const& hit, GroupMode const mode, GroupContext const& context)
    {
        if (mode == GroupMode::None) {
            return std::nullopt;
        }
        GroupKey key;
        switch (mode) {
        case GroupMode::Kind:
            key.label = hit.kind.empty()
                ? std::wstring(L"未知类型")
                : ClampText(hit.kind, MaxFacetLabelChars);
            key.token = GroupTokenKey(L"kind:", hit.kind);
            break;
        case GroupMode::Source:
        {
            // The same reading as the Details Source column and the REFINE source group, so the
            // three can never disagree about which scan location a row belongs to.  The token uses
            // the root id: it is exact, stable for the session, and two roots whose labels share a
            // prefix stay two groups.
            const std::int64_t rootId = ResolveRootId(hit.path, context.roots);
            key.label = DetailsSourceLabel(hit.path, context.roots);
            if (key.label.empty()) {
                key.label = L"未知来源";
            }
            key.token = L"source:";
            key.token += std::to_wstring(rootId);
            break;
        }
        case GroupMode::ParentFolder:
        {
            std::wstring const parent = ParentFolderLabel(hit.path);
            //  The header is display text; the token stays the physical parent so collapse
            //  state and filtering never depend on how the share is spelled on screen.
            key.label = parent.empty()
                ? std::wstring(L"未知位置")
                : ClampText(omni::platform::network::DisplayPathForUnc(parent),
                    MaxFacetLabelChars);
            key.token = GroupTokenKey(L"folder:", parent);
            break;
        }
        case GroupMode::Date:
        {
            const std::uint32_t bucket = DateGroupBucket(hit.indexedMtimeMs, context);
            key.label = GroupDateBucketLabel(bucket);
            // The bucket number, not its label: retranslating a header must not silently move the
            // collapse state a Session already stored.
            key.token = L"date:";
            key.token += std::to_wstring(bucket);
            break;
        }
        case GroupMode::ContentIdentity:
            if (hit.groupToken) {
                key.label = L"版本家族";
                key.token = L"identity:";
                key.token += HexToken(*hit.groupToken);
            }
            else {
                // No family token means the backend does not claim this file is a version of
                // anything, so it is its own family.  Folding every tokenless row into one header
                // would invent a relationship the index never asserted.
                key.label = L"独立文件";
                key.token = L"identity:alone:";
                key.token += std::to_wstring(hit.objectId);
            }
            break;
        case GroupMode::Tag:
            key.token = L"tag:unread";
            key.label = L"标签未读取";
            for (GroupTagEntry const& entry : context.tags) {
                if (entry.path != hit.path) {
                    continue;
                }
                if (entry.label.empty()) {
                    key.label = L"未标记";
                    key.token = L"tag:none";
                }
                else {
                    key.label = ClampText(entry.label, MaxFacetLabelChars);
                    key.token = GroupTokenKey(L"tag:", entry.label);
                }
                break;
            }
            break;
        case GroupMode::None:
        default:
            return std::nullopt;
        }
        return key;
    }

    std::wstring GroupCountLabel(std::size_t const count, bool const truncated)
    {
        std::wstring text;
        if (count < 20u) {
            text = std::to_wstring(count);
            if (truncated) {
                text.push_back(L'+');
            }
        }
        else if (count < 100u) {
            text = L"20+";
        }
        else {
            text = L"100+";
        }
        return text;
    }

    bool ToggleGroupCollapsed(std::vector<std::wstring>& collapsed, std::wstring const& token)
    {
        if (token.empty()) {
            return false;
        }
        for (std::size_t index = 0; index < collapsed.size(); ++index) {
            if (collapsed[index] == token) {
                collapsed.erase(collapsed.begin() + static_cast<std::ptrdiff_t>(index));
                return true;
            }
        }
        if (collapsed.size() >= MaxCollapsedGroups) {
            collapsed.erase(collapsed.begin());
        }
        collapsed.push_back(token);
        return true;
    }

    bool GroupIsCollapsed(std::vector<std::wstring> const& collapsed, std::wstring const& token)
    {
        if (token.empty()) {
            return false;
        }
        for (std::wstring const& entry : collapsed) {
            if (entry == token) {
                return true;
            }
        }
        return false;
    }

    // GroupModeFromIndex casts an index into the enum and GroupModeIndex maps it back, so both
    // depend on the ordinals being the ComboBox slot table.
    static_assert(static_cast<std::uint32_t>(GroupMode::None) == 0u
        && static_cast<std::uint32_t>(GroupMode::Tag) == GroupModeCount - 1u,
        "GroupMode ordinals are the grouping ComboBox slot table");

    GroupPlan BuildGroupPlan(
        std::vector<omni::ipc::SearchResult> const& rows,
        GroupMode const mode,
        std::vector<std::wstring> const& collapsed,
        GroupContext const& context,
        bool const truncated)
    {
        GroupPlan plan;
        if (mode == GroupMode::None) {
            plan.slots.reserve(rows.size());
            for (std::size_t index = 0; index < rows.size(); ++index) {
                GroupSlot slot;
                slot.row = index;
                plan.slots.push_back(slot);
            }
            return plan;
        }

        constexpr std::size_t noGroup = static_cast<std::size_t>(-1);
        struct GroupEntry
        {
            std::wstring token;
            std::wstring label;
            std::vector<std::size_t> members;
        };
        std::vector<GroupEntry> groups;
        std::size_t fold = noGroup;
        auto appendGroup = [&groups](std::wstring token, std::wstring label) {
            GroupEntry entry;
            entry.token = std::move(token);
            entry.label = std::move(label);
            groups.push_back(std::move(entry));
            return groups.size() - 1u;
        };

        for (std::size_t index = 0; index < rows.size(); ++index) {
            std::optional<GroupKey> const key = GroupKeyFor(rows[index], mode, context);
            std::size_t target = noGroup;
            if (key) {
                // Linear scan over a table capped at MaxGroupHeaders: the page is capped too, so
                // the grouping pass stays bounded and never sorts the answer.  The fold entry below
                // lives in the same table and is never found here, because every real token starts
                // with a mode prefix and the fold token does not.
                for (std::size_t group = 0; group < groups.size(); ++group) {
                    if (groups[group].token == key->token) {
                        target = group;
                        break;
                    }
                }
                if (target == noGroup && groups.size() < MaxGroupHeaders) {
                    target = appendGroup(key->token, key->label);
                }
            }
            if (target == noGroup) {
                // Past the header cap -- and for a mode value the model does not define, every row
                // -- one trailing fold keeps every row reachable.
                if (fold == noGroup) {
                    fold = appendGroup(L"group:other", L"其他分组");
                }
                target = fold;
            }
            groups[target].members.push_back(index);
        }

        if (rows.size() + groups.size() + 1u > rows.size()) {   // no wrap: size the table once
            plan.slots.reserve(rows.size() + groups.size() + 1u);
        }
        for (GroupEntry const& group : groups) {
            bool const hidden = GroupIsCollapsed(collapsed, group.token);
            GroupSlot header;
            header.header = true;
            header.label = group.label;
            header.token = group.token;
            header.collapsed = hidden;
            header.count = GroupCountLabel(group.members.size(), truncated);
            plan.slots.push_back(header);
            for (std::size_t const row : group.members) {
                if (hidden) {
                    plan.hiddenRows.push_back(row);
                    continue;
                }
                GroupSlot slot;
                slot.row = row;
                plan.slots.push_back(slot);
            }
        }
        return plan;
    }

    std::optional<std::size_t> GroupSlotRow(GroupPlan const& plan, std::size_t const slot)
    {
        if (slot >= plan.slots.size() || plan.slots[slot].header) {
            return std::nullopt;
        }
        return plan.slots[slot].row;
    }

    std::optional<std::size_t> GroupSlotForRow(GroupPlan const& plan, std::size_t const row)
    {
        for (std::size_t slot = 0; slot < plan.slots.size(); ++slot) {
            GroupSlot const& slotEntry = plan.slots[slot];
            if (!slotEntry.header && slotEntry.row == row) {
                return slot;
            }
        }
        return std::nullopt;
    }

    std::optional<std::size_t> FirstGroupBodySlot(GroupPlan const& plan)
    {
        for (std::size_t slot = 0; slot < plan.slots.size(); ++slot) {
            if (!plan.slots[slot].header) {
                return slot;
            }
        }
        return std::nullopt;
    }

    std::optional<std::size_t> GroupStepOffHeader(
        GroupPlan const& plan, std::size_t const entered, std::size_t const from)
    {
        if (entered >= plan.slots.size()) {
            return std::nullopt;
        }
        // A stale `from` -- a plan that has been rebuilt since -- carries no direction, and
        // GroupHeaderSlotRow is size_t(-1), so it is screened here rather than cast.
        std::int64_t previous = static_cast<std::int64_t>(entered);
        if (from < plan.slots.size()) {
            previous = static_cast<std::int64_t>(from);
        }
        const std::int64_t count = static_cast<std::int64_t>(plan.slots.size());
        const std::int64_t start = static_cast<std::int64_t>(entered);
        const std::int64_t direction = previous > start ? -1 : 1;
        for (std::int64_t index = start + direction; index >= 0 && index < count; index += direction) {
            if (!plan.slots[static_cast<std::size_t>(index)].header) {
                return static_cast<std::size_t>(index);
            }
        }
        return std::nullopt;
    }
}
