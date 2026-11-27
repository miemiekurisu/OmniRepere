#pragma once
// KI-2026-11-14-02/03: which physical files a duplicate-group menu command may delete.
//
// The window already knows the group as a set of physical locations: the parent row names one and
// an expanded group names the rest.  The shell call must never be handed "the same content" as a
// single idea -- doc 13.6/doc 66 -- so this module turns one menu choice plus the known locations
// into a bounded, deduplicated list of real paths, or into a refusal that says why it cannot be
// done safely.
//
// Three rules matter more than the happy path:
//   * a search reply carries only a handful of samples, so the group it names is not a census.  A
//     batch delete is allowed only after the window asked the engine to enumerate the group for
//     this exact token and the answer arrived (expansionComplete).
//   * a group at the engine's storage ceiling is a FLOOR ("at least 64 additional copies"), not a
//     census, so a batch delete that claims to remove "all" would silently leave locations behind.
//     Both batch verbs are refused there; only "delete this one file" stays available.
//   * the parent row's path and the expanded child paths must not be counted twice.  The caller
//     may hand in both, so identity is the caller-normalised key, never the raw path casing.
//
// Like the rest of insights/: no XAML, no window, no daemon, no filesystem.  Every function is
// total and every output is bounded by kMaxDuplicateActionLocations.
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace omni::insights::duplicates
{
    // The engine stores at most this many members of one content group and reports the count as a
    // floor past it (crates/ps-ipc/src/messages.rs, CONTENT_GROUP_MAX_MEMBERS).
    inline constexpr std::size_t kMaxDuplicateActionLocations = 64;
    // A hostile or buggy caller may hand in far more rows than the engine can produce.  Refusing
    // past this bound costs one comparison and keeps the dedupe loop off an unbounded input.
    inline constexpr std::size_t kMaxDuplicateActionInputs = 128;
    inline constexpr std::size_t kMaxDuplicateActionRefusalChars = 160;

    enum class DuplicateAction : std::uint8_t
    {
        // Every known location except the one the menu was opened on.
        DeleteOtherCopies,
        // Every known location, including the current one.
        DeleteAllCopies,
        // The one physical file the menu was opened on.
        DeleteCurrent,
    };

    // A content group and a similarity group are presented and operated identically, but they are
    // not the same thing: duplicate members are one file content at several paths, while similar
    // members are distinct files.  The kind only selects wording and the census path -- every
    // safety rule below applies to both.
    enum class DuplicateGroupKind : std::uint8_t
    {
        None,
        Duplicate,
        Similar,
    };

    // One physical location.  `key` is the caller's normalized path identity; this header stays
    // free of platform path rules so Windows and POSIX callers can share it.
    struct DuplicateLocation
    {
        std::wstring path;
        std::wstring key;
    };

    struct DuplicateActionInput
    {
        DuplicateAction action{ DuplicateAction::DeleteCurrent };
        // Which kind of group the menu was opened on.  Selects wording and the census route only.
        DuplicateGroupKind kind{ DuplicateGroupKind::None };
        // The physical path the menu was opened on.  For the group verbs this is the row that
        // opened the menu, which is one of `locations`.
        std::wstring currentPath;
        // The caller-normalised identity of currentPath.  Kept separate for the same reason
        // DuplicateLocation carries `key`: platform path rules never enter this header.
        std::wstring currentKey;
        // All known physical locations, parent row included.  May be empty when the caller only
        // got the token; the plan then refuses instead of guessing.
        std::vector<DuplicateLocation> locations;
        // Physical locations the engine reports for the group, the parent row included: the wire
        // `duplicates` count plus one.  Zero when the caller only got a token.
        std::size_t declaredTotal{ 0 };
        // True when the wire said the group is at its storage ceiling.  The known set is a floor.
        bool groupSaturated{ false };
        // True when the window has asked the engine to enumerate this group for the token the
        // menu captured and the answer arrived.  Without it `locations` is only the sample list
        // from the search reply, and a batch verb would miss every copy the wire did not carry.
        bool expansionComplete{ false };
    };

    struct DuplicateActionPlan
    {
        // The command may be executed after confirmation.
        bool allowed{ false };
        DuplicateAction action{ DuplicateAction::DeleteCurrent };
        // Echoed from the input so the confirmation dialog can name the right kind.
        DuplicateGroupKind kind{ DuplicateGroupKind::None };
        // Deduplicated, original-cased paths in caller order.  Empty exactly when !allowed.
        std::vector<DuplicateLocation> targets;
        // Bounded operator text; empty exactly when allowed.
        std::wstring refusal;
        // The caller handed in more locations than the action can name.
        bool truncated{ false };
        // Distinct known locations, after dedupe and after the input bound.
        std::size_t knownLocations{ 0 };
        // The verb is refused only because the group census has not arrived yet.  The caller may
        // ask the engine for it and run the same verb against the completed snapshot; any other
        // refusal (foreign group, saturated group, corrupt input) must not be retried this way.
        // Only Duplicate groups have an engine-side token census; similar groups are enumerated by
        // the query service and never set this.
        bool needsCensus{ false };
        // The known list provably covers the whole group, so a batch verb may name every member.
        // False for a sample-only list, a saturated group, or a list that disagrees with the
        // engine's census.
        bool knownComplete{ false };
    };

    // Identity an empty key falls back to the path, matching ChildLocations: a sample with no key
    // is still one location, and two samples with the same path are still one file.
    std::wstring DuplicateLocationKey(DuplicateLocation const& location);

    // The total plan function.  Executable from the native probe without a window or a daemon:
    //   - unknown / empty group:               refused
    //   - current file not in the group:       refused
    //   - "delete other copies" with 1 file:   refused (nothing to delete)
    //   - saturated group + batch verb:        refused (cannot claim completeness)
    //   - batch verb before the group was enumerated for this token: refused
    //   - known list shorter than the engine census: refused for a batch verb
    //   - more than kMaxDuplicateActionLocations: truncated, batch verbs refused
    DuplicateActionPlan PlanDuplicateAction(DuplicateActionInput const& input);
}
