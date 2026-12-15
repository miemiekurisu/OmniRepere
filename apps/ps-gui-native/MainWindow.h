#pragma once
#include "ipc/SearchClient.h"
#include "insights/FileMeta.h"
#include "insights/MenuAnchor.h"
#include "insights/PreviewDecode.h"
#include "insights/PdfPageRender.h"
#include "insights/DuplicateExpansionCache.h"
#include "insights/SimilarGroupCache.h"
#include "insights/DuplicateFileActions.h"
#include "insights/PendingBatchPolicy.h"
#include "insights/FileOperations.h"
#include "insights/Marquee.h"
#include "platform/ShellIcons.h"
#include "MainWindow.g.h"
#include <chrono>
#include <functional>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>

namespace winrt::OmniRepere::implementation
{
    struct MainWindow : MainWindowT<MainWindow>
    {
        MainWindow();
        ~MainWindow();

        void OnSearchTextChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::TextChangedEventArgs const&);
        void OnSearchKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnRootKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnLauncherPreviewKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnFilterChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnFilterKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnResultKeyDown(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const&);
        void OnResultSelectionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const& arguments);
        void OnResultActivated(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::DoubleTappedRoutedEventArgs const&);
        void OnResultRightTapped(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::RightTappedRoutedEventArgs const&);
        void OnResultContainerChanging(Microsoft::UI::Xaml::Controls::ListViewBase const&, Microsoft::UI::Xaml::Controls::ContainerContentChangingEventArgs const&);
        void OnResultPointerMoved(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerPressed(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerReleased(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        // Guide 7.2 / Microsoft Tree view: the arrow, the two count capsules and the overflow
        // line are matched by automation id inside OnResultPointerPressed.  Pointer press is the
        // one authority: a template Click handler and the press path could both fire for the same
        // tap, and the second one toggled the group back shut.  Keyboard folding stays in
        // OnResultKeyDown; a UIA Invoke reaches the same button ids through the hit test.
        void OnResultPointerWheelChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerExited(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        // The footer's own "load more": a list dragged to its bottom has no notch, and an automation
        // probe has no wheel, so the same bounded page turn has to be reachable by click.
        void OnResultTrayLoadMore(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnPreviewToggleChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        // The one entry point for the preview switch: the checkbox and the shortcut both funnel here
        // so the flag, the control, the stored setting and the width cannot drift apart.
        void SetPreviewEnabled(bool enabled);
        // Guide 2.6 S4: the compact/expanded pair is one surface with two viewport sizes.  This is
        // the only writer of the expanded flag; the query, the type tab, the preview switch, the
        // Active Result and any pinned duplicate group survive the change by not being touched here.
        void SetExpandedBrowse(bool expanded);
        void ToggleExpandedBrowse();
        // Guide 2.5/10.4: when "remember my last choice" is off, the switch is the configured default
        // rather than the last thing the user clicked.  One helper because three moments have to agree
        // (first show, every show, every settings save) and a fourth writing it differently is the
        // drift this prevents.
        void ApplyPinnedPreviewDefault();
        void OnDetailsOpenClicked(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);
        void OnDetailsRevealClicked(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&);

        void SubmitPendingSearch();
        void ApplyPreferences();
        void EnsureHotkeyRegistered();
        // `invokedAt` is the moment the show command reached this process -- the hotkey, the tray
        // click, the tray menu item -- or the epoch when a caller has no honest moment to offer.  The
        // diagnostics show line is dated from it and reports -1 rather than inventing a start.
        void ShowLauncher(std::chrono::steady_clock::time_point invokedAt = {});
        // Guide 2.6/9.2: the tray's expanded browsing entry enters the same surface already in the S4
        // expanded browsing mode, so Esc may hide it directly instead of folding into a compact
        // state the user never asked for.
        void ShowLauncherExpanded(std::chrono::steady_clock::time_point invokedAt = {});
        void HideLauncher();
        void ShowSettings();
        void AdjustWindowBounds(int heightDp, bool animate = false, bool immediate = false);
        void SetResultViewport(std::size_t visibleRows);

    private:
        struct Implementation;
        std::unique_ptr<Implementation> implementation;
        static LRESULT CALLBACK ShellWindowProc(HWND window, UINT message, WPARAM wParam, LPARAM lParam,
            UINT_PTR subclassId, DWORD_PTR referenceData);
        omni::ipc::SearchFilters CurrentFilters();
        void SelectFilter(std::uint32_t filterIndex);
        void ApplyTypeFilter(std::uint32_t filterIndex);
        // Tab / Shift+Tab: move the type tab by one.  Answers false when the tabs are not on screen,
        // in which case the key keeps its native focus meaning.
        bool StepTypeFilter(bool forward);
        void NoteTypeFilterCounts(std::vector<omni::ipc::SearchResult> const& hits,
            std::wstring const& query, bool more);
        // Records the count a single type tab answered with.  A tab that goes out as an extension
        // set is answered by a batch that contains only rows of that tab, so its size is the tab's
        // own count -- exact when the batch finished short of the cap, a lower bound otherwise.
        // The unfiltered histogram cannot say this: its top-K can hold fifty videos and zero
        // documents while the document tab is holding ten txt files.
        void NoteNarrowedTypeFilterCount(std::uint32_t filterIndex, std::size_t count,
            std::wstring const& query, bool more);
        void RefreshTypeFilterLabels(std::wstring const& query);
        // Whether the tab underlined already has its whole answer on screen, in which case the daemon
        // must not be asked at all -- see the guard in ApplyTypeFilter for what counts as whole.
        bool TypeFilterAnswerIsLocal(std::wstring const& query);
        // Paints the selected tab out of the batch already held, ahead of any answer for it.  Answers
        // whether anything was painted, which is how ApplyTypeFilter avoids a blank frame.
        // settledAnswer is true only when the held batch IS this tab's whole answer (the local path,
        // which dispatches nothing), and only that paint may spend the click's settled-geometry
        // marker.  The projection painted ahead of a daemon request is provisional and must not.
        bool PaintTypeFilterProjection(std::wstring const& query, std::uint64_t traceId,
            bool settledAnswer);
        // Brings the next page of rows onto the card.  Page one is one viewport out of the batch in
        // hand; once that batch is exhausted the daemon is asked for the next page of the same
        // ranking (ADR-IPC-WIRE-005), so the answer a person can reach is bounded by the daemon
        // top-K ceiling rather than by one frame.  Answers whether anything was pulled, which is how
        // a scroll that reached the end of a finished answer stays quiet.
        bool ExtendResultPage();
        // Whether the list is scrolled to its bottom, and if so page it.  Called when the wheel
        // settles and when the keyboard walks off the last loaded row, never from a render pass.
        void MaybeExtendForScroll();
        // A downward wheel notch in the preview shape.  The page is the whole card there, so no
        // scroll extent exists and ScrolledNearEndDp can never fire; the delta is the request.
        void MaybeExtendOnWheelDown();
        // Queues one page request for the answer on screen.  False when a request is already in
        // flight, the walk has ended, or the answer carries no cursor -- which is how a scroll past
        // the last row of a finished answer stops touching the pipe.
        bool RequestNextResultPage();
        // Folds a page reply into the batch the card holds and repaints one viewport deeper.  Runs on
        // the UI thread; a reply whose answer epoch, generation or type tab has moved on is dropped,
        // and a failed reply ends the walk without clearing rows already shown.
        void MergeResultPage(std::uint64_t generation, std::uint32_t filter, std::uint64_t cursor,
            std::uint64_t epoch, std::vector<omni::ipc::SearchResult> hits, bool hasTotal,
            std::size_t total, std::optional<std::uint64_t> nextCursor, std::wstring error);
        // The page reply is a state change and not a paint, so it must run even when a newer search
        // frame already occupies the render slot: a dropped merge would leave the walk waiting on a
        // flag nothing would ever clear.  Its own one-slot hand-off gives it that guarantee; at most
        // one page is in flight, so one slot is the whole queue.
        void PostPageMerge(std::function<void()> action);
        void RunPageMerge();
        // The footer row under the list: how many results the answer has, and whether the card is
        // holding all of them.  Also the single place the tray height becomes known to geometry.
        void RefreshResultTray();
        void DispatchSearch(std::wstring const& query);
        void DispatchSearch(std::wstring const& query, omni::ipc::SearchOptions const& options,
            bool newGeneration);
        void RequestSemanticRefine();
        void SearchWorker();
        // refineFollows says that this batch finished with nothing and a semantic refine for the same
        // generation is already on its way, which makes the empty answer pending rather than confirmed.
        // semanticFrame says the request that produced it asked for the ANN leg, which is the only
        // honest evidence the GUI gets that a batch is the FUSED answer rather than the lexical pass
        // that ran ahead of it.  pageExtension says this pass is the SAME answer paged deeper rather
        // than a new one, so the histogram, the announcement and the speculative preview warm -- all
        // of which describe a batch arriving -- stay out of a scroll.
        // heldBatch says the batch to paint is one this window recorded itself -- a type tab or a
        // page turn inside an answer that has not changed.  Such a batch has already been folded,
        // counted and recorded, so the pass reads it instead of copying the whole answer to prove
        // that none of that has changed: the only copies it makes are the rows that go on the card.
        // Only a final frame that is not a page turn may spend a tab click's settled marker.
        void RenderResults(std::uint64_t generation, std::wstring const& error,
            std::vector<omni::ipc::SearchResult> hits, bool final, std::uint64_t traceId,
            bool refineFollows = false, bool semanticFrame = false, bool pageExtension = false,
            std::vector<omni::ipc::SearchResult> const* heldBatch = nullptr);
        void AttachPaintProbe(std::uint64_t traceId);
        void DetachPaintProbe();
        // Guide 11: the arrows move the Active Result and leave accessible focus where it was.  Claimed
        // on the root because the query box swallows the arrow that moves the caret.
        void MoveActiveResult(bool forward);
        void SelectNext();
        void SelectPrevious();
        // PageUp / PageDown (guide 11): move the Active Result by one visible page and keep the
        // keyboard where it already is -- the right column is never a paging target.
        void PageResults(bool forward);
        bool ToggleSelectedDuplicate(bool expand);
        void OpenSelectedResult();
        void RevealSelectedResult();
        void OpenTerminalForSelected();
        // Path-based forms used by the context menu: a menu is a modal pump and the list may
        // re-select while it is open, so a command runs against the captured path instead of
        // re-reading the active row afterwards.
        void OpenPath(std::wstring const& path);
        void RevealPath(std::wstring const& path);
        void OpenTerminalPath(std::wstring const& path);
        void ShowContextMenuForActiveRow();
        void ShowSelectedContextMenu(omni::insights::MenuAnchor const& anchor);
        void ShowShellContextMenu(omni::insights::MenuAnchor const& anchor);
        // KI-2026-11-14-02/03: what the duplicate-group menu knew when it opened.  A menu is a
        // modal pump, and the answer can be replaced while it is up, so every verb acts on this
        // snapshot rather than on the rows as they stand when the command returns.
        struct DuplicateMenuState
        {
            omni::insights::duplicates::DuplicateActionInput input{};
            omni::insights::duplicates::GroupToken token{};
            std::uint64_t generation{ 0 };
            // The parent row this menu was opened on.  A pending batch verb pins that row so
            // the census it waits for materialises in place instead of behind a collapsed group.
            std::int64_t objectId{ 0 };
            bool hasToken{ false };
        };
        // A batch verb chosen before the census arrived.  The expansion answer completes this
        // snapshot, and the destructive confirmation then names every physical location.  The
        // click is never silently dropped, and the verb never runs against a different group.
        struct PendingBatchDuplicate
        {
            DuplicateMenuState state{};
            omni::insights::duplicates::DuplicateAction action{
                omni::insights::duplicates::DuplicateAction::DeleteOtherCopies };
            // The wall-clock bound on the wait for this verb's census.  A daemon that never
            // answers must not leave the click remembered (and the status sentence frozen) for
            // the rest of the session: expiry cancels the verb and deletes nothing.
            omni::insights::duplicates::PendingBatchDeadline deadline{};
            // True when this verb is what pinned the parent group open.  Cancellation releases
            // only a pin this verb owns, so a group the person pinned by hand stays open.
            bool pinnedByPending{ false };
        };
        // The group census as the batch already describes it plus whatever the engine has
        // enumerated for this token.  Nothing when the row names no duplicate group.
        std::optional<DuplicateMenuState> CaptureDuplicateMenuState(
            omni::insights::MenuAnchor const& anchor);
        // Merge the cached census for this exact token and generation into the snapshot.  The
        // operation is idempotent and leaves expansionComplete false when no answer exists.
        bool MergeExpansionCensus(DuplicateMenuState& state);
        // Turns one menu verb into bounded physical targets and, after the confirmation, queues
        // the Recycle call.  A batch verb that has no census is refused and asks the engine for
        // the missing locations instead of deleting a sample set.
        void ExecuteDuplicateAction(omni::insights::duplicates::DuplicateAction action,
            DuplicateMenuState const& state);
        // Drops the remembered verb and stops its deadline, returning the verb so a caller that
        // already holds the census can continue with it.  Nothing is rolled back here.
        std::optional<PendingBatchDuplicate> TakePendingBatchDuplicate();
        // Cancels the remembered verb: stops the deadline, drops the verb and, when this verb set
        // the pin and still owns it, collapses the group again.  An empty status stays silent.
        void CancelPendingBatchDuplicate(winrt::hstring const& status, bool rollbackPin);
        // Deadline handler: cancels with the timeout sentence when the census never arrived.
        void ExpirePendingBatchDuplicate();
        // A destructive request is never dropped to make room: a full queue refuses the click.
        // `keepExpandedObjectId` is the parent row whose group must stay open after the delete.
        // Deleting one member of a group is an operation on the group, so the group must not fold
        // back just because the answer underneath it was refreshed; 0 means "nothing to keep".
        bool QueueDuplicateDelete(std::vector<std::wstring> targets, std::uint64_t generation,
            std::int64_t keepExpandedObjectId = 0);
        void DuplicateDeleteWorker();
        // KI-2026-11-21-01: the destructive confirmation is the platform's own ContentDialog
        // instead of a MessageBox, so the batch the plan produced is handed here and the queue
        // step runs from the dialog's completion.  Showing a ContentDialog never blocks the UI
        // thread on a nested modal loop, and the bodies are already bounded by the planner.
        void ShowDuplicateConfirmDialog(std::vector<std::wstring> targets, std::wstring title,
            std::wstring text, std::uint64_t generation, std::int64_t keepExpandedObjectId = 0);
        // The single queue step both the confirmed and the confirmation-free path reach.
        void QueueDuplicateTargets(std::vector<std::wstring> targets, std::uint64_t generation,
            std::int64_t keepExpandedObjectId = 0);
        // The row the pointer named, with the click point it saw, or the Active Result centre
        // for the keyboard.  Resolved before the popup so the menu cannot drift to another row.
        std::optional<omni::insights::MenuAnchor> MenuAnchorForSlot(int slot,
            std::optional<winrt::Windows::Foundation::Point> clickDip);
        std::optional<omni::insights::MenuAnchor> MenuAnchorForActiveRow();
        // Keeps a right-clicked duplicate child row visible and selected while its menu is open.
        bool PinCopyRowForMenu(omni::insights::MenuAnchor const& anchor);
        std::optional<std::wstring> SelectedPath();
        void ShowStatus(winrt::hstring const& text);
        // An action's own answer -- a delete that failed, a batch that landed in the Recycle Bin.
        // The status row belongs to the index and is recomputed from daemon state on every refresh,
        // so an action's notice written there is overwritten by the next status tick; the toast is
        // the surface that keeps the answer on screen for the person who caused it.
        void ShowToast(winrt::hstring const& text, bool failure);
        void HideToast();
        void EnsureToastBrushes();
        void RefreshStatus();
        void StatusWorker();
        void RenderStatus(std::uint64_t generation, omni::ipc::IndexStatus status, bool unavailable);
        void ClearResults();
        // Leaves the process: stops the supervisor this GUI spawned, then posts WM_QUIT back to
        // the UI thread.  The stop runs off the UI thread because PostQuitMessage is thread-affine
        // and a graceful daemon drain must not freeze the message loop.
        void BeginExit();
        void ShowTrayMenu();
        // Guide 6.1: the preview half of the inspector.  It is a projection of the Active Result,
        // not a surface: the text renders from the hit already held in memory and only an image hit
        // asks the daemon for a cached bitmap.  previewGeneration invalidates any in-flight request
        // the moment the Active Result moves, so arrowing through a list never queues decodes.
        void UpdatePreview();
        void ClearPreview();
        // fromHover distinguishes the pointer taking over the Active Result from a deliberate
        // keyboard move: guide 10.4 makes the hover refresh tunable and switchable off, and guide 12
        // forbids hover from starting a full decode, so the two paths may not share one delay.
        void PreparePreview(std::uint64_t generation, bool fromHover);
        void ApplyPreview(std::uint64_t generation);
        void RequestPreviewImage(std::uint64_t generation, std::wstring const& path);
        // PR-2: the document half of the inspector.  A document body lives in the daemon's text
        // store, not in the hit already in memory, so it needs one bounded round trip of its own.
        // The slot is newest-wins exactly like previewRequests: a fast arrow through a list of
        // PDFs replaces the request instead of growing a queue behind the row being read.
        void RequestDocumentPreview(std::uint64_t generation, omni::ipc::SearchResult const& hit);
        void DocumentPreviewWorker();
        // Adopts the answer for the row the column still describes.  The object id and path are
        // re-checked here because the worker may finish after the Active Result moved, and a folded
        // group may hold several paths under one object id; a stale body is dropped rather than
        // painted onto another row.
        void PresentDocumentPreview(std::uint64_t generation, omni::ipc::SearchResult const& hit,
            omni::ipc::DocumentPreviewContent const& content, bool ok, std::uint64_t requestId);
        // PR-3: the page raster lane.  A PDF hit carries a 1-based page number, and the inspector
        // draws that page beside the excerpt.  The request is newest-wins exactly like the document
        // lane; the worker renders off the UI thread and the UI thread only copies pixels.
        void RequestPdfPage(std::uint64_t generation, omni::ipc::SearchResult const& hit,
            std::uint32_t page);
        void PdfPageWorker();
        // Adopts a rendered page for the row the column still describes.  A late page for a row the
        // person left is dropped rather than painted, the same identity check the document body uses.
        void PresentPdfPage(std::uint64_t generation, omni::ipc::SearchResult const& hit,
            std::uint32_t page, omni::insights::PdfPageOutcome outcome);
        // Replays a rasterised page the cache already holds, so reopening a PDF row costs a lookup
        // rather than a render.  Answers whether it painted.
        bool ReuseCachedPdfPage(std::uint64_t generation, std::uint32_t page);
        // Records a page raster against the same bounded ledger the image previews use.
        void RememberPdfPage(omni::ipc::SearchResult const& hit, std::uint32_t page,
            Microsoft::UI::Xaml::Media::ImageSource const& bitmap, std::size_t bytes);
        // PR-5.2: draws the OCR line frames of the passages that name `page` onto the canvas the
        // page raster sits behind.  A page whose passages carry no measured geometry, or a raster
        // that is not on screen, leaves the canvas empty -- the excerpt alone is the answer then.
        void PaintOcrOverlay(std::uint32_t page);
        // Re-derives the frame positions after the layout moved the raster.  Uniform stretch keeps
        // the picture centred in its cell, so the mapping is only valid for the size it was
        // painted at and a resize has to repaint rather than rescale.
        void RepaintOcrOverlay();
        // The rows around the Active Result are the pictures the person reaches for next, so the
        // daemon is asked for them while the current row is still being answered.  The window is a
        // hard bound, and a row the cache already holds is never asked for twice.
        void RequestPreviewNeighborhood(std::uint64_t generation, int slotIndex,
            bool includeActive = false);
        // Queues the preview pictures for the named slots, in the order the caller offers them, on
        // the speculative lane.  Rows the cache holds and rows already queued are skipped, and the
        // queue itself is the bound, so the caller may name more slots than fit in it.
        void RequestPreviewSlots(std::uint64_t generation, std::vector<int> const& slots);
        // Warms the pictures for every row the viewport can show, nearest the Active Result first.
        // Called where the answer has settled and where a scroll has stopped, never mid-motion.
        void WarmPreviewViewport();
        void PreviewWorker(bool speculative);
        // Paints a decoded surface onto bitmap storage the visual tree can adopt, on the UI thread,
        // from a byte block the worker already produced.  Returns null when the surface is unusable,
        // which the caller treats as "no picture" rather than as a failure.
        Microsoft::UI::Xaml::Media::ImageSource PaintPreviewSurface(
            omni::insights::PreviewSurface const& surface);
        // Adopts a surface the worker decoded: cache it, key it, and -- unless it arrived for a row
        // nobody is looking at -- show it and let the column size itself against it.  Runs on the UI
        // thread with the generation and the path the request was made for, so a late answer for a
        // row the person has already left cannot repaint the box.
        void PresentPreview(std::uint64_t generation, std::wstring const& path,
            omni::ipc::SearchResult const& hit, std::wstring const& source,
            omni::insights::PreviewSurface const& surface, bool neighbor);
        // Guide 73: closing the inspector used to release the decoded bitmap, so reopening it on the
        // row the person is still looking at paid for the file again -- daemon round trip, WIC decode,
        // and a card that grew a second time.  These four are the only readers and writers of the
        // bounded cache in Implementation, and all of them run on the UI thread.
        // Replays the cached surface for the armed preview, answering whether it did; called before
        // the settle pause is armed, because a reopened preview should already be there.
        bool ReuseCachedPreview(std::uint64_t generation);
        // The invalidation stamp for a hit, or 0 when nothing on hand proves the identity.
        std::uint64_t PreviewStampFor(omni::ipc::SearchResult const& hit);
        // The cached surface for this hit and decode width, or nullptr when there is none.
        Microsoft::UI::Xaml::Media::ImageSource CachedPreviewBitmap(
            omni::ipc::SearchResult const& hit, std::wstring const& source);
        // Records the surface the inspector just adopted, charging its real decoded size against the
        // declared budget.  The bytes are a parameter rather than a field because the caller knows
        // them at the moment it paints, and an entry charged from a guess is a ledger that lies.
        void RememberPreview(omni::ipc::SearchResult const& hit, std::wstring const& source,
            Microsoft::UI::Xaml::Media::ImageSource const& bitmap, std::size_t bytes);

        Microsoft::UI::Dispatching::DispatcherQueueTimer CreateTimer(int intervalMs, bool repeating,
            std::function<void()> action);
        // P2-02: the single queueing seam for UI continuations.  The task is resolved through a weak
        // reference at the moment it runs, so a continuation queued while a search was in flight is
        // dropped when the window is gone rather than running against a destroyed owner.  Bodies
        // still read as ordinary member calls because they only execute via the resolved window.
        void PostToUi(std::function<void()> action);
        // The rendering counterpart of PostToUi.  A batch of results is painted as a whole, so a
        // frame that has already been overtaken by a newer one is worth dropping rather than
        // painting: the daemon answers a keystroke with a streaming frame and a final frame, and
        // painting both back to back spends a second full pass over the rows on an answer nobody
        // sees.  Coalescing keeps the newest frame and enforces a minimum spacing between passes.
        // `paintNow` is for the frame that ends an answer: spacing exists to skip frames a later one
        // supersedes, and a final frame is never superseded, so making it wait buys nothing and costs
        // the one delay that reads as the box lagging behind the keyboard.
        void PostRender(std::function<void()> action, bool paintNow = false);
        // UI-thread half of the render coalescer: take the newest pending frame, and either paint it
        // or park it until RenderCoalesceMs has elapsed since the last pass.  A frame that ends an
        // answer is painted without waiting, because there is no next frame to coalesce it with.
        void ScheduleRender();
        void SetStatusPanelVisible(bool visible);
        void ShowBusy(bool busy);
        void ShowDelayedBusy();
        void SetNoMatchVisible(bool visible);
        void ResetRendered();
        // Clears the frozen visible order for a new generation; callers hold the mutex.
        void ResetVisibleOrderLocked();
        void UpdateResultGeometry(bool animate);
        // Turns the height the content wants into a decision about the window, through
        // insights::DecideLauncherHeight: grow now, hold, or fold after the settle pause.
        void ApplyLauncherHeight(int naturalHeightDp, bool animate);
        // The fold parked by LauncherHeightAction::Defer, once the pause has passed.
        void RecordUiBeat();
        // Diagnostics-only zero-input tab walk: a timer drives the type tabs by itself through the
        // same entry point a click uses, so a tab-switch regression can be measured without moving
        // the real cursor, sending a real key, or activating a window.
        void StartTabSelfTest();
        // The same shape for a summon/hide session: a hide has to end the query it was holding, and
        // the walk proves it on a desktop nobody is typing on.
        void StartSessionSelfTest();
        void AdvanceSessionSelfTest();
        void AdvanceTabSelfTest();
        // Diagnostics-only duplicate walk: it fires the menu verb a right-click hands back, so the
        // census -> plan chain runs on an unattended desktop.  The walk stops where the
        // confirmation dialog would begin and never recycles anything.
        void StartDuplicateSelfTest();
        void AdvanceDuplicateSelfTest();
        // Diagnostics-only count-line walk: it expands a real truncated group, lands the native
        // selection on the "另有 N 个文件" row and then presses it through the shared handler, so
        // the caret staying inside the group is proven without a mouse.
        void StartOverflowSelfTest();
        void AdvanceOverflowSelfTest();
        void RefitLauncherHeight();
        void FlushParkedLauncherHeight();
        void ApplyDensity();
        void ApplyWindowHeight(int heightDp);
        void CommitLauncherBounds(int heightDp, bool animate);
        // The preview switch is the only owner of the surface width (guide 3.2): it resolves the
        // requested width against the work area, sizes the right column from the width that
        // survives, and hides the column when the switch is off.  It never touches the height.
        void ApplySurfaceWidth();
        // Re-clips the HWND to the shape the launcher is in.  In the idle shape the window is clipped
        // to the stadium of 蓝色流韵中的极简搜索栏.png; every other shape is an ordinary rectangle.
        // Called after every window resize, because the clip is derived from the window rectangle.
        void AdvanceReveal();
        void AnnounceResultCount(std::wstring const& text);
        void FlushAnnouncement();
        winrt::OmniRepere::ResultItem SelectedItem();
        winrt::OmniRepere::ResultItem FindRenderedItem(std::int64_t objectId);
        void RenderItem(winrt::OmniRepere::ResultItem const& item, omni::ipc::SearchResult const& hit);
        void UpdateDetailsPanel();
        // The launcher has exactly two shapes.  With an empty query it is the pill of
        // 蓝色流韵中的极简搜索栏.png on its own; with a query it is the acrylic card of
        // windows_11_风格项目文件搜索界面.png.  This is the only place that switches between them and
        // AdjustWindowBounds is the only caller, so the window rectangle and the chrome cannot drift
        // apart into the two-shapes-but-one-look state the audit called out.
        void SetLauncherChrome(bool expanded);
        // The resting client is the pill and the window clip runs inside the pill's own edge, so the
        // band the clip leaves is root paint that the halo then covers with the pill colour at full
        // alpha.  That is only seamless while the root fill and the pill fill agree, which is what
        // this applies to both.  SetLauncherChrome cannot own it: it early-returns when the shape has
        // not changed, and a theme change at rest is exactly that case.
        // The resting pill is two windows: a 1-bit region that clips the launcher to the pill, and
        // the layered halo that alpha-blends the edge a region cannot.  Both are measured in
        // physical pixels and pinned to the window rectangle, so every show, every resize and every
        // DPI change has to redo them.  ApplyWindowHeight, the DPI branch of ShellWindowProc,
        // ShowLauncher and the geometry pass are the only callers.
        void ApplyLauncherRegion();
        // The tallest card the surface may commit to right now: the shape ceiling for the current
        // browsing mode and density, shortened -- never raised -- by the work area under the anchor
        // (guide 3.1).  Insights LauncherLayout owns the arithmetic; this only resolves dpi and
        // monitor, which is why it lives on the window rather than in the pure table.
        int MaxSurfaceHeightDp();
        // How much card body the inspector column is asking for, measured off the panel that is on
        // screen (the chrome it always costs plus the height the preview box wants).  Zero whenever
        // the preview is closed, not yet laid out, or already inside what the rows pay for.  Feeds
        // MaxSurfaceHeightDp and the geometry pass, which is what lets the card grow for the preview
        // instead of scrolling the preview inside a box the card could have afforded.
        void UpdatePreviewBodyDp();
        // The inspector column's fixed part, measured off the column on screen.  See the definition.
        int PreviewPanelChromeDp();
        // Ask for one more reading of the inspector column's demand, after the layout pass that the
        // content this window just wrote actually needs.  See the definition.
        void RequestPreviewMeasurement();
        // The idle pill has no body, so this is the single place that takes the Tab row, the status
        // row and the result surface off screen.  SetLauncherChrome and the geometry pass both call
        // it, which is what keeps a stale Tab row from painting across a 49 dp window.
        void CollapseLauncherSurfacePanels();
        // Presentation-only 修改时间/大小.  RequestFileMeta queues at most
        // MaxMetaRequestsQueued paths for the bounded stat worker, FileMetaWorker drains them off
        // the UI thread, and ApplyFileMetas fills only cells that are still empty -- once, for
        // every stat that arrived while the dispatcher was busy.
        void RequestFileMeta(std::wstring const& path);
        void FileMetaWorker();
        void ApplyFileMetas();
        // Doc 57.3 leading file-type icon.  RequestShellIcon queues at most
        // MaxShellIconRequestsQueued extension keys -- never paths, because an icon is a property of
        // the family rather than of the file -- ShellIconWorker resolves them off the UI thread, and
        // ApplyShellIcons paints one surface per family and hands it to every row of that family
        // -- one sweep for every family that resolved while the dispatcher was busy.
        void RequestShellIcon(std::wstring const& key);
        void ShellIconWorker();
        void ApplyShellIcons();
        void WireItemContainer(Microsoft::UI::Xaml::Controls::ListViewItem const& container,
            winrt::OmniRepere::ResultItem const& item);
        // Result-row match highlighting: one red brush for a term the row spells out and one blue
        // brush for an ASCII near-miss, rebuilt lazily when the effective theme changes.  UI thread
        // only, like every other brush this window owns.
        void EnsureHighlightBrushes();
        // PR-5.4: the document preview's piece label and its de-emphasised status/footer tone.  Two
        // literal colours per theme for the same reason the highlight pair is literal: the label has
        // to read as a heading and the tone has to recede on either surface, and one hue cannot do
        // both.  Rebuilt lazily when ActualTheme changes, UI thread only.
        void EnsurePreviewBrushes();
        // Name the realized rows from the containers that show them, once the list has been laid
        // out.  Owed by SyncRowSlots and by the container-changing event.
        void SyncRowNames();
        // A query change must repaint the realized rows even when nothing on screen moves, and a
        // list that does not re-lay-out never raises LayoutUpdated.  This queues exactly one pass
        // at an idle dispatcher priority; a pass the layout hook already ran makes it a no-op.
        void ScheduleRowHighlightSync();
        void RunRowHighlightSync();
        // The horizontal reveal for the selected row: hold at the start, scroll to the tail,
        // rest there for two seconds, snap back, repeat.  Only the selected row animates, and
        // only when its title or folder is wider than the column it is painted in.
        void StartRowMarquee();
        void StopRowMarquee();
        void AdvanceMarquee();

        void ApplyExpansionState();
        void SetRowExpanded(winrt::OmniRepere::ResultItem const& item, bool expand, bool pinned);
        void HandleChevronToggle(winrt::OmniRepere::ResultItem const& item);
        // A body click opens the group a row belongs to and never closes it.  Answers false when
        // the row owns no group or is no longer on screen, so the caller can leave the click to
        // the list without inventing feedback for a plain file row.
        bool EnsureGroupExpanded(winrt::OmniRepere::ResultItem const& item);
        // The duplicate count line names no file, but it belongs to the group above it.  Pressing
        // or holding the pointer on it pins that group so the count does not close the very list
        // it is counting.  Answers whether a group was found and is now pinned.
        bool PinOverflowGroup(int slot);
        // The count line and the blank padding name no file, so a press there is consumed here
        // instead of being left to the native ListView.  Answers whether the slot was a no-file
        // row and has been handled, so the pointer handler and the diagnostic walk reach one
        // implementation and the log line names either caller.
        bool HandleNoFileRowPress(int slot);
        // KI-2026-11-14-04: ask the engine for every location of one group and cache the answer
        // under the generation that asked.  The hand-off to the worker is bounded and deduped by
        // token, and a stale generation is never stored or applied.
        bool RequestGroupExpansion(omni::insights::duplicates::GroupToken const& token,
            std::uint64_t generation);
        void GroupExpansionWorker();
        // A similarity group is a neighbour query, not a stored group, so it has no token to ask
        // the engine about: the members come from FindSimilar and are cached by object id under
        // the generation that asked.  Bounded and deduped exactly like RequestGroupExpansion.
        bool RequestSimilarExpansion(std::int64_t objectId, std::uint64_t generation);
        void SimilarExpansionWorker();
        bool CollapseActiveRow();
        std::int64_t RowIdFromSource(winrt::Windows::Foundation::IInspectable const& source);
        // The list position a pointer event came from, or -1.  A position in the list is no longer a
        // position in the daemon's batch once an expanded duplicate group puts rows of its own on
        // the card, so anything that asks "what kind of row is this?" starts here.
        int SlotIndexFromSource(winrt::Windows::Foundation::IInspectable const& source);
        // The file a list position shows, or nothing when the row names no file at all.  The one
        // answer to that question, shared by the inspector, Quick Look, Enter and the shell menu.
        std::optional<omni::ipc::SearchResult> SlotHit(int slot);
        // A selection that landed on the duplicate count line or blank padding is repaired to
        // the file row the person was on, so a no-file row never becomes the Active Result.
        void RepairSelectionAfterNoFileRow(
            Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const& arguments);
        // How many list positions name a file.  The list holds the page as well as the answer, so
        // the arrows, PageUp/PageDown and the page-extension trigger all count these.
        int NavigableRowCount();
        // Rebuild the rows the list holds from the parents plus the open groups, move only the
        // stretch that changed, and return the position the Active Result came back to (-1: none).
        int SyncRowSlots(bool refreshSelection = true);
        void BeginDuplicateHover(std::int64_t objectId);
        void CompleteDuplicateHover();
        void AbortDuplicateHover();
        void ScheduleHoverCollapse();
        void ExpireHoverCollapse();
        void SetListScrolling(bool scrolling);
        void SetWindowFocused(bool focused);
        // Guide 10.1/12: focus loss hides the compact surface when the user asked for that, and never
        // hides the expanded one while it was opened as a browsing mode; a native shell menu or this
        // window's own tracking menu counts as still-in-charge, so it cannot destroy its own host.
        void MaybeHideOnFocusLoss();
        // Guide 11: F6 moves accessible focus into the right column, and once focus is in the right
        // column Tab goes back to being focus navigation rather than the type-filter cycle.
        // Whether accessible focus is inside the result list, which navigates its rows natively.
        bool IsResultListFocused();
        bool IsDetailsPaneFocused();
        void MoveFocusToDetailsPane();
        void RequestCancel();
        void RequestIndexToggle();
        void DrainControlQueues(omni::ipc::SearchClient& client);
        bool IsOfflinePath(std::wstring const& path);

    public:
        // Names already handed to the hand-written IComponentConnector::Connect.  The
        // XAML runtime does not necessarily raise Connect for a page-scope element, so
        // the ctor resolves every generated connector name itself; this record keeps the
        // wiring single-pass and stops a second pass from double-attaching handlers.
        std::vector<std::wstring> connectedNames;
    };
}

namespace winrt::OmniRepere::factory_implementation
{
    struct MainWindow : MainWindowT<MainWindow, implementation::MainWindow> {};
}
