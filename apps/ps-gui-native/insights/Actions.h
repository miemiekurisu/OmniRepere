#pragma once
// Doc 65 / 76: the Unified Action Panel.
//
// Every object action the product offers is discovered through one panel, so the row set is
// derived from the object plus the capabilities the platform actually reports: an action that
// cannot run does not occupy a row (76).  Like the rest of insights/ this file depends on
// nothing but the standard library and the IPC model, which keeps the whole routing table
// reviewable line by line and executable by the native probe without a window, a daemon or a
// shell call.  Every function is total and every output is bounded.
#include "ipc/SearchClient.h"

#include <cstdint>
#include <string>
#include <vector>

namespace omni::insights
{
    // Hard bounds (repo rule 1: an unbounded list is a defect).  The panel is an overlay inside
    // the result column, so the row list is capped at one screen of scrolling, the filter box is
    // capped by its own MaxLength, and the choices list is capped independently because the
    // daemon has no bound on how many Collections a user may have created.
    inline constexpr std::size_t MaxActionRows = 32;
    inline constexpr std::size_t MaxActionChoices = 64;
    inline constexpr std::size_t MaxActionFilterChars = 64;
    inline constexpr std::size_t MaxActionLabelChars = 64;
    inline constexpr std::size_t MaxActionDetailChars = 160;
    // Wire limits the panel respects before it sends anything (messages.rs MAX_FILE_TAG_LEN and
    // MAX_LABEL_LEN).  Refusing here turns a doomed request into an inline hint instead of a
    // daemon round-trip that can only answer with an error code.
    inline constexpr std::size_t MaxTagBytes = 128;
    inline constexpr std::size_t MaxCollectionTitleBytes = 256;

    enum class PanelAction : std::uint8_t
    {
        Open,
        PlayFromHit,
        QuickLook,
        Reveal,
        CopyPath,
        CopyName,
        CopyMatch,
        FindSimilar,
        SearchFolder,
        SearchSameDate,
        ShowDuplicates,
        Favorite,
        AddToCollection,
        AddTag,
        RemoveTag,
        OpenWith,
        Properties,
        SystemMenu,
        // Doc 66 file operations, appended so that no existing value changes number.  A row only
        // exists when platform::ShellService reports the capability behind it, so a platform that
        // cannot do something is not represented by a row that would fail.
        Rename,
        CopyTo,
        MoveTo,
        Recycle,
        Shortcut,
    };

    // Doc 76 draws four bands separated by rules.  The band is the only layout information the
    // view needs: it inserts a separator when the band changes.
    enum class ActionGroup : std::uint8_t
    {
        Open,
        Discover,
        Personal,
        System,
    };

    // What activating the row still needs from the user.
    enum class ActionInput : std::uint8_t
    {
        None,
        Choices,
        Tag,
        // Rename: the row does not act, it opens the panel's own text entry so the name can be
        // checked by CheckFileName before anything touches the volume (doc 66).
        Name,
    };

    // The object the panel is about.  Everything here comes from a SearchResult plus the
    // personal-plane snapshot the window already loaded: deciding what to show never opens a
    // file, never stat()s a path and never queries the daemon.
    struct ActionSubject
    {
        std::wstring kind;
        std::wstring name;
        std::wstring path;
        std::uint16_t duplicates{};
        // Doc 35 / 66: an offline source disables the actions that would have to read the file.
        bool offline{};
        bool favorite{};
        // True when the hit itself is a directory (65 "文件夹：Search within").
        bool directory{};
        bool hasMatchEvidence{};
        // Doc 65 "Search Same Date" needs a date to scope a search to; a hit with no indexed
        // mtime gets no row.
        bool hasDate{};
        // The strongest matched position inside a media object, when the hit has one.
        std::optional<std::uint32_t> timestampSeconds;
        std::vector<std::wstring> tags;
        // Doc 64: how many objects the action applies to.  0 means "the one row the panel was
        // opened from", so a lone object never gets a label reading "1 项".  The view clamps this
        // to MaxOperationTargets; the panel only uses it for labels and for the one-object rule a
        // rename carries.
        std::uint16_t selectionCount{};
        // The volume refuses writes -- a read-only share, a protected folder.  Doc 66 asks for a
        // disabled action with a reason; the panel's version of that is no row at all, because a
        // row that cannot run is a click that can only fail.
        bool readOnly{};
        // Capability answers from platform::ShellService::Capabilities().  The panel omits a row
        // instead of faking it (50 #13).
        bool canOpen{};
        bool canOpenWith{};
        bool canProperties{};
        bool canReveal{};
        bool canSystemMenu{};
        bool canRename{};
        bool canCopy{};
        bool canMove{};
        bool canRecycle{};
        bool canShortcut{};
    };

