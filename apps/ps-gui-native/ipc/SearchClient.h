#pragma once
#include <cstdint>
#include <chrono>
#include <array>
#include <functional>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

namespace omni::ipc
{
    // Every request has an absolute deadline, never an unbounded wait.  The settings
    // lamp probes once per second, so a dead or busy daemon must cost a few hundred
    // milliseconds rather than the old fixed 10 s per pipe chunk.
    inline constexpr std::uint32_t DefaultControlTimeoutMs = 10000;
    inline constexpr std::uint32_t DefaultPingTimeoutMs = 750;
    inline constexpr std::uint32_t DefaultShutdownTimeoutMs = 10000;
    inline constexpr std::uint32_t DefaultSearchTimeoutMs = 20000;
    inline constexpr std::uint32_t DefaultStreamSearchTimeoutMs = 60000;

    // Mirrors messages.rs MAX_PREVIEW_CHARS, which this header cannot include
    // (ProtocolContract.h expects pch.h first).  The protocol probe compares this
    // value with the backend's MAX_PREVIEW_CHARS, so the two cannot drift silently.
    inline constexpr std::uint32_t MaxDocumentPreviewChars = 8192;

    // postcard Option<bool> has three states, and "the daemon did not answer the
    // platform signal" must not be painted as "false".  The status strip shows
    // Unknown as unknown and only renders a concrete battery/presentation hint
    // when the backend actually reported one.
    enum class SignalTriState
    {
        Unknown,
        False,
        True,
    };

    // ipc/WireFormat.h owns the definition; SearchClient.h may not include it (the
    // dependency runs the other way), so the encoder entry point forward declares it.
    namespace wire
    {
        class ByteWriter;
    }

    // One matched media scene over the wire (messages.rs SceneView, capped by
    // SCENES_PER_EVIDENCE_MAX = 16 on the engine side).
    struct SceneHit
    {
        std::uint32_t startSeconds{};
        std::wstring label;
        std::wstring text;
    };

    // messages.rs GroupSample: one known copy of a ContentIdentity group.  The wire
    // order is object_id, name, path, and name is the leaf while path is the full
    // location, so the pair stays two fields rather than one string a caller guesses at.
    struct GroupSample
    {
        std::uint64_t objectId{};
        std::wstring name;
        std::wstring path;
    };

    struct SearchResult
    {
        std::uint64_t objectId{};
        double score{};
        std::wstring kind;
        std::wstring name;
        std::wstring path;
        std::uint16_t duplicates{};
        std::optional<std::array<std::uint8_t, 32>> groupToken;
        std::vector<GroupSample> duplicateSamples;
        std::optional<std::uint64_t> indexedSize;
        std::optional<std::uint64_t> indexedMtimeMs;
        // v40 (A3): near-duplicate neighbour count from the published simhash
        // plane. Zero on a pre-v40 daemon or when no neighbour data exists.
        std::uint16_t similar{};
        std::wstring evidenceLabel;
        std::wstring evidenceSnippet;
        // v40 (A2): server-proven match spans inside `evidenceSnippet`, as
        // UTF-8 byte ranges [start, end). Empty when the evidence carries no
        // spans (name/path/semantic rows or a pre-v40 daemon), in which case
        // the GUI falls back to its local approximation.
        std::vector<std::pair<std::uint32_t, std::uint32_t>> highlightSpans;
        std::uint16_t extraMatches{};
        std::optional<std::uint32_t> bestTimestampSeconds;
        std::optional<std::uint32_t> page;
        // 1-based PPTX slide in verified playback order (PR-4).  Independent
        // of `page`: only PDFs carry a page anchor.
        std::optional<std::uint32_t> slide;
        // v30: the front-most content hit's human-readable section label
        // (EPUB chapter, Batch 4C heading lane).  Absent for machine anchors
        // (page-N / slide-N / scene-N) and for a v29 daemon.  Forwarded
        // verbatim as the preview locator so a re-parse opens the chapter.
        std::optional<std::wstring> section;
        // Bounded matched-scene list; a wire peer that declares more than the
        // engine's hard cap is rejected by the decoder.
        std::vector<SceneHit> scenes;
    };

