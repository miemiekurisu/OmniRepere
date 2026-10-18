#include "pch.h"
#include "insights/History.h"

#include <algorithm>
#include <limits>

namespace omni::insights
{
    namespace
    {
        // Persistence framing.  A payload that is not byte-for-byte this grammar is not ours, so
        // Decode refuses it instead of guessing.  Record lines are pipe-separated with the text
        // last: control characters are already excluded from record text, which is why no line can
        // be confused with a frame boundary and why no escaping layer has to be audited.
        constexpr std::wstring_view HistoryMagic{ L"OREH1\n" };
        constexpr std::size_t HistoryFieldCount = 6;
        // Continue is emitted with its own ceiling only, so the two numbers have to agree.
        static_assert(MaxContinueCandidates <= MaxRevisitItems,
            "the Continue cap has to stay inside the per-section cap");

        // Checked decimal parse over a field.  More than twenty digits cannot fit a u64 at all, so
        // a longer field is corrupt rather than large.
        bool HistoryDecimal(std::wstring_view field, std::uint64_t& value)
        {
            if (field.empty() || field.size() > 20) {
                return false;
            }
            std::uint64_t parsed = 0;
            for (wchar_t const ch : field) {
                if (ch < L'0' || ch > L'9') {
                    return false;
                }
                const std::uint64_t digit = static_cast<std::uint64_t>(ch - L'0');
                if (parsed > (std::numeric_limits<std::uint64_t>::max() - digit) / 10ull) {
                    return false;
                }
                parsed = parsed * 10ull + digit;
            }
            value = parsed;
            return true;
        }

        bool HistoryIsSpace(wchar_t ch)
        {
            return ch <= L' ' || ch == L'\u00a0' || ch == L'\u1680'
                || (ch >= L'\u2000' && ch <= L'\u200a') || ch == L'\u2028' || ch == L'\u2029'
                || ch == L'\u205f' || ch == L'\u3000';
        }

        std::wstring TrimHistoryText(std::wstring const& text)
        {
            std::size_t begin = 0;
            std::size_t end = text.size();
            while (begin < end && HistoryIsSpace(text[begin])) {
                ++begin;
            }
            while (end > begin && HistoryIsSpace(text[end - 1])) {
                --end;
            }
            return begin == 0 && end == text.size() ? text : text.substr(begin, end - begin);
        }

        // The six fields of one record line, with the separator already consumed for the first
        // five.  The text field keeps any remaining separator because keywords may contain one.
        bool HistorySplitFields(std::wstring_view line, std::wstring_view fields[HistoryFieldCount])
        {
            std::size_t cursor = 0;
            for (std::size_t index = 0; index + 1 < HistoryFieldCount; ++index) {
                const std::size_t found = line.find(L'|', cursor);
                if (found == std::wstring_view::npos) {
                    return false;
                }
                fields[index] = line.substr(cursor, found - cursor);
                cursor = found + 1;
            }
            fields[HistoryFieldCount - 1] = line.substr(cursor);
            return true;
        }

        bool HistoryIsFileKind(HistoryKind kind)
        {
            return kind == HistoryKind::Open || kind == HistoryKind::ResultChosen
                || kind == HistoryKind::Favorite;
        }

        // The merged view of one object across the file-shaped event kinds.
        struct FileRow
        {
            std::wstring text;
            HistoryKind kind{HistoryKind::Open};
            std::uint64_t lastUsedMs{};
            std::optional<std::uint64_t> modifiedMs;
            std::uint32_t uses{};
            bool pinned{};
        };

