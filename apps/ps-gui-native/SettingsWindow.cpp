#include "pch.h"
#include "SettingsWindow.h"
#include "insights/Appearance.h"
#include "insights/BoundedActionQueue.h"
#include "insights/Hotkey.h"
#include "insights/Preferences.h"
#include "RootSettingsItem.h"
#include "insights/History.h"
#include "ipc/Diagnostics.h"
#include "ipc/SearchClient.h"
#include "platform/ShellCapabilities.h"
#include "SettingsWindow.g.cpp"
#include <array>
#include <fstream>
#include <optional>
#include <shlobj.h>
#include <shobjidl.h>
#include "resource.h"

namespace winrt::OmniRepere::implementation
{
    namespace insights = omni::insights;

    namespace
    {
        enum class ActionKind
        {
            None,
            Load,
            AddRoot,
            RemoveRoot,
            ToggleRoot,
            ExcludeRules,
            SaveHotkey,
            SavePreferences,
            SetIndexMode,
            SetAppearance,
            SetIncludeHidden,
            ToggleGlobalPause,
            ReconcileRoot,
            RescanRoot,
            // doc 42: local history belongs to the user, so the panel that owns preferences also
            // owns the switch that stops recording, the window that prunes, and a forget that has
            // to delete the stored value rather than merely promise to.
            SetHistoryEnabled,
            SetHistoryRetention,
            ClearHistory,
            // doc 29: the Advanced pane reads the live answer of the daemon and the shell, clears the
            // preview cache, and asks for a full rebuild.  A rebuild is bounded per click because one
            // click must not be able to queue an unbounded scan.
            Diagnostics,
            ClearPreviewCache,
            RebuildIndex,
        };

        struct PendingAction
        {
            ActionKind kind = ActionKind::None;
            std::uint64_t id = 0;
            std::wstring rootPath;
            std::wstring label;
            std::int64_t rootId = 0;
            bool enabled = false;
            std::vector<std::wstring> excludeRules;
            std::wstring hotkey;
            std::wstring terminal;
            bool duplicateHoverExpand = false;
            int hoverDelayIndex = 1;
            bool reducedMotion = false;
            int modeIndex = 0;
            bool fuzzySearch = true;
            bool semanticSearch = true;
            int themeIndex = 0;
            int densityIndex = 0;
            int indexMode = 0;
            bool includeHidden = false;
            bool paused = false;
            std::uint32_t historyRetentionDays = omni::insights::DefaultHistoryRetentionDays;
            // Guide 10.1/10.4: preview default and memory, hover refresh delay, blur hide and the
            // invoke-time selection.  They ride on SavePreferences because one click commits the
            // whole visible panel, and a partially applied panel is a lie about the surface.
            bool previewDefault = false;
            bool previewRemember = true;
            int previewHoverDelayIndex = 1;
            bool blurHide = true;
            bool invokeSelectAll = true;
        };

        constexpr wchar_t const* DefaultHotkey = omni::insights::DefaultHotkey;
        constexpr UINT_PTR HotkeyProbeId = 1;

        // The three keys the history switches write.  The daemon has no typed settings API, so the
        // names are literals here, and they are what any later reader of the history store has to
        // use: the launcher is the next consumer and reads the same spellings.
        constexpr wchar_t const* HistoryEnabledSetting = L"gui.history_enabled";
        constexpr wchar_t const* HistoryRetentionSetting = L"gui.history_retention_days";
        constexpr wchar_t const* HistoryRecordsSetting = L"gui.history_records";
        // Guide 10.1 and 10.4: the launcher behaviour switches.  MainWindow reads exactly these
        // spellings, so the panel and the surface cannot drift into two different memories.
        constexpr wchar_t const* PreviewDefaultSetting = L"gui.preview_default";
        constexpr wchar_t const* PreviewRememberSetting = L"gui.preview_remember";
        constexpr wchar_t const* PreviewHoverDelaySetting = L"gui.preview_hover_delay";
        constexpr wchar_t const* BlurHideSetting = L"gui.blur_hide";
        constexpr wchar_t const* InvokeSelectAllSetting = L"gui.invoke_select_all";
        // Four fixed choices, every one of them inside insights::MaxHistoryRetentionDays, so the
        // menu cannot offer a retention window the store would refuse.
        constexpr std::array<std::uint32_t, 4> HistoryRetentionOptions{ 30, 90, 180, 365 };

        // doc 29: the Advanced pane reports what the daemon and the shell answer right now.  Every
        // section repeats its own hard bound, so a chatty or broken peer cannot decide how large the
        // panel becomes (repo rule 1), and the finished text is capped once more before a control or
        // a file ever sees it.
        constexpr std::size_t MaxDiagnosticsRootLines = 16;
        constexpr std::size_t MaxDiagnosticsCapabilityLines = 24;
        constexpr std::size_t MaxDiagnosticsChars = 6000;
        constexpr std::size_t MaxRebuildRoots = 32;
        // P1-01: user intents queue in order; the bound exists so a stuck worker can
        // never accumulate unbounded work, and the submitter surfaces the rejection.
        constexpr std::size_t MaxPendingSettingsActions = 32;
        constexpr std::size_t MaxExportPathChars = 4096;
        constexpr wchar_t const* DiagnosticsLogVariable = L"OMNIREPERE_GUI_DIAG";

        std::wstring YesNoText(bool value)
        {
            return value ? L"是" : L"否";
        }

        std::wstring SupportText(bool value)
        {
            return value ? L"支持" : L"不支持";
        }

        void AppendDiagnosticsLine(std::wstring& text, std::wstring const& line)
        {
            if (text.size() >= MaxDiagnosticsChars) {
                return;
            }
            text += line;
            text += L"\r\n";
        }

        // Two digits without a format string, so the exported file name keeps a fixed length.
        std::wstring Padded(unsigned int value)
        {
            return value < 10 ? L"0" + std::to_wstring(value) : std::to_wstring(value);
        }

        // The same variable ipc/Diagnostics.cpp reads when it opens the latency log.  Reading it here
        // only reports the intention; LatencyLog::Enabled() is what says whether it was accepted.
        std::wstring DiagnosticsLogPath()
        {
            wchar_t buffer[4096]{};
            const DWORD length = GetEnvironmentVariableW(DiagnosticsLogVariable, buffer, 4095);
            if (length == 0 || length > 4095) {
                return std::wstring{};
            }
            return std::wstring{ buffer };
        }

        std::wstring BuildDiagnosticsText(omni::ipc::SearchClient& client)
        {
            std::wstring text;

            omni::ipc::IndexStatus const status = client.GetIndexStatus();
            AppendDiagnosticsLine(text, L"== 索引详情 ==");
            AppendDiagnosticsLine(text, L"索引模式: "
                + (status.indexMode.empty() ? std::wstring{ L"auto" } : status.indexMode));
            AppendDiagnosticsLine(text, L"后台索引已暂停: " + YesNoText(status.paused));
            AppendDiagnosticsLine(text, L"索引隐藏文件: " + YesNoText(status.includeHidden));
            AppendDiagnosticsLine(text, L"对象文档: " + std::to_wstring(status.objectDocs));
            AppendDiagnosticsLine(text, L"内容文档: " + std::to_wstring(status.contentDocs));
            AppendDiagnosticsLine(text, L"待处理变更: " + std::to_wstring(status.pendingChanges));
            AppendDiagnosticsLine(text, L"深度索引待处理: " + std::to_wstring(status.heavyPending));
            AppendDiagnosticsLine(text, L"排除目录: "
                + std::to_wstring(static_cast<unsigned long long>(status.excludeDirs.size())) + L" 项");
            AppendDiagnosticsLine(text, L"扫描位置: "
                + std::to_wstring(static_cast<unsigned long long>(status.roots.size())) + L" 个");
            const std::size_t shownRoots = status.roots.size() < MaxDiagnosticsRootLines
                ? status.roots.size() : MaxDiagnosticsRootLines;
            for (std::size_t index = 0; index < shownRoots; ++index) {
                omni::ipc::IndexRootStatus const& root = status.roots[index];
                std::wstring line = L"  " + root.path;
                line += root.enabled ? L" | 启用" : L" | 已暂停";
                line += L" | 文件 " + std::to_wstring(root.indexedFiles);
                line += root.needsReconcile ? L" | 待整理" : L"";
                line += root.watcherAlive ? L" | 监听中" : L" | 监听未运行";
                line += root.offline ? L" | 离线" : L"";
                line += L" | 无权限跳过 " + std::to_wstring(root.permissionDeniedSkipped);
                AppendDiagnosticsLine(text, line);
            }
            if (status.roots.size() > shownRoots) {
                AppendDiagnosticsLine(text, L"  ……其余 "
                    + std::to_wstring(static_cast<unsigned long long>(status.roots.size() - shownRoots))
                    + L" 个位置没有列出");
            }

            AppendDiagnosticsLine(text, L"== 模型状态 ==");
            std::wstring modelError;
            std::vector<omni::ipc::ModelLane> const lanes = client.QueryModelStatus(modelError);
            if (!modelError.empty()) {
                AppendDiagnosticsLine(text, L"后台没有回答模型状态: " + modelError);
            }
            else if (lanes.empty()) {
                AppendDiagnosticsLine(text, L"后台没有报告任何模型通道。");
            }
            else {
                for (omni::ipc::ModelLane const& lane : lanes) {
                    AppendDiagnosticsLine(text, L"  " + lane.name
                        + (lane.ready ? L" | 就绪" : L" | 未就绪") + L" | " + lane.detail);
                }
            }

            AppendDiagnosticsLine(text, L"== 平台能力 ==");
            omni::platform::ShellCapabilitySet const shell =
                omni::platform::ShellService::Current().Capabilities();
            AppendDiagnosticsLine(text, L"  打开: " + SupportText(shell.openPath));
            AppendDiagnosticsLine(text, L"  选择其他应用打开: " + SupportText(shell.openWith));
            AppendDiagnosticsLine(text, L"  属性: " + SupportText(shell.properties));
            AppendDiagnosticsLine(text, L"  在资源管理器中选中: " + SupportText(shell.revealAndSelect));
            AppendDiagnosticsLine(text, L"  系统右键菜单: " + SupportText(shell.systemContextMenu));
            AppendDiagnosticsLine(text, L"  在此处打开终端: " + SupportText(shell.openTerminalHere));
            AppendDiagnosticsLine(text, L"  重命名: " + SupportText(shell.canRename));
            AppendDiagnosticsLine(text, L"  复制: " + SupportText(shell.canCopy));
            AppendDiagnosticsLine(text, L"  移动: " + SupportText(shell.canMove));
            AppendDiagnosticsLine(text, L"  回收站: " + SupportText(shell.canRecycle));
            AppendDiagnosticsLine(text, L"  快捷方式: " + SupportText(shell.canShortcut));

            AppendDiagnosticsLine(text, L"== 后台能力 ==");
            try {
                std::vector<std::wstring> const capabilities = client.Capabilities();
                AppendDiagnosticsLine(text, L"共 "
                    + std::to_wstring(static_cast<unsigned long long>(capabilities.size())) + L" 项");
                const std::size_t shownCapabilities =
                    capabilities.size() < MaxDiagnosticsCapabilityLines
                        ? capabilities.size() : MaxDiagnosticsCapabilityLines;
                for (std::size_t index = 0; index < shownCapabilities; ++index) {
                    AppendDiagnosticsLine(text, L"  " + capabilities[index]);
                }
                if (capabilities.size() > shownCapabilities) {
                    AppendDiagnosticsLine(text, L"  ……其余 "
                        + std::to_wstring(static_cast<unsigned long long>(
                            capabilities.size() - shownCapabilities)) + L" 项没有列出");
                }
            }
            catch (std::exception const&) {
                // One unreachable section must not throw away the rest of the panel; the panel says so
                // in words instead of keeping the previous read on screen.
                AppendDiagnosticsLine(text, L"后台没有回答能力清单。");
            }

            AppendDiagnosticsLine(text, L"== 诊断日志 ==");
            std::wstring const logPath = DiagnosticsLogPath();
            if (omni::diag::LatencyLog::Instance().Enabled()) {
                AppendDiagnosticsLine(text, L"延迟日志已开启: " + logPath);
            }
            else if (logPath.empty()) {
                AppendDiagnosticsLine(text,
                    L"延迟日志未开启：把环境变量 OMNIREPERE_GUI_DIAG 设为一个日志文件路径后重启。");
            }
            else {
                AppendDiagnosticsLine(text, L"延迟日志未开启（这个路径被拒了）: " + logPath);
            }

            if (text.size() > MaxDiagnosticsChars) {
                text.resize(MaxDiagnosticsChars);
                text += L"\r\n……内容已截断";
            }
            return text;
        }