    struct SearchFilters
    {
        std::vector<std::wstring> extensions;
        std::vector<std::wstring> kinds;
        // SearchFilter::MTimeStart (inclusive, epoch milliseconds). Zero means
        // "no time restriction"; the §34 "放宽时间" action resets it.
        std::uint64_t modifiedAfterMs{};
        // SearchFilter::MTimeEnd (inclusive, epoch milliseconds).  nullopt means "no upper
        // bound"; a window whose end precedes its start keeps only the start, because the
        // daemon rejects a reversed range (MtimeRangeReversed) instead of answering.
        std::optional<std::uint64_t> modifiedBeforeMs;
        // SearchFilter::RootId.  nullopt or 0 means "any root"; the daemon rejects id 0.
        std::optional<std::uint64_t> rootId;
        // SearchFilter::PathPrefix (doc 17.1 position-within): every hit path has to live
        // under this directory.  Empty means "anywhere".
        std::wstring pathPrefix;
    };

    // The wire carries a Vec<SearchFilter> whose length precedes the items, so the count and
    // the items must come from one normalized plan (ADR-IPC-WIRE-002).
    // PlanSearchFilters is the only place that decides which filters exist: it drops picks
    // the daemon would reject (kinds outside the fixed vocabulary, blank or malformed
    // extensions, id 0, a reversed time window) and throws when the request would exceed
    // MAX_SEARCH_FILTERS.  WriteSearchFilters is the only writer, so a lying length cannot
    // be produced by editing one of the two request encoders alone.
    enum class SearchFilterTokenKind : std::uint8_t
    {
        Extension,
        RootId,
        Kind,
        MTimeStart,
        MTimeEnd,
        PathPrefix,
    };
    struct SearchFilterToken
    {
        SearchFilterTokenKind kind{ SearchFilterTokenKind::Extension };
        std::wstring text;
        std::uint64_t number{};
    };
    // messages.rs MAX_SEARCH_FILTERS.
    inline constexpr std::size_t MaxSearchFilters = 16;
    // messages.rs MAX_EXTENSION_LEN.
    inline constexpr std::size_t MaxExtensionFilterLen = 64;
    // A directory prefix longer than this is not a path the GUI produced.
    inline constexpr std::size_t MaxPathPrefixFilterChars = 4096;
    // Largest value the i64 wire field can carry.
    inline constexpr std::uint64_t MaxFilterEpochMs = 9223372036854775807ull;
    std::vector<SearchFilterToken> PlanSearchFilters(SearchFilters const& filters);
    void WriteSearchFilters(wire::ByteWriter& writer, SearchFilters const& filters);

    struct SearchOptions
    {
        bool fuzzy{ true };
        bool semantic{ true };
    };

    struct RootInfo
    {
        std::int64_t id{};
        std::wstring path;
        std::wstring label;
        bool enabled{};
    };

    struct IndexRootStatus
    {
        std::int64_t id{};
        std::wstring path;
        bool enabled{};
        bool needsReconcile{};
        std::uint64_t indexedFiles{};
        bool watcherAlive{};
        std::uint64_t permissionDeniedSkipped{};
        bool offline{};
        // Additive trailing v20 fields (ADR-IPC-WIRE-003): the honest census
        // denominator (`visited + skipped`) and the policy-skip count. A peer
        // older than v20 simply never writes them, so both stay zero and the
        // progress line falls back to `indexed + pending`.
        std::uint64_t expectedFiles{};
        std::uint64_t skippedFiles{};
        // Additive v41 fields (ADR-IPC-WIRE-003): the session-cumulative head/
        // tail sample count and the hash attempts that failed to read.  These
        // are trailing fields of every RootStatus, so they must be consumed
        // inside the per-root loop at v41+; leaving them unread desynchronises
        // the next root's id (see RootHashCountersMinor).
        std::uint64_t hashSamples{};
        std::uint64_t hashFailures{};
        // Additive v43 field: the subset of `skippedFiles` pruned by exclude
        // rules.  It is the final field of every RootStatus record.
        std::uint64_t excludedFiles{};
    };

