#pragma once
// Full Search window presentation models (doc 6.2, 14, 53, 57, 59, 62, 63, 75).
//
// Like insights/Insights.h, this module depends on nothing but the standard library and the
// IPC data model, so every rule the Full Search window applies is reviewable line by line and
// executable by the native probe without XAML, without a daemon and without a window.
// Everything here is total: hostile backend data produces clamped output, never an exception
// and never an unbounded allocation.
#include "insights/Insights.h"
#include "ipc/SearchClient.h"

#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace omni::insights
{
    // Hard bounds.  An unbounded collection is a defect (repository instructions, section 1).
    inline constexpr std::size_t MaxFacetGroups = 4;
    inline constexpr std::size_t MaxFacetItems = 12;
    inline constexpr std::size_t MaxFacetLabelChars = 64;
    inline constexpr std::size_t MaxLensDepth = 12;
    inline constexpr std::size_t MaxLensArgumentChars = 96;
    inline constexpr std::size_t MaxCrumbChars = 320;
    inline constexpr std::size_t MaxStatusChars = 200;
    inline constexpr std::uint64_t MillisecondsPerDay = 86400000ull;
    // Doc 56: the durable filter snapshot of a saved search.  The daemon allows 4096 bytes
    // here; the GUI caps far below that because the snapshot is its own encoding and a
    // definition that no longer fits is dropped rather than truncated.
    inline constexpr std::size_t MaxSavedFilterChars = 256;
    inline constexpr std::size_t MaxSavedFilterKinds = 8;

    // The four documented views (doc 57).
    enum class ViewMode : std::uint8_t
    {
        List,
        Details,
        Gallery,
        Timeline,
    };

    // The documented default sort plus the three alternative orders (doc 14, 75).
    enum class SortMode : std::uint8_t
    {
        Relevance,
        Name,
        Size,
        Modified,
    };

    // The five documented Context Lenses (doc 62).
    enum class LensKind : std::uint8_t
    {
        None,
        Location,
        Time,
        Versions,
        Similar,
        Usage,
    };

    // The four Inspector tabs (doc 59).
    enum class InspectorTab : std::uint8_t
    {
        Preview,
        Matches,
        Info,
        Related,
    };

    // Doc 63: "Find Similar" is meaningless unless it names the comparison dimension, so the
    // GUI may only ever ask for one of these four and must label which one it asked for.
    enum class SimilarDimension : std::uint8_t
    {
        Content,
        Picture,
        Text,
        NearDuplicate,
    };

    // Calendar-free, clock-free time windows.  Age buckets are derived from an injected
    // "now", so the same input always renders the same facet (FakeClock, section 11).
    inline constexpr std::uint32_t DateBucketAny = 0;
    inline constexpr std::uint32_t DateBucketDay = 1;
    inline constexpr std::uint32_t DateBucketWeek = 2;
    inline constexpr std::uint32_t DateBucketMonth = 3;
    inline constexpr std::uint32_t DateBucketEarlier = 4;
    inline constexpr std::uint32_t DateBucketCount = 5;

    wchar_t const* ViewModeLabel(ViewMode mode);
    wchar_t const* SortModeLabel(SortMode mode);
    wchar_t const* InspectorTabLabel(InspectorTab tab);
    wchar_t const* LensKindLabel(LensKind kind);
    wchar_t const* SimilarDimensionLabel(SimilarDimension dimension);
    wchar_t const* DateBucketLabel(std::uint32_t bucket);

    // A ComboBox index is external input: an index the model does not define degrades to the
    // documented default instead of indexing out of range or keeping a stale view.
    ViewMode ViewModeFromIndex(std::uint32_t index);
    SortMode SortModeFromIndex(std::uint32_t index);
    InspectorTab InspectorTabFromIndex(std::uint32_t index);

    // Doc 56/57: the ASCII view tag a saved search persists, its inverse, and the ComboBox
    // slot the same view occupies (the Ctrl+1..4 shortcuts).  An unknown or empty token
    // degrades to the documented default view instead of failing the whole replay.
    wchar_t const* ViewModeToken(ViewMode mode);
    ViewMode ViewModeFromToken(std::wstring const& token);
    std::uint32_t ViewModeIndex(ViewMode mode);

    // Doc 56: the title a saved search is stored under.  The daemon upserts on the title, so
    // it doubles as the identity of the definition: the keyword clamped to the facet label
    // budget, plus a four-digit checksum whenever the clamp cut something off or the
    // definition carries a filter snapshot -- otherwise two long queries sharing a prefix,
    // or one keyword saved under two different scopes, would silently overwrite each other.
    // The same definition saved twice produces the same title, so it updates instead of
    // duplicating.  Clamped to MaxFacetLabelChars plus the checksum, which stays inside the
    // daemon 256-byte title bound even for pure CJK.
    std::wstring SavedSearchTitle(std::wstring const& query,
        std::wstring const& filterSnapshot = std::wstring{});

    // Doc 56: the durable filter snapshot a saved search carries so a replay restores the
    // scope and facets instead of only the keyword.  Encode writes the fixed key set the
    // GUI is able to restore -- kind, root, after, before -- or an empty string when there
    // is nothing to persist.  Decode accepts only what Encode writes, replaces `filters`
    // with the snapshot, and leaves it untouched on any deviation, so a snapshot from
    // another writer can never invent a condition (repo rules 6.6, 25).

    std::wstring EncodeSavedFilters(omni::ipc::SearchFilters const& filters);
    bool DecodeSavedFilters(std::wstring const& text, omni::ipc::SearchFilters& filters);

    // Doc 56: the row a delete has to name.  The REFINE column shows a title, but
    // Request::DeleteSmartCollection takes the id, so a delete resolves the visible title
    // against the list it was rendered from and takes the first row that matches -- the daemon
    // upserts on the title, so that is the row the column showed.  An empty title, a title that
    // is no longer present, or a row without a positive id returns false and leaves `id` zero:
    // the click then reports the definition as gone instead of deleting something else.
    bool SavedSearchDeleteTarget(std::vector<omni::ipc::SavedSearch> const& saved,
        std::wstring const& title, std::int64_t& id);

    // Doc 57: the Gallery renders kinds that actually have a picture, nothing else.
    bool KindIsVisual(std::wstring const& kind);

    // Doc 57/14: deterministic total order.  A missing size or timestamp sorts last, the
    // relevance order keeps the backend ranking, and every comparison breaks ties on the
    // object id so two runs over the same rows agree.  In place, allocation free; the caller
    // owns the hard cap on how many rows reach it.
    void SortHits(std::vector<omni::ipc::SearchResult>& hits, SortMode mode);

    // One selectable line inside a REFINE group (doc 14, 75).
    struct FacetItem
    {
        std::wstring label;
        // The value the window turns back into a search condition: a kind token, a date
        // bucket index, a root label, or the query text of a saved search.  It is never
        // display text, so clamping the label never changes what a click does.
        std::wstring value;
        std::uint32_t count{};
        bool selected{};
    };

    // A REFINE group.  Doc 59.4 applies here too: a group without items explains itself.
    struct FacetGroup
    {
        std::wstring title;
        std::vector<FacetItem> items;
        std::wstring emptyReason;
    };

    // The currently active facet picks, so a re-render can show what is on.
    struct FacetSelection
    {
        std::wstring kind;
        std::wstring rootLabel;
        std::uint32_t dateBucket{ DateBucketAny };
        // The title of the saved search that is currently replayed (doc 56), so the
        // 已存搜索 group can show which definition is on.  The title is the daemon's
        // upsert key, so it names exactly one definition.  Empty means none.
        std::wstring savedTitle;
    };

    // Doc 14/75: the REFINE column, derived from the rows that are actually on screen.
    // Four bounded groups in the documented order (Type, Time, Source, Saved); a facet whose
    // counts would be empty states why instead of rendering a blank column.
    // `saved` is the persisted query definition list (doc 56): the daemon already caps it,
    // and the projection caps it again at MaxFacetItems so a newer peer cannot grow the
    // REFINE column without bound.
    std::vector<FacetGroup> BuildFacets(
        std::vector<omni::ipc::SearchResult> const& hits,
        std::vector<omni::ipc::RootInfo> const& roots,
        std::uint64_t nowMs,
        FacetSelection const& selection,
        std::vector<omni::ipc::SavedSearch> const& saved);

    // Doc 75: the result count never claims exactness it does not have.  "28+ 条结果" means
    // the batch filled the requested page, so more may exist.
    std::wstring ResultCountLabel(std::size_t resultCount, bool moreResults);

    // Doc 75: the single status line at the bottom of the window.
    struct StatusInput
    {
        std::size_t bufferCount{};
        std::size_t resultCount{};
        bool moreResults{};
        bool semanticRefined{};
        bool indexReady{};
        // nullopt while a query has not reported a duration yet.
        std::optional<std::uint64_t> elapsedMs;
    };

    std::wstring StatusLine(StatusInput const& input);

    // One step of the Context Lens stack (doc 62).  The original query stays on top of the
    // breadcrumb; each lens only adds one segment and Back removes the last one.
    struct LensEntry
    {
        LensKind kind{ LensKind::None };
        std::wstring argument;
    };

    // Doc 62: a lens is a derived temporary search, and the window has to say so instead of
    // letting the user believe the original query changed.
    wchar_t const* LensExplanation();

    // Push returns false (and changes nothing) for a lens the model does not define, for a
    // repetition of the current top, and once the stack is at MaxLensDepth.
    bool PushLens(std::vector<LensEntry>& stack, LensEntry const& entry);
    bool PopLens(std::vector<LensEntry>& stack);

    // "位置“D:\材料”" style segment for one lens step, with the argument clamped.
    std::wstring LensSegment(LensEntry const& entry);

    // Doc 62: 搜索：<original query> > <lens> > <lens>.  Clamped to MaxCrumbChars.
    std::wstring LensBreadcrumb(std::wstring_view query, std::vector<LensEntry> const& stack);

    // Doc 54: Search Sessions.  A session is a lightweight query state and never a second
    // renderer: the window keeps one result list, one Inspector and one thumbnail cache, so a
    // session only carries what is needed to rebuild the search it stands for.  Twelve lines of
    // work makes the documented "keep several threads of thought" bounded; past that the window
    // reports the limit instead of quietly dropping an older session (AGENTS.md 1).
    inline constexpr std::size_t MaxSearchSessions = 12;
    // A captured search holds at most the whole lens stack it grew from, plus the original step.
    inline constexpr std::size_t MaxSessionSteps = MaxLensDepth + 1;
    // The query a session stores.  The window refuses to send a query longer than the 4096 UTF-8
    // byte wire bound, so this bound only ever clamps text the window would never have run.
    inline constexpr std::size_t MaxSessionQueryChars = 2048;
    inline constexpr std::size_t MaxSessionLabelChars = 48;
    inline constexpr std::size_t MaxSessionSavedTitleChars = MaxFacetLabelChars;
    // Doc 54: a pinned session is the session that survives a restart.  It rides the settings
    // value the GUI already has; the cap below is what the window agrees to read back, so a
    // hand-edited or hostile value is refused and the window simply opens plain.
    inline constexpr std::size_t MaxSessionEncodedChars = 4096;
    inline constexpr std::uint32_t SessionCodecFields = 8;

    // One step of a captured search: the filter set that step applied, plus the Context Lens
    // segment the breadcrumb showed for it (doc 62).
    struct SessionStep
    {
        omni::ipc::SearchFilters filters;
        LensEntry lens;
    };

    // Doc 58: user-temporary grouping.  Grouping is a presentation of the rows the query already
    // returned -- the headers are generated from the current Top-N/cursor page and never from a
    // second query, because waiting for an exact per-group total would block the answer the user
    // is waiting for.  The default stays the unified relevance list: GroupMode::None is a mode,
    // not a flag that happens to be off, and the plan it produces has no header slot at all.
    // It is declared here, ahead of the Session block below, because a session remembers which
    // grouping its tab was showing and needs the enumerator in a member initializer; an opaque
    // forward declaration would not carry the default value.
    enum class GroupMode : std::uint8_t
    {
        None,
        Kind,
        Date,
        Source,
        ParentFolder,
        ContentIdentity,
        Tag,
    };

    inline constexpr std::uint32_t GroupModeCount = 7u;

    // Doc 54: the state a Session saves -- query, filter and scope, sort, view, the selected
    // result, and the optional pinned flag.  Results, thumbnails and the Inspector body are
    // deliberately absent: they belong to the one shared renderer, and an inactive session must
    // not keep a decoder, a cache or a decoded frame behind its back.
    struct SessionState
    {
        std::wstring query;
        // The lens stack, oldest first.  The last entry carries the filter set on screen.
        std::vector<SessionStep> steps;
        // Which REFINE lines and which saved definition were marked as on.
        FacetSelection selection;
        SortMode sort{ SortMode::Relevance };
        ViewMode view{ ViewMode::List };
        // Doc 58: which grouping the tab was showing.  The collapsed headers are memory of the live
        // tab only: the durable pinned encoding deliberately does not carry them, because widening
        // a persistence format without the recovery tests repository instruction 48 asks for is the
        // trade this project refuses to make silently.
        GroupMode group{ GroupMode::None };
        std::vector<std::wstring> collapsedGroups;
        // The selected result id, or 0 for nothing selected.  An id is restored as a selection,
        // never as a scroll position: a session that no longer contains that row opens unselected.
        std::int64_t selectedId{};
        bool pinned{};
    };

    // Doc 54: the tab label.  The query names the session; an empty query is an untitled one.
    // Whitespace collapses to single spaces and the label is clamped, because the bar has to keep
    // a twelve-session row readable.
    std::wstring SessionLabel(SessionState const& session);

    // Doc 54/75: the compact readout the query row shows -- "Session 2 / 3", with the pin marker
    // when the current session is the one that survives a restart.
    std::wstring SessionBarLabel(std::size_t total, std::size_t activeIndex, bool pinned);

    // Doc 54 (Ctrl+T): insert a fresh session after the active one and make it active.  At
    // MaxSearchSessions this refuses and changes nothing.  An active index past the end is treated
    // as the last slot rather than indexing out of range.
    bool NewSession(std::vector<SessionState>& sessions, std::size_t& activeIndex);

    // Doc 54 (Ctrl+W): close the session at `index`.  The active index moves onto the tab that
    // takes its place -- the next one, or the previous one when the last tab was closed.  Closing
    // the only session leaves the list empty and sets `windowCloses`; that is the case where the
    // window has nothing left to show.  An out-of-range index refuses and changes nothing.
    bool CloseSession(std::vector<SessionState>& sessions, std::size_t index,
        std::size_t& activeIndex, bool& windowCloses);

    // Doc 54: the durable form of the pinned session, and its inverse.  Encode is total: the text
    // it produces is always ASCII, always inside MaxSessionEncodedChars, and always decodable, or
    // it returns an empty string meaning "this session is too large to pin".  Decode accepts only
    // what Encode writes and fails closed, so a value from another writer can never invent a
    // restored window (repo rules 6.6, 25).
    std::wstring EncodeSession(SessionState const& session);
    bool DecodeSession(std::wstring const& text, SessionState& session);

    // ---------------------------------------------------------------------------
    // Doc 57.2: the Details / Table view.
    //
    // The doc lists twelve optional columns.  Created, Duration, Dimensions, Version count,
    // User tags and Last opened/Open count have no field on ipc::SearchResult, and the doc's
    // own rule for this view -- slow properties are not computed by default -- forbids fetching
    // them per row, so this build renders the seven columns the query wire already carries
    // rather than a table of dashes.  Recorded as a deviation in the gap matrix.
    // ---------------------------------------------------------------------------
    enum class DetailsColumn : std::uint8_t
    {
        Name,
        Kind,
        Path,
        Modified,
        Size,
        Source,
        Duplicates,
    };

    // The cardinality of DetailsColumn, and the bounds a remembered width stays inside.  Every
    // column, the identity column included, renders at exactly its width: the header and the row
    // both place cells by explicit width, so nothing renders with "whatever is left over".
    inline constexpr std::size_t MaxDetailsColumns = 7;
    inline constexpr std::uint32_t MinDetailsColumnWidth = 48;
    inline constexpr std::uint32_t MaxDetailsColumnWidth = 640;
    // One 加宽/收窄 click moves a column five pixels, and the window keeps repeating that step
    // while a menu row is held down (doc 57.2).  A step small enough to set a column precisely is
    // therefore also the right size to repeat; ResizeDetailsColumn stays exactly one step per call
    // and the repeat belongs to whoever holds the mouse.
    inline constexpr std::uint32_t DetailsColumnWidthStep = 5;
    // The settings value gui.details_columns.  Seven columns of "d:id:width:flag" never come
    // near this bound, so a longer value came from somewhere else and is refused.
    inline constexpr std::size_t MaxDetailsLayoutChars = 256;

    struct DetailsColumnView
    {
        DetailsColumn column{ DetailsColumn::Name };
        std::uint32_t width{};
        bool visible{ true };
    };

    wchar_t const* DetailsColumnLabel(DetailsColumn column);
    std::uint32_t DetailsColumnDefaultWidth(DetailsColumn column);
    // The identity column: first slot, always visible, never moved or hidden.  It carries a
    // width like any other column, so it is the one exception that resize does accept.
    bool DetailsColumnIsIdentity(DetailsColumn column);
    bool DetailsColumnFromIndex(std::uint32_t index, DetailsColumn& column);
    // Doc 57.2: only a field the sort already supports gets immediate sorting.  Everything else
    // answers nullopt so the header can say so rather than sort by something nobody ordered.
    std::optional<SortMode> DetailsColumnSort(DetailsColumn column);

    // The order and widths the table starts with: identity first, then the columns that carry
    // the comparison, then the two a person turns on when they need them.
    std::vector<DetailsColumnView> DefaultDetailsLayout();

    // The remembered layout and its inverse.  Encode writes ASCII "d1:...", always inside
    // MaxDetailsLayoutChars, or an empty string when the layout is not the seven columns this
    // model knows.  Decode accepts only what Encode writes: an unknown id, a repeated column,
    // a width out of bounds or a missing flag all refuse and leave the caller's layout exactly
    // as it was (repo rules 6.6, 25).  A value that names fewer than seven columns appends the
    // rest hidden in canonical order, so an older value never loses a column permanently.
    std::wstring EncodeDetailsLayout(std::vector<DetailsColumnView> const& layout);
    bool DecodeDetailsLayout(std::wstring const& text, std::vector<DetailsColumnView>& layout);

    // The three edits the columns menu makes.  Each returns false when nothing moved, so the
    // caller can tell "already at the edge" from "the table changed" and persist only the
    // second.  Move and hide refuse the identity column, which stays first and onscreen; move also
    // refuses a target slot the identity column occupies, so nothing displaces it from either end.
    // Resize accepts it, because its width is an ordinary column width now.
    bool MoveDetailsColumn(
        std::vector<DetailsColumnView>& layout, DetailsColumn column, bool forward);
    bool ResizeDetailsColumn(
        std::vector<DetailsColumnView>& layout, DetailsColumn column, bool wider);
    bool SetDetailsColumnVisible(
        std::vector<DetailsColumnView>& layout, DetailsColumn column, bool visible);

    // Where a column renders inside the row, or nullopt when the layout does not contain it.
    std::optional<std::uint32_t> DetailsColumnSlot(
        std::vector<DetailsColumnView> const& layout, DetailsColumn column);

    // The columns menu is built in code and shares one handler, so each item carries a packed
    // Tag.  The packing is a pure function of two small enums, and Unpack refuses everything
    // that Pack could not have written.
    enum class DetailsColumnCommand : std::uint32_t
    {
        Sort,
        MoveLeft,
        MoveRight,
        Widen,
        Narrow,
        Show,
        Hide,
    };
    inline constexpr std::uint32_t MaxDetailsColumnCommands = 7;

    std::uint32_t PackDetailsColumnCommand(DetailsColumn column, DetailsColumnCommand command);
    bool UnpackDetailsColumnCommand(
        std::uint32_t tag, DetailsColumn& column, DetailsColumnCommand& command);

    // The Source cell: the label of the enabled scanning root a path belongs to, or an empty
    // string when the row sits outside every root -- the same reading the REFINE source group
    // uses, so the facet and the column can never disagree.
    std::wstring DetailsSourceLabel(
        std::wstring const& path, std::vector<omni::ipc::RootInfo> const& roots);

    // Doc 34: the Empty / Error state of the result area.  "No Match" and "Index Incomplete" are
    // two different statements and the window must not blur them: the first says the index
    // answered and found nothing, the second says the index has not finished answering yet.  The
    // other two states doc 34 lists are not Full Search empty states -- Source Offline is a fact
    // about a row (its own badge, and it cannot be opened) and Backend Restarting belongs to the
    // launcher, which is the window doc 34 requires to stay visible.
    enum class NoMatchHint : std::uint8_t
    {
        None,
        NoMatch,
        IndexIncomplete,
    };

    // Everything the decision needs, supplied by the caller so the rule stays executable without
    // a window, a daemon or a clock (repository instructions 11).
    struct NoMatchInput
    {
        // A final, successful batch for the query on screen has been applied.  While this is false
        // the window has no answer to explain: a blank or over-long query, a dispatch still in
        // flight and a failed query all report through the status line instead of a panel.
        bool answered{};
        bool busy{};
        // How many rows that batch carried, before the view filter and the render cap.  A gallery
        // that renders no picture is not "no match" -- the daemon did answer.
        std::size_t matchedCount{};
        // `!IsBlankQuery(query)`.  Every character the backend can build a term from is non-space,
        // so this is a superset of "there is something to look for": it can only ever hide the
        // panel when the daemon provably has nothing to search.
        bool queryHasToken{};
        bool filtersActive{};
        bool timeFilterActive{};
        bool indexReady{ true };
    };

    struct NoMatchView
    {
        bool visible{};
        NoMatchHint hint{ NoMatchHint::None };
        // The two conditional affordances.  An affordance that would change nothing stays offered
        // as disabled rather than pretending a condition is on.
        bool clearFiltersEnabled{};
        bool relaxTimeEnabled{};
    };

    // The rule.  Visible only for a non-blank query the daemon answered with nothing; hidden in
    // every other case with both affordances off, so a caller can never inherit a stale enabled
    // button from the search before it.
    NoMatchView EvaluateNoMatch(NoMatchInput const& input);

    // The documented strings (doc 34).  A hint the model does not name renders as no second line
    // rather than as a guess.
    wchar_t const* NoMatchTitle();
    wchar_t const* NoMatchHintLabel(NoMatchHint hint);

    // Whether a filter set constrains the search at all, and whether what it adds is a time
    // window.  Root id 0 means "any root" -- the daemon rejects id 0 as a filter -- and a window
    // with only one end still narrows the answer.
    bool FiltersAreActive(omni::ipc::SearchFilters const& filters);
    bool TimeFilterIsActive(omni::ipc::SearchFilters const& filters);

    // Doc 58: GroupMode and GroupModeCount are declared above the Session block, where a session
    // needs them for its default.  The rest of the grouping model is below.
    // Header table, collapse memory and tag knowledge are all bounded (repository instructions 1,
    // 37).  A group past the header cap folds into one trailing "other" header instead of growing
    // the list with the size of the answer.
    inline constexpr std::size_t MaxGroupHeaders = 32;
    inline constexpr std::size_t MaxCollapsedGroups = 64;
    inline constexpr std::size_t MaxGroupTagEntries = 64;
    // A collapse token distinguishes keys; it does not have to read well.  It gets a far larger
    // budget than the 64-character header label so two real paths can never merge by prefix.
    inline constexpr std::size_t MaxGroupTokenChars = 1024;
    // The list indexes slots, not rows: a header slot names no row and says so with this value,
    // which is the one translation every selection and keyboard site goes through.
    inline constexpr std::size_t GroupHeaderSlotRow = static_cast<std::size_t>(-1);

    // The calendar windows doc 58 names.  They are deliberately not the rolling 24h/7d/30d windows
    // the REFINE time group uses: "today" is the local calendar day, not the last 86400 seconds, so
    // the two vocabularies stay apart.  Weeks start on Monday.
    inline constexpr std::uint32_t GroupDateToday = 0;
    inline constexpr std::uint32_t GroupDateWeek = 1;
    inline constexpr std::uint32_t GroupDateMonth = 2;
    inline constexpr std::uint32_t GroupDateYear = 3;
    inline constexpr std::uint32_t GroupDateEarlier = 4;
    inline constexpr std::uint32_t GroupDateUnknown = 5;
    inline constexpr std::uint32_t GroupDateCount = 6;

    // A ComboBox index is external input again: an index the model does not define means "do not
    // group", which is the documented default, rather than an out-of-range cast.
    wchar_t const* GroupModeLabel(GroupMode mode);
    wchar_t const* GroupModeToken(GroupMode mode);
    GroupMode GroupModeFromToken(std::wstring const& token);
    std::uint32_t GroupModeIndex(GroupMode mode);
    GroupMode GroupModeFromIndex(std::uint32_t index);
    wchar_t const* GroupDateBucketLabel(std::uint32_t bucket);

    // What the GUI actually knows about one file's tags.  The wire has no bulk tag RPC -- GetFileTags
    // is per file -- so the window hands the model what it read and nothing more.  An empty `label`
    // is the reading "asked, and this file carries no tag"; a missing entry is "never asked", and
    // the two produce different headers so a group can never call a file untagged on no evidence.
    struct GroupTagEntry
    {
        std::wstring path;
        std::wstring label;
    };

    struct GroupContext
    {
        std::vector<omni::ipc::RootInfo> roots;
        std::vector<GroupTagEntry> tags;
        std::uint64_t nowMs{};
        // Minutes east of local time, injected so the calendar is reproducible without a system
        // clock (repository instructions 11) and agrees with the timestamp the row shows.
        std::int32_t offsetMinutes{};
    };

    struct GroupKey
    {
        // What the header says, and what the Session persists as the collapse identity.  The token
        // carries the mode as a prefix so a Kind header and a Source header that happen to read the
        // same can never collapse into each other.
        std::wstring label;
        std::wstring token;
    };

    // Records one reading of one file's tags, replacing an older reading of the same path.  A full
    // table refuses instead of evicting: grouping then covers what the session has read, and the
    // rest stays visibly under "not read" rather than being silently forgotten.
    bool RecordGroupTag(
        GroupContext& context, std::wstring const& path, std::wstring const& label);

    // The calendar bucket of one timestamp under the context's clock and offset.  A row without a
    // timestamp, a timestamp outside the supported calendar range, and an unusable clock all give
    // GroupDateUnknown: the header then names the missing data instead of guessing that an absurd
    // value means "earlier".
    std::uint32_t DateGroupBucket(
        std::optional<std::uint64_t> const& modifiedMs, GroupContext const& context);

    // The group of one row, or nullopt when grouping is off or the mode is not a value the model
    // defines.  Every other mode gives every row exactly one home.
    std::optional<GroupKey> GroupKeyFor(
        omni::ipc::SearchResult const& hit, GroupMode mode, GroupContext const& context);

    // The count text doc 58 allows: exact below 20, then "20+", then "100+".  `truncated` marks a
    // page the render cap cut short, so even an exact small count carries the plus rather than the
    // model inventing a total it refused to ask the daemon for.
    std::wstring GroupCountLabel(std::size_t count, bool truncated);

    struct GroupSlot
    {
        bool header{};
        // The row a body slot renders; GroupHeaderSlotRow for a header.
        std::size_t row{ GroupHeaderSlotRow };
        std::wstring label;
        std::wstring count;
        std::wstring token;
        bool collapsed{};
    };

    struct GroupPlan
    {
        std::vector<GroupSlot> slots;
        // The rows a collapsed header hides.  They stay in the result set -- collapsing is not
        // filtering -- so the status line, the selection and a later expand all still see them.
        std::vector<std::size_t> hiddenRows;
    };

    // The collapse state a Session keeps (doc 58).  A known token toggles back off; the set is
    // bounded and, once full, forgets the oldest collapse rather than the one just asked for.
    bool ToggleGroupCollapsed(std::vector<std::wstring>& collapsed, std::wstring const& token);
    bool GroupIsCollapsed(std::vector<std::wstring> const& collapsed, std::wstring const& token);

    // The slots the list renders: one header per group, in the order the groups first appeared in
    // the answer, then that group's rows in answer order.  With grouping off the plan is one body
    // slot per row and no header, which is why the unified list is not a special case.
    GroupPlan BuildGroupPlan(
        std::vector<omni::ipc::SearchResult> const& rows,
        GroupMode mode,
        std::vector<std::wstring> const& collapsed,
        GroupContext const& context,
        bool truncated);

    // The list indexes slots and the rest of the window indexes rows, so the two talk through
    // these four lookups rather than through an index each site hopes is the same number.  A
    // header slot names no row and every one of them answers nullopt for it, which is what makes
    // "a header is not a result" one rule instead of a check repeated at each call site.
    // The row a slot renders, or nullopt for a header slot and for a slot the plan does not have.
    std::optional<std::size_t> GroupSlotRow(GroupPlan const& plan, std::size_t slot);

    // The slot that renders `row`, or nullopt when the row is collapsed away or not on the page.
    // A session that remembered a selected id and a group the user just collapsed both come here.
    std::optional<std::size_t> GroupSlotForRow(GroupPlan const& plan, std::size_t row);

    // Where the keyboard starts when a batch lands: the first slot that renders a row, which with
    // grouping on is slot 1 rather than slot 0.
    std::optional<std::size_t> FirstGroupBodySlot(GroupPlan const& plan);

    // The user landed on a header with the keyboard.  Walk away from the slot they came from and
    // answer with the first slot that renders a row; nullopt means the walk ran off the page, so
    // the caller leaves the selection where it was instead of inventing one.
    std::optional<std::size_t> GroupStepOffHeader(
        GroupPlan const& plan, std::size_t entered, std::size_t from);
}
