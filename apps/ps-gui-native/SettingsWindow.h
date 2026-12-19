#pragma once
#include "SettingsWindow.g.h"
#include "insights/ModelDownload.h"
#include <cstddef>
#include <cstdint>
#include <functional>
#include <optional>
#include <string>

namespace winrt::OmniRepere::implementation
{
    // One observation of the background index service, taken on the settings
    // worker thread and painted on the UI thread by RenderServiceState.
    //
    // It is declared here rather than inside SettingsWindow.cpp because the
    // renderer is a member: the counts come from Request::IndexStatus and the
    // liveness bit from Request::Ping, and the two must reach the XAML tree as
    // one atomic update so the lamp and the progress line can never disagree.
    struct ServiceSnapshot
    {
        // True when Ping reached the query plane and a Pong came back.
        bool connected = false;

        // Extra wording for the secondary line: the failure reason while red,
        // or a queue note while green.  Never replaces the action status text.
        std::wstring detail;

        std::uint64_t indexedFiles = 0;

        // Union of the roots' honest census denominators (`visited + skipped`).
        // Zero until a root has published a complete census, in which case the
        // progress line reports only `indexed` and marks the tree as still scanning
        // rather than inventing a denominator.
        std::uint64_t expectedFiles = 0;

        // Entries those censuses skipped by policy (hidden/dot names, symlinks,
        // exclusion rules).  Display-only, and only shown when nonzero so the
        // healthy line stays short.
        std::uint64_t skippedFiles = 0;

        // True when at least one enabled root still reports needsReconcile, i.e.
        // its census has not settled.  Summed counters can line up with the old
        // denominator in that window, so the light line uses this bit to refuse
        // the "已完成" badge until every walk has published its own census.
        bool censusPending = false;

        // True only when every enabled root has published a census already, so
        // `expectedFiles` covers the whole enabled tree.  The engine registers
        // roots asynchronously and reports the live counters of a root it has
        // not registered yet as zeros, so a frame taken during startup sums a
        // partial tree; the light line then reports progress without a
        // percentage instead of dividing by a fraction of the corpus
        // (KI-2026-11-08 startup frame).  A daemon that cannot answer an empty
        // root list is left settled: `expectedFiles` is then zero and the line
        // already refuses a denominator on its own.
        bool censusSettled = true;

        std::uint64_t pendingChanges = 0;

        std::uint64_t heavyPending = 0;

        // Deep-analysis liveness layered on top of `heavyPending`: jobs the
        // worker has popped but not finished.  The durable pending row is
        // still present for those, so completion needs both counters at zero.
        std::uint64_t heavyInFlight = 0;

        // Durable heavy completions, the numerator of the heavy progress line
        // (KI-2026-11-08).  The denominator is done + pending; `heavyInFlight`
        // is not added because an in-flight job still holds its pending row.
        std::uint64_t heavyDone = 0;

        // True when the durable backlog census hit its page budget, making
        // `heavyPending` a lower bound rather than an exact depth.
        bool heavyPendingSaturated = false;

        // True when the completion census hit its page budget, making
        // `heavyDone` (and therefore the denominator) a lower bound.
        bool heavyDoneSaturated = false;

        // Whether the backend can run deep analysis at all.  False means a
        // non-zero backlog will never drain on its own.
        bool heavyEnabled = true;

        // KI-2026-11-08-01 legacy-row sample backfill (head/tail XXH3 for
        // oversized files).  `known` is false against a pre-v36 daemon, and a
        // known zero denominator means no root runtime is attached; neither
        // may be painted as "已完成".
        bool sampleBackfillKnown = false;
        std::uint64_t sampleBackfillPendingRoots = 0;
        std::uint64_t sampleBackfillRootsTotal = 0;

        // v44 media-tool discovery.  `known` is false against a daemon that
        // could not answer; the Settings card then says "未报告" instead of
        // painting a missing FFmpeg red.
        bool mediaToolsKnown = false;
        bool ffmpegAvailable = false;
        bool ffprobeAvailable = false;
        std::wstring ffmpegPath;
        std::wstring ffprobePath;