        // Group the file-shaped records by path: one document is one row, use counts add, and the
        // freshest timestamps win.  Grouping happens on a sorted copy so no hash container with
        // its own unexamined growth is needed here.
        std::vector<FileRow> MergeFileRows(std::vector<HistoryEntry> const& entries)
        {
            std::vector<HistoryEntry> files;
            files.reserve(entries.size() < MaxHistoryRecords ? entries.size() : MaxHistoryRecords);
            for (HistoryEntry const& entry : entries) {
                // Defensive bound: the store is capped, but this projection is public.
                if (files.size() == MaxHistoryRecords) {
                    break;
                }
                if (HistoryIsFileKind(entry.kind) && HistoryTextIsUsable(entry.text)) {
                    files.push_back(entry);
                }
            }
            std::sort(files.begin(), files.end(), [](HistoryEntry const& left, HistoryEntry const& right)
                { return left.text < right.text; });
            std::vector<FileRow> rows;
            for (HistoryEntry const& entry : files) {
                if (!rows.empty() && rows.back().text == entry.text) {
                    FileRow& row = rows.back();
                    if (entry.uses > std::numeric_limits<std::uint32_t>::max() - row.uses) {
                        row.uses = std::numeric_limits<std::uint32_t>::max();
                    } else {
                        row.uses += entry.uses;
                    }
                    if (entry.lastUsedMs > row.lastUsedMs) {
                        row.lastUsedMs = entry.lastUsedMs;
                        row.kind = entry.kind;
                    }
                    if (entry.modifiedMs && (!row.modifiedMs || *entry.modifiedMs > *row.modifiedMs)) {
                        row.modifiedMs = entry.modifiedMs;
                    }
                    row.pinned = row.pinned || entry.pinned;
                    continue;
                }
                FileRow row;
                row.text = entry.text;
                row.kind = entry.kind;
                row.lastUsedMs = entry.lastUsedMs;
                row.modifiedMs = entry.modifiedMs;
                row.uses = entry.uses;
                row.pinned = entry.pinned;
                rows.push_back(std::move(row));
            }
            return rows;
        }

        RevisitItem MakeHistoryItem(RevisitAction action, HistoryKind kind, std::wstring text,
            std::uint32_t uses, bool pinned, std::optional<std::uint64_t> stamp, std::uint64_t nowMs)
        {
            RevisitItem item;
            item.action = action;
            item.kind = kind;
            item.text = std::move(text);
            item.label = HistoryLabelFor(kind, item.text);
            item.uses = uses;
            item.pinned = pinned;
            std::wstring detail = FormatHistoryAge(stamp, nowMs);
            if (uses > 1u) {
                detail += L" · 用过 " + std::to_wstring(uses) + L" 次";
            }
            if (pinned) {
                detail += L" · 已固定";
            }
            item.detail = Clamp(detail, MaxHistoryDetailChars);
            return item;
        }

        void AppendHistorySection(RevisitModel& model, std::wstring title,
            std::vector<RevisitItem>&& items)
        {
            if (items.empty() || model.sections.size() == MaxRevisitSections) {
                return;
            }
            RevisitSection section;
            section.title = std::move(title);
            section.items = std::move(items);
            model.sections.push_back(std::move(section));
        }

        // Top-`limit` rows of a bounded window, kept sorted as they arrive.  Only pointers are
        // held, so no path is copied and no container grows past the section cap.
        std::vector<FileRow const*> PickFileRows(std::vector<FileRow> const& rows, std::size_t limit,
            bool (*keep)(FileRow const&), bool (*before)(FileRow const&, FileRow const&))
        {
            std::vector<FileRow const*> picked;
            for (FileRow const& row : rows) {
                if (keep && !keep(row)) {
                    continue;
                }
                std::size_t index = 0;
                while (index < picked.size() && !before(row, *picked[index])) {
                    ++index;
                }
                if (index >= limit) {
                    continue;
                }
                picked.insert(picked.begin() + static_cast<std::ptrdiff_t>(index), &row);
                if (picked.size() > limit) {
                    picked.pop_back();
                }
            }
            return picked;
        }
    }

    wchar_t HistoryKindCode(HistoryKind kind)
    {
        switch (kind) {
        case HistoryKind::Query:
            return L'q';
        case HistoryKind::Open:
            return L'o';
        case HistoryKind::Favorite:
            return L'f';
        case HistoryKind::ResultChosen:
            return L'c';
        case HistoryKind::ReQuery:
            return L'r';
        default:
            return L'?';
        }
    }

    bool HistoryKindFromCode(wchar_t code, HistoryKind& kind)
    {
        switch (code) {
        case L'q':
            kind = HistoryKind::Query;
            return true;
        case L'o':
            kind = HistoryKind::Open;
            return true;
        case L'f':
            kind = HistoryKind::Favorite;
            return true;
        case L'c':
            kind = HistoryKind::ResultChosen;
            return true;
        case L'r':
            kind = HistoryKind::ReQuery;
            return true;
        default:
            return false;
        }
    }

    bool HistoryKindIsStorable(HistoryKind kind)
    {
        // 'r' names an event that is folded into the query record it re-ran, so a payload carrying
        // it was not written by this class.
        return kind != HistoryKind::ReQuery;
    }