        // RAII marker for the UI-thread flag telling the combo and toggle handlers that the
        // current control change came from a load render rather than from the user.
        struct RenderingGuard
        {
            explicit RenderingGuard(bool& target) : flag(target), previous(target)
            {
                flag = true;
            }

            ~RenderingGuard()
            {
                flag = previous;
            }

            RenderingGuard(RenderingGuard const&) = delete;
            RenderingGuard& operator=(RenderingGuard const&) = delete;

            bool& flag;
            bool previous;
        };

        // The picker is a shell COM object, so the calling thread needs an apartment.
        // CoInitializeEx is reference counted: S_OK means this call created the apartment and
        // S_FALSE means one already existed but this call still took a reference. Both have to
        // be given back again. RPC_E_CHANGED_MODE takes no reference, and uninitializing there
        // would pull the apartment out from under the XAML dispatcher.
        struct ComApartment
        {
            ComApartment()
            {
                HRESULT const result = ::CoInitializeEx(nullptr,
                    COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                owned = result == S_OK || result == S_FALSE;
            }

            ~ComApartment()
            {
                if (owned)
                {
                    ::CoUninitialize();
                }
            }

            ComApartment(ComApartment const&) = delete;
            ComApartment& operator=(ComApartment const&) = delete;

            bool owned = false;
        };

        constexpr wchar_t const* FolderPickerOkLabel = L"选择此文件夹";
        // The typed path box rejects anything longer than the shell ceiling, so the picker
        // applies the same bound instead of trusting the string it got back.
        constexpr std::size_t MaxPickerPathLength = 32767;

        // A picker failure is rare and has to be diagnosable from a screenshot, so the HRESULT
        // travels with the message. Hand rolled hex keeps the allocation bounded and avoids
        // pulling a formatting header into the UI translation unit.
        std::wstring FormatPickerFailure(wchar_t const* prefix, HRESULT code)
        {
            constexpr wchar_t digits[] = L"0123456789ABCDEF";
            std::wstring text{ prefix };
            text += L" (0x";
            unsigned int const value = static_cast<unsigned int>(code);
            for (int shift = 28; shift >= 0; shift -= 4)
            {
                text += digits[(value >> shift) & 0xFu];
            }
            text += L")";
            return text;
        }

        // A stored value that is not on the menu -- typed by hand, or written by an older build --
        // projects onto the nearest longer option rather than being rewritten the first time the
        // window happens to open.
        int HistoryRetentionOptionIndex(std::uint32_t retentionDays)
        {
            for (std::size_t index = 0; index < HistoryRetentionOptions.size(); ++index) {
                if (HistoryRetentionOptions[index] >= retentionDays) {
                    return static_cast<int>(index);
                }
            }
            return static_cast<int>(HistoryRetentionOptions.size()) - 1;
        }

        std::uint32_t HistoryRetentionOptionValue(int index)
        {
            if (index < 0 || static_cast<std::size_t>(index) >= HistoryRetentionOptions.size()) {
                return omni::insights::DefaultHistoryRetentionDays;
            }
            return HistoryRetentionOptions[static_cast<std::size_t>(index)];
        }

        bool ParseHotkey(std::wstring const& value, UINT& modifiers, UINT& virtualKey)
        {
            insights::HotkeyChord chord{};
            if (!insights::ParseHotkeyChord(value, chord)) {
                return false;
            }
            modifiers = insights::HotkeyModifiersToWin32(chord);
            virtualKey = chord.virtualKey;
            return true;
        }

        bool ReserveHotkey(std::wstring const& value)
        {
            UINT modifiers = 0;
            UINT virtualKey = 0;
            if (!ParseHotkey(value, modifiers, virtualKey)) {
                return false;
            }
            if (RegisterHotKey(nullptr, HotkeyProbeId, modifiers | MOD_NOREPEAT, virtualKey) == FALSE) {
                return false;
            }
            UnregisterHotKey(nullptr, HotkeyProbeId);
            return true;
        }

        std::wstring FormatHotkey(std::wstring const& value)
        {
            return insights::FormatHotkeyText(value);
        }

        std::wstring Trim(std::wstring const& value)
        {
            const auto first = std::ranges::find_if_not(value, [](wchar_t character)
            {
                return iswspace(static_cast<wint_t>(character)) != 0;
            });
            if (first == value.end()) {
                return {};
            }
            const auto last = std::ranges::find_if_not(value.rbegin(), value.rend(), [](wchar_t character)
            {
                return iswspace(static_cast<wint_t>(character)) != 0;
            }).base();
            return std::wstring{ first, last };
        }

        std::pair<std::vector<std::wstring>, std::wstring> ParseExcludeRules(std::wstring const& text)
        {
            std::vector<std::wstring> rules;
            std::size_t begin = 0;
            while (begin <= text.size()) {
                const std::size_t end = text.find_first_of(L"\r\n", begin);
                const std::size_t length = end == std::wstring::npos ? text.size() - begin : end - begin;
                std::wstring rule = Trim(text.substr(begin, length));
                if (!rule.empty()) {
                    if (rules.size() == 64) {
                        return { {}, L"排除规则最多 64 条。" };
                    }
                    if (!std::filesystem::path{ rule }.is_absolute()) {
                        return { {}, L"排除规则必须是绝对路径：" + rule };
                    }
                    rules.push_back(std::move(rule));
                }
                if (end == std::wstring::npos) {
                    break;
                }
                begin = end + 1;
            }
            return { std::move(rules), {} };
        }

        std::wstring DeriveLabel(std::wstring const& root)
        {
            std::wstring trimmed = root;
            while (trimmed.size() > 1 && (trimmed.back() == L'\\' || trimmed.back() == L'/')) {
                trimmed.pop_back();
            }
            const std::size_t separator = trimmed.find_last_of(L"\\/");
            std::wstring label = separator == std::wstring::npos ? trimmed : trimmed.substr(separator + 1);
            if (label.empty()) {
                label = root;
            }
            return label;
        }
    }

    struct SettingsWindow::Implementation
    {
        std::mutex mutex;
        std::condition_variable signal;
        omni::insights::BoundedActionQueue<PendingAction, ActionKind> queue{ MaxPendingSettingsActions };
        std::uint64_t nextActionId = 1;
        bool exitRequested = false;
        std::optional<std::thread> worker;
        Microsoft::UI::Dispatching::DispatcherQueue dispatcher{ nullptr };
        winrt::Windows::Foundation::Collections::IObservableVector<winrt::OmniRepere::RootSettingsItem> rootItems{ nullptr };
        std::wstring capturedHotkey;
        // True only while the UI thread applies a load render, so the index-mode combo and
        // the include-hidden toggle can tell a programmatic assignment from a user edit.
        bool renderingPreferences = false;

        ~Implementation()
        {
            {
                std::lock_guard lock{ mutex };
                exitRequested = true;
            }
            signal.notify_all();
            if (worker) {
                worker->join();
            }
        }
    };

    // P1-01: every submit funnels through one bounded-FIFO entry point.  The helper
    // stamps a monotonic action id (echoed back in the completion status), replaces a
    // repeated kind in place, and rejects with a visible error when the queue is full.
    struct SettingsSubmitHelper
    {
        static bool Submit(SettingsWindow& window, PendingAction action, wchar_t const* busyStatus)
        {
            if (!window.implementation) {
                return false;
            }
            std::uint64_t actionId = 0;
            bool accepted = false;
            {
                std::lock_guard lock{ window.implementation->mutex };
                actionId = window.implementation->nextActionId++;
                action.id = actionId;
                accepted = window.implementation->queue.Push(action.kind, std::move(action));
            }
            if (!accepted) {
                window.RenderStatus(L"设置操作队列已满，本次操作已拒绝。", true);
                return false;
            }
            window.implementation->signal.notify_one();
            if (busyStatus != nullptr) {
                window.SetBusy(true);
                window.RenderStatus(busyStatus, false);
            }
            return true;
        }
    };

