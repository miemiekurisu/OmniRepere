#pragma once
#include "ipc/SearchClient.h"
#include "insights/FileMeta.h"
#include "platform/ShellIcons.h"
#include "MainWindow.g.h"
#include <functional>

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
        void OnResultSelectionChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&);
        void OnResultActivated(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::DoubleTappedRoutedEventArgs const&);
        void OnResultRightTapped(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::RightTappedRoutedEventArgs const&);
        void OnResultContainerChanging(Microsoft::UI::Xaml::Controls::ListViewBase const&, Microsoft::UI::Xaml::Controls::ContainerContentChangingEventArgs const&);
        void OnResultPointerMoved(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerPressed(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerReleased(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerWheelChanged(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
        void OnResultPointerExited(winrt::Windows::Foundation::IInspectable const&, Microsoft::UI::Xaml::Input::PointerRoutedEventArgs const&);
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
        void ShowLauncher();
        // Guide 2.6/9.2: the tray's "open full search" enters the same surface already in the S4
        // expanded browsing mode, so Esc may hide it directly instead of folding into a compact
        // state the user never asked for.
        void ShowLauncherExpanded();
        void HideLauncher();
        void ShowSettings();
        void AdjustWindowBounds(int heightDp, bool animate = false);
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
        void UpdateTypeFilterCounts(std::vector<omni::ipc::SearchResult> const& hits);
        void DispatchSearch(std::wstring const& query);
        void DispatchSearch(std::wstring const& query, omni::ipc::SearchOptions const& options,
            bool newGeneration);
        void RequestSemanticRefine();
        void SearchWorker();
        void RenderResults(std::uint64_t generation, std::wstring const& error,
            std::vector<omni::ipc::SearchResult> hits, bool final, std::uint64_t traceId);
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
        void ShowSelectedContextMenu();
        void ShowShellContextMenu();
        std::optional<std::wstring> SelectedPath();
        void ShowStatus(winrt::hstring const& text);
        void RefreshStatus();
        void StatusWorker();
        void RenderStatus(std::uint64_t generation, omni::ipc::IndexStatus status, bool unavailable);
        void ClearResults();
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
        void PreviewWorker();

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
        void RefitLauncherHeight();
        void ApplyDensity();
        void ApplyWindowHeight(int heightDp);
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
        // the UI thread, and ApplyFileMeta fills only cells that are still empty.
        void RequestFileMeta(std::wstring const& path);
        void FileMetaWorker();
        void ApplyFileMeta(std::wstring const& path, omni::insights::FileMeta const& meta);
        // Doc 57.3 leading file-type icon.  RequestShellIcon queues at most
        // MaxShellIconRequestsQueued extension keys -- never paths, because an icon is a property of
        // the family rather than of the file -- ShellIconWorker resolves them off the UI thread, and
        // ApplyShellIcon paints one surface per family and hands it to every row of that family.
        void RequestShellIcon(std::wstring const& key);
        void ShellIconWorker();
        void ApplyShellIcon(std::wstring const& key, omni::platform::ShellIconFrame const& frame);
        void WireItemContainer(Microsoft::UI::Xaml::Controls::ListViewItem const& container,
            winrt::OmniRepere::ResultItem const& item);
        // Name the realized rows from the containers that show them, once the list has been laid
        // out.  Owed by SyncRowSlots and by the container-changing event.
        void SyncRowNames();

        void ApplyExpansionState();
        void SetRowExpanded(winrt::OmniRepere::ResultItem const& item, bool expand, bool pinned);
        void HandleChevronToggle(winrt::OmniRepere::ResultItem const& item);
        bool CollapseActiveRow();
        std::int64_t RowIdFromSource(winrt::Windows::Foundation::IInspectable const& source);
        // The list position a pointer event came from, or -1.  A position in the list is no longer a
        // position in the daemon's batch once an expanded duplicate group puts rows of its own on
        // the card, so anything that asks "what kind of row is this?" starts here.
        int SlotIndexFromSource(winrt::Windows::Foundation::IInspectable const& source);
        // The file a list position shows, or nothing when the row names no file at all.  The one
        // answer to that question, shared by the inspector, Quick Look, Enter and the shell menu.
        std::optional<omni::ipc::SearchResult> SlotHit(int slot);
        // Rebuild the rows the list holds from the parents plus the open groups, move only the
        // stretch that changed, and return the position the Active Result came back to (-1: none).
        int SyncRowSlots();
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