    bool HistoryTextIsUsable(std::wstring_view text)
    {
        if (text.empty() || text.size() > MaxHistoryTextChars) {
            return false;
        }
        for (wchar_t const ch : text) {
            // Control characters would break the line-oriented payload, and an unpaired surrogate
            // cannot be encoded for the wire at all.
            if (ch < 0x20 || ch == 0x7F) {
                return false;
            }
        }
        if (!Utf8Length(text)) {
            return false;
        }
        // All whitespace is the zero-query state (doc 75), and an all-whitespace path is not an
        // object, so neither is worth a record.
        return !IsBlankQuery(text);
    }

    std::optional<HistoryEntry> MakeHistoryEntry(HistoryKind kind, std::wstring const& text,
        std::uint64_t nowMs, std::optional<std::uint64_t> modifiedMs)
    {
        if (!HistoryKindIsStorable(kind)) {
            return std::nullopt;
        }
        const std::wstring trimmed = TrimHistoryText(text);
        if (!HistoryTextIsUsable(trimmed)) {
            return std::nullopt;
        }
        HistoryEntry entry;
        entry.kind = kind;
        entry.text = trimmed;
        entry.lastUsedMs = nowMs;
        entry.uses = 1u;
        // Doc 68: a favorite exists precisely to make something quick to revisit again, so it is
        // pinned from the moment it is recorded rather than needing a second gesture.
        entry.pinned = kind == HistoryKind::Favorite;
        entry.modifiedMs = modifiedMs;
        return entry;
    }

    bool HistoryEnabledFromSetting(std::wstring const& stored)
    {
        // Same convention as the other gui.* toggles: only an explicit "0" turns a feature off, so
        // a setting that was never written behaves like the documented default (on, local only).
        return stored != L"0";
    }

    std::uint32_t ParseHistoryRetentionDays(std::wstring const& stored)
    {
        std::uint64_t parsed = 0;
        if (!HistoryDecimal(std::wstring_view(stored), parsed)) {
            return DefaultHistoryRetentionDays;
        }
        if (parsed < MinHistoryRetentionDays) {
            return MinHistoryRetentionDays;
        }
        if (parsed > MaxHistoryRetentionDays) {
            return MaxHistoryRetentionDays;
        }
        return static_cast<std::uint32_t>(parsed);
    }

    std::wstring FormatHistoryAge(std::optional<std::uint64_t> lastUsedMs, std::uint64_t nowMs)
    {
        if (!lastUsedMs) {
            return L"时间未知";
        }
        // A stamp in the future is clock skew (or the same millisecond), not a negative age.
        if (*lastUsedMs >= nowMs) {
            return L"刚刚";
        }
        const std::uint64_t delta = nowMs - *lastUsedMs;
        if (delta < HistoryMinuteMs) {
            return L"刚刚";
        }
        if (delta < HistoryHourMs) {
            return std::to_wstring(delta / HistoryMinuteMs) + L" 分钟前";
        }
        if (delta < HistoryDayMs) {
            return std::to_wstring(delta / HistoryHourMs) + L" 小时前";
        }
        const std::uint64_t days = delta / HistoryDayMs;
        if (days < 30ull) {
            return std::to_wstring(days) + L" 天前";
        }
        const std::uint64_t months = days / 30ull;
        if (months < 12ull) {
            return std::to_wstring(months) + L" 个月前";
        }
        return L"1 年以上";
    }

    std::wstring HistoryLabelFor(HistoryKind kind, std::wstring const& text)
    {
        if (kind == HistoryKind::Query || text.empty()) {
            return Clamp(text, MaxHistoryLabelChars);
        }
        // Trailing separators are stripped before the leaf is taken, so a directory renders as its
        // own name instead of as an empty row.
        std::size_t end = text.size();
        while (end > 0 && (text[end - 1] == L'\\' || text[end - 1] == L'/')) {
            --end;
        }
        if (end == 0) {
            return Clamp(text, MaxHistoryLabelChars);
        }
        std::size_t cut = 0;
        for (std::size_t index = end; index > 0; --index) {
            if (text[index - 1] == L'\\' || text[index - 1] == L'/') {
                cut = index;
                break;
            }
        }
        return Clamp(text.substr(cut, end - cut), MaxHistoryLabelChars);
    }