        bool paused = false;

        // False when IndexStatus could not be read at all.  The progress line then says
        // so instead of rendering the zeros of a default-constructed snapshot, which would
        // read as "0 files, finished" against a service that is actually answering.
        bool counts = false;

        // Identity of the scan-root set this observation saw.  The initial Load can beat
        // the daemon's root registration and paint an empty list, so the renderer compares
        // this against the set the rows were painted from and asks for one reload when the
        // two disagree (KI-2026-11-09 startup race).  It stays empty when IndexStatus could
        // not be read, because a failed probe is not evidence that the roots changed.
        std::wstring rootSignature;

        // KI-2026-11-14-01 idle-only ingest policy, read back from IndexStatus.  `idleWait`
        // is true while the daemon is holding ingest because the machine is busy;
        // `cpuBusyPercent` is absent when the peer could not sample it.
        bool idleOnly = false;
        bool idleWait = false;
        std::optional<std::uint8_t> cpuBusyPercent;
        std::uint64_t idleProbeIntervalSecs = 300;
    };

    struct SettingsWindow : SettingsWindowT<SettingsWindow>
    {
        // ContentDialog answers collapsed to the three actions the model prompts use.
        enum class ModelDialogChoice
        {
            Primary,
            Secondary,
            Close,
        };
        SettingsWindow();
        ~SettingsWindow();