    struct IndexStatus
    {
        std::vector<IndexRootStatus> roots;
        std::uint64_t objectDocs{};
        std::uint64_t contentDocs{};
        std::uint64_t pendingChanges{};
        bool paused{};
        std::uint64_t heavyPending{};
        std::vector<std::wstring> excludeDirs;
        bool includeHidden{};
        std::wstring indexMode;
        // Trailing governor signals (`Option<bool>`): Unknown means the platform
        // did not answer, which is different from a definite false.
        SignalTriState onBattery{ SignalTriState::Unknown };
        SignalTriState userUninterruptible{ SignalTriState::Unknown };
        // Runtime analysis lanes (trailing v17 fields).  The defaults mirror the
        // backend's default policy so a status frame from an older daemon still
        // renders a truthful "these lanes are off / these are on" panel.
        bool l2{};
        bool l2Clip{};
        bool videoFrames{ true };
        std::uint64_t videoAsrSeconds{ 600 };
        bool concepts{ true };
        // KI-2026-11-01-02: durable heavy-backlog census.  `heavyPending`
        // counts rows that still exist, so a saturated census means "at least
        // this many", never an exact depth.  `heavyEnabled` defaults to true
        // so a status frame from a daemon that cannot answer never renders as
        // "deep analysis disabled".
        bool heavyPendingSaturated{};
        std::uint64_t heavyInFlight{};
        bool heavyEnabled{ true };
        // KI-2026-11-08: durable heavy completions.  The denominator of the
        // separated heavy progress line is `heavyDone + heavyPending`; an
        // in-flight job still holds its pending row, so it is not added.
        // A daemon older than v24 sends nothing and these default to zero.
        std::uint64_t heavyDone{};
        bool heavyDoneSaturated{};
        // KI-2026-11-08: true when every enabled, reachable root has published
        // a complete census denominator. A daemon older than v25 sends nothing,
        // so `censusSettledKnown` stays false and the caller falls back to its
        // watcher/offline heuristic instead of trusting the default.
        bool censusSettledKnown{};
        bool censusSettled{};
        // KI-DOC-OBS-1: durable parse-failure evidence. A v26 daemon ends the
        // frame before this group, so `parseFailureKnown` stays false and the
        // diagnostics pane never claims "no failures" from a missing field.
        bool parseFailureKnown{};
        std::uint64_t parseFailures{};
        bool parseFailuresSaturated{};
        std::uint64_t extractErrorsSession{};
        // KI-2026-11-14-01 idle-only indexing (trailing v33 fields).  A daemon
        // older than v33 ends the frame at `extractErrorsSession`, so the
        // defaults below render "policy off, probe every 300 s" -- the same
        // behaviour that daemon actually had.
        bool idleOnly{};
        bool idleWait{};
        std::optional<std::uint8_t> cpuBusyPercent;
        std::uint64_t idleProbeIntervalSecs{ 300 };
        // KI-2026-11-08-01 sample-backfill progress (trailing v36 pair).  A v35
        // daemon ends the frame before this group, so `sampleBackfillKnown`
        // stays false and callers must not read "0 of 0" as "complete".
        bool sampleBackfillKnown{};
        std::uint64_t sampleBackfillPendingRoots{};
        std::uint64_t sampleBackfillRootsTotal{};
        // Heavy-lane backfill progress (trailing v41 pair).  A v40 daemon ends
        // the frame before this group, so callers must not read "0 of 0" as
        // "complete".
        bool heavyBackfillKnown{};
        std::uint64_t heavyBackfillPendingRoots{};
        std::uint64_t heavyBackfillRootsTotal{};
        // v44 media-tool discovery.  `mediaToolsKnown` stays false when a v43
        // daemon ends the frame before this group, so the Settings panel never
        // renders "not found" from a field the peer could not answer.
        bool mediaToolsKnown{};
        bool ffmpegAvailable{};
        bool ffprobeAvailable{};
        std::optional<std::wstring> ffmpegPath;
        std::optional<std::wstring> ffprobePath;
    };