    namespace
    {
        // `plane:argument`, split on the first colon.  Every rejection is a statement about the
        // handle rather than an error to report: an unknown or half-written plane simply names
        // nothing to continue, which is what a revisit row that no longer exists has to mean.
        bool SplitContinueHandle(std::wstring const& handle, wchar_t const* const plane,
            std::wstring_view& argument)
        {
            if (handle.empty() || handle.size() > MaxContinueHandleChars) {
                return false;
            }
            const std::wstring_view text{ handle };
            const std::wstring_view prefix{ plane };
            if (text.size() <= prefix.size() + 1 || text.compare(0, prefix.size(), prefix) != 0
                || text[prefix.size()] != L':') {
                return false;
            }
            argument = text.substr(prefix.size() + 1);
            return !argument.empty();
        }
    }

    std::wstring MakeSessionContinueHandle(std::size_t const position)
    {
        return std::wstring{ SessionContinuePlane } + L":" + std::to_wstring(position);
    }

    std::wstring MakeSavedContinueHandle(std::wstring const& title)
    {
        if (!HistoryTextIsUsable(title)) {
            return std::wstring{};
        }
        const std::wstring handle{ std::wstring{ SavedContinuePlane } + L":" + title };
        if (handle.size() > MaxContinueHandleChars) {
            return std::wstring{};
        }
        return handle;
    }

    bool SessionContinuePosition(std::wstring const& handle, std::size_t& position)
    {
        std::wstring_view argument;
        if (!SplitContinueHandle(handle, SessionContinuePlane, argument)) {
            return false;
        }
        std::size_t parsed = 0;
        for (wchar_t const digit : argument) {
            if (digit < L'0' || digit > L'9') {
                return false;
            }
            const std::size_t value = static_cast<std::size_t>(digit - L'0');
            if (parsed > (std::numeric_limits<std::size_t>::max() - value) / 10ull) {
                return false;
            }
            parsed = parsed * 10ull + value;
        }
        position = parsed;
        return true;
    }

    bool SavedContinueTitle(std::wstring const& handle, std::wstring& title)
    {
        std::wstring_view argument;
        if (!SplitContinueHandle(handle, SavedContinuePlane, argument)) {
            return false;
        }
        title.assign(argument.data(), argument.size());
        // Read back through the same rule that made the handle, so a payload cannot smuggle a
        // control character or an unpaired surrogate past the record grammar.
        return HistoryTextIsUsable(title);
    }

