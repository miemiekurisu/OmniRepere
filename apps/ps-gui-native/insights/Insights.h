#pragma once
// Inspector / Quick Look presentation models (doc 17, 18, 19, 59, 60, 62, 63, 64).
//
// This translation unit deliberately depends on nothing but the standard library and the
// IPC data model: every rule the Inspector and the Quick Look overlay apply lives here so
// it is reviewable line by line and executable by the native probe without XAML, without a
// daemon and without a window.  Every function is total: external data (paths, snippets,
// scene lists, model-supplied strings) can only produce bounded output, never an exception
// and never an unbounded allocation.
#include "ipc/SearchClient.h"

#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace omni::insights
{
    // Hard bounds.  Section 1 of the repository instructions treats an unbounded
    // collection as a defect, so the Inspector caps every projection it renders.
    inline constexpr std::size_t MaxBreadcrumbSegments = 12;
    inline constexpr std::size_t MaxMatchEntries = 32;
    inline constexpr std::size_t MaxInfoRows = 24;
    inline constexpr std::size_t MaxRelatedSections = 6;
    inline constexpr std::size_t MaxRelatedItems = 16;
    inline constexpr std::size_t MaxScenesRendered = 16;
    inline constexpr std::size_t MaxBufferItems = 64;
    inline constexpr std::size_t MaxSnippetChars = 800;
    // Mirrors omni::ipc::wire::MaxPreviewSegments (ProtocolContract.h), which this header cannot
    // include.  The decoder already refuses a fourth segment; the renderer caps again so a view
    // built from a hand-made struct stays bounded too.
    inline constexpr std::size_t MaxPreviewPieces = 3;

    // Shared display budget (doc 31.3, 59.3): clamps a value to `limit` characters without
    // splitting a surrogate pair, and the ellipsis counts towards the budget, so a cap a caller
    // declares is the length that actually gets rendered.  Public because the Action Panel builds
    // its labels with the same budget (doc 65).
    std::wstring Clamp(std::wstring const& text, std::size_t limit);

    // Parent directory of a physical path (doc 17.1 / 65 "Search This Folder").  Empty means the
    // path has no folder to scope a search to: a bare name with no separator, or a filesystem root
    // such as "C:\", "/" or "\\server\share".  A folder hit carries its own trailing separator, so
    // "C:\foo\bar\" reports "C:\foo" -- the directory holding the folder, never the folder itself --
    // and the drive root keeps its separator ("C:\") because "C:" alone is not addressable.
    std::wstring ParentDirectory(std::wstring const& path);

    // Whether a hit names a folder rather than a file.  The daemon says so with the `folder` kind
    // and/or with a trailing separator on the physical path; the extension is never consulted,
    // because `README`, `Makefile` and `folder.d` are ordinary files.
    bool IsDirectoryHit(std::wstring const& kind, std::wstring const& path);

    // Listary-style row presentation for one hit.  Files and folders share one result list, and a
    // folder row is titled with the folder's own name while the location underneath names the
    // directory that holds it, exactly as Explorer's Location column reads.  A file keeps the name
    // the backend reported and shows the directory containing it.  Total: bounded work, never
    // throws, and empty input yields empty strings rather than a placeholder.
    struct ResultPathPresentation
    {
        std::wstring title;
        std::wstring parent;
        bool directory{};
    };
    ResultPathPresentation PresentResultPath(
        std::wstring const& kind,
        std::wstring const& name,
        std::wstring const& path);

    // mm:ss, or h:mm:ss beyond an hour: the locator shown for a matched position inside media
    // (doc 40.3 / 61.6), reused by the Action Panel's Play from hit row.
    std::wstring FormatSeconds(std::uint32_t seconds);

    // A field value the user can turn into a filter without leaving the launcher
    // (doc 59.3 "Filter by this value", doc 17.1 "location becomes a filter").
    enum class FilterAction : std::uint8_t
    {
        None,
        Folder,
        SameDay,
        Extension,
        Kind,
    };

    struct InfoRow
    {
        std::wstring label;
        std::wstring value;
        FilterAction action{ FilterAction::None };
        // Payload for the action: directory, epoch-day bounds are derived by the caller.
        std::wstring actionValue;
    };

    struct BreadcrumbSegment
    {
        std::wstring label;
        std::wstring path;
    };

    struct MatchEntry
    {
        std::wstring source;
        std::wstring locator;
        std::wstring snippet;
    };

    struct RelatedItem
    {
        std::uint64_t objectId{};
        std::wstring name;
        std::wstring path;
        std::wstring detail;
    };

    struct RelatedSection
    {
        std::wstring title;
        std::vector<RelatedItem> items;
        // Doc 59.4: an empty section is allowed to exist only when it explains itself.
        std::wstring emptyReason;
    };

    struct QuickLookContent
    {
        std::wstring headline;
        std::wstring body;
        std::wstring imagePath;
        std::wstring footnote;
        bool playable{};
    };

    // Doc 17.1: a lightweight breadcrumb over the physical path.  The drive or share
    // root becomes one segment, the file name is never repeated, and the result is
    // capped so a pathological deep path cannot produce an unbounded strip.
    std::vector<BreadcrumbSegment> Breadcrumb(std::wstring const& path);

    // RC doc preview PR-1: the evidence label shown by both the result row and the
    // inspector.  A body hit is named after the document family the backend parsed
    // ("PDF 正文"), while a name/path/extension/OCR hit keeps its own label.  An empty
    // label stays empty unless a snippet exists and the extension names a document.
    std::wstring EvidenceSourceLabel(omni::ipc::SearchResult const& hit);

    // Doc 59.2/60: ordered match list derived from the evidence already carried by the
    // result plus any media scenes.  The primary hit comes first, then one entry per
    // scene, then a summary entry when the backend reported further matches.
    std::vector<MatchEntry> BuildMatches(omni::ipc::SearchResult const& hit);

    // Doc 59.3/61: the type-relevant subset of metadata, each row carrying the filter
    // it can produce.  Missing metadata is absent rather than shown as a placeholder.
    std::vector<InfoRow> BuildInfo(omni::ipc::SearchResult const& hit);

    // Doc 68: the personal plane (tags / note / favourite) renders inside the
    // Info tab.  Rows appear only for state that actually exists, so an
    // untagged file shows nothing instead of an empty tag row.
    std::vector<InfoRow> BuildPersonalRows(
        bool favorite,
        std::vector<std::wstring> const& tags,
        bool hasNote);

    // Doc 25.3: the note is edited inside the Inspector, and the Inspector must not take over
    // the result column, so the editor holds a bounded draft.  The bound is a hard ceiling in
    // both directions: it is the TextBox's own MaxLength, and a stored note larger than it is
    // shown as read-only text instead of being loaded into a truncated editor -- writing that
    // truncated draft back would silently delete the rest of somebody's note.  It is also far
    // below the 32767-byte frame string cap, so every note this GUI writes is one it can read
    // back and edit (repo rules 1, 25).
    inline constexpr std::size_t MaxNoteEditorChars = 4000;

    // Whether a stored body fits the Inspector editor without truncation.
    bool NoteFitsEditor(std::wstring const& body);

    // A draft with nothing in it is not a note.  The daemon happily stores an empty body, and
    // the Note plane would then index nothing, so the Inspector refuses the draft and points
    // at the remove action instead.  Blank means "nothing but ASCII space and control
    // characters"; a full-width space counts as content, which is the conservative direction.
    bool NoteDraftIsBlank(std::wstring const& draft);

    // Doc 25.1: one click fixes a result, and the button says which way it is about to move.
    wchar_t const* FavoriteActionLabel(bool favorite);

    // The daemon requires a non-empty note title (messages.rs EmptyTitle).  An existing note
    // keeps the title it already has -- editing the body must not rename it -- and a first note
    // takes the result name, falling back to the leaf of the physical path.  Empty means
    // "nothing to offer", which the caller refuses instead of sending a doomed request.
    std::wstring NoteTitleFor(std::wstring const& storedTitle, std::wstring const& name,
        std::wstring const& path);

    // Doc 59.4/62/63: the Related tab.  Sections keep their declared order and each one
    // either has items or a reason.  Objects already present in an earlier section are
    // not repeated (a duplicate that is also a simhash neighbour is shown once).
    std::vector<RelatedSection> BuildRelated(
        omni::ipc::SearchResult const& origin,
        std::vector<omni::ipc::SearchResult> const& duplicates,
        std::vector<omni::ipc::SearchResult> const& similar,
        std::vector<omni::ipc::SearchResult> const& timeNeighbors,
        std::vector<std::wstring> const& tags,
        bool favorite,
        bool hasNote,
        std::wstring const& unavailableReason);

    // Doc 18/19: the Quick Look body.  Media hits render their scenes and timestamps,
    // text hits render the folding snippet, and an image hit renders the cached preview
    // only when that file actually exists on disk (checked by the caller).
    QuickLookContent BuildQuickLook(
        omni::ipc::SearchResult const& hit,
        std::wstring cachedPreviewPath,
        bool cachedPreviewExists);

    // Doc 19: whether Quick Look has to ask the daemon for a cached bitmap for this hit.  A picture
    // is a picture whether the backend named it one or only gave it a picture extension, because the
    // photo plane is a separate index and reaches the launcher as the generic `file` kind for most
    // pictures.  Video and audio are deliberately excluded: the launcher renders their
    // scene/transcript text and never decodes them (doc 22, doc 90.1 item 14).
    bool KindWantsPreviewImage(std::wstring const& kind, std::wstring const& path);

    // PR-2: whether the inspector should ask the daemon for this hit's document body.  The
    // predicate mirrors the extensions the backend parses (DocumentBodyLabel) and refuses
    // directories, so a folder whose name ends in .txt is never asked for text it cannot hold
    // and a picture named report.txt.pdf is still asked once, as a document.
    bool KindWantsDocumentPreview(std::wstring const& kind, std::wstring const& path);

    // PR-2: renders one bounded document preview answer as inspector text.  Every status has a
    // fixed sentence, each segment carries only a verified locator prefix, and the whole body is
    // clamped to the wire budget, so a daemon answer can never grow the column without bound.
    std::wstring FormatDocumentPreview(omni::ipc::DocumentPreviewContent const& content);

    // PR-5.4: the same answer, split into the pieces the inspector paints with typographic
    // hierarchy instead of one flat paragraph.  `status` is a lone sentence for every answer that
    // carries no text; `notice` labels the bounded body-prefix fallback; each piece is one
    // verified locator label plus its excerpt; `footer` reports the segments the daemon held back.
    // The piece count is bounded by the IPC segment cap and the excerpt text by the wire budget, so
    // a reply can never grow the column without bound.
    struct DocumentPreviewPiece
    {
        std::wstring label;
        std::wstring text;
    };

    struct DocumentPreviewView
    {
        std::wstring status;
        std::wstring notice;
        std::vector<DocumentPreviewPiece> pieces;
        std::wstring footer;
        // True when the daemon answered with the bounded opening of the body rather than a
        // passage whose position it verified (DocumentPreviewSource::BodyPrefix).
        bool bodyPrefix{ false };

        bool HasContent() const noexcept
        {
            return status.empty() && (!notice.empty() || !pieces.empty());
        }
    };

    DocumentPreviewView BuildDocumentPreviewView(omni::ipc::DocumentPreviewContent const& content);

    // KI-2026-11-13-05: a body prefix is the opening of the file, so a match can sit past what
    // the column shows and the reader sees no red or blue mark.  Crops each body-prefix piece
    // around its first Exact (red) or Similar (blue) span and rewrites the notice to the honest
    // "position not verified" wording when a hit is found.  Every other source is untouched, and
    // the crop is bounded by MaxPreviewCropUnits, so the column keeps a stable size.
    void LocateDocumentPreviewMatch(DocumentPreviewView& view, std::wstring_view query);

    // Doc 17.3: the half-window in milliseconds for the three documented time scopes.
    // 0 means "no scope", the other three are the only values the backend may be asked
    // for, so an unknown scope degrades to no scope instead of a full index scan.
    std::int64_t NeighborWindowMs(std::uint32_t scopeIndex);

    // Localised label for the three documented scopes; index 0 is "unrestricted".
    wchar_t const* NeighborScopeLabel(std::uint32_t scopeIndex);

    // The launcher issues a query on the first effective character, so a box holding
    // nothing but spaces (ASCII, NBSP, ideographic space, separators) is the
    // zero-query state rather than a search.  The set mirrors the White_Space set the
    // backend tokenizer splits on, so the GUI and the daemon can never disagree about
    // "there is nothing to look for".
    bool IsBlankQuery(std::wstring_view query);

    // Exact UTF-8 byte length of UTF-16 text, because the IPC contract bounds the
    // query in bytes (MAX_QUERY_LEN) while WinUI hands the GUI UTF-16 units.
    // std::nullopt reports text the encoder cannot represent at all (an unpaired
    // surrogate); the caller leaves that to the encoder so the user still sees the
    // real IPC failure instead of a silently cleared result list.
    std::optional<std::size_t> Utf8Length(std::wstring_view query);

    // Longest enabled scanning root that contains the path (doc 34 keeps identity away
    // from lossy strings, but the identity plane is addressed by root id, so the GUI has
    // to resolve it).  Returns 0 when no root matches, which the caller treats as
    // "Related is unavailable for this object" rather than as an error.
    std::int64_t ResolveRootId(
        std::wstring const& path,
        std::vector<omni::ipc::RootInfo> const& roots);

    // Deterministic byte size rendering ("-", "0 B", "1.0 KB", "1.0 MiB").  Never
    // overflows: the largest u64 renders as a TiB magnitude value.
    std::wstring FormatByteSize(std::optional<std::uint64_t> bytes);

    // Local date-and-time rendering for a millisecond epoch; empty for no value and a
    // stable marker for a value outside the representable range.
    std::wstring FormatEpochMs(std::optional<std::uint64_t> milliseconds);

    // Doc 64: cross-query object buffer.  Identity only, bounded, insertion-ordered.
    class FileBuffer
    {
    public:
        bool Add(std::uint64_t objectId);
        bool Remove(std::uint64_t objectId);
        bool Toggle(std::uint64_t objectId);
        bool Contains(std::uint64_t objectId) const;
        void Clear();
        std::size_t Size() const;
        bool Full() const;
        std::vector<std::uint64_t> Snapshot() const;

    private:
        std::vector<std::uint64_t> ids;
    };
}