    struct SearchRequest
    {
        std::wstring query;
        std::size_t topK{ 50 };
        SearchFilters filters;
        SearchOptions options;
    };

    struct SearchReply
    {
        std::uint64_t requestId{};
        std::uint64_t generation{};
        std::vector<SearchResult> hits;
        std::wstring error;
        // Start is protocol progress, not an empty result set. Consumers still
        // receive its request id so cancellation can target the active burst.
        bool startFrame = false;
        // Paged replies carry the true ranking size (ADR-IPC-WIRE-005) and
        // the cursor that walks it (None on the last page).
        std::uint64_t total{};
        bool hasTotal{ false };
        std::optional<std::uint64_t> nextCursor;
    };

    // Personal plane (doc 25.3, rendered by the Inspector Info tab).
    struct FileNote
    {
        std::int64_t id{};
        std::wstring path;
        std::wstring title;
        std::wstring body;
        std::int64_t createdMs{};
        std::int64_t updatedMs{};
    };

    // One persisted query definition (doc 56 Smart Collection, shown as the
    // 已存搜索 facet).  `title` is the daemon's upsert key, so it names one row
    // uniquely and is what the facet hands back when a saved search is replayed.  The
    // wire also carries the id and three optional snapshots the REFINE column does not
    // render; the id is kept because deleting a definition has to name its row, and the
    // snapshots are consumed and dropped so the trailing-byte check still holds.
    struct SavedSearch
    {
        // The daemon row identity.  The REFINE column keys on the title, but a delete
        // cannot: Request::DeleteSmartCollection takes the id.
        std::int64_t id{};
        std::wstring title;
        std::wstring query;
        // insights::EncodeSavedFilters snapshot of the facets and scope a replay has to
        // restore (doc 56).  Empty means the definition carries no filter at all.
        std::wstring filter;
        // The persisted view token (doc 57): list, details, gallery or timeline.
        std::wstring view;
    };

    // Doc 25.2: a Collection is a lightweight logical reference set -- it never copies the
    // file it points at.  `memberCount` only exists on the panel view (CollectionList);
    // the per-file answer (FileCollections) carries no count, so it stays 0 rather than
    // becoming a guess the Action Panel could render as a fact.
    struct CollectionInfo
    {
        std::int64_t id{};
        std::wstring title;
        std::wstring description;
        std::int64_t memberCount{};
    };

    // Directory aggregate row (hierarchical view; display projection only).
    struct HierarchyRow
    {
        std::wstring path;
        double score{};
        std::uint32_t hits{};
    };

    // One model lane reported by the daemon (bge=text-embed/ocr/det/clip/vlm/asr).
    struct ModelLane
    {
        std::wstring name;
        bool ready{};
        // False when the user switched the lane off; such a lane is
        // intentionally absent, not a missing artifact.
        bool enabled{ true };
        std::wstring detail;
    };

    // messages.rs ModelDownloadState, declaration order preserved because the
    // wire carries the postcard ordinal rather than a name.
    enum class ModelDownloadState : std::uint8_t
    {
        Queued,
        Downloading,
        Verifying,
        Done,
        Failed,
        Cancelled,
        // Not installed and not queued.  Sent for fresh-install catalog rows so
        // the panel can offer a download instead of showing in-flight work.
        Missing,
    };