    RevisitModel BuildRevisit(std::vector<HistoryEntry> const& entries,
        std::vector<ContinueCandidate> const& resume, std::uint64_t nowMs, bool enabled)
    {
        RevisitModel model;
        if (!enabled) {
            model.disabled = true;
            // Doc 67: off means off.  The window keeps its ordinary empty state rather than showing
            // a revisit surface that is knowingly not collecting anything.
            return model;
        }

        // Continue first (doc 67: the unfinished Search Session or saved search the user was in).
        // A bounded newest-first reservoir rather than "the first eight that were not blank": the
        // caller is not required to hand over anything ordered, and a reservoir keeps the newest
        // eight whatever the input order is while still costing O(1) allocation per candidate.
        std::vector<ContinueCandidate> candidates;
        for (ContinueCandidate const& candidate : resume) {
            if (IsBlankQuery(candidate.handle) || IsBlankQuery(candidate.title)) {
                continue;
            }
            std::size_t index = 0;
            while (index < candidates.size() && candidates[index].lastUsedMs >= candidate.lastUsedMs) {
                ++index;
            }
            if (index >= MaxContinueCandidates) {
                continue;
            }
            candidates.insert(candidates.begin() + static_cast<std::ptrdiff_t>(index), candidate);
            if (candidates.size() > MaxContinueCandidates) {
                candidates.pop_back();
            }
        }
        std::vector<RevisitItem> continued;
        for (ContinueCandidate const& candidate : candidates) {
            RevisitItem item;
            item.action = RevisitAction::Resume;
            item.kind = HistoryKind::Query;
            item.text = Clamp(candidate.handle, MaxHistoryTextChars);
            item.label = Clamp(candidate.title, MaxHistoryLabelChars);
            // A Search Session tab and a saved search carry no timestamp at all, so their candidate
            // arrives with a zero stamp.  Zero is "no clock", not 1 January 1970: rendering it as an
            // age would state a fact the caller never asserted, so an absent clock says so.
            std::wstring detail = FormatHistoryAge(
                candidate.lastUsedMs == 0ull
                    ? std::optional<std::uint64_t>{}
                    : std::optional<std::uint64_t>{ candidate.lastUsedMs },
                nowMs);
            if (!candidate.detail.empty()) {
                // The caller's detail is clamped before it is concatenated, so a long description
                // cannot grow the row past the render budget.
                detail += L" · " + Clamp(candidate.detail, MaxHistoryDetailChars);
            }
            item.detail = Clamp(detail, MaxHistoryDetailChars);
            continued.push_back(std::move(item));
        }
        model.totalItems += candidates.size();
        AppendHistorySection(model, L"继续", std::move(continued));

        std::vector<FileRow> const rows = MergeFileRows(entries);
        std::vector<FileRow const*> const recent = PickFileRows(rows, MaxRevisitItems, nullptr,
            [](FileRow const& left, FileRow const& right) -> bool
            { return left.lastUsedMs > right.lastUsedMs; });
        std::vector<RevisitItem> recentItems;
        for (FileRow const* row : recent) {
            recentItems.push_back(MakeHistoryItem(RevisitAction::Open, row->kind, row->text,
                row->uses, row->pinned, row->lastUsedMs, nowMs));
        }
        model.totalItems += rows.size();
        AppendHistorySection(model, L"最近打开", std::move(recentItems));

        // Recent modified ranks by the object's own mtime, which is the only reading of doc 24 that
        // does not need a second pass over the index.
        std::size_t modifiedTotal{};
        for (FileRow const& row : rows) {
            if (row.modifiedMs) {
                ++modifiedTotal;
            }
        }
        std::vector<FileRow const*> const touched = PickFileRows(rows, MaxRevisitItems,
            [](FileRow const& row) -> bool { return static_cast<bool>(row.modifiedMs); },
            [](FileRow const& left, FileRow const& right) -> bool
            {
                if (!left.modifiedMs) {
                    return false;
                }
                if (!right.modifiedMs) {
                    return true;
                }
                return *left.modifiedMs > *right.modifiedMs;
            });
        std::vector<RevisitItem> modifiedItems;
        for (FileRow const* row : touched) {
            modifiedItems.push_back(MakeHistoryItem(RevisitAction::Open, row->kind, row->text,
                row->uses, row->pinned, row->modifiedMs, nowMs));
        }
        model.totalItems += modifiedTotal;
        AppendHistorySection(model, L"最近修改", std::move(modifiedItems));

        std::size_t frequentTotal{};
        for (FileRow const& row : rows) {
            if (row.uses >= FrequentHistoryUses) {
                ++frequentTotal;
            }
        }
        std::vector<FileRow const*> const hot = PickFileRows(rows, MaxRevisitItems,
            [](FileRow const& row) -> bool { return row.uses >= FrequentHistoryUses; },
            [](FileRow const& left, FileRow const& right) -> bool
            {
                if (left.uses != right.uses) {
                    return left.uses > right.uses;
                }
                return left.lastUsedMs > right.lastUsedMs;
            });
        std::vector<RevisitItem> hotItems;
        for (FileRow const* row : hot) {
            hotItems.push_back(MakeHistoryItem(RevisitAction::Open, row->kind, row->text, row->uses,
                row->pinned, row->lastUsedMs, nowMs));
        }
        model.totalItems += frequentTotal;
        AppendHistorySection(model, L"常用", std::move(hotItems));

        // Pinned.  Doc 67 lets the user pin objects and searches alike, so a pinned query joins the
        // pinned objects here instead of hiding in the keyword list.
        std::vector<FileRow const*> const pinnedRows = PickFileRows(rows, MaxRevisitItems,
            [](FileRow const& row) -> bool { return row.pinned; },
            [](FileRow const& left, FileRow const& right) -> bool
            { return left.lastUsedMs > right.lastUsedMs; });
        std::vector<HistoryEntry const*> pinnedQueries;
        for (HistoryEntry const& entry : entries) {
            if (pinnedQueries.size() == MaxRevisitItems) {
                break;
            }
            if (entry.kind == HistoryKind::Query && entry.pinned && HistoryTextIsUsable(entry.text)) {
                pinnedQueries.push_back(&entry);
            }
        }
        std::size_t pinnedTotal{};
        for (FileRow const& row : rows) {
            if (row.pinned) {
                ++pinnedTotal;
            }
        }
        for (HistoryEntry const& entry : entries) {
            if (entry.kind == HistoryKind::Query && entry.pinned && HistoryTextIsUsable(entry.text)) {
                ++pinnedTotal;
            }
        }
        model.totalItems += pinnedTotal;
        std::vector<RevisitItem> pinnedItems;
        for (FileRow const* row : pinnedRows) {
            pinnedItems.push_back(MakeHistoryItem(RevisitAction::Open, row->kind, row->text, row->uses,
                row->pinned, row->lastUsedMs, nowMs));
        }
        for (HistoryEntry const* entry : pinnedQueries) {
            pinnedItems.push_back(MakeHistoryItem(RevisitAction::Query, entry->kind, entry->text,
                entry->uses, entry->pinned, entry->lastUsedMs, nowMs));
        }
        if (pinnedItems.size() > MaxRevisitItems) {
            pinnedItems.resize(MaxRevisitItems);
        }
        AppendHistorySection(model, L"已固定", std::move(pinnedItems));

        // Recent queries, newest first, with ties broken by text so the order is reproducible.
        std::vector<HistoryEntry const*> queries;
        std::size_t queryTotal{};
        for (HistoryEntry const& entry : entries) {
            if (entry.kind != HistoryKind::Query || !HistoryTextIsUsable(entry.text) || entry.pinned) {
                continue;
            }
            ++queryTotal;
            if (queries.size() == MaxHistoryRecords) {
                // The count keeps going so the window can tell "nothing" from "more than shown";
                // the buffer it feeds stays capped.
                continue;
            }
            queries.push_back(&entry);
        }
        std::sort(queries.begin(), queries.end(),
            [](HistoryEntry const* left, HistoryEntry const* right)
            {
                if (left->lastUsedMs != right->lastUsedMs) {
                    return left->lastUsedMs > right->lastUsedMs;
                }
                return left->text < right->text;
            });
        model.totalItems += queryTotal;
        std::vector<RevisitItem> queryItems;
        for (HistoryEntry const* entry : queries) {
            if (queryItems.size() == MaxRevisitItems) {
                break;
            }
            // Pinned keywords were filtered out while collecting: they already have their row in
            // 已固定, and repeating one would cost another query the only slot it could have had.
            queryItems.push_back(MakeHistoryItem(RevisitAction::Query, entry->kind, entry->text,
                entry->uses, entry->pinned, entry->lastUsedMs, nowMs));
        }
        AppendHistorySection(model, L"最近搜索", std::move(queryItems));
        return model;
    }

