#pragma once
// Query and open history, and the revisit surface built from it (doc 24, 42, 67).
//
// Same contract as the other insights modules: no XAML, no daemon, no window, everything
// total, and every collection bounded.  Corrupt or hostile stored data produces an empty
// store, never an exception and never an unbounded allocation.
//
// What the design document asks for, and therefore what this module does:
//   * doc 24: Quick Search stays a blank box at zero query; the revisit surface lives in Full
//     Search and offers Continue / Recent opened / Recent modified / Frequent / Pinned /
//     Recent queries.
//   * doc 42: the recordable events are query, open, favorite, result chosen and re-query.
//     dwell is deliberately absent -- measuring it needs a resident timer, and doc 42 forbids
//     resident high-frequency computation.  Personalisation here only makes a target easy to
//     reach again; it never assembles a recommendation feed.
//   * doc 67: local only, can be switched off, can be cleared, retention is configurable, and
//     nothing is ever synced.  Pinned entries outlive the retention sweep because the user
//     asked for them; the record cap stays hard either way.
#include "insights/Insights.h"

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace omni::insights
{
    // Hard bounds.  Section 1 of the repository instructions treats an unbounded collection as
    // a defect, so every container below has a documented ceiling and the persistence layer is
    // bounded in the same unit the wire uses (UTF-8 bytes, not UTF-16 units).
    inline constexpr std::size_t MaxHistoryRecords = 128;
    inline constexpr std::size_t MaxHistoryTextChars = 512;
    // The drop-oldest branch in Encode has to be reachable, so the budget sits below the worst
    // case a full store can produce: 128 records x (512 characters + 44 characters of framing)
    // is roughly 69 KB of ASCII and up to 200 KB of CJK.  32000 bytes is still far below the
    // daemon value limit, and it binds, so the drop path is real rather than decorative.
    inline constexpr std::size_t MaxHistoryPayloadBytes = 32000;
    inline constexpr std::size_t MaxHistoryLabelChars = 96;
    inline constexpr std::size_t MaxHistoryDetailChars = 160;
    inline constexpr std::size_t MaxContinueCandidates = 8;
    inline constexpr std::size_t MaxRevisitSections = 6;
    inline constexpr std::size_t MaxRevisitItems = 8;
    inline constexpr std::uint32_t DefaultHistoryRetentionDays = 90;
    inline constexpr std::uint32_t MinHistoryRetentionDays = 1;
    inline constexpr std::uint32_t MaxHistoryRetentionDays = 3650;
    // Doc 67 describes Frequent as "高频打开且近期仍活跃".  "近期" is the retention window the
    // store already enforces, so the only extra rule here is the use count.
    inline constexpr std::uint32_t FrequentHistoryUses = 3;
    inline constexpr std::uint64_t HistoryMinuteMs = 60000ull;
    inline constexpr std::uint64_t HistoryHourMs = 3600000ull;
    inline constexpr std::uint64_t HistoryDayMs = 86400000ull;

    // The events doc 42 allows the GUI to record.  ReQuery is an event and never a stored record
    // kind: re-running a query bumps the query record it re-ran, so the store cannot fill up
    // with two entries for the same keywords.
    enum class HistoryKind : std::uint8_t
    {
        Query,
        Open,
        Favorite,
        ResultChosen,
        ReQuery,
    };

    // One remembered object.  A record is keyed by (kind, text), where text is either the query
    // keywords the user typed or the absolute path of the object they touched.
    struct HistoryEntry
    {
        HistoryKind kind{HistoryKind::Query};
        std::wstring text;
        std::uint64_t lastUsedMs{};
        std::uint32_t uses{1u};
        bool pinned{};
        // The object's own modification time when it was known, which is what makes the doc 24
        // "Recent modified" section possible without querying the index again.
        std::optional<std::uint64_t> modifiedMs;
    };

    // Single-character wire codes.  'r' names the re-query event and is deliberately not
    // storable, so HistoryKindFromCode and HistoryKindIsStorable differ on purpose.
    wchar_t HistoryKindCode(HistoryKind kind);
    bool HistoryKindFromCode(wchar_t code, HistoryKind& kind);
    bool HistoryKindIsStorable(HistoryKind kind);

    // Text a record is allowed to hold: non-blank, at most MaxHistoryTextChars, and free of
    // every control character.  Rejecting tab and newline is what lets the persistence format
    // be line-oriented without an escaping layer to audit; internal spaces stay untouched
    // because multi-word queries are the normal case.
    bool HistoryTextIsUsable(std::wstring_view text);

    // Trimmed, validated constructor for a record.  nullopt means "not worth remembering", and
    // the caller drops it -- a path is never clamped, because half a path is a different object.
    std::optional<HistoryEntry> MakeHistoryEntry(HistoryKind kind, std::wstring const& text,
        std::uint64_t nowMs, std::optional<std::uint64_t> modifiedMs = std::nullopt);

    // Settings-plane helpers.  The daemon stores a setting as free text, so both helpers are
    // total: blank or garbage falls back to the documented default, an out-of-range retention
    // is clamped rather than trusted.
    bool HistoryEnabledFromSetting(std::wstring const& stored);
    std::uint32_t ParseHistoryRetentionDays(std::wstring const& stored);

    // Relative age rendering for a revisit row ("刚刚", "5 分钟前", "3 天前", "1 年以上").
    // Integer arithmetic only, no calendar, and a future timestamp (clock skew) renders as 刚刚.
    std::wstring FormatHistoryAge(std::optional<std::uint64_t> lastUsedMs, std::uint64_t nowMs);

    // The name shown for a record: the keywords themselves for a query, the file name for a
    // path.  Clamped to MaxHistoryLabelChars because it is rendered in a narrow row.
    std::wstring HistoryLabelFor(HistoryKind kind, std::wstring const& text);

    // Doc 67 "Continue" input.  An unfinished Search Session and a saved search both live
    // outside this module, so the window hands over what it knows and this module only orders,
    // clamps and renders it.
    struct ContinueCandidate
    {
        // Opaque to this module: the window encodes its own handle ("session:3", "saved:12") and
        // reads it back unchanged, so the projection stays free of Search Session identities.
        std::wstring handle;
        std::wstring title;
        std::wstring detail;
        std::uint64_t lastUsedMs{};
    };

    // Doc 67 Continue handles.  A Continue row names something that lives outside this module --
    // a Search Session tab or a saved search -- so the window encodes what it knows and the revisit
    // row carries the handle through untouched.  The grammar lives here for three reasons: the
    // projection stays free of Search Session identities, a hand-edited stored payload cannot
    // address a tab the window does not have, and the split is executable without a window.
    // 512 is MaxHistoryTextChars on purpose: a saved title at the record cap already overflows the
    // handle, so the refusal below is a branch the tests can reach rather than decoration.
    inline constexpr std::size_t MaxContinueHandleChars = MaxHistoryTextChars;
    inline constexpr wchar_t const SessionContinuePlane[] = L"session";
    inline constexpr wchar_t const SavedContinuePlane[] = L"saved";

    // `session:<position>` and `saved:<title>`.  A blank title has nothing to continue and a title
    // that would not survive the handle cap produces an empty string rather than a truncated one --
    // half a title names a different definition, or none.
    std::wstring MakeSessionContinueHandle(std::size_t position);
    std::wstring MakeSavedContinueHandle(std::wstring const& title);
    // True only for a handle this module would itself have written.  A saved title may contain a
    // colon, so the split is on the first one; the session plane accepts digits alone, which is what
    // stops a stored "session:1x" from resolving to tab 1.  Both accumulate with checked arithmetic
    // so a nine-digit tab index is corruption rather than a wrapped position.
    bool SessionContinuePosition(std::wstring const& handle, std::size_t& position);
    bool SavedContinueTitle(std::wstring const& handle, std::wstring& title);

    // What the window does when the user picks a revisit row.  Continue rows are neither a query
    // nor a path, so the action is carried separately from the recorded event kind.
    enum class RevisitAction : std::uint8_t
    {
        Query,
        Open,
        Resume,
    };

    // One actionable revisit row.
    struct RevisitItem
    {
        RevisitAction action{RevisitAction::Query};
        HistoryKind kind{HistoryKind::Query};
        std::wstring text;
        std::wstring label;
        std::wstring detail;
        std::uint32_t uses{};
        bool pinned{};
    };

    struct RevisitSection
    {
        std::wstring title;
        std::vector<RevisitItem> items;
    };

    struct RevisitModel
    {
        std::vector<RevisitSection> sections;
        bool disabled{};
        // What the sections would hold before the per-section caps were applied.  A document that
        // qualifies for several sections is counted once per section, which is what makes the
        // number the sum of the uncapped section sizes; the window uses it to tell an empty history
        // from one that merely has more rows than the caps can show.
        std::size_t totalItems{};
    };

    // The doc 24 revisit projection.  Only sections that have something to show are returned --
    // six empty headings at zero query is noise, and the window already has an empty state that
    // explains itself.  File rows merge across the file-shaped kinds by path so one document
    // does not appear three times, uses add up, and the freshest timestamps win.
    RevisitModel BuildRevisit(std::vector<HistoryEntry> const& entries,
        std::vector<ContinueCandidate> const& resume, std::uint64_t nowMs, bool enabled);

    // The bounded, local history store.  Recency order is maintained by the store, so every
    // projection is a scan of at most MaxHistoryRecords entries.
    class HistoryStore
    {
    public:
        void SetEnabled(bool enabled);
        bool Enabled() const;
        void SetRetentionDays(std::uint32_t days);
        std::uint32_t RetentionDays() const;

        // Records one event.  False means "nothing was remembered": history is off, or the text
        // is not worth keeping.  A repeat bumps and refreshes instead of duplicating.
        bool Record(HistoryKind kind, std::wstring const& text, std::uint64_t nowMs,
            std::optional<std::uint64_t> modifiedMs = std::nullopt);
        // Pin state is per object, not per event kind, so this touches every record that shares
        // the text.  False means the store never heard of that object.
        bool TogglePin(std::wstring const& text, bool& pinned);
        bool IsPinned(std::wstring const& text) const;
        // Drops unpinned records older than the retention window and enforces the record cap.
        void Prune(std::uint64_t nowMs);
        void Clear();

        // The settings-plane payload.  Encode never exceeds MaxHistoryPayloadBytes and never
        // emits a payload Decode rejects; when the budget is tight the oldest records are the
        // ones that do not make it, which is the same rule the in-memory cap applies.
        std::wstring Encode() const;
        bool Decode(std::wstring const& payload);

        std::vector<HistoryEntry> const& Entries() const;
        std::size_t Size() const;

    private:
        void Evict();

        std::vector<HistoryEntry> entries_;
        bool enabled_{true};
        std::uint32_t retentionDays_{DefaultHistoryRetentionDays};
    };
}