    // One bounded download row. `done` is durable bytes on disk (including a
    // reused `.part` prefix reported by `resumeBytes`); `total` is the
    // catalog's expected size. `message` is short display text, never a path.
    struct ModelDownloadRow
    {
        std::wstring id;
        ModelDownloadState state{ ModelDownloadState::Queued };
        std::uint64_t done{};
        std::uint64_t total{};
        std::uint64_t resumeBytes{};
        std::wstring message;
    };

    // messages.rs PreviewLocator.  A verified position is either a PDF page, a
    // slide in presentation order, or a human-readable section label; None is a
    // first-class answer because the RC index cannot prove DOCX pages or XLSX
    // cells, and a fabricated position is worse than none.
    enum class DocumentPreviewLocatorKind : std::uint8_t
    {
        Page,
        Slide,
        Section,
        None,
    };

    struct DocumentPreviewLocator
    {
        DocumentPreviewLocatorKind kind{ DocumentPreviewLocatorKind::None };
        std::uint32_t page{};
        std::uint32_t slide{};
        std::wstring section;
    };

    // messages.rs PreviewMode.  RenderPage is the PR-3 capability; a v26 daemon
    // answers Unsupported instead of failing the frame, so a client may ask.
    enum class DocumentPreviewMode : std::uint8_t
    {
        TextContext,
        RenderPage,
    };

    // messages.rs PreviewStatus.
    enum class DocumentPreviewStatus : std::uint8_t
    {
        Ok,
        NotIndexed,
        Stale,
        NoText,
        Unsupported,
        // v34: extraction was skipped or failed, so this generation holds no
        // body text.  Not the claim NoText makes, which is that the parser ran
        // and the format carried none (KI-2026-11-16-02).
        ExtractSkipped,
    };

    // messages.rs PreviewSource: which authority produced the text.
    enum class DocumentPreviewSource : std::uint8_t
    {
        Segment,
        Reparse,
        Evidence,
        BodyPrefix,
    };

    // One OCR line rectangle in the source image's pixel space (wire v32).
    struct PreviewSegmentBox
    {
        std::int32_t x0{};
        std::int32_t y0{};
        std::int32_t x1{};
        std::int32_t y1{};
    };

    // Source image size the boxes were measured in plus at most
    // MaxPreviewSegmentBoxes rectangles.  Absent means the passage has no
    // measured overlay and the GUI must draw plain text.
    struct PreviewSegmentGeometry
    {
        std::uint32_t imageWidth{};
        std::uint32_t imageHeight{};
        std::vector<PreviewSegmentBox> boxes;
    };

    struct DocumentPreviewSegment
    {
        DocumentPreviewLocator locator;
        std::wstring text;
        std::optional<PreviewSegmentGeometry> geometry;
    };

    struct DocumentPreviewContent
    {
        std::uint64_t objectId{};
        std::wstring path;
        DocumentPreviewStatus status{ DocumentPreviewStatus::NotIndexed };
        std::optional<DocumentPreviewSource> source;
        std::vector<DocumentPreviewSegment> segments;
        std::uint32_t moreSegments{};
    };

    // One bounded request: the daemon re-verifies (object_id, path, size, mtime)
    // against the index generation and answers Stale rather than returning the
    // text of a file that changed under the index.
    struct DocumentPreviewRequest
    {
        // Zero asks the daemon to resolve the root from the object id; the
        // reply re-verifies the identity before reading any text.
        std::uint64_t rootId{};
        std::uint64_t objectId{};
        std::wstring path;
        std::optional<std::uint64_t> expectedSize;
        std::optional<std::int64_t> expectedMtimeMs;
        std::optional<std::uint64_t> segmentId;
        DocumentPreviewLocator locator;
        DocumentPreviewMode mode{ DocumentPreviewMode::TextContext };
        std::uint32_t maxChars{ MaxDocumentPreviewChars };
    };