    void HistoryStore::SetEnabled(bool enabled)
    {
        enabled_ = enabled;
        if (!enabled) {
            // Doc 67 lists "可关闭" beside "可清空" for a reason: a store that records nothing while
            // still holding everything the user ever touched is not what turning history off reads
            // as.  Forgetting here is also what makes the disabled state auditable in one line -- a
            // disabled store is always empty.
            entries_.clear();
        }
    }

    bool HistoryStore::Enabled() const
    {
        return enabled_;
    }

    void HistoryStore::SetRetentionDays(std::uint32_t days)
    {
        retentionDays_ = days < MinHistoryRetentionDays ? MinHistoryRetentionDays
            : (days > MaxHistoryRetentionDays ? MaxHistoryRetentionDays : days);
    }

    std::uint32_t HistoryStore::RetentionDays() const
    {
        return retentionDays_;
    }

    bool HistoryStore::Record(HistoryKind kind, std::wstring const& text, std::uint64_t nowMs,
        std::optional<std::uint64_t> modifiedMs)
    {
        if (!enabled_) {
            return false;
        }
        // Doc 42 lists re-query as an event of its own.  Storing it as one would claim the keywords
        // were typed twice as often as they were, so the event bumps the query record it re-ran and
        // creates that record when it is missing.
        HistoryKind stored = kind;
        if (kind == HistoryKind::ReQuery) {
            stored = HistoryKind::Query;
        }
        std::optional<HistoryEntry> made = MakeHistoryEntry(stored, text, nowMs, modifiedMs);
        if (!made) {
            return false;
        }
        for (std::size_t index = 0; index < entries_.size(); ++index) {
            if (entries_[index].kind != made->kind || entries_[index].text != made->text) {
                continue;
            }
            HistoryEntry& existing = entries_[index];
            // Saturation instead of wrap: a use count that overflowed would rank a well-loved
            // document below a brand new one.
            if (existing.uses < std::numeric_limits<std::uint32_t>::max()) {
                ++existing.uses;
            }
            existing.lastUsedMs = nowMs;
            if (modifiedMs) {
                existing.modifiedMs = modifiedMs;
            }
            // Recency order is the store invariant every projection relies on, so the record just
            // touched moves to the front.  The size does not change, hence no eviction here.
            HistoryEntry bumped = std::move(entries_[index]);
            entries_.erase(entries_.begin() + static_cast<std::ptrdiff_t>(index));
            entries_.insert(entries_.begin(), std::move(bumped));
            return true;
        }
        entries_.insert(entries_.begin(), std::move(*made));
        Evict();
        return true;
    }