    SettingsWindow::SettingsWindow()
    {
        InitializeComponent();
        if (StatusInfo() == nullptr) {
            const std::array<const wchar_t*, 42> controlNames{
                L"StatusInfo", L"NewRootBox", L"AddRootButton", L"RefreshButton",
                L"RootList", L"ToggleRootButton", L"RemoveRootButton", L"ReconcileRootButton",
                L"RescanRootButton", L"ExcludeBox", L"SaveExcludesButton", L"BrowseExcludeButton",
                L"HotkeyBox", L"SaveHotkeyButton", L"ResetHotkeyButton", L"TerminalCombo",
                L"DuplicateHoverExpand", L"FuzzySearchToggle", L"SemanticSearchToggle",
                L"IndexModeCombo", L"IncludeHiddenToggle", L"BrowseRootButton",
                L"ThemeCombo", L"DensityCombo",
                L"GlobalIndexButton", L"SavePreferencesButton", L"HoverDelayCombo", L"ReducedMotionToggle",
                L"HistoryToggle", L"HistoryRetentionCombo", L"ClearHistoryButton",
                L"ClearPreviewCacheButton", L"DiagnosticsButton", L"DiagnosticsBox",
                L"ExportDiagnosticsButton", L"RebuildIndexButton",
                L"PreviewDefaultToggle", L"PreviewRememberToggle", L"PreviewHoverDelayCombo",
                L"BlurHideToggle", L"InvokeSelectAllToggle", L"HotkeySummaryText"
            };
            if (auto content = Content().try_as<Microsoft::UI::Xaml::FrameworkElement>()) {
                for (const auto* name : controlNames) {
                    if (auto element = content.FindName(name)) {
                        SettingsWindowT<SettingsWindow>::Connect(0, element);
                    }
                }
            }
        }
        implementation = std::make_unique<Implementation>();
        // 31.1: the settings window carries the same first-party glyph as the launcher and
        // the tray. LoadIconW returns a shared handle owned by the resource loader, so it
        // is never destroyed here.
        if (HICON const appIcon = LoadIconW(GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDI_APPICON));
            appIcon != nullptr)
        {
            HWND const owner = OwnerHandle();
            if (owner != nullptr)
            {
                SendMessageW(owner, WM_SETICON, ICON_SMALL, reinterpret_cast<LPARAM>(appIcon));
                SendMessageW(owner, WM_SETICON, ICON_BIG, reinterpret_cast<LPARAM>(appIcon));
            }
        }
        implementation->dispatcher = DispatcherQueue();
        implementation->rootItems = winrt::single_threaded_observable_vector<winrt::OmniRepere::RootSettingsItem>();
        RootList().ItemsSource(implementation->rootItems);
        implementation->worker = std::thread{ [this] {
            omni::ipc::SearchClient client;
            while (true) {
                PendingAction action;
                {
                    std::unique_lock lock{ implementation->mutex };
                    implementation->signal.wait(lock, [this]
                    {
                        return implementation->exitRequested || !implementation->queue.Empty();
                    });
                    if (implementation->exitRequested) {
                        return;
                    }
                    if (!implementation->queue.Pop(action)) {
                        continue;
                    }
                }
                const std::uint64_t actionId = action.id;

                // Every control is only re-rendered when this action actually learned something
                // about it.  A plain default-initialized local used to be rendered back into the
                // panel as well, which silently wiped the scan-root list, the hotkey chord and the
                // exclude rules, and - because the history default is "on, 90 days" - reported a
                // privacy setting the user never touched.
                std::optional<std::vector<omni::ipc::RootInfo>> roots;
                std::optional<std::vector<std::wstring>> excludes;
                std::optional<std::wstring> hotkey;
                std::optional<std::wstring> terminal;
                std::optional<bool> duplicateHoverExpand;
                std::optional<std::uint32_t> hoverDelayMs;
                std::optional<bool> reducedMotion;
                std::optional<bool> fuzzySearch;
                std::optional<bool> semanticSearch;
                std::optional<int> themeIndex;
                std::optional<int> densityIndex;
                std::optional<int> modeIndex;
                std::optional<bool> includeHidden;
                std::optional<bool> paused;
                std::optional<bool> historyEnabled;
                std::optional<std::uint32_t> historyRetentionDays;
                std::optional<bool> previewDefault;
                std::optional<bool> previewRemember;
                std::optional<std::uint32_t> previewHoverDelayMs;
                std::optional<bool> blurHide;
                std::optional<bool> invokeSelectAll;
                std::optional<std::wstring> diagnostics;
                std::wstring status;
                bool isError = false;
                bool raisePreferencesChanged = false;
                try {
                    switch (action.kind) {
                    case ActionKind::Load:
                    {
                        omni::ipc::IndexStatus indexStatus = client.GetIndexStatus();
                        std::vector<omni::ipc::RootInfo> loadedRoots;
                        loadedRoots.reserve(indexStatus.roots.size());
                        for (omni::ipc::IndexRootStatus const& root : indexStatus.roots) {
                            loadedRoots.push_back(
                                omni::ipc::RootInfo{ root.id, root.path, DeriveLabel(root.path),
                                    root.enabled });
                        }
                        roots = std::move(loadedRoots);
                        excludes = indexStatus.excludeDirs;
                        includeHidden = indexStatus.includeHidden;
                        paused = indexStatus.paused;
                        if (indexStatus.indexMode == L"quiet") modeIndex = 1;
                        else if (indexStatus.indexMode == L"fast") modeIndex = 2;
                        {
                            std::wstring storedHotkey = client.GetSetting(L"gui.hotkey");
                            if (storedHotkey.empty()) {
                                storedHotkey = DefaultHotkey;
                            }
                            hotkey = std::move(storedHotkey);
                        }
                        {
                            std::wstring storedTerminal = client.GetSetting(L"gui.terminal");
                            if (storedTerminal.empty()) {
                                storedTerminal = L"wt";
                            }
                            terminal = std::move(storedTerminal);
                        }
                        {
                            const std::wstring expandValue = client.GetSetting(L"gui.duplicate_hover_expand");
                        hoverDelayMs = insights::HoverDelayFromSetting(
                            client.GetSetting(L"gui.duplicate_hover_delay"), expandValue);
                            duplicateHoverExpand = hoverDelayMs.value_or(0u) != 0u;
                        }
                        reducedMotion = insights::ReducedMotionFromPreference(
                            client.GetSetting(L"gui.reduced_motion"));
                        fuzzySearch = insights::SearchFuzzyFromPreference(
                            client.GetSetting(L"gui.search_fuzzy"));
                        semanticSearch = insights::SearchSemanticFromPreference(
                            client.GetSetting(L"gui.search_semantic"));
                        themeIndex = insights::ThemeIndexOf(insights::ThemeFromSetting(
                            client.GetSetting(L"gui.theme")));
                        densityIndex = insights::DensityIndexOf(insights::DensityFromSetting(
                            client.GetSetting(L"gui.density")));
                        historyEnabled = omni::insights::HistoryEnabledFromSetting(
                            client.GetSetting(HistoryEnabledSetting));
                        historyRetentionDays = omni::insights::ParseHistoryRetentionDays(
                            client.GetSetting(HistoryRetentionSetting));
                        previewDefault = insights::ToggleFromSetting(
                            client.GetSetting(PreviewDefaultSetting), false);
                        previewRemember = insights::ToggleFromSetting(
                            client.GetSetting(PreviewRememberSetting), true);
                        previewHoverDelayMs = insights::PreviewHoverDelayFromSetting(
                            client.GetSetting(PreviewHoverDelaySetting));
                        blurHide = insights::ToggleFromSetting(
                            client.GetSetting(BlurHideSetting), true);
                        invokeSelectAll = insights::ToggleFromSetting(
                            client.GetSetting(InvokeSelectAllSetting), true);
                        status = L"设置已同步";
                        break;
                    }
                    case ActionKind::AddRoot:
                        status = client.AddRoot(action.rootPath, action.label);
                        roots = client.ListRoots();
                        excludes = client.GetExcludeDirs();
                        break;
                    case ActionKind::RemoveRoot:
                        status = client.RemoveRoot(action.rootId);
                        roots = client.ListRoots();
                        excludes = client.GetExcludeDirs();
                        break;
                    case ActionKind::ToggleRoot:
                        status = client.SetRoot(action.rootId, action.enabled);
                        roots = client.ListRoots();
                        excludes = client.GetExcludeDirs();
                        break;
                    case ActionKind::ExcludeRules:
                        status = client.SetExcludeDirs(action.excludeRules);
                        // The box is re-rendered afterwards, so it has to show what the daemon
                        // actually kept rather than what the worker hoped to have written.
                        excludes = client.GetExcludeDirs();
                        break;
                    case ActionKind::SaveHotkey:
                    {
                        std::wstring currentHotkey = client.GetSetting(L"gui.hotkey");
                        if (currentHotkey.empty()) {
                            currentHotkey = DefaultHotkey;
                        }
                        if (action.hotkey == currentHotkey) {
                            status = L"全局热键已保存";
                            hotkey = currentHotkey;
                            raisePreferencesChanged = true;
                        }
                        else if (!ReserveHotkey(action.hotkey)) {
                            status = L"全局热键注册失败：该组合可能已被占用。";
                            isError = true;
                            hotkey = currentHotkey;
                        }
                        else {
                            status = client.PutSetting(L"gui.hotkey", action.hotkey);
                            hotkey = action.hotkey;
                            raisePreferencesChanged = true;
                        }
                        {
                            std::wstring storedTerminal = client.GetSetting(L"gui.terminal");
                            if (storedTerminal.empty()) {
                                storedTerminal = L"wt";
                            }
                            terminal = std::move(storedTerminal);
                        }
                        {
                            const std::wstring expandValue = client.GetSetting(L"gui.duplicate_hover_expand");
                        hoverDelayMs = insights::HoverDelayFromSetting(
                            client.GetSetting(L"gui.duplicate_hover_delay"), expandValue);
                            duplicateHoverExpand = hoverDelayMs.value_or(0u) != 0u;
                        }
                        reducedMotion = insights::ReducedMotionFromPreference(
                            client.GetSetting(L"gui.reduced_motion"));
                        break;
                    }
                    case ActionKind::SavePreferences:
                    {
                        const std::uint32_t hoverDelay =
                            action.duplicateHoverExpand
                                ? insights::HoverDelayOptionValue(
                                    static_cast<std::uint32_t>(action.hoverDelayIndex))
                                : 0u;
                        client.PutSetting(L"gui.terminal", action.terminal);
                        client.PutSetting(L"gui.duplicate_hover_expand", action.duplicateHoverExpand ? L"1" : L"0");
                        client.PutSetting(L"gui.duplicate_hover_delay", std::to_wstring(hoverDelay));
                        client.PutSetting(L"gui.reduced_motion",
                            insights::ToggleSettingValue(action.reducedMotion));
                        client.PutSetting(L"gui.search_fuzzy",
                            insights::ToggleSettingValue(action.fuzzySearch));
                        client.PutSetting(L"gui.search_semantic",
                            insights::ToggleSettingValue(action.semanticSearch));
                        const std::uint32_t requestedPreviewHoverDelay =
                            insights::PreviewHoverDelayOptionValue(static_cast<std::uint32_t>(
                                action.previewHoverDelayIndex < 0 ? 0 : action.previewHoverDelayIndex));
                        client.PutSetting(PreviewDefaultSetting,
                            insights::ToggleSettingValue(action.previewDefault));
                        client.PutSetting(PreviewRememberSetting,
                            insights::ToggleSettingValue(action.previewRemember));
                        client.PutSetting(PreviewHoverDelaySetting,
                            insights::PreviewHoverDelaySettingValue(requestedPreviewHoverDelay));
                        client.PutSetting(BlurHideSetting,
                            insights::ToggleSettingValue(action.blurHide));
                        client.PutSetting(InvokeSelectAllSetting,
                            insights::ToggleSettingValue(action.invokeSelectAll));
                        {
                            std::wstring storedHotkey = client.GetSetting(L"gui.hotkey");
                            if (storedHotkey.empty()) {
                                storedHotkey = DefaultHotkey;
                            }
                            hotkey = std::move(storedHotkey);
                        }
                        terminal = client.GetSetting(L"gui.terminal");
                        if (terminal->empty()) {
                            terminal = L"wt";
                        }
                        const std::wstring storedExpand = client.GetSetting(
                            L"gui.duplicate_hover_expand");
                        hoverDelayMs = insights::HoverDelayFromSetting(
                            client.GetSetting(L"gui.duplicate_hover_delay"), storedExpand);
                        duplicateHoverExpand = *hoverDelayMs != 0u;
                        reducedMotion = insights::ReducedMotionFromPreference(
                            client.GetSetting(L"gui.reduced_motion"));
                        fuzzySearch = insights::SearchFuzzyFromPreference(
                            client.GetSetting(L"gui.search_fuzzy"));
                        semanticSearch = insights::SearchSemanticFromPreference(
                            client.GetSetting(L"gui.search_semantic"));
                        previewDefault = insights::ToggleFromSetting(
                            client.GetSetting(PreviewDefaultSetting), false);
                        previewRemember = insights::ToggleFromSetting(
                            client.GetSetting(PreviewRememberSetting), true);
                        previewHoverDelayMs = insights::PreviewHoverDelayFromSetting(
                            client.GetSetting(PreviewHoverDelaySetting));
                        blurHide = insights::ToggleFromSetting(
                            client.GetSetting(BlurHideSetting), true);
                        invokeSelectAll = insights::ToggleFromSetting(
                            client.GetSetting(InvokeSelectAllSetting), true);
                        // A stored delay of 800 ms reads back as 800 while the picker said 1000, so
                        // the delay is compared against what the picker asked for, not the raw echo.
                        const bool preferencesMatch = *terminal == action.terminal
                            && *duplicateHoverExpand == action.duplicateHoverExpand
                            && *reducedMotion == action.reducedMotion
                            && *fuzzySearch == action.fuzzySearch
                            && *semanticSearch == action.semanticSearch
                            && *previewDefault == action.previewDefault
                            && *previewRemember == action.previewRemember
                            && *previewHoverDelayMs == requestedPreviewHoverDelay
                            && *blurHide == action.blurHide
                            && *invokeSelectAll == action.invokeSelectAll;
                        if (!preferencesMatch) {
                            isError = true;
                            status = L"后台没有完全接受偏好，已回读当前设置。";
                        }
                        else {
                            status = L"偏好已保存";
                        }
                        raisePreferencesChanged = true;
                        break;
                    }
                    case ActionKind::SetIndexMode:
                    {
                        static constexpr wchar_t const* modes[] = { L"auto", L"quiet", L"fast" };
                        if (action.modeIndex < 0 || action.modeIndex > 2) {
                            throw std::invalid_argument{ "index mode is invalid" };
                        }
                        status = client.SetIndexMode(modes[action.modeIndex]);
                        const omni::ipc::IndexStatus storedStatus = client.GetIndexStatus();
                        if (storedStatus.indexMode == modes[action.modeIndex]) {
                            modeIndex = action.modeIndex;
                        }
                        else if (storedStatus.indexMode == L"quiet") {
                            modeIndex = 1;
                        }
                        else if (storedStatus.indexMode == L"fast") {
                            modeIndex = 2;
                        }
                        else {
                            modeIndex = 0;
                        }
                        if (*modeIndex != action.modeIndex) {
                            isError = true;
                            status += L"；后台没有接受索引模式，已回读当前模式。";
                        }
                        break;
                    }
                    case ActionKind::SetAppearance:
                    {
                        if (action.themeIndex < 0 || action.themeIndex > 2) {
                            throw std::invalid_argument{ "theme is invalid" };
                        }
                        if (action.densityIndex < 0 || action.densityIndex > 1) {
                            throw std::invalid_argument{ "density is invalid" };
                        }
                        const auto theme = insights::ThemeFromIndex(action.themeIndex);
                        const auto density = insights::DensityFromIndex(action.densityIndex);
                        if (!theme || !density) {
                            throw std::invalid_argument{ "appearance is invalid" };
                        }
                        client.PutSetting(L"gui.theme", insights::ThemeSettingValue(*theme));
                        client.PutSetting(L"gui.density", insights::DensitySettingValue(*density));
                        themeIndex = action.themeIndex;
                        densityIndex = action.densityIndex;
                        raisePreferencesChanged = true;
                        status = L"外观已保存";
                        break;
                    }
                    case ActionKind::SetIncludeHidden:
                    {
                        status = client.SetIncludeHidden(action.enabled);
                        const omni::ipc::IndexStatus storedStatus = client.GetIndexStatus();
                        includeHidden = storedStatus.includeHidden;
                        if (*includeHidden != action.enabled) {
                            isError = true;
                            status += L"；后台没有接受隐藏文件设置，已回读当前状态。";
                        }
                        break;
                    }
                    case ActionKind::SetHistoryEnabled:
                    {
                        client.PutSetting(HistoryEnabledSetting, action.enabled ? L"1" : L"0");
                        bool historyForgetFailed = false;
                        // doc 42: switching history off is also a forget.  The answer a settings
                        // delete sends back describes the request, and asking to delete a key the
                        // daemon never stored arrives as an error, so the value is read before it is
                        // deleted and only the read-back afterwards is believed.
                        if (!action.enabled && !client.GetSetting(HistoryRecordsSetting).empty()) {
                            try {
                                client.DeleteSetting(HistoryRecordsSetting);
                            }
                            catch (std::exception const&) {
                                // The re-read below decides, so this error is not believed on its own.
                            }
                            historyForgetFailed = !client.GetSetting(HistoryRecordsSetting).empty();
                        }
                        historyEnabled = omni::insights::HistoryEnabledFromSetting(
                            client.GetSetting(HistoryEnabledSetting));
                        historyRetentionDays = omni::insights::ParseHistoryRetentionDays(
                            client.GetSetting(HistoryRetentionSetting));
                        raisePreferencesChanged = true;
                        if (historyEnabled != action.enabled) {
                            isError = true;
                            status = L"后台没有接受本地历史的开关，已恢复为当前状态。";
                        }
                        else if (historyForgetFailed) {
                            isError = true;
                            status = L"本地历史没能清空：后台仍然读得到旧记录。";
                        }
                        else {
                            status = action.enabled
                                ? L"本地历史已开始记录。"
                                : L"本地历史已关闭，已存条目已从本机删除。";
                        }
                        break;
                    }
                    case ActionKind::SetHistoryRetention:
                    {
                        client.PutSetting(HistoryRetentionSetting,
                            std::to_wstring(action.historyRetentionDays));
                        historyRetentionDays = omni::insights::ParseHistoryRetentionDays(
                            client.GetSetting(HistoryRetentionSetting));
                        historyEnabled = omni::insights::HistoryEnabledFromSetting(
                            client.GetSetting(HistoryEnabledSetting));
                        raisePreferencesChanged = true;
                        if (historyRetentionDays != action.historyRetentionDays) {
                            // The store clamps on its own, so a stored number that does not come back
                            // unchanged means the panel would be showing a promise nobody made.
                            isError = true;
                            status = L"后台没有接受这个保留期，已恢复为当前保留期。";
                        }
                        else {
                            status = L"本地历史保留期已设为 "
                                + std::to_wstring(*historyRetentionDays) + L" 天。";
                        }
                        break;
                    }
                    case ActionKind::ClearHistory:
                    {
                        bool forgetFailed = false;
                        if (!client.GetSetting(HistoryRecordsSetting).empty()) {
                            try {
                                client.DeleteSetting(HistoryRecordsSetting);
                            }
                            catch (std::exception const&) {
                                // Same reason as above: an error here is not the evidence.
                            }
                            forgetFailed = !client.GetSetting(HistoryRecordsSetting).empty();
                        }
                        historyEnabled = omni::insights::HistoryEnabledFromSetting(
                            client.GetSetting(HistoryEnabledSetting));
                        historyRetentionDays = omni::insights::ParseHistoryRetentionDays(
                            client.GetSetting(HistoryRetentionSetting));
                        // The search window holds the live store, so a forget only really lands once
                        // that window has re-read the now-absent value and dropped its own rows.
                        raisePreferencesChanged = true;
                        if (forgetFailed) {
                            isError = true;
                            status = L"本地历史没能清空：后台仍然读得到旧记录。";
                        }
                        else {
                            status = L"本地历史已清空。";
                        }
                        break;
                    }
                    case ActionKind::ToggleGlobalPause:
                    {
                        status = action.enabled ? client.PauseIndexing() : client.ResumeIndexing();
                        const omni::ipc::IndexStatus pauseStatus = client.GetIndexStatus();
                        paused = pauseStatus.paused;
                        if (*paused != action.enabled) {
                            isError = true;
                            status += L"；后台没有接受索引暂停状态，已回读当前状态。";
                        }
                        break;
                    }
                    case ActionKind::ReconcileRoot:
                        status = client.ReconcileRoot(action.rootId);
                        break;
                    case ActionKind::RescanRoot:
                        status = client.RescanRoot(action.rootId);
                        break;
                    case ActionKind::Diagnostics:
                        diagnostics = BuildDiagnosticsText(client);
                        status = L"诊断信息已读取";
                        break;
                    case ActionKind::ClearPreviewCache:
                        // An answer means the daemon took the request and an error arrives as an
                        // exception, so the reply text is the status and nothing else is believed.
                        status = client.ClearPreviewCache();
                        break;
                    case ActionKind::RebuildIndex:
                    {
                        std::vector<omni::ipc::RootInfo> const rebuildRoots = client.ListRoots();
                        const std::size_t submitted = rebuildRoots.size() < MaxRebuildRoots
                            ? rebuildRoots.size() : MaxRebuildRoots;
                        if (submitted == 0) {
                            isError = true;
                            status = L"还没有扫描位置可以重建。";
                            break;
                        }
                        std::size_t failures = 0;
                        for (std::size_t index = 0; index < submitted; ++index) {
                            try {
                                client.RescanRoot(rebuildRoots[index].id);
                            }
                            catch (std::exception const&) {
                                ++failures;
                            }
                        }
                        isError = failures != 0;
                        status = failures == 0
                            ? L"已提交 " + std::to_wstring(static_cast<unsigned long long>(submitted))
                                + L" 个扫描位置的完整重建。"
                            : std::to_wstring(static_cast<unsigned long long>(failures)) + L" / "
                                + std::to_wstring(static_cast<unsigned long long>(submitted))
                                + L" 个位置拒绝了重建请求。";
                        if (rebuildRoots.size() > submitted) {
                            status += L"另有 "
                                + std::to_wstring(static_cast<unsigned long long>(
                                    rebuildRoots.size() - submitted))
                                + L" 个位置超出了单次重建上限，请再点一次。";
                        }
                        break;
                    }
                    case ActionKind::None:
                        break;
                    }
                }
                catch (std::exception const& error) {
                    isError = true;
                    const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                        error.what(), -1, nullptr, 0);
                    if (length > 0) {
                        status.resize(static_cast<std::size_t>(length - 1));
                        MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, error.what(), -1,
                            status.data(), length);
                    }
                    else {
                        status = L"设置操作失败";
                    }
                }
                catch (...) {
                    status = L"设置操作失败（未知异常）";
                    isError = true;
                }

                const winrt::weak_ref<SettingsWindow> weak = get_weak();
                implementation->dispatcher.TryEnqueue([weak,
                    actionId,
                    roots = std::move(roots), excludes = std::move(excludes),
                    hotkey = std::move(hotkey), terminal = std::move(terminal),
                    duplicateHoverExpand, hoverDelayMs, reducedMotion,
                    fuzzySearch, semanticSearch, modeIndex, includeHidden, paused,
                    themeIndex, densityIndex, historyEnabled, historyRetentionDays,
                    previewDefault, previewRemember, previewHoverDelayMs, blurHide, invokeSelectAll,
                    diagnostics,
                    raisePreferencesChanged,
                    status = std::move(status), isError]
                {
                    auto window = weak.get();
                    if (!window) {
                        return;
                    }
                    // The render below assigns combo and toggle values programmatically. Mark it
                    // so the selection handlers do not mistake a load for a user edit and write
                    // the same preferences back to the daemon every time the window opens.
                    RenderingGuard const rendering{ window->implementation->renderingPreferences };
                    if (roots) {
                        window->RenderRoots(*roots);
                    }
                    if (hotkey.has_value()) {
                        window->HotkeyBox().Text(winrt::hstring{ FormatHotkey(*hotkey) });
                        window->HotkeySummaryText().Text(winrt::hstring{ FormatHotkey(*hotkey) });
                    }
                    if (terminal.has_value()) {
                        if (*terminal == L"powershell") {
                            window->TerminalCombo().SelectedIndex(1);
                        }
                        else if (*terminal == L"cmd") {
                            window->TerminalCombo().SelectedIndex(2);
                        }
                        else {
                            window->TerminalCombo().SelectedIndex(0);
                        }
                    }
                    if (duplicateHoverExpand.has_value()) {
                        window->DuplicateHoverExpand().IsOn(*duplicateHoverExpand);
                    }
                    if (hoverDelayMs.has_value()) {
                        window->HoverDelayCombo().SelectedIndex(
                            static_cast<int>(insights::HoverDelayOptionIndex(*hoverDelayMs)));
                    }
                    if (reducedMotion.has_value()) {
                        window->ReducedMotionToggle().IsOn(*reducedMotion);
                    }
                    if (fuzzySearch.has_value()) {
                        window->FuzzySearchToggle().IsOn(*fuzzySearch);
                    }
                    if (semanticSearch.has_value()) {
                        window->SemanticSearchToggle().IsOn(*semanticSearch);
                    }
                    if (themeIndex.has_value()) {
                        window->ThemeCombo().SelectedIndex(*themeIndex);
                        if (auto const theme = insights::ThemeFromIndex(*themeIndex)) {
                            if (auto content = window->Content()
                                .try_as<Microsoft::UI::Xaml::FrameworkElement>())
                            {
                                content.RequestedTheme(*theme == insights::GuiTheme::Light
                                    ? Microsoft::UI::Xaml::ElementTheme::Light
                                    : *theme == insights::GuiTheme::Dark
                                    ? Microsoft::UI::Xaml::ElementTheme::Dark
                                    : Microsoft::UI::Xaml::ElementTheme::Default);
                            }
                        }
                    }
                    if (densityIndex.has_value()) {
                        window->DensityCombo().SelectedIndex(*densityIndex);
                    }
                    if (previewDefault.has_value()) {
                        window->PreviewDefaultToggle().IsOn(*previewDefault);
                    }
                    if (previewRemember.has_value()) {
                        window->PreviewRememberToggle().IsOn(*previewRemember);
                    }
                    if (previewHoverDelayMs.has_value()) {
                        window->PreviewHoverDelayCombo().SelectedIndex(static_cast<int>(
                            insights::PreviewHoverDelayOptionIndex(*previewHoverDelayMs)));
                    }
                    if (blurHide.has_value()) {
                        window->BlurHideToggle().IsOn(*blurHide);
                    }
                    if (invokeSelectAll.has_value()) {
                        window->InvokeSelectAllToggle().IsOn(*invokeSelectAll);
                    }
                    if (modeIndex.has_value()) {
                        window->IndexModeCombo().SelectedIndex(*modeIndex);
                    }
                    if (includeHidden.has_value()) {
                        window->IncludeHiddenToggle().IsOn(*includeHidden);
                    }
                    if (historyEnabled.has_value()) {
                        window->HistoryToggle().IsOn(*historyEnabled);
                    }
                    if (historyRetentionDays.has_value()) {
                        window->HistoryRetentionCombo().SelectedIndex(
                            HistoryRetentionOptionIndex(*historyRetentionDays));
                    }
                    if (paused.has_value()) {
                        window->GlobalIndexButton().Content(
                            winrt::box_value(*paused ? L"恢复后台索引" : L"暂停后台索引"));
                    }
                    if (excludes) {
                        window->ExcludeBox().Text(winrt::hstring{
                            excludes->empty() ? L"" : [&excludes]
                            {
                                std::wstring value = excludes->front();
                                for (std::size_t index = 1; index < excludes->size(); ++index) {
                                    value += L"\r\n" + (*excludes)[index];
                                }
                                return value;
                            }() });
                    }
                    if (diagnostics) {
                        window->DiagnosticsBox().Text(winrt::hstring{ *diagnostics });
                    }
                    window->RenderStatus(L"[" + std::to_wstring(actionId) + L"] " + status, isError);
                    window->SetBusy(false);
                    if (raisePreferencesChanged) {
                        window->preferencesChanged(nullptr, nullptr);
                    }
                });
            }
        } };
    }

    SettingsWindow::~SettingsWindow() = default;

    void SettingsWindow::BeginLoad()
    {
        SubmitLoad();
    }

    winrt::event_token SettingsWindow::PreferencesChanged(
        winrt::Windows::Foundation::EventHandler<winrt::Windows::Foundation::IInspectable> const& handler)
    {
        return preferencesChanged.add(handler);
    }

    void SettingsWindow::PreferencesChanged(winrt::event_token const& token) noexcept
    {
        preferencesChanged.remove(token);
    }

    void SettingsWindow::OnNewRootKeyDown(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const& arguments)
    {
        if (arguments.Key() == winrt::Windows::System::VirtualKey::Enter) {
            arguments.Handled(true);
            AddRootFromInput();
        }
    }

    void SettingsWindow::OnAddRootClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        AddRootFromInput();
    }

    void SettingsWindow::AddRootFromInput()
    {
        if (!implementation) {
            return;
        }
        const std::wstring root = Trim(NewRootBox().Text().c_str());
        if (root.empty()) {
            RenderStatus(L"请输入要添加的绝对路径。", true);
            return;
        }
        if (root.size() > 32767) {
            RenderStatus(L"路径过长。", true);
            return;
        }
        SubmitAddRoot(root, DeriveLabel(root));
        NewRootBox().Text(L"");
    }

    void SettingsWindow::OnRefreshClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitLoad();
    }

    void SettingsWindow::OnRemoveRootClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        auto item = RootList().SelectedItem().try_as<winrt::OmniRepere::RootSettingsItem>();
        if (!item) {
            RenderStatus(L"请先选择一个扫描位置。", true);
            return;
        }
        SubmitRemoveRoot(item.RootId());
    }

    void SettingsWindow::OnToggleRootClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        auto item = RootList().SelectedItem().try_as<winrt::OmniRepere::RootSettingsItem>();
        if (!item) {
            RenderStatus(L"请先选择一个扫描位置。", true);
            return;
        }
        SubmitToggleRoot(item.RootId(), !item.Enabled());
    }

    void SettingsWindow::OnReconcileRootClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        const std::int64_t rootId = SelectedRootId();
        if (rootId > 0) {
            SubmitRootMaintenance(rootId, false);
        }
    }

    void SettingsWindow::OnRescanRootClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        const std::int64_t rootId = SelectedRootId();
        if (rootId > 0) {
            SubmitRootMaintenance(rootId, true);
        }
    }

    void SettingsWindow::OnIndexModeChanged(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&)
    {
        // A load render selects this item programmatically; only a real user edit may write
        // the preference back to the daemon and replace the status line.
        if (implementation && !implementation->renderingPreferences)
        {
            SubmitSetIndexMode(IndexModeCombo().SelectedIndex());
        }
    }

    void SettingsWindow::OnThemeChanged(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&)
    {
        if (implementation && !implementation->renderingPreferences) {
            SubmitSetAppearance(ThemeCombo().SelectedIndex(), DensityCombo().SelectedIndex());
        }
    }

    void SettingsWindow::OnIncludeHiddenToggled(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        // A load render assigns this toggle programmatically; only a real user edit may write
        // the preference back to the daemon and replace the status line.
        if (implementation && !implementation->renderingPreferences)
        {
            SubmitSetIncludeHidden(IncludeHiddenToggle().IsOn());
        }
    }

    void SettingsWindow::OnHistoryToggleToggled(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        // A load render assigns this toggle programmatically; only a real user edit may change what
        // the daemon records, and for the off direction what it already recorded.
        if (implementation && !implementation->renderingPreferences)
        {
            SubmitSetHistoryEnabled(HistoryToggle().IsOn());
        }
    }

    void SettingsWindow::OnHistoryRetentionChanged(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&)
    {
        // As above: a programmatic selection during a load must not write the preference back.
        if (implementation && !implementation->renderingPreferences)
        {
            SubmitSetHistoryRetention(
                HistoryRetentionOptionValue(HistoryRetentionCombo().SelectedIndex()));
        }
    }

    void SettingsWindow::OnClearHistoryClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitClearHistory();
    }

    void SettingsWindow::OnClearPreviewCacheClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitClearPreviewCache();
    }

    void SettingsWindow::OnDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitDiagnostics();
    }

    void SettingsWindow::OnRebuildIndexClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitRebuildIndex();
    }

    void SettingsWindow::OnExportDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        // Export means "hand over what is on screen", so it never quietly re-reads: a second read
        // could describe a different moment than the one the user just looked at.
        const std::wstring text = DiagnosticsBox().Text().c_str();
        if (text.empty()) {
            RenderStatus(L"先读取诊断信息，再导出。", true);
            return;
        }
        std::wstring folder;
        std::wstring failure;
        if (!PickFolderWithNativeDialog(OwnerHandle(), L"选择诊断文件的保存目录", folder, failure)) {
            RenderStatus(failure.empty() ? L"没有选择目录，诊断文件没有导出。" : failure, !failure.empty());
            return;
        }
        std::wstring path;
        if (!ExportDiagnosticsText(text, folder, path, failure)) {
            RenderStatus(failure, true);
            return;
        }
        RenderStatus(L"诊断文件已写入 " + path, false);
    }

    void SettingsWindow::OnGlobalIndexClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitGlobalIndexing(winrt::unbox_value<winrt::hstring>(GlobalIndexButton().Content())
            == L"暂停后台索引");
    }

    void SettingsWindow::OnSaveExcludesClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        const auto [rules, error] = ParseExcludeRules(ExcludeBox().Text().c_str());
        if (!error.empty()) {
            RenderStatus(error, true);
            return;
        }
        SubmitExcludeRules(rules);
    }

    HWND SettingsWindow::OwnerHandle()
    {
        return winrt::Microsoft::UI::GetWindowFromWindowId(AppWindow().Id());
    }

    // 26: adding or excluding a directory goes through the native folder picker. The shell
    // common item dialog with FOS_PICKFOLDERS is the same object Explorer uses, needs no
    // optional capability, works unpackaged, and returns a real filesystem path rather
    // than a lossy string projection. The caller only ever sees a path it can validate.
    // Cancelling is an ordinary outcome and stays silent; a genuine failure has to reach
    // the status line, otherwise a broken button is indistinguishable from a cancelled one.
    bool SettingsWindow::PickFolderWithNativeDialog(HWND owner, std::wstring const& title,
        std::wstring& result, std::wstring& failure)
    {
        result.clear();
        failure.clear();
        ComApartment const apartment;
        winrt::com_ptr<IFileOpenDialog> dialog;
        // CoCreateInstance wants a class identity. __uuidof(IFileOpenDialog) is the interface
        // identity and answers REGDB_E_CLASSNOTREG, so the FileOpenDialog coclass is used.
        HRESULT status = ::CoCreateInstance(__uuidof(FileOpenDialog), nullptr,
            CLSCTX_INPROC_SERVER, IID_PPV_ARGS(dialog.put()));
        if (SUCCEEDED(status))
        {
            status = dialog->SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST | FOS_FORCESHOWHIDDEN);
        }
        if (SUCCEEDED(status))
        {
            status = dialog->SetTitle(title.c_str());
        }
        if (SUCCEEDED(status))
        {
            status = dialog->SetOkButtonLabel(FolderPickerOkLabel);
        }
        if (SUCCEEDED(status))
        {
            status = dialog->Show(owner);
        }
        if (FAILED(status))
        {
            if (status != HRESULT_FROM_WIN32(ERROR_CANCELLED))
            {
                failure = FormatPickerFailure(L"目录选择器无法打开", status);
            }
            return false;
        }
        winrt::com_ptr<IShellItem> item;
        status = dialog->GetResult(item.put());
        if (FAILED(status) || item == nullptr)
        {
            failure = FormatPickerFailure(L"目录选择器没有返回目录", status);
            return false;
        }
        PWSTR rawPath = nullptr;
        status = item->GetDisplayName(SIGDN_FILESYSPATH, &rawPath);
        if (FAILED(status) || rawPath == nullptr)
        {
            failure = FormatPickerFailure(L"目录选择器返回的目录无法读取", status);
            if (rawPath != nullptr)
            {
                CoTaskMemFree(rawPath);
            }
            return false;
        }
        std::wstring path{ rawPath };
        CoTaskMemFree(rawPath);
        // The shell can hand back an extended-length path. Keep it in the same shape the
        // typed-path input uses so the daemon sees one canonical spelling.
        if (path.starts_with(L"\\\\?\\UNC\\"))
        {
            path.replace(0, 8, L"\\\\");
        }
        else if (path.starts_with(L"\\\\?\\"))
        {
            path.erase(0, 4);
        }
        while (path.size() > 3 && path.back() == L'\\')
        {
            path.pop_back();
        }
        if (path.empty() || path.size() > MaxPickerPathLength)
        {
            failure = L"目录选择器返回的目录不可用。";
            return false;
        }
        result = std::move(path);
        return true;
    }

    void SettingsWindow::OnBrowseRootClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        std::wstring path;
        std::wstring failure;
        if (!PickFolderWithNativeDialog(OwnerHandle(), L"选择要扫描的目录", path, failure))
        {
            if (!failure.empty())
            {
                RenderStatus(failure, true);
            }
            return;
        }
        NewRootBox().Text(winrt::hstring{ path });
        AddRootFromInput();
    }

    void SettingsWindow::OnBrowseExcludeClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        std::wstring path;
        std::wstring failure;
        if (!PickFolderWithNativeDialog(OwnerHandle(), L"选择要排除的目录", path, failure))
        {
            if (!failure.empty())
            {
                RenderStatus(failure, true);
            }
            return;
        }
        std::wstring text{ ExcludeBox().Text().c_str() };
        while (!text.empty() && (text.back() == L'\n' || text.back() == L'\r' || text.back() == L' '))
        {
            text.pop_back();
        }
        if (!text.empty())
        {
            text += L"\r\n";
        }
        text += path;
        ExcludeBox().Text(winrt::hstring{ text });
        if (text.size() <= static_cast<std::size_t>(INT32_MAX))
        {
            ExcludeBox().Select(static_cast<int32_t>(text.size()), 0);
        }
        RenderStatus(L"已添加排除目录，点击保存后由后台收敛。", false);
    }

    void SettingsWindow::OnHotkeyKeyDown(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        arguments.Handled(true);
        const winrt::Windows::System::VirtualKey key = arguments.Key();
        std::wstring keyName;
        if (key >= winrt::Windows::System::VirtualKey::A && key <= winrt::Windows::System::VirtualKey::Z) {
            keyName = std::wstring{ static_cast<wchar_t>(L'a' + (static_cast<std::uint32_t>(key) - static_cast<std::uint32_t>(winrt::Windows::System::VirtualKey::A))) };
        }
        else if (key >= winrt::Windows::System::VirtualKey::Number0 && key <= winrt::Windows::System::VirtualKey::Number9) {
            keyName = std::wstring{ static_cast<wchar_t>(L'0' + (static_cast<std::uint32_t>(key) - static_cast<std::uint32_t>(winrt::Windows::System::VirtualKey::Number0))) };
        }
        else if (key == winrt::Windows::System::VirtualKey::Space) {
            keyName = L"space";
        }
        else if (key >= winrt::Windows::System::VirtualKey::F1 && key <= winrt::Windows::System::VirtualKey::F24) {
            keyName = L"f" + std::to_wstring(static_cast<std::uint32_t>(key) - static_cast<std::uint32_t>(winrt::Windows::System::VirtualKey::F1) + 1);
        }
        else {
            implementation->capturedHotkey.clear();
            HotkeyBox().Text(winrt::hstring{});
            RenderStatus(L"热键仅支持 Ctrl/Alt/Shift/Win 加字母、数字、Space 或 F1–F24。", true);
            return;
        }

        std::wstring hotkey;
        if ((GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0) {
            hotkey += L"ctrl+";
        }
        if ((GetAsyncKeyState(VK_MENU) & 0x8000) != 0) {
            hotkey += L"alt+";
        }
        if ((GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0) {
            hotkey += L"shift+";
        }
        if ((GetAsyncKeyState(VK_LWIN) & 0x8000) != 0 || (GetAsyncKeyState(VK_RWIN) & 0x8000) != 0) {
            hotkey += L"win+";
        }
        hotkey += keyName;
        implementation->capturedHotkey = hotkey;
        HotkeyBox().Text(winrt::hstring{ FormatHotkey(hotkey) });
    }

    void SettingsWindow::OnSaveHotkeyClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation || implementation->capturedHotkey.empty()) {
            RenderStatus(L"请先捕获新的全局热键。", true);
            return;
        }
        SubmitSaveHotkey(implementation->capturedHotkey);
    }

    void SettingsWindow::OnResetHotkeyClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        implementation->capturedHotkey = DefaultHotkey;
        HotkeyBox().Text(winrt::hstring{ FormatHotkey(DefaultHotkey) });
        SubmitSaveHotkey(DefaultHotkey);
    }

    void SettingsWindow::OnSavePreferencesClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        const int terminalIndex = TerminalCombo().SelectedIndex();
        std::wstring terminal = L"wt";
        if (terminalIndex == 1) {
            terminal = L"powershell";
        }
        else if (terminalIndex == 2) {
            terminal = L"cmd";
        }
        SubmitSavePreferences(terminal, DuplicateHoverExpand().IsOn(), HoverDelayCombo().SelectedIndex(),
            ReducedMotionToggle().IsOn(), FuzzySearchToggle().IsOn(), SemanticSearchToggle().IsOn(),
            PreviewDefaultToggle().IsOn(), PreviewRememberToggle().IsOn(),
            PreviewHoverDelayCombo().SelectedIndex(), BlurHideToggle().IsOn(),
            InvokeSelectAllToggle().IsOn());
    }

    void SettingsWindow::OnRootSelectionChanged(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&)
    {
        const bool hasSelection = RootList().SelectedItem() != nullptr;
        ToggleRootButton().IsEnabled(hasSelection);
        RemoveRootButton().IsEnabled(hasSelection);
        ReconcileRootButton().IsEnabled(hasSelection);
        RescanRootButton().IsEnabled(hasSelection);
    }

    void SettingsWindow::SubmitLoad()
    {
        PendingAction action;
        action.kind = ActionKind::Load;
        SettingsSubmitHelper::Submit(*this, std::move(action), nullptr);
    }

    void SettingsWindow::SubmitAddRoot(std::wstring const& root, std::wstring const& label)
    {
        PendingAction action;
        action.kind = ActionKind::AddRoot;
        action.rootPath = root;
        action.label = label;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在添加扫描位置…");
    }

    void SettingsWindow::SubmitRemoveRoot(std::int64_t rootId)
    {
        PendingAction action;
        action.kind = ActionKind::RemoveRoot;
        action.rootId = rootId;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在移除扫描位置…");
    }

    void SettingsWindow::SubmitToggleRoot(std::int64_t rootId, bool enabled)
    {
        PendingAction action;
        action.kind = ActionKind::ToggleRoot;
        action.rootId = rootId;
        action.enabled = enabled;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            enabled ? L"正在启用扫描位置…" : L"正在暂停扫描位置…");
    }

    void SettingsWindow::SubmitExcludeRules(std::vector<std::wstring> const& directories)
    {
        PendingAction action;
        action.kind = ActionKind::ExcludeRules;
        action.excludeRules = directories;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在保存排除规则…");
    }

    void SettingsWindow::SubmitSaveHotkey(std::wstring const& hotkey)
    {
        PendingAction action;
        action.kind = ActionKind::SaveHotkey;
        action.hotkey = hotkey;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在保存全局热键…");
    }

    void SettingsWindow::SubmitSavePreferences(std::wstring const& terminal, bool duplicateHoverExpand,
        int hoverDelayIndex, bool reducedMotion, bool fuzzySearch, bool semanticSearch,
        bool previewDefault, bool previewRemember, int previewHoverDelayIndex, bool blurHide,
        bool invokeSelectAll)
    {
        PendingAction action;
        action.kind = ActionKind::SavePreferences;
        action.terminal = terminal;
        action.duplicateHoverExpand = duplicateHoverExpand;
        action.hoverDelayIndex = hoverDelayIndex;
        action.reducedMotion = reducedMotion;
        action.fuzzySearch = fuzzySearch;
        action.semanticSearch = semanticSearch;
        action.previewDefault = previewDefault;
        action.previewRemember = previewRemember;
        action.previewHoverDelayIndex = previewHoverDelayIndex;
        action.blurHide = blurHide;
        action.invokeSelectAll = invokeSelectAll;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在保存偏好…");
    }

    void SettingsWindow::SubmitSetIndexMode(int modeIndex)
    {
        if (modeIndex < 0 || modeIndex > 2) {
            return;
        }
        PendingAction action;
        action.kind = ActionKind::SetIndexMode;
        action.modeIndex = modeIndex;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在应用索引模式…");
    }

    void SettingsWindow::SubmitSetAppearance(int themeIndex, int densityIndex)
    {
        if (themeIndex < 0 || themeIndex > 2 || densityIndex < 0 || densityIndex > 1) {
            return;
        }
        PendingAction action;
        action.kind = ActionKind::SetAppearance;
        action.themeIndex = themeIndex;
        action.densityIndex = densityIndex;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在应用外观…");
    }

    void SettingsWindow::SubmitSetIncludeHidden(bool includeHidden)
    {
        PendingAction action;
        action.kind = ActionKind::SetIncludeHidden;
        action.enabled = includeHidden;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在应用隐藏文件策略…");
    }

    void SettingsWindow::SubmitSetHistoryEnabled(bool enabled)
    {
        PendingAction action;
        action.kind = ActionKind::SetHistoryEnabled;
        action.enabled = enabled;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            enabled ? L"正在开启本地历史…" : L"正在关闭并清空本地历史…");
    }

    void SettingsWindow::SubmitSetHistoryRetention(std::uint32_t retentionDays)
    {
        if (!implementation || retentionDays == 0) {
            // 0 is not on the menu and would mean "keep nothing", which is what 清空 does and says.
            return;
        }
        PendingAction action;
        action.kind = ActionKind::SetHistoryRetention;
        action.historyRetentionDays = retentionDays;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在设置本地历史保留期…");
    }

    void SettingsWindow::SubmitClearHistory()
    {
        PendingAction action;
        action.kind = ActionKind::ClearHistory;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在清空本地历史…");
    }

    void SettingsWindow::SubmitClearPreviewCache()
    {
        PendingAction action;
        action.kind = ActionKind::ClearPreviewCache;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在清理 Preview cache…");
    }

    void SettingsWindow::SubmitDiagnostics()
    {
        PendingAction action;
        action.kind = ActionKind::Diagnostics;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在读取诊断信息…");
    }

    void SettingsWindow::SubmitRebuildIndex()
    {
        PendingAction action;
        action.kind = ActionKind::RebuildIndex;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在提交完整重建…");
    }

    bool SettingsWindow::ExportDiagnosticsText(std::wstring const& text, std::wstring const& folder,
        std::wstring& path, std::wstring& failure)
    {
        if (text.empty() || text.size() > MaxDiagnosticsChars + 64) {
            // The panel caps its own text, so anything longer is not something this window wrote.
            failure = L"诊断内容超出预期长度，没有导出。";
            return false;
        }
        if (folder.empty() || folder.size() > MaxExportPathChars) {
            failure = L"保存目录不可用，诊断文件没有导出。";
            return false;
        }
        SYSTEMTIME now{};
        GetLocalTime(&now);
        std::wstring const name = L"omnirepere-diagnostics-"
            + std::to_wstring(static_cast<unsigned>(now.wYear)) + Padded(now.wMonth) + Padded(now.wDay)
            + L"-" + Padded(now.wHour) + Padded(now.wMinute) + Padded(now.wSecond) + L".txt";
        path = (std::filesystem::path{ folder } / name).wstring();
        if (path.size() > MaxExportPathChars) {
            failure = L"保存路径过长，诊断文件没有导出。";
            return false;
        }
        std::ofstream stream{ path, std::ios::binary | std::ios::trunc };
        if (!stream) {
            failure = L"写不进这个目录，检查一下权限或路径长度。";
            return false;
        }
        // UTF-16 with a byte-order mark: the panel already holds UTF-16, and Notepad reads this
        // without guessing an encoding.  The payload is capped above, so the write is bounded.
        wchar_t const byteOrderMark = 0xFEFF;
        stream.write(reinterpret_cast<char const*>(&byteOrderMark),
            static_cast<std::streamsize>(sizeof(wchar_t)));
        stream.write(reinterpret_cast<char const*>(text.data()),
            static_cast<std::streamsize>(text.size() * sizeof(wchar_t)));
        const bool written = stream.good();
        stream.close();
        if (!written || !stream.good()) {
            failure = L"诊断文件只写了一半，已当作失败。";
            std::error_code ignored;
            std::filesystem::remove(path, ignored);
            return false;
        }
        return true;
    }

    void SettingsWindow::SubmitGlobalIndexing(bool pause)
    {
        PendingAction action;
        action.kind = ActionKind::ToggleGlobalPause;
        action.enabled = pause;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            pause ? L"正在暂停后台索引…" : L"正在恢复后台索引…");
    }

    void SettingsWindow::SubmitRootMaintenance(std::int64_t rootId, bool rescan)
    {
        if (rootId <= 0) {
            RenderStatus(L"请先选择一个扫描位置。", true);
            return;
        }
        PendingAction action;
        action.kind = rescan ? ActionKind::RescanRoot : ActionKind::ReconcileRoot;
        action.rootId = rootId;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            rescan ? L"已提交根目录重建…" : L"正在整理根目录…");
    }

    std::int64_t SettingsWindow::SelectedRootId()
    {
        auto item = RootList().SelectedItem().try_as<winrt::OmniRepere::RootSettingsItem>();
        return item ? item.RootId() : 0;
    }

    void SettingsWindow::RenderRoots(std::vector<omni::ipc::RootInfo> const& roots)
    {
        implementation->rootItems.Clear();
        for (omni::ipc::RootInfo const& root : roots) {
            auto item = winrt::make<implementation::RootSettingsItem>();
            item.RootId(root.id);
            item.Label(root.label.empty() ? root.path : root.label);
            item.Path(root.path);
            item.Enabled(root.enabled);
            item.Status(root.enabled ? L"已启用" : L"已暂停");
            implementation->rootItems.Append(item);
        }
    }

    void SettingsWindow::RenderStatus(std::wstring const& status, bool isError)
    {
        StatusInfo().IsOpen(true);
        StatusInfo().Severity(isError ? Microsoft::UI::Xaml::Controls::InfoBarSeverity::Error
            : Microsoft::UI::Xaml::Controls::InfoBarSeverity::Informational);
        StatusInfo().Message(winrt::hstring{ status });
    }

    void SettingsWindow::SetBusy(bool busy)
    {
        AddRootButton().IsEnabled(!busy);
        BrowseRootButton().IsEnabled(!busy);
        BrowseExcludeButton().IsEnabled(!busy);
        RefreshButton().IsEnabled(!busy);
        SaveExcludesButton().IsEnabled(!busy);
        SaveHotkeyButton().IsEnabled(!busy);
        ResetHotkeyButton().IsEnabled(!busy);
        SavePreferencesButton().IsEnabled(!busy);
        IndexModeCombo().IsEnabled(!busy);
        IncludeHiddenToggle().IsEnabled(!busy);
        GlobalIndexButton().IsEnabled(!busy);
        ClearPreviewCacheButton().IsEnabled(!busy);
        DiagnosticsButton().IsEnabled(!busy);
        ExportDiagnosticsButton().IsEnabled(!busy);
        RebuildIndexButton().IsEnabled(!busy);
        if (busy) {
            ToggleRootButton().IsEnabled(false);
            RemoveRootButton().IsEnabled(false);
            ReconcileRootButton().IsEnabled(false);
            RescanRootButton().IsEnabled(false);
        }
        else {
            const bool hasSelection = RootList().SelectedItem() != nullptr;
            ToggleRootButton().IsEnabled(hasSelection);
            RemoveRootButton().IsEnabled(hasSelection);
            ReconcileRootButton().IsEnabled(hasSelection);
            RescanRootButton().IsEnabled(hasSelection);
        }
    }

    template <>
    void SettingsWindowT<SettingsWindow>::InitializeComponent()
    {
        if (!_contentLoaded) {
            _contentLoaded = true;
            const winrt::Windows::Foundation::Uri resourceLocator{ L"ms-appx:///SettingsWindow.xaml" };
            Microsoft::UI::Xaml::Application::LoadComponent(
                *this, resourceLocator, Microsoft::UI::Xaml::Controls::Primitives::ComponentResourceLocation::Application);
        }
    }

    template <>
    void SettingsWindowT<SettingsWindow>::Connect(std::int32_t connectionId, IInspectable const& target)
    {
        auto self = static_cast<SettingsWindow*>(this);
        (void)connectionId;
        auto element = target.try_as<Microsoft::UI::Xaml::FrameworkElement>();
        if (!element) {
            return;
        }
        const winrt::hstring name = element.Name();
        if (name == L"StatusInfo") {
            StatusInfo(target.as<Microsoft::UI::Xaml::Controls::InfoBar>());
        }
        else if (name == L"NewRootBox") {
            NewRootBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
            NewRootBox().KeyDown({ self, &SettingsWindow::OnNewRootKeyDown });
        }
        else if (name == L"AddRootButton") {
            AddRootButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            AddRootButton().Click({ self, &SettingsWindow::OnAddRootClick });
        }
        else if (name == L"BrowseRootButton") {
            BrowseRootButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            BrowseRootButton().Click({ self, &SettingsWindow::OnBrowseRootClick });
        }
        else if (name == L"RefreshButton") {
            RefreshButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            RefreshButton().Click({ self, &SettingsWindow::OnRefreshClick });
        }
        else if (name == L"RootList") {
            RootList(target.as<Microsoft::UI::Xaml::Controls::ListView>());
            RootList().SelectionChanged({ self, &SettingsWindow::OnRootSelectionChanged });
        }
        else if (name == L"ToggleRootButton") {
            ToggleRootButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ToggleRootButton().Click({ self, &SettingsWindow::OnToggleRootClick });
        }
        else if (name == L"RemoveRootButton") {
            RemoveRootButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            RemoveRootButton().Click({ self, &SettingsWindow::OnRemoveRootClick });
        }
        else if (name == L"ReconcileRootButton") {
            ReconcileRootButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ReconcileRootButton().Click({ self, &SettingsWindow::OnReconcileRootClick });
        }
        else if (name == L"RescanRootButton") {
            RescanRootButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            RescanRootButton().Click({ self, &SettingsWindow::OnRescanRootClick });
        }
        else if (name == L"ExcludeBox") {
            ExcludeBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"SaveExcludesButton") {
            SaveExcludesButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            SaveExcludesButton().Click({ self, &SettingsWindow::OnSaveExcludesClick });
        }
        else if (name == L"BrowseExcludeButton") {
            BrowseExcludeButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            BrowseExcludeButton().Click({ self, &SettingsWindow::OnBrowseExcludeClick });
        }
        else if (name == L"HotkeyBox") {
            HotkeyBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
            HotkeyBox().KeyDown({ self, &SettingsWindow::OnHotkeyKeyDown });
        }
        else if (name == L"SaveHotkeyButton") {
            SaveHotkeyButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            SaveHotkeyButton().Click({ self, &SettingsWindow::OnSaveHotkeyClick });
        }
        else if (name == L"ResetHotkeyButton") {
            ResetHotkeyButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ResetHotkeyButton().Click({ self, &SettingsWindow::OnResetHotkeyClick });
        }
        else if (name == L"TerminalCombo") {
            TerminalCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
        }
        else if (name == L"DuplicateHoverExpand") {
            DuplicateHoverExpand(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"HoverDelayCombo") {
            HoverDelayCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
        }
        else if (name == L"ReducedMotionToggle") {
            ReducedMotionToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"FuzzySearchToggle") {
            FuzzySearchToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"SemanticSearchToggle") {
            SemanticSearchToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"PreviewDefaultToggle") {
            PreviewDefaultToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"PreviewRememberToggle") {
            PreviewRememberToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"PreviewHoverDelayCombo") {
            PreviewHoverDelayCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
        }
        else if (name == L"BlurHideToggle") {
            BlurHideToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"InvokeSelectAllToggle") {
            InvokeSelectAllToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"HotkeySummaryText") {
            HotkeySummaryText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"IndexModeCombo") {
            IndexModeCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
        }
        else if (name == L"ThemeCombo") {
            ThemeCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
            ThemeCombo().SelectionChanged({ self, &SettingsWindow::OnThemeChanged });
        }
        else if (name == L"DensityCombo") {
            DensityCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
            DensityCombo().SelectionChanged({ self, &SettingsWindow::OnThemeChanged });
        }
        else if (name == L"IncludeHiddenToggle") {
            IncludeHiddenToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
            IncludeHiddenToggle().Toggled({ self, &SettingsWindow::OnIncludeHiddenToggled });
        }
        else if (name == L"GlobalIndexButton") {
            GlobalIndexButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            GlobalIndexButton().Click({ self, &SettingsWindow::OnGlobalIndexClick });
        }
        else if (name == L"SavePreferencesButton") {
            SavePreferencesButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            SavePreferencesButton().Click({ self, &SettingsWindow::OnSavePreferencesClick });
        }
        else if (name == L"HistoryToggle") {
            HistoryToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
            HistoryToggle().Toggled({ self, &SettingsWindow::OnHistoryToggleToggled });
        }
        else if (name == L"HistoryRetentionCombo") {
            HistoryRetentionCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
            HistoryRetentionCombo().SelectionChanged({ self, &SettingsWindow::OnHistoryRetentionChanged });
        }
        else if (name == L"ClearHistoryButton") {
            ClearHistoryButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ClearHistoryButton().Click({ self, &SettingsWindow::OnClearHistoryClick });
        }
        else if (name == L"ClearPreviewCacheButton") {
            ClearPreviewCacheButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ClearPreviewCacheButton().Click({ self, &SettingsWindow::OnClearPreviewCacheClick });
        }
        else if (name == L"DiagnosticsButton") {
            DiagnosticsButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            DiagnosticsButton().Click({ self, &SettingsWindow::OnDiagnosticsClick });
        }
        else if (name == L"ExportDiagnosticsButton") {
            ExportDiagnosticsButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ExportDiagnosticsButton().Click({ self, &SettingsWindow::OnExportDiagnosticsClick });
        }
        else if (name == L"RebuildIndexButton") {
            RebuildIndexButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            RebuildIndexButton().Click({ self, &SettingsWindow::OnRebuildIndexClick });
        }
        else if (name == L"DiagnosticsBox") {
            DiagnosticsBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        _contentLoaded = true;
    }

    template <>
    Microsoft::UI::Xaml::Markup::IComponentConnector
    SettingsWindowT<SettingsWindow>::GetBindingConnector(std::int32_t, IInspectable const&)
    {
        return nullptr;
    }

    template <>
    void SettingsWindowT<SettingsWindow>::UnloadObject(Microsoft::UI::Xaml::DependencyObject const&)
    {
    }

    template <>
    void SettingsWindowT<SettingsWindow>::DisconnectUnloadedObject(std::int32_t)
    {
    }
}