        void OnAddRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnNewRootKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnRefreshClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRemoveRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnToggleRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSaveExcludesClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnBrowseRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnOnboardingAddFolderClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnOnboardingLaterClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnOnboardingDismissClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnBrowseExcludeClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnHotkeyKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnSaveHotkeyClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnResetHotkeyClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSavePreferencesClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRootSelectionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnReconcileRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRescanRootClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnIndexModeChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnThemeChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnIncludeHiddenToggled(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnGlobalIndexClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnHistoryToggleToggled(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnHistoryRetentionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnStartWithWindowsToggled(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnClearHistoryClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnClearPreviewCacheClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnExportDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRebuildIndexClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSaveAnalysisLanesClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSaveAnalysisPromptClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnSaveVlmSettingsClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnRefreshModelStatusClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        // Entering the model tab is the moment its six-lane panel becomes visible, so the
        // snapshot that panel holds must be taken then; a session that cached "未启用" before
        // the daemon armed heavy lanes would otherwise paint a stale answer until the next
        // explicit click.
        void OnSettingsPivotSelectionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnModelDownloadAllClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnModelDownloadRefreshClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnModelDownloadSourceChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnAnalysisMasterToggled(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnServiceControlClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnServiceRestartClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnMediaToolsDownloadClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnMediaToolsOpenFolderClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnMediaToolsRecheckClick(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void BeginLoad();
        winrt::event_token PreferencesChanged(winrt::Windows::Foundation::EventHandler<winrt::Windows::Foundation::IInspectable> const& handler);
        void PreferencesChanged(winrt::event_token const& token) noexcept;

    private:
        struct Implementation;
        std::unique_ptr<Implementation> implementation;
        friend struct SettingsSubmitHelper;

        void SubmitLoad();
        // Probe-driven refresh of the scan-root rows.  Unlike SubmitLoad it reports a full
        // queue quietly: the user did not ask for this request, so a transient rejection must
        // not replace the action line with an error sentence.
        void SubmitRootsReload();
        void SubmitDismissOnboarding();
        void BrowseForRoot();
        void SubmitAddRoot(std::wstring const& root, std::wstring const& label);
        void AddRootFromInput();
        void SubmitRemoveRoot(std::int64_t rootId);
        void SubmitToggleRoot(std::int64_t rootId, bool enabled);
        void SubmitExcludeRules(std::vector<std::wstring> const& directories);
        void SubmitSaveHotkey(std::wstring const& hotkey);
        void SubmitSavePreferences(std::wstring const& terminal,
            bool reducedMotion, bool fuzzy, bool semantic, bool previewDefault, bool previewRemember,
            int previewHoverDelayIndex, bool blurHide, bool invokeSelectAll);
        void SubmitSetIndexMode(int modeIndex);
        void SubmitSetAppearance(int themeIndex, int densityIndex);
        void SubmitSetIncludeHidden(bool includeHidden);
        void SubmitGlobalIndexing(bool pause);
        void SubmitRootMaintenance(std::int64_t rootId, bool rescan);
        void SubmitSetHistoryEnabled(bool enabled);
        void SubmitSetHistoryRetention(std::uint32_t retentionDays);
        void SubmitClearHistory();
        void SubmitClearPreviewCache();
        void SubmitDiagnostics();
        void SubmitRebuildIndex();
        // Runtime analysis lanes.  LLM and CLIP are the expensive lanes, so they stay off
        // until the user opts in here; video ASR is disabled by the number zero.
        void SubmitSetAnalysisLanes(bool l2, bool l2Clip, bool videoFrames,
            std::uint64_t videoAsrSeconds, bool concepts, bool idleOnly,
            std::wstring captionPrompt);
        // The prompt box owns its own save button, so a wording change does not have to
        // ride on a lanes write that would restate values the user may not have looked at.
        void SubmitSetCaptionPrompt(std::wstring captionPrompt);
        // Model tab: llama.cpp sizing rows are runtime, not index structure.  A save retires
        // the live llama-server child and the next analysis request starts a new one with the
        // written values, so no rescan is involved.  AutoProbe commits a delete of the path row
        // so the shipped search order wins again.
        void SubmitSaveVlmSettings(std::uint32_t threads, std::uint32_t ctxTokens,
            std::uint32_t maxNewTokens, std::uint32_t imageSide,
            std::wstring serverPath, bool autoProbe);
        // Six-channel model status is query-on-click, never polled, so the worker thread only
        // answers the exact question the operator asked and no idle traffic reaches the daemon.
        // `quiet` is for refreshes the user did not click: the rebuild is still de-duplicated
        // by the action queue, but it neither marks the window busy nor rewrites the action
        // status line that belongs to the last thing the operator did.
        void SubmitRefreshModelStatus(bool quiet = false);
        // Download plane.  The daemon accepts a bounded id list plus a source; the panel
        // persists its own source/mirror choice first so the next open shows what the user
        // last picked even if the request is rejected.
        void SubmitModelDownloadStart(std::vector<std::wstring> ids, std::wstring sourceKind,
            std::wstring mirror);
        // One submit path for "fetch these ids", shared by the batch button and the per-row
        // retry.  The mirror box holds a site address rather than a template, so it is
        // resolved here for instant feedback and resolved again by the worker.
        void SubmitModelDownloadForIds(std::vector<std::wstring> ids);
        // Feature packs: one analysis feature is a set of files (OCR det+rec+cls+dict,
        // CLIP vision+tokenizer+text+projection, VLM weights+projection, ASR VAD+model+
        // vocabulary).  The pack button submits exactly the members that are neither
        // installed nor already in flight.  A single artifact row routes through its
        // pack too, so a deliberate manual install still tells the user which feature
        // it belongs to and whether that feature is currently switched off.
        void SubmitModelDownloadPack(std::wstring packId);
        // Single artifact row action: the same dependency prompt as its pack, then the
        // one id the user asked for.
        void SubmitModelArtifactDownload(std::wstring id);
        // Lane policy write without touching the caption prompt: enabling a feature
        // from a download prompt must not silently rewrite the wording box.
        void SubmitSetAnalysisLanesPolicy(bool l2, bool l2Clip, bool videoFrames,
            std::uint64_t videoAsrSeconds, bool concepts, bool idleOnly);
        // Mirror box availability follows the selected site and the busy flag together;
        // the selection handler and SetBusy both call this so neither can undo the other.
        void RefreshMirrorBoxAvailability();
        void SubmitModelDownloadCancel(std::vector<std::wstring> ids);
        // quiet is used by the 1 Hz probe: it must not overwrite the action line while the
        // user is watching something else, and it never parks the page.
        void SubmitModelDownloadStatus(bool quiet);
        void SubmitServiceProbe();
        // Two operator controls: the primary button means start while disconnected and
        // stop while connected; the restart button is only offered while connected and
        // performs stop-then-start under the same process-wide gate.
        void SubmitServiceToggle();
        void SubmitServiceRestart();
        bool ExportDiagnosticsText(std::wstring const& text, std::wstring const& folder,
            std::wstring& path, std::wstring& failure);
        std::int64_t SelectedRootId();
        void RenderRoots(std::vector<omni::ipc::RootInfo> const& roots);
        void RenderOnboarding(std::size_t rootCount, std::wstring const& state);
        void RenderStatus(std::wstring const& status, bool isError);
        // Paints the FFmpeg/FFprobe card from the same snapshot that drives the
        // service lamp, so the two can never describe different probes.
        void RenderMediaToolsState(ServiceSnapshot const& snapshot);
        void RefreshStartupRegistrationState();
        void RenderServiceState(ServiceSnapshot const& snapshot);
        // Paints the six lanes (bge / ocr / det / clip / vlm / asr) from one answer.  An empty
        // vector with a non-empty failure renders the failure sentence instead of six zeros,
        // because a daemon that did not answer is not a daemon with six missing models.
        void RenderModelStatus(std::vector<omni::ipc::ModelLane> const& lanes,
            std::wstring const& failure);
        // One row per downloadable artifact, plus a cancel button only while that row is
        // active.  Rows are rebuilt rather than mutated so a shrinking status answer cannot
        // leave a stale button behind.
        void RenderDownloadRows(std::vector<omni::ipc::ModelDownloadRow> const& rows,
            std::wstring const& failure);
        // Feature-pack strip above the per-artifact rows: one button per pack, showing
        // ready/total and byte progress.  Rebuilt with the rows so both views agree.
        void RenderModelPacks(std::vector<omni::insights::ModelDownloadRow> const& rows);
        std::vector<omni::insights::ModelDownloadRow> DownloadViewSnapshot();
        // True when the pack's feature is currently switched on.  bge/ocr are core
        // retrieval lanes without a switch, so they always count as on.
        bool PackFeatureEnabled(std::wstring const& packId);
        // Applies the lane write that turns the pack's feature on (and the master
        // switch when needed).  Never touches the caption prompt.
        void EnablePackFeature(std::wstring const& packId);
        // Asks, before a download that belongs to a switched-off feature, whether to
        // enable that feature as well.  Primary = enable + download, Secondary =
        // download only, Close = cancel.
        void PromptDownloadWithFeature(std::wstring const& packId,
            std::vector<std::wstring> ids);
        // One attached ContentDialog at a time, posted back through the dispatcher so
        // no XAML object is touched off the UI thread.
        void ShowModelDialog(std::wstring title, std::wstring body, std::wstring primary,
            std::wstring secondary, std::wstring close,
            std::function<void(ModelDialogChoice)> done);
        // Builds the official-download buttons once at construction.  Buttons are created here
        // rather than in XAML so the catalog stays a plain array LogicProbe can reason about and
        // the page does not carry eleven hand-maintained blocks.
        void BuildModelLinks();
        void SetBusy(bool busy);
        HWND OwnerHandle();
        bool PickFolderWithNativeDialog(HWND owner, std::wstring const& title, std::wstring& result,
            std::wstring& failure);

        winrt::event<winrt::Windows::Foundation::EventHandler<winrt::Windows::Foundation::IInspectable>> preferencesChanged;
    };
}

namespace winrt::OmniRepere::factory_implementation
{
    struct SettingsWindow : SettingsWindowT<SettingsWindow, implementation::SettingsWindow>
    {
    };
}