    bool HistoryStore::TogglePin(std::wstring const& text, bool& pinned)
    {
        const std::wstring trimmed = TrimHistoryText(text);
        if (!HistoryTextIsUsable(trimmed)) {
            return false;
        }
        bool target = false;
        bool found = false;
        for (HistoryEntry const& entry : entries_) {
            if (entry.text == trimmed) {
                target = !entry.pinned;
                found = true;
                break;
            }
        }
        if (!found) {
            return false;
        }
        // One object, one pin state: every record sharing the path or keywords moves together,
        // otherwise a document could be pinned in 已固定 and unpinned in 常用.
        for (HistoryEntry& entry : entries_) {
            if (entry.text == trimmed) {
                entry.pinned = target;
            }
        }
        pinned = target;
        return true;
    }

    bool HistoryStore::IsPinned(std::wstring const& text) const
    {
        const std::wstring trimmed = TrimHistoryText(text);
        if (!HistoryTextIsUsable(trimmed)) {
            return false;
        }
        for (HistoryEntry const& entry : entries_) {
            if (entry.text == trimmed && entry.pinned) {
                return true;
            }
        }
        return false;
    }

    void HistoryStore::Prune(std::uint64_t nowMs)
    {
        // retentionDays_ is clamped to 3650, so the product cannot overflow; the checked form stays
        // so a future change to the ceiling cannot silently wrap the window into the past.
        const std::uint64_t days = static_cast<std::uint64_t>(retentionDays_);
        const std::uint64_t windowMs = days != 0
            && HistoryDayMs > std::numeric_limits<std::uint64_t>::max() / days
            ? std::numeric_limits<std::uint64_t>::max()
            : days * HistoryDayMs;
        std::erase_if(entries_, [nowMs, windowMs](HistoryEntry const& entry)
            {
                if (entry.pinned) {
                    // Pinned is a standing user request; retention expires observations, not
                    // decisions.
                    return false;
                }
                if (entry.lastUsedMs >= nowMs) {
                    // A current or future stamp means clock skew, which must not destroy records.
                    return false;
                }
                // Strictly greater keeps the boundary day, so a 90-day setting really means 90.
                return nowMs - entry.lastUsedMs > windowMs;
            });
        Evict();
    }

    void HistoryStore::Clear()
    {
        entries_.clear();
    }

    std::wstring HistoryStore::Encode() const
    {
        std::wstring payload{ HistoryMagic };
        payload += L"d";
        payload += std::to_wstring(retentionDays_);
        payload += L"\n";
        std::optional<std::size_t> used = Utf8Length(payload);
        if (!used) {
            return std::wstring{};
        }
        for (HistoryEntry const& entry : entries_) {
            // A record Decode would refuse is never written, which is what keeps the payload
            // self-consistent however the store was filled.
            if (!HistoryKindIsStorable(entry.kind) || !HistoryTextIsUsable(entry.text)) {
                continue;
            }
            std::wstring line{ L"r|" };
            line += HistoryKindCode(entry.kind);
            line += L'|';
            line += std::to_wstring(entry.uses);
            line += L'|';
            line += entry.pinned ? L'1' : L'0';
            line += L'|';
            line += std::to_wstring(entry.lastUsedMs);
            line += L'|';
            line += entry.modifiedMs ? std::to_wstring(*entry.modifiedMs) : L"0";
            line += L'|';
            line += entry.text;
            line += L'\n';
            const std::optional<std::size_t> added = Utf8Length(line);
            if (!added) {
                continue;
            }
            // The budget is counted in bytes because the setting value is limited in bytes.  Records
            // are newest first, so under pressure it is the oldest that drop off -- the same rule
            // the in-memory cap applies.
            if (*added > MaxHistoryPayloadBytes || *used > MaxHistoryPayloadBytes - *added) {
                break;
            }
            *used += *added;
            payload += line;
        }
        return payload;
    }