    // messages.rs ReanalyzeJobState / ReanalyzeJobStatus (PR-5.0).  Absent is
    // deliberately distinct from Pending: no accepted request means the object
    // was never asked for and must not be rendered as queued.
    enum class ReanalyzeJobState : std::uint8_t
    {
        Absent,
        Pending,
        Done,
        Failed,
    };

    struct ReanalyzeJobStatus
    {
        std::uint64_t rootId{};
        std::uint64_t objectId{};
        // A durable queue row exists for (root_id, object_id).
        bool queued{};
        ReanalyzeJobState state{ ReanalyzeJobState::Absent };
        std::uint8_t errorCode{};
        std::uint32_t rootPending{};
        std::uint32_t rootDone{};
        std::uint32_t rootFailed{};
    };

    class SearchClient
    {
    public:
        SearchClient();
        ~SearchClient();
        SearchClient(SearchClient const&) = delete;
        SearchClient& operator=(SearchClient const&) = delete;
        SearchClient(SearchClient&&) = delete;
        SearchClient& operator=(SearchClient&&) = delete;

        SearchReply SearchFiltered(SearchRequest const& request);

        // Paged search (ADR-IPC-WIRE-006): one bounded page cut from the same
        // cursor-independent ranking as SearchPage, with fuzzy/semantic options
        // so the quick bar keeps a single path for preview on and off.  Like
        // SearchFiltered it never throws; failures arrive through `error`.
        SearchReply SearchPage(SearchRequest const& request, std::uint64_t cursor);
        SearchReply StreamSearchFiltered(
            SearchRequest const& request,
            std::function<void(SearchReply const&)> const& onBatch);

        std::vector<RootInfo> ListRoots();
    IndexStatus GetIndexStatus();
    // Test seam: decode an MSG_INDEX_STATUS payload with the production field
    // order and version gates.  The contract probe drives this with real
    // backend frames so a one-sided wire change fails here, not at runtime.
    static IndexStatus DecodeIndexStatusPayload(
        std::vector<std::uint8_t> const& payload, std::uint16_t protocolMinor);
    std::vector<std::wstring> GetExcludeDirs();
        std::wstring GetSetting(std::wstring const& key);
        std::wstring PutSetting(std::wstring const& key, std::wstring const& value);
        std::wstring DeleteSetting(std::wstring const& key);
        std::wstring AddRoot(std::wstring const& root, std::wstring const& label);
        std::wstring RemoveRoot(std::int64_t rootId);
        std::wstring SetRoot(std::int64_t rootId, bool enabled);
        std::wstring PauseIndexing();
        std::wstring ResumeIndexing();
        std::wstring ReconcileRoot(std::int64_t rootId);
        std::wstring RescanRoot(std::int64_t rootId);
        std::wstring SetIncludeHidden(bool includeHidden);
        std::wstring SetIndexMode(std::wstring const& mode);
        std::wstring SetExcludeDirs(std::vector<std::wstring> const& directories);
        // Runtime analysis lanes.  videoAsrSeconds is clamped by the daemon to
        // MAX_VIDEO_ASR_SECONDS; the GUI refuses values above 3600 before it
        // builds a frame, and re-reads GetIndexStatus afterwards to prove the
        // write landed rather than trusting the ack text.
        std::wstring SetAnalysisLanes(bool l2, bool l2Clip, bool videoFrames,
            std::uint64_t videoAsrSeconds, bool concepts);
        // KI-2026-11-14-01: idle-only ingest policy.  `intervalSecs` is the
        // OS-probe cadence and must be inside [300, 3600]; the GUI always sends
        // 300.  Like every control call it throws on transport failure, and the
        // Ack is not proof of effect -- callers re-read GetIndexStatus.
        std::wstring SetIdlePolicy(bool idleOnly, std::uint64_t intervalSecs);
        void CancelSearch(std::uint64_t requestId);
        // KI-2026-11-14-05: drops one in-flight document preview.  A stale or
        // already-finished id is Acked with no side effect, so the GUI can send
        // this from a deadline timer without racing the reply.
        void CancelDocumentPreview(std::uint64_t requestId);
        std::vector<std::wstring> Capabilities();
        std::wstring ClearPreviewCache();

