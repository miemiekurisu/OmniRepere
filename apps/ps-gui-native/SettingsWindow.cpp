#include "pch.h"
#include "SettingsWindow.h"
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include "insights/Appearance.h"
#include "insights/AnalysisPrompt.h"
#include "insights/VlmRuntimeSettings.h"
#include "insights/BoundedActionQueue.h"
#include "insights/Hotkey.h"
#include "insights/IndexStats.h"
#include "insights/Preferences.h"
#include "insights/ServiceStatusLine.h"
#include "RootSettingsItem.h"
#include "insights/History.h"
#include "insights/MediaToolsFolder.h"
#include "insights/Onboarding.h"
#include "insights/ModelDownload.h"
#include "insights/ModelLaneSummary.h"
#include "BackgroundService.h"
#include "ipc/CrashGuard.h"
#include "ipc/Diagnostics.h"
#include "ipc/SearchClient.h"
#include "platform/ShellCapabilities.h"
#include "platform/NetworkPath.h"
#include "platform/StartupRegistration.h"
#include "SettingsWindow.g.cpp"
#include <array>
#include <chrono>
#include <fstream>
#include <iterator>
#include <limits>
#include <optional>
#include <shlobj.h>
#include <shobjidl.h>
#include "resource.h"

namespace winrt::OmniRepere::implementation
{
    namespace insights = omni::insights;

    namespace
    {
        // Why this exists rather than a plain TryEnqueue.
        //
        // A DispatcherQueue callback is a noexcept WinRT delegate, and XAML drains its queue from
        // inside its own dispatcher tick (CXcpDispatcher::Tick).  An exception that leaves one is
        // converted to an HRESULT by the projection and fail-fasts as STATUS_STOWED_EXCEPTION on
        // the twinapi_core ForwardLocalError path -- which, unlike a XAML input handler, never
        // reaches App::UnhandledException, so the process dies with nothing recorded.  Every
        // MainWindow callback of this shape already runs inside GuardedBoundary; SettingsWindow
        // was the one exception, and its crash dumps are exactly that signature.
        template <typename Action>
        void EnqueueGuarded(Microsoft::UI::Dispatching::DispatcherQueue const& dispatcher,
            char const* site, Action&& action)
        {
            dispatcher.TryEnqueue([site, action = std::forward<Action>(action)]
            {
                omni::diag::GuardedBoundary(site, action);
            });
        }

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
            // Runtime analysis lanes.  These live in their own action because the five
            // switches are one policy (a partial write would be a lie about the panel),
            // and the worker re-reads IndexStatus after the write to prove it landed.
            SetAnalysisLanes,
            // Prompt-only commit.  The caption box has its own button because a wording
            // change is not a lane change: re-sending the lane widgets would restate
            // values from the panel that the user did not touch.
            SetCaptionPrompt,
            // Service state strip.  ServiceProbe is the 1 Hz poll behind the lamp;
            // ServiceToggle is the single operator control next to it.  Each is its own queue
            // key, so the poll cannot displace a control the user asked for and a control
            // cannot be doubled by a second click.
            ServiceProbe,
            ServiceToggle,
            ServiceRestart,
            // Model tab.  RefreshModelStatus is query-on-click only; SaveVlmSettings commits
            // the five llama-server rows as one policy, because a partially written sizing
            // panel would describe a child the daemon never started.
            RefreshModelStatus,
            SaveVlmSettings,
            // Model download plane.  Start and Cancel are operator actions; Status is the
            // one-second progress query that only runs while the worker reports an active
            // row, so an idle settings page sends nothing to the daemon.
            ModelDownloadStart,
            ModelDownloadCancel,
            ModelDownloadStatus,
            // The welcome card owns one persistent answer ("do not show again").
            // Its worker case writes the daemon-owned setting off the UI thread.
            DismissOnboarding,
        };

        struct PendingAction
        {
            ActionKind kind = ActionKind::None;
            std::uint64_t id = 0;
            std::wstring rootPath;
            std::wstring label;
            std::int64_t rootId = 0;
            // Set only for work the panel scheduled itself (page entry, probe-driven
            // reloads).  The worker still runs it, but must not paint the action line:
            // that line describes the last thing the operator clicked.
            bool quiet = false;
            bool enabled = false;
            std::vector<std::wstring> excludeRules;
            std::wstring hotkey;
            std::wstring terminal;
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
            bool invokeSelectAll = omni::insights::DefaultInvokeSelectAll;
            bool l2 = false;
            bool l2Clip = false;
            // KI-2026-12-09-01: a fresh install runs no heavy analysis.  The shipped
            // defaults in ps-config and ps-engine are off too, so this struct must not
            // reintroduce "on" through a default-initialised action.
            bool videoFrames = false;
            std::uint64_t videoAsrSeconds = 0;
            bool concepts = false;
            // KI-2026-11-14-01: rides on the same panel commit as the lanes.
            bool idleOnly = false;
            // Requirement B: the caption prompt rides on the same click as the lanes, because
            // one click commits the whole visible panel.  An empty value is not a prompt: it
            // is the request to delete the row so the shipped default comes back.
            std::optional<std::wstring> captionPrompt;
            // llama-server sizing rows.  The handler parses and range-checks every box before
            // it reaches this struct, so the worker writes exactly what the panel showed.
            std::optional<std::uint32_t> vlmThreads;
            std::optional<std::uint32_t> vlmCtxTokens;
            std::optional<std::uint32_t> vlmMaxNewTokens;
            std::optional<std::uint32_t> vlmImageSide;
            std::optional<std::wstring> vlmServerPath;
            bool vlmAutoProbe = false;
            // Download request payload.  The caller bounds ids by the artifact catalog before
            // it reaches this struct, and the worker re-validates the source key.
            std::vector<std::wstring> downloadIds;
            std::wstring downloadSourceKind;
            std::wstring downloadMirror;
            bool downloadQuiet = false;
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

        // The startup root race resolves in one reload; a daemon that keeps answering with a
        // different set than the rows it also painted is broken in a way a fourth request will
        // not fix, so the automatic reload spends a small bounded budget and then stops.  A
        // successful RenderRoots refunds the budget.
        constexpr std::uint32_t MaxRootsReloadAttempts = 3;

        // The lamp and the progress line.  One probe per second is plenty for a progress
        // read-out, and because the queue coalesces by kind a daemon that answers slowly can
        // never be backed up by the timer (AGENTS.md 1: bounded queues, bounded retries).
        constexpr int ServiceProbeIntervalMs = 1000;
        // A control operation waits for the service it just changed and then reports what it
        // actually observed.  Both waits are bounded, so a service that never comes up leaves
        // the panel red rather than pinning the settings worker forever.  The pipe's own
        // connect budget is 8 * 8 ms, far below either of these.

        // The three lamp states and the status colour are literal ARGB rather than
        // ThemeResource lookups.  This window owns no resource dictionary, so a missing theme
        // brush would throw on a path that runs once per second, and a mid grey reads cleanly
        // on both the light and the dark appearance.
        // Windows::UI::Color aggregates { A, R, G, B }, so the alpha leads.  The XAML strip
        // starts the dot at mid grey; the first probe replaces it with green or red.
        constexpr Windows::UI::Color LampGreen{ 255, 0x2E, 0x7D, 0x32 };
        constexpr Windows::UI::Color LampRed{ 255, 0xC6, 0x28, 0x28 };
        // One half of the media-tool pair found: video probing may work while
        // keyframe extraction does not (or the reverse).  Amber says "partial",
        // which is neither a healthy green nor a dead red.
        constexpr Windows::UI::Color LampAmber{ 255, 0xF5, 0x9E, 0x0B };
        constexpr Windows::UI::Color StatusNeutral{ 255, 0x8A, 0x93, 0xA3 };
        constexpr Windows::UI::Color StatusFailure{ 255, 0xC4, 0x2B, 0x1C };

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
            AppendDiagnosticsLine(text, L"对象记录: " + std::to_wstring(status.objectDocs));
            AppendDiagnosticsLine(text, L"内容段: " + std::to_wstring(status.contentDocs));
            AppendDiagnosticsLine(text, L"待处理变更: " + std::to_wstring(status.pendingChanges));
            AppendDiagnosticsLine(text, L"深度索引待处理: " + std::to_wstring(status.heavyPending));
            if (status.sampleBackfillKnown && status.sampleBackfillRootsTotal > 0) {
                AppendDiagnosticsLine(text, L"大文件采样回填: "
                    + (status.sampleBackfillPendingRoots == 0
                        ? std::wstring{ L"已完成" }
                        : std::to_wstring(status.sampleBackfillPendingRoots) + L"/"
                            + std::to_wstring(status.sampleBackfillRootsTotal)
                            + L" 个目录待回填"));
            }
            // KI-DOC-OBS-1: a v27 daemon reports durable parse failures.  A
            // v26 daemon has no answer, and printing "0" for it would be a
            // false all-clear, so the line appears only when known.
            if (status.parseFailureKnown) {
                std::wstring parseLine = L"文档解析失败（可按文件名检索，无正文）: "
                    + std::to_wstring(status.parseFailures);
                if (status.parseFailuresSaturated) {
                    parseLine += L"+（计数饱和）";
                }
                AppendDiagnosticsLine(text, parseLine);
                AppendDiagnosticsLine(text, L"本次进程抽取错误累计: "
                    + std::to_wstring(status.extractErrorsSession));
            }
            AppendDiagnosticsLine(text, L"排除目录: "
                + std::to_wstring(static_cast<unsigned long long>(status.excludeDirs.size())) + L" 项");
            AppendDiagnosticsLine(text, L"扫描位置: "
                + std::to_wstring(static_cast<unsigned long long>(status.roots.size())) + L" 个");
            std::vector<std::wstring> diagnosticRootPaths;
            std::vector<std::uint64_t> diagnosticExcluded;
            diagnosticRootPaths.reserve(status.roots.size());
            diagnosticExcluded.reserve(status.roots.size());
            for (omni::ipc::IndexRootStatus const& root : status.roots) {
                diagnosticRootPaths.push_back(root.path);
                diagnosticExcluded.push_back(root.excludedFiles);
            }
            AppendDiagnosticsLine(text, L"排除规则跳过: "
                + std::to_wstring(insights::SumUniqueRootCounts(
                    diagnosticRootPaths, diagnosticExcluded)) + L" 项");
            const std::size_t shownRoots = status.roots.size() < MaxDiagnosticsRootLines
                ? status.roots.size() : MaxDiagnosticsRootLines;
            for (std::size_t index = 0; index < shownRoots; ++index) {
                omni::ipc::IndexRootStatus const& root = status.roots[index];
                std::wstring line = L"  "
                    + omni::platform::network::DisplayPathForUnc(root.path);
                line += root.enabled ? L" | 启用" : L" | 已暂停";
                line += L" | 文件 " + std::to_wstring(root.indexedFiles);
                line += root.needsReconcile ? L" | 待整理" : L"";
                line += root.watcherAlive ? L" | 监听中" : L" | 监听未运行";
                line += root.offline ? L" | 离线" : L"";
                line += L" | 无权限跳过 " + std::to_wstring(root.permissionDeniedSkipped);
                line += L" | 排除规则跳过 " + std::to_wstring(root.excludedFiles);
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
                std::size_t readyLanes = 0;
                std::size_t disabledLanes = 0;
                for (omni::ipc::ModelLane const& lane : lanes) {
                    if (lane.ready) {
                        ++readyLanes;
                    }
                    else if (!lane.enabled) {
                        ++disabledLanes;
                    }
                }
                std::wstring summary = L"  就绪 " + std::to_wstring(readyLanes)
                    + L"/" + std::to_wstring(lanes.size());
                if (disabledLanes != 0) {
                    summary += L"，未启用 " + std::to_wstring(disabledLanes);
                }
                AppendDiagnosticsLine(text, summary);
                for (omni::ipc::ModelLane const& lane : lanes) {
                    std::wstring state = lane.ready ? L"就绪"
                        : (lane.enabled ? L"未就绪" : L"未启用");
                    AppendDiagnosticsLine(text, L"  " + lane.name
                        + L" | " + state + L" | " + lane.detail);
                }
            }

            AppendDiagnosticsLine(text, L"== 外部依赖 ==");
            if (!status.mediaToolsKnown) {
                AppendDiagnosticsLine(text, L"  后台未报告 FFmpeg/FFprobe 状态"
                    L"（服务未连接或版本过旧）。");
            }
            else {
                AppendDiagnosticsLine(text, L"  ffmpeg: " + (status.ffmpegAvailable
                    ? (status.ffmpegPath && !status.ffmpegPath->empty() ? *status.ffmpegPath
                        : std::wstring{ L"已找到" })
                    : std::wstring{ L"未找到" }));
                AppendDiagnosticsLine(text, L"  ffprobe: " + (status.ffprobeAvailable
                    ? (status.ffprobePath && !status.ffprobePath->empty() ? *status.ffprobePath
                        : std::wstring{ L"已找到" })
                    : std::wstring{ L"未找到" }));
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

        //  Exclusion rules are stored against the spelling of the root that covers them: a root
        //  added as Z:\ matches Z:\... rules, a root added as \\server\share matches UNC rules.
        //  The box always shows a drive letter, so the worker rewrites each rule into the form
        //  whose root actually covers it before handing it to the daemon.
        wchar_t UpperAscii(wchar_t character)
        {
            return character >= L'a' && character <= L'z'
                ? static_cast<wchar_t>(character - L'a' + L'A') : character;
        }

        std::wstring StorageCompareKey(std::wstring_view path)
        {
            std::size_t begin = 0;
            if (path.size() >= 8 && UpperAscii(path[0]) == L'\\' && path[1] == L'\\'
                && path[2] == L'?' && path[3] == L'\\'
                && UpperAscii(path[4]) == L'U' && UpperAscii(path[5]) == L'N'
                && UpperAscii(path[6]) == L'C' && path[7] == L'\\') {
                begin = 8;
            }
            std::wstring key;
            key.reserve(path.size() - begin);
            for (std::size_t index = begin; index < path.size(); ++index) {
                const wchar_t character = path[index] == L'/' ? L'\\' : path[index];
                key.push_back(UpperAscii(character));
            }
            //  "Z:\" has to read as "Z:" so a rule below the root keeps its component boundary.
            while (key.size() > 1 && key.back() == L'\\') {
                key.pop_back();
            }
            return key;
        }

        bool IsWithinRoot(std::wstring_view candidate, std::wstring_view root)
        {
            const std::wstring key = StorageCompareKey(candidate);
            const std::wstring base = StorageCompareKey(root);
            if (base.empty() || base.size() > key.size()) {
                return false;
            }
            if (key.compare(0, base.size(), base) != 0) {
                return false;
            }
            return key.size() == base.size() || key[base.size()] == L'\\';
        }

        bool LooksUnc(std::wstring_view path)
        {
            return path.size() >= 2 && (path[0] == L'\\' || path[0] == L'/')
                && (path[1] == L'\\' || path[1] == L'/');
        }

        std::wstring ExcludeStorageForm(std::wstring const& rule,
            std::vector<omni::ipc::RootInfo> const& roots)
        {
            const std::wstring driveForm = omni::platform::network::DisplayPathForUnc(rule);
            const std::wstring uncForm = omni::platform::network::StoragePathForMappedDrive(rule);
            bool driveCovered = false;
            bool uncCovered = false;
            for (omni::ipc::RootInfo const& root : roots) {
                if (root.path.empty()) {
                    continue;
                }
                driveCovered = driveCovered || IsWithinRoot(driveForm, root.path);
                uncCovered = uncCovered || IsWithinRoot(uncForm, root.path);
            }
            if (driveCovered && !uncCovered) {
                return driveForm;
            }
            if (uncCovered && !driveCovered) {
                return uncForm;
            }
            if (driveCovered && uncCovered) {
                //  Both spellings have a root; keep the one the user typed so saving the box
                //  without changes does not silently flip the rule's spelling.
                return LooksUnc(rule) ? uncForm : driveForm;
            }
            return rule;
        }

        std::wstring DeriveLabel(std::wstring const& root)
        {
            std::wstring trimmed = omni::platform::network::DisplayPathForUnc(root);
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

        Microsoft::UI::Xaml::Media::SolidColorBrush LampBrush(Windows::UI::Color const& colour)
        {
            Microsoft::UI::Xaml::Media::SolidColorBrush brush;
            brush.Color(colour);
            return brush;
        }

        // The IPC layer reports in UTF-8 and the strip is wide.  Input is capped before it
        // reaches the converter, and text that is not valid UTF-8 degrades to an empty string
        // instead of throwing on a path that runs once per second (AGENTS.md 30).
        std::wstring ReportToWide(std::string const& text)
        {
            const std::string trimmed = text.substr(0, 512);
            if (trimmed.empty()) {
                return L"";
            }
            const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, trimmed.data(),
                static_cast<int>(trimmed.size()), nullptr, 0);
            if (length <= 0) {
                return L"";
            }
            std::wstring wide(static_cast<std::size_t>(length), L'\0');
            if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, trimmed.data(),
                static_cast<int>(trimmed.size()), wide.data(), length) <= 0) {
                return L"";
            }
            return wide;
        }