    struct ActionRow
    {
        PanelAction action{ PanelAction::Open };
        ActionGroup group{ ActionGroup::Open };
        std::wstring label;
        // Second line: the concrete target, e.g. the folder a search would be scoped to.
        std::wstring detail;
        // Filter vocabulary (65 "type to filter actions").  Lower-case ASCII words, never shown.
        std::wstring keywords;
        ActionInput input{ ActionInput::None };
        // Payload the view hands back on activation: the tag name for RemoveTag.
        std::wstring argument;
    };

    // One entry of the Add-to-Collection choice list (25.2 / 68).
    struct CollectionChoice
    {
        std::int64_t id{};
        std::wstring label;
        // The file is already in this Collection, so activating it removes instead of adds.
        bool member{};
        // The synthetic "create and add" row; id stays 0 because no row exists yet.
        bool createNew{};
    };

    // The whole panel for one object, in doc 76 band order, unavailable actions absent, capped at
    // MaxActionRows.  A subject with no path and no capability yields an empty list, which the
    // window renders as "no actions" rather than a panel of dead rows.
    std::vector<ActionRow> BuildActionRows(ActionSubject const& subject);

    // Doc 65: the filter is whitespace-separated and every token has to match, so "copy path"
    // narrows instead of widening.  A token matches when it is a case-insensitive substring of
    // the label or of the keywords.  A blank filter keeps every row.  Never grows the input.
    std::vector<ActionRow> FilterActionRows(std::vector<ActionRow> const& rows,
        std::wstring const& filter);

    // Doc 76 header line: Actions for "name", clamped to the crumb budget.
    std::wstring ActionPanelHeader(std::wstring const& name);

    // Doc 66: the reason the open family disappears for an offline source, shown instead of
    // leaving the user to guess why a row is missing.
    wchar_t const* ActionOfflineHint();

    // Doc 66: 网络盘离线/只读时动作禁用并说明原因.  A read-only volume hides rename, move and the
    // Recycle Bin, so the line under the list names the volume as the reason rather than leaving a
    // shorter list to be explained by guesswork.
    wchar_t const* ActionReadOnlyHint();

    // A tag draft is normalised before it is sent: the daemon stores what it is given, so an
    // untrimmed "报告 " would create a second tag next to "报告".  Unpaired surrogates are
    // refused because the IPC frame encoder rejects them (WC_ERR_INVALID_CHARS).
    enum class TagDraftState : std::uint8_t
    {
        Ok,
        Blank,
        TooLong,
        InvalidUnicode,
    };
    TagDraftState NormalizeTagDraft(std::wstring const& draft, std::wstring& normalized);

    // The daemon requires a non-empty Collection title (validate_positive_id / EmptyTitle) and
    // caps it at MAX_LABEL_LEN bytes.
    bool CollectionTitleIsUsable(std::wstring const& title);

    // The daemon stores a title exactly as it is given, so a draft is trimmed before it is sent
    // for the same reason a tag is: an untrimmed draft would create a second Collection next to
    // the one the user already has.  True means `normalized` holds what may be sent.
    bool NormalizeCollectionTitle(std::wstring const& draft, std::wstring& normalized);

    // Member state is shown in the same slot as the count so one glance says what pressing
    // Enter would do: add, or remove.
    std::wstring CollectionChoiceLabel(std::wstring const& title, std::int64_t memberCount,
        bool member);

    // Choices are the union of every Collection (so the user can reach a new one) with the ones
    // this file is already in marked, filtered the same way as the rows and capped.  Entries with
    // an unusable title are dropped rather than sent.
    std::vector<CollectionChoice> BuildCollectionChoices(
        std::vector<omni::ipc::CollectionInfo> const& all,
        std::vector<omni::ipc::CollectionInfo> const& mine,
        std::wstring const& filter);

    // The synthetic last choice.  An empty draft still has to say what it does, because the user
    // can activate it before typing a title.
    std::wstring CreateCollectionLabel(std::wstring const& draft);
}