        // Service lifecycle.  These follow the throwing convention of the control calls
        // above, because the only caller is the settings window's worker thread, which
        // already turns a thrown IPC failure into the red lamp / failure text.
        //
        // Ping returns the daemon's server_version.  It is answered by the query plane
        // itself, so a successful Ping means the endpoint the GUI actually queries is
        // alive -- an endpoint that merely exists is not enough.
        std::wstring Ping(std::chrono::milliseconds timeout =
            std::chrono::milliseconds{ DefaultPingTimeoutMs });

        // Requests Shutdown and waits for Bye, then drops this thread's pooled
        // connection: the planes close their listeners immediately afterwards.
        void ShutdownDaemon(std::chrono::milliseconds timeout =
            std::chrono::milliseconds{ DefaultShutdownTimeoutMs });

        // Inspector and Quick Look on-demand planes (doc 17, 18, 59, 60, 62, 63).
        //
        // These never throw: an unavailable plane is reported through `error` so the
        // Inspector can render the reason (doc 59.4) instead of losing the tab.  Every
        // decoded collection is hard-bounded, and `topK` is clamped before it reaches
        // the wire, so a peer cannot drive an unbounded allocation from the GUI.
        std::optional<FileNote> GetFileNote(std::wstring const& path, std::wstring& error);
        std::optional<bool> GetFileFavorite(std::wstring const& path, std::wstring& error);
        std::vector<std::wstring> GetFileTags(std::wstring const& path, std::wstring& error);
        // Saved-search plane (doc 56).  PutSmartCollection upserts by title, so saving
        // the same name twice replaces the definition instead of duplicating it.  The
        // byte bounds are the daemon's own and are checked before anything is written
        // to the pipe, so an over-long query is never put on the wire.
        bool PutSmartCollection(SavedSearch const& search, std::wstring& error);
        // Newest update first, hard-bounded by wire::MaxSavedSearches.
        std::vector<SavedSearch> ListSmartCollections(std::wstring& error);
        // Deletes one definition.  The title is the upsert key but not the delete key:
        // Request::DeleteSmartCollection names the row by id, so a delete is only ever offered
        // for a row whose id the list actually carried.  An id the daemon would reject is
        // refused here, before anything reaches the pipe; a row that vanished in between comes
        // back through `error`, because the daemon answers Error rather than Ack.
        bool DeleteSmartCollection(std::int64_t id, std::wstring& error);
        // Personal-plane writes (doc 25.1 one-click favourite, doc 25.3 note editing).
        //
        // Every one of them checks the daemon's own byte bounds before the pipe is opened, so
        // a draft that could never be accepted never costs a round trip, and the message the
        // person reads does not depend on whether a daemon was reachable.  An Ack from the
        // daemon is not proof that anything changed -- PutFileFavorite answers Ack for both
        // "updated" and "unchanged" -- so callers re-read the state instead of believing the
        // acknowledgement.  None of them throw across the boundary.
        bool PutFileFavorite(std::wstring const& path, bool favorite, std::wstring& error);
        bool PutFileNote(std::wstring const& path, std::wstring const& title,
            std::wstring const& body, std::wstring& error);
        bool DeleteFileNote(std::wstring const& path, std::wstring& error);
        // Tag and collection plane (doc 68, doc 25.2).  Same contract as the two writes above:
        // the daemon's byte bounds are checked before the pipe is opened, nothing throws across
        // the boundary, and an Ack is only proof that the request was accepted -- callers re-read.
        bool PutFileTag(std::wstring const& path, std::wstring const& tag, std::wstring& error);
        bool DeleteFileTag(std::wstring const& path, std::wstring const& tag,
            std::wstring& error);
        std::vector<CollectionInfo> ListCollections(std::wstring& error);
        std::vector<CollectionInfo> GetFileCollections(std::wstring const& path,
            std::wstring& error);
        bool AddFileToCollection(std::int64_t collectionId, std::wstring const& path,
            std::wstring& error);
        bool RemoveFileFromCollection(std::int64_t collectionId, std::wstring const& path,
            std::wstring& error);
        // The daemon does not deduplicate collection titles (ps-business add_collection), so
        // creating one is only ever an explicit user choice and the new id comes back: the
        // caller has to add the file to exactly the collection it just made, never to a row
        // that happens to share the title (doc 25.2).
        std::optional<std::int64_t> CreateCollection(std::wstring const& title,
            std::wstring& error);
        std::vector<SearchResult> FindDuplicates(std::uint64_t rootId, std::uint64_t objectId,
            std::size_t topK, std::wstring& error);
        std::vector<SearchResult> FindSimilar(std::uint64_t rootId, std::uint64_t objectId,
            std::size_t topK, std::wstring& error);
        std::vector<SearchResult> FindPhotoSimilar(std::uint64_t rootId, std::uint64_t objectId,
            std::size_t topK, std::wstring& error);
        std::vector<SearchResult> FindVideoSimilar(std::uint64_t rootId, std::uint64_t objectId,
            std::size_t topK, std::wstring& error);
        std::vector<SearchResult> FindTimeNeighbors(std::uint64_t rootId, std::uint64_t objectId,
            std::int64_t windowMs, std::size_t topK, std::wstring& error);
        std::vector<SearchResult> ExpandContentGroup(std::array<std::uint8_t, 32> const& token,
            std::size_t topK, std::wstring& error);
        std::vector<HierarchyRow> HierarchyDirs(std::wstring const& query, std::size_t topK,
            std::wstring& error);
        std::wstring RequestPhotoPreview(std::wstring const& path, std::wstring& error);
        // PR-2: bounded text preview for one selected document row.  Returns false
        // and fills `error` on transport/decode failure; a daemon-side NoText,
        // NotIndexed, Stale or Unsupported answer is a successful call whose
        // status says why no text came back.
        bool RequestDocumentPreview(DocumentPreviewRequest const& request,
            DocumentPreviewContent& content, std::wstring& error,
            std::function<void(std::uint64_t)> const& onSent = {});
        // PR-5.0: queue one targeted re-extraction of an already-indexed
        // object.  rootId may be zero, which asks the daemon to resolve the
        // root from the object id.  Never throws: transport and decode
        // failures fill error, while a daemon-side rejection is a successful
        // call whose status has state Failed and a persisted error code.
        bool ReanalyzeObject(std::uint64_t rootId, std::uint64_t objectId,
            ReanalyzeJobStatus& status, std::wstring& error);
        std::vector<ModelLane> QueryModelStatus(std::wstring& error);

        // In-app model download plane (v39). The daemon owns the destination
        // directory; the GUI only names catalog artifact ids and a source.
        // Start/Cancel are Acked; progress is polled through
        // QueryModelDownloadStatus. None of these throw across the boundary.
        bool StartModelDownload(std::vector<std::wstring> const& ids,
            std::wstring const& sourceKind, std::wstring const& mirrorTemplate,
            std::wstring& error);
        bool CancelModelDownload(std::vector<std::wstring> const& ids,
            std::wstring& error);
        std::vector<ModelDownloadRow> QueryModelDownloadStatus(std::wstring& error);

    };

    /// True when `message` is one of the texts the named-pipe transport produces
    /// (endpoint gone, peer hung up, read/write failed or timed out) rather than a
    /// daemon-side error or a decode refusal.  The launcher renders the first group
    /// as "reconnecting", the second as a real failure.
    bool IsDaemonTransportFailure(std::wstring const& message);
}