        // One observation of the background stack, taken on the worker thread.
        //
        // Ping is answered by the query plane itself (apps/ps-queryd/src/main.rs answers
        // Request::Ping locally), so it proves the endpoint this GUI actually talks to.
        // IndexStatus is forwarded to the ingest plane, so it proves the indexer.  The strip
        // promises "索引服务已连接", so green requires both: a query plane that answers while
        // the indexer is gone would otherwise show a progress line frozen at an old number.
        void ProbeService(omni::ipc::SearchClient& client, ServiceSnapshot& snapshot)
        {
            snapshot = ServiceSnapshot{};
            std::wstring version;
            try {
                version = client.Ping();
            }
            catch (std::exception const& error) {
                std::wstring const reason = ReportToWide(error.what());
                snapshot.detail = reason.empty()
                    ? L"索引服务未连接。"
                    : L"索引服务未连接：" + reason;
                return;
            }
            catch (...) {
                snapshot.detail = L"索引服务未连接。";
                return;
            }
            try {
                omni::ipc::IndexStatus const index = client.GetIndexStatus();
                snapshot.connected = true;
                snapshot.counts = true;
                std::vector<std::wstring> rootPaths;
                std::vector<std::uint64_t> rootIndexed;
                std::vector<std::uint64_t> rootExpected;
                std::vector<std::uint64_t> rootSkipped;
                std::vector<bool> rootEnabled;
                bool censusPending = false;
                bool censusSettled = true;
                rootPaths.reserve(index.roots.size());
                rootIndexed.reserve(index.roots.size());
                rootExpected.reserve(index.roots.size());
                rootSkipped.reserve(index.roots.size());
                rootEnabled.reserve(index.roots.size());
                for (omni::ipc::IndexRootStatus const& root : index.roots) {
                    rootPaths.push_back(root.path);
                    rootIndexed.push_back(root.indexedFiles);
                    rootExpected.push_back(root.expectedFiles);
                    rootSkipped.push_back(root.skippedFiles);
                    rootEnabled.push_back(root.enabled);
                    // A paused root owns no census obligation: it is deliberately
                    // not walking, and blocking the whole line on it would report
                    // "still scanning" forever.  An enabled root that wants a
                    // reconcile has not published a settled denominator yet.
                    censusPending = censusPending || (root.enabled && root.needsReconcile);
                    // A root whose census never landed reports `expectedFiles == 0`
                    // for this whole frame, so the sum below would cover only the
                    // roots that did publish one.  An unregistered root is also the
                    // only zero-census case that has no watcher yet; a registered
                    // empty directory still runs one, and an offline root must not
                    // hold the whole line in "still scanning".
                    if (root.enabled && !root.offline
                        && root.expectedFiles == 0 && !root.watcherAlive) {
                        censusSettled = false;
                    }
                }
                // A scan root nested under a root that appears earlier on the wire is walked
                // twice by the backend, so summing the raw per-root counters reports more files
                // than the disk holds.  Aggregate the deduplicated set instead: "all folders"
                // must count each file once.  Every counter is deduplicated on the same
                // covered-root rule, and a lying peer saturates rather than wrapping.
                snapshot.indexedFiles = insights::SumUniqueRootCounts(rootPaths, rootIndexed);
                snapshot.expectedFiles = insights::SumUniqueRootCounts(rootPaths, rootExpected);
                snapshot.skippedFiles = insights::SumUniqueRootCounts(rootPaths, rootSkipped);
                snapshot.rootSignature = insights::RootSetSignature(rootPaths, rootEnabled);
                snapshot.censusPending = censusPending;
                // A v25 daemon answers this explicitly. Its bit also covers the
                // startup window where a root is registered and its watcher is
                // already alive but the first complete census has not landed, a
                // case the watcher heuristic below cannot distinguish from a
                // settled empty root. Older daemons keep the heuristic.
                snapshot.censusSettled = index.censusSettledKnown
                    ? index.censusSettled : censusSettled;
                snapshot.pendingChanges = index.pendingChanges;
                snapshot.heavyPending = index.heavyPending;
                snapshot.heavyDone = index.heavyDone;
                snapshot.heavyInFlight = index.heavyInFlight;
                snapshot.heavyPendingSaturated = index.heavyPendingSaturated;
                snapshot.heavyDoneSaturated = index.heavyDoneSaturated;
                snapshot.heavyEnabled = index.heavyEnabled;
                snapshot.paused = index.paused;
                snapshot.idleOnly = index.idleOnly;
                snapshot.idleWait = index.idleWait;
                snapshot.cpuBusyPercent = index.cpuBusyPercent;
                snapshot.idleProbeIntervalSecs = index.idleProbeIntervalSecs;
                snapshot.sampleBackfillKnown = index.sampleBackfillKnown;
                snapshot.sampleBackfillPendingRoots = index.sampleBackfillPendingRoots;
                snapshot.sampleBackfillRootsTotal = index.sampleBackfillRootsTotal;
                snapshot.mediaToolsKnown = index.mediaToolsKnown;
                snapshot.ffmpegAvailable = index.ffmpegAvailable;
                snapshot.ffprobeAvailable = index.ffprobeAvailable;
                snapshot.ffmpegPath = index.ffmpegPath.value_or(std::wstring{});
                snapshot.ffprobePath = index.ffprobePath.value_or(std::wstring{});
                snapshot.detail = L"索引服务已连接 · 服务版本 " + version;
            }
            catch (std::exception const& error) {
                std::wstring const reason = ReportToWide(error.what());
                snapshot.detail = L"查询服务在线（" + version + L"），索引服务未响应"
                    + (reason.empty() ? L"。" : L"：" + reason);
            }
            catch (...) {
                snapshot.detail = L"查询服务在线（" + version + L"），索引服务未响应。";
            }
        }

        // Re-observes the strip inside a render that already changed the scan-root set.
        // The 1 Hz poll would eventually repaint, but until it does the lamp and the census
        // describe the previous root set, which is exactly the "new folder changed nothing"
        // report.  A failed probe is not a failed mutation: it only paints the lamp red and
        // leaves the action line for the mutation's own status text.
        // The media card promises one concrete drop target: <exe_dir>\tpa.  Creating
        // it belongs to the Settings page, never to discovery: the daemon's status
        // probe stays read-only, so a 1 Hz poll cannot write into the install tree.
        // An existing directory is left exactly as it is; only a genuinely missing
        // one is created.  Callers surface `failure` in their own action line, so a
        // read-only install reports the real reason instead of silently doing nothing.
        std::optional<std::filesystem::path> EnsureMediaToolsFolder(std::wstring& failure)
        {
            return insights::EnsureMediaToolsFolderAt(
                std::filesystem::path{ omni::gui::ExecutableDirectory() }, failure);
        }