    bool HistoryStore::Decode(std::wstring const& payload)
    {
        // All-or-nothing on purpose.  History is derived convenience rather than user-authored
        // content, and a half-restored surface that quietly dropped the unreadable half is harder to
        // reason about than an honest empty one.
        entries_.clear();
        if (payload.size() < HistoryMagic.size()
            || payload.compare(0, HistoryMagic.size(), HistoryMagic) != 0) {
            return false;
        }
        const std::optional<std::size_t> bytes = Utf8Length(payload);
        if (!bytes || *bytes > MaxHistoryPayloadBytes) {
            return false;
        }
        std::size_t cursor = HistoryMagic.size();
        std::size_t end = payload.find(L'\n', cursor);
        if (end == std::wstring::npos) {
            return false;
        }
        std::wstring_view header(payload.data() + cursor, end - cursor);
        if (header.empty() || header.front() != L'd') {
            return false;
        }
        // A hand-edited retention value is clamped exactly the way the setter clamps it, rather than
        // trusted or treated as corruption.
        retentionDays_ = ParseHistoryRetentionDays(std::wstring(header.substr(1)));
        cursor = end + 1;
        std::vector<HistoryEntry> decoded;
        while (cursor < payload.size()) {
            end = payload.find(L'\n', cursor);
            if (end == std::wstring::npos) {
                // A record without its terminator is a truncated payload.
                return false;
            }
            std::wstring_view line(payload.data() + cursor, end - cursor);
            cursor = end + 1;
            if (line.size() < 4 || line[0] != L'r' || line[1] != L'|') {
                return false;
            }
            std::wstring_view fields[HistoryFieldCount];
            if (!HistorySplitFields(line.substr(2), fields)) {
                return false;
            }
            if (fields[0].size() != 1) {
                return false;
            }
            HistoryKind kind = HistoryKind::Query;
            if (!HistoryKindFromCode(fields[0][0], kind) || !HistoryKindIsStorable(kind)) {
                return false;
            }
            // Every numeric field gets its own variable and is copied out immediately: sharing one
            // scratch value across three fields silently hands the last parsed number to whichever
            // member is assigned next, which reads back as plausible corruption rather than a crash.
            std::uint64_t usesParsed = 0;
            std::uint64_t lastUsedParsed = 0;
            std::uint64_t modifiedParsed = 0;
            // uses is written by this class as a u32 and is never zero, so either violation is
            // corruption rather than an unusually enthusiastic record.
            if (!HistoryDecimal(fields[1], usesParsed)
                || usesParsed == 0
                || usesParsed > std::numeric_limits<std::uint32_t>::max()) {
                return false;
            }
            if (fields[2].size() != 1 || (fields[2][0] != L'0' && fields[2][0] != L'1')) {
                return false;
            }
            if (!HistoryDecimal(fields[3], lastUsedParsed)) {
                return false;
            }
            HistoryEntry entry;
            entry.kind = kind;
            entry.uses = static_cast<std::uint32_t>(usesParsed);
            entry.pinned = fields[2][0] == L'1';
            entry.lastUsedMs = lastUsedParsed;
            if (fields[4].size() == 1 && fields[4][0] == L'0') {
                entry.modifiedMs = std::nullopt;
            } else if (HistoryDecimal(fields[4], modifiedParsed) && modifiedParsed != 0) {
                entry.modifiedMs = modifiedParsed;
            } else {
                return false;
            }
            // The text field is last and keeps every remaining separator, so keywords containing a
            // pipe survive the round trip.
            if (!HistoryTextIsUsable(fields[5])) {
                return false;
            }
            entry.text = std::wstring(fields[5]);
            if (decoded.size() == MaxHistoryRecords) {
                // More records than the store may hold was not written by Encode.
                return false;
            }
            for (HistoryEntry const& prior : decoded) {
                if (prior.kind == entry.kind && prior.text == entry.text) {
                    // Two records for one key: reading it anyway would let the later copy silently
                    // win, which is the silent-fallback class this decoder exists to refuse.
                    return false;
                }
            }
            decoded.push_back(std::move(entry));
        }
        entries_ = std::move(decoded);
        return true;
    }

    void HistoryStore::Evict()
    {
        if (entries_.size() <= MaxHistoryRecords) {
            return;
        }
        // Unpinned records leave first, starting at the least recent end.  If the user pinned more
        // than the cap allows the oldest pinned record still leaves, because the point of a ceiling
        // is that it holds.
        for (std::size_t index = entries_.size();
            index > 0 && entries_.size() > MaxHistoryRecords; --index) {
            if (!entries_[index - 1].pinned) {
                entries_.erase(entries_.begin() + static_cast<std::ptrdiff_t>(index - 1));
            }
        }
        while (entries_.size() > MaxHistoryRecords) {
            entries_.pop_back();
        }
    }

    std::vector<HistoryEntry> const& HistoryStore::Entries() const
    {
        return entries_;
    }

    std::size_t HistoryStore::Size() const
    {
        return entries_.size();
    }
}