        void RefreshServiceSnapshot(omni::ipc::SearchClient& client,
            std::optional<ServiceSnapshot>& probe)
        {
            ServiceSnapshot snapshot;
            ProbeService(client, snapshot);
            probe = std::move(snapshot);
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
        // Drives the service lamp / progress line.  It is a DispatcherQueueTimer rather than
        // a thread of its own so the poll is posted to the UI thread the moment the window is
        // gone, and it is nulled with the window because a live timer roots its queue.
        Microsoft::UI::Dispatching::DispatcherQueueTimer probeTimer{ nullptr };
        winrt::Windows::Foundation::Collections::IObservableVector<winrt::OmniRepere::RootSettingsItem> rootItems{ nullptr };
        std::wstring capturedHotkey;
        // True only while the UI thread applies a load render, so the index-mode combo and
        // the include-hidden toggle can tell a programmatic assignment from a user edit.
        bool renderingPreferences = false;
        // The strip exposes one button whose meaning is derived from the last observation:
        // green means "close", red means "start".  The two fields below keep that button
        // disabled and labelled for the duration of the worker action without waiting for
        // the next 1 Hz probe to arrive.
        bool serviceBusy = false;
        bool lastServiceConnected = false;
        // Set when the person clicks "稍后" or "不再显示" in this window.  The
        // daemon setting is the durable answer; this bit only keeps the card
        // from reappearing on the next probe-driven root reload before the
        // window is closed.
        bool onboardingSessionHidden = false;
        // The global-pause button's label and its action are two views of one fact.  Keep the
        // fact here, written by the same render that paints the label, so a click never has to
        // parse the label back into a verb.
        bool globalIndexPaused = false;
        // The root-set signature the visible rows were painted from.  Written by RenderRoots
        // on the UI thread, read by RenderServiceState on the same thread; a probe that sees a
        // different signature asks for one reload instead of leaving the list stale.
        std::wstring lastRootSignature;
        // Retry guard for that reload, so a daemon that keeps refusing the Load cannot turn
        // the one-second probe into a one-second request storm.
        std::chrono::steady_clock::time_point lastRootsReload{};
        // Remaining automatic reloads before the probe stops asking.  Refunded by the next
        // successful RenderRoots, which is also the only event that can make the signatures
        // agree again.
        std::uint32_t rootsReloadAttempts = 0;
        std::wstring serviceBusyText;

        // Model download plane.  The worker writes these under mutex and the UI thread reads
        // downloadActive under the same mutex, so the 1 Hz probe cannot race the worker.
        std::vector<omni::ipc::ModelDownloadRow> downloadRows;
        std::vector<std::wstring> downloadRequestedIds;
        std::wstring downloadSourceKind{ L"modelscope" };
        std::wstring downloadMirror;
        std::wstring downloadFailure;
        bool downloadActive = false;
        // KI-2026-12-09-01: installing files is not the same as opening a
        // lane.  The downloader only writes bytes; every model lane is opened
        // when the daemon process starts.  The worker flips this flag when a
        // batch begins and clears it on the settle that performs the one
        // automatic restart, so a finished download never needs a manual
        // "重启服务" click to make the status lamps turn green.
        bool downloadBatchActive = false;
        // Last good lane answer (UI thread).  Dependency prompts and the pack
        // headers read it to say whether a feature is currently switched off.
        std::vector<omni::ipc::ModelLane> modelLanes;
        // Last painted rows in the panel's own type (UI thread), so prompts can
        // decide which pack members are missing without another round-trip.
        std::vector<insights::ModelDownloadRow> downloadView;
        // One model dialog at a time: a second ShowAsync while another is up
        // throws, and the person would be answering a dialog they cannot see.
        bool modelDialogInFlight = false;
        Microsoft::UI::Xaml::Controls::ContentDialog modelDialog{ nullptr };

        // Last lane policy the daemon confirmed (UI thread).  The save handler
        // compares a draft against it to detect the "off -> on" transition that
        // needs FFmpeg; every successful load or save repaints these.
        bool savedVideoFrames = false;
        std::uint64_t savedVideoAsrSeconds = 0;
        // Media-tool availability from the latest probe (UI thread), so the
        // save handler never blocks on a second round-trip while the user is
        // waiting for the click to land.  Unknown means "do not prompt".
        bool mediaToolsKnown = false;
        bool ffmpegAvailable = false;
        bool ffprobeAvailable = false;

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
    // stamps a monotonic action id on the queued action, replaces a repeated kind in
    // place, and rejects with a visible error when the queue is full.
    struct SettingsSubmitHelper
    {
        // quietReject is for requests the user did not initiate (the probe-driven root
        // reload).  It suppresses only the queue-full sentence; the action line belongs to
        // whatever the user last clicked, and a background refresh must not overwrite it.
        static bool Submit(SettingsWindow& window, PendingAction action, wchar_t const* busyStatus,
            bool quietReject = false)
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
                if (!quietReject) {
                    window.RenderStatus(L"设置操作队列已满，本次操作已拒绝。", true);
                }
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
        if (StatusBar() == nullptr) {
            // No hand-counted length: the array deduces its own bound, so adding a control to
            // the Model tab cannot desynchronise a constant from the rows below it.
            constexpr const wchar_t* controlNames[]{
                L"StatusBar", L"ServiceDot", L"StatusText", L"IndexProgressText",
                L"LightProgressBar", L"HeavyLanePanel", L"HeavyProgressText",
                L"HeavyProgressBar",
                L"ServiceControlButton", L"ServiceRestartButton",
                L"NewRootBox", L"AddRootButton", L"RefreshButton",
                L"RootList", L"ToggleRootButton", L"RemoveRootButton", L"ReconcileRootButton",
                L"RescanRootButton", L"ExcludeBox", L"SaveExcludesButton", L"BrowseExcludeButton",
                L"HotkeyBox", L"SaveHotkeyButton", L"ResetHotkeyButton", L"TerminalCombo",
                L"StartWithWindowsToggle", L"StartupRegistrationStatusText",
                L"FuzzySearchToggle", L"SemanticSearchToggle",
                L"IndexModeCombo", L"IncludeHiddenToggle", L"BrowseRootButton",
                L"ThemeCombo", L"DensityCombo",
                L"GlobalIndexButton", L"SavePreferencesButton", L"ReducedMotionToggle",
                L"HistoryToggle", L"HistoryRetentionCombo", L"ClearHistoryButton",
                L"ClearPreviewCacheButton", L"DiagnosticsButton", L"DiagnosticsExpander",
                L"DiagnosticsBox",
                L"ExportDiagnosticsButton", L"RebuildIndexButton",
                L"AnalysisMasterToggle", L"AnalysisIdleOnlyToggle", L"AnalysisLlmToggle",
                L"AnalysisClipToggle",
                L"AnalysisVideoFramesToggle", L"AnalysisAsrBox", L"AnalysisConceptsToggle",
                L"AnalysisCaptionPromptBox",
                L"SaveAnalysisLanesButton",
                L"SaveAnalysisPromptButton",
                L"OnboardingCard", L"OnboardingAddFolderButton", L"OnboardingLaterButton",
                L"OnboardingDismissButton",
                L"MediaToolsDot", L"MediaToolsStatusText", L"MediaToolsDownloadButton",
                L"MediaToolsOpenFolderButton", L"MediaToolsRecheckButton",
                L"PreviewDefaultToggle", L"PreviewRememberToggle", L"PreviewHoverDelayCombo",
                L"BlurHideToggle", L"InvokeSelectAllToggle", L"HotkeySummaryText",
                L"VlmThreadsBox", L"VlmCtxTokensBox", L"VlmMaxNewTokensBox",
                L"VlmImageSideBox", L"VlmServerPathBox",
                L"SaveVlmSettingsButton", L"ModelLinksPanel",
                L"SettingsPivot",
                L"RefreshModelStatusButton", L"ModelStatusSummaryText", L"ModelStatusPanel",
                L"ModelDownloadSourceCombo", L"ModelDownloadMirrorBox",
                L"ModelDownloadMirrorHintText", L"ModelDownloadOverallProgressBar",
                L"ModelDownloadAllButton", L"ModelDownloadRefreshButton",
                L"ModelDownloadSummaryText", L"ModelPackPanel", L"ModelDownloadPanel"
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
        // The download rows are created once, from the same catalog the page documents, so a
        // model added to the shipped configuration cannot leave the surface silently stale.
        BuildModelLinks();
        // The source combo is populated here rather than in XAML so the labels live beside the
        // catalog.  The mirror box starts empty: empty means "use the built-in mirror", and the
        // placeholder names that address instead of putting it in the user's mouth.
        ModelDownloadSourceCombo().Items().Append(winrt::box_value(
            insights::DownloadSourceLabel(insights::DownloadSource::ModelScope)));
        ModelDownloadSourceCombo().Items().Append(winrt::box_value(
            insights::DownloadSourceLabel(insights::DownloadSource::HuggingFace)));
        ModelDownloadSourceCombo().SelectedIndex(0);
        RefreshMirrorBoxAvailability();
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
        // One probe per second, one slot deep: BoundedActionQueue replaces a pending probe in
        // place, so a daemon that needs four seconds to answer backs up at most one probe
        // rather than four, and the lamp cannot drift arbitrarily far behind the truth.
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        implementation->probeTimer = implementation->dispatcher.CreateTimer();
        if (implementation->probeTimer) {
            implementation->probeTimer.Interval(std::chrono::milliseconds(ServiceProbeIntervalMs));
            implementation->probeTimer.Tick(
                [weak](Microsoft::UI::Dispatching::DispatcherQueueTimer const&,
                    winrt::Windows::Foundation::IInspectable const&) {
                    // Same boundary as EnqueueGuarded: a tick is a noexcept delegate, so without
                    // this a throwing probe turns the Settings lamp into a dead launcher.
                    omni::diag::GuardedBoundary("timer.settingsProbe", [&weak]
                    {
                        if (auto window = weak.get()) {
                            window->SubmitServiceProbe();
                            bool downloadActive = false;
                            if (window->implementation) {
                                std::lock_guard lock{ window->implementation->mutex };
                                downloadActive = window->implementation->downloadActive;
                            }
                            // Progress is read only while a job is active: the poll keeps the
                            // page truthful during a download and stays silent afterwards.
                            if (downloadActive) {
                                window->SubmitModelDownloadStatus(true);
                            }
                        }
                    });
                });
            implementation->probeTimer.Start();
        }
        // Stopping the timer with the window is not decoration: a running DispatcherQueueTimer
        // roots its queue, and a tick that lands after the window is gone is work aimed at a
        // control tree that no longer exists.
        Closed([weak](winrt::Windows::Foundation::IInspectable const&,
            winrt::Windows::Foundation::IInspectable const&) {
            if (auto window = weak.get()) {
                if (window->implementation && window->implementation->probeTimer) {
                    window->implementation->probeTimer.Stop();
                }
            }
        });
        // Paint the lamp now instead of leaving it grey for the first second.
        SubmitServiceProbe();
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
                // Every control is only re-rendered when this action actually learned something
                // about it.  A plain default-initialized local used to be rendered back into the
                // panel as well, which silently wiped the scan-root list, the hotkey chord and the
                // exclude rules, and - because the history default is "on, 90 days" - reported a
                // privacy setting the user never touched.
                std::optional<std::vector<omni::ipc::RootInfo>> roots;
                std::optional<std::vector<std::wstring>> excludes;
                std::optional<std::wstring> hotkey;
                std::optional<std::wstring> terminal;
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
                std::optional<bool> l2;
                std::optional<bool> l2Clip;
                std::optional<bool> videoFrames;
                std::optional<std::uint64_t> videoAsrSeconds;
                std::optional<bool> concepts;
                std::optional<bool> idleOnly;
                std::optional<std::wstring> captionPrompt;
                std::optional<std::wstring> diagnostics;
                // Only set by actions that can change what the first-run card should
                // say: Load, AddRoot and RemoveRoot.  Other actions must not repaint it
                // from an empty local.
                std::optional<std::wstring> onboardingState;
                // Model tab.  Sizing rows are optional so a load that failed halfway cannot
                // paint defaults over values the user already had; model status is separate
                // because it is only ever learned from an explicit refresh.
                std::optional<std::uint32_t> vlmThreads;
                std::optional<std::uint32_t> vlmCtxTokens;
                std::optional<std::uint32_t> vlmMaxNewTokens;
                std::optional<std::uint32_t> vlmImageSide;
                std::optional<std::wstring> vlmServerPath;
                std::optional<std::vector<omni::ipc::ModelLane>> modelLanes;
                std::wstring modelStatusFailure;
                // Download plane.  Rows are optional so a status answer that arrived while a
                // start was in flight cannot paint an older snapshot over the newer one.
                std::optional<std::vector<omni::ipc::ModelDownloadRow>> downloadRows;
                std::optional<std::wstring> downloadSourceKind;
                std::optional<std::wstring> downloadMirror;
                std::wstring downloadFailure;
                // The service strip travels as one snapshot so the lamp, the progress line and
                // the three buttons cannot be rendered from three observations taken at three
                // different times.
                std::optional<ServiceSnapshot> probe;
                bool serviceProbe = false;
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
                        onboardingState = client.GetSetting(insights::OnboardingSettingKey);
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
                            client.GetSetting(InvokeSelectAllSetting),
                            insights::DefaultInvokeSelectAll);
                        l2 = indexStatus.l2;
                        l2Clip = indexStatus.l2Clip;
                        videoFrames = indexStatus.videoFrames;
                        videoAsrSeconds = indexStatus.videoAsrSeconds;
                        concepts = indexStatus.concepts;
                        idleOnly = indexStatus.idleOnly;
                        {
                            // An absent row means the shipped default is the policy in force,
                            // so the box shows that default rather than an empty editor that
                            // would read as "no prompt".
                            const std::wstring storedPrompt =
                                client.GetSetting(insights::CaptionPromptSetting);
                            captionPrompt = storedPrompt.empty()
                                ? std::wstring{ insights::DefaultCaptionPrompt }
                                : storedPrompt;
                        }
                        {
                            // llama-server sizing.  An absent or unreadable row shows the
                            // shipped default rather than an empty box, because an empty box
                            // would read as "no value" while the daemon is running with one.
                            auto const readSizing = [&client](wchar_t const* key,
                                std::uint32_t fallback, std::uint32_t minimum,
                                std::uint32_t maximum) -> std::uint32_t
                            {
                                return insights::ParseVlmInteger(client.GetSetting(key),
                                    minimum, maximum).value_or(fallback);
                            };
                            vlmThreads = readSizing(insights::VlmThreadsSetting,
                                insights::DefaultVlmThreads, insights::MinVlmThreads,
                                insights::MaxVlmThreads);
                            vlmCtxTokens = readSizing(insights::VlmCtxTokensSetting,
                                insights::DefaultVlmCtxTokens, insights::MinVlmCtxTokens,
                                insights::MaxVlmCtxTokens);
                            vlmMaxNewTokens = readSizing(insights::VlmMaxNewTokensSetting,
                                insights::DefaultVlmMaxNewTokens, insights::MinVlmMaxNewTokens,
                                insights::MaxVlmMaxNewTokens);
                            vlmImageSide = readSizing(insights::VlmImageSideSetting,
                                insights::DefaultVlmImageSide, insights::MinVlmImageSide,
                                insights::MaxVlmImageSide);
                            // The path row keeps the empty string: blank is the documented
                            // auto-probe state, not a missing value.
                            vlmServerPath = client.GetSetting(insights::VlmServerPathSetting);
                        }
                        // Loading is not an action the user took.  The progress line above
                        // already reports service health and index counts; leaving the
                        // action line blank until the first click avoids a permanent
                        // "settings synced" banner that says nothing about the index.
                        RefreshServiceSnapshot(client, probe);
                        status.clear();
                        {
                            // Download preferences are GUI-owned, so a daemon that cannot
                            // answer still leaves the panel showing the last local choice.
                            std::wstring storedSource =
                                client.GetSetting(insights::ModelDownloadSourceSetting);
                            if (storedSource.empty()) {
                                storedSource = L"modelscope";
                            }
                            downloadSourceKind = std::move(storedSource);
                            // Empty stays empty.  The box spells the built-in mirror out
                            // through its placeholder, so nothing gets persisted that the
                            // user never typed.
                            downloadMirror = client.GetSetting(insights::ModelDownloadMirrorSetting);
                            std::wstring failure;
                            std::vector<omni::ipc::ModelDownloadRow> rows =
                                client.QueryModelDownloadStatus(failure);
                            downloadFailure = failure;
                            if (failure.empty()) {
                                downloadRows = std::move(rows);
                            }
                        }
                        break;
                    }
                    case ActionKind::AddRoot:
                        status = client.AddRoot(action.rootPath, action.label);
                        roots = client.ListRoots();
                        if (roots && !roots->empty()) {
                            // Adding the first root completes the one action the card teaches.
                            // Persisting this is best effort: the addition already succeeded,
                            // so a failed preference write must not be reported as a failed add.
                            onboardingState = insights::OnboardingDoneValue;
                            try {
                                (void)client.PutSetting(insights::OnboardingSettingKey,
                                    insights::OnboardingDoneValue);
                            }
                            catch (...) {
                            }
                        }
                        else {
                            onboardingState = client.GetSetting(insights::OnboardingSettingKey);
                        }
                        excludes = client.GetExcludeDirs();
                        RefreshServiceSnapshot(client, probe);
                        break;
                    case ActionKind::RemoveRoot:
                        status = client.RemoveRoot(action.rootId);
                        roots = client.ListRoots();
                        onboardingState = client.GetSetting(insights::OnboardingSettingKey);
                        excludes = client.GetExcludeDirs();
                        RefreshServiceSnapshot(client, probe);
                        break;
                    case ActionKind::ToggleRoot:
                        status = client.SetRoot(action.rootId, action.enabled);
                        roots = client.ListRoots();
                        excludes = client.GetExcludeDirs();
                        RefreshServiceSnapshot(client, probe);
                        break;
                    case ActionKind::ExcludeRules:
                    {
                        //  The editor shows drive letters, but a rule only matches when it is
                        //  spelled like the root that covers it.  Fold each line into the
                        //  covering root's storage form here, on the worker, so the click never
                        //  waits on a drive enumeration.
                        std::vector<std::wstring> folded;
                        folded.reserve(action.excludeRules.size());
                        const std::vector<omni::ipc::RootInfo> rootList = client.ListRoots();
                        for (std::wstring const& rule : action.excludeRules) {
                            folded.push_back(ExcludeStorageForm(rule, rootList));
                        }
                        status = client.SetExcludeDirs(folded);
                        // The box is re-rendered afterwards, so it has to show what the daemon
                        // actually kept rather than what the worker hoped to have written.
                        excludes = client.GetExcludeDirs();
                        break;
                    }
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
                        reducedMotion = insights::ReducedMotionFromPreference(
                            client.GetSetting(L"gui.reduced_motion"));
                        break;
                    }
                    case ActionKind::SavePreferences:
                    {
                        client.PutSetting(L"gui.terminal", action.terminal);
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
                            client.GetSetting(InvokeSelectAllSetting),
                            insights::DefaultInvokeSelectAll);
                        // A stored delay of 800 ms reads back as 800 while the picker said 1000, so
                        // the delay is compared against what the picker asked for, not the raw echo.
                        const bool preferencesMatch = *terminal == action.terminal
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
                        //  Appearance is daemon-owned like every other preference, so the answer is
                        //  the row that was read back, not the index the combo happened to show.
                        //  A refused write must paint the stored value and say so.
                        themeIndex = insights::ThemeIndexOf(insights::ThemeFromSetting(
                            client.GetSetting(L"gui.theme")));
                        densityIndex = insights::DensityIndexOf(insights::DensityFromSetting(
                            client.GetSetting(L"gui.density")));
                        raisePreferencesChanged = true;
                        if (*themeIndex != action.themeIndex
                            || *densityIndex != action.densityIndex) {
                            isError = true;
                            status = L"后台没有完全接受外观设置，已回读当前设置。";
                        }
                        else {
                            status = L"外观已保存";
                        }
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
                    {
                        status = client.ReconcileRoot(action.rootId);
                        RefreshServiceSnapshot(client, probe);
                        break;
                    }
                    case ActionKind::RescanRoot:
                    {
                        status = client.RescanRoot(action.rootId);
                        RefreshServiceSnapshot(client, probe);
                        break;
                    }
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
                    case ActionKind::SetAnalysisLanes:
                    {
                        // Requirement B: the caption prompt is part of the same panel commit,
                        // so it is written before the read-back that proves the click landed.
                        // An empty draft is sent as DeleteSetting: the daemon refuses a blank
                        // value, and deleting the row is what restores the shipped default.
                        if (action.captionPrompt.has_value()) {
                            if (action.captionPrompt->empty()) {
                                // No row is the default, and deleting an absent row is a
                                // protocol error, so only a real row is deleted.
                                if (insights::CaptionPromptNeedsDelete(
                                        client.GetSetting(insights::CaptionPromptSetting))) {
                                    client.DeleteSetting(insights::CaptionPromptSetting);
                                }
                            }
                            else {
                                client.PutSetting(insights::CaptionPromptSetting,
                                    *action.captionPrompt);
                            }
                        }
                        // The ack text is not the authority.  Read the policy back and
                        // compare every lane, so a daemon that ignored or clamped a field
                        // turns into a visible failure instead of a satisfied checkmark.
                        client.SetAnalysisLanes(action.l2, action.l2Clip, action.videoFrames,
                            action.videoAsrSeconds, action.concepts);
                        // The ack is not the authority for the idle policy either: write it,
                        // then verify the stored bit with the same read-back below.
                        client.SetIdlePolicy(action.idleOnly, 300);
                        omni::ipc::IndexStatus const stored = client.GetIndexStatus();
                        l2 = stored.l2;
                        l2Clip = stored.l2Clip;
                        videoFrames = stored.videoFrames;
                        videoAsrSeconds = stored.videoAsrSeconds;
                        concepts = stored.concepts;
                        idleOnly = stored.idleOnly;
                        bool accepted = stored.l2 == action.l2
                            && stored.l2Clip == action.l2Clip
                            && stored.videoFrames == action.videoFrames
                            && stored.videoAsrSeconds == action.videoAsrSeconds
                            && stored.concepts == action.concepts
                            && stored.idleOnly == action.idleOnly;
                        if (action.captionPrompt.has_value()) {
                            // The daemon trims what it stores and the panel trimmed the draft
                            // before sending, so comparing the strings is exact.  An empty
                            // read-back is "no row", which is the default, and that is what
                            // the box keeps showing.
                            const std::wstring storedPrompt =
                                client.GetSetting(insights::CaptionPromptSetting);
                            accepted = accepted && storedPrompt == *action.captionPrompt;
                            captionPrompt = storedPrompt.empty()
                                ? std::wstring{ insights::DefaultCaptionPrompt }
                                : storedPrompt;
                        }
                        if (accepted) {
                            status = L"高级分析设置已保存；空闲索引策略已保存；只影响之后索引的文件，已有文件请重新扫描。";
                        }
                        else {
                            isError = true;
                            status = L"后台没有接受高级分析或空闲索引设置，已回读当前状态。";
                        }
                        break;
                    }
                    case ActionKind::SetCaptionPrompt:
                    {
                        // Prompt only: no lane is written, so a wording edit cannot restate a
                        // switch the user did not touch.  An empty draft is committed as a
                        // delete, because the daemon refuses a blank value and the absent row
                        // is what restores the shipped default.
                        if (!action.captionPrompt.has_value()) {
                            isError = true;
                            status = L"提示词保存请求缺少内容，已拒绝。";
                            break;
                        }
                        if (action.captionPrompt->empty()) {
                            if (insights::CaptionPromptNeedsDelete(
                                    client.GetSetting(insights::CaptionPromptSetting))) {
                                client.DeleteSetting(insights::CaptionPromptSetting);
                            }
                        }
                        else {
                            client.PutSetting(insights::CaptionPromptSetting,
                                *action.captionPrompt);
                        }
                        // The read-back is the authority, exactly like the combined save: an
                        // ack that did not land must not render as a satisfied checkmark.
                        const std::wstring storedPrompt =
                            client.GetSetting(insights::CaptionPromptSetting);
                        captionPrompt = storedPrompt.empty()
                            ? std::wstring{ insights::DefaultCaptionPrompt }
                            : storedPrompt;
                        if (storedPrompt == *action.captionPrompt) {
                            status = L"分析提示词已保存；只影响之后索引的文件，已有文件请重新扫描。";
                        }
                        else {
                            isError = true;
                            status = L"后台没有接受分析提示词，已回读当前提示词。";
                        }
                        break;
                    }
                    case ActionKind::SaveVlmSettings:
                    {
                        // The panel range-checked every box before queueing, and the daemon
                        // re-validates at the edge.  Both sides refuse an out-of-range value
                        // instead of clamping it, so a read-back that differs is a failure the
                        // user can see rather than a "saved" line over rewritten numbers.
                        if (!action.vlmThreads.has_value()
                            || !action.vlmCtxTokens.has_value()
                            || !action.vlmMaxNewTokens.has_value()
                            || !action.vlmImageSide.has_value()
                            || !action.vlmServerPath.has_value()) {
                            isError = true;
                            status = L"llama-server 参数保存请求不完整，已拒绝。";
                            break;
                        }
                        auto const writeSizing = [&client](wchar_t const* key,
                            std::uint32_t value, std::uint32_t minimum,
                            std::uint32_t maximum) -> bool
                        {
                            client.PutSetting(key, std::to_wstring(value));
                            const std::optional<std::uint32_t> stored =
                                insights::ParseVlmInteger(client.GetSetting(key), minimum,
                                    maximum);
                            return stored.has_value() && *stored == value;
                        };
                        // Every row is written even if an earlier one failed: the panel shows
                        // five values, so the read-back has to describe all five.
                        bool accepted = writeSizing(insights::VlmThreadsSetting,
                            *action.vlmThreads, insights::MinVlmThreads,
                            insights::MaxVlmThreads);
                        accepted = writeSizing(insights::VlmCtxTokensSetting,
                            *action.vlmCtxTokens, insights::MinVlmCtxTokens,
                            insights::MaxVlmCtxTokens) && accepted;
                        accepted = writeSizing(insights::VlmMaxNewTokensSetting,
                            *action.vlmMaxNewTokens, insights::MinVlmMaxNewTokens,
                            insights::MaxVlmMaxNewTokens) && accepted;
                        accepted = writeSizing(insights::VlmImageSideSetting,
                            *action.vlmImageSide, insights::MinVlmImageSide,
                            insights::MaxVlmImageSide) && accepted;
                        if (action.vlmAutoProbe) {
                            // No row is the auto-probe policy.  DeleteSetting on a missing row
                            // is a protocol error, so only a real row is removed.
                            if (!client.GetSetting(insights::VlmServerPathSetting).empty()) {
                                client.DeleteSetting(insights::VlmServerPathSetting);
                            }
                        }
                        else {
                            client.PutSetting(insights::VlmServerPathSetting,
                                *action.vlmServerPath);
                        }
                        const std::wstring storedPath =
                            client.GetSetting(insights::VlmServerPathSetting);
                        accepted = accepted
                            && (action.vlmAutoProbe
                                ? storedPath.empty()
                                : storedPath == *action.vlmServerPath);
                        // Paint what the daemon actually holds, not what was sent.
                        auto const readSizing = [&client](wchar_t const* key,
                            std::uint32_t fallback, std::uint32_t minimum,
                            std::uint32_t maximum) -> std::uint32_t
                        {
                            return insights::ParseVlmInteger(client.GetSetting(key),
                                minimum, maximum).value_or(fallback);
                        };
                        vlmThreads = readSizing(insights::VlmThreadsSetting,
                            insights::DefaultVlmThreads, insights::MinVlmThreads,
                            insights::MaxVlmThreads);
                        vlmCtxTokens = readSizing(insights::VlmCtxTokensSetting,
                            insights::DefaultVlmCtxTokens, insights::MinVlmCtxTokens,
                            insights::MaxVlmCtxTokens);
                        vlmMaxNewTokens = readSizing(insights::VlmMaxNewTokensSetting,
                            insights::DefaultVlmMaxNewTokens, insights::MinVlmMaxNewTokens,
                            insights::MaxVlmMaxNewTokens);
                        vlmImageSide = readSizing(insights::VlmImageSideSetting,
                            insights::DefaultVlmImageSide, insights::MinVlmImageSide,
                            insights::MaxVlmImageSide);
                        vlmServerPath = storedPath;
                        if (accepted) {
                            status = L"llama-server 参数已保存；下一次分析请求生效，无需重索引。";
                        }
                        else {
                            isError = true;
                            status = L"后台没有接受 llama-server 参数，已回读当前状态。";
                        }
                        break;
                    }
                    case ActionKind::RefreshModelStatus:
                    {
                        std::wstring failure;
                        std::vector<omni::ipc::ModelLane> lanes =
                            client.QueryModelStatus(failure);
                        modelStatusFailure = failure;
                        if (failure.empty()) {
                            modelLanes = std::move(lanes);
                            if (!action.quiet) {
                                status = L"模型状态已刷新。";
                            }
                        }
                        else {
                            // An empty lane set plus a failure sentence: the panel must not
                            // paint six red dots for a daemon that never answered.
                            modelLanes = std::vector<omni::ipc::ModelLane>{};
                            // The panel's own summary carries the failure sentence; a refresh
                            // the operator did not ask for must not overwrite the action line.
                            if (!action.quiet) {
                                isError = true;
                                status = L"读取模型状态失败。";
                            }
                        }
                        break;
                    }
                    // The GUI validates the request before it leaves: every id must be in
                    // the panel catalog, and a HuggingFace mirror must resolve to a template
                    // the daemon accepts.  A rejection here costs no round-trip.
                    // action.downloadMirror carries what the text box held -- a site address,
                    // or a template saved by an older panel -- never the assembled template.
                    case ActionKind::ModelDownloadStart:
                    {
                        bool requestValid = !action.downloadIds.empty()
                            && action.downloadIds.size() <= insights::ModelDownloadArtifactCount;
                        for (auto const& id : action.downloadIds) {
                            if (insights::FindDownloadArtifact(id) == nullptr) {
                                requestValid = false;
                                break;
                            }
                        }
                        const std::optional<insights::DownloadSource> source =
                            insights::DownloadSourceFromKey(action.downloadSourceKind);
                        const std::wstring typed = insights::TrimAsciiSpace(action.downloadMirror);
                        std::wstring mirror;
                        if (!source.has_value()) {
                            isError = true;
                            status = L"下载站点参数无效，已拒绝。";
                            requestValid = false;
                        }
                        else if (*source == insights::DownloadSource::HuggingFace) {
                            const insights::MirrorResolution resolution =
                                insights::ResolveMirrorInput(typed);
                            if (!resolution.rejection.empty()) {
                                isError = true;
                                status = resolution.rejection;
                                requestValid = false;
                            }
                            else {
                                mirror = resolution.mirrorTemplate;
                            }
                        }
                        else {
                            // ModelScope's endpoint is built into the daemon; a mirror for it
                            // would be ignored, so none is sent.  Whatever the box held is
                            // still persisted below so switching back to HuggingFace restores
                            // the address the user chose.
                            mirror.clear();
                        }
                        if (!requestValid) {
                            if (status.empty()) {
                                isError = true;
                                status = L"下载请求包含未知模型条目，已拒绝。";
                            }
                            break;
                        }
                        client.PutSetting(insights::ModelDownloadSourceSetting,
                            insights::DownloadSourceKey(*source));
                        client.PutSetting(insights::ModelDownloadMirrorSetting, typed);
                        downloadSourceKind = insights::DownloadSourceKey(*source);
                        downloadMirror = typed;
                        std::wstring failure;
                        if (client.StartModelDownload(action.downloadIds,
                                std::wstring{ insights::DownloadSourceKey(*source) }, mirror,
                                failure)) {
                            status = L"下载任务已开始；可关闭窗口，后台会继续。";
                            std::lock_guard lock{ implementation->mutex };
                            implementation->downloadBatchActive = true;
                        }
                        else {
                            isError = true;
                            status = failure.empty() ? L"后台拒绝了下载请求。" : failure;
                        }
                        std::wstring statusFailure;
                        std::vector<omni::ipc::ModelDownloadRow> rows =
                            client.QueryModelDownloadStatus(statusFailure);
                        downloadFailure = statusFailure;
                        if (statusFailure.empty()) {
                            downloadRows = std::move(rows);
                        }
                        break;
                    }
                    case ActionKind::ModelDownloadCancel:
                    {
                        std::wstring failure;
                        if (client.CancelModelDownload(action.downloadIds, failure)) {
                            status = L"已请求取消下载。";
                        }
                        else {
                            isError = true;
                            status = failure.empty() ? L"后台没有接受取消请求。" : failure;
                        }
                        std::wstring statusFailure;
                        std::vector<omni::ipc::ModelDownloadRow> rows =
                            client.QueryModelDownloadStatus(statusFailure);
                        downloadFailure = statusFailure;
                        if (statusFailure.empty()) {
                            downloadRows = std::move(rows);
                        }
                        break;
                    }
                    case ActionKind::ModelDownloadStatus:
                    {
                        std::wstring failure;
                        std::vector<omni::ipc::ModelDownloadRow> rows =
                            client.QueryModelDownloadStatus(failure);
                        downloadFailure = failure;
                        bool restartNow = false;
                        if (failure.empty()) {
                            // Settle detection reads the wire rows on the worker before the
                            // renderer repaints: a batch is "done" when nothing is queued,
                            // downloading or verifying and at least one file landed.
                            bool anyActive = false;
                            bool anyDone = false;
                            for (auto const& row : rows) {
                                switch (row.state) {
                                case omni::ipc::ModelDownloadState::Queued:
                                case omni::ipc::ModelDownloadState::Downloading:
                                case omni::ipc::ModelDownloadState::Verifying:
                                    anyActive = true;
                                    break;
                                case omni::ipc::ModelDownloadState::Done:
                                    anyDone = true;
                                    break;
                                default:
                                    break;
                                }
                            }
                            {
                                std::lock_guard lock{ implementation->mutex };
                                const bool wasActive = implementation->downloadBatchActive;
                                if (anyActive) {
                                    implementation->downloadBatchActive = true;
                                }
                                else {
                                    restartNow = wasActive && anyDone;
                                    implementation->downloadBatchActive = false;
                                }
                            }
                            downloadRows = std::move(rows);
                            if (restartNow) {
                                // Exactly one adoption per batch.  The same supervisor gate a
                                // manual restart uses stops the old process, starts a new one and
                                // waits for it, so the fresh process opens the lanes this one
                                // never saw.  Nothing here is fired per file.
                                std::wstring restartFailure;
                                if (omni::gui::RestartBackgroundService(client, restartFailure)) {
                                    std::wstring laneFailure;
                                    std::vector<omni::ipc::ModelLane> lanes =
                                        client.QueryModelStatus(laneFailure);
                                    if (laneFailure.empty()) {
                                        modelLanes = std::move(lanes);
                                    }
                                    std::wstring statusFailure;
                                    std::vector<omni::ipc::ModelDownloadRow> refreshed =
                                        client.QueryModelDownloadStatus(statusFailure);
                                    if (statusFailure.empty()) {
                                        downloadRows = std::move(refreshed);
                                        downloadFailure.clear();
                                    }
                                    ServiceSnapshot snapshot;
                                    ProbeService(client, snapshot);
                                    probe = std::move(snapshot);
                                    status = L"模型下载完成，后台索引服务已自动重启，模型状态已刷新。";
                                    isError = false;
                                }
                                else {
                                    isError = true;
                                    status = L"模型下载完成，但自动重启失败："
                                        + (restartFailure.empty() ? L"服务没有应答。" : restartFailure)
                                        + L" 请在服务栏手动重启。";
                                }
                            }
                            // A quiet probe belongs to the timer, not the user, so it must not
                            // replace whatever the action line is currently saying.
                            else if (!action.downloadQuiet) {
                                status = L"下载状态已刷新。";
                                isError = false;
                            }
                        }
                        else if (!action.downloadQuiet) {
                            status = L"读取下载状态失败。";
                            isError = true;
                        }
                        break;
                    }
                    case ActionKind::DismissOnboarding:
                    {
                        // The card is already hidden on the UI thread; this write is what
                        // makes "不再显示" survive the next launch.  A daemon failure is
                        // surfaced through the normal action line and the card returns on
                        // the next settings open rather than pretending it was saved.
                        status = client.PutSetting(insights::OnboardingSettingKey,
                            insights::OnboardingDoneValue);
                        if (status.empty()) {
                            status = L"首次使用提示已关闭";
                        }
                        break;
                    }
                    case ActionKind::ServiceProbe:
                    {
                        // A poll reports its own failure as a red lamp.  It must not also
                        // overwrite the action line, and it must not clear the busy state that a
                        // real operation set, so it carries its own flag into the render.
                        serviceProbe = true;
                        ServiceSnapshot snapshot;
                        ProbeService(client, snapshot);
                        probe = std::move(snapshot);
                        break;
                    }
                    case ActionKind::ServiceToggle:
                    {
                        // The button means "close" while the endpoint answers and "start"
                        // otherwise.  Both directions wait for their own effect, and the
                        // worker is single threaded, so a second click cannot race the first.
                        ServiceSnapshot before;
                        ProbeService(client, before);
                        if (before.connected) {
                            if (omni::gui::StopBackgroundService(client,
                                std::chrono::milliseconds(omni::gui::ServiceStopTimeoutMs))) {
                                status = L"后台索引服务已停止。";
                            }
                            else {
                                isError = true;
                                status = L"已发送停止请求，但服务仍在应答，请稍后重试。";
                            }
                        }
                        else {
                            std::wstring failure;
                            bool alreadyRunning = false;
                            if (!omni::gui::LaunchBackgroundService(client, alreadyRunning,
                                failure)) {
                                isError = true;
                                status = std::move(failure);
                            }
                            else if (alreadyRunning) {
                                status = L"后台索引服务已经在运行。";
                            }
                            else {
                                status = L"后台索引服务已启动。";
                            }
                        }
                        ServiceSnapshot after;
                        ProbeService(client, after);
                        probe = std::move(after);
                        break;
                    }
                    case ActionKind::ServiceRestart:
                    {
                        // Stop-then-start under the supervisor gate.  A restart is only
                        // offered while the endpoint answers, so a failed stop is a real
                        // failure rather than a stale lamp; the message carries it.
                        std::wstring failure;
                        if (omni::gui::RestartBackgroundService(client, failure)) {
                            status = L"后台索引服务已重启。";
                        }
                        else {
                            isError = true;
                            status = failure.empty()
                                ? L"后台索引服务重启失败。" : std::move(failure);
                        }
                        ServiceSnapshot after;
                        ProbeService(client, after);
                        probe = std::move(after);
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
                // Guarded, not bare: this body writes to every control on the page, and a throw
                // here used to take the whole launcher down with it.
                EnqueueGuarded(implementation->dispatcher, "settings.render",
                    [weak,
                    roots = std::move(roots), excludes = std::move(excludes),
                    hotkey = std::move(hotkey), terminal = std::move(terminal),
                    reducedMotion,
                    fuzzySearch, semanticSearch, modeIndex, includeHidden, paused,
                    themeIndex, densityIndex, historyEnabled, historyRetentionDays,
                    previewDefault, previewRemember, previewHoverDelayMs, blurHide, invokeSelectAll,
                    l2, l2Clip, videoFrames, videoAsrSeconds, concepts, idleOnly,
                    captionPrompt,
                    diagnostics,
                    vlmThreads, vlmCtxTokens, vlmMaxNewTokens, vlmImageSide,
                    vlmServerPath = std::move(vlmServerPath),
                    modelLanes = std::move(modelLanes),
                    modelStatusFailure = std::move(modelStatusFailure),
                    downloadRows = std::move(downloadRows),
                    downloadSourceKind = std::move(downloadSourceKind),
                    downloadMirror = std::move(downloadMirror),
                    downloadFailure = std::move(downloadFailure),
                    onboardingState = std::move(onboardingState),
                    raisePreferencesChanged,
                    probe, serviceProbe,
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
                    if (roots && onboardingState) {
                        window->RenderOnboarding(roots->size(), *onboardingState);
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
                    if (l2.has_value()) {
                        window->AnalysisLlmToggle().IsOn(*l2);
                    }
                    if (l2Clip.has_value()) {
                        window->AnalysisClipToggle().IsOn(*l2Clip);
                    }
                    if (videoFrames.has_value()) {
                        window->AnalysisVideoFramesToggle().IsOn(*videoFrames);
                        if (window->implementation) {
                            window->implementation->savedVideoFrames = *videoFrames;
                        }
                    }
                    if (videoAsrSeconds.has_value()) {
                        window->AnalysisAsrBox().Text(
                            winrt::hstring{ std::to_wstring(*videoAsrSeconds) });
                        if (window->implementation) {
                            window->implementation->savedVideoAsrSeconds = *videoAsrSeconds;
                        }
                    }
                    if (concepts.has_value()) {
                        window->AnalysisConceptsToggle().IsOn(*concepts);
                    }
                    if (idleOnly.has_value()) {
                        window->AnalysisIdleOnlyToggle().IsOn(*idleOnly);
                    }
                    if (captionPrompt.has_value()) {
                        window->AnalysisCaptionPromptBox().Text(
                            winrt::hstring{ *captionPrompt });
                    }
                    if (vlmThreads.has_value()) {
                        window->VlmThreadsBox().Text(
                            winrt::hstring{ std::to_wstring(*vlmThreads) });
                    }
                    if (vlmCtxTokens.has_value()) {
                        window->VlmCtxTokensBox().Text(
                            winrt::hstring{ std::to_wstring(*vlmCtxTokens) });
                    }
                    if (vlmMaxNewTokens.has_value()) {
                        window->VlmMaxNewTokensBox().Text(
                            winrt::hstring{ std::to_wstring(*vlmMaxNewTokens) });
                    }
                    if (vlmImageSide.has_value()) {
                        window->VlmImageSideBox().Text(
                            winrt::hstring{ std::to_wstring(*vlmImageSide) });
                    }
                    if (vlmServerPath.has_value()) {
                        window->VlmServerPathBox().Text(winrt::hstring{ *vlmServerPath });
                    }
                    if (modelLanes.has_value()) {
                        window->RenderModelStatus(*modelLanes, modelStatusFailure);
                    }
                    // A transport failure produces no rows, but it must still reach the
                    // panel: otherwise a dead daemon leaves the last successful list (or
                    // the empty placeholder) looking like current truth.
                    if (downloadRows.has_value() || !downloadFailure.empty()) {
                        const std::vector<omni::ipc::ModelDownloadRow> emptyRows;
                        window->RenderDownloadRows(
                            downloadRows.has_value() ? *downloadRows : emptyRows, downloadFailure);
                    }
                    if (downloadSourceKind.has_value()) {
                        const std::optional<insights::DownloadSource> source =
                            insights::DownloadSourceFromKey(*downloadSourceKind);
                        window->ModelDownloadSourceCombo().SelectedIndex(source.has_value()
                            ? insights::DownloadSourceIndex(*source) : 0);
                    }
                    if (downloadMirror.has_value()) {
                        window->ModelDownloadMirrorBox().Text(
                            winrt::hstring{ *downloadMirror });
                    }
                    // Derive the master from the persisted lanes after painting them.  The
                    // handler this fires only parks/unparks child widgets, so a load never
                    // submits anything back to the daemon.
                    if (l2.has_value() && l2Clip.has_value() && videoFrames.has_value()
                        && videoAsrSeconds.has_value() && concepts.has_value()) {
                        window->AnalysisMasterToggle().IsOn(
                            insights::AnyAnalysisLaneEnabled(*l2, *l2Clip, *videoFrames,
                                *videoAsrSeconds, *concepts));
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
                        window->implementation->globalIndexPaused = *paused;
                        window->GlobalIndexButton().Content(
                            winrt::box_value(*paused ? L"恢复后台索引" : L"暂停后台索引"));
                    }
                    if (excludes) {
                        window->ExcludeBox().Text(winrt::hstring{
                            excludes->empty() ? L"" : [&excludes]
                            {
                                //  The daemon keeps the spelling a root was added with; the
                                //  editor always speaks drive letters, so a share under Z: reads
                                //  as Z:\ there and as \\server\share nowhere on screen.
                                std::wstring value =
                                    omni::platform::network::DisplayPathForUnc(excludes->front());
                                for (std::size_t index = 1; index < excludes->size(); ++index) {
                                    value += L"\r\n"
                                        + omni::platform::network::DisplayPathForUnc(
                                            (*excludes)[index]);
                                }
                                return value;
                            }() });
                    }
                    // A completed operator action releases the button before its snapshot is
                    // painted; a probe must never release it, because the worker is still busy.
                    if (!serviceProbe && window->implementation) {
                        window->implementation->serviceBusy = false;
                        window->implementation->serviceBusyText.clear();
                    }
                    if (probe) {
                        window->RenderServiceState(*probe);
                    }
                    // The one second poll owns the lamp strip and nothing else.  Painting the
                    // action line from a probe would erase the message belonging to the action
                    // still in flight, and clearing the busy flag would re-enable buttons whose
                    // worker is genuinely still running.
                    if (!serviceProbe) {
                        if (diagnostics) {
                            window->DiagnosticsBox().Text(winrt::hstring{ *diagnostics });
                            // The pane is folded by default; a completed read is the one event
                            // that should reveal it, otherwise the click looks like a no-op.
                            if (auto expander = window->DiagnosticsExpander(); expander != nullptr) {
                                expander.IsExpanded(true);
                            }
                        }
                        window->RenderStatus(status, isError);
                        window->SetBusy(false);
                        if (raisePreferencesChanged) {
                            window->preferencesChanged(nullptr, nullptr);
                        }
                    }
                });
            }
        } };
    }

    SettingsWindow::~SettingsWindow() = default;

    void SettingsWindow::BeginLoad()
    {
        //  The startup row is local to this user and does not depend on the daemon, so it is read
        //  synchronously before the queued Load.  A missing daemon must not leave this switch
        //  greyed out or showing a stale value from the previous open.
        RefreshStartupRegistrationState();
        // The media card tells the user to drop ffmpeg.exe into <exe_dir>\tpa, so that
        // folder should exist before they go looking for it.  Best effort here: a
        // read-only install must not turn simply opening Settings into an error, and
        // each media action re-checks and reports a real creation failure itself.
        std::wstring ignored;
        EnsureMediaToolsFolder(ignored);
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

    void SettingsWindow::OnStartWithWindowsToggled(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation || implementation->renderingPreferences) {
            return;
        }
        const bool enabled = StartWithWindowsToggle().IsOn();
        std::wstring failure;
        if (!omni::platform::startup::SetStartupRegistration(enabled, failure)) {
            //  The toggle is a view of the registry, not of a daemon setting.  A failed write leaves
            //  the registry unchanged, so repaint from the real row instead of leaving the switch
            //  claiming a state that Windows will not honour at the next login.
            RefreshStartupRegistrationState();
            RenderStatus((enabled ? L"无法注册随 Windows 登录启动：" : L"无法取消随 Windows 登录启动：")
                + failure, true);
            return;
        }
        RefreshStartupRegistrationState();
        RenderStatus(enabled ? L"已注册随 Windows 登录启动。" : L"已取消随 Windows 登录启动。",
            false);
    }

    void SettingsWindow::RefreshStartupRegistrationState()
    {
        if (!implementation) {
            return;
        }
        omni::platform::startup::StartupRegistrationSnapshot snapshot;
        std::wstring failure;
        const bool queried = omni::platform::startup::QueryStartupRegistration(snapshot, failure);
        RenderingGuard const rendering{ implementation->renderingPreferences };
        StartWithWindowsToggle().IsOn(snapshot.registered);
        if (!queried) {
            StartupRegistrationStatusText().Text(winrt::hstring{
                L"无法读取启动项：" + failure });
            return;
        }
        std::wstring text;
        if (!snapshot.registered) {
            text = L"未注册。登录 Windows 时不会自动启动。";
        }
        else if (snapshot.matchesCurrentExecutable) {
            text = L"已注册：登录 Windows 时会尝试启动当前程序。";
        }
        else {
            std::wstring command = snapshot.command;
            if (command.size() > 180u) {
                command.resize(177u);
                command += L"\u2026";
            }
            text = L"已注册，但指向其他位置：";
            text += command;
            text += L"。打开开关会改为当前程序。";
        }
        StartupRegistrationStatusText().Text(winrt::hstring{ text });
    }

    void SettingsWindow::OnClearHistoryClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        ShowModelDialog(L"清空本地历史",
            L"这会删除本机保存的全部历史记录，且无法恢复。",
            L"清空", L"", L"取消",
            [weak](ModelDialogChoice choice) {
                if (choice != ModelDialogChoice::Primary) {
                    return;
                }
                if (auto window = weak.get()) {
                    window->SubmitClearHistory();
                }
            });
    }

    void SettingsWindow::OnClearPreviewCacheClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        ShowModelDialog(L"清理 Preview cache",
            L"清理后预览图会在下次查看时重新生成，首次打开可能稍慢。",
            L"清理", L"", L"取消",
            [weak](ModelDialogChoice choice) {
                if (choice != ModelDialogChoice::Primary) {
                    return;
                }
                if (auto window = weak.get()) {
                    window->SubmitClearPreviewCache();
                }
            });
    }

    void SettingsWindow::OnDiagnosticsClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitDiagnostics();
    }

    void SettingsWindow::OnRebuildIndexClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        ShowModelDialog(L"重建索引",
            L"重建会清空当前索引并重新扫描全部启用的目录，可能持续很久；搜索在此期间可能不完整。",
            L"重建索引", L"", L"取消",
            [weak](ModelDialogChoice choice) {
                if (choice != ModelDialogChoice::Primary) {
                    return;
                }
                if (auto window = weak.get()) {
                    window->SubmitRebuildIndex();
                }
            });
    }

    void SettingsWindow::OnSaveAnalysisLanesClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        // Requirement B: the prompt is validated before any half of the click is sent, so a
        // rejected draft cannot leave the lanes written and the prompt untouched.  A blank
        // draft means "restore the default" and is committed as a delete, because the daemon
        // refuses to store an empty prompt.
        std::wstring prompt;
        const insights::CaptionPromptDraft draft = insights::NormalizeCaptionPrompt(
            std::wstring{ AnalysisCaptionPromptBox().Text().c_str() }, prompt);
        if (draft == insights::CaptionPromptDraft::TooLong) {
            RenderStatus(L"提示词超过 2048 字节（UTF-8），没有保存。", true);
            return;
        }
        if (draft == insights::CaptionPromptDraft::InvalidUnicode) {
            RenderStatus(L"提示词含有无法编码的字符，没有保存。", true);
            return;
        }
        // The master switch is authoritative.  When it is off the pane applies "all lanes
        // disabled" without consulting the per-lane widgets or the ASR box: a stale or
        // malformed ASR number must not block the one action the operator asked for.  The
        // prompt is not a lane, so the same click still commits it.
        if (!AnalysisMasterToggle().IsOn()) {
            SubmitSetAnalysisLanes(false, false, false, 0, false,
                AnalysisIdleOnlyToggle().IsOn(), std::move(prompt));
            return;
        }
        const std::optional<std::uint64_t> seconds =
            insights::ParseVideoAsrSeconds(std::wstring{ AnalysisAsrBox().Text().c_str() });
        if (!seconds.has_value()) {
            // Rejecting locally is deliberate: clamping a typo to 3600 would look like the
            // panel accepted the number the user actually typed.
            RenderStatus(L"视频 ASR 秒数必须是 0 到 3600 的整数。", true);
            return;
        }
        const bool l2 = AnalysisLlmToggle().IsOn();
        const bool l2Clip = AnalysisClipToggle().IsOn();
        const bool videoFrames = AnalysisVideoFramesToggle().IsOn();
        const bool concepts = AnalysisConceptsToggle().IsOn();
        const bool idleOnly = AnalysisIdleOnlyToggle().IsOn();
        // Feature -> pack dependency.  A lane that is on but whose pack is not installed
        // would run red forever; the prompt offers the download in the same click, while
        // still letting the user save now and install later.  Packs already downloading
        // are not named again.
        std::vector<std::wstring> requiredPacks;
        if (videoFrames) {
            // Keyframe analysis pushes sampled frames through the photo OCR lane; without
            // the OCR pack the videos are sampled and then yield no searchable text.
            requiredPacks.emplace_back(L"pack_ocr");
        }
        if (l2) {
            requiredPacks.emplace_back(L"pack_vlm");
        }
        if (l2Clip) {
            requiredPacks.emplace_back(L"pack_clip");
        }
        if (concepts) {
            requiredPacks.emplace_back(L"pack_det");
        }
        if (*seconds != 0) {
            requiredPacks.emplace_back(L"pack_asr");
        }
        const std::vector<insights::ModelDownloadRow> rows = DownloadViewSnapshot();
        std::wstring missingText;
        std::vector<std::wstring> missingIds;
        for (std::wstring const& packId : requiredPacks) {
            const insights::ModelPack* pack = insights::FindPack(packId);
            if (pack == nullptr) {
                continue;
            }
            const insights::PackStatus status = insights::SummarisePack(*pack, rows);
            if (status.complete || status.active) {
                continue;
            }
            std::vector<std::wstring> ids = insights::PackMissingIds(*pack, rows);
            if (ids.empty()) {
                continue;
            }
            missingText += L"\n· " + std::wstring{ pack->display } + L"（"
                + std::to_wstring(ids.size()) + L" 个文件）";
            missingIds.insert(missingIds.end(), ids.begin(), ids.end());
        }
        // The FFmpeg prompt only fires when this click crosses the "off -> on"
        // boundary for a video lane; an already-enabled lane that was missing
        // the tool at save time must not nag on every unrelated edit.  Unknown
        // availability (old daemon / no probe yet) never prompts.
        const bool needsToolsPrompt =
            implementation->mediaToolsKnown
            && (!implementation->ffmpegAvailable || !implementation->ffprobeAvailable)
            && ((!implementation->savedVideoFrames && videoFrames)
                || (implementation->savedVideoAsrSeconds == 0 && *seconds != 0));
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        // Everything after this point is one commit path shared by the fast
        // path, the FFmpeg dialog and the model dialog: validate -> (prompt
        // FFmpeg) -> (prompt models) -> write.  Only one ContentDialog can be
        // up at a time, so the model prompt is nested behind the FFmpeg one.
        auto commit = [weak, l2, l2Clip, videoFrames, seconds, concepts, idleOnly,
                          prompt = std::move(prompt),
                          missingText = std::move(missingText),
                          missingIds = std::move(missingIds)]() mutable {
            auto window = weak.get();
            if (!window) {
                return;
            }
            if (!missingIds.empty()) {
                window->ShowModelDialog(L"缺少分析模型",
                    L"已开启的分析功能还缺少模型：" + missingText
                        + L"\n下载功能包后才会产生分析结果。是否现在下载？",
                    L"保存并下载功能包", L"", L"仅保存，稍后下载",
                    [weak, l2, l2Clip, videoFrames, seconds, concepts, idleOnly,
                        prompt = std::move(prompt),
                        missingIds = std::move(missingIds)](ModelDialogChoice choice) mutable {
                        auto inner = weak.get();
                        if (!inner) {
                            return;
                        }
                        inner->SubmitSetAnalysisLanes(l2, l2Clip, videoFrames, *seconds,
                            concepts, idleOnly, std::move(prompt));
                        if (choice == ModelDialogChoice::Primary) {
                            inner->SubmitModelDownloadForIds(std::move(missingIds));
                        }
                    });
                return;
            }
            window->SubmitSetAnalysisLanes(l2, l2Clip, videoFrames, *seconds, concepts,
                idleOnly, std::move(prompt));
        };
        if (!needsToolsPrompt) {
            commit();
            return;
        }
        ShowModelDialog(L"缺少 FFmpeg",
            L"已开启视频关键帧或视频 ASR，但没有检测到 FFmpeg/FFprobe。\n"
            L"视频信息、关键帧、内封字幕与音轨分析需要这两个程序：请下载后把 "
            L"ffmpeg.exe 与 ffprobe.exe 直接放进程序目录的 tpa 文件夹（只识别这一层，"
            L"不扫描子目录），或让它们位于系统 PATH。\n"
            L"继续保存会写入设置；在补齐工具前，视频分析不会产生结果。"
            L"文件名、路径与全文搜索不受影响。",
            L"打开下载页并保存", L"仍然保存", L"取消",
            [weak, commit](ModelDialogChoice choice) mutable {
                auto window = weak.get();
                if (choice == ModelDialogChoice::Close || !window) {
                    return;
                }
                if (choice == ModelDialogChoice::Primary) {
                    const omni::platform::ShellOutcome outcome =
                        omni::platform::ShellService::Current().OpenPath(
                            L"https://ffmpeg.org/download.html");
                    if (!outcome.Succeeded()) {
                        window->RenderStatus(omni::platform::ShellService::DescribeFailure(
                            outcome, L"无法打开 FFmpeg 下载页，请手动访问 ffmpeg.org"), true);
                    }
                }
                commit();
            });
    }

    void SettingsWindow::OnSaveAnalysisPromptClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        // The same validation as the combined save, because the daemon enforces the same
        // bound: a rejected draft never leaves the panel, and a blank draft means "restore
        // the default", which is committed as a delete rather than as an empty value.
        std::wstring prompt;
        const insights::CaptionPromptDraft draft = insights::NormalizeCaptionPrompt(
            std::wstring{ AnalysisCaptionPromptBox().Text().c_str() }, prompt);
        if (draft == insights::CaptionPromptDraft::TooLong) {
            RenderStatus(L"提示词超过 2048 字节（UTF-8），没有保存。", true);
            return;
        }
        if (draft == insights::CaptionPromptDraft::InvalidUnicode) {
            RenderStatus(L"提示词含有无法编码的字符，没有保存。", true);
            return;
        }
        SubmitSetCaptionPrompt(std::move(prompt));
    }

    void SettingsWindow::OnSaveVlmSettingsClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        // One click commits all five rows, so every row is parsed before anything is sent.
        // A single bad box rejects the whole save: the worker never sees a partial panel, and
        // an out-of-range entry is never rewritten into a value the user did not type.
        const std::optional<std::uint32_t> threads = insights::ParseVlmInteger(
            std::wstring{ VlmThreadsBox().Text().c_str() },
            insights::MinVlmThreads, insights::MaxVlmThreads);
        if (!threads.has_value()) {
            RenderStatus(L"推理线程数必须是 1 到 8 的整数。", true);
            return;
        }
        const std::optional<std::uint32_t> ctxTokens = insights::ParseVlmInteger(
            std::wstring{ VlmCtxTokensBox().Text().c_str() },
            insights::MinVlmCtxTokens, insights::MaxVlmCtxTokens);
        if (!ctxTokens.has_value()) {
            RenderStatus(L"上下文 token 必须是 1024 到 32768 的整数。", true);
            return;
        }
        const std::optional<std::uint32_t> maxNewTokens = insights::ParseVlmInteger(
            std::wstring{ VlmMaxNewTokensBox().Text().c_str() },
            insights::MinVlmMaxNewTokens, insights::MaxVlmMaxNewTokens);
        if (!maxNewTokens.has_value()) {
            RenderStatus(L"最大生成 token 必须是 1 到 128 的整数。", true);
            return;
        }
        const std::optional<std::uint32_t> imageSide = insights::ParseVlmInteger(
            std::wstring{ VlmImageSideBox().Text().c_str() },
            insights::MinVlmImageSide, insights::MaxVlmImageSide);
        if (!imageSide.has_value()) {
            RenderStatus(L"图像长边必须是 128 到 1024 的整数。", true);
            return;
        }
        std::wstring serverPath;
        const insights::VlmServerPathDraft draft = insights::NormalizeVlmServerPath(
            std::wstring{ VlmServerPathBox().Text().c_str() }, serverPath);
        if (draft == insights::VlmServerPathDraft::TooLong) {
            RenderStatus(L"llama-server 路径超过 32767 个字符，没有保存。", true);
            return;
        }
        if (draft == insights::VlmServerPathDraft::MissingFile) {
            RenderStatus(L"llama-server 路径不存在或不是普通文件，没有保存。", true);
            return;
        }
        SubmitSaveVlmSettings(*threads, *ctxTokens, *maxNewTokens, *imageSide,
            std::move(serverPath), draft == insights::VlmServerPathDraft::AutoProbe);
    }

    void SettingsWindow::OnRefreshModelStatusClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        SubmitRefreshModelStatus();
    }

    void SettingsWindow::OnSettingsPivotSelectionChanged(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&)
    {
        if (!implementation || SettingsPivot() == nullptr) {
            return;
        }
        auto const selected =
            SettingsPivot().SelectedItem().try_as<Microsoft::UI::Xaml::Controls::PivotItem>();
        if (selected == nullptr) {
            return;
        }
        // Match the header rather than a tab index: reordering the Pivot must not quietly
        // move the refresh onto a different page.
        if (winrt::unbox_value_or<winrt::hstring>(selected.Header(), L"") != L"模型与推理") {
            return;
        }
        // De-duplicated by the action queue, so repeated tab switches while an answer is in
        // flight coalesce instead of stacking requests.
        SubmitRefreshModelStatus(true);
    }

    void SettingsWindow::RefreshMirrorBoxAvailability()
    {
        if (ModelDownloadMirrorBox() == nullptr || ModelDownloadSourceCombo() == nullptr) {
            return;
        }
        const std::optional<insights::DownloadSource> source =
            insights::DownloadSourceFromIndex(ModelDownloadSourceCombo().SelectedIndex());
        const insights::DownloadSource shown = source.value_or(insights::DownloadSource::ModelScope);
        if (ModelDownloadMirrorHintText() != nullptr) {
            ModelDownloadMirrorHintText().Text(
                winrt::hstring{ insights::MirrorBoxHint(shown) });
        }
        // Both the selection handler and SetBusy land here, so the two can never undo
        // each other: a HuggingFace address is editable while the window is idle, and
        // ModelScope has no address to edit at all.
        const bool busy = implementation && implementation->serviceBusy;
        ModelDownloadMirrorBox().IsEnabled(shown == insights::DownloadSource::HuggingFace && !busy);
    }

    void SettingsWindow::OnModelDownloadSourceChanged(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::Controls::SelectionChangedEventArgs const&)
    {
        RefreshMirrorBoxAvailability();
    }

    void SettingsWindow::SubmitModelDownloadForIds(std::vector<std::wstring> ids)
    {
        if (!implementation || ids.empty()) {
            return;
        }
        const std::optional<insights::DownloadSource> source =
            insights::DownloadSourceFromIndex(ModelDownloadSourceCombo().SelectedIndex());
        if (!source.has_value()) {
            RenderStatus(L"请先选择下载站点。", true);
            return;
        }
        // Checked here as well so a bad address is reported without a round-trip; the
        // worker checks again because it is the last place that knows both flags.
        const std::wstring typed = insights::TrimAsciiSpace(
            std::wstring{ ModelDownloadMirrorBox().Text().c_str() });
        if (*source == insights::DownloadSource::HuggingFace) {
            const insights::MirrorResolution resolution = insights::ResolveMirrorInput(typed);
            if (!resolution.rejection.empty()) {
                RenderStatus(resolution.rejection, true);
                return;
            }
        }
        std::vector<std::wstring> missing;
        missing.reserve(insights::ModelDownloadArtifactCount);
        for (std::wstring const& id : ids) {
            if (insights::FindDownloadArtifact(id) == nullptr) {
                RenderStatus(L"该模型不在下载清单中，已拒绝。", true);
                return;
            }
            missing.emplace_back(id);
        }
        // The worker receives the box contents, not the assembled template, so what it
        // persists is what the box will show on the next open.
        SubmitModelDownloadStart(std::move(missing),
            std::wstring{ insights::DownloadSourceKey(*source) }, std::wstring{ typed });
    }

    void SettingsWindow::SubmitModelDownloadPack(std::wstring packId)
    {
        if (!implementation) {
            return;
        }
        const insights::ModelPack* pack = insights::FindPack(packId);
        if (pack == nullptr) {
            RenderStatus(L"未知功能包，已拒绝。", true);
            return;
        }
        const std::vector<insights::ModelDownloadRow> rows = DownloadViewSnapshot();
        const insights::PackStatus status = insights::SummarisePack(*pack, rows);
        if (status.complete) {
            RenderStatus(L"该功能包已就绪，无需重复下载。", false);
            return;
        }
        if (status.active) {
            RenderStatus(L"该功能包正在下载，请查看上方进度条。", false);
            return;
        }
        std::vector<std::wstring> missing = insights::PackMissingIds(*pack, rows);
        if (missing.empty()) {
            RenderStatus(L"该功能包当前没有可提交的缺失文件。", false);
            return;
        }
        if (!PackFeatureEnabled(packId)) {
            PromptDownloadWithFeature(packId, std::move(missing));
            return;
        }
        SubmitModelDownloadForIds(std::move(missing));
    }

    void SettingsWindow::SubmitModelArtifactDownload(std::wstring id)
    {
        if (!implementation) {
            return;
        }
        if (insights::FindDownloadArtifact(id) == nullptr) {
            RenderStatus(L"该模型不在下载清单中，已拒绝。", true);
            return;
        }
        const std::vector<insights::ModelDownloadRow> rows = DownloadViewSnapshot();
        if (insights::ModelDownloadRow const* row = insights::FindDownloadRow(rows, id)) {
            if (row->state == insights::DownloadState::Done) {
                RenderStatus(L"该模型已就绪，无需重复下载。", false);
                return;
            }
            if (insights::IsDownloadActive(row->state)) {
                RenderStatus(L"该模型正在下载，请查看上方进度条。", false);
                return;
            }
        }
        const insights::ModelPack* pack = insights::PackForArtifact(id);
        if (pack != nullptr && !PackFeatureEnabled(pack->id)) {
            PromptDownloadWithFeature(std::wstring{ pack->id }, { id });
            return;
        }
        SubmitModelDownloadForIds({ id });
    }

    void SettingsWindow::PromptDownloadWithFeature(std::wstring const& packId,
        std::vector<std::wstring> ids)
    {
        const insights::ModelPack* pack = insights::FindPack(packId);
        if (pack == nullptr || ids.empty()) {
            return;
        }
        std::wstring body = std::wstring{ L"「" } + pack->display
            + L"」对应的分析功能当前关闭；只下载模型不会产生分析结果。";
        if (std::wstring_view{ pack->lane } == L"asr") {
            body += L"\n同时开启会把视频 ASR 秒数设为 600（可在「高级」页调整）。";
        }
        body += L"\n是否同时开启该分析功能并下载？";
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        ShowModelDialog(L"分析功能未开启", std::move(body), L"同时开启并下载",
            L"仅下载模型", L"取消",
            [weak, packId, ids](ModelDialogChoice choice) {
                auto window = weak.get();
                if (!window) {
                    return;
                }
                if (choice == ModelDialogChoice::Primary) {
                    window->EnablePackFeature(packId);
                }
                if (choice != ModelDialogChoice::Close) {
                    window->SubmitModelDownloadForIds(ids);
                }
            });
    }

    void SettingsWindow::ShowModelDialog(std::wstring title, std::wstring body,
        std::wstring primary, std::wstring secondary, std::wstring close,
        std::function<void(ModelDialogChoice)> done)
    {
        if (!implementation) {
            return;
        }
        // One dialog at a time: ShowAsync throws when another is up, and the person
        // would be answering something they cannot see.
        if (implementation->modelDialogInFlight) {
            RenderStatus(L"已有对话框在进行，请先处理它。", true);
            return;
        }
        auto root = Content().try_as<Microsoft::UI::Xaml::FrameworkElement>();
        if (!root) {
            RenderStatus(L"无法显示对话框。", true);
            return;
        }
        const auto xamlRoot = root.XamlRoot();
        if (!xamlRoot) {
            RenderStatus(L"无法显示对话框。", true);
            return;
        }
        Microsoft::UI::Xaml::Controls::ContentDialog dialog;
        dialog.XamlRoot(xamlRoot);
        dialog.Title(winrt::box_value(winrt::hstring{ title }));
        auto text = Microsoft::UI::Xaml::Controls::TextBlock();
        text.Text(winrt::hstring{ body });
        text.TextWrapping(Microsoft::UI::Xaml::TextWrapping::Wrap);
        auto scroller = Microsoft::UI::Xaml::Controls::ScrollViewer();
        scroller.Content(text);
        scroller.VerticalScrollBarVisibility(
            Microsoft::UI::Xaml::Controls::ScrollBarVisibility::Auto);
        scroller.HorizontalScrollBarVisibility(
            Microsoft::UI::Xaml::Controls::ScrollBarVisibility::Disabled);
        scroller.MaxHeight(280);
        dialog.Content(scroller);
        dialog.PrimaryButtonText(winrt::hstring{ primary });
        if (!secondary.empty()) {
            dialog.SecondaryButtonText(winrt::hstring{ secondary });
        }
        dialog.CloseButtonText(winrt::hstring{ close });
        // Downloads are not destructive and the dialog should not act on Enter.
        dialog.DefaultButton(Microsoft::UI::Xaml::Controls::ContentDialogButton::Close);
        implementation->modelDialog = dialog;
        implementation->modelDialogInFlight = true;
        try {
            const auto operation = dialog.ShowAsync();
            operation.Completed([weak = get_weak(), done](
                auto const& sender,
                winrt::Windows::Foundation::AsyncStatus status) {
                Microsoft::UI::Xaml::Controls::ContentDialogResult result =
                    Microsoft::UI::Xaml::Controls::ContentDialogResult::None;
                if (status == winrt::Windows::Foundation::AsyncStatus::Completed) {
                    result = sender.GetResults();
                }
                ModelDialogChoice choice = ModelDialogChoice::Close;
                if (result == Microsoft::UI::Xaml::Controls::ContentDialogResult::Primary) {
                    choice = ModelDialogChoice::Primary;
                }
                else if (result
                    == Microsoft::UI::Xaml::Controls::ContentDialogResult::Secondary) {
                    choice = ModelDialogChoice::Secondary;
                }
                if (auto window = weak.get()) {
                    EnqueueGuarded(window->implementation->dispatcher, "settings.modelDialog",
                        [weak, choice, done] {
                            if (auto inner = weak.get()) {
                                if (!inner->implementation) {
                                    return;
                                }
                                inner->implementation->modelDialogInFlight = false;
                                inner->implementation->modelDialog = nullptr;
                                if (done) {
                                    done(choice);
                                }
                            }
                        });
                }
            });
        }
        catch (...) {
            implementation->modelDialogInFlight = false;
            implementation->modelDialog = nullptr;
            RenderStatus(L"无法显示对话框。", true);
        }
    }

    void SettingsWindow::OnModelDownloadAllClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        // "补齐" is the daemon's job: every catalog id is submitted and rows that are
        // already on disk finish without a byte being fetched again.
        std::vector<std::wstring> ids;
        ids.reserve(insights::ModelDownloadArtifactCount);
        for (std::size_t index = 0; index < insights::ModelDownloadArtifactCount; ++index) {
            ids.emplace_back(insights::ModelDownloadArtifacts[index].id);
        }
        SubmitModelDownloadForIds(std::move(ids));
    }

    void SettingsWindow::OnModelDownloadRefreshClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        SubmitModelDownloadStatus(false);
    }

    void SettingsWindow::OnAnalysisMasterToggled(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        // Toggling the master switch edits the panel only; the daemon changes on Save.
        // Child widgets are parked while the master is off so a value they still hold
        // cannot look like something the next Save would transmit.  The master control's
        // own enabled state is the window's busy signal (SetBusy drives both).
        const bool editable = AnalysisMasterToggle().IsOn() && AnalysisMasterToggle().IsEnabled();
        AnalysisLlmToggle().IsEnabled(editable);
        AnalysisClipToggle().IsEnabled(editable);
        AnalysisVideoFramesToggle().IsEnabled(editable);
        AnalysisAsrBox().IsEnabled(editable);
        AnalysisConceptsToggle().IsEnabled(editable);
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
        if (!implementation) {
            return;
        }
        SubmitGlobalIndexing(!implementation->globalIndexPaused);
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
        BrowseForRoot();
    }

    void SettingsWindow::BrowseForRoot()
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

    void SettingsWindow::OnOnboardingAddFolderClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        BrowseForRoot();
    }

    void SettingsWindow::OnOnboardingLaterClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        // "Later" is deliberately window-local: the card is eligible again on the
        // next manual launch, but it must not flicker back while this window is
        // still open.
        implementation->onboardingSessionHidden = true;
        if (OnboardingCard() != nullptr) {
            OnboardingCard().Visibility(Microsoft::UI::Xaml::Visibility::Collapsed);
        }
    }

    void SettingsWindow::OnOnboardingDismissClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        implementation->onboardingSessionHidden = true;
        if (OnboardingCard() != nullptr) {
            OnboardingCard().Visibility(Microsoft::UI::Xaml::Visibility::Collapsed);
        }
        SubmitDismissOnboarding();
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
        text += omni::platform::network::DisplayPathForUnc(path);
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
        SubmitSavePreferences(terminal, ReducedMotionToggle().IsOn(), FuzzySearchToggle().IsOn(), SemanticSearchToggle().IsOn(),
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

    void SettingsWindow::SubmitRootsReload()
    {
        PendingAction action;
        action.kind = ActionKind::Load;
        SettingsSubmitHelper::Submit(*this, std::move(action), nullptr, true);
    }

    void SettingsWindow::SubmitDismissOnboarding()
    {
        PendingAction action;
        action.kind = ActionKind::DismissOnboarding;
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在保存首次使用提示…");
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

    void SettingsWindow::SubmitSavePreferences(std::wstring const& terminal,
        bool reducedMotion, bool fuzzySearch, bool semanticSearch,
        bool previewDefault, bool previewRemember, int previewHoverDelayIndex, bool blurHide,
        bool invokeSelectAll)
    {
        PendingAction action;
        action.kind = ActionKind::SavePreferences;
        action.terminal = terminal;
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

    void SettingsWindow::SubmitSetAnalysisLanes(bool l2, bool l2Clip, bool videoFrames,
        std::uint64_t videoAsrSeconds, bool concepts, bool idleOnly,
        std::wstring captionPrompt)
    {
        if (videoAsrSeconds > insights::MaximumVideoAsrSeconds) {
            return;
        }
        PendingAction action;
        action.kind = ActionKind::SetAnalysisLanes;
        action.l2 = l2;
        action.l2Clip = l2Clip;
        action.videoFrames = videoFrames;
        action.videoAsrSeconds = videoAsrSeconds;
        action.concepts = concepts;
        action.idleOnly = idleOnly;
        action.captionPrompt = std::move(captionPrompt);
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在应用高级分析设置…");
    }

    void SettingsWindow::SubmitSetAnalysisLanesPolicy(bool l2, bool l2Clip,
        bool videoFrames, std::uint64_t videoAsrSeconds, bool concepts, bool idleOnly)
    {
        if (videoAsrSeconds > insights::MaximumVideoAsrSeconds) {
            return;
        }
        PendingAction action;
        action.kind = ActionKind::SetAnalysisLanes;
        action.l2 = l2;
        action.l2Clip = l2Clip;
        action.videoFrames = videoFrames;
        action.videoAsrSeconds = videoAsrSeconds;
        action.concepts = concepts;
        action.idleOnly = idleOnly;
        // captionPrompt stays nullopt: enabling a lane must not rewrite the wording row.
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在开启所选分析功能…");
    }

    void SettingsWindow::SubmitSetCaptionPrompt(std::wstring captionPrompt)
    {
        PendingAction action;
        action.kind = ActionKind::SetCaptionPrompt;
        action.captionPrompt = std::move(captionPrompt);
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在保存分析提示词…");
    }

    void SettingsWindow::SubmitSaveVlmSettings(std::uint32_t threads, std::uint32_t ctxTokens,
        std::uint32_t maxNewTokens, std::uint32_t imageSide,
        std::wstring serverPath, bool autoProbe)
    {
        PendingAction action;
        action.kind = ActionKind::SaveVlmSettings;
        action.vlmThreads = threads;
        action.vlmCtxTokens = ctxTokens;
        action.vlmMaxNewTokens = maxNewTokens;
        action.vlmImageSide = imageSide;
        action.vlmServerPath = std::move(serverPath);
        action.vlmAutoProbe = autoProbe;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            L"正在保存 llama-server 参数…");
    }

    void SettingsWindow::SubmitRefreshModelStatus(bool quiet)
    {
        PendingAction action;
        action.kind = ActionKind::RefreshModelStatus;
        action.quiet = quiet;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            quiet ? nullptr : L"正在读取模型状态…", quiet);
    }

    void SettingsWindow::SubmitModelDownloadStart(std::vector<std::wstring> ids,
        std::wstring sourceKind, std::wstring mirror)
    {
        PendingAction action;
        action.kind = ActionKind::ModelDownloadStart;
        action.downloadIds = std::move(ids);
        action.downloadSourceKind = std::move(sourceKind);
        action.downloadMirror = std::move(mirror);
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在下发下载任务…");
    }

    void SettingsWindow::SubmitModelDownloadCancel(std::vector<std::wstring> ids)
    {
        PendingAction action;
        action.kind = ActionKind::ModelDownloadCancel;
        action.downloadIds = std::move(ids);
        SettingsSubmitHelper::Submit(*this, std::move(action), L"正在取消下载…");
    }

    void SettingsWindow::SubmitModelDownloadStatus(bool quiet)
    {
        PendingAction action;
        action.kind = ActionKind::ModelDownloadStatus;
        action.downloadQuiet = quiet;
        SettingsSubmitHelper::Submit(*this, std::move(action),
            quiet ? nullptr : L"正在读取下载状态…", quiet);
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

    void SettingsWindow::OnServiceControlClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitServiceToggle();
    }

    void SettingsWindow::OnServiceRestartClick(winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        SubmitServiceRestart();
    }

    void SettingsWindow::OnMediaToolsDownloadClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        std::wstring failure;
        if (!EnsureMediaToolsFolder(failure)) {
            RenderStatus(failure, true);
            return;
        }
        const omni::platform::ShellOutcome outcome =
            omni::platform::ShellService::Current().OpenPath(L"https://ffmpeg.org/download.html");
        if (!outcome.Succeeded()) {
            RenderStatus(omni::platform::ShellService::DescribeFailure(
                outcome, L"无法打开 FFmpeg 下载页"), true);
            return;
        }
        RenderStatus(L"已打开 FFmpeg 下载页。下载后把 ffmpeg.exe 与 ffprobe.exe 放进程序目录的 "
            L"tpa 文件夹，再点“重新检测”。", false);
    }

    void SettingsWindow::OnMediaToolsOpenFolderClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        std::wstring failure;
        const std::optional<std::filesystem::path> folder = EnsureMediaToolsFolder(failure);
        if (!folder) {
            RenderStatus(failure, true);
            return;
        }
        const omni::platform::ShellOutcome outcome =
            omni::platform::ShellService::Current().OpenPath(folder->wstring());
        if (!outcome.Succeeded()) {
            RenderStatus(omni::platform::ShellService::DescribeFailure(
                outcome, L"无法打开 tpa 文件夹"), true);
            return;
        }
        RenderStatus(L"已打开 tpa 文件夹。把 ffmpeg.exe 与 ffprobe.exe 放进这一层即可，"
            L"不需要 bin 子目录。", false);
    }

    void SettingsWindow::OnMediaToolsRecheckClick(
        winrt::Windows::Foundation::IInspectable const&,
        Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        // The recheck itself only refreshes the probe cache, but the user who
        // clicks it is usually standing in front of a missing drop target.  Make
        // sure it exists before the refresh sentence claims anything happened.
        std::wstring failure;
        if (!EnsureMediaToolsFolder(failure)) {
            RenderStatus(failure, true);
            return;
        }
        // Discovery is cached in the daemon for a bounded TTL, so a click does
        // not force a PATH walk; the 1 Hz strip repaints within that window.
        RenderStatus(L"正在重新检测 FFmpeg/FFprobe（后台最多约 10 秒刷新一次）…", false);
        SubmitServiceProbe();
    }

    void SettingsWindow::SubmitServiceProbe()
    {
        PendingAction action;
        action.kind = ActionKind::ServiceProbe;
        // No busy status on purpose: a poll must not disable the controls of an operation that
        // is still running, and BoundedActionQueue coalesces a pending probe in place so a
        // slow daemon costs one queued probe rather than one per tick.
        SettingsSubmitHelper::Submit(*this, std::move(action), nullptr);
    }

    void SettingsWindow::SubmitServiceToggle()
    {
        if (!implementation || implementation->serviceBusy) {
            return;
        }
        PendingAction action;
        action.kind = ActionKind::ServiceToggle;
        const bool starting = !implementation->lastServiceConnected;
        if (!SettingsSubmitHelper::Submit(*this, std::move(action),
            starting ? L"正在启动后台索引服务…" : L"正在停止后台索引服务…")) {
            return;
        }
        // Park the single button for the whole operation.  Start and stop block on a real
        // effect - a Pong, or a connection that goes away - which can take up to the
        // timeout, and a second click during that window would only race the first.
        implementation->serviceBusy = true;
        implementation->serviceBusyText = starting ? L"启动中…" : L"停止中…";
        if (ServiceControlButton() != nullptr) {
            ServiceControlButton().IsEnabled(false);
            ServiceControlButton().Content(winrt::box_value(
                winrt::hstring{ implementation->serviceBusyText }));
        }
        if (ServiceRestartButton() != nullptr) {
            ServiceRestartButton().IsEnabled(false);
        }
    }

    void SettingsWindow::SubmitServiceRestart()
    {
        if (!implementation || implementation->serviceBusy
            || !implementation->lastServiceConnected) {
            return;
        }
        PendingAction action;
        action.kind = ActionKind::ServiceRestart;
        if (!SettingsSubmitHelper::Submit(*this, std::move(action),
            L"正在重启后台索引服务…")) {
            return;
        }
        implementation->serviceBusy = true;
        implementation->serviceBusyText = L"重启中…";
        if (ServiceControlButton() != nullptr) {
            ServiceControlButton().IsEnabled(false);
        }
        if (ServiceRestartButton() != nullptr) {
            ServiceRestartButton().IsEnabled(false);
            ServiceRestartButton().Content(winrt::box_value(
                winrt::hstring{ implementation->serviceBusyText }));
        }
    }

    std::int64_t SettingsWindow::SelectedRootId()
    {
        auto item = RootList().SelectedItem().try_as<winrt::OmniRepere::RootSettingsItem>();
        return item ? item.RootId() : 0;
    }

    void SettingsWindow::RenderOnboarding(std::size_t rootCount, std::wstring const& state)
    {
        if (!implementation || OnboardingCard() == nullptr) {
            return;
        }
        const bool visible = insights::ShouldOfferOnboarding(state, rootCount)
            && !implementation->onboardingSessionHidden;
        OnboardingCard().Visibility(visible
            ? Microsoft::UI::Xaml::Visibility::Visible
            : Microsoft::UI::Xaml::Visibility::Collapsed);
    }

    void SettingsWindow::RenderRoots(std::vector<omni::ipc::RootInfo> const& roots)
    {
        implementation->rootItems.Clear();
        std::vector<std::wstring> paths;
        std::vector<bool> enabled;
        paths.reserve(roots.size());
        enabled.reserve(roots.size());
        for (omni::ipc::RootInfo const& root : roots) {
            paths.push_back(root.path);
            enabled.push_back(root.enabled);
            auto item = winrt::make<implementation::RootSettingsItem>();
            item.RootId(root.id);
            //  Label and Path are the two fields the template paints; both must read as the
            //  drive letter the user navigates by.  paths keeps root.path raw for the signature
            //  and RootId matching below.
            item.Label(root.label.empty()
                ? omni::platform::network::DisplayPathForUnc(root.path) : root.label);
            item.Path(omni::platform::network::DisplayPathForUnc(root.path));
            item.Enabled(root.enabled);
            item.Status(root.enabled ? L"已启用" : L"已暂停");
            implementation->rootItems.Append(item);
        }
        implementation->lastRootSignature = insights::RootSetSignature(paths, enabled);
        // A successful paint is the retry budget's reset: whatever the probe saw before this
        // response landed no longer describes the rows on screen.
        implementation->rootsReloadAttempts = 0;
    }

    void SettingsWindow::RenderStatus(std::wstring const& status, bool isError)
    {
        if (StatusText() == nullptr) {
            return;
        }
        if (status.empty()) {
            StatusText().Text(winrt::hstring{});
            StatusText().Foreground(LampBrush(StatusNeutral));
            return;
        }
        StatusText().Foreground(LampBrush(isError ? StatusFailure : StatusNeutral));
        StatusText().Text(winrt::hstring{ status });
    }

    // Paints lamp, progress line and the three service buttons from one snapshot.
    //
    // The strip deliberately never touches StatusText: the progress line answers "is the index
    // service alive and how far is it", the action line answers "what happened to the last thing
    // you clicked", and a per second refresh must not be able to swallow the second one.
    void SettingsWindow::RenderServiceState(ServiceSnapshot const& snapshot)
    {
        if (ServiceDot() == nullptr || IndexProgressText() == nullptr) {
            return;
        }
        const bool wasConnected = implementation && implementation->lastServiceConnected;
        ServiceDot().Fill(LampBrush(snapshot.connected ? LampGreen : LampRed));
        if (implementation) {
            implementation->lastServiceConnected = snapshot.connected;
        }
        // The media card reads the same observation as the lamp above: one probe,
        // one truth, so FFmpeg can never be reported green against a dead daemon.
        RenderMediaToolsState(snapshot);
        // A load that raced the backend's startup leaves a transport failure in the action
        // line.  The green lamp then contradicts it forever, because the one second probe
        // deliberately never repaints StatusText.  Clear only a transport sentence, and only
        // on the transition to connected, so a real action error is never swallowed.
        if (snapshot.connected && !wasConnected && StatusText() != nullptr) {
            const winrt::hstring current = StatusText().Text();
            const std::wstring text{ current.c_str(), current.size() };
            if (text.rfind(L"daemon ", 0) == 0) {
                RenderStatus(std::wstring{}, false);
            }
        }
        // A reconnect is exactly the event that can make the rows and the probe agree again,
        // so it refunds the automatic reload budget as well.
        if (snapshot.connected && !wasConnected && implementation) {
            implementation->rootsReloadAttempts = 0;
        }

        // The wording lives in insights/ServiceStatusLine.h so LogicProbe can verify every
        // branch without a window; this method only paints the result.  Light and heavy work
        // are two independent fractions: the census line must never be capped by the
        // deep-analysis backlog, and each line keeps its own denominator (KI-2026-11-08).
        const std::wstring light = insights::ServiceLightProgressLine(
            snapshot.connected,
            snapshot.counts,
            snapshot.indexedFiles,
            snapshot.expectedFiles,
            snapshot.skippedFiles,
            snapshot.pendingChanges,
            snapshot.paused,
            snapshot.censusPending,
            snapshot.censusSettled);
        // KI-2026-11-14-01: the idle policy is a state, not an action.  Only a connected
        // daemon with idle-only enabled has something to say; every other combination
        // leaves the existing line untouched.
        std::wstring progress = light;
        std::wstring idleNote;
        if (snapshot.connected && snapshot.idleOnly) {
            if (!snapshot.idleWait) {
                idleNote = L"空闲索引已启用";
            }
            else if (snapshot.cpuBusyPercent.has_value()) {
                idleNote = L"空闲索引等待（CPU "
                    + std::to_wstring(static_cast<unsigned>(*snapshot.cpuBusyPercent))
                    + L"%）";
            }
            else {
                idleNote = L"空闲索引等待系统空闲";
            }
            progress += L" · " + idleNote;
        }
        IndexProgressText().Text(winrt::hstring{ progress });
        // Each lane owns a bar drawn from the same pure fraction as its sentence, so the
        // two percentages cannot drift apart and a lane with no honest denominator has no
        // bar at all.  This is the visual half of "light and heavy progress are separate".
        if (LightProgressBar() != nullptr) {
            const std::optional<unsigned long long> percent =
                insights::ServiceLightProgressPercent(
                    snapshot.connected,
                    snapshot.counts,
                    snapshot.indexedFiles,
                    snapshot.expectedFiles,
                    snapshot.skippedFiles,
                    snapshot.pendingChanges,
                    snapshot.censusPending,
                    snapshot.censusSettled);
            LightProgressBar().Value(percent ? static_cast<double>(*percent) : 0.0);
            LightProgressBar().Visibility(percent
                ? Microsoft::UI::Xaml::Visibility::Visible
                : Microsoft::UI::Xaml::Visibility::Collapsed);
        }
        if (HeavyProgressText() != nullptr) {
            const std::wstring heavy = insights::ServiceHeavyProgressLine(
                snapshot.connected,
                snapshot.counts,
                snapshot.heavyDone,
                snapshot.heavyPending,
                snapshot.heavyInFlight,
                snapshot.heavyPendingSaturated,
                snapshot.heavyDoneSaturated,
                snapshot.heavyEnabled);
            HeavyProgressText().Text(winrt::hstring{ heavy });
            const std::optional<unsigned long long> percent =
                insights::ServiceHeavyProgressPercent(
                    snapshot.connected,
                    snapshot.counts,
                    snapshot.heavyDone,
                    snapshot.heavyPending,
                    snapshot.heavyInFlight,
                    snapshot.heavyPendingSaturated,
                    snapshot.heavyDoneSaturated);
            if (HeavyLanePanel() != nullptr) {
                HeavyLanePanel().Visibility(heavy.empty()
                    ? Microsoft::UI::Xaml::Visibility::Collapsed
                    : Microsoft::UI::Xaml::Visibility::Visible);
            }
            if (HeavyProgressBar() != nullptr) {
                HeavyProgressBar().Value(percent ? static_cast<double>(*percent) : 0.0);
                HeavyProgressBar().Visibility(percent
                    ? Microsoft::UI::Xaml::Visibility::Visible
                    : Microsoft::UI::Xaml::Visibility::Collapsed);
            }
        }
        // SetToolTip rather than the XAML attached-property read: the projection exposes the
        // attached property only as Get/Set, and a null value is how the tip gets cleared again
        // once a failure reason turns into a healthy line.
        // Keep the service detail and fold in the idle state, so hovering the line
        // explains why ingest is holding back instead of only naming the version.
        std::wstring tooltip = snapshot.detail;
        if (!idleNote.empty()) {
            if (!tooltip.empty()) {
                tooltip += L"\n";
            }
            tooltip += idleNote;
        }
        winrt::Windows::Foundation::IInspectable const tip = tooltip.empty()
            ? nullptr : winrt::box_value(winrt::hstring{ tooltip });
        Microsoft::UI::Xaml::Controls::ToolTipService::SetToolTip(IndexProgressText(), tip);

        // The rows are painted from the initial Load and from mutation replies; the probe is
        // the only observer that keeps running afterwards.  An initial Load can land before
        // the daemon registers the configured roots and paint an empty list, so a probe that
        // sees a different root signature asks for one reload.  RenderRoots records the
        // signature, which stops this at the next tick once the reload lands; the cooldown
        // keeps a daemon that refuses the Load from turning the poll into a request storm, and
        // the attempt budget stops a daemon whose two answers can never agree.
        if (implementation && snapshot.connected && snapshot.counts
            && snapshot.rootSignature != implementation->lastRootSignature) {
            const auto now = std::chrono::steady_clock::now();
            if (implementation->lastRootsReload == std::chrono::steady_clock::time_point{}
                || now - implementation->lastRootsReload >= std::chrono::seconds(2)) {
                if (implementation->rootsReloadAttempts < MaxRootsReloadAttempts) {
                    ++implementation->rootsReloadAttempts;
                    implementation->lastRootsReload = now;
                    SubmitRootsReload();
                }
            }
        }

        // One button, two meanings.  `serviceBusy` wins over the lamp so a second click
        // cannot race the worker that is already waiting on the endpoint.
        if (ServiceControlButton() != nullptr) {
            const bool busy = implementation && implementation->serviceBusy;
            const std::wstring text = insights::ServiceControlText(
                snapshot.connected, busy, implementation->serviceBusyText);
            ServiceControlButton().Content(winrt::box_value(winrt::hstring{ text }));
            ServiceControlButton().IsEnabled(!busy);
        }
        if (ServiceRestartButton() != nullptr) {
            const bool busy = implementation && implementation->serviceBusy;
            const bool connected = snapshot.connected;
            ServiceRestartButton().Visibility(connected
                ? Microsoft::UI::Xaml::Visibility::Visible
                : Microsoft::UI::Xaml::Visibility::Collapsed);
            ServiceRestartButton().IsEnabled(connected && !busy);
            if (!busy) {
                ServiceRestartButton().Content(winrt::box_value(winrt::hstring{ L"重启服务" }));
            }
        }
    }

    void SettingsWindow::RenderMediaToolsState(ServiceSnapshot const& snapshot)
    {
        if (implementation) {
            implementation->mediaToolsKnown = snapshot.mediaToolsKnown;
            implementation->ffmpegAvailable = snapshot.ffmpegAvailable;
            implementation->ffprobeAvailable = snapshot.ffprobeAvailable;
        }
        auto dot = MediaToolsDot();
        auto status = MediaToolsStatusText();
        if (dot == nullptr || status == nullptr) {
            // A Pivot builds non-selected item content lazily.  A probe that lands
            // before the Advanced tab exists must not leave the placeholder
            // sentence on screen forever, so resolve the two elements from the
            // page namescope by name and paint the observation anyway.
            if (auto content = Content().try_as<Microsoft::UI::Xaml::FrameworkElement>()) {
                if (dot == nullptr) {
                    dot = content.FindName(L"MediaToolsDot").try_as<decltype(dot)>();
                }
                if (status == nullptr) {
                    status = content.FindName(L"MediaToolsStatusText").try_as<decltype(status)>();
                }
            }
        }
        if (dot == nullptr || status == nullptr) {
            return;
        }
        Windows::UI::Color colour = StatusNeutral;
        std::wstring text;
        if (!snapshot.mediaToolsKnown) {
            text = L"后台尚未报告 FFmpeg/FFprobe 状态（服务未连接或版本过旧）。";
        }
        else {
            auto const lane = [](wchar_t const* name, bool available,
                                  std::wstring const& path) {
                std::wstring line{ name };
                if (!available) {
                    return line + L"：未找到";
                }
                line += L"：已找到";
                if (!path.empty()) {
                    line += L" · " + path;
                }
                return line;
            };
            text = lane(L"FFmpeg", snapshot.ffmpegAvailable, snapshot.ffmpegPath);
            text += L"\n";
            text += lane(L"FFprobe", snapshot.ffprobeAvailable, snapshot.ffprobePath);
            if (snapshot.ffmpegAvailable && snapshot.ffprobeAvailable) {
                colour = LampGreen;
            }
            else if (snapshot.ffmpegAvailable || snapshot.ffprobeAvailable) {
                colour = LampAmber;
            }
            else {
                colour = LampRed;
            }
        }
        dot.Fill(LampBrush(colour));
        status.Text(winrt::hstring{ text });
    }

    void SettingsWindow::RenderModelStatus(std::vector<omni::ipc::ModelLane> const& lanes,
                                           std::wstring const& failure)
    {
        if (ModelStatusPanel() == nullptr || ModelStatusSummaryText() == nullptr) {
            return;
        }
        auto panel = ModelStatusPanel();
        panel.Children().Clear();
        if (!failure.empty()) {
            // A daemon that did not answer is not a daemon with six missing models.  The page
            // must not paint six red dots over a transport failure.
            ModelStatusSummaryText().Text(
                winrt::hstring{ L"后台没有回答模型状态：" + failure });
            return;
        }
        // Dependency prompts and pack headers read the last good answer on the UI
        // thread; a failed query keeps the previous truth instead of blanking it.
        if (implementation) {
            implementation->modelLanes = lanes;
        }
        auto nameFor = [](std::wstring const& key) -> std::wstring {
            if (key == L"bge") return L"文本向量";
            if (key == L"ocr") return L"OCR";
            if (key == L"det") return L"目标检测";
            if (key == L"clip") return L"CLIP 语义";
            if (key == L"vlm") return L"图片/视频描述";
            if (key == L"asr") return L"语音识别";
            return key;
        };
        for (auto const& lane : lanes) {
            Windows::UI::Color colour = LampGreen;
            std::wstring state = L"已就绪";
            if (!lane.enabled) {
                colour = StatusNeutral;
                state = L"未启用";
            }
            else if (!lane.ready) {
                colour = LampRed;
                state = L"未就绪";
            }
            auto row = Microsoft::UI::Xaml::Controls::StackPanel();
            row.Orientation(Microsoft::UI::Xaml::Controls::Orientation::Horizontal);
            row.Spacing(8);
            auto dot = Microsoft::UI::Xaml::Shapes::Ellipse();
            dot.Width(10);
            dot.Height(10);
            dot.Fill(LampBrush(colour));
            auto text = Microsoft::UI::Xaml::Controls::TextBlock();
            text.Text(winrt::hstring{ nameFor(lane.name) + L"：" + state
                + (lane.detail.empty() ? L"" : L" · " + lane.detail) });
            text.VerticalAlignment(Microsoft::UI::Xaml::VerticalAlignment::Center);
            text.TextWrapping(Microsoft::UI::Xaml::TextWrapping::Wrap);
            row.Children().Append(dot);
            row.Children().Append(text);
            panel.Children().Append(row);
        }
        // The tally is derived from the same ready/enabled bytes the lamps read, so the
        // sentence and the colours cannot drift apart.  insights::FormatModelLaneSummary
        // owns the wording and the denominator; LogicProbe pins both.
        ModelStatusSummaryText().Text(
            winrt::hstring{ omni::insights::FormatModelLaneSummary(lanes) });
    }

    void SettingsWindow::RenderDownloadRows(
        std::vector<omni::ipc::ModelDownloadRow> const& rows, std::wstring const& failure)
    {
        if (ModelDownloadPanel() == nullptr || ModelDownloadSummaryText() == nullptr) {
            return;
        }
        auto panel = ModelDownloadPanel();
        panel.Children().Clear();
        if (!failure.empty()) {
            // A transport failure is not "17 artifacts failed"; the summary says the
            // question could not be answered, and the probe stops asking until the next
            // explicit refresh.
            ModelDownloadSummaryText().Text(
                winrt::hstring{ L"后台没有回答下载状态：" + failure });
            // Nothing was measured, so nothing may still look measured: a bar frozen at
            // the last poll would read as a stalled download.
            if (ModelDownloadOverallProgressBar() != nullptr) {
                ModelDownloadOverallProgressBar().Visibility(
                    Microsoft::UI::Xaml::Visibility::Collapsed);
            }
            if (implementation) {
                std::lock_guard lock{ implementation->mutex };
                implementation->downloadActive = false;
            }
            return;
        }
        // Convert the wire projection into the header's row type so every string and
        // percent rule comes from one audited place.  The enum is converted by switch:
        // an ordinal this build does not know must not be silently treated as Done.
        std::vector<insights::ModelDownloadRow> view;
        view.reserve(rows.size());
        bool active = false;
        for (auto const& row : rows) {
            insights::ModelDownloadRow converted;
            converted.id = row.id;
            switch (row.state) {
            case omni::ipc::ModelDownloadState::Queued:
                converted.state = insights::DownloadState::Queued;
                break;
            case omni::ipc::ModelDownloadState::Downloading:
                converted.state = insights::DownloadState::Downloading;
                break;
            case omni::ipc::ModelDownloadState::Verifying:
                converted.state = insights::DownloadState::Verifying;
                break;
            case omni::ipc::ModelDownloadState::Done:
                converted.state = insights::DownloadState::Done;
                break;
            case omni::ipc::ModelDownloadState::Failed:
                converted.state = insights::DownloadState::Failed;
                break;
            case omni::ipc::ModelDownloadState::Cancelled:
                converted.state = insights::DownloadState::Cancelled;
                break;
            case omni::ipc::ModelDownloadState::Missing:
                converted.state = insights::DownloadState::Missing;
                break;
            default:
                converted.state = insights::DownloadState::Failed;
                converted.message = L"后台返回了未知下载状态";
                break;
            }
            converted.done = row.done;
            converted.total = row.total;
            converted.resumeBytes = row.resumeBytes;
            converted.message = row.message;
            if (insights::IsDownloadActive(converted.state)) {
                active = true;
            }
            view.push_back(std::move(converted));
        }
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        for (insights::ModelDownloadRow const& row : view) {
            // Four columns: identity, this row's own progress bar, status text, actions.
            // Both text columns share the remaining width as star columns so a long
            // failure message wraps instead of pushing the buttons off the panel, and the
            // bar has a fixed track so rows do not jiggle while states change.
            auto line = Microsoft::UI::Xaml::Controls::Grid();
            constexpr Microsoft::UI::Xaml::GridUnitType units[]{
                Microsoft::UI::Xaml::GridUnitType::Star,
                Microsoft::UI::Xaml::GridUnitType::Pixel,
                Microsoft::UI::Xaml::GridUnitType::Star,
                Microsoft::UI::Xaml::GridUnitType::Auto,
            };
            constexpr double widths[]{ 1.0, 170.0, 1.0, 0.0 };
            for (std::size_t column = 0; column < std::size(units); ++column) {
                auto definition = Microsoft::UI::Xaml::Controls::ColumnDefinition();
                definition.Width(Microsoft::UI::Xaml::GridLength{ widths[column], units[column] });
                line.ColumnDefinitions().Append(definition);
            }
            auto text = Microsoft::UI::Xaml::Controls::TextBlock();
            text.Text(winrt::hstring{ insights::DownloadRowTitle(row) });
            text.VerticalAlignment(Microsoft::UI::Xaml::VerticalAlignment::Center);
            text.TextTrimming(Microsoft::UI::Xaml::TextTrimming::CharacterEllipsis);
            Microsoft::UI::Xaml::Controls::Grid::SetColumn(text, 0);
            line.Children().Append(text);
            // A row with no declared size has nothing to measure, so it shows text only;
            // everything else gets a bar even at zero, which is how a queued artifact and
            // a finished one stay visible side by side.
            if (insights::DownloadRowSize(row) != 0) {
                auto bar = Microsoft::UI::Xaml::Controls::ProgressBar();
                bar.Minimum(0.0);
                bar.Maximum(100.0);
                bar.Width(170.0);
                bar.Height(14.0);
                bar.VerticalAlignment(Microsoft::UI::Xaml::VerticalAlignment::Center);
                bar.Value(static_cast<double>(insights::DownloadRowPermille(row)) / 10.0);
                Microsoft::UI::Xaml::Controls::Grid::SetColumn(bar, 1);
                line.Children().Append(bar);
            }
            auto status = Microsoft::UI::Xaml::Controls::TextBlock();
            status.Text(winrt::hstring{ insights::DownloadRowStatus(row) });
            status.VerticalAlignment(Microsoft::UI::Xaml::VerticalAlignment::Center);
            status.TextWrapping(Microsoft::UI::Xaml::TextWrapping::Wrap);
            Microsoft::UI::Xaml::Controls::Grid::SetColumn(status, 2);
            line.Children().Append(status);
            auto actions = Microsoft::UI::Xaml::Controls::StackPanel();
            actions.Orientation(Microsoft::UI::Xaml::Controls::Orientation::Horizontal);
            actions.Spacing(6);
            Microsoft::UI::Xaml::Controls::Grid::SetColumn(actions, 3);
            if (wchar_t const* retry = insights::DownloadRowActionLabel(row.state);
                retry != nullptr && retry[0] != L'\0')
            {
                auto again = Microsoft::UI::Xaml::Controls::Button();
                again.Content(winrt::box_value(winrt::hstring{ retry }));
                again.Tag(winrt::box_value(winrt::hstring{ row.id }));
                const std::wstring id = row.id;
                again.Click([weak, id](winrt::Windows::Foundation::IInspectable const&,
                    Microsoft::UI::Xaml::RoutedEventArgs const&) {
                    if (auto window = weak.get()) {
                        window->SubmitModelArtifactDownload(id);
                    }
                });
                actions.Children().Append(again);
            }
            if (insights::IsDownloadActive(row.state)) {
                auto cancel = Microsoft::UI::Xaml::Controls::Button();
                cancel.Content(winrt::box_value(winrt::hstring{ L"取消" }));
                cancel.Tag(winrt::box_value(winrt::hstring{ row.id }));
                const std::wstring id = row.id;
                cancel.Click([weak, id](winrt::Windows::Foundation::IInspectable const&,
                    Microsoft::UI::Xaml::RoutedEventArgs const&) {
                    if (auto window = weak.get()) {
                        window->SubmitModelDownloadCancel({ id });
                    }
                });
                actions.Children().Append(cancel);
            }
            if (actions.Children().Size() != 0) {
                line.Children().Append(actions);
            }
            panel.Children().Append(line);
        }
        ModelDownloadSummaryText().Text(winrt::hstring{ insights::FormatDownloadSummary(view) });
        // One byte-weighted bar for the batch, and the button states what pressing it
        // would do right now: a user who never scrolls the list still sees how far the
        // whole download has to go.
        if (ModelDownloadAllButton() != nullptr) {
            ModelDownloadAllButton().Content(winrt::box_value(winrt::hstring{
                insights::FormatDownloadButtonLabel(view) }));
        }
        if (ModelDownloadOverallProgressBar() != nullptr) {
            const std::uint64_t batchTotal = insights::TotalDownloadBytes(view).total;
            const bool show = batchTotal != 0;
            ModelDownloadOverallProgressBar().Visibility(show
                ? Microsoft::UI::Xaml::Visibility::Visible
                : Microsoft::UI::Xaml::Visibility::Collapsed);
            if (show) {
                ModelDownloadOverallProgressBar().Value(
                    static_cast<double>(insights::DownloadBatchPermille(view)) / 10.0);
            }
        }
        if (implementation) {
            std::lock_guard lock{ implementation->mutex };
            implementation->downloadActive = active;
            implementation->downloadView = view;
        }
        RenderModelPacks(view);
    }

    std::vector<insights::ModelDownloadRow> SettingsWindow::DownloadViewSnapshot()
    {
        if (!implementation) {
            return {};
        }
        std::lock_guard lock{ implementation->mutex };
        return implementation->downloadView;
    }

    bool SettingsWindow::PackFeatureEnabled(std::wstring const& packId)
    {
        const insights::ModelPack* pack = insights::FindPack(packId);
        if (pack == nullptr) {
            return true;
        }
        // bge and ocr are the core retrieval lanes: there is no switch to turn them
        // off, so a download for them never needs a "also enable" prompt.
        const std::wstring_view lane{ pack->lane };
        if (lane == L"bge" || lane == L"ocr") {
            return true;
        }
        auto master = AnalysisMasterToggle();
        if (!master || !master.IsOn()) {
            return false;
        }
        if (lane == L"vlm") {
            auto toggle = AnalysisLlmToggle();
            return toggle && toggle.IsOn();
        }
        if (lane == L"clip") {
            auto toggle = AnalysisClipToggle();
            return toggle && toggle.IsOn();
        }
        if (lane == L"det") {
            auto toggle = AnalysisConceptsToggle();
            return toggle && toggle.IsOn();
        }
        if (lane == L"asr") {
            auto box = AnalysisAsrBox();
            if (!box) {
                return false;
            }
            const std::optional<std::uint64_t> seconds =
                insights::ParseVideoAsrSeconds(std::wstring{ box.Text().c_str() });
            return seconds.has_value() && *seconds != 0;
        }
        return true;
    }

    void SettingsWindow::EnablePackFeature(std::wstring const& packId)
    {
        const insights::ModelPack* pack = insights::FindPack(packId);
        if (pack == nullptr || !implementation) {
            return;
        }
        bool l2 = AnalysisLlmToggle() && AnalysisLlmToggle().IsOn();
        bool l2Clip = AnalysisClipToggle() && AnalysisClipToggle().IsOn();
        bool videoFrames = AnalysisVideoFramesToggle() && AnalysisVideoFramesToggle().IsOn();
        const std::optional<std::uint64_t> parsed =
            AnalysisAsrBox()
                ? insights::ParseVideoAsrSeconds(std::wstring{ AnalysisAsrBox().Text().c_str() })
                : std::nullopt;
        std::uint64_t seconds = parsed.value_or(0);
        bool concepts = AnalysisConceptsToggle() && AnalysisConceptsToggle().IsOn();
        const std::wstring_view lane{ pack->lane };
        if (lane == L"vlm") {
            l2 = true;
        }
        else if (lane == L"clip") {
            l2Clip = true;
        }
        else if (lane == L"det") {
            concepts = true;
        }
        else if (lane == L"asr") {
            // ASR's on value is a duration; 600 s is the shipped default window and the
            // dialog says so before the user agrees.
            seconds = insights::DefaultVideoAsrSeconds;
            if (auto box = AnalysisAsrBox()) {
                box.Text(winrt::hstring{ std::to_wstring(seconds) });
            }
        }
        if (auto master = AnalysisMasterToggle()) {
            master.IsOn(true);
        }
        SubmitSetAnalysisLanesPolicy(l2, l2Clip, videoFrames, seconds, concepts,
            AnalysisIdleOnlyToggle() && AnalysisIdleOnlyToggle().IsOn());
    }

    void SettingsWindow::RenderModelPacks(std::vector<insights::ModelDownloadRow> const& rows)
    {
        if (ModelPackPanel() == nullptr) {
            return;
        }
        auto panel = ModelPackPanel();
        panel.Children().Clear();
        const winrt::weak_ref<SettingsWindow> weak = get_weak();
        for (std::size_t index = 0; index < insights::ModelPackCount; ++index) {
            insights::ModelPack const& pack = insights::ModelDownloadPacks[index];
            const insights::PackStatus status = insights::SummarisePack(pack, rows);
            auto line = Microsoft::UI::Xaml::Controls::Grid();
            constexpr Microsoft::UI::Xaml::GridUnitType units[]{
                Microsoft::UI::Xaml::GridUnitType::Star,
                Microsoft::UI::Xaml::GridUnitType::Pixel,
                Microsoft::UI::Xaml::GridUnitType::Auto,
            };
            constexpr double widths[]{ 1.0, 170.0, 0.0 };
            for (std::size_t column = 0; column < std::size(units); ++column) {
                auto definition = Microsoft::UI::Xaml::Controls::ColumnDefinition();
                definition.Width(Microsoft::UI::Xaml::GridLength{ widths[column], units[column] });
                line.ColumnDefinitions().Append(definition);
            }
            auto title = Microsoft::UI::Xaml::Controls::TextBlock();
            title.Text(winrt::hstring{ insights::FormatPackTitle(pack, rows) });
            title.VerticalAlignment(Microsoft::UI::Xaml::VerticalAlignment::Center);
            title.TextWrapping(Microsoft::UI::Xaml::TextWrapping::Wrap);
            title.TextTrimming(Microsoft::UI::Xaml::TextTrimming::CharacterEllipsis);
            title.MaxLines(2);
            line.Children().Append(title);

            auto bar = Microsoft::UI::Xaml::Controls::ProgressBar();
            bar.Minimum(0.0);
            bar.Maximum(100.0);
            bar.Width(170.0);
            bar.Height(14.0);
            bar.VerticalAlignment(Microsoft::UI::Xaml::VerticalAlignment::Center);
            bar.Value(static_cast<double>(insights::PackProgressPermille(pack, rows)) / 10.0);
            Microsoft::UI::Xaml::Controls::Grid::SetColumn(bar, 1);
            line.Children().Append(bar);

            auto button = Microsoft::UI::Xaml::Controls::Button();
            button.Content(winrt::box_value(winrt::hstring{
                insights::FormatPackButtonLabel(pack, rows) }));
            button.IsEnabled(!status.active && !status.complete);
            Microsoft::UI::Xaml::Controls::Grid::SetColumn(button, 2);
            const std::wstring packId{ pack.id };
            button.Click([weak, packId](winrt::Windows::Foundation::IInspectable const&,
                Microsoft::UI::Xaml::RoutedEventArgs const&) {
                if (auto window = weak.get()) {
                    window->SubmitModelDownloadPack(packId);
                }
            });
            line.Children().Append(button);
            panel.Children().Append(line);
        }
    }

    void SettingsWindow::BuildModelLinks()
    {
        if (ModelLinksPanel() == nullptr) {
            return;
        }
        // One row per artifact the shipped configuration actually uses.  The catalog lives
        // here rather than in XAML so the page does not carry eleven near-identical blocks and
        // LogicProbe can reason about the same list.  The product never downloads anything:
        // each button hands the official page to the system browser.
        struct ModelLink
        {
            wchar_t const* display;
            wchar_t const* url;
            wchar_t const* automationId;
        };
        constexpr ModelLink catalog[]{
            { L"multilingual-e5-small · 文本向量（多语言，100 语言）· MIT · int8 118.3 MB",
              L"https://hf-mirror.com/Xenova/multilingual-e5-small", L"ModelLinkBge" },
            { L"silero-vad-v5 · 语音端点检测 · MIT · 2.1 MB",
              L"https://hf-mirror.com/onnx-community/silero-vad", L"ModelLinkSilero" },
            { L"dolphin-base-ctc 多语种 int8 · 语音识别 · Apache-2.0 · 98.9 MB",
              L"https://github.com/k2-fsa/sherpa-onnx/releases", L"ModelLinkDolphin" },
            { L"sherpa-onnx 1.13.7 · ASR 运行时 · Apache-2.0",
              L"https://github.com/k2-fsa/sherpa-onnx/releases/tag/v1.13.7", L"ModelLinkSherpa" },
            { L"PP-OCRv4 mobile det+rec+cls · OCR · Apache-2.0 · 14.9 MB",
              L"https://github.com/PaddlePaddle/PaddleOCR", L"ModelLinkOcr" },
            { L"PicoDet-S 416 · 目标检测 · Apache-2.0 · 4.6 MB",
              L"https://paddledet.bj.bcebos.com/deploy/third_engine/picodet_s_416_lcnet_postprocessed.onnx",
              L"ModelLinkPicodet" },
            { L"M-CLIP 文本塔 · CLIP 查询 · Apache-2.0 · int8 131.0 MB",
              L"https://huggingface.co/sentence-transformers/clip-ViT-B-32-multilingual-v1",
              L"ModelLinkClipText" },
            { L"CLIP ViT-B/32 vision · CLIP 图像 · MIT · 335.2 MB",
              L"https://huggingface.co/Xenova/clip-vit-base-patch32", L"ModelLinkClipVision" },
            { L"Qwen3.5-0.8B Q4_K_M + mmproj Q8 · 图片/视频描述（默认）· Apache-2.0 · 616.1 MB",
              L"https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF", L"ModelLinkVlmQ4" },
            { L"llama.cpp llama-server · VLM 宿主运行时 · MIT",
              L"https://github.com/ggml-org/llama.cpp/releases", L"ModelLinkLlamaCpp" },
        };
        ModelLinksPanel().Children().Clear();
        for (auto const& entry : catalog) {
            auto button = Microsoft::UI::Xaml::Controls::Button();
            button.Content(winrt::box_value(winrt::hstring{ entry.display }));
            button.Tag(winrt::box_value(winrt::hstring{ entry.url }));
            button.HorizontalAlignment(Microsoft::UI::Xaml::HorizontalAlignment::Stretch);
            button.HorizontalContentAlignment(
                Microsoft::UI::Xaml::HorizontalAlignment::Left);
            Microsoft::UI::Xaml::Automation::AutomationProperties::SetAutomationId(
                button, entry.automationId);
            Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
                button, entry.display);
            button.Click([this](winrt::Windows::Foundation::IInspectable const& sender,
                                Microsoft::UI::Xaml::RoutedEventArgs const&) {
                auto source = sender.try_as<Microsoft::UI::Xaml::Controls::Button>();
                if (!source) {
                    return;
                }
                const winrt::hstring url =
                    winrt::unbox_value_or<winrt::hstring>(source.Tag(), winrt::hstring{});
                if (url.empty()) {
                    return;
                }
                const omni::platform::ShellOutcome outcome =
                    omni::platform::ShellService::Current().OpenPath(
                        std::wstring{ url.c_str() });
                if (!outcome.Succeeded()) {
                    RenderStatus(omni::platform::ShellService::DescribeFailure(outcome,
                        L"无法打开模型下载页"), true);
                }
            });
            ModelLinksPanel().Children().Append(button);
        }
    }

    void SettingsWindow::SetBusy(bool busy)
    {
        // The service button is intentionally absent: its enabled state is a function of the
        // connection, and disabling it here would leave a dead service with no way back.
        // SubmitServiceToggle() parks it for the duration of its own action instead.
        AddRootButton().IsEnabled(!busy);
        BrowseRootButton().IsEnabled(!busy);
        BrowseExcludeButton().IsEnabled(!busy);
        RefreshButton().IsEnabled(!busy);
        SaveExcludesButton().IsEnabled(!busy);
        SaveHotkeyButton().IsEnabled(!busy);
        ResetHotkeyButton().IsEnabled(!busy);
        SavePreferencesButton().IsEnabled(!busy);
        TerminalCombo().IsEnabled(!busy);
        ThemeCombo().IsEnabled(!busy);
        DensityCombo().IsEnabled(!busy);
        PreviewDefaultToggle().IsEnabled(!busy);
        PreviewRememberToggle().IsEnabled(!busy);
        PreviewHoverDelayCombo().IsEnabled(!busy);
        BlurHideToggle().IsEnabled(!busy);
        InvokeSelectAllToggle().IsEnabled(!busy);
        FuzzySearchToggle().IsEnabled(!busy);
        SemanticSearchToggle().IsEnabled(!busy);
        ReducedMotionToggle().IsEnabled(!busy);
        HistoryToggle().IsEnabled(!busy);
        HistoryRetentionCombo().IsEnabled(!busy);
        ClearHistoryButton().IsEnabled(!busy);
        IndexModeCombo().IsEnabled(!busy);
        IncludeHiddenToggle().IsEnabled(!busy);
        GlobalIndexButton().IsEnabled(!busy);
        ClearPreviewCacheButton().IsEnabled(!busy);
        DiagnosticsButton().IsEnabled(!busy);
        ExportDiagnosticsButton().IsEnabled(!busy);
        RebuildIndexButton().IsEnabled(!busy);
        AnalysisMasterToggle().IsEnabled(!busy);
        // Idle-only indexing is independent of the analysis master: it must stay
        // reachable while deep analysis is off, and it only follows the busy flag.
        AnalysisIdleOnlyToggle().IsEnabled(!busy);
        // Children follow both flags: a busy window parks them, and an off master keeps
        // them parked after the worker releases the panel.
        const bool lanesEditable = !busy && AnalysisMasterToggle().IsOn();
        AnalysisLlmToggle().IsEnabled(lanesEditable);
        AnalysisClipToggle().IsEnabled(lanesEditable);
        AnalysisVideoFramesToggle().IsEnabled(lanesEditable);
        AnalysisAsrBox().IsEnabled(lanesEditable);
        // The prompt is text, not a lane, so it stays editable while the master is off: the
        // user may prepare a wording and commit it together with the lanes later.  A busy
        // window still parks it, because a submit is in flight.
        AnalysisCaptionPromptBox().IsEnabled(!busy);
        AnalysisConceptsToggle().IsEnabled(lanesEditable);
        SaveAnalysisLanesButton().IsEnabled(!busy);
        SaveAnalysisPromptButton().IsEnabled(!busy);
        // The llama.cpp panel is runtime state, so a busy window parks it exactly like the
        // other commit buttons: a second click while a save is in flight would describe a
        // panel that the worker is already rewriting.
        VlmThreadsBox().IsEnabled(!busy);
        VlmCtxTokensBox().IsEnabled(!busy);
        VlmMaxNewTokensBox().IsEnabled(!busy);
        VlmImageSideBox().IsEnabled(!busy);
        VlmServerPathBox().IsEnabled(!busy);
        SaveVlmSettingsButton().IsEnabled(!busy);
        RefreshModelStatusButton().IsEnabled(!busy);
        ModelDownloadSourceCombo().IsEnabled(!busy);
        // Goes through the same helper as the selection handler: the mirror box is parked
        // for ModelScope whatever the busy flag says, and neither caller may un-park the
        // other's decision.
        RefreshMirrorBoxAvailability();
        ModelDownloadAllButton().IsEnabled(!busy);
        ModelDownloadRefreshButton().IsEnabled(!busy);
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
        if (name == L"StatusBar") {
            StatusBar(target.as<Microsoft::UI::Xaml::Controls::Border>());
        }
        else if (name == L"ServiceDot") {
            ServiceDot(target.as<Microsoft::UI::Xaml::Shapes::Ellipse>());
        }
        else if (name == L"StatusText") {
            StatusText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"IndexProgressText") {
            IndexProgressText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"LightProgressBar") {
            LightProgressBar(target.as<Microsoft::UI::Xaml::Controls::ProgressBar>());
        }
        else if (name == L"HeavyLanePanel") {
            HeavyLanePanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
        }
        else if (name == L"HeavyProgressText") {
            HeavyProgressText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"HeavyProgressBar") {
            HeavyProgressBar(target.as<Microsoft::UI::Xaml::Controls::ProgressBar>());
        }
        else if (name == L"ServiceControlButton") {
            ServiceControlButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ServiceControlButton().Click({ self, &SettingsWindow::OnServiceControlClick });
        }
        else if (name == L"ServiceRestartButton") {
            ServiceRestartButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ServiceRestartButton().Click({ self, &SettingsWindow::OnServiceRestartClick });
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
        else if (name == L"OnboardingCard") {
            OnboardingCard(target.as<Microsoft::UI::Xaml::Controls::Border>());
        }
        else if (name == L"OnboardingAddFolderButton") {
            OnboardingAddFolderButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            OnboardingAddFolderButton().Click(
                { self, &SettingsWindow::OnOnboardingAddFolderClick });
        }
        else if (name == L"OnboardingLaterButton") {
            OnboardingLaterButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            OnboardingLaterButton().Click({ self, &SettingsWindow::OnOnboardingLaterClick });
        }
        else if (name == L"OnboardingDismissButton") {
            OnboardingDismissButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            OnboardingDismissButton().Click(
                { self, &SettingsWindow::OnOnboardingDismissClick });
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
        else if (name == L"ReducedMotionToggle") {
            ReducedMotionToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"StartWithWindowsToggle") {
            StartWithWindowsToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
            StartWithWindowsToggle().Toggled(
                { self, &SettingsWindow::OnStartWithWindowsToggled });
        }
        else if (name == L"StartupRegistrationStatusText") {
            StartupRegistrationStatusText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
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
        else if (name == L"MediaToolsDownloadButton") {
            MediaToolsDownloadButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            MediaToolsDownloadButton().Click({ self, &SettingsWindow::OnMediaToolsDownloadClick });
        }
        else if (name == L"MediaToolsOpenFolderButton") {
            MediaToolsOpenFolderButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            MediaToolsOpenFolderButton().Click({ self, &SettingsWindow::OnMediaToolsOpenFolderClick });
        }
        else if (name == L"MediaToolsRecheckButton") {
            MediaToolsRecheckButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            MediaToolsRecheckButton().Click({ self, &SettingsWindow::OnMediaToolsRecheckClick });
        }
        else if (name == L"MediaToolsDot") {
            MediaToolsDot(target.as<Microsoft::UI::Xaml::Shapes::Ellipse>());
        }
        else if (name == L"MediaToolsStatusText") {
            MediaToolsStatusText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"AnalysisLlmToggle") {
            AnalysisLlmToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"AnalysisMasterToggle") {
            AnalysisMasterToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
            AnalysisMasterToggle().Toggled({ self, &SettingsWindow::OnAnalysisMasterToggled });
        }
        else if (name == L"AnalysisIdleOnlyToggle") {
            // No Toggled handler: Save commits the switch, and Load paints it, so a
            // programmatic backfill cannot trigger a write-back loop.
            AnalysisIdleOnlyToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"AnalysisClipToggle") {
            AnalysisClipToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"AnalysisVideoFramesToggle") {
            AnalysisVideoFramesToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"AnalysisAsrBox") {
            AnalysisAsrBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"AnalysisCaptionPromptBox") {
            AnalysisCaptionPromptBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"AnalysisConceptsToggle") {
            AnalysisConceptsToggle(target.as<Microsoft::UI::Xaml::Controls::ToggleSwitch>());
        }
        else if (name == L"SaveAnalysisLanesButton") {
            SaveAnalysisLanesButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            SaveAnalysisLanesButton().Click({ self, &SettingsWindow::OnSaveAnalysisLanesClick });
        }
        else if (name == L"SaveAnalysisPromptButton") {
            SaveAnalysisPromptButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            SaveAnalysisPromptButton().Click({ self, &SettingsWindow::OnSaveAnalysisPromptClick });
        }
        else if (name == L"DiagnosticsExpander") {
            DiagnosticsExpander(target.as<Microsoft::UI::Xaml::Controls::Expander>());
        }
        else if (name == L"DiagnosticsBox") {
            DiagnosticsBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"VlmThreadsBox") {
            VlmThreadsBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"VlmCtxTokensBox") {
            VlmCtxTokensBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"VlmMaxNewTokensBox") {
            VlmMaxNewTokensBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"VlmImageSideBox") {
            VlmImageSideBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"VlmServerPathBox") {
            VlmServerPathBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"SaveVlmSettingsButton") {
            SaveVlmSettingsButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            SaveVlmSettingsButton().Click({ self, &SettingsWindow::OnSaveVlmSettingsClick });
        }
        else if (name == L"RefreshModelStatusButton") {
            RefreshModelStatusButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            RefreshModelStatusButton().Click({ self, &SettingsWindow::OnRefreshModelStatusClick });
        }
        else if (name == L"SettingsPivot") {
            SettingsPivot(target.as<Microsoft::UI::Xaml::Controls::Pivot>());
            SettingsPivot().SelectionChanged(
                { self, &SettingsWindow::OnSettingsPivotSelectionChanged });
        }
        else if (name == L"ModelLinksPanel") {
            ModelLinksPanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
        }
        else if (name == L"ModelStatusPanel") {
            ModelStatusPanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
        }
        else if (name == L"ModelStatusSummaryText") {
            ModelStatusSummaryText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"ModelDownloadSourceCombo") {
            ModelDownloadSourceCombo(target.as<Microsoft::UI::Xaml::Controls::ComboBox>());
            ModelDownloadSourceCombo().SelectionChanged(
                { self, &SettingsWindow::OnModelDownloadSourceChanged });
        }
        else if (name == L"ModelDownloadMirrorBox") {
            ModelDownloadMirrorBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
        }
        else if (name == L"ModelDownloadMirrorHintText") {
            ModelDownloadMirrorHintText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"ModelDownloadOverallProgressBar") {
            ModelDownloadOverallProgressBar(target.as<Microsoft::UI::Xaml::Controls::ProgressBar>());
        }
        else if (name == L"ModelDownloadAllButton") {
            ModelDownloadAllButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ModelDownloadAllButton().Click({ self, &SettingsWindow::OnModelDownloadAllClick });
        }
        else if (name == L"ModelDownloadRefreshButton") {
            ModelDownloadRefreshButton(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ModelDownloadRefreshButton().Click(
                { self, &SettingsWindow::OnModelDownloadRefreshClick });
        }
        else if (name == L"ModelDownloadSummaryText") {
            ModelDownloadSummaryText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"ModelDownloadPanel") {
            ModelDownloadPanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
        }
        else if (name == L"ModelPackPanel") {
            ModelPackPanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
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


