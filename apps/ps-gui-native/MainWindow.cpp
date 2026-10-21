#include "pch.h"
#include "MainWindow.h"
#include "MainWindow.g.cpp"
#include "ipc/SearchClient.h"
#include "ipc/SearchCancellation.h"
#include "insights/TypeFilter.h"
#include "ipc/Diagnostics.h"
#include "insights/Insights.h"
#include "insights/Hotkey.h"
#include "insights/Appearance.h"
#include "insights/DuplicatePresentation.h"
#include "insights/KindGlyph.h"
#include "insights/KeyState.h"
#include "insights/LaunchStatus.h"
#include "insights/LauncherGeometry.h"
#include "insights/LauncherLayout.h"
#include "insights/FileMeta.h"
#include "insights/Preferences.h"
#include "insights/PreviewCache.h"
#include "insights/RenderPacing.h"
#include "SettingsWindow.h"
#include "platform/ShellCapabilities.h"
#include "platform/MonitorDpi.h"
#include "platform/ShellIcons.h"
#include "resource.h"
#include <shlobj.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Windows.Storage.Streams.h>
#include <robuffer.h>
#include <winrt/Microsoft.UI.Input.h>
#include <commctrl.h>
#include <dwmapi.h>
#include <winrt/Microsoft.UI.Composition.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <imm.h>
#include <shellapi.h>
#include <shlobj.h>
#include <shobjidl.h>
#include <shlwapi.h>
#include <chrono>
#include <ctime>
#include <deque>
#include <limits>
#include <functional>
#include <cstdio>
#include <optional>
#include <unordered_map>
#include <utility>
#include <atomic>
#include <array>
#include <cmath>

using namespace winrt;
using namespace Microsoft::UI::Xaml;
using namespace Microsoft::UI::Xaml::Controls;
using namespace omni::ipc;

namespace winrt::OmniRepere::implementation
{
    namespace insights = omni::insights;
    namespace platform = omni::platform;

    namespace
    {
        constexpr UINT TrayCallbackMessage = WM_APP + 1;
        constexpr UINT_PTR HotkeyId = 1;
        constexpr int CommandOpen = 1001;
        constexpr int CommandReveal = 1002;
        constexpr int CommandSystemMenu = 1004;
        constexpr int CommandTerminal = 1003;
        constexpr int TrayShow = 0x9001;
        constexpr int TrayHide = 0x9002;
        constexpr int TraySettings = 0x9004;
        constexpr int TrayExit = 0x9003;
        constexpr int TrayToggleIndexing = 0x9006;
        // Guide 9.2: the tray's "open full search" enters S4 on the same surface, so it needs its own
        // command id rather than a second ShowLauncher with a flag argument.
        constexpr int TrayExpanded = 0x9007;
        // Guide v1.4.2 3.2 is the size authority and 3.1 the anchor authority, so every launcher
        // number is one row of the table in insights/LauncherLayout.h rather than a measurement.
        // The inset constants used to be how a 788 dp card got a 738 dp pill inside it; the window
        // rectangle and the pill are the same rectangle now, so they are zero and the surface has
        // no leftover band of window around the pill -- that band was the white outer frame.
        namespace launcher = insights::launcher;
        constexpr int LauncherWidthDp = launcher::kCompactWidthDp;
        constexpr int SearchBoxHeightDp = launcher::kPillHeightDp;
        // A full stadium, so the corner is exactly half the height.
        constexpr int LauncherPillCornerRadiusDp = launcher::kPillRadiusDp;
        constexpr int LauncherCardInsetXDp = 0;
        constexpr int LauncherSurfaceInsetXDp = 0;
        constexpr int LauncherPillInsetXDp = 0;
        constexpr int LauncherCardInsetTopDp = 0;
        constexpr int LauncherCardInsetBottomDp = 0;
        // The only vertical gap in the surface: the slit between the pill and the card.
        constexpr int LauncherCardInsetYDp = launcher::kSlitDp;
        constexpr int LauncherCardWidthDp = launcher::kCompactWidthDp;
        // Both shapes share one width, which is what keeps the pill still while the card opens.
        constexpr int LauncherIdleWidthDp = launcher::kCompactWidthDp;
        constexpr int LauncherIdleHeightDp = launcher::kPillHeightDp;

        // Both launcher shapes keep the pill an opaque fill: 蓝色流韵中的极简搜索栏.png is a solid
        // stadium, measured #F7F9FD across the pill body.
        Windows::UI::Color RestingPillColour(bool dark)
        {
            return dark ? Windows::UI::Color{ 255, 0x2B, 0x2B, 0x2B }
                : Windows::UI::Color{ 255, 0xF7, 0xFA, 0xFE };
        }

        constexpr int ResultHeaderHeightDp = launcher::kTabRowHeightDp;
        // The card owns kCardPaddingXp of inset and the row owns the rest of the ink inset, so the
        // two stay separate numbers instead of overwriting each other.
        constexpr int RowPaddingHorizontalDp = launcher::kCardPaddingXDp + 4;
        // The tallest legal card is no longer a constant: it depends on the browsing mode (guide 2.6
        // S4 shows more rows in the same window) and on the work area under the anchor (guide 3.1
        // shortens the visible area rather than moving the surface), so MainWindow::MaxSurfaceHeightDp
        // resolves it per call from insights::launcher::SurfaceHeightCeilingDp.
        constexpr std::uint32_t VirtualKeyComma = 0xBC;
        constexpr std::uint32_t VirtualKeyTab = 0x09;
        // Everything between the tab strip and the card edge: the card's own vertical padding.
        constexpr int ResultChromeHeightDp = launcher::kCardPaddingTopDp
            + launcher::kCardPaddingBottomDp;
        constexpr int ResultRowHeightDp = launcher::kResultRowHeightDp;
        // mock 2/3/4 have no status row at all, so it normally costs nothing; when it does carry
        // something it is one 20 dp line under a 6 dp margin.
        constexpr int StatusChromeDp = 26;
        constexpr int CompactResultRowHeightDp = launcher::kCompactRowHeightDp;
        constexpr int NoMatchHeightDp = launcher::kEmptyRowHeightDp;
        // The visible row count belongs to the browsing mode, so the geometry pass reads
        // launcher::VisibleRowsFor(expandedBrowse) instead of a fixed cap.
        constexpr std::size_t MaxRenderedResults = 1000;
        constexpr std::size_t MaxPendingCancels = 8;
        constexpr std::size_t MaxPendingControls = 4;
        constexpr std::size_t MaxOfflineRoots = 32;
        constexpr std::size_t MaxLocationChars = 96;
        // 修改时间/大小 are presentation columns.  When the query plane cannot answer them the
        // launcher stats the file it is about to draw (doc §7 allows disk access in a bounded
        // worker), so the queue handed to that worker needs a hard bound.  32 is two screens of
        // rows: enough to cover the visible list, small enough that a 1000-hit batch cannot turn
        // typing into a disk sweep.
        constexpr std::size_t MaxMetaRequestsQueued = 32;
        // Doc 57.3: a file-type icon is resolved from the registry and the system image list rather
        // than from the file, so the lookup is cheap -- but the handler behind an extension is still
        // foreign code, so it gets the same bounded hand-off as the stat worker.  One entry per
        // family: 32 covers every extension two screens of rows can show at once.
        constexpr std::size_t MaxShellIconRequestsQueued = 32;
        // Purpose: paint one surface per file family, so a 1000-row batch decodes a family once
        // instead of once per row.  Key: the normalized shell icon key.  Bound:
        // MaxShellIconCacheEntries entries of at most MaxShellIconFrameBytes each.  Eviction:
        // oldest entry first.  Invalidation: none -- an icon belongs to the extension, and a
        // refusal is kept as a null surface so a declined family is never asked twice.
        constexpr std::size_t MaxShellIconCacheEntries = 32;
        constexpr int HoverCollapseDelayMs = 300;
        constexpr int ScrollSettleDelayMs = 150;
        constexpr int BusyDelayMs = 110;
        // 8.5: input faster than this is coalesced, and the semantic refine waits for
        // the settle pause so the lexical batch is never delayed by the ANN leg.
        constexpr int CoalesceInputDelayMs = 24;
        // The settle pause gates the semantic ANN leg only, and the daemon answers a lexical batch
        // in about eight milliseconds, so this is a number a person waits through rather than works
        // through.  It was 140 ms from when the first answer was genuinely slow; against today's
        // queryd it is most of the wait for a semantic hit.  70 ms still coalesces input faster
        // than fourteen characters a second, which is what the pause is actually for.
        constexpr int QuerySettleDelayMs = 70;
        // The one part of a keystroke this plane could not name: the recorder showed 110 ms between
        // two phases with no phase running, which leaves only a window message or a dispatcher
        // callback.  Both watches report only past the threshold, so a healthy frame writes nothing.
        constexpr std::uint32_t SlowWindowMessageUs = 2000;
        constexpr std::uint32_t SlowCallbackUs = 2000;
        constexpr int AnnounceDelayMs = 300;
        constexpr int RevealDurationMs = 120;
        // 9.2: a later streaming batch may still reorder the visible list during this
        // window after the first batch, and only while the user has not interacted.
        constexpr int VisibleOrderReorderWindowMs = 150;
        // The reveal is a Win32 resize loop rather than a composition animation: every tick is a
        // synchronous SetWindowPos that also re-arranges the XAML tree.  Ticking faster than the
        // display can present queues work without drawing it, which is what read as stutter.
        constexpr int RevealTickMs = 16;
        // The pause a card waits out before it folds to a smaller answer.  Streaming batches and
        // keystrokes arrive faster than this, so the fold happens once, after the motion.
        constexpr int GeometrySettleDelayMs = 300;
        // Guide 2.4.6 prefers that a burst of keystrokes or filter switches moves the content and
        // leaves the native window alone: a fold that is not a shape change is parked here instead of
        // going straight into SetWindowPos, and one commit follows the burst.  This is the pause that
        // decides "after".  Folds only -- a card must never be held short of the rows it already has.
        constexpr int GeometryHoldMs = 80;
        // The heartbeat period and the smallest gap worth a line.  One missed interval is scheduling
        // jitter; two is the stall the queue-wait number was pointing at.
        constexpr int UiBeatIntervalMs = 16;
        constexpr int UiBeatReportMs = 32;
        // The ceiling on that park.  Someone who never stops typing must not be left holding a card
        // that is too tall for the answer it now carries, so past this age the parked fold goes
        // through however much else is arriving.
        constexpr int GeometryHoldMaxMs = 320;
        // Guide 2.4.6 allows a permitted geometry target to be merged for 16-32 ms, and 2.4.6 point 1
        // prefers "move the content, then change the outer size once it has settled".  Growth used to
        // be committed per render pass, so a card that opened while its batches, its preview column
        // and its preview body arrived in sequence paid one SetWindowPos + silhouette each: the
        // recorder counted four commits in 75 ms, 10-12 ms apiece, and every one of them pushed the
        // preview present further down the UI thread.  Merging growth for one frame costs a card at
        // most 32 ms of the height it is about to be given anyway.  Never merged: a change of shape,
        // a withdrawn preview demand, and any growth while a reveal owns the ramp.
        constexpr int GeometryMergeMs = 32;
        // The first populated render of a session costs several times what every later render costs
        // with the same rows on screen, and the difference is not the rows: it is the XAML types
        // behind a row -- the ListViewItem template, its presenter, the row's brushes and its glyph
        // font -- being loaded.  Realising a bounded handful of rows while nobody is looking moves
        // that cost out of the first keystroke, which is the only place it was ever felt.
        constexpr std::int32_t WarmRowCount = 12;
        // The warm-up runs in slices rather than in one call.  Twelve containers plus their
        // layout measured 58 ms on the UI thread, which is a pause anybody can see when the
        // hotkey lands in the middle of it; four containers cost about a quarter of that, and
        // the message queue gets worked in between.
        constexpr std::int32_t WarmRowSlice = 4;
        // How far apart the slices run.  One frame is enough for the pending input and render
        // callbacks to be taken, which is the only thing slicing buys, and it still leaves the
        // whole warm-up finished well inside a tenth of a second.
        constexpr int WarmSliceDelayMs = 24;
        // Long enough that the warm-up never competes with the startup path it follows, short
        // enough that it has normally finished before the hotkey that opens the card arrives.
        constexpr int WarmPresentationDelayMs = 700;
        // How many times the warm-up is re-armed while the launcher keeps refusing to be out of the
        // way.  At the retry interval this is a bounded stretch of an idle launcher, after which the
        // process accepts that the first answer pays its own way, as it always did.
        constexpr int WarmRetryDelayMs = 300;
        // Bounded by design: at the retry interval this is a bounded stretch of a launcher that keeps
        // being open, after which the process accepts that the first answer pays its own way, as it
        // always did.
        constexpr std::int32_t MaxWarmRowAttempts = 60;
        // The card row of the surface is a star row, and with the launcher shut the window is exactly
        // the height of the pill, so the star row measures to nothing and a list inside it realises no
        // containers at all.  The warm-up therefore has to hand the surface the height the card would
        // have, and 62 dp is the pill (56) plus the margin the card sits below it with (6).
        constexpr int WarmSurfaceChromeDp = 62;
        // The shortest gap two render passes may sit at.  The daemon answers a keystroke with a
        // streaming frame and a final frame, and at about 5 ms a row both of them land inside one
        // frame used to be laid out, measured and painted twice -- which is what read as typing lag.
        constexpr int RenderCoalesceMs = 33;
        // How long the inspector column waits after its content changed before it is allowed to say
        // how tall it needs to be.  None of the callers that change what the column holds has a
        // finished layout to measure with: the snippet has only just been replaced, the bitmap has
        // only just become visible on the way back from a decoder, the column has only just been
        // given its width.  A reading taken before that pass is the stale one, so the ask is for one
        // more reading shortly after it -- and repeated asks collapse into one, because the newest
        // reading is the only one that can be right.
        constexpr int PreviewMeasureDelayMs = RenderCoalesceMs;

        // Fed to the policy as the hysteresis band: a fold smaller than one row is the status row
        // appearing or one dp of batch arithmetic, not a change of size.
        constexpr int GeometryRefitSlackDp = ResultRowHeightDp;
        constexpr std::size_t DefaultTopK = 50;
        constexpr std::size_t MinTopK = 50;
        constexpr std::size_t MaxTopK = 1000;
        constexpr int LauncherVerticalOffsetPercent = launcher::kAnchorOffsetPercent;
        constexpr std::size_t MaxQueryLength = 4096;
        // 18.2: a row that becomes selected asks the daemon for a cached bitmap at once; the only
        // pause left in front of the preview column is the hover branch, which the operator tunes.
        constexpr int PreviewEnrichDelayMs = 0;
        // 73: the inspector must not turn into a memory leak, so the bitmap is decoded at the
        // displayed size instead of at the source resolution of a 24-megapixel photo.  The daemon
        // caps its preview surface at 256 px on the long edge, so decoding at that width is the
        // largest size that costs nothing: anything wider is an upsample the compositor discards.
        constexpr int PreviewDecodePixelWidth = 256;
        // Ceiling for the cache-miss path that decodes a source file directly.  Comfortably above a
        // camera original and low enough that a disk image or a scanned flat file cannot turn a
        // scroll past into a hundred-megabyte read on the preview worker.
        constexpr std::uint64_t MaxPreviewFallbackSourceBytes = 32ull << 20;
        // The prefetch window is a hard bound rather than a heuristic, and two numbers bound it: one
        // pass looks at at most MaxPreviewViewportRows rows, and the speculative queue holds at most
        // MaxPreviewNeighborhood requests, so neither an arrow key nor a settle can turn into a sweep
        // of the answer.  The window is the viewport rather than one row because every request inside
        // it is a bounded 256 px cached read on the speculative worker: the cost lands where the person
        // is not waiting, and it buys the pictures they can already see.  Rows are offered nearest the
        // Active Result first so the cap always spends itself on the rows closest to a keystroke, and
        // the lane split below is what makes widening it free -- none of these requests can delay the
        // row actually being looked at.
        constexpr std::size_t MaxPreviewNeighborhood = 24;
        constexpr int MaxPreviewNeighbourOffsets = 5;
        // How far one viewport warm looks, counted in rows.  A card at 150% DPI shows around fifteen;
        // the remainder is the edge of a list the person is about to scroll.
        constexpr std::size_t MaxPreviewViewportRows = 24;

        // The stamp a cached preview is keyed by.  Both halves of the identity are required: half an
        // identity cannot prove that the surface in the cache still describes the file on disk, so a
        // missing half answers 0 and every cache path declines rather than guesses.
        std::uint64_t PreviewMetaStamp(std::optional<std::uint64_t> const& size,
            std::optional<std::uint64_t> const& modifiedMs)
        {
            if (!size.has_value() || !modifiedMs.has_value()) {
                return 0;
            }
            const std::uint64_t milliseconds = *modifiedMs;
            return insights::PreviewCacheStamp(*size, milliseconds & 0xFFFFFFFFull,
                milliseconds >> 32);
        }

        insights::PreviewCacheKey PreviewCacheKeyFor(std::wstring const& path, std::uint64_t stamp)
        {
            insights::PreviewCacheKey key;
            key.path = insights::PreviewCachePathKey(path);
            key.stamp = stamp;
            key.decodeWidth = static_cast<std::uint32_t>(PreviewDecodePixelWidth);
            return key;
        }

        std::wstring NormalizeLower(std::wstring value)
        {
            for (wchar_t& character : value) {
                character = static_cast<wchar_t>(std::towlower(character));
            }
            return value;
        }

        bool ParseHotkey(std::wstring const& text, UINT& modifiers, UINT& virtualKey)
        {
            insights::HotkeyChord chord{};
            if (!insights::ParseHotkeyChord(text, chord)) {
                return false;
            }
            modifiers = insights::HotkeyModifiersToWin32(chord);
            virtualKey = chord.virtualKey;
            return true;
        }

        std::wstring FormatSize(std::uint64_t bytes)
        {
            constexpr std::uint64_t kib = 1024;
            constexpr std::uint64_t mib = kib * 1024;
            constexpr std::uint64_t gib = mib * 1024;
            wchar_t buffer[64]{};
            if (bytes >= gib) {
                swprintf_s(buffer, L"%.1f GB", static_cast<double>(bytes) / static_cast<double>(gib));
            }
            else if (bytes >= mib) {
                swprintf_s(buffer, L"%.1f MB", static_cast<double>(bytes) / static_cast<double>(mib));
            }
            else if (bytes >= kib) {
                swprintf_s(buffer, L"%.1f KB", static_cast<double>(bytes) / static_cast<double>(kib));
            }
            else {
                swprintf_s(buffer, L"%llu B", static_cast<unsigned long long>(bytes));
            }
            return buffer;
        }

        // mock 4 spells the inspector size out as "2.4 MB (2,516,480 字节)": the rounded unit the
        // row can fit, then the exact byte count grouped in thousands.  The grouping is done here
        // rather than through a locale API so the inspector stays testable byte for byte.
        std::wstring FormatSizeWithBytes(std::uint64_t bytes)
        {
            const std::wstring rounded = FormatSize(bytes);
            const std::wstring digits = std::to_wstring(bytes);
            if (rounded == digits + L" B") {
                return rounded;
            }
            std::wstring grouped;
            const std::size_t remainder = digits.size() % 3u;
            for (std::size_t index = 0; index < digits.size(); ++index) {
                if (index != 0 && (index - remainder) % 3u == 0) {
                    grouped += L",";
                }
                grouped += digits[index];
            }
            return rounded + L" (" + grouped + L" 字节)";
        }

        std::wstring FormatTime(std::uint64_t milliseconds)
        {
            if (milliseconds == 0) {
                return {};
            }
            const std::time_t seconds = static_cast<std::time_t>(milliseconds / 1000);
            std::tm localTime{};
            if (localtime_s(&localTime, &seconds) != 0) {
                return {};
            }
            wchar_t buffer[32]{};
            wcsftime(buffer, std::size(buffer), L"%Y-%m-%d %H:%M", &localTime);
            return buffer;
        }

        std::uint64_t CurrentTimeMs()
        {
            FILETIME now{};
            GetSystemTimeAsFileTime(&now);
            const std::uint64_t raw = (static_cast<std::uint64_t>(now.dwHighDateTime) << 32)
                | static_cast<std::uint64_t>(now.dwLowDateTime);
            // 116444736000000000 = FILETIME ticks between 1601-01-01 and 1970-01-01.
            if (raw < 116444736000000000ull) {
                return 0;
            }
            return (raw - 116444736000000000ull) / 10000ull;
        }

        // WinUI 3 projects KeyRoutedEventArgs::KeyStatus() as the CorePhysicalKeyStatus struct,
        // which carries no modifier state, so the modifiers come from Win32.  GetAsyncKeyState is
        // the hardware state of the interactive desktop; the per-thread queue state behind
        // InputKeyboardSource::GetKeyStateForCurrentThread was measured here reporting Shift as
        // held with nothing pressed, which reversed the type-tab cycle.
        bool IsModifierHeld(int virtualKey)
        {
            return omni::insights::IsAsyncKeyStateHeld(
                static_cast<std::uint16_t>(::GetAsyncKeyState(virtualKey)));
        }

        bool IsControlModifierDown()
        {
            return IsModifierHeld(VK_CONTROL);
        }

        // Shift means "step the type tabs backwards", so this one bit decides the Tab direction.
        bool IsShiftModifierDown()
        {
            return IsModifierHeld(VK_SHIFT);
        }

        // Alt carries the one binding the guide gives the preview switch (4.2, 11).
        bool IsAltModifierDown()
        {
            return IsModifierHeld(VK_MENU);
        }

        bool IsImeComposing(HWND windowHandle)
        {
            if (windowHandle == nullptr) {
                return false;
            }
            const HIMC inputMethodContext = ImmGetContext(windowHandle);
            if (inputMethodContext == nullptr) {
                return false;
            }
            const LONG compositionLength = ImmGetCompositionStringW(
                inputMethodContext, GCS_COMPSTR, nullptr, 0);
            ImmReleaseContext(windowHandle, inputMethodContext);
            return compositionLength > 0;
        }

        bool IsPathSeparatorCharacter(wchar_t character)
        {
            return character == L'\\' || character == L'/';
        }

        std::wstring TrimTrailingSeparators(std::wstring value)
        {
            while (!value.empty() && IsPathSeparatorCharacter(value.back())) {
                value.pop_back();
            }
            return value;
        }

        std::wstring NormalizePathKey(std::wstring value)
        {
            for (wchar_t& character : value) {
                character = character == L'/' ? L'\\' : static_cast<wchar_t>(std::towlower(character));
            }
            return value;
        }

        bool IsPathUnder(std::wstring const& path, std::wstring const& prefix)
        {
            const std::wstring normalizedPrefix = TrimTrailingSeparators(NormalizePathKey(prefix));
            if (normalizedPrefix.empty()) {
                return false;
            }
            const std::wstring normalizedPath = NormalizePathKey(path);
            if (normalizedPath.size() <= normalizedPrefix.size()) {
                return false;
            }
            if (normalizedPath.compare(0, normalizedPrefix.size(), normalizedPrefix) != 0) {
                return false;
            }
            return IsPathSeparatorCharacter(normalizedPath[normalizedPrefix.size()]);
        }

        std::wstring PathLeafName(std::wstring const& path)
        {
            const std::wstring trimmed = TrimTrailingSeparators(path);
            const std::size_t separator = trimmed.find_last_of(L"\\/");
            return separator == std::wstring::npos ? trimmed : trimmed.substr(separator + 1);
        }

        bool SystemDisablesAnimations()
        {
            ANIMATIONINFO info{};
            info.cbSize = sizeof(info);
            if (SystemParametersInfoW(SPI_GETANIMATION, sizeof(info), &info, 0) == FALSE) {
                return false;
            }
            return info.iMinAnimate == 0;
        }

        std::size_t ParseTopK()
        {
            wchar_t buffer[32]{};
            const DWORD length = GetEnvironmentVariableW(L"PS_GUI_TOP_K", buffer, static_cast<DWORD>(std::size(buffer)));
            if (length == 0 || length >= std::size(buffer)) {
                return DefaultTopK;
            }
            std::size_t value = 0;
            for (std::size_t index = 0; index < length; ++index) {
                const wchar_t character = buffer[index];
                if (character < L'0' || character > L'9') {
                    return DefaultTopK;
                }
                value = value * 10 + static_cast<std::size_t>(character - L'0');
                if (value > MaxTopK) {
                    return MaxTopK;
                }
            }
            return value < MinTopK ? MinTopK : value;
        }

        bool IsSurrogateContinuation(wchar_t character)
        {
            return (static_cast<std::uint16_t>(character) & 0xFC00u) == 0xDC00u;
        }

        // 6.3/11.3: location stays readable on one line, so long roots are elided
        // in the middle and the leaf directory survives.
        std::wstring ElidePathMiddle(std::wstring const& path, std::size_t maxChars)
        {
            if (path.size() <= maxChars) {
                return path;
            }
            constexpr wchar_t Ellipsis = L'\x2026';
            if (maxChars == 0) {
                return {};
            }
            if (maxChars == 1) {
                return std::wstring{ Ellipsis };
            }
            const std::size_t budget = maxChars - 1;
            const std::size_t tailBudget = budget / 2;
            std::size_t tailStart = std::wstring::npos;
            for (std::size_t index = path.size(); index > 0; --index) {
                const std::size_t candidate = index - 1;
                const std::size_t tailLength = path.size() - candidate - 1;
                if (tailLength > tailBudget || candidate == 0) {
                    break;
                }
                if (IsPathSeparatorCharacter(path[candidate])) {
                    tailStart = candidate + 1;
                }
            }
            if (tailStart == std::wstring::npos) {
                tailStart = path.size() > tailBudget ? path.size() - tailBudget : 0;
                while (tailStart < path.size() && IsSurrogateContinuation(path[tailStart])) {
                    ++tailStart;
                }
            }
            const std::size_t tailLength = path.size() - tailStart;
            const std::size_t headBudget = budget > tailLength ? budget - tailLength : 0;
            std::size_t headLength = headBudget;
            std::size_t headCut = std::wstring::npos;
            for (std::size_t index = 0; index < headBudget && index < path.size(); ++index) {
                if (IsPathSeparatorCharacter(path[index])) {
                    headCut = index + 1;
                }
            }
            if (headCut != std::wstring::npos) {
                headLength = headCut;
            }
            while (headLength > 0 && headLength < path.size() && IsSurrogateContinuation(path[headLength])) {
                --headLength;
            }
            return path.substr(0, headLength) + Ellipsis + path.substr(tailStart);
        }

        // Walks a laid-out subtree and counts the row containers it really holds.  Diagnostics only,
        // and it exists because ListView::ContainerFromIndex answers null for every index on this
        // WinAppSDK build: it cannot tell "the list realised all fifty rows" apart from "the list
        // virtualised them and each one is heavy", and those two diagnoses need opposite fixes.  The
        // depth bound is the guard on a recursive walk over a tree this file does not own.
        std::uint64_t CountRowContainers(DependencyObject const& root, std::uint32_t depth)
        {
            constexpr std::uint32_t MaxTreeWalkDepth = 48;
            if (depth > MaxTreeWalkDepth) {
                return 0;
            }
            std::uint64_t found = 0;
            // C++/WinRT projects this API as a count plus an indexer; GetChildren itself is one of the
            // WinUI 3 statics the projection leaves out, so the walk asks for them the way it exists.
            const std::int32_t count = Media::VisualTreeHelper::GetChildrenCount(root);
            for (std::int32_t index = 0; index < count; ++index) {
                const DependencyObject child = Media::VisualTreeHelper::GetChild(root, index);
                if (child == nullptr) {
                    continue;
                }
                if (child.try_as<ListViewItem>() != nullptr) {
                    ++found;
                    continue;
                }
                found += CountRowContainers(child, depth + 1);
            }
            return found;
        }

        int EaseOutCubic(int progressMilli)
        {
            const int clamped = progressMilli < 0 ? 0 : (progressMilli > 1000 ? 1000 : progressMilli);
            const int remaining = 1000 - clamped;
            return 1000 - (remaining * remaining * remaining) / 1000000;
        }

        // Client coordinates and window coordinates are not the same rectangle here: the WinUI 3
        // desktop window keeps a 3 px frame on all four sides even after SetBorderAndTitleBar(false,
        // false) (measured on this machine: a 738x49 window rect has a 732x43 client at 3,3).
        // SetWindowRgn clips the whole window, so a region built from raw client coordinates sits
        // three pixels up and left of the client it was meant to trace, which cut the pill on two
        // sides and left a frame band on the other two.  Every region therefore starts here.
        bool ClientRectInWindowCoords(HWND window, RECT& client)
        {
            RECT windowRect{};
            if (window == nullptr || GetClientRect(window, &client) == FALSE
                || GetWindowRect(window, &windowRect) == FALSE) {
                return false;
            }
            POINT origin{};
            if (ClientToScreen(window, &origin) == 0) {
                return false;
            }
            OffsetRect(&client, origin.x - windowRect.left, origin.y - windowRect.top);
            return true;
        }

        // Grown by the same frame the helper above measures: LauncherClientPixelSize speaks client
        // pixels because XAML, the mock and the clip all live in the client, while SetWindowPos speaks
        // window pixels.  Without this the pill rendered 732x43 instead of the 738x49 of the mock.
        void ClientSizeToWindowSize(HWND window, int& width, int& height)
        {
            RECT client{};
            RECT windowRect{};
            if (window == nullptr || GetClientRect(window, &client) == FALSE
                || GetWindowRect(window, &windowRect) == FALSE) {
                return;
            }
            width += (windowRect.right - windowRect.left) - (client.right - client.left);
            height += (windowRect.bottom - windowRect.top) - (client.bottom - client.top);
        }

        // The launcher is a frameless panel, and in Win32 terms that is a set of style bits rather
        // than an object.  Clearing the bits here is the only route to that which does not crash; see
        // the note at the call site below.  The extended bits go too because WS_EX_WINDOWEDGE and
        // WS_EX_CLIENTEDGE are what a raised bevel is made of, and the mock has no bevel.
        void StripNonClientStyles(HWND window)
        {
            if (window == nullptr) {
                return;
            }
            constexpr LONG_PTR maskedStyle = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU
                | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
            SetWindowLongPtrW(window, GWL_STYLE, GetWindowLongPtrW(window, GWL_STYLE) & ~maskedStyle);
            constexpr LONG_PTR maskedExStyle = WS_EX_WINDOWEDGE | WS_EX_CLIENTEDGE
                | WS_EX_DLGMODALFRAME | WS_EX_STATICEDGE;
            SetWindowLongPtrW(window, GWL_EXSTYLE,
                GetWindowLongPtrW(window, GWL_EXSTYLE) & ~maskedExStyle);
            SetWindowPos(window, nullptr, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER
                | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }



        // The box list that describes the silhouette lives in insights/LauncherGeometry.h: pure,
        // bounded, and driven by LogicProbe without a window, so the centre-of-pixel edge expression
        // and the run-length merge that keeps the box count near a hundred instead of seven hundred
        // are both under test.  What stays here is the part that needs a window -- handing those
        // boxes to GDI and getting the window manager to accept them.
        constexpr std::size_t MaxRegionBufferBytes =
            sizeof(RGNDATAHEADER) + omni::insights::MaxLauncherSpans * sizeof(RECT);

        // One ExtCreateRegion hands GDI the whole box array at once; the old path paid for a
        // CombineRgn per row, and every union made GDI rebuild and re-sort its own copy.  Passing a
        // null DC is the documented way to skip clipping (Chromium's Region::Set does the same).
        // Should the driver refuse it, fall back to unioning the same short span list rather than
        // recomputing the geometry a second time.
        // LauncherSpan deliberately carries plain ints so insights/ stays free of the window
        // headers; LONG is the same 32-bit signed width, so the conversion is lossless.
        RECT ToRect(omni::insights::LauncherSpan const& span)
        {
            return RECT{ static_cast<LONG>(span.left), static_cast<LONG>(span.top),
                static_cast<LONG>(span.right), static_cast<LONG>(span.bottom) };
        }

        HRGN CreateRegionFromSpans(std::vector<omni::insights::LauncherSpan> const& spans)
        {
            if (spans.empty() || spans.size() > omni::insights::MaxLauncherSpans) {
                return nullptr;
            }
            const std::size_t spanBytes = spans.size() * sizeof(RECT);
            const std::size_t bytes = sizeof(RGNDATAHEADER) + spanBytes;
            if (bytes > MaxRegionBufferBytes) {
                return nullptr;
            }
            std::vector<std::uint8_t> storage(bytes, 0);
            auto* const data = reinterpret_cast<RGNDATA*>(storage.data());
            data->rdh.dwSize = sizeof(RGNDATAHEADER);
            data->rdh.iType = RDH_RECTANGLES;
            data->rdh.nCount = static_cast<DWORD>(spans.size());
            data->rdh.nRgnSize = static_cast<DWORD>(spanBytes);
            RECT bounds = ToRect(spans.front());
            for (omni::insights::LauncherSpan const& span : spans) {
                RECT const box = ToRect(span);
                bounds.left = std::min(bounds.left, box.left);
                bounds.top = std::min(bounds.top, box.top);
                bounds.right = std::max(bounds.right, box.right);
                bounds.bottom = std::max(bounds.bottom, box.bottom);
            }
            data->rdh.rcBound = bounds;
            auto* const destination = reinterpret_cast<RECT*>(data->Buffer);
            for (std::size_t index = 0; index < spans.size(); ++index) {
                destination[index] = ToRect(spans[index]);
            }
            if (HRGN const direct = ExtCreateRegion(nullptr, static_cast<DWORD>(bytes), data)) {
                return direct;
            }
            RECT const firstBox = ToRect(spans.front());
            HRGN combined = CreateRectRgnIndirect(&firstBox);
            if (combined == nullptr) {
                return nullptr;
            }
            for (std::size_t index = 1; index < spans.size(); ++index) {
                RECT const box = ToRect(spans[index]);
                HRGN const piece = CreateRectRgnIndirect(&box);
                if (piece == nullptr) {
                    DeleteObject(combined);
                    return nullptr;
                }
                CombineRgn(combined, combined, piece, RGN_OR);
                DeleteObject(piece);
            }
            return combined;
        }

        // The cut is a pure function of the client rect and the DPI, yet the reveal animation, every
        // preview height change and each show/hide asks for it again.  Remembering the last shape
        // turns the common "describe the window that has not changed" call into a comparison.
        struct LauncherRegionMemo
        {
            bool applied{};
            int left{};
            int top{};
            int width{};
            int height{};
            // The height the silhouette was actually cut for, which during a reveal is shorter than
            // the client.  The memo has to carry it: two calls describing one rectangle at two
            // different points of the ramp ask for two genuinely different shapes.
            int shape{};
            UINT dpi{};
        };

        // What the preview ledger charges for a cached surface.  A WriteableBitmap knows its own
        // dimensions, so the byte cost is derived from the value instead of being bookkept beside it,
        // which leaves no second number that could drift away from the truth.
        std::size_t PreviewSurfaceBytes(Media::ImageSource const& source)
        {
            if (auto const bitmap = source.try_as<Media::Imaging::WriteableBitmap>()) {
                return omni::insights::PreviewDecodedBytes(
                    static_cast<std::uint32_t>(bitmap.PixelWidth()),
                    static_cast<std::uint32_t>(bitmap.PixelHeight()));
            }
            return 0;
        }

        // Finds the ScrollViewer the list scrolls through.  Needed because a row container is not
        // always reachable on this build (see CountRowContainers), and the scroll viewer is the one
        // element that always reports where the content actually sits.  Depth-bounded for the same
        // reason as the container count: this walks a tree the file does not own.
        ScrollViewer FindListScrollViewer(DependencyObject const& root, std::uint32_t depth)
        {
            constexpr std::uint32_t MaxScrollViewerWalkDepth = 24;
            if (depth > MaxScrollViewerWalkDepth) {
                return nullptr;
            }
            const std::int32_t count = Media::VisualTreeHelper::GetChildrenCount(root);
            for (std::int32_t index = 0; index < count; ++index) {
                const DependencyObject child = Media::VisualTreeHelper::GetChild(root, index);
                if (child == nullptr) {
                    continue;
                }
                if (auto const viewer = child.try_as<ScrollViewer>()) {
                    return viewer;
                }
                if (auto const found = FindListScrollViewer(child, depth + 1)) {
                    return found;
                }
            }
            return nullptr;
        }

        // Whether the row at `index` is already inside the list viewport.  `ScrollIntoView` costs
        // about 19 ms here whatever it is asked to do -- it is a realization-and-scroll request, not
        // a no-op when the row happens to be on screen already -- and every arrow key plus every
        // streamed batch used to pay it, which is the fixed floor under `filter.switch`.  A realized
        // container answers the question in microseconds; a row the list has virtualized away has no
        // container, and that is exactly the case which still needs the scroll.  The geometry, not
        // the mere existence of a container, is the guard: ItemsStacks keeps a few rows alive outside
        // the viewport, and those read as off screen here the same way the user sees them.
        bool RowAlreadyInViewport(ListView const& list, int index)
        {
            if (index < 0) {
                return true;
            }
            if (const auto element = list.ContainerFromIndex(static_cast<std::uint32_t>(index))
                    .try_as<FrameworkElement>()) {
                auto const transform = element.TransformToVisual(list);
                if (!transform) {
                    return false;
                }
                const double top = transform.TransformPoint(
                    Windows::Foundation::Point{ 0.0f, 0.0f }).Y;
                const double bottom = transform.TransformPoint(
                    Windows::Foundation::Point{ 0.0f, static_cast<float>(element.ActualHeight()) }).Y;
                // One pixel of slack on each edge, because the viewport asked about is the list's own box
                // and a row that ends exactly on its border is drawn in full.
                return top >= -1.0 && bottom <= list.ActualHeight() + 1.0;
            }
            // ContainerFromIndex answers null for every index on this WinAppSDK build, which used to
            // make the answer above unreachable and charge a real ScrollIntoView to every render pass:
            // about 4 ms of fixed floor for a row that was on screen the whole time.  With no container
            // to measure, ask the list's own ScrollViewer.  The rows are one fixed height -- the
            // container style sets MinHeight to the density's row height and nothing in the template
            // stretches it -- so the extent divided by the item count recovers that height from the
            // list itself instead of a second constant that could drift away from the XAML.
            auto const viewer = FindListScrollViewer(list, 0);
            if (!viewer) {
                return false;
            }
            // Nothing scrollable means the whole list is drawn: every row is already in view.
            const std::uint32_t items = list.Items().Size();
            if (viewer.ScrollableHeight() <= 1.0 || viewer.ExtentHeight() <= 0.0 || items == 0) {
                return true;
            }
            const double rowHeight = viewer.ExtentHeight() / static_cast<double>(items);
            if (rowHeight <= 1.0) {
                return false;
            }
            const double top = static_cast<double>(index) * rowHeight - viewer.VerticalOffset();
            const double bottom = top + rowHeight;
            return top >= -1.0 && bottom <= viewer.ViewportHeight() + 1.0;
        }

        // Scroll only a row that is genuinely out of sight, and charge the scroll separately so the
        // cost of a render pass can be attributed instead of being read off `render.rows`.
        void ScrollRowIntoView(ListView const& list, int index)
        {
            if (index < 0 || RowAlreadyInViewport(list, index)) {
                return;
            }
            const auto scrolledAt = std::chrono::steady_clock::now();
            list.ScrollIntoView(list.Items().GetAt(static_cast<std::uint32_t>(index)));
            omni::diag::LatencyLog::Instance().Phase("rows.scroll",
                std::chrono::steady_clock::now() - scrolledAt,
                static_cast<std::uint64_t>(index + 1));
        }

        // The cut is what the eye reads as the launcher's outline, so it is generated from the same
        // dp table as the paint: the pill capsule, plus the card below the slit once a card is open,
        // unioned into one region.  Everything outside belongs to the desktop, because this surface
        // has no per-pixel alpha to spend on a soft edge (see the note in LauncherLayout.h).
        //
        // A 1-bit region cannot antialias, so the clip runs one physical pixel inside the client and
        // the pill and the card stroke themselves in their own fill colour.  That puts the cut on
        // solid colour instead of across a half-covered antialiased arc, which is the whole
        // difference between a clean edge and a visible staircase.
        void ApplyLauncherWindowRegion(HWND window, LauncherRegionMemo& memo, int clipHeightPx)
        {
            // The region is rebuilt from scratch, so how much it costs per resize step is a number
            // worth having: the reveal animation calls this on every tick.
            struct RegionTimer
            {
                std::chrono::steady_clock::time_point started{};
                int height{};
                ~RegionTimer()
                {
                    omni::diag::LatencyLog::Instance().Phase("window.region",
                        std::chrono::steady_clock::now() - started,
                        static_cast<std::uint64_t>(height));
                }
            } regionTimer{ std::chrono::steady_clock::now(), 0 };
            RECT client{};
            if (window == nullptr || !ClientRectInWindowCoords(window, client)) {
                return;
            }
            const int width = client.right - client.left;
            const int height = client.bottom - client.top;
            const UINT dpi = GetDpiForWindow(window);
            regionTimer.height = height;
            if (dpi == 0) {
                return;
            }
            const int inset = dpi >= 192 ? 2 : 1;
            // A reveal commits its rectangle once and lets the clip crawl down it, which keeps the
            // animation inside SetWindowRgn -- the cheaper of the two window calls and the only one
            // that does not make XAML lay the whole tree out again.  So the shape below is the one
            // the clip has reached, not the one the rectangle will end at.  A clip at or past the
            // bottom edge is by definition the full shape, which is why 0 and `height` agree.
            const int shapeHeight = clipHeightPx > 0 && clipHeightPx < height
                ? std::max(clipHeightPx, inset * 2 + 1)
                : height;
            // The rectangle, the clip and the DPI are the whole input to the shape, so a call that
            // describes the window the previous call already cut owes nothing.  Most of them are
            // exactly that: the recorder counted four rebuilds in a row at one identical size while
            // the launcher was merely being shown, at 7-13 ms apiece on the UI thread.
            if (memo.applied && memo.left == client.left && memo.top == client.top
                && memo.width == width && memo.height == height && memo.shape == shapeHeight
                && memo.dpi == dpi) {
                return;
            }
            if (width <= inset * 2 || height <= inset * 2) {
                // Too small to afford the rim: keep the whole client.  A launcher clipped flush is
                // still a launcher, whereas an empty region hides everything.
                SetWindowRgn(window, nullptr, TRUE);
                memo = LauncherRegionMemo{ true, client.left, client.top, width, height, height,
                    dpi };
                return;
            }
            const int pillHeight = MulDiv(insights::launcher::kPillHeightDp, dpi, 96);
            const int cardTop = MulDiv(insights::launcher::kPillHeightDp
                + insights::launcher::kSlitDp, dpi, 96);
            // Each piece is placed as it is emitted, because a region is offset as a whole and these
            // two need different placements: the rim and the slit stay exactly the two numbers the dp
            // table says they are.  They are disjoint in y -- the card begins below the slit, the slit
            // below the pill -- so the spans arrive in scan order and go into one region without a
            // union, which is what the single region call below depends on.
            std::vector<omni::insights::LauncherSpan> spans;
            spans.reserve(static_cast<std::size_t>(shapeHeight) + 2);
            omni::insights::AppendRoundedLauncherSpans(
                width - 2 * inset, std::min(shapeHeight, pillHeight) - inset,
                MulDiv(insights::launcher::kPillRadiusDp, dpi, 96), inset, inset, spans);
            if (shapeHeight > cardTop) {
                omni::insights::AppendRoundedLauncherSpans(
                    width - 2 * inset, shapeHeight - cardTop - inset,
                    MulDiv(insights::launcher::kCardRadiusDp, dpi, 96), inset, cardTop, spans);
            }
            // Making the geometry and getting the window manager to accept it are two different
            // costs, and the single number this used to report blamed whichever one the reader
            // already suspected.  They are timed apart from here on.
            const auto builtAt = std::chrono::steady_clock::now();
            HRGN region = CreateRegionFromSpans(spans);
            omni::diag::LatencyLog::Instance().Phase("window.region.build",
                std::chrono::steady_clock::now() - builtAt,
                static_cast<std::uint64_t>(spans.size()));
            if (region == nullptr) {
                return;
            }
            if (OffsetRgn(region, client.left, client.top) == ERROR) {
                DeleteObject(region);
                return;
            }
            // On success SetWindowRgn owns the region; on failure the caller keeps it.  The memo is
            // only written once the window actually carries the shape, so any failure here is retried
            // by the next call rather than remembered as done.
            //
            // bErase=TRUE asks the window manager to repaint the whole window synchronously before it
            // returns, and the recorder billed that to this call: 4-5.5 ms of every geometry commit,
            // paid again on every tick of a reveal.  There is nothing it needs to repaint.  The window
            // is already the size this silhouette is cut from, XAML holds the whole client at that
            // size, and DWM keeps the whole surface, so widening the clip reveals pixels that are
            // already correct and narrowing it hides pixels nobody asked about.  Asking the window
            // manager to skip the erase is therefore not a trade of smoothness for speed: the same
            // pixels are on screen either way, and one fewer full-window repaint per commit.
            if (SetWindowRgn(window, region, FALSE) == 0) {
                DeleteObject(region);
                return;
            }
            memo = LauncherRegionMemo{ true, client.left, client.top, width, height, shapeHeight, dpi };
        }
        // Both shapes of the launcher come out of here, which is why they cannot disagree.  Width is
        // a property of the preview switch and never of the shape, so opening or folding the card
        // leaves the pill exactly where it was; height is a property of the shape and the committed
        // content height.  Both numbers are client pixels, because XAML, the dp table and the window
        // region all live in the client, and the caller adds the frame back with ClientSizeToWindowSize.
        void LauncherClientPixelSize(int widthDp, bool expanded, int contentHeightDp, UINT dpi,
            int& width, int& height)
        {
            const int heightDp = expanded ? contentHeightDp + LauncherCardInsetYDp
                : LauncherIdleHeightDp;
            const int scale = dpi == 0 ? 96 : static_cast<int>(dpi);
            width = MulDiv(widthDp <= 0 ? LauncherWidthDp : widthDp, scale, 96);
            height = MulDiv(heightDp, scale, 96);
        }

        // The frame-inclusive window size the launcher has at the compact (preview-off) width.  The
        // left edge of the surface comes from this rather than from whatever the window happens to
        // measure at the moment, which is what lets the preview column open to the right while the
        // search box stays exactly where it was -- guide 3.1, and mocks 01/02/03 share one left edge.
        void CompactWindowSize(HWND window, UINT dpi, int& width, int& height)
        {
            LauncherClientPixelSize(insights::launcher::kCompactWidthDp, false,
                LauncherIdleHeightDp, dpi, width, height);
            ClientSizeToWindowSize(window, width, height);
        }

        // Left edge for a window of the given width: the compact left edge, pulled back inside the
        // work area so a wide preview surface cannot hang off the right of a narrow monitor.
        int AnchorLeft(int anchorCentreX, int windowWidth, int compactWidth, RECT const& work)
        {
            int left = anchorCentreX - compactWidth / 2;
            const int maxLeft = static_cast<int>(work.right) - windowWidth;
            if (left > maxLeft) {
                left = maxLeft;
            }
            return std::max(static_cast<int>(work.left), left);
        }

        std::wstring FormatMediaTimestamp(std::uint32_t seconds)
        {
            wchar_t buffer[32]{};
            swprintf_s(buffer, L"%02u:%02u:%02u", seconds / 3600u, (seconds % 3600u) / 60u, seconds % 60u);
            return buffer;
        }

        // What one position in `ListView.Items()` actually shows.  Guide 7.1 makes an expanded copy
        // group contribute rows of its own, so a list position is no longer the same thing as a
        // position in the daemon's batch, and every answer to "which file is this row?" has to go
        // through here instead of indexing the batch directly.  The two live in separate vectors
        // because only the daemon's batch is replaced wholesale by the next answer: a copy is
        // derived from it and dies with the expansion that produced it.
        struct RowSlot
        {
            // Into listedHits -- a row the daemon answered with.  -1 for everything else.
            int listed = -1;
            // Into copyHits -- a row this window synthesised for an open group.  -1 for everything
            // else, so listed == copy == -1 is the one row that names no file at all: the line that
            // says how many locations the wire never listed.
            int copy = -1;
        };

        // The rows and the batch offsets one open group owns.  Kept together so a re-render can
        // refresh a group in place instead of re-deriving every copy on every streamed batch.
        struct CopyGroup
        {
            // Where this group's rows start in copyHits, so RowSlot can name them by index.
            std::size_t firstHit{};
            // One row per entry of copyHits, index-parallel with it.
            std::vector<winrt::OmniRepere::ResultItem> items;
            // The line that counts the locations the wire never named, or null when the expansion
            // names them all.  Kept apart from items because it is the one row of a group that
            // names no file: it has no copyHits entry, so RowSlot has nothing to point at and the
            // row answers to no Open/Reveal/preview at all.
            winrt::OmniRepere::ResultItem overflow{ nullptr };
        };

        // One physical location of an open group, shaped like the hit the daemon would have
        // answered with for it.  Guide 7.1 makes a copy a row of this same list, so it gets the
        // same title, location, icon and inspector as an ordinary result.  What it deliberately
        // does not get: a duplicate badge of its own (the group already says how many locations
        // there are, and a copy that opens another copy list is not a thing), a page/media match
        // (that belongs to the content, not to this one location), or the parent's 修改时间/大小
        // -- leaving those absent is what makes the row ask the bounded stat worker for the file
        // it actually names instead of repeating the parent's numbers.
        SearchResult CopyRowHit(SearchResult const& parent, std::wstring const& path)
        {
            SearchResult copy;
            copy.objectId = parent.objectId;
            copy.kind = parent.kind;
            copy.path = path;
            const std::size_t separator = path.find_last_of(L"\\/");
            copy.name = separator == std::wstring::npos ? path : path.substr(separator + 1u);
            return copy;
        }

        // Paint the one row of an open group that names no file.  It does not go through RenderItem
        // because there is no hit behind it, and doing so would queue the stat and icon workers for
        // an empty path.  Both icon faces stay collapsed, which is the single exception to the rule
        // that a row shows exactly one of them: a count has no file family to show.  Everything the
        // row template actually draws -- title, location, hairline -- keeps its usual slot, so the
        // line costs exactly one ordinary row of height.
        void RenderOverflowRow(winrt::OmniRepere::ResultItem const& item, std::wstring const& text)
        {
            item.ObjectId(0);
            item.Title(winrt::hstring{ text });
            item.Path(winrt::hstring{});
            item.Location(winrt::hstring{});
            item.KindText(winrt::hstring{});
            item.Glyph(winrt::hstring{});
            item.Icon(nullptr);
            item.ShellIconVisibility(Visibility::Collapsed);
            item.ChipVisibility(Visibility::Collapsed);
            item.Evidence(winrt::hstring{});
            item.EvidenceVisibility(Visibility::Collapsed);
            item.Metadata(winrt::hstring{});
            item.MetadataVisibility(Visibility::Collapsed);
            item.ModifiedText(winrt::hstring{});
            item.SizeText(winrt::hstring{});
            item.DuplicateBadge(winrt::hstring{});
            item.DuplicateCount(0);
            item.DuplicateVisibility(Visibility::Collapsed);
            item.MediaHint(winrt::hstring{});
            item.MediaHintVisibility(Visibility::Collapsed);
            item.OfflineBadge(winrt::hstring{});
            item.OfflineVisibility(Visibility::Collapsed);
            item.ChevronGlyph(L"\xE70D");
            item.Expanded(false);
            item.PinnedExpanded(false);
        }

        std::vector<SearchResult> FreezeHitsToVisibleOrder(std::vector<SearchResult> const& hits, std::vector<std::uint64_t>& order)
        {
            if (order.empty()) {
                order.reserve(hits.size());
                for (SearchResult const& hit : hits) {
                    order.push_back(hit.objectId);
                }
                return hits;
            }

            std::unordered_map<std::uint64_t, SearchResult> hitsById;
            hitsById.reserve(hits.size());
            for (SearchResult const& hit : hits) {
                hitsById.emplace(hit.objectId, hit);
            }

            std::vector<SearchResult> ordered;
            ordered.reserve(hitsById.size());
            for (std::uint64_t const objectId : order) {
                auto found = hitsById.find(objectId);
                if (found != hitsById.end()) {
                    ordered.push_back(std::move(found->second));
                    hitsById.erase(found);
                }
            }
            for (SearchResult const& hit : hits) {
                // The loop above erased every hit it emitted, so erase() doubles as the
                // "not already listed" test. emplace() cannot be used here: the entry for
                // an already listed id is gone, so it re-inserted and appended the whole
                // batch a second time, duplicating every row on each batch after the first.
                if (hitsById.erase(hit.objectId) != 0) {
                    ordered.push_back(hit);
                }
            }

            order.clear();
            order.reserve(ordered.size());
            for (SearchResult const& hit : ordered) {
                order.push_back(hit.objectId);
            }
            return ordered;
        }

        // Splits one function's time into named laps.  LatencyLog can already say how long a whole
        // render pass took; what it could not say was where inside a function the time went, which is
        // how a row pass ended up costing 8 ms with 0.4 ms of it named.  Each lap bills the interval
        // since the last one, so the laps of a function add up to the function rather than
        // overlapping it -- the mistake the first version of the layout probes made.
        struct LapTimer
        {
            std::chrono::steady_clock::time_point at{ std::chrono::steady_clock::now() };

            void Lap(char const* name, std::uint64_t detail)
            {
                const auto now = std::chrono::steady_clock::now();
                omni::diag::LatencyLog::Instance().Phase(name, now - at, detail);
                at = now;
            }
        };

        // Puts a flag back the way it was found on scope exit.  The geometry pass has exactly one mode
        // that is meant to last one decision, and a fold that never reached the policy -- or a layout
        // read that threw on the way there -- must not leave it stuck there.
        struct RestoreFlag
        {
            explicit RestoreFlag(bool& flag) : target(flag), value(flag)
            {
            }
            RestoreFlag(RestoreFlag const&) = delete;
            RestoreFlag& operator=(RestoreFlag const&) = delete;
            ~RestoreFlag()
            {
                target = value;
            }

        private:
            bool& target;
            bool value;
        };

        // Hands a deferred obligation back on scope exit, whichever way the scope was left.  A render
        // pass that batches its geometry commit cannot afford to lose that commit to an exception on
        // the way out: a launcher that stops resizing is a worse failure than one that resizes twice.
        template <class Action>
        class DeferredAction
        {
        public:
            explicit DeferredAction(Action action) : action_(std::move(action))
            {
            }
            DeferredAction(DeferredAction const&) = delete;
            DeferredAction& operator=(DeferredAction const&) = delete;
            ~DeferredAction()
            {
                action_();
            }

        private:
            Action action_;
        };

        template <class Action>
        DeferredAction(Action) -> DeferredAction<Action>;

    }

    struct MainWindow::Implementation
    {
        std::mutex mutex;
        std::condition_variable signal;
        std::wstring pendingQuery;
        SearchFilters pendingFilters;
        SearchOptions pendingOptions;
        std::uint64_t searchGeneration = 0;
        std::uint64_t statusGeneration = 0;
        bool exitRequested = false;
        std::optional<std::thread> worker;
        std::optional<std::thread> statusWorker;
        bool launcherVisible = false;
        std::vector<SearchResult> hits;
        std::vector<std::uint64_t> visibleOrder;
        std::uint64_t visibleOrderGeneration = 0;
        // 9.2: instant of the first rendered batch for the current generation, plus the
        // flag recording whether the user already steered the visible list.
        std::chrono::steady_clock::time_point firstBatchAt{};
        bool resultsInteracted = false;
        Microsoft::UI::Dispatching::DispatcherQueue dispatcher{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer debounceTimer{ nullptr };
        // 8.5: the semantic refine waits for this settle pause; the lexical batch never does.
        Microsoft::UI::Dispatching::DispatcherQueueTimer refineTimer{ nullptr };
        // Options for the job currently queued for the worker. The stored preferences
        // live in pendingOptions, so the two-phase dispatch needs a separate slot.
        SearchOptions submittedOptions;
        std::uint64_t pendingTraceId{};
        // UI-thread-only 8.5 bookkeeping: the last dispatched text and when it went out.
        std::wstring lastDispatchedQuery;
        std::chrono::steady_clock::time_point lastInputAt{};
        // UI-thread-only state for the opt-in show and hide latency traces.
        std::uint64_t showTraceId{};
        winrt::event_token paintProbeToken{};
        bool paintProbeAttached{};
        // Row names are owed a pass (see SyncRowNames) and whether the layout hook that runs it
        // is on this list yet.  Both are UI-thread-only.
        bool rowNamesDirty = false;
        bool rowNamesAttached = false;
        winrt::event_token rowNamesToken{};
        // The render coalescer: one slot for the newest frame that has not been painted, whether its
        // trip to the UI thread is still queued, and when the last pass actually ran.  Under `mutex`
        // because the search worker fills the slot and the UI thread drains it.
        std::function<void()> pendingRender;
        // Whether the frame holding the slot ends an answer, and so is not subject to the spacing.
        bool pendingRenderNow = false;
        bool renderPumpQueued = false;
        std::chrono::steady_clock::time_point lastRenderAt{};
        HWND windowHandle = nullptr;
        HWND hotkeyWindow = nullptr;
        NOTIFYICONDATAW trayIcon{};
        bool trayAdded = false;
        bool hotkeyRegistered = false;
        std::wstring hotkeyStatus;
        std::wstring terminal = L"wt";
        std::wstring hotkey{ omni::insights::DefaultHotkey };
        Microsoft::UI::Xaml::Window settingsWindow{ nullptr };
        Windows::Foundation::Point pointerPosition{};
        bool hasPointerPosition = false;
        bool pointerControlsSelection = true;
        // UI-thread-only render state; never touched from the worker threads.
        std::vector<winrt::OmniRepere::ResultItem> rendered;
        // The rows the list actually shows, in list order: `hits` under the selected type tab and the
        // render cap.  A list position means a position in here, never in `hits`, so the Active
        // Result, Quick Look and the shell actions stay aimed at the row on screen whatever tab is
        // projected over the batch.
        std::vector<SearchResult> listedHits;
        // Every row the list holds, index-parallel with rowSlots and with `ListView.Items()`: the
        // parents above, each followed by the copies of whatever group is open.  The geometry pass
        // counts these, not `rendered`, because the copies take up exactly as much room as a parent
        // does -- which is what guide 7.2 means by "fixed height rows, the same semantics as an
        // ordinary result".
        std::vector<winrt::OmniRepere::ResultItem> rows;
        std::vector<RowSlot> rowSlots;
        // The copies an open group shows, synthesised from the batch the row already has.  Rebuilt
        // together with rowSlots in one call, so an index in rowSlots is only ever read against the
        // copyHits that were produced with it.
        std::vector<SearchResult> copyHits;
        // Bounded without a policy: guide 7.2 allows one hovered group and one pinned group, and
        // pinnedObjectId/hoverObjectId are the only keys this is ever asked for.
        std::unordered_map<std::int64_t, CopyGroup> copyGroups;
        std::vector<std::wstring> offlineRootPrefixes;
        std::int64_t hoverObjectId{};
        std::int64_t pinnedObjectId{};
        std::int64_t hoverCandidateId{};
        std::int64_t pendingChevronId{};
        std::uint64_t hoverGeneration{};
        bool pointerButtonDown{};
        bool listScrolling{};
        bool windowFocused = true;
        bool noMatchVisible{};
        bool reducedMotion{};
        insights::GuiTheme theme = insights::GuiTheme::System;
        insights::GuiDensity density = insights::GuiDensity::Standard;
        // The type tab the person selected.  UI-thread-only like the render state above it: this
        // thread reads it when it builds the filters for a request and when it projects the batch
        // it already has, and the worker never touches it.
        std::uint32_t typeFilter{};
        // The six tab counts are the histogram of the last batch answered WITHOUT an extension
        // filter.  Tabs 1..4 narrow the daemon answer now, so a filtered batch cannot describe the
        // other five tabs and has to leave the histogram alone.  typeFilterCountsQuery is the query
        // text that histogram belongs to -- blank means never counted -- and a tab whose counts
        // belong to another query shows its bare name rather than a stale number.
        std::array<std::size_t, omni::insights::TypeFilterCount> typeFilterCounts{};
        std::wstring typeFilterCountsQuery;
        // The unfiltered batch behind those six numbers, kept so a tab click can paint the slice it
        // is about to ask for instead of waiting for the answer.  UI-thread-only, and only read when
        // unfilteredHitsQuery still matches the text on screen.  Bounded by the answer it came from:
        // it is a copy of at most one generation batch, never a growing history.
        std::vector<SearchResult> unfilteredHits;
        std::wstring unfilteredHitsQuery;
        // Whether that batch is provably the whole answer -- it finished short of the top-K cap, so
        // no matching file can exist outside it.  Only then is the slice a tab paints the same list
        // the daemon would answer with, rather than an early look at it.
        bool unfilteredHitsComplete = false;
        // The query text of the generation on screen.  pendingQuery is the job queue and the worker
        // empties it as soon as it picks a job up, so the render path needs its own copy.  Both
        // fields here belong to a generation, so the mutex guards them.
        std::wstring generationQuery;
        // Whether the generation on screen asked for one type tab extension set; RenderResults
        // reads it to decide whether the batch may refresh the histogram.
        bool generationUsesExtensionFilter = false;
        std::uint32_t hoverDelayMs = insights::DefaultHoverDelayMs;
        std::size_t topK = DefaultTopK;
        std::wstring pendingAnnouncement;
        int currentHeightDp{};
        int targetHeightDp{};
        int revealFromDp{};
        // Guide 3.1 anchor in physical pixels: the pill's horizontal centre and its top edge, written
        // when the surface is placed and read by every later resize.  The anchor is stored instead of
        // read back off the rectangle, which is what stops a grow/fold pair from walking the window
        // a pixel at a time across the screen.
        int anchorCentreX{};
        int anchorTop{};
        // The preview switch owns the width and the shape owns the height.  Keeping them separate is
        // what makes "opening a card" and "opening the preview column" two independent changes.
        int surfaceWidthDp{ insights::launcher::kCompactWidthDp };
        // Guide 2.5/4.3: one GUI-global preview switch, off the first time and remembered after
        // that.  It owns the width of the surface; the shape still owns the height, which is what
        // keeps "open a card" and "open the preview column" two independent changes.
        bool previewEnabled{ false };
        // The height the card has committed to for this query session, owned by
        // insights::DecideLauncherHeight and stored back verbatim.  Growth follows the batches as
        // they land; a fold waits for the settle pause so the card cannot collapse between two
        // batches of one generation and grow back.
        // The fold that Defer parked, in dp, or 0 for none.
        int pendingRefitDp{};
        // Whether the batch currently on screen completed its generation.  A fold is only allowed
        // behind a final batch, because a bigger one may still be on its way.
        bool lastBatchFinal{ false };
        // True once the card's NULL clip has been submitted for the current shape.  A rectangle
        // needs no clip at all, so a resize loop in the card shape must stop re-submitting one.
        // The launcher has exactly two shapes: the pill on its plate while the query is empty, and the
        // full acrylic card once it carries results.  Which one is live decides the window rectangle,
        // so it is stored next to the height it belongs to.
        // The XAML comes up as the card, so the flag starts on the card side and the first
        // empty-query ShowLauncher is what switches it off.  Both shapes are painted by the window
        // itself - the plate and the card are one in-app AcrylicBrush, the pill an opaque fill - so the
        // HWND never needs a SystemBackdrop, and its own corners stay with DWM.
        bool chromeExpanded{ true };
        // Guide 2.6 S4: the expanded browsing mode.  It is a viewport flag, not a window: the list,
        // the query, the type tab, the preview switch, the Active Result and any pinned duplicate
        // group all survive a switch precisely because nothing but this flag and the ceiling change.
        bool expandedBrowse{};
        // Whether S4 came from the tray rather than from the compact surface.  Guide 2.6: an
        // expanded state that has no compact state behind it must let Esc hide the window outright
        // instead of folding into a compact surface nobody asked for.
        bool expandedFromTray{};
        // Guide 10.1: focus loss hides the compact surface by default; the expanded surface is the
        // user's browsing mode and opt-out of that is what "扩展浏览态可关闭" means.
        bool blurHideOnFocusLoss{ true };
        // Guide 5.2/10.1: on invoke, select the retained query (default) or clear it.
        bool selectAllOnInvoke{ true };
        // Guide 10.4 preview preferences: the hover delay is tunable and "off" is a legal choice, and
        // the switch itself may be pinned to a default instead of remembering the last choice.
        std::uint32_t previewHoverDelayMs{ insights::DefaultPreviewHoverDelayMs };
        bool previewRemember{ true };
        bool previewDefault{};
        // True for the duration of a preview generation the pointer started, so "关闭 hover 更新"
        // can drop the decode for pointer-driven selection while keyboard selection still enriches.
        bool previewFromHover{};
        // This window's own tracking menu (the four-item result menu, the tray menu).  Guide 12: a
        // menu opened by this window may not have its host destroyed by the focus loss the menu
        // itself causes.
        bool ownMenuInFlight{};
        // The tray's "open full search" is a request for the next ShowLauncher rather than a write
        // to expandedBrowse, because ShowLauncher owns the reset that makes a fresh invoke compact.
        bool openExpandedRequested{};
        // The pill brush captured from the XAML before the first shape switch, so switching back never
        // has to re-resolve a theme resource.
        Microsoft::UI::Xaml::Media::Brush pillBackground{ nullptr };
        // Likewise for the root grid: the card shape comes back with the XAML acrylic rather than
        // with the one-pixel rim brush the resting shape paints.
        Microsoft::UI::Xaml::Media::Brush cardBackground{ nullptr };
        // The click-through layered window that carries the resting pill's antialiased edge.  Owned
        // by the launcher so the window manager cannot leave it behind the pill it edges; every path
        // that hides or reshapes the launcher hides it, and ApplyLauncherRegion re-presents it.
        std::chrono::steady_clock::time_point revealStarted{};
        Microsoft::UI::Dispatching::DispatcherQueueTimer busyTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer hoverTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer collapseTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer scrollSettleTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer announceTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer revealTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer refitTimer{ nullptr };
        // Re-arms the render coalescer when a frame arrives inside RenderCoalesceMs of the last pass.
        Microsoft::UI::Dispatching::DispatcherQueueTimer renderTimer{ nullptr };
        // Diagnostic heartbeat.  A queue-wait number alone cannot say whether the UI thread was inside
        // something for those milliseconds or merely did not dispatch, and those two need opposite
        // fixes; a beat that names its own gap answers it without wrapping the code being measured.
        Microsoft::UI::Dispatching::DispatcherQueueTimer beatTimer{ nullptr };
        std::chrono::steady_clock::time_point lastBeat{};
        // Posted and not yet run.  Posted by any thread, read by the one that runs it.
        std::atomic<int> queuedCallbacks{};
        // One deferred re-read of the inspector column's demand, re-armed by every change to what the
        // column holds.  Non-repeating and stopped before it fires by the next change.
        Microsoft::UI::Dispatching::DispatcherQueueTimer previewMeasureTimer{ nullptr };
        // Fires when a burst of fold requests has quietened down, to hand the last one to the window.
        // Non-repeating and re-armed by every parked fold; parkedSince bounds it by GeometryHoldMaxMs.
        Microsoft::UI::Dispatching::DispatcherQueueTimer geometryHoldTimer{ nullptr };
        // The fold the hold is standing on, in dp, or 0 for none, plus the moment the hold began.
        // UI-thread-only, like every other number in the geometry pass.
        int parkedHeightDp{};
        std::chrono::steady_clock::time_point parkedSince{};
        // True only while the hold's own commit is running, so a commit is never parked by itself.
        bool flushingParkedHeight{ false };
        // Down for the duration of one render pass so the pass commits one geometry, not four.  Pending
        // records that something asked while it was down; animate is sticky, because a ramp that was
        // asked for once must not be quietly downgraded by a second caller inside the same frame.
        bool geometryBatching{ false };
        bool geometryBatchPending{ false };
        bool geometryBatchAnimate{ false };
        // Guide 6.1: the card body the inspector column is asking for, in dp; 0 with the preview
        // closed.  UI-thread-only -- it is measured off the panel on screen and spent by the geometry
        // pass, and nothing off the UI thread has any use for it.
        // The silhouette the window currently carries.  UI-thread-only, like the region itself.
        LauncherRegionMemo regionMemo;
        // How far down the committed rectangle the reveal has clipped the silhouette, in physical
        // pixels; 0 whenever the window is wearing its full shape.  UI-thread-only, like the memo.
        int revealClipPx{};
        int previewBodyDp = 0;
        bool measuringPreviewBody = false;
        // One-shot: the next height decision folds with no slack band.  Only the release of a preview
        // demand sets it, because that fold is the user withdrawing the demand rather than the batch
        // arithmetic the band exists to ignore.
        bool releasingPreviewBody = false;
        // Worker-thread queues: bounded, drained by the status worker.
        std::deque<std::uint64_t> pendingCancels;
        std::deque<std::uint32_t> pendingControls;
        std::uint64_t inFlightRequestId{};
        bool searchInFlight{};
        bool indexPaused{};
        // Guide 6.1: the preview column.  previewActive only records that a generation is armed;
        // everything except previewRequests is UI-thread-only, and the request slot is the single
        // bounded hand-off to the preview worker -- it is always replaced rather than appended, so
        // no unbounded queue can form.
        bool previewActive{};
        std::uint64_t previewGeneration{};
        SearchResult previewHit;
        omni::insights::QuickLookContent previewContent;
        std::wstring previewPath;
        // One entry per outstanding daemon preview request.  `neighbor` marks the prefetch half of
        // the window: its answer fills the cache and is never shown, so a prefetched row cannot
        // reparent the inspector away from the row the person is actually looking at.
        struct PreviewRequest
        {
            std::uint64_t generation{};
            std::wstring path;
            // The hit the request was made for.  Only the prefetch rows need it -- the selected row
            // resolves through previewHit again on arrival, which is what keeps a stale snapshot from
            // describing the column.
            SearchResult hit;
            bool neighbor{};
        };
        std::deque<PreviewRequest> previewRequests;
        // The speculative half of the same bounded budget: the active row and the rows around it no
        // longer share a queue, because sharing one meant a neighbour request that took 214 ms on the
        // daemon held the row the person is looking at behind it.  Both queues are bounded (one entry
        // and MaxPreviewNeighborhood), so the second lane costs one thread and no new peak.
        std::deque<PreviewRequest> previewSpeculative;
        std::optional<std::thread> previewWorker;
        std::optional<std::thread> previewSpeculativeWorker;
        // One-shot, and set when the warm-up is *attempted* rather than when it succeeds: a card
        // that was already open when the timer fired must not be re-warmed behind the user.
        bool rowsWarmed{};
        std::int32_t warmAttempts{};
        // What the slices borrowed from the launcher between two ticks.  Slices are separate
        // dispatcher callbacks, so the geometry that makes an empty list measurable has to live
        // in the window rather than on a stack frame; it is handed back whole the moment the
        // warm-up finishes or breaks off.  UI-thread-only, like the warm-up itself.
        std::int32_t warmRowsDone{};
        bool warmGeometryLive{};
        Microsoft::UI::Xaml::Visibility warmHostVisibility{
            Microsoft::UI::Xaml::Visibility::Collapsed };
        Microsoft::UI::Xaml::Visibility warmListVisibility{
            Microsoft::UI::Xaml::Visibility::Collapsed };
        double warmListMaxHeight{ std::numeric_limits<double>::quiet_NaN() };
        // The mutation counter and the value it held when the warm-up first touched the list.  Two
        // slices are two dispatcher callbacks, so an answer can land between them, and the only
        // question the warm-up has to answer about the list is whether that happened.  Counting
        // rows does not answer it -- an answer can hold exactly as many rows as the warm-up.
        std::uint64_t listMutations{};
        std::uint64_t warmListEpoch{};
        Microsoft::UI::Dispatching::DispatcherQueueTimer warmTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer previewTimer{ nullptr };
        // Guide 73: the decoded surface the inspector is showing, kept so that closing and reopening
        // the column on the row the person is looking at costs a lookup rather than a file read.
        // Declared per AGENTS 37 --
        //   purpose   : replay a reopened preview without the daemon round trip and without a decode;
        //   key       : the SOURCE file (normalised path + (size, mtime) stamp) and the decode width,
        //               because a 256 px surface may not stand in for another size;
        //   max bytes : insights::MaxPreviewCacheBytes;
        //   max entries: insights::MaxPreviewCacheEntries;
        //   eviction  : MRU, and the front entry (the row on screen) is never evicted;
        //   invalidation: the SOURCE (size, mtime) stamp the key carries.  The preview file the value
        //               names is never probed: the daemon rewrites it in place, so its own mtime says
        //               nothing, and a synchronous stat here is the exact stall the cache removes.
        // UI-thread-only, exactly like the preview state above it.
        struct PreviewValue
        {
            // The painted surface.  It is a WriteableBitmap that the window fills itself from a
            // decoded PreviewSurface; it used to be a BitmapImage pointed at the daemon's cache file,
            // which made every picture cost a second file open and a XAML-side decode.  Both derive
            // from ImageSource, which is what the Image element actually wants.
            Microsoft::UI::Xaml::Media::ImageSource bitmap{ nullptr };
            // The preview file this surface was decoded from.  Empty until the daemon has named one.
            // The cache key is NOT this path: the key names the SOURCE file, the only identity whose
            // size and mtime actually change when the picture changes.
            std::wstring source;
        };
        using PreviewCacheMap = omni::insights::PreviewCache<PreviewValue>;
        using PreviewCacheEntries = std::vector<typename PreviewCacheMap::Entry>;
        PreviewCacheMap previewCache{ omni::insights::MaxPreviewCacheBytes,
            omni::insights::MaxPreviewCacheEntries };
        // The preview file the Image element holds right now.  Applying that same file again is a
        // no-op, which is what makes the redundant repaint after a worker returns cost nothing.
        std::wstring previewShownSource;
        // The picture the worker has been asked for and has not answered yet.  It is what lets a row
        // that wants a picture keep the one already on screen instead of folding to text and growing
        // back a moment later: the card resizes once, when the new surface arrives, not twice.
        bool previewImagePending{};
        // The preview trace for the current Active Result; 0 means none is open.  A preview is timed
        // from the keystroke to the frame the picture reaches the screen, which is a different end
        // point from the one the list uses, so it needs a trace of its own.
        std::uint64_t previewTraceId{};
        // The keystroke that moved the Active Result, recorded only while a diagnostics session is
        // live.  A preview is owed an answer about the wait a person feels, which starts on the arrow
        // key and not on the call that finally tells the column a new row is active; the list repaint
        // inside MoveActiveResult sits in between and has never been named.
        std::chrono::steady_clock::time_point navKeyAt{};
        // Presentation-only file metadata.  metaRequests is the single bounded hand-off to the
        // stat worker; metaCache is UI-thread-only and the worker only ever returns values.
        omni::insights::FileMetaCache metaCache;
        std::deque<std::wstring> metaRequests;
        // What the stat worker has answered and the UI thread has not folded in yet, plus the flag
        // saying a merge pass is already queued.  Both under `mutex`; the pair is what turns one
        // dispatcher item into the whole batch instead of one item per stat.
        std::deque<std::pair<std::wstring, omni::insights::FileMeta>> metaResults;
        bool metaApplyScheduled{};
        std::optional<std::thread> metaWorker;
        // Doc 57.3 leading file-type icon.  iconRequests is the bounded hand-off to the shell
        // worker; iconCache is UI-thread-only and holds one painted surface per family, the null
        // surface being the record that the shell has no icon for that family.
        std::deque<std::wstring> iconRequests;
        std::deque<std::pair<std::wstring, Microsoft::UI::Xaml::Media::ImageSource>> iconCache;
        // As for metaResults: resolved frames waiting for one merged paint pass on the UI thread.
        std::deque<std::pair<std::wstring, platform::ShellIconFrame>> iconResults;
        bool iconApplyScheduled{};
        std::optional<std::thread> iconWorker;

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
            if (statusWorker) {
                statusWorker->join();
            }
            if (previewWorker) {
                previewWorker->join();
            }
            if (previewSpeculativeWorker) {
                previewSpeculativeWorker->join();
            }
            if (metaWorker) {
                metaWorker->join();
            }
            if (iconWorker) {
                iconWorker->join();
            }
            if (windowHandle != nullptr) {
                RemoveWindowSubclass(windowHandle, MainWindow::ShellWindowProc, 1);
            }
            if (hotkeyRegistered && hotkeyWindow != nullptr) {
                UnregisterHotKey(hotkeyWindow, HotkeyId);
            }
            if (hotkeyWindow != nullptr) {
                DestroyWindow(hotkeyWindow);
                hotkeyWindow = nullptr;
            }
            if (trayAdded) {
                Shell_NotifyIconW(NIM_DELETE, &trayIcon);
            }
            settingsWindow = nullptr;
            beatTimer = nullptr;
            busyTimer = nullptr;
            hoverTimer = nullptr;
            collapseTimer = nullptr;
            scrollSettleTimer = nullptr;
            announceTimer = nullptr;
            revealTimer = nullptr;
            refitTimer = nullptr;
            refineTimer = nullptr;
            previewTimer = nullptr;
            previewMeasureTimer = nullptr;
            geometryHoldTimer = nullptr;

        }
    };

    MainWindow::MainWindow()
    {
        InitializeComponent();
        // The generated MainWindow.xaml.g.hpp is not compiled by this project, so the
        // hand-written IComponentConnector implementation below is the only source
        // of field wiring. controlNames is the generated connector field list for this page;
        // Connect is idempotent, so a XAML runtime that does raise Connect stays correct.
        if (auto content = Content().try_as<Microsoft::UI::Xaml::FrameworkElement>()) {
            const auto controlNames = std::to_array<const wchar_t*>({
                L"RootGrid", L"LauncherSurface", L"FilterPanel", L"StatusPanel",
                L"ResultsCard", L"ResultsHost", L"DetailsPanel",
                L"DetailsPathText", L"DetailsModifiedText", L"DetailsSizeText", L"DetailsTypeText",
                L"DetailsMediaLabel", L"DetailsStatusLabel", L"DetailsMediaText", L"DetailsStatusText",
                L"DetailsOpenButton", L"DetailsRevealButton", L"DetailsPreview", L"DetailsPreviewScroll",
                L"DetailsPreviewImage", L"DetailsIcon", L"DetailsChip", L"DetailsShellIcon",
                L"DetailsTitle", L"DetailsSubtitle", L"ResultHeader", L"ResultList",
                L"NoMatchPanel", L"NoMatchText", L"StatusText",
                L"BusyText", L"LiveRegion", L"AllFilter", L"DocumentFilter",
                L"ImageFilter", L"VideoFilter", L"AudioFilter", L"OtherFilter",
                 L"SearchBox", L"PillHost", L"PreviewToggle", L"PreviewBox"
            });
            for (const auto* name : controlNames) {
                if (auto element = content.FindName(name)) {
                    MainWindowT<MainWindow>::Connect(0, element);
                }
            }
        }
        implementation = std::make_unique<Implementation>();
        implementation->dispatcher = DispatcherQueue();
        // A row's automation name belongs to the container that shows it, and the container is
        // only knowable once the virtualizing generator has finished placing rows, which is
        // here.  The hook lives as long as the list does -- the list is what raises it, so there
        // is nothing for it to outlive -- and while nothing is owed it costs one bool.
        if (ResultList()) {
            implementation->rowNamesAttached = true;
            implementation->rowNamesToken = ResultList().LayoutUpdated(
                [this](IInspectable const&, IInspectable const&) { SyncRowNames(); });
        }
        auto timer = DispatcherQueue().CreateTimer();
        timer.Interval(std::chrono::milliseconds{ CoalesceInputDelayMs });
        timer.IsRepeating(false);
        timer.Tick([weak = get_weak()](auto const&, auto const&)
        {
            if (auto window = weak.get()) {
                window->SubmitPendingSearch();
            }
        });
        implementation->debounceTimer = std::move(timer);
        // 8.5: the settle timer gates only the semantic ANN leg, never the lexical batch.
        implementation->refineTimer = CreateTimer(QuerySettleDelayMs, false,
            [this] { RequestSemanticRefine(); });
        implementation->busyTimer = CreateTimer(BusyDelayMs, false, [this] { ShowDelayedBusy(); });
        implementation->hoverTimer = CreateTimer(
            static_cast<int>(insights::DefaultHoverDelayMs), false,
            [this] { CompleteDuplicateHover(); });
        implementation->collapseTimer = CreateTimer(HoverCollapseDelayMs, false, [this] { ExpireHoverCollapse(); });
        implementation->scrollSettleTimer = CreateTimer(ScrollSettleDelayMs, false,
            [this] { SetListScrolling(false); });
        // 18.2: the settle pause in front of the one and only R1 action of the preview column.
        implementation->previewTimer = CreateTimer(PreviewEnrichDelayMs, false, [this]
        {
            if (!implementation || !implementation->previewActive) {
                return;
            }
            RequestPreviewImage(implementation->previewGeneration, implementation->previewPath);
        });
        implementation->announceTimer = CreateTimer(AnnounceDelayMs, false, [this] { FlushAnnouncement(); });
        implementation->revealTimer = CreateTimer(RevealTickMs, true, [this] { AdvanceReveal(); });
        implementation->refitTimer = CreateTimer(GeometrySettleDelayMs, false,
            [this] { RefitLauncherHeight(); });
        implementation->renderTimer = CreateTimer(RenderCoalesceMs, false,
            [this] { ScheduleRender(); });
        implementation->previewMeasureTimer = CreateTimer(PreviewMeasureDelayMs, false,
            [this] { UpdatePreviewBodyDp(); });
        implementation->geometryHoldTimer = CreateTimer(GeometryHoldMs, false,
            [this] { FlushParkedLauncherHeight(); });
        // Diagnostics only, and deliberately outside the slow-callback gate: a beat that never
        // recorded a gap proves the thread was alive and idle while a callback sat queued.
        implementation->beatTimer = CreateTimer(UiBeatIntervalMs, true, [this] { RecordUiBeat(); });
        implementation->lastBeat = std::chrono::steady_clock::now();
        if (omni::diag::LatencyLog::Instance().Enabled() && implementation->beatTimer != nullptr) {
            implementation->beatTimer.Start();
        }
        // The preview box band belongs to the launcher design table, because the height arithmetic
        // that decides how tall the card has to be reads the same two numbers.
        if (auto box = PreviewBox()) {
            box.MinHeight(launcher::kPreviewBoxMinDp);
            box.MaxHeight(launcher::kPreviewBoxMaxDp);
        }
        // The inspector measures its own demand, so the two moments that can change it -- the
        // snippet reflowing and the panel being laid out at a new height -- both ask for a fresh
        // reading.  Attached in code because the generated accessors a XAML-declared handler needs
        // are not compiled by this project.
        if (auto scroll = DetailsPreviewScroll()) {
            scroll.ViewChanged([this](IInspectable const&, ScrollViewerViewChangedEventArgs const&)
            {
                UpdatePreviewBodyDp();
            });
        }
        if (auto panel = DetailsPanel()) {
            panel.SizeChanged([this](IInspectable const&, SizeChangedEventArgs const&)
            {
                UpdatePreviewBodyDp();
            });
        }

        const HWND windowHandle = winrt::Microsoft::UI::GetWindowFromWindowId(AppWindow().Id());
        implementation->windowHandle = windowHandle;
        implementation->hotkeyWindow = windowHandle;
        // The launcher is frameless.  OverlappedPresenter::SetBorderAndTitleBar(false, false) is the
        // documented way to ask for that and it cannot be used: it re-enters this window from inside
        // itself (Windowing.Core UpdateStyles -> SetFeatureStyles -> SetWindowLong -> the window's own
        // WndProc -> AppWindowTitleBar::EvaluateNativeInitialization -> UninitializeTitleBarNative)
        // and frees the caption-button UIA provider while it is still referenced, which raises
        // 0xc0000005 about six seconds after start-up on this machine.  Measured with cdb against the
        // binary of 2026-10-17 19:17, deterministic.  The style bits that call would have cleared are
        // cleared once here instead, before XAML measures anything, and no presenter API that touches
        // styles is called afterwards.
        if (auto presenter = AppWindow().Presenter().try_as<Microsoft::UI::Windowing::OverlappedPresenter>()) {
            presenter.IsResizable(false);
            presenter.IsMinimizable(false);
            presenter.IsMaximizable(false);
            presenter.IsAlwaysOnTop(false);
        }
        StripNonClientStyles(windowHandle);
        // The supported way to round an ordinary window rectangle -- DWM rounds it and antialiases it --
        // is what the populated card and the advanced surface rely on.  It cannot help the resting
        // pill: DWM only rounds a rectangle, at a radius it chooses, never the height-over-two stadium
        // of 蓝色流韵中的极简搜索栏.png.  The attribute first exists in Windows 11 build 19041 and
        // answers E_INVALIDARG below that (this development machine is 19045/Windows 10, measured);
        // there is nothing to undo in that case, so the result is not consumed.
        const DWM_WINDOW_CORNER_PREFERENCE cornerPreference = DWMWCP_ROUND;
        DwmSetWindowAttribute(windowHandle, DWMWA_WINDOW_CORNER_PREFERENCE, &cornerPreference,
            sizeof(cornerPreference));
        // There is no per-pixel alpha on this stack, and that is now a measurement rather than an
        // assumption.  With the root grid transparent, and with a frame extended into the client area
        // on all four sides, a 1x1 DwmEnableBlurBehindWindow region, WS_EX_NOREDIRECTIONBITMAP and a
        // composition backdrop tried separately and in pairs, every client pixel still composited
        // opaque: over a checkerboard desktop the interior stayed a solid rectangle and only the DWM
        // border band outside the swapchain showed the desktop through.  The silhouette is therefore
        // the window region, and no frame extension is asked for -- an extended frame only adds a
        // sheet of paint that the region then has to hide.

        NOTIFYICONDATAW& tray = implementation->trayIcon;
        tray.cbSize = sizeof(tray);
        tray.hWnd = windowHandle;
        tray.uID = 1;
        tray.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        tray.uCallbackMessage = TrayCallbackMessage;
        // 31.1/6.5: the tray and the window chrome carry the first-party glyph rather
        // than the generic application icon. LoadIconW returns a shared handle owned by
        // the resource loader, so it must not be destroyed here.
        HICON const appIcon = LoadIconW(GetModuleHandleW(nullptr), MAKEINTRESOURCEW(IDI_APPICON));
        tray.hIcon = appIcon != nullptr ? appIcon : LoadIconW(nullptr, IDI_APPLICATION);
        if (appIcon != nullptr) {
            SendMessageW(windowHandle, WM_SETICON, ICON_SMALL, reinterpret_cast<LPARAM>(appIcon));
            SendMessageW(windowHandle, WM_SETICON, ICON_BIG, reinterpret_cast<LPARAM>(appIcon));
        }
        wcscpy_s(tray.szTip, L"OmniRepere Quick Search");
        implementation->trayAdded = Shell_NotifyIconW(NIM_ADD, &tray) != FALSE;
        std::wstring hotkey{ omni::insights::DefaultHotkey };
        try {
            SearchClient client;
            std::wstring storedHotkey = client.GetSetting(L"gui.hotkey");
            if (!storedHotkey.empty()) {
                hotkey = std::move(storedHotkey);
            }
            std::wstring storedTerminal = client.GetSetting(L"gui.terminal");
            if (!storedTerminal.empty()) {
                implementation->terminal = std::move(storedTerminal);
            }
            implementation->hoverDelayMs = insights::HoverDelayFromSetting(
                client.GetSetting(L"gui.duplicate_hover_delay"), client.GetSetting(L"gui.duplicate_hover_expand"));
            implementation->reducedMotion = insights::ReducedMotionFromPreference(
                client.GetSetting(L"gui.reduced_motion"));
            implementation->theme = insights::ThemeFromSetting(client.GetSetting(L"gui.theme"));
            implementation->density = insights::DensityFromSetting(client.GetSetting(L"gui.density"));
            implementation->previewEnabled = insights::ToggleFromSetting(
                client.GetSetting(L"gui.preview"), false);
            implementation->previewDefault = insights::ToggleFromSetting(
                client.GetSetting(L"gui.preview_default"), false);
            implementation->previewRemember = insights::ToggleFromSetting(
                client.GetSetting(L"gui.preview_remember"), true);
            implementation->previewHoverDelayMs = insights::PreviewHoverDelayFromSetting(
                client.GetSetting(L"gui.preview_hover_delay"));
            implementation->blurHideOnFocusLoss = insights::ToggleFromSetting(
                client.GetSetting(L"gui.blur_hide"), true);
            implementation->selectAllOnInvoke = insights::ToggleFromSetting(
                client.GetSetting(L"gui.invoke_select_all"), true);
        }
        catch (...) {
        }
        // Guide 2.5: the preview default is a floor rather than a memory when remembering is off.
        if (!implementation->previewRemember) {
            implementation->previewEnabled = implementation->previewDefault;
        }
        if (auto content = Content().try_as<Microsoft::UI::Xaml::FrameworkElement>()) {
            content.RequestedTheme(implementation->theme == insights::GuiTheme::Light
                ? ElementTheme::Light
                : implementation->theme == insights::GuiTheme::Dark ? ElementTheme::Dark
                : ElementTheme::Default);
        }
        ApplyDensity();
        implementation->hoverTimer.Interval(std::chrono::milliseconds{ implementation->hoverDelayMs == 0
            ? 1 : static_cast<int>(implementation->hoverDelayMs) });
        PreviewToggle().IsChecked(implementation->previewEnabled);
        if (implementation->previewTimer) {
            // Guide 10.4: the hover refresh delay is a user choice.  PreparePreview re-sets it per
            // request because the keyboard path keeps its own short enrich delay.
            implementation->previewTimer.Interval(std::chrono::milliseconds{
                static_cast<int>(implementation->previewHoverDelayMs == 0
                    ? insights::DefaultPreviewHoverDelayMs
                    : implementation->previewHoverDelayMs) });
        }
        ApplySurfaceWidth();
        implementation->topK = ParseTopK();
        implementation->hotkey = hotkey;
        SetWindowSubclass(windowHandle, ShellWindowProc, 1, reinterpret_cast<DWORD_PTR>(this));
        EnsureHotkeyRegistered();
        implementation->worker = std::thread{ [this] { SearchWorker(); } };
        implementation->statusWorker = std::thread{ [this] { StatusWorker(); } };
        // The resting pill is a solid fill and the pill on the card is the themed one, so the brush the
        // populated shape comes back with is captured once here, before the first shape switch,
        // because SetLauncherChrome replaces it wholesale.
        if (const auto pillBrush = SearchBox().Background()) {
            implementation->pillBackground = pillBrush;
        }
        if (const auto rootBrush = RootGrid().Background()) {
            implementation->cardBackground = rootBrush;
        }
        // The first decode this worker performs costs 8-9 ms on this machine -- activating the
        // codec DLL, creating WIC's factory and instantiating a JPEG decoder -- and it was paid by
        // whichever picture the user asked for first, while the column sat empty.  The worker lives
        // for the window, so it starts with the window and warms the codec before it is needed.
        implementation->previewWorker = std::thread{ [this] { PreviewWorker(false); } };
        implementation->warmTimer = CreateTimer(WarmPresentationDelayMs, true,
            [this] { WarmResultRows(); });
        implementation->warmTimer.Start();
        AdjustWindowBounds(LauncherIdleHeightDp);
        HideLauncher();

    }

    MainWindow::~MainWindow() = default;

    Microsoft::UI::Dispatching::DispatcherQueueTimer MainWindow::CreateTimer(int intervalMs, bool repeating,
        std::function<void()> action)
    {
        auto timer = DispatcherQueue().CreateTimer();
        timer.Interval(std::chrono::milliseconds{ intervalMs > 0 ? intervalMs : 1 });
        timer.IsRepeating(repeating);
        timer.Tick([weak = get_weak(), action = std::move(action),
            intervalMs](auto const&, auto const&)
        {
            if (action && weak.get()) {
                // The interval names which timer it was; the cost names what its action spent.
                const omni::diag::ScopedSlowPhase tickCost("ui.timer", SlowCallbackUs,
                    static_cast<std::uint64_t>(intervalMs));
                action();
            }
        });
        return timer;
    }

    void MainWindow::PostToUi(std::function<void()> action)
    {
        if (!implementation || !action) {
            return;
        }
        // Nothing between here and `action()` is measured, so the wait a queued callback spends
        // behind an occupied dispatcher was invisible: a frame that took 3 ms to run but 30 ms to
        // start looked like a 3 ms frame.  The enqueue instant is captured outside the lambda so the
        // phase names the queue, not the work.
        const auto postedAt = std::chrono::steady_clock::now();
        const auto queued = static_cast<std::uint64_t>(
            implementation->queuedCallbacks.fetch_add(1, std::memory_order_relaxed) + 1);
        implementation->dispatcher.TryEnqueue([weak = get_weak(), action = std::move(action),
            postedAt, queued, this]
        {
            if (const auto window = weak.get()) {
                implementation->queuedCallbacks.fetch_sub(1, std::memory_order_relaxed);
                // detail is how many were in front of it -- a long wait with none queued is a blocked
                // thread, a long wait with ten queued is a queue.
                omni::diag::LatencyLog::Instance().Phase("ui.queue",
                    std::chrono::steady_clock::now() - postedAt, queued);
                const omni::diag::ScopedSlowPhase runCost("ui.run", SlowCallbackUs);
                action();
            }
        });
    }

    // One slot, not a queue: a render action describes the whole batch, so a newer one makes an
    // older one worthless rather than next in line.  Dropping it is the point -- the daemon answers a
    // keystroke with a streaming frame and a final frame, and painting the superseded frame is work
    // spent on an answer nobody ever sees.  The flag travels with the frame it belongs to, because it
    // is the frame that wins the slot that decides whether a spacing window still applies.
    void MainWindow::PostRender(std::function<void()> action, bool paintNow)
    {
        if (!implementation || !action) {
            return;
        }
        bool enqueue = false;
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->pendingRender = std::move(action);
            implementation->pendingRenderNow = paintNow;
            if (!implementation->renderPumpQueued) {
                implementation->renderPumpQueued = true;
                enqueue = true;
            }
        }
        if (!enqueue) {
            return;
        }
        if (!implementation->dispatcher.TryEnqueue([weak = get_weak()]
            {
                if (const auto window = weak.get()) {
                    window->ScheduleRender();
                }
            })) {
            std::lock_guard lock{ implementation->mutex };
            implementation->renderPumpQueued = false;
            implementation->pendingRender = nullptr;
            // The urgency belongs to the frame, and the frame is gone, so the two are cleared as one.
            implementation->pendingRenderNow = false;
        }
    }

    // The UI-thread half.  A frame that lands inside RenderCoalesceMs of the pass before it is parked
    // and re-armed rather than painted, so two frames arriving in the same breath become one pass;
    // the timer is not repeating, so every park has to re-arm it or the frame is lost.  The re-arm
    // runs out the window that is already open rather than opening a fresh one, which is what keeps a
    // parked frame one window away from the keyboard instead of two.
    void MainWindow::ScheduleRender()
    {
        if (!implementation) {
            return;
        }
        std::function<void()> action;
        bool paintNow = false;
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->renderPumpQueued = false;
            action = std::move(implementation->pendingRender);
            implementation->pendingRender = nullptr;
            paintNow = implementation->pendingRenderNow;
            implementation->pendingRenderNow = false;
            if (!action) {
                return;
            }
            const auto now = std::chrono::steady_clock::now();
            // Spacing exists to skip a pass the next frame would have superseded.  A frame that ends
            // an answer has no next frame, so parking it saves nothing and spends the one delay a
            // person actually feels: the list going still while the keyboard keeps typing.
            if (!paintNow
                && implementation->lastRenderAt != std::chrono::steady_clock::time_point{}
                && implementation->renderTimer) {
                const auto sinceRenderMs = std::chrono::duration_cast<std::chrono::milliseconds>(
                    now - implementation->lastRenderAt).count();
                const int waitMs = omni::insights::RemainingPacingDelayMs(sinceRenderMs,
                    RenderCoalesceMs);
                if (waitMs > 0) {
                    implementation->pendingRender = std::move(action);
                    implementation->renderTimer.Interval(std::chrono::milliseconds{ waitMs });
                    implementation->renderTimer.Start();
                    return;
                }
            }
            implementation->lastRenderAt = now;
        }
        // Outside the lock: a render pass reads the rows, and reads the same mutex to do it.
        const omni::diag::ScopedSlowPhase pumpCost("ui.pump", SlowCallbackUs);
        action();
    }

    void MainWindow::ApplyPreferences()
    {
        if (!implementation) {
            return;
        }
        const std::wstring previousHotkey = implementation->hotkey;
        const std::wstring previousTerminal = implementation->terminal;
        std::wstring hotkey = previousHotkey;
        std::wstring terminal = previousTerminal;
        std::uint32_t hoverDelayMs = implementation->hoverDelayMs;
        bool reducedMotion = implementation->reducedMotion;
        insights::GuiTheme theme = implementation->theme;
        insights::GuiDensity density = implementation->density;
        SearchOptions searchOptions = implementation->pendingOptions;
        std::uint32_t previewHoverDelayMs = implementation->previewHoverDelayMs;
        bool previewRemember = implementation->previewRemember;
        bool previewDefault = implementation->previewDefault;
        bool blurHideOnFocusLoss = implementation->blurHideOnFocusLoss;
        bool selectAllOnInvoke = implementation->selectAllOnInvoke;
        try {
            SearchClient client;
            std::wstring storedHotkey = client.GetSetting(L"gui.hotkey");
            if (!storedHotkey.empty()) {
                hotkey = std::move(storedHotkey);
            }
            std::wstring storedTerminal = client.GetSetting(L"gui.terminal");
            if (!storedTerminal.empty()) {
                terminal = std::move(storedTerminal);
            }
            hoverDelayMs = insights::HoverDelayFromSetting(
                client.GetSetting(L"gui.duplicate_hover_delay"),
                client.GetSetting(L"gui.duplicate_hover_expand"));
            reducedMotion = insights::ReducedMotionFromPreference(client.GetSetting(L"gui.reduced_motion"));
            theme = insights::ThemeFromSetting(client.GetSetting(L"gui.theme"));
            density = insights::DensityFromSetting(client.GetSetting(L"gui.density"));
            searchOptions.fuzzy = insights::SearchFuzzyFromPreference(client.GetSetting(L"gui.search_fuzzy"));
            searchOptions.semantic = insights::SearchSemanticFromPreference(client.GetSetting(L"gui.search_semantic"));
            previewHoverDelayMs = insights::PreviewHoverDelayFromSetting(
                client.GetSetting(L"gui.preview_hover_delay"));
            previewRemember = insights::ToggleFromSetting(
                client.GetSetting(L"gui.preview_remember"), true);
            previewDefault = insights::ToggleFromSetting(
                client.GetSetting(L"gui.preview_default"), false);
            blurHideOnFocusLoss = insights::ToggleFromSetting(
                client.GetSetting(L"gui.blur_hide"), true);
            selectAllOnInvoke = insights::ToggleFromSetting(
                client.GetSetting(L"gui.invoke_select_all"), true);
        }
        catch (...) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->pendingOptions = searchOptions;
        }

        UINT previousModifiers = 0;
        UINT previousVirtualKey = 0;
        UINT newModifiers = 0;
        UINT newVirtualKey = 0;
        const bool previousValid = ParseHotkey(previousHotkey, previousModifiers, previousVirtualKey);
        const bool newValid = ParseHotkey(hotkey, newModifiers, newVirtualKey);
        const bool sameHotkey = newValid && previousValid
            && newModifiers == previousModifiers && newVirtualKey == previousVirtualKey;
        if (sameHotkey && implementation->hotkeyRegistered) {
            implementation->hotkeyStatus.clear();
        }
        else if (newValid) {
            const bool candidateRegistered = RegisterHotKey(implementation->hotkeyWindow, HotkeyId + 1,
                newModifiers | MOD_NOREPEAT, newVirtualKey) != FALSE;
            if (candidateRegistered) {
                const bool oldRegistered = implementation->hotkeyRegistered;
                if (oldRegistered) {
                    UnregisterHotKey(implementation->hotkeyWindow, HotkeyId);
                }
                const bool replacementRegistered = RegisterHotKey(implementation->hotkeyWindow,
                    HotkeyId, newModifiers | MOD_NOREPEAT, newVirtualKey) != FALSE;
                UnregisterHotKey(implementation->hotkeyWindow, HotkeyId + 1);
                if (replacementRegistered) {
                    implementation->hotkeyRegistered = true;
                    implementation->hotkey = hotkey;
                    implementation->hotkeyStatus.clear();
                }
                else {
                    implementation->hotkeyRegistered = false;
                    if (oldRegistered) {
                        implementation->hotkeyRegistered = RegisterHotKey(implementation->hotkeyWindow,
                            HotkeyId, previousModifiers | MOD_NOREPEAT, previousVirtualKey) != FALSE;
                    }
                    implementation->hotkeyStatus = L"新全局热键注册失败，旧热键仍有效";
                }
            }
            else {
                implementation->hotkeyStatus = L"新全局热键注册失败，旧热键仍有效";
            }
        }
        else {
            implementation->hotkeyStatus = L"新全局热键配置无效，旧热键仍有效";
        }
        if (!implementation->hotkeyRegistered && previousValid) {
            implementation->hotkeyRegistered =
                RegisterHotKey(implementation->hotkeyWindow, HotkeyId, previousModifiers | MOD_NOREPEAT,
                    previousVirtualKey) != FALSE;
            implementation->hotkeyStatus = implementation->hotkeyRegistered
                ? L"新全局热键注册失败，旧热键仍有效"
                : L"全局热键注册失败";
        }
        implementation->terminal = terminal;
        implementation->hoverDelayMs = hoverDelayMs;
        implementation->reducedMotion = reducedMotion;
        implementation->theme = theme;
        implementation->density = density;
        implementation->previewHoverDelayMs = previewHoverDelayMs;
        implementation->blurHideOnFocusLoss = blurHideOnFocusLoss;
        implementation->selectAllOnInvoke = selectAllOnInvoke;
        if (auto content = Content().try_as<Microsoft::UI::Xaml::FrameworkElement>()) {
            content.RequestedTheme(theme == insights::GuiTheme::Light
                ? ElementTheme::Light
                : theme == insights::GuiTheme::Dark ? ElementTheme::Dark
                : ElementTheme::Default);
        }
        ApplyDensity();
        if (implementation->hoverTimer) {
            implementation->hoverTimer.Interval(std::chrono::milliseconds{
                hoverDelayMs == 0 ? 1 : static_cast<int>(hoverDelayMs) });
        }
        // Guide 10: a settings change takes effect on the floating surface immediately, including one
        // that changes what the preview switch itself means.
        implementation->previewRemember = previewRemember;
        implementation->previewDefault = previewDefault;
        ApplyPinnedPreviewDefault();
    }

    void MainWindow::EnsureHotkeyRegistered()
    {
        if (!implementation || implementation->hotkeyRegistered) {
            return;
        }
        UINT modifiers = 0;
        UINT virtualKey = 0;
        if (!ParseHotkey(implementation->hotkey, modifiers, virtualKey)) {
            implementation->hotkeyStatus = L"全局热键配置无效";
            return;
        }
        implementation->hotkeyRegistered = RegisterHotKey(implementation->hotkeyWindow, HotkeyId,
            modifiers | MOD_NOREPEAT, virtualKey) != FALSE;
        if (!implementation->hotkeyRegistered) {
            implementation->hotkeyStatus = L"全局热键注册失败（错误 "
                + std::to_wstring(GetLastError()) + L"）";
        }
        else {
            implementation->hotkeyStatus.clear();
        }
    }

    LRESULT CALLBACK MainWindow::ShellWindowProc(HWND window, UINT message, WPARAM wParam, LPARAM lParam,
        UINT_PTR subclassId, DWORD_PTR referenceData)
    {
        auto* self = reinterpret_cast<MainWindow*>(referenceData);
        (void)subclassId;
        // Scoped over the whole procedure because the expensive half of a resize, an input item or a
        // paint is the framework's own code below this point, not the handful of lines above it.
        const omni::diag::ScopedSlowPhase messageCost("win.msg", SlowWindowMessageUs,
            static_cast<std::uint64_t>(message));
        if (self != nullptr) {
            // 82: owner-draw entries and dynamic shell submenus only work while the
            // menu-related messages go back to the platform layer, which owns the
            // IContextMenu (50 #24).
            LRESULT forwarded = 0;
            if ((message == WM_INITMENUPOPUP || message == WM_MENUSELECT || message == WM_ENTERIDLE
                    || message == WM_MEASUREITEM || message == WM_DRAWITEM || message == WM_MENUCHAR)
                && omni::platform::ShellService::ForwardContextMenuMessage(message, wParam, lParam, forwarded)) {
                return forwarded;
            }
        }
        switch (message) {
        case WM_ACTIVATE:
            if (self != nullptr) {
                const bool active = LOWORD(wParam) != WA_INACTIVE;
                self->SetWindowFocused(active);
                if (!active) {
                    // Guide 12: this is exactly the message that used to destroy the host from under
                    // a menu that had just taken the foreground, so the decision is deferred one
                    // dispatcher turn and made against the menu guards rather than here in the
                    // activation path.
                    self->PostToUi([self] { self->MaybeHideOnFocusLoss(); });
                }
            }
            break;
        case WM_HOTKEY:
            if (wParam == HotkeyId && self != nullptr) {
                self->ShowLauncher();
            }
            return 0;
        case WM_DPICHANGED:
            // PerMonitorV2 requires the suggested rectangle: it preserves the window's
            // physical position while converting the same logical size to the new DPI.
            if (self != nullptr && self->implementation != nullptr && lParam != 0) {
                RECT const* suggested = reinterpret_cast<RECT const*>(lParam);
                SetWindowPos(window, nullptr, suggested->left, suggested->top,
                    suggested->right - suggested->left, suggested->bottom - suggested->top,
                    SWP_NOZORDER | SWP_NOACTIVATE);
                // A DPI change invalidates a clip measured in the old physical pixels.  The
                // suggested rectangle only carries over the physical size the window happened to
                // already have, which for a window that was sized while hidden is the size of the
                // other monitor; this launcher's size is specified in dp, so the rectangle is
                // rebuilt from dp at the new scale rather than scaled from old pixels.
                // Only the launcher's two shapes have a size in dp, so the suggested rectangle is
                // dropped in favour of the size the launcher derives from dp at the new scale.
                self->ApplyWindowHeight(self->implementation->targetHeightDp);
                self->ApplyLauncherRegion();
            }
            return 0;
        case TrayCallbackMessage:
            if (self != nullptr && lParam == WM_LBUTTONUP) {
                self->ShowLauncher();
            }
            else if (self != nullptr && lParam == WM_RBUTTONUP) {
                self->ShowTrayMenu();
            }
            return 0;
        case WM_COMMAND:
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayShow) {
                self->ShowLauncher();
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayHide) {
                self->HideLauncher();
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayExpanded) {
                self->ShowLauncherExpanded();
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TraySettings) {
                self->ShowSettings();
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayToggleIndexing) {
                self->RequestIndexToggle();
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayExit) {
                Shell_NotifyIconW(NIM_DELETE, &self->implementation->trayIcon);
                self->implementation->trayAdded = false;
                PostQuitMessage(0);
                return 0;
            }
            break;
        default:
            break;
        }
        return DefSubclassProc(window, message, wParam, lParam);
    }

    void MainWindow::OnSearchTextChanged(IInspectable const&, TextChangedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        const std::wstring query = SearchBox().Text().c_str();
        // A query starts on the first effective character, so a box that holds only spaces is
        // the zero-query state: cancel the in-flight search instead of asking the
        // daemon for it.
        if (omni::insights::IsBlankQuery(query)) {
            if (implementation->refineTimer) {
                implementation->refineTimer.Stop();
            }
            implementation->lastDispatchedQuery.clear();
            implementation->lastInputAt = {};
            // P1-04: a blank box is not "no news", it is a request to stop.  Without this the
            // daemon keeps producing a batch that the generation guard then throws away, so the
            // person pays for work they explicitly cancelled.
            RequestCancel();
            std::lock_guard lock{ implementation->mutex };
            implementation->pendingQuery.clear();
            ++implementation->searchGeneration;
            implementation->hits.clear();
            ResetVisibleOrderLocked();
            PostToUi([this] { ClearResults(); });
            return;
        }
        RequestCancel();
        // 8.5: a character change dispatches at once. The timer only coalesces input that
        // arrives faster than one render can absorb; it no longer delays every batch.
        const auto now = std::chrono::steady_clock::now();
        if (now - implementation->lastInputAt < std::chrono::milliseconds{ CoalesceInputDelayMs }) {
            implementation->debounceTimer.Stop();
            implementation->debounceTimer.Start();
            return;
        }
        implementation->debounceTimer.Stop();
        SubmitPendingSearch();
    }

    void MainWindow::OnSearchKeyDown(IInspectable const&, Input::KeyRoutedEventArgs const& arguments)
    {
        const Windows::System::VirtualKey key = arguments.Key();
        const bool control = IsControlModifierDown();
        if (IsImeComposing(implementation ? implementation->windowHandle : nullptr)) {
            arguments.Handled(false);
            return;
        }
        // Tab is not answered here: the whole window claims it once, in the tunneling pass on the
        // root, so the box keeps its native meaning for whatever the root does not claim.
        // 19/21.1: Space belongs to the query while the caret is in the box.  It is the only
        // separator between terms, so swallowing it to close the transient layer would turn
        // "摩托车 飙车" into one glued token.  Typing already starts a new generation, and
        // DispatchSearch drops the layer; Escape and a tap are the dismissal paths here.  The
        // layer is opened from the result list, where Space carries no text meaning.
        if (key == Windows::System::VirtualKey::Escape) {
            arguments.Handled(true);
            // Guide 11: Escape retires one layer at a time -- a pinned duplicate group
            // first, then the launcher.  The transient Quick Look sheet is off the guide's
            // layer list (6.1 allows content preview only in the right column), so it no
            // longer claims the key.
            if (!CollapseActiveRow()) {
                // Guide 11: the next layer down from a compact surface is the desktop, but from an
                // expanded surface it is the compact surface -- unless it came straight from the
                // tray, where there is no compact state to fold into (guide 2.6).
                if (implementation != nullptr && implementation->expandedBrowse
                    && !implementation->expandedFromTray) {
                    SetExpandedBrowse(false);
                }
                else {
                    HideLauncher();
                }
            }
            return;
        }
        if (key == Windows::System::VirtualKey::PageDown) {
            // Guide 5/11: paging moves the Active Result inside the list and never hands
            // focus to the right column.
            arguments.Handled(true);
            PageResults(true);
            return;
        }
        if (key == Windows::System::VirtualKey::PageUp) {
            arguments.Handled(true);
            PageResults(false);
            return;
        }
        // Up/Down are not answered here: guide 11 keeps the caret in the query box while the arrows
        // move the Active Result, and the text host claims the arrow that moves the caret and marks the
        // keystroke handled before a handler on the box is reached.  Up only looked healthy because with
        // the caret already at the start of the query there is nothing for the text host to move, so it
        // leaves that one alone -- an asymmetry, not a working key.  The root tunneling pass claims both
        // arrows, exactly as it claims Left/Right for the same reason.
        if (key == Windows::System::VirtualKey::Enter && !control) {
            arguments.Handled(true);
            if (ResultList().Items().Size() != 0) {
                OpenSelectedResult();
            }
            else {
                SubmitPendingSearch();
            }
            return;
        }
        // Ctrl+Enter is answered in the root tunneling pass next to Tab and Alt+P: guide 11 makes it
        // the compact/expanded switch of this surface rather than a second meaning for Reveal (8),
        // and a keystroke that means the same thing from every focus surface belongs on the root.
        if (control && key == Windows::System::VirtualKey::L) {
            arguments.Handled(true);
            SearchBox().Focus(FocusState::Keyboard);
            SearchBox().SelectAll();
            return;
        }
        if (control && static_cast<std::uint32_t>(key) == VirtualKeyComma) {
            arguments.Handled(true);
            ShowSettings();
        }
    }

    // Guide 4.2/4.3: the switch is clicked or reached by the preview shortcut, it persists on its
    // own, and it changes nothing else -- no requery, no cleared input, no reordering, no new
    // Active Result.  Width is the only state it writes, and ApplyWindowHeight stays the only
    // writer of the rectangle.
    void MainWindow::OnPreviewToggleChanged(IInspectable const&, RoutedEventArgs const&)
    {

        if (!implementation || PreviewToggle() == nullptr) {
            return;
        }
        const auto checked = PreviewToggle().IsChecked();
        SetPreviewEnabled(checked ? checked.GetBoolean() : false);
    }

    void MainWindow::SetPreviewEnabled(bool enabled)
    {
        if (!implementation) {
            return;
        }
        if (enabled == implementation->previewEnabled) {
            return;
        }
        implementation->previewEnabled = enabled;
        // Whichever path moved the switch has to show it: the checkbox is the only place the state
        // is visible, and the shortcut reaches it from a keyboard surface that may hold focus.
        if (auto box = PreviewToggle()) {
            const auto checked = box.IsChecked();
            const bool shown = checked ? checked.GetBoolean() : false;
            if (shown != enabled) {
                box.IsChecked(enabled);
            }
        }
        try {
            SearchClient client;
            client.PutSetting(L"gui.preview", enabled ? L"1" : L"0");
        }
        catch (...) {
        }
        ApplySurfaceWidth();
        // The height the card already committed to is re-committed verbatim so the new width
        // reaches the single writer; nothing about the answer changes.
        AdjustWindowBounds(implementation->targetHeightDp, false);
        // Guide 6.1: turning the switch on builds the preview for the Active Result that is already
        // selected, and turning it off releases the bitmap the column was holding.
        UpdatePreview();
        // The column just opened, so every picture in the card is about to be pointed at, and only the
        // Active Result has been asked for.  The speculative lane and its queue cap are the bound; a
        // column that is switched off again never spends them.
        if (enabled) {
            WarmPreviewViewport();
        }
    }

    // Guide 2.6: compact and expanded are one surface with a different number of visible rows, not
    // two windows.  Nothing here touches the query, the type tab, the preview switch, the Active
    // Result, a pinned duplicate group or the scroll position -- the state the guide names as
    // surviving the switch survives precisely because this writes a flag and a ceiling and then asks
    // the one geometry pass to re-fit.
    void MainWindow::SetExpandedBrowse(bool expanded)
    {
        if (!implementation || implementation->expandedBrowse == expanded) {
            return;
        }
        implementation->expandedBrowse = expanded;
        if (!expanded) {
            // Folding back to compact retires the tray-origin path as well: from here Esc behaves as
            // though the compact surface had always been the only one.
            implementation->expandedFromTray = false;
        }
        // The geometry pass only ever shrinks towards a height it believes is final, and a mode
        // switch is not a streamed batch -- the row count it reacts to is decided -- so it is
        // committed now instead of being parked behind the settle pause.
        const bool previousFinal = implementation->lastBatchFinal;
        implementation->lastBatchFinal = true;
        UpdateResultGeometry(false);
        implementation->lastBatchFinal = previousFinal;
    }

    void MainWindow::ToggleExpandedBrowse()
    {
        if (!implementation) {
            return;
        }
        // Guide 2.6 only forbids Esc folding into an invisible parent.  Once the user switches the
        // mode by hand the compact surface is a state they can see and reach, so it becomes a legal
        // Esc step and the tray origin no longer applies.
        implementation->expandedFromTray = false;
        SetExpandedBrowse(!implementation->expandedBrowse);
    }

    // Guide 2.5/10.4: written through the flag rather than through SetPreviewEnabled, because a value
    // nobody chose must not be stored back as if the user had chosen it.  Width and column then follow
    // the one width authority exactly as they do for a click.
    void MainWindow::ApplyPinnedPreviewDefault()
    {
        if (!implementation || implementation->previewRemember
            || implementation->previewEnabled == implementation->previewDefault) {
            return;
        }
        implementation->previewEnabled = implementation->previewDefault;
        if (auto box = PreviewToggle()) {
            box.IsChecked(implementation->previewDefault);
        }
        ApplySurfaceWidth();
        AdjustWindowBounds(implementation->targetHeightDp, false);
        UpdatePreview();
    }

    void MainWindow::OnFilterChanged(IInspectable const& sender, RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        const auto clicked = sender.try_as<Primitives::ToggleButton>();
        const std::uint32_t filterIndex = !clicked ? 0u
            : clicked == AllFilter() ? 0u
            : clicked == DocumentFilter() ? 1u
            : clicked == ImageFilter() ? 2u
            : clicked == VideoFilter() ? 3u
            : clicked == AudioFilter() ? 4u
            : 5u;
        // A click narrows the answer the same way the keyboard does: the tab goes out as the
        // filter of a fresh generation, and the reply replaces the list.
        ApplyTypeFilter(filterIndex);
        SearchBox().Focus(FocusState::Keyboard);
    }

    void MainWindow::OnFilterKeyDown(IInspectable const&, Input::KeyRoutedEventArgs const& arguments)
    {
        // A click leaves the focus on the tab that was clicked, so the row answers for the keys
        // itself.  Tab is deliberately absent: a focused tab stepping the selection is the same
        // keystroke the root tunneling pass already answered, and answering it twice would skip a
        // tab.  Escape hands the keyboard back to the query box instead of trapping it on a filter.
        const Windows::System::VirtualKey key = arguments.Key();
        if (key == Windows::System::VirtualKey::Escape) {
            arguments.Handled(true);
            SearchBox().Focus(FocusState::Keyboard);
        }
    }

    // Tab is the type-filter switch, not the focus ring: the six tabs of
    // windows_11_风格项目文件搜索界面.png are one control with six states, so the key that means
    // "the next kind" moves the selection and never the caret.  Plain Tab steps
    // 全部 → 文档 → 图片 → 视频 → 音频 → 其他 → 全部 and Shift+Tab steps back.  This is the only
    // place the launcher claims Tab -- every focus surface (query box, tabs, list) is under the root,
    // so the tunneling pass sees the keystroke first and one step is one step.  It is claimed there
    // because that is the pass in which WinUI would otherwise walk the focus ring: a KeyDown handler
    // on the focused control only runs for whatever control happens to hold focus, and the launcher
    // has four different focus surfaces.  Shift steps backwards.  With no tabs on screen nothing is
    // claimed and the key keeps its native meaning.
    void MainWindow::OnLauncherPreviewKeyDown(IInspectable const&, Input::KeyRoutedEventArgs const& arguments)
    {
        if (IsImeComposing(implementation ? implementation->windowHandle : nullptr)) {
            return;
        }
        if (implementation == nullptr) {
            return;
        }
        // Guide 11: Tab is the type-filter switch while the keyboard belongs to the search surface,
        // and plain focus navigation once the user has moved accessible focus into the right column
        // with F6.  Returning unclaimed is what gives it back: the launcher's own focus ring is small
        // and the query box restores the cycle the moment it has the focus again.
        if (arguments.Key() == Windows::System::VirtualKey::Tab) {
            if (IsDetailsPaneFocused()) {
                return;
            }
            if (StepTypeFilter(!IsShiftModifierDown())) {
                arguments.Handled(true);
            }
            return;
        }
        // Guide 11: Alt+P opens or folds the right column from any focus surface.  It is claimed
        // here, in the same tunneling pass as Tab, because the launcher has four focus surfaces and
        // a handler on the focused control would have to be written four times.
        if (arguments.Key() == Windows::System::VirtualKey::P && IsAltModifierDown()) {
            arguments.Handled(true);
            SetPreviewEnabled(!implementation->previewEnabled);
            return;
        }
        // Guide 11: Ctrl+Enter switches the same surface between compact and expanded browsing, and
        // explicitly does not open another window.  Claimed from the root so it means one thing from
        // the query box, the tab strip and the list alike.
        if (arguments.Key() == Windows::System::VirtualKey::Enter && IsControlModifierDown()) {
            arguments.Handled(true);
            ToggleExpandedBrowse();
            return;
        }
        // Guide 11: F6 moves accessible focus into the right column -- when there is a right column.
        // With the preview switch off there is nothing to hand focus to, so the key keeps its native
        // meaning instead of swallowing a keystroke the user cannot see the effect of.
        if (arguments.Key() == Windows::System::VirtualKey::F6 && implementation->previewEnabled) {
            arguments.Handled(true);
            MoveFocusToDetailsPane();
            return;
        }
        // Guide 8/11: Shift+F10 and the Menu key open the menu on the Active Result.  They are
        // claimed on the root because guide 11 keeps the caret in the query box while the arrows
        // move the Active Result, so a handler on the list alone misses the keystroke in exactly
        // the state the guide describes.  With no results the key keeps its native meaning.
        if ((arguments.Key() == Windows::System::VirtualKey::F10 && IsShiftModifierDown())
            || arguments.Key() == Windows::System::VirtualKey::Application) {
            if (ResultList().Items().Size() != 0) {
                arguments.Handled(true);
                ShowSelectedContextMenu();
            }
            return;
        }
        // Guide 11: Right expands and Left collapses the duplicate group of the Active Result, and
        // they are claimed here for the same reason Shift+F10 is -- the text host of the query box
        // consumes a caret-moving arrow and marks the keystroke handled before it reaches the box's
        // own KeyDown handler, so a handler on the box silently never runs.  With no results, or with
        // accessible focus in the right column, the arrows keep their native meaning.
        // Guide 11: the arrows move the Active Result while the keyboard stays where it is, and they are
        // claimed here rather than on the query box because the box is the surface that eats them: its
        // text host consumes a caret-moving arrow and marks the keystroke handled, so the handler on the
        // box never runs for Down.  Accessible focus inside the list keeps the native meaning, where
        // focus and the Active Result travel together; from the query box and the tab row there is no
        // native meaning to keep, and guide 11 wants one answer for one key from every surface.
        if (arguments.Key() == Windows::System::VirtualKey::Down
            || arguments.Key() == Windows::System::VirtualKey::Up) {
            if (ResultList().Items().Size() != 0 && !IsDetailsPaneFocused()
                && !IsResultListFocused()) {
                arguments.Handled(true);
                if (omni::diag::LatencyLog::Instance().Enabled()) {
                    implementation->navKeyAt = std::chrono::steady_clock::now();
                }
                MoveActiveResult(arguments.Key() == Windows::System::VirtualKey::Down);
            }
            return;
        }
        if (arguments.Key() == Windows::System::VirtualKey::Right
            || arguments.Key() == Windows::System::VirtualKey::Left) {
            if (ResultList().Items().Size() != 0 && !IsDetailsPaneFocused()) {
                arguments.Handled(true);
                ToggleSelectedDuplicate(arguments.Key() == Windows::System::VirtualKey::Right);
            }
            return;
        }
    }

    // Whether accessible focus is somewhere inside the right column.  Answered by walking up from
    // the focused element to the column rather than by asking each control, because the column holds
    // several focus targets and only one of them is a button.
    bool MainWindow::IsDetailsPaneFocused()
    {
        if (!implementation || !implementation->previewEnabled) {
            return false;
        }
        const auto focused = Input::FocusManager::GetFocusedElement(RootGrid().XamlRoot());
        auto element = focused.try_as<FrameworkElement>();
        // Bounded walk: the tree is shallow, and an ancestor loop in the keystroke path is a hang.
        for (int depth = 0; depth < 64 && element != nullptr; ++depth) {
            if (element == DetailsPanel()) {
                return true;
            }
            element = Media::VisualTreeHelper::GetParent(element).try_as<FrameworkElement>();
        }
        return false;
    }

    // Whether accessible focus is somewhere inside the result list.  The list navigates its own rows
    // natively, so the root leaves the arrows alone while focus is in there; every other surface --
    // the query box above all -- has no native meaning for them worth keeping.
    bool MainWindow::IsResultListFocused()
    {
        if (!implementation) {
            return false;
        }
        const auto focused = Input::FocusManager::GetFocusedElement(RootGrid().XamlRoot());
        auto element = focused.try_as<FrameworkElement>();
        // Bounded walk: the tree is shallow, and an ancestor loop in the keystroke path is a hang.
        for (int depth = 0; depth < 64 && element != nullptr; ++depth) {
            if (element == ResultList()) {
                return true;
            }
            element = Media::VisualTreeHelper::GetParent(element).try_as<FrameworkElement>();
        }
        return false;
    }

    // Guide 11: F6 is the way into the right column and back out.  The column's own buttons are the
    // focus targets (opening or revealing the object the column is describing), so entering the
    // column gives the keyboard something it can actually do; failing to focus anything leaves the
    // keyboard where it was rather than dropping it on a target the user cannot see.
    void MainWindow::MoveFocusToDetailsPane()
    {
        if (!implementation || !implementation->previewEnabled) {
            return;
        }
        if (IsDetailsPaneFocused()) {
            SearchBox().Focus(FocusState::Keyboard);
            return;
        }
        if (auto open = DetailsOpenButton()) {
            if (open.Focus(FocusState::Keyboard)) {
                return;
            }
        }
        if (auto reveal = DetailsRevealButton()) {
            reveal.Focus(FocusState::Keyboard);
        }
    }

    // Guide 10.1/12: focus loss hides the compact surface when the user asked for that and nothing is
    // holding the window -- and a menu, whether the shell's or this window's own, is holding it.
    void MainWindow::MaybeHideOnFocusLoss()
    {
        if (!implementation || !implementation->blurHideOnFocusLoss
            || implementation->windowHandle == nullptr) {
            return;
        }
        // The expanded surface is a browsing mode the user chose, so it keeps its place; guide 10.1
        // makes "失焦自动隐藏" a compact-state default with an explicit opt-out for the expanded one.
        if (implementation->expandedBrowse || !IsWindowVisible(implementation->windowHandle)) {
            return;
        }
        if (implementation->ownMenuInFlight
            || omni::platform::ShellService::IsSystemContextMenuTracking()) {
            return;
        }
        HideLauncher();
    }

    bool MainWindow::StepTypeFilter(bool forward)
    {
        if (!implementation || FilterPanel().Visibility() != Visibility::Visible) {
            return false;
        }
        ApplyTypeFilter(omni::insights::StepTypeFilterIndex(implementation->typeFilter, forward));
        return true;
    }

    void MainWindow::OnResultKeyDown(IInspectable const&, Input::KeyRoutedEventArgs const& arguments)
    {
        const Windows::System::VirtualKey key = arguments.Key();
        const bool control = IsControlModifierDown();
        // Tab is left to the root tunneling pass, which answers it once for the window, and Alt+P is
        // answered there too.  Guide 11 is the whole contract for this surface: nothing here carries
        // two meanings, and no key here moves focus into the right column.
        if (key == Windows::System::VirtualKey::Enter && !control) {
            arguments.Handled(true);
            OpenSelectedResult();
        }
        else if (key == Windows::System::VirtualKey::Right) {
            arguments.Handled(true);
            ToggleSelectedDuplicate(true);
        }
        else if (key == Windows::System::VirtualKey::Left) {
            arguments.Handled(true);
            ToggleSelectedDuplicate(false);
        }
        else if (key == Windows::System::VirtualKey::PageDown) {
            arguments.Handled(true);
            PageResults(true);
        }
        else if (key == Windows::System::VirtualKey::PageUp) {
            arguments.Handled(true);
            PageResults(false);
        }
        else if (key == Windows::System::VirtualKey::Escape) {
            arguments.Handled(true);
            // 21.1: the same layers as the query box -- a pinned duplicate group first, then the
            // caret.  The transient Quick Look sheet is not one of the guide's layers (6.1 keeps
            // content preview in the right column only), so it no longer claims the key, and Space
            // -- which used to open it from here -- is unbound rather than given a second meaning.
            if (!CollapseActiveRow()) {
                SearchBox().Focus(FocusState::Keyboard);
            }
        }
        else if (key == Windows::System::VirtualKey::F10 && IsShiftModifierDown()) {
            // Guide 8: the menu opens on the Active Result from the list, not on a hover leftover.
            arguments.Handled(true);
            ShowSelectedContextMenu();
        }
        else if (key == Windows::System::VirtualKey::Application) {
            arguments.Handled(true);
            ShowSelectedContextMenu();
        }
        else if (control && key == Windows::System::VirtualKey::L) {
            arguments.Handled(true);
            SearchBox().Focus(FocusState::Keyboard);
            SearchBox().SelectAll();
        }
    }

    void MainWindow::OnRootKeyDown(IInspectable const&, Input::KeyRoutedEventArgs const& arguments)
    {
        if (IsImeComposing(implementation ? implementation->windowHandle : nullptr)) {
            return;
        }
        // Control-only handlers stay here for focus targets outside the two primary
        // keyboard surfaces; SearchBox and ResultList mark their full key contract handled
        // before bubbling reaches the root.
        if (arguments.Handled()) {
            return;
        }
        const Windows::System::VirtualKey key = arguments.Key();
        const bool control = IsControlModifierDown();
        // Tab is answered by OnLauncherPreviewKeyDown, which sees the keystroke before the focus
        // target does; answering it here as well would step the selection twice.  The digit type
        // shortcuts, Ctrl+T and Ctrl+F are gone: guide 11 does not list them, Tab already owns the
        // type filter, and a second search experience behind Ctrl+F contradicts 2.6.
        if (control && key == Windows::System::VirtualKey::L) {
            arguments.Handled(true);
            SearchBox().Focus(FocusState::Keyboard);
            SearchBox().SelectAll();
        }
        else if (control && static_cast<std::uint32_t>(key) == VirtualKeyComma) {
            arguments.Handled(true);
            ShowSettings();
        }
    }

    void MainWindow::OnResultActivated(IInspectable const&, Input::DoubleTappedRoutedEventArgs const&)
    {
        OpenSelectedResult();
    }

    void MainWindow::OnResultRightTapped(IInspectable const&, Input::RightTappedRoutedEventArgs const& arguments)
    {
        FrameworkElement element = arguments.OriginalSource().try_as<FrameworkElement>();
        while (element) {
            ListViewItem container = element.try_as<ListViewItem>();
            if (container) {
                ResultList().SelectedItem(ResultList().ItemFromContainer(container));
                break;
            }
            auto parent = Media::VisualTreeHelper::GetParent(element);
            element = parent.try_as<FrameworkElement>();
        }
        ShowSelectedContextMenu();
    }

    void MainWindow::OnResultContainerChanging(ListViewBase const&, ContainerContentChangingEventArgs const& args)
    {
        if (!implementation || !args.Item().try_as<winrt::OmniRepere::ResultItem>()) {
            return;
        }
        // Timestamped, because this event is the only place the list tells us it is building a row.
        // A render pass whose gap between two dispatch callbacks is full of these timestamps is a pass
        // spending its time realising and rebinding containers, which is a different fix from a slow
        // daemon or a slow row template.
        omni::diag::LatencyLog::Instance().Phase("xaml.container",
            std::chrono::steady_clock::duration::zero(),
            static_cast<std::uint64_t>(args.ItemIndex()) + 1);
        // The event says which row changed hands and hands over no container for it, and asking
        // the generator for one mid-pass is where a row used to pick up another row's name.  All
        // this can honestly do is say that a pass is owed; SyncRowNames runs it once the list has
        // been laid out and the container can speak for itself.
        implementation->rowNamesDirty = true;
    }

    void MainWindow::OnResultPointerMoved(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        const auto position = arguments.GetCurrentPoint(ResultList()).Position();
        bool pointerControlsSelection = true;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->hasPointerPosition) {
                const double deltaX = position.X - implementation->pointerPosition.X;
                const double deltaY = position.Y - implementation->pointerPosition.Y;
                pointerControlsSelection = implementation->pointerControlsSelection
                    || std::hypot(deltaX, deltaY) > 3.0;
            }
            implementation->pointerPosition = position;
            implementation->hasPointerPosition = true;
            implementation->pointerControlsSelection = pointerControlsSelection;
            if (pointerControlsSelection) {
                // 9.2: the pointer taking over the Active Result freezes the visible order.
                implementation->resultsInteracted = true;
            }
        }
        if (!pointerControlsSelection) {
            return;
        }
        FrameworkElement element = arguments.OriginalSource().try_as<FrameworkElement>();
        while (element) {
            ListViewItem container = element.try_as<ListViewItem>();
            if (container) {
                // A copy row is a row of this list and takes the Active Result like any other, but
                // it is not a new group: guide 7.2 keeps the group open while the pointer is on
                // "the main row or the sub-list", so inside a group the pointer neither arms the
                // expand hover nor starts the leave timer.
                const int slot = SlotIndexFromSource(element);
                const bool copyRow = slot >= 0
                    && static_cast<std::size_t>(slot) < implementation->rowSlots.size()
                    && implementation->rowSlots[static_cast<std::size_t>(slot)].listed < 0
                    && implementation->rowSlots[static_cast<std::size_t>(slot)].copy >= 0;
                const std::int64_t objectId = RowIdFromSource(element);
                // Guide 12: this is the pointer taking over the Active Result, and it is the one
                // selection change the preview hover delay governs.  SelectionChanged is raised by the
                // setter on this same call, so the origin is read before the setter returns; the clear
                // below also covers a hover onto the row that was already active.
                implementation->previewFromHover = true;
                ResultList().SelectedItem(ResultList().ItemFromContainer(container));
                implementation->previewFromHover = false;
                if (copyRow) {
                    AbortDuplicateHover();
                    return;
                }
                const auto item = FindRenderedItem(objectId);
                if (item != nullptr && item.DuplicateVisibility() == Visibility::Visible) {
                    // 13.2: hovering a row that owns duplicates arms the delay timer.
                    BeginDuplicateHover(objectId);
                }
                else {
                    AbortDuplicateHover();
                    ScheduleHoverCollapse();
                }
                return;
            }
            auto parent = Media::VisualTreeHelper::GetParent(element);
            element = parent.try_as<FrameworkElement>();
        }
        AbortDuplicateHover();
        ScheduleHoverCollapse();
    }

    void MainWindow::OnResultPointerPressed(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        implementation->pointerButtonDown = true;
        AbortDuplicateHover();
        implementation->pendingChevronId = 0;
        FrameworkElement element = arguments.OriginalSource().try_as<FrameworkElement>();
        while (element) {
            if (element.try_as<ListViewItem>() != nullptr) {
                break;
            }
            // Template-scoped names are not guaranteed to survive on the runtime element,
            // so the automation id is the stable identity for the row arrow.
            const hstring automationId = Automation::AutomationProperties::GetAutomationId(element);
            if (element.Name() == L"ChevronButton" || automationId == L"ChevronButton") {
                // 13.3: the row arrow pins the duplicate group open until it is
                // clicked again or Escape collapses it.
                implementation->pendingChevronId = RowIdFromSource(element);
                break;
            }
            auto parent = Media::VisualTreeHelper::GetParent(element);
            element = parent.try_as<FrameworkElement>();
        }
    }

    void MainWindow::OnResultPointerReleased(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        implementation->pointerButtonDown = false;
        const std::int64_t pending = implementation->pendingChevronId;
        implementation->pendingChevronId = 0;
        if (pending != 0) {
            const std::int64_t releasedRowId = RowIdFromSource(arguments.OriginalSource());
            if (releasedRowId == 0 || releasedRowId == pending) {
                HandleChevronToggle(FindRenderedItem(pending));
            }
        }
        // 21.3: pointer interaction must not steal focus away from the text box.
        SearchBox().Focus(FocusState::Programmatic);
    }

    void MainWindow::OnResultPointerWheelChanged(IInspectable const&, Input::PointerRoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        {
            // 9.2: scrolling the result list freezes the visible order.
            std::lock_guard lock{ implementation->mutex };
            implementation->resultsInteracted = true;
        }
        SetListScrolling(true);
        AbortDuplicateHover();
    }

    void MainWindow::OnResultPointerExited(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        if (!implementation || implementation->pointerButtonDown) {
            return;
        }
        if (arguments.GetCurrentPoint(ResultList()).Properties().IsInRange()) {
            return;
        }
        ScheduleHoverCollapse();
    }

    void MainWindow::SetResultViewport(std::size_t)
    {
        // The viewport is derived from the rendered row count plus any expanded
        // duplicate groups, so it lives in UpdateResultGeometry now.
        UpdateResultGeometry(false);
    }

    void MainWindow::SubmitPendingSearch()
    {
        if (!implementation) {
            return;
        }
        const std::wstring query = SearchBox().Text().c_str();
        DispatchSearch(query);
    }

    void MainWindow::SelectFilter(std::uint32_t filterIndex)
    {
        // Writing a check state that is already there is not free: each ToggleButton answers an
        // IsChecked change by driving its visual-state group, and a tab switch used to write all six
        // whether or not they moved.  Two of them ever change; only those two are written now.
        const auto check = [filterIndex](auto const& tab, std::uint32_t index)
        {
            const bool wanted = filterIndex == index;
            const auto held = tab.IsChecked();
            if (!held || held.GetBoolean() != wanted) {
                tab.IsChecked(wanted);
            }
        };
        check(AllFilter(), 0);
        check(DocumentFilter(), 1);
        check(ImageFilter(), 2);
        check(VideoFilter(), 3);
        check(AudioFilter(), 4);
        check(OtherFilter(), 5);
        // The selected look is the template's business alone.  TypeFilterTabStyle answers Checked,
        // CheckedPointerOver and CheckedPressed with the accent underline and accent text from the
        // card's theme dictionaries, so the code here only moves the check state: a local Foreground
        // would pin one hardcoded accent over the Light/Dark/HighContrast dictionaries (guide 3.2) and
        // a local BorderThickness would only ever paint the ToggleButton's own border, which the
        // template does not even render.
    }

    void MainWindow::ApplyTypeFilter(std::uint32_t filterIndex)
    {
        if (!implementation) {
            return;
        }
        omni::diag::ScopedPhase const switchPhase("filter.switch");
        const std::uint32_t selected = omni::insights::NormalizeTypeFilterIndex(filterIndex);
        // A tab click is a user-perceived interaction, so it gets its own trace rather than hiding
        // inside whatever search happened to be in flight: the number that matters is "keystroke to
        // repainted card", and nothing else on the books measures that.
        const std::uint64_t filterTrace = omni::diag::LatencyLog::Instance().BeginTrace(
            omni::diag::TraceKind::Filter);
        implementation->typeFilter = selected;
        {
            omni::diag::ScopedPhase const phase("filter.tabs");
            SelectFilter(selected);
        }
        // A type tab is a real narrowing of the answer, not a slice of whatever the last top-K
        // batch happened to contain: the tab goes out as an extension filter on a fresh
        // generation.  Projecting a cached batch is what made one tab look empty at one query and
        // full at the next.  The lexical pass answers immediately and the semantic refine follows
        // on the settle pause, the same two-phase dispatch a keystroke uses.
        const std::wstring query = SearchBox().Text().c_str();
        {
            omni::diag::ScopedPhase const phase("filter.labels");
            RefreshTypeFilterLabels(query);
        }
        std::uint32_t candidates = 0;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->unfilteredHitsQuery == query) {
                candidates = static_cast<std::uint32_t>(implementation->unfilteredHits.size());
            }
        }
        omni::diag::LatencyLog::Instance().FilterMetadata(filterTrace, selected, candidates);
        // Two refinements keep the click instant without changing what a tab means.  When the batch
        // on screen already IS the whole answer for this tab, asking again only adds the latency the
        // click is felt as -- and the fresh generation would blank the preview for no reason -- so
        // the local answer is painted and the daemon is not asked at all.  Otherwise the request goes
        // out first and the slice already on screen is painted from it afterwards, so a click is never
        // answered by an unchanged screen.  The order matters: DispatchSearch blanks the preview and
        // the repaint refills it inside the same call stack, so the inspector never shows a frame of
        // nothing between the click and the answer.
        if (TypeFilterAnswerIsLocal(query)) {
            if (!PaintTypeFilterProjection(query, filterTrace)) {
                omni::diag::LatencyLog::Instance().RenderDone(filterTrace, 0, true);
            }
            return;
        }
        DispatchSearch(query);
        if (!PaintTypeFilterProjection(query, filterTrace)) {
            omni::diag::LatencyLog::Instance().RenderDone(filterTrace, 0, true);
        }
    }

    void MainWindow::NoteTypeFilterCounts(std::vector<SearchResult> const& hits,
        std::wstring const& query)
    {
        // The six numbers are the histogram of an unfiltered batch: they describe the query, not
        // the tab underlined, so the five named counts add up to the first one and stepping
        // through the tabs never moves a number.  Exact numbers -- a rounded "20+" breaks the sum.
        std::vector<std::uint32_t> indexes;
        indexes.reserve(hits.size());
        for (SearchResult const& hit : hits) {
            indexes.push_back(omni::insights::TypeFilterIndexForHit(hit.kind, hit.path));
        }
        implementation->typeFilterCounts = omni::insights::TypeFilterHistogram(indexes);
        // A batch only speaks for the text it answered, and a blank query never produces one, so a
        // blank slot is the honest "no counts yet".
        implementation->typeFilterCountsQuery
            = omni::insights::IsBlankQuery(query) ? std::wstring{} : query;
        RefreshTypeFilterLabels(query);
    }

    void MainWindow::RefreshTypeFilterLabels(std::wstring const& query)
    {
        // The histogram belongs to one query text and to the unfiltered batch of that text.  Once
        // the text changes the tabs fall back to their bare names rather than quoting a number
        // that no longer holds, which is the honest version of a stale count.
        const bool haveCounts = !implementation->typeFilterCountsQuery.empty()
            && implementation->typeFilterCountsQuery == query;
        const auto label = [this, haveCounts](std::uint32_t const index) -> std::wstring
        {
            // Normalized before it indexes the array: the tab count is a compile-time constant, so
            // a stray index must wrap onto a real tab rather than read past the end of it.
            return haveCounts
                ? omni::insights::TypeFilterTabLabel(index, implementation->typeFilterCounts[
                    omni::insights::NormalizeTypeFilterIndex(index)])
                : omni::insights::TypeFilterTabName(index);
        };
        // Every render re-asks for the six labels, and every render used to write all six: each
        // write boxes a string and invalidates the tab strip's layout on the way.  A label only
        // costs anything when the text under it actually moved, which between two keystrokes of one
        // query it never does.
        const auto assign = [](auto const& tab, std::wstring const& text)
        {
            const auto held = tab.Content().try_as<winrt::hstring>();
            if (const std::wstring now = held ? std::wstring{ held.value() } : std::wstring{};
                now != text) {
                tab.Content(winrt::box_value(text));
            }
        };
        assign(AllFilter(), label(0u));
        assign(DocumentFilter(), label(1u));
        assign(ImageFilter(), label(2u));
        assign(VideoFilter(), label(3u));
        assign(AudioFilter(), label(4u));
        assign(OtherFilter(), label(5u));
    }

    // Whether the tab underlined already has its whole answer on screen, so that asking the daemon
    // would only spend the time the user feels as lag.  Three things have to hold: the batch on hand
    // answered THIS text; it came back final and short of the top-K cap, so no matching file can
    // exist outside it; and, for a tab the daemon narrows with an extension set, no semantic leg is
    // switched on -- a second ANN pass carries its own top-K and can name files the unfiltered pass
    // never reached.  全部 and 其他 need no third condition because the daemon is sent no extension
    // set for them at all, which makes its answer exactly this batch.
    bool MainWindow::TypeFilterAnswerIsLocal(std::wstring const& query)
    {
        if (!implementation || implementation->unfilteredHits.empty()
            || implementation->unfilteredHitsQuery != query
            || !implementation->unfilteredHitsComplete) {
            return false;
        }
        if (omni::insights::TypeFilterExtensions(implementation->typeFilter).empty()) {
            return true;
        }
        bool semantic = true;
        {
            std::lock_guard lock{ implementation->mutex };
            semantic = implementation->pendingOptions.semantic;
        }
        return !semantic;
    }

    // Paints the selected tab out of the batch that is already held.  It goes through RenderResults
    // rather than a copy of its logic, so the pooled rows, the tab histogram, the geometry pass and
    // the preview projection behave identically to a daemon frame -- including refusing a generation
    // this window no longer owns.
    bool MainWindow::PaintTypeFilterProjection(std::wstring const& query, std::uint64_t traceId)
    {
        if (!implementation || implementation->unfilteredHits.empty()
            || implementation->unfilteredHitsQuery != query) {
            return false;
        }
        std::uint64_t generation = 0;
        {
            std::lock_guard lock{ implementation->mutex };
            generation = implementation->searchGeneration;
        }
        // The caller owns the trace: a projection painted for a tab click is timed as that click,
        // and a projection painted for anything else passes the no-trace value 0, which the
        // LatencyLog ignores.
        RenderResults(generation, std::wstring{}, implementation->unfilteredHits,
            implementation->unfilteredHitsComplete, traceId);
        if (!implementation->unfilteredHitsComplete && implementation->busyTimer) {
            // The slice on screen is provisional: RenderResults cleared the busy hint as part of
            // painting it, and the answer that will confirm or replace it has not yet had its chance
            // to be slow.
            implementation->busyTimer.Start();
        }
        return true;
    }

    SearchFilters MainWindow::CurrentFilters()
    {
        SearchFilters filters;
        // Tabs 1..4 go out as one extension set: same-field extension predicates OR, so a tab sees
        // the whole type -- jpg OR png OR webp is one tab -- rather than the slice of the previous
        // batch that happened to be a picture.  The two remaining tabs send nothing: the all tab
        // wants every row, and the catch-all is defined as whatever the four named sets do not
        // claim, which an extension filter cannot express because negation is prefix-only.  That
        // tab stays the client-side complement it has always been, applied in RenderResults.
        for (wchar_t const* const extension : omni::insights::TypeFilterExtensions(
                 implementation->typeFilter)) {
            filters.extensions.emplace_back(extension);
        }
        return filters;
    }

    void MainWindow::DispatchSearch(std::wstring const& query)
    {
        if (!implementation) {
            return;
        }
        // 8.5: every effective character change runs the lexical, prefix and exact pass
        // immediately; only the semantic ANN leg waits for the settle pause, so the
        // semantic stage can never delay the first usable batch.
        SearchOptions preferences;
        {
            std::lock_guard lock{ implementation->mutex };
            preferences = implementation->pendingOptions;
        }
        SearchOptions lexical = preferences;
        lexical.semantic = false;
        DispatchSearch(query, lexical, true);
        implementation->lastDispatchedQuery = query;
        implementation->lastInputAt = std::chrono::steady_clock::now();
        const std::optional<std::size_t> refineBytes = omni::insights::Utf8Length(query);
        const bool refineEligible = preferences.semantic
            && !omni::insights::IsBlankQuery(query)
            && refineBytes.has_value() && *refineBytes <= MaxQueryLength;
        if (refineEligible && implementation->refineTimer) {
            implementation->refineTimer.Stop();
            implementation->refineTimer.Start();
        }
    }

    void MainWindow::RequestSemanticRefine()
    {
        if (!implementation) {
            return;
        }
        const std::wstring query = SearchBox().Text().c_str();
        if (query.empty() || query != implementation->lastDispatchedQuery) {
            return;
        }
        SearchOptions options;
        {
            std::lock_guard lock{ implementation->mutex };
            options = implementation->pendingOptions;
        }
        if (!options.semantic) {
            return;
        }
        // 8.5: the refine pass keeps the generation, so the rows the user is already
        // reading stay put and the semantic hits only enrich the existing list.
        DispatchSearch(query, options, false);
    }

    void MainWindow::DispatchSearch(std::wstring const& query,
        omni::ipc::SearchOptions const& options, bool newGeneration)
    {
        if (!implementation) {
            return;
        }
        // Bounded work: an over-long query is rejected rather than forwarded, and the
        // superseded request id is queued so the worker can cancel it.
        // MAX_QUERY_LEN is counted in UTF-8 bytes by the daemon, so the local gate
        // counts the same unit: 1400 CJK characters are already over 4096 bytes.
        // Text the encoder cannot represent at all is left to the encoder, which
        // surfaces the real error rather than clearing the list silently.
        const std::optional<std::size_t> queryBytes = omni::insights::Utf8Length(query);
        if (omni::insights::IsBlankQuery(query)
            || (queryBytes.has_value() && *queryBytes > MaxQueryLength)) {
            {
                std::lock_guard lock{ implementation->mutex };
                implementation->pendingQuery.clear();
                implementation->generationQuery.clear();
                ++implementation->searchGeneration;
                implementation->hits.clear();
                ResetVisibleOrderLocked();
                const std::uint64_t superseded = implementation->inFlightRequestId;
                implementation->inFlightRequestId = 0;
                omni::ipc::QueueSupersededSearchCancel(implementation->pendingCancels,
                    implementation->searchInFlight, superseded, MaxPendingCancels);
            }
            implementation->signal.notify_all();
            ClearPreview();
            PostToUi([this] { ClearResults(); });
            return;
        }
        const std::uint64_t traceId = omni::diag::LatencyLog::Instance().BeginTrace(
            omni::diag::TraceKind::Search);
        std::uint64_t generation = 0;
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->pendingQuery = query;
            implementation->generationQuery = query;
            implementation->submittedOptions = options;
            implementation->pendingTraceId = traceId;
            if (newGeneration) {
                implementation->pendingFilters = CurrentFilters();
                implementation->generationUsesExtensionFilter
                    = !implementation->pendingFilters.extensions.empty();
                ++implementation->searchGeneration;
                ResetVisibleOrderLocked();
                const std::uint64_t superseded = implementation->inFlightRequestId;
                implementation->inFlightRequestId = 0;
                omni::ipc::QueueSupersededSearchCancel(implementation->pendingCancels,
                    implementation->searchInFlight, superseded, MaxPendingCancels);
            }
            generation = implementation->searchGeneration;
        }
        omni::diag::LatencyLog::Instance().SearchMetadata(traceId, generation, query.size(),
            options.semantic, !newGeneration);
        implementation->signal.notify_all();
        if (!newGeneration) {
            // 8.5: the semantic refine must not disturb what is already on screen, so it
            // skips the reset, the busy timer and the window resize entirely.
            return;
        }
        // Whether the results surface was already on screen, captured before the reset that clears
        // it.  A new keystroke must not fold the card away and grow it back when the batch lands:
        // that collapse-and-regrow is what made the filter row and the list blink between keystrokes.
        // The first generation of a query still reserves only the chrome, so an empty box never opens
        // a hole the size of a list it does not have.
        const bool surfaceShown = ResultsHost().Visibility() == Visibility::Visible;
        implementation->lastBatchFinal = false;
        // The rows from the previous keystroke deliberately stay on the card.  Clearing them here
        // folded the surface onto the search box and grew it back on every character, which is the
        // blink the filter row and the list used to have between keystrokes; SyncRowSlots diffs the
        // batch against what is on screen and moves only the stretch that differs, so the replace is
        // a mutation and not a rebuild.  The paths that genuinely have no answer -- an error, a
        // cleared query -- still clear, and they are the only other callers of ResetRendered.
        // Guide 6.1: a new generation replaces the list, so the preview describing the old
        // Active Result has to go before the new batch can land.
        ClearPreview();
        SetNoMatchVisible(false);
        ShowBusy(false);
        if (implementation->busyTimer) {
            implementation->busyTimer.Start();
        }
        // The tab strip is part of the results surface, not part of an answer: mock 2 draws it
        // together with the list, and hiding it while a query is in flight is exactly what made
        // the filter row flicker between keystrokes.  The reserved chrome already counts its 32 dp.
        FilterPanel().Visibility(Visibility::Visible);
        // mock 2/3/4 carry no permanent status row, so the row only earns height when it has
        // something the person still has to read: a notice.  The busy hint asks for the row
        // itself, in ShowBusy.
        SetStatusPanelVisible(!StatusText().Text().empty());
        if (surfaceShown) {
            // Leave the card exactly as it stands; RenderResults resizes it once the batch is here,
            // so nothing moves while the new answer is in flight.
            ResultsHost().Visibility(Visibility::Visible);
        }
        else {
            ResultsHost().Visibility(Visibility::Collapsed);
            AdjustWindowBounds(SearchBoxHeightDp + ResultChromeHeightDp, false);
        }
    }

    void MainWindow::SearchWorker()
    {
        SearchClient client;
        while (true) {
            std::wstring query;
            SearchFilters filters;
            SearchOptions options;
            std::uint64_t generation = 0;
            std::uint64_t traceId = 0;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this, generation]
                {
                    return implementation->exitRequested || !implementation->pendingQuery.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                query = implementation->pendingQuery;
                filters = implementation->pendingFilters;
                options = implementation->submittedOptions;
                generation = implementation->searchGeneration;
                traceId = implementation->pendingTraceId;
                implementation->pendingTraceId = 0;
                implementation->pendingQuery.clear();
                implementation->searchInFlight = true;
            }

            omni::diag::LatencyLog::Instance().WorkerStart(traceId);
            SearchRequest request;
            request.query = query;
            request.topK = implementation->topK;
            request.filters = std::move(filters);
            request.options = std::move(options);
            omni::diag::LatencyLog::Instance().RequestSent(traceId);
            SearchReply reply;
            try {
                reply = client.StreamSearchFiltered(request,
                [this, generation, traceId](SearchReply const& batch)
            {
                omni::diag::LatencyLog::Instance().CountFrame(traceId);
                omni::diag::LatencyLog::Instance().FirstFrame(traceId,
                    static_cast<std::uint32_t>(batch.hits.size()));
                bool current = false;
                bool keepListedRows = false;
                std::vector<SearchResult> hits;
                std::wstring error = batch.error;
                {
                    std::lock_guard lock{ implementation->mutex };
                    current = generation == implementation->searchGeneration;
                    if (current) {
                        if (implementation->searchInFlight && batch.requestId != 0) {
                            implementation->inFlightRequestId = batch.requestId;
                        }
                        if (implementation->visibleOrderGeneration != generation) {
                            ResetVisibleOrderLocked();
                        }
                        // 9.1/9.2: a streaming frame with no hits must never blank rows that
                        // are already on screen, and it must not wipe the frozen visible order
                        // either. The semantic refine opens with such a frame, and painting it
                        // hid every visible row for tens of milliseconds.
                        keepListedRows = batch.hits.empty() && batch.error.empty()
                            && !implementation->visibleOrder.empty();
                        if (!keepListedRows) {
                            const auto now = std::chrono::steady_clock::now();
                            if (implementation->firstBatchAt == std::chrono::steady_clock::time_point{}) {
                                implementation->firstBatchAt = now;
                            }
                            // 9.2: a limited reorder stays allowed until
                            // VisibleOrderReorderWindowMs after the first batch, and only while
                            // the user has not touched the results area.
                            const bool allowReorder = !implementation->resultsInteracted
                                && now - implementation->firstBatchAt
                                    <= std::chrono::milliseconds{ VisibleOrderReorderWindowMs };
                            if (allowReorder) {
                                implementation->visibleOrder.clear();
                            }
                            implementation->hits = FreezeHitsToVisibleOrder(batch.hits, implementation->visibleOrder);
                            hits = implementation->hits;
                        }
                    }
                }
                if (current && !keepListedRows) {
                    PostRender([this, generation, traceId, error = std::move(error),
                        hits = std::move(hits)]
                    {
                        RenderResults(generation, error, std::move(hits), false, traceId);
                    });
                }
                });
            } catch (...) {
                reply.error = L"daemon is unavailable";
                {
                    std::lock_guard lock{ implementation->mutex };
                    implementation->searchInFlight = false;
                    implementation->inFlightRequestId = 0;
                }
            }
            if (!reply.error.empty()) {
                omni::diag::LatencyLog::Instance().MarkFailure(traceId, reply.error);
            }
            bool current = false;
            std::vector<SearchResult> hits;
            {
                std::lock_guard lock{ implementation->mutex };
                current = generation == implementation->searchGeneration;
                implementation->searchInFlight = false;
                implementation->inFlightRequestId = 0;
                if (current && !reply.error.empty()) {
                    implementation->hits.clear();
                }
                if (current) {
                    hits = implementation->hits;
                }
            }
            // 8.5 puts the ANN leg behind the settle pause so a refine can never
            // delay a batch the person is already reading.  That premise fails for
            // a lexical pass that answered with NOTHING: there is no batch to
            // protect, and for a semantic question -- a photo found by a word that
            // appears nowhere in its filename -- the refine is not an enrichment
            // but the whole answer, so the settle pause turns into dead air and it
            // is the one part of "search feels slow" that no cache removes.  Ask
            // for the refine the moment the empty lexical answer is known, on the
            // same generation; RequestSemanticRefine still declines when the box
            // has moved on or semantics are off, and the pass it dispatches carries
            // semantic=true, so this hook cannot re-arm itself.
            const std::optional<std::size_t> settledQueryBytes =
                omni::insights::Utf8Length(query);
            const bool refineAfterEmpty = current && !request.options.semantic
                && reply.error.empty() && hits.empty()
                && settledQueryBytes.has_value() && *settledQueryBytes <= MaxQueryLength;
            if (current) {
                omni::diag::LatencyLog::Instance().FinalFrame(traceId,
                    static_cast<std::uint32_t>(hits.size()));
                PostRender([this, generation, traceId, refineAfterEmpty,
                    error = std::move(reply.error), hits = std::move(hits)]
                {
                    RenderResults(generation, error, std::move(hits), true, traceId, refineAfterEmpty);
                    if (refineAfterEmpty) {
                        if (implementation && implementation->refineTimer) {
                            implementation->refineTimer.Stop();
                        }
                        RequestSemanticRefine();
                    }
                }, true);
            }
        }
    }

    void MainWindow::RenderResults(std::uint64_t generation, std::wstring const& error,
        std::vector<SearchResult> hits, bool final, std::uint64_t traceId, bool refineFollows)
    {
        if (!implementation) {
            return;
        }
        std::wstring batchQuery;
        bool filteredBatch = false;
        {
            std::lock_guard lock{ implementation->mutex };
            if (generation != implementation->searchGeneration) {
                return;
            }
            batchQuery = implementation->generationQuery;
            filteredBatch = implementation->generationUsesExtensionFilter;
        }
        omni::diag::LatencyLog::Instance().RenderStart(traceId);
        // A repaint is where the frame is either kept or lost, and it is a chain of passes rather
        // than one number, so each pass is timed separately.  The clock reads are cheap and the
        // writes only happen when the recorder is switched on.
        std::chrono::steady_clock::time_point phaseMark = std::chrono::steady_clock::now();
        auto const phase = [&](char const* name, std::uint64_t detail)
        {
            const auto now = std::chrono::steady_clock::now();
            omni::diag::LatencyLog::Instance().Phase(name, now - phaseMark, detail);
            phaseMark = now;
        };
        // Whether folding the card is allowed at all while this answer is on screen.
        implementation->lastBatchFinal = final;
        if (implementation->busyTimer) {
            implementation->busyTimer.Stop();
        }
        ShowBusy(false);
        if (!error.empty()) {
            {
                std::lock_guard lock{ implementation->mutex };
                if (generation == implementation->searchGeneration) {
                    implementation->hits.clear();
                    // A failed answer describes nothing, so it must not be what a later tab click
                    // paints from.
                    implementation->unfilteredHits.clear();
                    implementation->unfilteredHitsQuery.clear();
                    implementation->unfilteredHitsComplete = false;
                }
            }
            ResetRendered();
            const std::wstring message = omni::ipc::IsDaemonTransportFailure(error)
                ? std::wstring{ L"正在重新连接索引服务\x2026" }
                : L"搜索失败：" + error;
            ShowStatus(winrt::hstring{ message });
            SetStatusPanelVisible(true);
            FilterPanel().Visibility(Visibility::Visible);
            if (filteredBatch) {
                RefreshTypeFilterLabels(batchQuery);
            }
            else {
                NoteTypeFilterCounts({}, batchQuery);
            }
            SetNoMatchVisible(final);
            UpdateResultGeometry(false);
            UpdateDetailsPanel();
            omni::diag::LatencyLog::Instance().RenderDone(traceId, 0, final);
            return;
        }
        // Counted here, before the projection and before the render cap: the six numbers describe
        // an unfiltered batch, because only such a batch can speak for all six tabs.  An answer
        // that already carries a type tab extension set leaves them as they were -- recounting it
        // would report five zeros and one total -- and the labels fall back to bare names whenever
        // the histogram no longer belongs to this text.
        if (filteredBatch) {
            RefreshTypeFilterLabels(batchQuery);
        }
        else {
            NoteTypeFilterCounts(hits, batchQuery);
            // Keep the whole batch for the six tabs to be projected from -- recorded before the
            // projection and before the render cap have had their say, because a tab has to be able
            // to answer for rows the cap trimmed.  An answer that finished short of the cap cannot
            // have a matching file outside it, and that is what later lets a tab paint from here
            // instead of waiting for the pipe.
            std::lock_guard lock{ implementation->mutex };
            if (generation == implementation->searchGeneration) {
                implementation->unfilteredHitsQuery = batchQuery;
                implementation->unfilteredHits = hits;
                implementation->unfilteredHitsComplete
                    = final && hits.size() < implementation->topK;
            }
        }
        // The type tabs are a projection over this batch: the counts above read the whole batch and
        // the list below shows the selected slice, which is why the tab that is underlined reports a
        // total larger than the rows on screen.  Projecting before the cap also means the cap trims
        // what the person can reach rather than what was counted.
        phase("render.counts", hits.size());
        if (implementation->typeFilter != omni::insights::TypeFilterAll) {
            std::vector<SearchResult> slice;
            slice.reserve(hits.size());
            for (SearchResult& hit : hits) {
                if (omni::insights::MatchesTypeFilter(
                    implementation->typeFilter, hit.kind, hit.path)) {
                    slice.push_back(std::move(hit));
                }
            }
            hits = std::move(slice);
        }
        if (hits.size() > MaxRenderedResults) {
            hits.resize(MaxRenderedResults);
        }
        phase("render.project", hits.size());
        // 33: streaming batches reuse the bound ResultItem instances instead of
        // rebuilding every row, so a late batch costs one pass over the changed
        // tail rather than a full visual-tree rebuild.
        std::unordered_map<std::int64_t, winrt::OmniRepere::ResultItem> reusable;
        reusable.reserve(implementation->rendered.size());
        for (winrt::OmniRepere::ResultItem const& item : implementation->rendered) {
            reusable.insert_or_assign(item.ObjectId(), item);
        }
        std::vector<winrt::OmniRepere::ResultItem> next;
        next.reserve(hits.size());
        for (SearchResult const& hit : hits) {
            const std::int64_t objectId = static_cast<std::int64_t>(hit.objectId);
            winrt::OmniRepere::ResultItem item{ nullptr };
            auto const pooled = reusable.find(objectId);
            if (pooled != reusable.end()) {
                item = pooled->second;
                reusable.erase(pooled);
            }
            else {
                item = make<implementation::ResultItem>();
            }
            RenderItem(item, hit);
            next.push_back(std::move(item));
        }
        implementation->rendered = std::move(next);
        // Everything that answers "which row is this?" reads the list, so it reads this.
        phase("render.items", implementation->rendered.size());
        implementation->listedHits = std::move(hits);
        // The copies an open group showed were derived from the batch that has just been replaced,
        // so they go with it: a streamed batch that no longer answers with the parent must not keep
        // rows on screen for a file that has left the answer.  ApplyExpansionState below decides
        // whether the group is still open and rebuilds what survives.
        implementation->copyHits.clear();
        implementation->copyGroups.clear();

        if (implementation->hoverObjectId != 0
            && FindRenderedItem(implementation->hoverObjectId) == nullptr) {
            implementation->hoverObjectId = 0;
        }
        if (implementation->pinnedObjectId != 0
            && FindRenderedItem(implementation->pinnedObjectId) == nullptr) {
            implementation->pinnedObjectId = 0;
        }
        if (implementation->hoverCandidateId != 0
            && FindRenderedItem(implementation->hoverCandidateId) == nullptr) {
            implementation->hoverCandidateId = 0;
            if (implementation->hoverTimer) {
                implementation->hoverTimer.Stop();
            }
        }
        if (implementation->pendingChevronId != 0
            && FindRenderedItem(implementation->pendingChevronId) == nullptr) {
            implementation->pendingChevronId = 0;
        }
        ApplyExpansionState();
        phase("render.expand", implementation->copyGroups.size());
        // Turning the parents plus whatever the expansion produced into the rows the list actually
        // holds, and moving only the tail the batch changed.  The Active Result comes back by row
        // identity, which is the only thing that survives a batch that inserted copies above it.
        //
        // The scroll gets its own name because render.rows used to cover both calls with only
        // rows.mutate inside them: 8.4 ms measured, 0.4 ms of it accounted for.  Which of the two
        // calls spends the rest is the difference between a row-synchronisation problem and a
        // scroll-into-view problem, and the two need opposite fixes.
        const auto syncAt = std::chrono::steady_clock::now();
        const int activeRow = SyncRowSlots();
        phase("rows.slots", implementation->rows.size());
        ScrollRowIntoView(ResultList(), activeRow);
        phase("rows.intoview", static_cast<std::uint64_t>(activeRow + 1));
        phase("render.rows", implementation->rows.size());
        // Guide 2.4.2: an intermediate zero result must not be presented as the answer.  A lexical pass
        // that found nothing for a photo word is not "no match", it is the half of the answer that the
        // semantic leg exists to supply, and the refine for it has already been dispatched on this same
        // generation.  Saying so here keeps "没有找到匹配内容" off the card for the tens of milliseconds the
        // ANN leg needs instead of flashing it over every semantic hit -- and with the notice hidden the
        // geometry pass has nothing to add, so the card holds the height it already committed to rather
        // than opening a no-match row it would have to fold again a frame later.
        const bool showNoMatch = final && implementation->listedHits.empty() && !refineFollows;
        // A finished answer replaces the failure that explained why there was none, so a notice is
        // consumed here instead of sticking under every later query.  Shell failures do not re-render,
        // so those stay until the next answer, which is the behaviour the person expects.
        if (final && !StatusText().Text().empty()) {
            StatusText().Text(L"");
        }
        SetStatusPanelVisible(BusyText().Visibility() == Visibility::Visible
            || !StatusText().Text().empty());
        // The type tabs are always part of the results surface.  Gating them on the query text made
        // the row appear for a `文档:` prefix and vanish for a plain word, which the mockups never do.
        FilterPanel().Visibility(Visibility::Visible);
        SetNoMatchVisible(showNoMatch);
        ResultsHost().Visibility(implementation->listedHits.empty() && !showNoMatch
            ? Visibility::Collapsed
            : Visibility::Visible);
        // One geometry commit for the whole pass.  The scope opens before anything in the card can ask
        // for a height and commits from the state the pass finishes in, which is the only state a person
        // can ever see -- the UI thread has been inside this function the entire time.
        const DeferredAction batchScope{ [this]
            {
                if (!implementation) {
                    return;
                }
                const bool animate = implementation->geometryBatchAnimate;
                const bool pending = implementation->geometryBatchPending;
                implementation->geometryBatching = false;
                implementation->geometryBatchPending = false;
                implementation->geometryBatchAnimate = false;
                if (pending) {
                    UpdateResultGeometry(animate);
                }
            } };
        implementation->geometryBatching = true;
        UpdateDetailsPanel();
        phase("render.details", 0);
        // Semantic refine keeps the generation and enriches the same list, so the preview has to
        // follow the refreshed hits instead of describing a stale row.
        UpdatePreview();
        phase("render.preview", 0);
        // The inspector has its content now, so this is the moment to ask it how tall it needs, and
        // the geometry pass spends that answer.  Asking after the geometry pass is what made the
        // preview clip inside a card the preview could have afforded.
        UpdatePreviewBodyDp();
        phase("render.body", 0);
        // Guide 2.4.6 point 2: a streaming or refined answer keeps the height it has and changes the
        // rows inside it.  The opening ramp belongs to the card that is not on screen yet; re-ramping it
        // for every later frame is what read as the card breathing, and each of its frames pays a
        // full-window silhouette.
        const bool firstReveal = implementation->targetHeightDp <= LauncherIdleHeightDp;
        UpdateResultGeometry(firstReveal);
        phase("render.geometry", 0);
        // Diagnostics only, and the reason it is honest: XAML arranges the tree it was just told
        // about on the next layout opportunity, after this function has returned, so no phase
        // wrapped around this call can see it.  Asking for the layout here charges the same work to
        // a name, and the later pass finds the tree already arranged and costs nothing extra.
        if (omni::diag::LatencyLog::Instance().Enabled()) {
            const auto probeRows = static_cast<std::uint64_t>(implementation->rows.size());
            // Each forced layout gets its own scope now: they sit one after another, so an outer scope
            // charged the list's arrange to nothing and the root's to both, and the two numbers could
            // not be added up.
            {
                const omni::diag::ScopedPhase listLayout("list.layout", probeRows);
                ResultList().UpdateLayout();
            }
            {
                const omni::diag::ScopedPhase forcedLayout("xaml.layout", probeRows);
                RootGrid().UpdateLayout();
            }
            // The one number that separates "the list is laying out every row" from "the rows are
            // virtualised and each one is expensive": a container count near the row total is a list
            // that realises everything, a count near the viewport is a DataTemplate too heavy for the
            // rows it does realise.  Those two need opposite fixes, and Extent against Viewport says
            // which of them the card is in.
            const auto list = ResultList();
            omni::diag::LatencyLog::Instance().Phase("xaml.viewport",
                std::chrono::steady_clock::duration::zero(),
                static_cast<std::uint64_t>(std::max(0.0, list.ActualHeight())));
            std::uint64_t realized = 0;
            {
                const omni::diag::ScopedPhase walk("xaml.walk", probeRows);
                realized = CountRowContainers(list, 0);
            }
            omni::diag::LatencyLog::Instance().Phase("xaml.realized",
                std::chrono::steady_clock::duration::zero(), realized);
        }
        omni::diag::LatencyLog::Instance().RenderDone(traceId,
            static_cast<std::uint32_t>(implementation->listedHits.size()), final);
        if (!final) {
            return;
        }
        // The answer has stopped changing, so the viewport is worth warming: a picture the person can
        // already see should not pay its first daemon round trip at the moment they point at it.  A
        // streamed frame is not settled yet, which is why this sits after the early return.
        WarmPreviewViewport();
        const std::size_t total = implementation->listedHits.size();
        const std::wstring announcement = total == 0
            ? std::wstring{ L"没有找到匹配内容" }
            : (total >= implementation->topK
                ? L"找到 " + std::to_wstring(total) + L"+ 个结果"
                : L"找到 " + std::to_wstring(total) + L" 个结果");
        AnnounceResultCount(announcement);
        RefreshStatus();
    }

    void MainWindow::RenderItem(winrt::OmniRepere::ResultItem const& item, SearchResult const& hit)
    {
        if (item == nullptr) {
            return;
        }
        item.ObjectId(static_cast<std::int64_t>(hit.objectId));
        const winrt::hstring title{ hit.name };
        if (item.Title() != title) {
            item.Title(title);
        }
        const winrt::hstring glyph{ omni::insights::ResultGlyph(hit.kind, hit.path) };
        if (item.Glyph() != glyph) {
            item.Glyph(glyph);
        }
        // mock 2 paints every row glyph on a coloured chip.  The colour comes out of the same
        // classification as the glyph, so a row can never show a Word tint behind an archive icon;
        // the brush is only rebuilt when the colour actually changed, which keeps a streaming batch
        // from churning brushes for rows that did not move.
        const std::uint32_t tintRgb = omni::insights::ResultGlyphTint(hit.kind, hit.path);
        const Windows::UI::Color tintColor{ 255,
            static_cast<std::uint8_t>((tintRgb >> 16) & 0xFFu),
            static_cast<std::uint8_t>((tintRgb >> 8) & 0xFFu),
            static_cast<std::uint8_t>(tintRgb & 0xFFu) };
        const Media::SolidColorBrush currentTint = item.Tint();
        if (currentTint == nullptr || currentTint.Color() != tintColor) {
            item.Tint(Media::SolidColorBrush{ tintColor });
        }
        // Doc 57.3: the leading icon is the shell's own file-type glyph, keyed on the family so one
        // frame serves every row of it.  A family whose frame has not landed yet keeps the chip
        // above and asks exactly once; the frame arrives from the worker and repaints the row.
        std::wstring iconKey;
        if (platform::NormalizeShellIconKey(hit.path, iconKey)) {
            bool keyed = false;
            Media::ImageSource icon{ nullptr };
            for (std::pair<std::wstring, Media::ImageSource> const& entry : implementation->iconCache) {
                if (entry.first == iconKey) {
                    icon = entry.second;
                    keyed = true;
                    break;
                }
            }
            if (!keyed) {
                RequestShellIcon(iconKey);
            }
            if (icon != item.Icon()) {
                item.Icon(icon);
            }
            const Visibility iconVisibility =
                icon != nullptr ? Visibility::Visible : Visibility::Collapsed;
            if (item.ShellIconVisibility() != iconVisibility) {
                item.ShellIconVisibility(iconVisibility);
                item.ChipVisibility(icon == nullptr
                    ? Visibility::Visible
                    : Visibility::Collapsed);
            }
        }
        // 9.3: the evidence slot keeps its layout box when empty, so a late
        // evidence batch never changes the height of an already visible row. WinUI 3
        // has no Visibility::Hidden, so the empty slot stays Visible and the template
        // reserves its line with MinHeight.
        // doc §32: the row has to answer "why did this result appear", so a known evidence
        // kind keeps its type label even when there is no quotable snippet body (a name,
        // path or extension match has nothing to quote), and extra matches are read out
        // as "另有 N 处匹配".
        std::wstring evidence = hit.evidenceLabel;
        if (!hit.evidenceSnippet.empty()) {
            evidence = evidence.empty()
                ? hit.evidenceSnippet
                : hit.evidenceLabel + L" · “" + hit.evidenceSnippet + L"”";
        }
        if (hit.extraMatches != 0) {
            if (!evidence.empty()) {
                evidence += L" · ";
            }
            evidence += L"另有 " + std::to_wstring(hit.extraMatches) + L" 处匹配";
        }
        const winrt::hstring value{ evidence };
        if (item.Evidence() != value) {
            item.Evidence(value);
        }
        item.EvidenceVisibility(Visibility::Visible);

        std::wstring directory{ hit.path };
        const std::size_t separator = directory.find_last_of(L"\\/");
        directory = separator == std::wstring::npos ? std::wstring{} : directory.substr(0, separator);
        const winrt::hstring location{ ElidePathMiddle(directory, MaxLocationChars) };
        if (item.Location() != location) {
            item.Location(location);
        }

        std::wstring metadata;
        if (hit.indexedSize) {
            metadata = FormatSize(*hit.indexedSize);
            if (hit.indexedMtimeMs) {
                metadata += L" \xB7 " + FormatTime(*hit.indexedMtimeMs);
            }
        }
        else if (hit.indexedMtimeMs) {
            metadata = FormatTime(*hit.indexedMtimeMs);
        }
        item.Metadata(winrt::hstring{ metadata });
        // The metadata slot shares its line with the always-present location, so
        // collapsing it cannot move anything.
        item.MetadataVisibility(metadata.empty() ? Visibility::Collapsed : Visibility::Visible);
        item.KindText(winrt::hstring{ hit.kind });
        // documents/效果图 always draws 修改时间 and 大小, but the query plane answers both as
        // absent on the launcher path.  The backend value wins whenever it exists; otherwise the
        // row asks the bounded stat worker for the file it is about to display and fills in from
        // the cache on a later pass, so nothing here blocks the UI thread.
        std::optional<std::uint64_t> modifiedMs = hit.indexedMtimeMs;
        std::optional<std::uint64_t> sizeBytes = hit.indexedSize;
        if (!modifiedMs.has_value() || !sizeBytes.has_value()) {
            omni::insights::FileMeta cached;
            if (implementation->metaCache.Get(hit.path, cached)) {
                if (!modifiedMs.has_value()) {
                    modifiedMs = cached.modifiedMs;
                }
                if (!sizeBytes.has_value()) {
                    sizeBytes = cached.sizeBytes;
                }
            }
            else {
                RequestFileMeta(hit.path);
            }
        }
        item.ModifiedText(winrt::hstring{ modifiedMs
            ? FormatTime(*modifiedMs)
            : std::wstring{} });
        item.SizeText(winrt::hstring{ sizeBytes
            ? FormatSize(*sizeBytes)
            : std::wstring{} });

        const winrt::hstring path{ hit.path };
        if (item.Path() != path) {
            item.Path(path);
        }

        // Guide 5.1/7.1: the badge counts physical locations and the row itself is one of them, so
        // the wire number (additional copies) is never printed bare -- doing so rendered a two-place
        // group as "x1", an aggregate with nothing to expand.  What the backend could not count
        // exactly is said out loud as a floor rather than rounded into a false census.
        const insights::duplicates::Presentation group =
            insights::duplicates::Describe(hit.duplicates);
        if (group.aggregate) {
            item.DuplicateBadge(winrt::hstring{ group.badge });
            item.DuplicateCount(group.locations);
            item.DuplicateVisibility(Visibility::Visible);
        }
        else {
            item.DuplicateBadge(winrt::hstring{});
            item.DuplicateCount(0);
            item.DuplicateVisibility(Visibility::Collapsed);
        }

        if (hit.page) {
            item.MediaHint(std::wstring{ L"页 " } + std::to_wstring(*hit.page));
            item.MediaHintVisibility(Visibility::Visible);
        }
        else if (hit.bestTimestampSeconds) {
            item.MediaHint(L"字幕 " + FormatMediaTimestamp(*hit.bestTimestampSeconds));
            item.MediaHintVisibility(Visibility::Visible);
        }
        else {
            item.MediaHint(winrt::hstring{});
            item.MediaHintVisibility(Visibility::Collapsed);
        }

        if (IsOfflinePath(hit.path)) {
            // 35: the offline badge keeps the literal token so it stays greppable.
            item.OfflineBadge(L"Offline");
            item.OfflineVisibility(Visibility::Visible);
        }
        else {
            item.OfflineVisibility(Visibility::Collapsed);
        }
        // ApplyExpansionState re-applies the real chevron state right after this.
        item.ChevronGlyph(L"\xE70D");
        item.Expanded(false);
        item.PinnedExpanded(false);
    }

    void MainWindow::RequestFileMeta(std::wstring const& path)
    {
        if (!implementation || !omni::insights::IsStatEligiblePath(path)) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            // The queue is the bound: a pass over 1000 rows costs at most 32 stats, and rows that
            // are refused stay empty rather than turning into a disk sweep.
            if (implementation->exitRequested
                || implementation->metaRequests.size() >= MaxMetaRequestsQueued) {
                return;
            }
            for (std::wstring const& queued : implementation->metaRequests) {
                if (queued == path) {
                    return;
                }
            }
            implementation->metaRequests.push_back(path);
            if (!implementation->metaWorker) {
                implementation->metaWorker = std::thread{ [this] { FileMetaWorker(); } };
            }
        }
        implementation->signal.notify_all();
    }

    void MainWindow::FileMetaWorker()
    {
        while (true) {
            std::wstring path;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested || !implementation->metaRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                path = std::move(implementation->metaRequests.front());
                implementation->metaRequests.pop_front();
            }
            const omni::insights::FileMeta meta = omni::insights::QueryFileMeta(path);
            // One dispatcher item folds in every stat that landed while it was busy.  One item per
            // path put up to 32 queued callbacks ahead of the preview and the render pass, and each
            // of them re-read every realized row, so the queue a picture waited behind was mostly
            // metadata bookkeeping.
            bool schedule = false;
            {
                std::lock_guard lock{ implementation->mutex };
                if (implementation->exitRequested) {
                    return;
                }
                if (implementation->metaResults.size() < MaxMetaRequestsQueued) {
                    implementation->metaResults.emplace_back(path, meta);
                }
                schedule = !implementation->metaApplyScheduled;
                implementation->metaApplyScheduled = schedule;
            }
            if (schedule) {
                PostToUi([this]
                {
                    ApplyFileMetas();
                });
            }
        }
    }

    void MainWindow::ApplyFileMetas()
    {
        if (!implementation) {
            return;
        }
        // The flag and the queue change hands under one lock: a stat that lands while this pass is
        // running schedules the next one rather than arriving in the gap and never being seen.
        std::deque<std::pair<std::wstring, insights::FileMeta>> arrived;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested) {
                return;
            }
            implementation->metaApplyScheduled = false;
            arrived.swap(implementation->metaResults);
        }
        if (arrived.empty()) {
            return;
        }
        std::unordered_map<std::wstring, insights::FileMeta const*> metaByPath;
        metaByPath.reserve(arrived.size() * 2);
        for (std::pair<std::wstring, insights::FileMeta>& entry : arrived) {
            // A refusal is cached too, so a deleted or offline file is not re-probed per keystroke.
            implementation->metaCache.Put(entry.first, entry.second);
            metaByPath.insert_or_assign(entry.first, &entry.second);
        }
        // Rows are pooled across streaming batches, so the cell may already carry a value from an
        // earlier pass or from the daemon.  Only an empty cell is filled, never overwritten.
        // The pass runs over the rows rather than the batch because a copy row is a row the person
        // reads 修改时间 and 大小 from, and it is not in the batch.
        // Hashing the paths that answers came back for turns that one sweep from O(rows x stats)
        // into O(rows + stats): 32 arrivals used to re-read every cell once each, and a row's Path
        // is a WinRT property get -- a freshly allocated string every single time.
        for (winrt::OmniRepere::ResultItem const& item : implementation->rows) {
            if (item == nullptr) {
                continue;
            }
            const auto found = metaByPath.find(std::wstring{ item.Path() });
            if (found == metaByPath.end()) {
                continue;
            }
            insights::FileMeta const& meta = *found->second;
            if (item.ModifiedText().empty()) {
                item.ModifiedText(winrt::hstring{ meta.modifiedMs
                    ? FormatTime(*meta.modifiedMs)
                    : std::wstring{} });
            }
            if (item.SizeText().empty()) {
                item.SizeText(winrt::hstring{ meta.sizeBytes
                    ? FormatSize(*meta.sizeBytes)
                    : std::wstring{} });
            }
        }
        // Exactly one row is described by the details column, so one lookup decides whether any
        // part of this batch concerns it.
        const winrt::OmniRepere::ResultItem selected = SelectedItem();
        if (selected != nullptr && metaByPath.contains(std::wstring{ selected.Path() })) {
            UpdateDetailsPanel();
        }
        // The stamp a cached preview is keyed by is a (size, mtime) pair, and for most files the only
        // place it exists is the presentation cache this call has just filled.  When the file whose
        // stat just landed is the one the inspector is already painting, give the preview one more
        // pass so the surface on screen is recorded now rather than decoded again on the next reopen.
        std::optional<std::uint64_t> previewPass;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->previewActive && !implementation->previewShownSource.empty()) {
                for (std::pair<std::wstring, insights::FileMeta> const& entry : arrived) {
                    if (entry.first == implementation->previewPath) {
                        previewPass = implementation->previewGeneration;
                        break;
                    }
                }
            }
        }
        if (previewPass) {
            ApplyPreview(*previewPass);
        }
    }

    void MainWindow::RequestShellIcon(std::wstring const& key)
    {
        if (!implementation || !platform::IsShellIconKey(key)) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            // The queue is the bound, and the queue holds families rather than rows: a pass over
            // 1000 hits cannot cost more than 32 shell lookups, and a family that cannot start yet
            // stays on the chip instead of parking in an unbounded list.
            if (implementation->exitRequested
                || implementation->iconRequests.size() >= MaxShellIconRequestsQueued) {
                return;
            }
            for (std::wstring const& queued : implementation->iconRequests) {
                if (queued == key) {
                    return;
                }
            }
            implementation->iconRequests.push_back(key);
            if (!implementation->iconWorker) {
                implementation->iconWorker = std::thread{ [this] { ShellIconWorker(); } };
            }
        }
        implementation->signal.notify_all();
    }

    void MainWindow::ShellIconWorker()
    {
        while (true) {
            std::wstring key;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested || !implementation->iconRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                key = std::move(implementation->iconRequests.front());
                implementation->iconRequests.pop_front();
            }
            // Off the UI thread on purpose: an extension is resolved through the shell namespace,
            // and whatever icon handler a third party registered for it is foreign code that must
            // not run inside a keystroke.  The frame is capped by the platform layer, so the copy
            // handed back to the UI thread is bounded.
            platform::ShellIconFrame frame;
            platform::TryLoadShellIcon(key, frame);
            // As for the stat worker: the frames resolved while the dispatcher was busy are folded
            // into one paint pass, because the row sweep below costs the same for one family or ten.
            bool schedule = false;
            {
                std::lock_guard lock{ implementation->mutex };
                if (implementation->exitRequested) {
                    return;
                }
                if (implementation->iconResults.size() < MaxShellIconRequestsQueued) {
                    implementation->iconResults.emplace_back(std::move(key), std::move(frame));
                }
                schedule = !implementation->iconApplyScheduled;
                implementation->iconApplyScheduled = schedule;
            }
            if (schedule) {
                PostToUi([this]
                {
                    ApplyShellIcons();
                });
            }
        }
    }

    void MainWindow::ApplyShellIcons()
    {
        if (!implementation) {
            return;
        }
        std::deque<std::pair<std::wstring, platform::ShellIconFrame>> arrived;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested) {
                return;
            }
            // See ApplyFileMetas: flag and queue swap places inside the same lock.
            implementation->iconApplyScheduled = false;
            arrived.swap(implementation->iconResults);
        }
        if (arrived.empty()) {
            return;
        }
        // The surface is built here, on the UI thread.  WriteableBitmap is the one WinUI 3 image
        // source a decoded frame can be handed to synchronously -- SoftwareBitmapSource only
        // accepts a SoftwareBitmap through an async action, which would leave the icon column blank
        // until that action happened to complete and would race the pass that verifies the row.
        std::unordered_map<std::wstring, Media::ImageSource> paintedByKey;
        paintedByKey.reserve(arrived.size() * 2);
        for (std::pair<std::wstring, platform::ShellIconFrame>& entry : arrived) {
            platform::ShellIconFrame const& frame = entry.second;
            Media::ImageSource painted{ nullptr };
            if (!frame.IsEmpty()) {
                try {
                    Media::Imaging::WriteableBitmap surface{ static_cast<std::int32_t>(frame.width),
                        static_cast<std::int32_t>(frame.height) };
                    const auto buffer = surface.PixelBuffer();
                    const winrt::Windows::Foundation::IInspectable holder{ buffer };
                    winrt::com_ptr<::Windows::Storage::Streams::IBufferByteAccess> accessor;
                    winrt::check_hresult(holder.as(
                        __uuidof(::Windows::Storage::Streams::IBufferByteAccess),
                        accessor.put_void()));
                    std::uint8_t* destination = nullptr;
                    winrt::check_hresult(accessor->Buffer(&destination));
                    const bool copied = platform::CopyShellIconFramePremultiplied(
                        frame, destination, buffer.Capacity());
                    if (copied) {
                        surface.Invalidate();
                        painted = surface;
                    }
                }
                catch (...) {
                    // A surface the image pipeline refuses is not a reason to lose the leading icon:
                    // the row keeps the coloured chip it was already drawing.
                    painted = nullptr;
                }
            }
            bool replaced = false;
            for (std::pair<std::wstring, Media::ImageSource>& cached : implementation->iconCache) {
                if (cached.first == entry.first) {
                    cached.second = painted;
                    replaced = true;
                    break;
                }
            }
            if (!replaced) {
                while (implementation->iconCache.size() >= MaxShellIconCacheEntries) {
                    implementation->iconCache.pop_front();
                }
                implementation->iconCache.emplace_back(entry.first, painted);
            }
            paintedByKey.insert_or_assign(entry.first, painted);
        }
        // Hand the frames to the rows that are already on screen, including the rows that asked
        // before the cache existed and are still drawing a chip.  Rows are pooled across streaming
        // batches, so this is also what repaints a recycled row with the family it now shows --
        // including the copy rows, which are drawn from the same family and are not in the batch.
        // One sweep serves the whole batch and each row reads its Path and folds the family key
        // once rather than once per arrival: 50 rows against 32 families is the difference between
        // 1600 property gets and 50, every one of them inside a dispatcher item of its own before.
        for (winrt::OmniRepere::ResultItem const& item : implementation->rows) {
            if (item == nullptr) {
                continue;
            }
            const std::wstring path{ item.Path() };
            std::wstring itemKey;
            if (!platform::NormalizeShellIconKey(path, itemKey)) {
                continue;
            }
            const auto found = paintedByKey.find(itemKey);
            if (found == paintedByKey.end()) {
                continue;
            }
            const Media::ImageSource painted = found->second;
            if (painted != item.Icon()) {
                item.Icon(painted);
            }
            const Visibility iconVisibility =
                painted != nullptr ? Visibility::Visible : Visibility::Collapsed;
            if (item.ShellIconVisibility() != iconVisibility) {
                item.ShellIconVisibility(iconVisibility);
                item.ChipVisibility(painted == nullptr
                    ? Visibility::Visible
                    : Visibility::Collapsed);
            }
        }
    }

    void MainWindow::UpdateDetailsPanel()
    {
        if (!implementation) {
            return;
        }
        // Whatever this writes changes the column's chrome, its snippet, or both, and none of it is
        // measurable until the layout pass that follows has run.  Asking once at the top covers every
        // exit -- including the two that collapse the column, which is exactly where a collapsed
        // panel raises no size change to notice that its height has been given back.
        RequestPreviewMeasurement();
        // Guide 6.1: with the switch off the right column is not built at all, so no selection,
        // batch or metadata arrival may bring it back on its own.
        if (!implementation->previewEnabled) {
            if (auto panel = DetailsPanel()) {
                panel.Visibility(Visibility::Collapsed);
            }
            return;
        }
        const winrt::OmniRepere::ResultItem item = SelectedItem();
        // The row answers for the location it shows, not for the batch entry it was born from: an
        // open group puts several physical locations on screen under one objectId, and the inspector
        // has to describe the one under the highlight.  Asked by list position through the same
        // table the hover and the shell actions use, so all three always agree.
        std::optional<SearchResult> hit = SlotHit(ResultList().SelectedIndex());
        if (item == nullptr || !hit.has_value()) {
            DetailsPanel().Visibility(Visibility::Collapsed);
            return;
        }
        DetailsPanel().Visibility(Visibility::Visible);
        DetailsIcon().Glyph(item.Glyph());
        // Mockup 03 repeats the row's leading icon in the inspector header, so the header borrows
        // the row's already-resolved icon and the two visibilities that choose between the shell
        // glyph and the coloured chip.  They are copied, never recomputed, so the header can never
        // disagree with the row it describes or show two leading icons at once.
        if (auto header = DetailsShellIcon()) {
            header.Source(item.Icon());
            header.Visibility(item.ShellIconVisibility());
        }
        if (auto chip = DetailsChip()) {
            if (const Media::SolidColorBrush tint = item.Tint()) {
                chip.Background(tint);
            }
            chip.Visibility(item.ChipVisibility());
        }
        DetailsTitle().Text(item.Title());
        const std::wstring typeName{ omni::insights::ResultTypeName(hit->kind, hit->path) };
        std::wstring subtitle{ typeName };
        if (hit->indexedSize) {
            subtitle += L" \xB7 " + FormatSize(*hit->indexedSize);
        }
        DetailsSubtitle().Text(winrt::hstring{ subtitle });
        DetailsPreview().Text(item.Evidence());
        DetailsPathText().Text(item.Path());
        // Same rule as the row: the daemon wins, and the bounded stat worker covers the columns
        // the mock always draws.  The inspector asks for exactly one file, so it does not have to
        // share the per-pass budget of the list.
        std::optional<std::uint64_t> modifiedMs = hit->indexedMtimeMs;
        std::optional<std::uint64_t> sizeBytes = hit->indexedSize;
        if (!modifiedMs.has_value() || !sizeBytes.has_value()) {
            omni::insights::FileMeta cached;
            if (implementation->metaCache.Get(hit->path, cached)) {
                if (!modifiedMs.has_value()) {
                    modifiedMs = cached.modifiedMs;
                }
                if (!sizeBytes.has_value()) {
                    sizeBytes = cached.sizeBytes;
                }
            }
            else {
                RequestFileMeta(hit->path);
            }
        }
        DetailsModifiedText().Text(winrt::hstring{ modifiedMs
            ? FormatTime(*modifiedMs)
            : std::wstring{} });
        DetailsSizeText().Text(winrt::hstring{ sizeBytes
            ? FormatSizeWithBytes(*sizeBytes)
            : std::wstring{} });
        // mock 4 draws 文件信息 as one row per fact, and only the facts it knows.  The media row
        // therefore names itself after whatever the hit actually matched on, and the status row
        // only appears for a source the daemon reported as offline.
        std::wstring mediaLabel;
        std::wstring mediaText;
        if (hit->page) {
            mediaLabel = L"匹配页码";
            mediaText = std::wstring{ L"第 " } + std::to_wstring(*hit->page) + L" 页";
        }
        else if (hit->bestTimestampSeconds) {
            mediaLabel = L"匹配时间点";
            mediaText = FormatMediaTimestamp(*hit->bestTimestampSeconds);
        }
        DetailsMediaLabel().Text(winrt::hstring{ mediaLabel });
        DetailsMediaText().Text(winrt::hstring{ mediaText });
        DetailsMediaLabel().Visibility(mediaText.empty() ? Visibility::Collapsed : Visibility::Visible);
        DetailsMediaText().Visibility(mediaText.empty() ? Visibility::Collapsed : Visibility::Visible);
        const bool offline = IsOfflinePath(hit->path);
        DetailsStatusText().Visibility(offline ? Visibility::Visible : Visibility::Collapsed);
        DetailsStatusLabel().Visibility(offline ? Visibility::Visible : Visibility::Collapsed);
        if (offline) {
            // 35: the badge keeps the literal token so it stays greppable.
            DetailsStatusText().Text(winrt::hstring{ L"离线 Offline" });
        }
        std::wstring extension;
        const std::size_t lastSeparator = hit->path.find_last_of(L"\\/");
        const std::size_t lastDot = hit->path.find_last_of(L'.');
        if (hit->kind == L"file" && lastDot != std::wstring::npos
            && (lastSeparator == std::wstring::npos || lastDot > lastSeparator)) {
            extension = hit->path.substr(lastDot + 1u);
        }
        // mock 4 spells the type out as "Microsoft Word 文档 (.docx)"; the raw business kind only
        // survives when there is no extension to name the format from.
        DetailsTypeText().Text(winrt::hstring{ extension.empty()
            ? typeName
            : typeName + L" (." + extension + L")" });
    }

    void MainWindow::WireItemContainer(
        Microsoft::UI::Xaml::Controls::ListViewItem const& container,
        winrt::OmniRepere::ResultItem const& item)
    {
        if (container == nullptr || item == nullptr) {
            return;
        }
        // The row's box is what the row height commits to, so the box is set on the container and
        // the row's own padding stays where the template puts it.  Setting it on Content() instead
        // never ran -- the content of a data-bound container is the ResultItem, not the visual --
        // and a vertical inset here would also pull the divider and the copy-group stem away from
        // the edges of the box they are measured against.
        const int rowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        container.MinHeight(static_cast<double>(rowHeightDp));
        // What a screen reader hears for this row, taken from the item rather than from the
        // path, because the tail line of an open group is a count and not a file and is still a
        // row somebody lands on.  It is written on every pass including the empty one: an
        // attached value stays on a container until somebody overwrites it, the list reuses its
        // item instances between batches, and a skipped write is how the group row ended up
        // introducing a settings row.  Binding it in the container style was tried first and
        // wrote nothing at all -- an unset style value still outranks the name UIA would derive
        // from the row's own text, so every row went silent.
        Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            container, item.AutomationName());
    }

    // Give every realized row the name of the row it is showing.
    //
    // The list virtualizes, so the question "which row is this container?" has an answer only
    // while the generator is placing rows, and asking it from the code that changed the data is
    // what named a copy row after a settings row: the answer for a position the batch has just
    // inserted is either nothing at all or the container that used to sit there.  Container-
    // ContentChanging names the item that changed hands but carries no container, and the one
    // question it makes possible -- what is this container holding now -- is exactly the question
    // a container can answer for itself, because its Content is what the row template is bound
    // to.  So the write waits for layout and reads the pair off one object, which cannot
    // disagree with itself.
    void MainWindow::SyncRowNames()
    {
        if (!implementation || !implementation->rowNamesDirty) {
            return;
        }
        implementation->rowNamesDirty = false;
        // Bounded by the render cap rather than by the batch, because this is the list's own item
        // count: a position the virtualizing panel has not realized answers with no container, and
        // asking it costs nothing beyond that.  WireItemContainer is a no-op for exactly those.
        const std::int32_t count = static_cast<std::int32_t>(ResultList().Items().Size());
        for (std::int32_t index = 0; index < count; ++index) {
            if (auto container = ResultList().ContainerFromIndex(index).try_as<ListViewItem>()) {
                WireItemContainer(container, container.Content().try_as<winrt::OmniRepere::ResultItem>());
            }
        }
    }

    winrt::OmniRepere::ResultItem MainWindow::SelectedItem()
    {
        if (!implementation) {
            return nullptr;
        }
        return ResultList().SelectedItem().try_as<winrt::OmniRepere::ResultItem>();
    }

    winrt::OmniRepere::ResultItem MainWindow::FindRenderedItem(std::int64_t objectId)
    {
        if (!implementation || objectId == 0) {
            return nullptr;
        }
        for (winrt::OmniRepere::ResultItem const& item : implementation->rendered) {
            if (item.ObjectId() == objectId) {
                return item;
            }
        }
        return nullptr;
    }
    // Guide 11: one keystroke, one Active Result, and the keyboard stays on the surface that had it --
    // the list is never given focus by stepping through it.  9.2: keyboard selection also freezes the
    // visible order, so a streamed batch cannot move the row under the user.
    void MainWindow::MoveActiveResult(bool forward)
    {
        if (!implementation) {
            return;
        }
        ResultList().Visibility(Visibility::Visible);
        implementation->pointerControlsSelection = false;
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->resultsInteracted = true;
        }
        if (forward) {
            SelectNext();
        }
        else {
            SelectPrevious();
        }
    }

    void MainWindow::SelectNext()
    {
        const int count = static_cast<int>(ResultList().Items().Size());
        if (count == 0) {
            return;
        }
        AbortDuplicateHover();
        int index = ResultList().SelectedIndex();
        index = index < 0 ? 0 : std::min(index + 1, count - 1);
        ResultList().SelectedIndex(index);
        ScrollRowIntoView(ResultList(), index);
    }

    void MainWindow::SelectPrevious()
    {
        const int count = static_cast<int>(ResultList().Items().Size());
        if (count == 0) {
            return;
        }
        AbortDuplicateHover();
        int index = ResultList().SelectedIndex();
        index = index < 0 ? 0 : std::max(index - 1, 0);
        ResultList().SelectedIndex(index);
        ScrollRowIntoView(ResultList(), index);
    }

    // Guide 5/11: PageDown/PageUp move the Active Result by one screenful of rows -- the same page
    // the window height committed to -- and clamp at the ends rather than wrapping.  At or below the
    // page size the step degenerates to one row, so a short list cannot jump past its own end.
    void MainWindow::PageResults(bool forward)
    {
        const int count = static_cast<int>(ResultList().Items().Size());
        if (count == 0) {
            return;
        }
        AbortDuplicateHover();
        const int index = ResultList().SelectedIndex();
        const int page = insights::launcher::VisibleRowCount(count) > 0
            ? insights::launcher::VisibleRowCount(count) : 1;
        const int next = forward
            ? std::min(index < 0 ? 0 : index + page, count - 1)
            : std::max(index < 0 ? 0 : index - page, 0);
        ResultList().SelectedIndex(next);
        ScrollRowIntoView(ResultList(), next);
    }

    bool MainWindow::ToggleSelectedDuplicate(bool expand)
    {
        const auto item = SelectedItem();
        if (item == nullptr || item.DuplicateVisibility() == Visibility::Collapsed) {
            return false;
        }
        // 13.3: the keyboard path pins the group, so scrolling away keeps it open.
        SetRowExpanded(item, expand ? true : !item.Expanded(), true);
        return true;
    }

    void MainWindow::ApplyExpansionState()
    {
        if (!implementation) {
            return;
        }
        // Every copy row on screen was derived from the rows below, so the set is rebuilt on each
        // pass rather than patched: guide 7.2 allows one hovered group and one pinned group at a
        // time, so one pass costs at most two groups however long the answer is.
        implementation->copyHits.clear();
        implementation->copyGroups.clear();
        for (std::size_t index = 0; index < implementation->rendered.size(); ++index) {
            const winrt::OmniRepere::ResultItem parent = implementation->rendered[index];
            const std::int64_t objectId = parent.ObjectId();
            const bool expand = parent.DuplicateVisibility() == Visibility::Visible
                && (objectId == implementation->pinnedObjectId
                    || objectId == implementation->hoverObjectId);
            if (parent.Expanded() != expand) {
                parent.Expanded(expand);
            }
            const bool pinned = objectId != 0 && objectId == implementation->pinnedObjectId;
            if (parent.PinnedExpanded() != pinned) {
                parent.PinnedExpanded(pinned);
            }
            wchar_t const* const glyph = expand ? L"\xE70E" : L"\xE70D";
            if (wcscmp(parent.ChevronGlyph().c_str(), glyph) != 0) {
                parent.ChevronGlyph(glyph);
            }
            if (!expand || objectId == 0 || index >= implementation->listedHits.size()) {
                continue;
            }
            SearchResult const& hit = implementation->listedHits[index];
            // Guide 7.1: the badge counts physical locations and the expansion lists them, so the
            // parent's own location is the first of the rows below rather than a fifth thing beside
            // them.  The wire carries only a handful of samples per hit, so beyond those the group
            // ends with one line that counts what it cannot name.
            std::vector<SearchResult> copies;
            copies.reserve(hit.duplicateSamples.size() + 1u);
            copies.push_back(CopyRowHit(hit, hit.path));
            for (GroupSample const& sample : hit.duplicateSamples) {
                if (sample.path.empty()) {
                    // A location with no path can be neither opened, revealed nor described, so it
                    // is not a row; the count at the end of the group accounts for it instead.
                    continue;
                }
                SearchResult copy = CopyRowHit(hit, sample.path);
                if (!sample.name.empty()) {
                    copy.name = sample.name;
                }
                copies.push_back(std::move(copy));
            }

            auto const found = implementation->copyGroups.find(objectId);
            CopyGroup* group = nullptr;
            if (found != implementation->copyGroups.end()) {
                group = &found->second;
            }
            else {
                CopyGroup fresh;
                fresh.firstHit = implementation->copyHits.size();
                // Rehashing an unordered_map leaves element references alone, so the pointer above
                // stays valid for the rest of this pass even though later rows insert more groups.
                group = &implementation->copyGroups.emplace(objectId, std::move(fresh)).first->second;
            }
            for (std::size_t copy = 0; copy < copies.size(); ++copy) {
                if (copy < group->items.size()) {
                    // Same slot as the previous pass, so the row keeps its container: a streamed
                    // batch that leaves the group open must not flicker the copies.
                    RenderItem(group->items[copy], copies[copy]);
                }
                else {
                    winrt::OmniRepere::ResultItem row = make<implementation::ResultItem>();
                    RenderItem(row, copies[copy]);
                    group->items.push_back(std::move(row));
                }
                implementation->copyHits.push_back(copies[copy]);
            }
            while (group->items.size() > copies.size()) {
                group->items.pop_back();
            }
            const std::wstring hidden = insights::duplicates::SummarizeHiddenLocations(
                parent.DuplicateCount(), static_cast<std::uint32_t>(copies.size()));
            if (hidden.empty()) {
                group->overflow = nullptr;
            }
            else {
                if (group->overflow == nullptr) {
                    group->overflow = make<implementation::ResultItem>();
                }
                RenderOverflowRow(group->overflow, hidden);
            }
        }
    }

    void MainWindow::SetRowExpanded(winrt::OmniRepere::ResultItem const& item, bool expand, bool pinned)
    {
        if (!implementation || item == nullptr) {
            return;
        }
        const std::int64_t objectId = item.ObjectId();
        if (objectId == 0) {
            return;
        }
        if (expand) {
            if (pinned) {
                implementation->pinnedObjectId = objectId;
                implementation->hoverObjectId = 0;
            }
            else {
                implementation->hoverObjectId = objectId;
            }
        }
        else if (pinned) {
            if (implementation->pinnedObjectId == objectId) {
                implementation->pinnedObjectId = 0;
            }
        }
        else if (implementation->hoverObjectId == objectId) {
            implementation->hoverObjectId = 0;
        }
        implementation->hoverCandidateId = 0;
        if (implementation->hoverTimer) {
            implementation->hoverTimer.Stop();
        }
        ApplyExpansionState();
        SyncRowSlots();
        UpdateResultGeometry(true);
    }

    void MainWindow::HandleChevronToggle(winrt::OmniRepere::ResultItem const& item)
    {
        if (!implementation || item == nullptr || item.DuplicateVisibility() == Visibility::Collapsed) {
            return;
        }
        // 13.3: the arrow is an explicit pin; clicking a pinned arrow releases it.
        SetRowExpanded(item, implementation->pinnedObjectId != item.ObjectId(), true);
    }

    bool MainWindow::CollapseActiveRow()
    {
        if (!implementation) {
            return false;
        }
        if (implementation->pinnedObjectId == 0 && implementation->hoverObjectId == 0) {
            return false;
        }
        // 21.1: the first Escape collapses the expanded group, the second hides.
        implementation->pinnedObjectId = 0;
        implementation->hoverObjectId = 0;
        implementation->hoverCandidateId = 0;
        if (implementation->collapseTimer) {
            implementation->collapseTimer.Stop();
        }
        if (implementation->hoverTimer) {
            implementation->hoverTimer.Stop();
        }
        ApplyExpansionState();
        SyncRowSlots();
        UpdateResultGeometry(true);
        return true;
    }

    void MainWindow::OnResultSelectionChanged(IInspectable const&, SelectionChangedEventArgs const&)
    {
        // Guide 6.1: the Active Result may have moved by keyboard or pointer; the right column
        // follows it instead of showing a stale object.
        UpdateDetailsPanel();
        UpdatePreview();
    }
    void MainWindow::UpdatePreview()
    {
        if (!implementation) {
            return;
        }
        // The wait between the arrow key and this call is the part of a preview nobody could see: it
        // is the list repaint that moving the Active Result costs, and it is spent before the column
        // even learns there is something to show.  Consumed unconditionally, so a preview armed by any
        // other road -- the switch, a fresh answer -- never inherits an older keystroke.
        if (implementation->navKeyAt.time_since_epoch().count() != 0) {
            omni::diag::LatencyLog::Instance().Phase("preview.arm",
                std::chrono::steady_clock::now() - implementation->navKeyAt,
                static_cast<std::uint64_t>(ResultList().SelectedIndex() + 1));
            implementation->navKeyAt = std::chrono::steady_clock::time_point{};
        }
        // Guide 6.1: with the switch off the right column is not built at all; with it on the
        // preview is a projection of the Active Result rather than a surface, so it cannot be
        // opened, dismissed, or left behind describing an object the list no longer holds.
        if (!implementation->previewEnabled) {
            ClearPreview();
            // The column is released, so whatever card height it was owed is released with it.
            RequestPreviewMeasurement();
            return;
        }
        std::uint64_t generation = 0;
        {
            std::lock_guard lock{ implementation->mutex };
            generation = ++implementation->previewGeneration;
            implementation->previewActive = true;
        }
        // The question a preview owes is "keystroke to picture on screen", which ends at a later and
        // different moment than the list's answer does, so the Active Result carries a trace of its own.
        // The row the person just arrowed past no longer owes a picture, so its trace closes as
        // abandoned rather than being left open to be mistaken for a slow one.
        auto& previewLog = omni::diag::LatencyLog::Instance();
        if (implementation->previewTraceId != 0) {
            previewLog.AbandonTrace(implementation->previewTraceId);
            implementation->previewTraceId = 0;
        }
        implementation->previewTraceId = previewLog.BeginTrace(omni::diag::TraceKind::Preview);
        PreparePreview(generation, implementation->previewFromHover);
    }

    void MainWindow::ClearPreview()
    {
        if (!implementation) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            // 18.2: bumping the generation is what cancels a decode that is already in flight.
            // The worker keeps running and the value it returns is simply refused on arrival.
            ++implementation->previewGeneration;
            implementation->previewActive = false;
            implementation->previewRequests.clear();
            implementation->previewHit = SearchResult{};
            implementation->previewContent = omni::insights::QuickLookContent{};
            implementation->previewPath.clear();
        }
        if (implementation->previewTimer) {
            implementation->previewTimer.Stop();
        }
        if (auto image = DetailsPreviewImage()) {
            // 73: dropping the source releases the surface from the visual tree.  The cache next to it
            // keeps the pixels for a declared budget, so the next reopen is a lookup, not a decode --
            // which is what lets this stay immediate without being expensive the second time.
            image.Source(nullptr);
            image.Visibility(Visibility::Collapsed);
        }
        implementation->previewShownSource.clear();
        // Nothing is owed and nothing is on credit.  A request already in flight is refused by the
        // generation, so the flag that lets the card hold on to its picture has to go with it.
        implementation->previewImagePending = false;
        if (implementation->previewTraceId != 0) {
            omni::diag::LatencyLog::Instance().AbandonTrace(implementation->previewTraceId);
            implementation->previewTraceId = 0;
        }
        if (auto text = DetailsPreviewScroll()) {
            text.Visibility(Visibility::Visible);
        }
    }

    void MainWindow::PreparePreview(std::uint64_t generation, bool fromHover)
    {
        if (!implementation) {
            return;
        }
        const std::size_t items = static_cast<std::size_t>(ResultList().Items().Size());
        const int index = ResultList().SelectedIndex();
        if (items == 0 || index < 0 || static_cast<std::size_t>(index) >= items) {
            ClearPreview();
            return;
        }
        bool wantsImage = false;
        {
            std::lock_guard lock{ implementation->mutex };
            if (!implementation->previewActive || generation != implementation->previewGeneration) {
                return;
            }
            // Clamped by the rows rather than by the batch, and resolved through the same table as
            // the inspector and the shell actions: the preview of a copy row is the copy.
            const std::optional<SearchResult> slot = SlotHit(index);
            if (!slot.has_value()) {
                // The row names no file at all -- no batch has landed yet, or the Active Result is
                // the tail line that counts locations the wire never listed -- so the projection
                // describes nothing rather than inventing a hit the daemon has not returned.
                implementation->previewHit = SearchResult{};
                implementation->previewContent = omni::insights::BuildQuickLook(
                    implementation->previewHit, std::wstring{}, false);
                implementation->previewPath.clear();
            }
            else {
                implementation->previewHit = *slot;
                implementation->previewPath = implementation->previewHit.path;
                implementation->previewContent = omni::insights::BuildQuickLook(
                    implementation->previewHit, std::wstring{}, false);
                // The backend reports most pictures with the generic `file` kind, so the extension is
                // part of the question: without it the rows the list already draws as pictures never
                // get a bitmap request at all and the column is text for ever.
                wantsImage = omni::insights::KindWantsPreviewImage(implementation->previewHit.kind,
                    implementation->previewHit.path)
                    && !implementation->previewPath.empty();
            }
        }
        // 73: the surface for this row may already be in the cache -- reopening the column on the row
        // the person was just looking at is the ordinary case -- and then it paints from this very
        // call, so both the settle pause and the daemon round trip are skipped.
        const bool replayed = wantsImage && ReuseCachedPreview(generation);
        // A replay skips the daemon round trip, and with it the prefetch the round trip normally
        // carries.  The neighbours still owe the next arrow key an answer, so the window is asked
        // for here instead of being silently dropped along with the request.
        if (replayed) {
            RequestPreviewNeighborhood(generation, index);
        }
        // Guide 10.4/12: hover must not start a full media decode, so the hover delay is a tunable and
        // an off switch at once -- off means a pointer that walks the list decorates rows but never
        // decodes them.  A keyboard move is a deliberate selection and keeps the short enrich delay.
        const bool hoverRefreshDisabled = fromHover && implementation->previewHoverDelayMs == 0;
        // Whether this row still owes a picture.  It is set here, where the two reasons not to ask the
        // daemon are both known, and cleared by whichever answer arrives, so it cannot outlive the
        // request that armed it.  Like the rest of the preview state it is UI-thread-only: ApplyPreview
        // and PresentPreview are both reached through the dispatcher.
        implementation->previewImagePending = wantsImage && !replayed && !hoverRefreshDisabled;
        if (implementation->previewTimer) {
            implementation->previewTimer.Stop();
            if (wantsImage && !replayed && !hoverRefreshDisabled) {
                const std::uint32_t delayMs = fromHover && implementation->previewHoverDelayMs > 0
                    ? implementation->previewHoverDelayMs
                    : static_cast<std::uint32_t>(PreviewEnrichDelayMs);
                // A zero delay means "as soon as this row can be answered", and a
                // DispatcherQueueTimer cannot say that: 1 ms is rounded up to the next queue tick,
                // which the recorder showed as 15-30 ms on an otherwise idle desktop.  The keyboard
                // move is this case, so it hands the path to the worker on this call stack.
                if (delayMs == 0) {
                    std::wstring path;
                    {
                        std::lock_guard lock{ implementation->mutex };
                        path = implementation->previewPath;
                    }
                    RequestPreviewImage(generation, path);
                }
                else {
                    // The settle pause and the fetch run beside each other instead of in series.  The
                    // hovered row and its neighbours go to the worker now, as neighbours, so by the
                    // time the pause expires the picture is already finished pixels waiting in the
                    // cache and RequestPreviewImage answers without leaving the process.  Guide 10.4/12
                    // keeps hover away from a full media decode and this does not break it: the thing
                    // being fetched is the same bounded 256px cached thumbnail Guide 6.1 already
                    // sanctions for neighbours, asked one row wider.
                    RequestPreviewNeighborhood(generation, index, /*includeActive=*/true);
                    implementation->previewTimer.Interval(std::chrono::milliseconds{
                        static_cast<int>(delayMs) });
                    implementation->previewTimer.Start();
                }
            }
        }
        ApplyPreview(generation);
    }

    void MainWindow::ApplyPreview(std::uint64_t generation)
    {
        if (!implementation) {
            return;
        }
        std::wstring imagePath;
        SearchResult hit;
        {
            std::lock_guard lock{ implementation->mutex };
            if (!implementation->previewActive || generation != implementation->previewGeneration) {
                return;
            }
            imagePath = implementation->previewContent.imagePath;
            hit = implementation->previewHit;
        }
        auto image = DetailsPreviewImage();
        if (!image) {
            return;
        }
        const auto shown = image.Source();
        const bool painted = shown != nullptr && image.Visibility() == Visibility::Visible;
        // Re-applying the surface that is already up would hand the compositor a second surface for
        // one picture and then re-ask the column how tall it wants to be -- which is the flicker a
        // returning worker used to cause every time it answered a preview the person was still
        // looking at.  Applying what is already up is therefore a no-op, and the record it renews
        // costs one hash lookup: the identity a surface is keyed by can arrive from the metadata
        // worker after the decode did, and this is what lets a late stamp still name the pixels.
        const bool alreadyShowing = !imagePath.empty()
            && imagePath == implementation->previewShownSource && painted;
        bool showImage = alreadyShowing;
        // The width of the surface this call put on screen, or 0 for a call that painted nothing.
        // It doubles as "a picture reached the visual tree in this pass", which is what closes the
        // preview trace at the bottom of the method.
        std::uint32_t paintedWidth = 0;
        if (!alreadyShowing) {
            // A surface that exists is painted here and nowhere else.  Building a BitmapImage over
            // the file's URI used to be the fallback, and it put an asynchronous decode inside the
            // frame the row was selected in: the card measured itself against nothing, presented a
            // second time when the pixels landed, and every reopen of a row paid for the whole
            // decode again because nothing on this plane could prove the old surface was still it.
            // A row with no surface yet is therefore a row to wait for, not a row to decode.
            Media::ImageSource surface = CachedPreviewBitmap(hit, imagePath);
            if (surface != nullptr) {
                image.Source(surface);
                implementation->previewShownSource = imagePath;
                showImage = true;
                if (auto const bitmap = surface.try_as<Media::Imaging::WriteableBitmap>()) {
                    const int edge = bitmap.PixelWidth();
                    paintedWidth = edge > 0 ? static_cast<std::uint32_t>(edge) : 0u;
                }
            }
        }
        // A row that wants a picture it does not have yet keeps the one that is up while the worker
        // is on its way.  Folding down to the evidence text and back up again is what made the card
        // breathe on every arrow key; holding the surface costs one stale picture for the few
        // milliseconds a decode takes, and the worker always answers -- with pixels or with the
        // row's own text.
        if (!showImage && painted && implementation->previewImagePending) {
            showImage = true;
        }
        image.Visibility(showImage ? Visibility::Visible : Visibility::Collapsed);
        if (!showImage) {
            image.Source(nullptr);
            implementation->previewShownSource.clear();
        }
        // One box, one content: the text half yields to the image and comes back for every hit the
        // image pipeline declined.
        if (auto text = DetailsPreviewScroll()) {
            text.Visibility(showImage ? Visibility::Collapsed : Visibility::Visible);
        }
        // A bitmap and a snippet ask for different bands, and this is the first moment the column
        // knows which of the two it holds.  Without this the image half of the box never grows past
        // its floor.  A repaint of what is already on screen asks for nothing the column has not
        // already answered, so it owes no measurement -- which is what stops the card breathing on
        // a no-op.
        if (!alreadyShowing) {
            RequestPreviewMeasurement();
        }
        // The trace for one preview ends at the frame the surface reaches the screen, which the image
        // element reports.  A preview that settles on text has no such frame, so it closes here as a
        // preview without a picture rather than being left open until the next row.
        if (implementation->previewTraceId != 0) {
            auto& log = omni::diag::LatencyLog::Instance();
            log.PreviewMetadata(implementation->previewTraceId, generation, showImage ? 1u : 0u);
            if (paintedWidth != 0) {
                // The surface entering the visual tree is the last moment on this plane that a
                // preview trace can honestly name: the compositor frame lands one tick later and
                // nobody is told when that happens.  The image element's own Opened event claimed
                // that moment, but it does not fire for a WriteableBitmap handed over already
                // decoded -- which is the only way this column paints -- so all twenty-odd previews
                // of a recording session closed as "no picture" and the one number the column
                // exists to answer never reached the log.  Metadata first, then the close: marking
                // presented completes the trace, and a completed trace keeps nobody's kind.
                log.MarkPresented(implementation->previewTraceId, paintedWidth);
                implementation->previewTraceId = 0;
            }
            else if (!showImage && !implementation->previewImagePending) {
                log.AbandonTrace(implementation->previewTraceId);
                implementation->previewTraceId = 0;
            }
        }
    }

    void MainWindow::RequestPreviewImage(std::uint64_t generation, std::wstring const& path)
    {
        if (!implementation || path.empty()) {
            return;
        }
        // The row's own hit travels with the request.  A finished surface is only worth caching when
        // something can name the file identity it was decoded from, and by the time the answer lands
        // the column may describe another row -- so the identity has to leave with the request rather
        // than be looked up again on arrival.  Read before the lock: the row tables belong to the UI
        // thread and the mutex does not describe them.
        SearchResult armedHit;
        if (const std::optional<SearchResult> slot = SlotHit(ResultList().SelectedIndex());
            slot.has_value() && slot->path == path) {
            armedHit = *slot;
        }
        // A hover prefetch may well have delivered this very row while the settle pause ran.  When it
        // did the column already holds finished pixels, so the pipe round trip, the JPEG decode and
        // the second present all disappear and the picture arrives on this call stack -- which is the
        // whole reason the prefetch exists.  ReuseCachedPreview re-checks the generation and the armed
        // path under the lock, so a row that moved on in the meantime simply declines.
        if (armedHit.path == path && ReuseCachedPreview(generation)) {
            implementation->previewImagePending = false;
            ApplyPreview(generation);
            RequestPreviewNeighborhood(generation, ResultList().SelectedIndex());
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive
                || generation != implementation->previewGeneration) {
                return;
            }
            // One bounded window, newest wins: a worker still busy with the previous row picks up
            // the replacement instead of growing a queue, and the row the person asked for goes in
            // first so it never queues behind its own neighbours.
            Implementation::PreviewRequest request;
            request.generation = generation;
            request.path = path;
            request.hit = armedHit;
            implementation->previewRequests.assign(1u, std::move(request));
            if (!implementation->previewWorker) {
                implementation->previewWorker = std::thread{ [this] { PreviewWorker(false); } };
            }
        }
        implementation->signal.notify_all();
        // Everything the next arrow key is likely to ask for is asked for now, while this row is
        // still the one being decoded.
        RequestPreviewNeighborhood(generation, ResultList().SelectedIndex());
    }

    // Guide 6.1 prefetch.  Per AGENTS 37 the window is declared rather than guessed -- purpose (do
    // the next rows decode before they are asked for), key (the row path and its identity stamp),
    // max size (MaxPreviewNeighborhood requests, replaced wholesale on every move), eviction (the
    // generation invalidates the whole window the moment the Active Result leaves it), and
    // invalidation (a row the bounded preview cache already holds is never requested again).
    void MainWindow::RequestPreviewSlots(std::uint64_t generation,
        std::vector<int> const& slots)
    {
        if (!implementation || slots.empty()) {
            return;
        }
        std::vector<Implementation::PreviewRequest> window;
        for (const int index : slots) {
            const std::optional<SearchResult> slot = SlotHit(index);
            if (!slot.has_value() || slot->path.empty()
                || !omni::insights::KindWantsPreviewImage(slot->kind, slot->path)) {
                continue;
            }
            // A surface the cache already holds needs neither a round trip nor a decode, and
            // asking for it twice would charge the budget for a second copy of the same pixels.
            const std::uint64_t stamp = PreviewStampFor(*slot);
            if (stamp != 0
                && implementation->previewCache.Find(PreviewCacheKeyFor(slot->path, stamp))
                    != nullptr) {
                continue;
            }
            Implementation::PreviewRequest request;
            request.generation = generation;
            request.path = slot->path;
            request.hit = *slot;
            request.neighbor = true;
            window.push_back(std::move(request));
        }
        if (window.empty()) {
            return;
        }
        bool queued = false;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive
                || generation != implementation->previewGeneration) {
                return;
            }
            for (Implementation::PreviewRequest& candidate : window) {
                if (implementation->previewSpeculative.size() >= MaxPreviewNeighborhood) {
                    break;
                }
                bool alreadyQueued = false;
                for (Implementation::PreviewRequest const& waiting
                    : implementation->previewSpeculative) {
                    if (waiting.path == candidate.path) {
                        alreadyQueued = true;
                        break;
                    }
                }
                if (alreadyQueued) {
                    continue;
                }
                implementation->previewSpeculative.push_back(std::move(candidate));
                queued = true;
            }
            if (!implementation->previewSpeculativeWorker
                && !implementation->previewSpeculative.empty()) {
                implementation->previewSpeculativeWorker =
                    std::thread{ [this] { PreviewWorker(true); } };
            }
        }
        if (queued) {
            implementation->signal.notify_all();
        }
    }

    void MainWindow::RequestPreviewNeighborhood(std::uint64_t generation, int slotIndex,
        bool includeActive)
    {
        // Nearest first, both sides at once, which is what the bounded queue wants to be handed.
        std::vector<int> slots;
        slots.reserve(static_cast<std::size_t>(1 + 2 * MaxPreviewNeighbourOffsets));
        if (includeActive) {
            slots.push_back(slotIndex);
        }
        for (int offset = 1; offset <= MaxPreviewNeighbourOffsets; ++offset) {
            slots.push_back(slotIndex - offset);
            slots.push_back(slotIndex + offset);
        }
        RequestPreviewSlots(generation, slots);
    }

    // Warms every row the viewport can show, not only the rows around the Active Result.  Declared
    // per AGENTS 37: purpose (a picture the person can already see must not pay its first daemon
    // round trip at the moment they point at it), key (the row path and its identity stamp -- the
    // same key the preview cache uses), max size (at most MaxPreviewViewportRows rows are looked at
    // and at most MaxPreviewNeighborhood requests are queued, all of them on the lane that cannot
    // delay the active row), eviction (the generation invalidates every queued request the moment the
    // Active Result leaves the window), and invalidation (a row whose surface the cache already holds
    // is never asked for again).  The active row is deliberately absent: its own lane already owns
    // it, and asking twice would decode the same picture on both workers.
    void MainWindow::WarmPreviewViewport()
    {
        if (!implementation) {
            return;
        }
        std::uint64_t generation = 0;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive) {
                return;
            }
            generation = implementation->previewGeneration;
        }
        const auto list = ResultList();
        const int items = static_cast<int>(list.Items().Size());
        if (items <= 0) {
            return;
        }
        std::vector<int> ordered;
        ordered.reserve(MaxPreviewViewportRows);
        const auto append = [&ordered, items](int index)
        {
            if (index < 0 || index >= items
                || ordered.size() >= MaxPreviewViewportRows) {
                return;
            }
            for (const int existing : ordered) {
                if (existing == index) {
                    return;
                }
            }
            ordered.push_back(index);
        };
        // The rows a keystroke reaches next are filled in before the rows a scroll reaches, because
        // the queue is bounded and the cap should be spent on the nearer ones.
        const int active = list.SelectedIndex();
        for (int offset = 1; offset <= MaxPreviewNeighbourOffsets; ++offset) {
            append(active - offset);
            append(active + offset);
        }
        // Then the block actually on screen.  Every row in it used to pay a cold round trip the first
        // time a pointer crossed it, which is precisely the latency a person reads as a slow preview.
        // The rows are one fixed height, so the extent over the item count recovers it from the list
        // itself rather than from a second constant that could drift away from the XAML.
        if (auto const viewer = FindListScrollViewer(list, 0)) {
            const double extent = viewer.ExtentHeight();
            if (extent > 0.0) {
                const double rowHeight = extent / static_cast<double>(items);
                if (rowHeight > 1.0) {
                    const double scrolled = viewer.VerticalOffset();
                    const int first = static_cast<int>(std::floor(scrolled / rowHeight)) - 1;
                    const int last = static_cast<int>(std::ceil(
                        (scrolled + viewer.ViewportHeight()) / rowHeight));
                    for (int index = first; index <= last; ++index) {
                        append(index);
                    }
                }
            }
        }
        if (ordered.empty()) {
            return;
        }
        omni::diag::LatencyLog::Instance().Phase("preview.warmvp",
            std::chrono::steady_clock::duration::zero(),
            static_cast<std::uint64_t>(ordered.size()));
        RequestPreviewSlots(generation, ordered);
    }


    void MainWindow::PreviewWorker(bool speculative)
    {
        // Two lanes on purpose.  A prefetch the person has already moved away from still has to finish
        // its pipe round trip before the queue can advance, and that round trip is not always cheap --
        // a 214 ms spike behind a neighbour row used to hold up the row actually being looked at,
        // which is the one thing a preview column cannot do.  The active row now has its own worker and
        // therefore its own pooled connection, so speculative I/O is allowed to be slow without ever
        // becoming somebody's latency.
        SearchClient client;
        // Recorded, and recorded with its outcome: a warm-up that silently failed is how the
        // first picture ends up paying the eight milliseconds anyway, and the elapsed time on
        // its own cannot tell the two apart.
        {
            // Scoped on purpose: a phase that stays open for the life of the worker thread is a phase
            // that is never written, and the first attempt at this warm-up disappeared from the log
            // exactly that way.
            omni::diag::ScopedPhase warm("preview.warm", 0);
            warm.Detail(static_cast<std::uint64_t>(omni::insights::WarmPreviewDecoder()));
        }
        // Bound to one queue for the life of the thread: a lane that could steal from the other would
        // reproduce the head-of-line block this split exists to remove.  The deque object itself never
        // moves, so taking the reference outside the lock is safe; every access to its contents is
        // under the mutex below.
        std::deque<Implementation::PreviewRequest>& queue = speculative
            ? implementation->previewSpeculative
            : implementation->previewRequests;
        while (true) {
            Implementation::PreviewRequest request;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this, &queue]
                {
                    return implementation->exitRequested || !queue.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                request = std::move(queue.front());
                queue.pop_front();
                // A window the person has already moved off is dropped rather than answered: a
                // picture for a row nobody is looking at is I/O, CPU and cache budget spent on
                // nothing, and dropping it is what keeps a fast arrow through the list cheap.
                if (!implementation->previewActive
                    || request.generation != implementation->previewGeneration) {
                    continue;
                }
            }
            std::wstring preview;
            std::wstring error;
            // Timed around the round trip and nothing else.  The scope used to stay open across the stat
            // and the decode below it, which charged their cost to the daemon and made the pipe look slow
            // on a machine that was really busy in WIC.
            const auto ipcAt = std::chrono::steady_clock::now();
            try {
                preview = client.RequestPhotoPreview(request.path, error);
            }
            catch (...) {
                // The column already renders the evidence text, so a missing bitmap degrades to
                // that text instead of an error dialog.
                preview.clear();
            }
            const auto ipcCost = std::chrono::steady_clock::now() - ipcAt;
            const auto statAt = std::chrono::steady_clock::now();
            const bool exists = !preview.empty()
                && GetFileAttributesW(preview.c_str()) != INVALID_FILE_ATTRIBUTES;
            omni::diag::LatencyLog::Instance().Phase("preview.ipc", ipcCost, exists ? 1u : 0u);
            omni::diag::LatencyLog::Instance().Phase("preview.stat",
                std::chrono::steady_clock::now() - statAt, exists ? 1u : 0u);
            const std::uint64_t generation = request.generation;
            const bool neighbor = request.neighbor;
            std::wstring path = std::move(request.path);
            SearchResult hit = std::move(request.hit);
            if (!exists) {
                // A cache miss is not the same answer as "there is no picture".  queryd opens the
                // preview plane read-only, so anything the ingest plane has not reached yet has no
                // cached frame to hand over, and the column used to go blank in front of a picture
                // that is sitting on disk.  So the display layer decodes the source itself: the
                // same target width, the same WIC downscale grid, the same bounded surface, still
                // on this thread -- and nothing is written back, because populating the on-disk
                // cache stays the ingest plane's authority.  This is presentation, not state.
                //
                // A neighbour pays the same cost when it can.  Its answer is kept by the memory
                // cache and never shown, so decoding here is precisely what makes the next arrow
                // key free for a file the thumbnail plane has not produced yet.
                omni::insights::PreviewSurface fallback;
                bool fallbackDecoded = false;
                std::optional<std::uint64_t> declared = hit.indexedSize;
                if (!declared) {
                    WIN32_FILE_ATTRIBUTE_DATA data{};
                    if (GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &data) != FALSE) {
                        declared = (static_cast<std::uint64_t>(data.nFileSizeHigh) << 32)
                            | data.nFileSizeLow;
                    }
                }
                if (declared && *declared <= MaxPreviewFallbackSourceBytes) {
                    omni::diag::ScopedPhase phase("preview.source");
                    fallbackDecoded = omni::insights::DecodePreviewSurface(path.c_str(),
                        static_cast<std::uint32_t>(PreviewDecodePixelWidth), fallback);
                    phase.Detail(fallbackDecoded ? 1u : 0u);
                    if (!fallbackDecoded) {
                        fallback = omni::insights::PreviewSurface{};
                    }
                }
                // "No picture" is still an answer the UI thread needs: the row may be holding the
                // previous picture while it waits for this worker, and only the answer releases it.
                // A neighbour with nothing to hand over asks for nothing.
                if (!neighbor || fallbackDecoded) {
                    // For a fallback the row's file *is* the image source, which is what
                    // RememberPreview keys by and what the inspector names as imagePath.  A declined
                    // or failed decode hands over an empty source: the same blank as before.
                    PostToUi([this, generation, source = std::move(path), hit = std::move(hit),
                        neighbor, surface = std::move(fallback)]
                    {
                        PresentPreview(generation, source, hit,
                            surface.IsEmpty() ? std::wstring{} : source, surface, neighbor);
                    });
                }
                continue;
            }
            // The decode happens here rather than on the element.  One surface at a time, at the
            // width the cache is keyed by, sized from the codec's own report and capped by
            // MaxPreviewSurfaceBytes; the JPEG decoder answers at 1/2, 1/4 or 1/8 of its grid, so
            // a 24-megapixel photograph costs a fraction of its pixels rather than all of them.
            // What the UI thread is handed is finished pixels whose size it can lay out with in
            // the same frame -- no second present, and no decode inside a keystroke.
            omni::insights::PreviewSurface surface;
            {
                omni::diag::ScopedPhase phase("preview.surface");
                const bool decoded = omni::insights::DecodePreviewSurface(preview.c_str(),
                    static_cast<std::uint32_t>(PreviewDecodePixelWidth), surface);
                phase.Detail(decoded ? 1u : 0u);
                if (!decoded) {
                    surface = omni::insights::PreviewSurface{};
                }
            }
            PostToUi([this, generation, path = std::move(path), hit = std::move(hit),
                source = std::move(preview), neighbor, surface = std::move(surface)]
            {
                PresentPreview(generation, path, hit, source, surface, neighbor);
            });
        }
    }

    // Builds the surface the inspector shows.  WriteableBitmap is the one image source a worker can
    // hand finished pixels to synchronously -- SoftwareBitmapSource only accepts a SoftwareBitmap
    // through an asynchronous action, which is exactly the second present the preview column cannot
    // afford -- and its backbuffer is already premultiplied BGRA, which is what the decoder emits.
    // The cost on the UI thread is one construction and one memcpy of a declared size.
    Microsoft::UI::Xaml::Media::ImageSource MainWindow::PaintPreviewSurface(
        omni::insights::PreviewSurface const& surface)
    {
        if (!implementation || surface.IsEmpty()
            || surface.width > omni::insights::MaxPreviewSurfaceEdge
            || surface.height > omni::insights::MaxPreviewSurfaceEdge) {
            return nullptr;
        }
        try {
            Media::Imaging::WriteableBitmap bitmap{ static_cast<std::int32_t>(surface.width),
                static_cast<std::int32_t>(surface.height) };
            const auto buffer = bitmap.PixelBuffer();
            const winrt::Windows::Foundation::IInspectable holder{ buffer };
            winrt::com_ptr<::Windows::Storage::Streams::IBufferByteAccess> accessor;
            winrt::check_hresult(holder.as(
                __uuidof(::Windows::Storage::Streams::IBufferByteAccess), accessor.put_void()));
            std::uint8_t* destination = nullptr;
            winrt::check_hresult(accessor->Buffer(&destination));
            if (!omni::insights::CopyPreviewSurfaceTo(surface, destination, buffer.Capacity())) {
                return nullptr;
            }
            bitmap.Invalidate();
            return bitmap;
        }
        catch (...) {
            // A surface the image pipeline refuses is not a reason to show nothing: the column
            // keeps the evidence text the daemon already returned.
            return nullptr;
        }
    }

    // The answer to one preview request, on the UI thread, with pixels already decoded.  Both kinds
    // of answer land here: a neighbour the person never reached pays for the next arrow key and
    // nothing else, while the row on screen gets painted.  A neighbour whose pixels arrived after
    // the person moved onto it is promoted by the identity check below rather than decoded twice.
    void MainWindow::PresentPreview(std::uint64_t generation, std::wstring const& path,
        SearchResult const& hit, std::wstring const& source,
        omni::insights::PreviewSurface const& surface, bool neighbor)
    {
        if (!implementation) {
            return;
        }
        Media::ImageSource painted{ nullptr };
        if (!surface.IsEmpty()) {
            omni::diag::ScopedPhase paint("preview.paint");
            painted = PaintPreviewSurface(surface);
            paint.Detail(surface.width);
        }
        SearchResult keyed;
        bool hasKey = false;
        bool repaint = false;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested) {
                return;
            }
            const bool current = implementation->previewActive
                && generation == implementation->previewGeneration;
            if (painted != nullptr) {
                // Pixels for this path are worth keeping whichever row asked for them and whether
                // the person is still looking at it: the cache is keyed by (path, identity stamp,
                // decode width) and none of those move with the generation.  That is what lets a
                // decode the current row no longer wants still pay for the next arrow key.  The row
                // the column describes right now wins on identity, because its hit carries the
                // freshest size and mtime and the key has to name the file the pixels came from.
                if (current && implementation->previewPath == path) {
                    keyed = implementation->previewHit;
                    hasKey = true;
                }
                else if (!hit.path.empty() && hit.path == path) {
                    keyed = hit;
                    hasKey = true;
                }
            }
            if (!current) {
                return;
            }
            // The request has been answered either way, so the row no longer owes anything to the
            // worker and stops holding the previous picture on its behalf.
            implementation->previewImagePending = false;
            if (painted != nullptr && implementation->previewPath == path) {
                // Only the row the column actually describes may replace what the column shows.  A
                // neighbour that raced ahead of an arrow key is worth its pixels, which the cache below
                // keeps, but its QuickLook text belongs to a different file and putting it here used to
                // make the inspector describe a row the person is not looking at.
                implementation->previewContent = omni::insights::BuildQuickLook(
                    implementation->previewHit, source, true);
            }
            repaint = !neighbor;
        }
        if (hasKey) {
            RememberPreview(keyed, source, painted,
                omni::insights::PreviewDecodedBytes(surface.width, surface.height));
        }
        if (repaint) {
            ApplyPreview(generation);
        }
    }

    // The identity a cached surface is keyed by.  The presentation cache is asked first because it is
    // both the fresher of the two and free, and the batch fields are the fallback; neither present
    // means nothing on hand proves that a surface still describes the file, so this answers 0 and
    // every cache path declines.  It deliberately never stats: this runs on the UI thread, in the
    // same frame the row was selected, and a synchronous stat on a spinning disk or a NAS share is
    // exactly the stall the whole preview path exists to avoid.
    std::uint64_t MainWindow::PreviewStampFor(SearchResult const& hit)
    {
        std::optional<std::uint64_t> size;
        std::optional<std::uint64_t> modified;
        omni::insights::FileMeta meta;
        if (implementation->metaCache.Get(hit.path, meta)) {
            size = meta.sizeBytes;
            modified = meta.modifiedMs;
        }
        if (!size.has_value()) {
            size = hit.indexedSize;
        }
        if (!modified.has_value()) {
            modified = hit.indexedMtimeMs;
        }
        return PreviewMetaStamp(size, modified);
    }

    // Replays the surface the cache holds for the armed preview.  Called before the settle pause is
    // armed, which is the entire point: a preview the person came back to should already be there in
    // the frame the row was selected in, not 100 ms and one pipe round trip later.
    bool MainWindow::ReuseCachedPreview(std::uint64_t generation)
    {
        // detail 1 means the column painted from the cache and the person waited for nothing; 0
        // means this row still costs a daemon round trip and a decode.
        omni::diag::ScopedPhase replay("preview.replay");
        if (!implementation) {
            return false;
        }
        SearchResult hit;
        std::wstring path;
        {
            std::lock_guard lock{ implementation->mutex };
            if (!implementation->previewActive || generation != implementation->previewGeneration) {
                return false;
            }
            hit = implementation->previewHit;
            path = implementation->previewPath;
        }
        if (path.empty()) {
            return false;
        }
        const std::uint64_t stamp = PreviewStampFor(hit);
        if (stamp == 0) {
            return false;
        }
        auto* const entry = implementation->previewCache.Find(PreviewCacheKeyFor(path, stamp));
        if (entry == nullptr || entry->value.bitmap == nullptr || entry->value.source.empty()) {
            return false;
        }
        const std::wstring source = entry->value.source;
        {
            std::lock_guard lock{ implementation->mutex };
            // The lookup above ran without the lock, so confirm the row is still the one the
            // preview describes before letting its picture describe the column.
            if (!implementation->previewActive || generation != implementation->previewGeneration
                || implementation->previewPath != path) {
                return false;
            }
            implementation->previewContent = omni::insights::BuildQuickLook(hit, source, true);
        }
        replay.Detail(1);
        return true;
    }

    Microsoft::UI::Xaml::Media::ImageSource MainWindow::CachedPreviewBitmap(
        SearchResult const& hit, std::wstring const& source)
    {
        if (!implementation || source.empty()) {
            return nullptr;
        }
        const std::uint64_t stamp = PreviewStampFor(hit);
        if (stamp == 0) {
            return nullptr;
        }
        auto* const entry = implementation->previewCache.Find(PreviewCacheKeyFor(hit.path, stamp));
        if (entry == nullptr || entry->value.source != source) {
            return nullptr;
        }
        return entry->value.bitmap;
    }

    // Records the surface the inspector just adopted, against the budget the ledger declares.  A
    // surface built by the worker arrives with its size already known, so it is charged for what it
    // actually is; 0 means the caller could not say and the declared reservation stands until the
    // next Reconcile, which reads the size off the bitmap itself.
    void MainWindow::RememberPreview(SearchResult const& hit, std::wstring const& source,
        Media::ImageSource const& bitmap, std::size_t bytes)
    {
        // detail 0 = nothing proved the identity so nothing was recorded, 1 = a new entry, 2 = the
        // entry that identity already had.  The cost beside it is Reconcile, the only loop here.
        omni::diag::ScopedPhase record("preview.record");
        if (!implementation || bitmap == nullptr || source.empty()) {
            return;
        }
        const std::uint64_t stamp = PreviewStampFor(hit);
        if (stamp == 0) {
            return;
        }
        // The key names the SOURCE file, not the preview file: the daemon reuses one output path per
        // source and rewrites it in place, so a key built from the preview file either never matches
        // the lookup above or matches a surface that no longer describes the picture.
        const omni::insights::PreviewCacheKey key = PreviewCacheKeyFor(hit.path, stamp);
        // What is evicted is dropped, not parked: a released surface costs its owner nothing beyond
        // the pixels, and the ledger already stopped counting them.
        Implementation::PreviewCacheEntries evicted;
        implementation->previewCache.Reconcile(
            [](Implementation::PreviewCacheMap::Entry const& entry)
            {
                return PreviewSurfaceBytes(entry.value.bitmap);
            }, evicted);
        if (auto* const entry = implementation->previewCache.Find(key)) {
            if (entry->value.source == source) {
                entry->value.bitmap = bitmap;
                record.Detail(2);
                return;
            }
            // The key folds NTFS case and the extended-length prefix away, so two spellings of one
            // path land on one key.  The record keeps the spelling that is on screen now, which is
            // what the next reopen will be handed back.
            implementation->previewCache.Erase(key);
        }
        Implementation::PreviewValue value;
        value.bitmap = bitmap;
        value.source = source;
        implementation->previewCache.Insert(key,
            bytes == 0 ? omni::insights::PreviewCacheReservationBytes : bytes,
            std::move(value), evicted);
        record.Detail(1);
    }

    // Which list position a pointer event came from, or -1 when it did not come from a row at all.
    // Found by instance rather than by container index because the answer is fed to rowSlots, which
    // is indexed the same way as the list and is the only place that knows whether a position is a
    // parent, a copy, or the count line.
    int MainWindow::SlotIndexFromSource(winrt::Windows::Foundation::IInspectable const& source)
    {
        if (!implementation) {
            return -1;
        }
        FrameworkElement element = source.try_as<FrameworkElement>();
        while (element) {
            const ListViewItem container = element.try_as<ListViewItem>();
            if (container != nullptr) {
                const auto item = ResultList().ItemFromContainer(container)
                    .try_as<winrt::OmniRepere::ResultItem>();
                if (item == nullptr) {
                    return -1;
                }
                for (std::size_t index = 0; index < implementation->rows.size(); ++index) {
                    if (implementation->rows[index] == item) {
                        return static_cast<int>(index);
                    }
                }
                return -1;
            }
            const auto parent = Media::VisualTreeHelper::GetParent(element);
            element = parent.try_as<FrameworkElement>();
        }
        return -1;
    }

    std::int64_t MainWindow::RowIdFromSource(winrt::Windows::Foundation::IInspectable const& source)
    {
        const int slot = SlotIndexFromSource(source);
        if (!implementation || slot < 0
            || static_cast<std::size_t>(slot) >= implementation->rows.size()) {
            return 0;
        }
        // A copy row carries its parent's identity, which is exactly what the expand hover needs:
        // the group is the thing the pointer is near, not the second location of one file.
        return implementation->rows[static_cast<std::size_t>(slot)].ObjectId();
    }

    void MainWindow::BeginDuplicateHover(std::int64_t objectId)
    {
        if (!implementation || objectId == 0 || implementation->hoverDelayMs == 0) {
            return;
        }
        if (objectId == implementation->hoverObjectId) {
            return;
        }
        if (objectId == implementation->hoverCandidateId && implementation->hoverTimer
            && implementation->hoverTimer.IsRunning()) {
            return;
        }
        // 13.2: a stationary pointer for the configured delay expands the group.
        implementation->hoverCandidateId = objectId;
        implementation->hoverGeneration = implementation->searchGeneration;
        if (implementation->hoverTimer) {
            implementation->hoverTimer.Stop();
            implementation->hoverTimer.Start();
        }
    }

    void MainWindow::CompleteDuplicateHover()
    {
        if (!implementation) {
            return;
        }
        const std::int64_t candidate = implementation->hoverCandidateId;
        implementation->hoverCandidateId = 0;
        if (candidate == 0 || candidate == implementation->hoverObjectId) {
            return;
        }
        if (!implementation->windowFocused || implementation->listScrolling
            || implementation->pointerButtonDown) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->hoverGeneration != implementation->searchGeneration) {
                return;
            }
        }
        const auto item = FindRenderedItem(candidate);
        if (item == nullptr || item.DuplicateVisibility() == Visibility::Collapsed) {
            return;
        }
        // The delay is only honoured while the pointer is still on the row that armed it.  Compared
        // by row identity rather than by list position because a group that opened above this row in
        // the meantime has moved every row below it, and the pointer never moved.
        if (item != SelectedItem()) {
            return;
        }
        SetRowExpanded(item, true, false);
    }

    void MainWindow::AbortDuplicateHover()
    {
        if (!implementation) {
            return;
        }
        implementation->hoverCandidateId = 0;
        if (implementation->hoverTimer) {
            implementation->hoverTimer.Stop();
        }
    }

    void MainWindow::ScheduleHoverCollapse()
    {
        if (!implementation) {
            return;
        }
        if (implementation->pinnedObjectId == 0 && implementation->hoverObjectId == 0) {
            return;
        }
        AbortDuplicateHover();
        if (implementation->collapseTimer) {
            implementation->collapseTimer.Stop();
            implementation->collapseTimer.Start();
        }
    }

    void MainWindow::ExpireHoverCollapse()
    {
        if (!implementation) {
            return;
        }
        if (implementation->pointerButtonDown || implementation->pinnedObjectId != 0
            || implementation->hoverObjectId == 0) {
            return;
        }
        implementation->hoverObjectId = 0;
        implementation->hoverCandidateId = 0;
        ApplyExpansionState();
        SyncRowSlots();
        UpdateResultGeometry(true);
    }

    void MainWindow::SetListScrolling(bool scrolling)
    {
        if (!implementation) {
            return;
        }
        implementation->listScrolling = scrolling;
        if (!scrolling) {
            // The wheel stopped, so whatever is on screen now is what the person chose to look at.
            // Same bounded speculative lane, so scrolling through a photo answer costs no foreground
            // time and still cannot delay the row under the pointer.
            WarmPreviewViewport();
            return;
        }
        AbortDuplicateHover();
        if (implementation->scrollSettleTimer) {
            implementation->scrollSettleTimer.Stop();
            implementation->scrollSettleTimer.Start();
        }
    }

    void MainWindow::SetWindowFocused(bool focused)
    {
        if (!implementation) {
            return;
        }
        implementation->windowFocused = focused;
        if (!focused) {
            AbortDuplicateHover();
        }
    }

    // 9.2: only a new query generation releases the visible-order freeze, so the inputs
    // the freeze depends on restart here. Callers must hold implementation->mutex.
    void MainWindow::ResetVisibleOrderLocked()
    {
        if (!implementation) {
            return;
        }
        implementation->visibleOrder.clear();
        implementation->visibleOrderGeneration = implementation->searchGeneration;
        implementation->firstBatchAt = {};
        implementation->resultsInteracted = false;
    }

    // Which file a list position shows, or nothing when the row names no file.  Everything that
    // answers that question -- the inspector, Quick Look, Enter, the shell menu -- goes through
    // here, so all of them stay aimed at the row on screen once an open group puts rows on the card
    // that the daemon never answered with.  Reads only the tables the UI thread rebuilds together,
    // so it takes no lock of its own and is safe from inside a section that holds the mutex.
    std::optional<SearchResult> MainWindow::SlotHit(int slot)
    {
        if (!implementation || slot < 0
            || static_cast<std::size_t>(slot) >= implementation->rowSlots.size()) {
            return std::nullopt;
        }
        const RowSlot& entry = implementation->rowSlots[static_cast<std::size_t>(slot)];
        if (entry.listed >= 0
            && static_cast<std::size_t>(entry.listed) < implementation->listedHits.size()) {
            return implementation->listedHits[static_cast<std::size_t>(entry.listed)];
        }
        if (entry.copy >= 0
            && static_cast<std::size_t>(entry.copy) < implementation->copyHits.size()) {
            return implementation->copyHits[static_cast<std::size_t>(entry.copy)];
        }
        return std::nullopt;
    }

    // Turn the parents plus whatever the open groups produced into the rows the list holds, moving
    // only the stretch of rows that actually changed, and answer with the position the Active Result
    // came back to (-1 for none, which also tells the caller there is nothing to scroll to).
    int MainWindow::SyncRowSlots()
    {
        if (!implementation) {
            return -1;
        }
        // One of the two places the result list changes hands.  The row warm-up watches this so that
        // an answer that landed between two of its slices is recognised as somebody else's rows.
        ++implementation->listMutations;
        // The row pass in four named parts.  Its total was on the record and its inside was not, so
        // every number this function spends now says which of the four scans spent it: building the
        // next tables, decorating the duplicate tree, diffing against the live list, and restoring
        // the Active Result.  A lap costs one steady_clock read and one conditional log line.
        LapTimer laps;
        const auto items = ResultList().Items();
        const int previousSelection = ResultList().SelectedIndex();
        winrt::OmniRepere::ResultItem previousItem{ nullptr };
        if (previousSelection >= 0 && static_cast<std::size_t>(previousSelection) < items.Size()) {
            previousItem = items.GetAt(static_cast<std::uint32_t>(previousSelection))
                .try_as<winrt::OmniRepere::ResultItem>();
        }
        const int rowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;

        std::vector<winrt::OmniRepere::ResultItem> nextRows;
        std::vector<RowSlot> nextSlots;
        nextRows.reserve(implementation->rendered.size() + 10u);
        nextSlots.reserve(implementation->rendered.size() + 10u);
        for (std::size_t index = 0; index < implementation->rendered.size(); ++index) {
            nextRows.push_back(implementation->rendered[index]);
            nextSlots.push_back(RowSlot{ static_cast<int>(index), -1 });
            const std::int64_t objectId = implementation->rendered[index].ObjectId();
            if (objectId == 0) {
                continue;
            }
            const auto group = implementation->copyGroups.find(objectId);
            if (group == implementation->copyGroups.end()) {
                continue;
            }
            for (std::size_t copy = 0; copy < group->second.items.size(); ++copy) {
                nextRows.push_back(group->second.items[copy]);
                nextSlots.push_back(RowSlot{ -1, static_cast<int>(group->second.firstHit + copy) });
            }
            if (group->second.overflow != nullptr) {
                nextRows.push_back(group->second.overflow);
                nextSlots.push_back(RowSlot{ -1, -1 });
            }
        }
        laps.Lap("rows.build", nextRows.size());

        // 05_exact_duplicates_expanded.png draws one stem running through the copies with one tick
        // leaving it at the centre of each copy: the stem begins at the bottom edge of the parent,
        // which is the top edge of the first copy, and stops at the centre of the last one.  Both
        // are per-row because the list virtualizes and recycles, so the extent of the stem is a
        // margin recomputed here rather than geometry the template could know.  Consecutive copies
        // each run edge to edge of their own box, so the dashes meet without a seam and read as one
        // line; the extent never leaves the box, because a stem that overhangs paints over the row
        // above -- 05 keeps the line clear of the parent -- and it also grows the row's automation
        // bounding box, after which the list can no longer say where its rows are.
        for (std::size_t slot = 0; slot < nextRows.size(); ++slot) {
            const Visibility divider = slot == 0 ? Visibility::Collapsed : Visibility::Visible;
            if (nextRows[slot].RowDividerVisibility() != divider) {
                nextRows[slot].RowDividerVisibility(divider);
            }
            // Only a copy hangs off the stem.  The count line names no file and hangs off nothing,
            // and a parent never draws its own connector.
            const bool child = nextSlots[slot].listed < 0 && nextSlots[slot].copy >= 0;
            if (!child) {
                if (nextRows[slot].TreeConnectorVisibility() != Visibility::Collapsed) {
                    nextRows[slot].TreeConnectorVisibility(Visibility::Collapsed);
                }
                continue;
            }
            const bool nextIsChild = slot + 1 < nextSlots.size()
                && nextSlots[slot + 1].listed < 0 && nextSlots[slot + 1].copy >= 0;
            const double bottom = launcher::TreeStemBottomDp(rowHeightDp, nextIsChild);
            if (nextRows[slot].TreeConnectorVisibility() != Visibility::Visible) {
                nextRows[slot].TreeConnectorVisibility(Visibility::Visible);
            }
            // Writing the margin unconditionally raises a property-changed on every reused copy row
            // on every render, and the binding re-reads the template for it.  The stem rarely moves
            // between two batches, so the write is now the exception rather than the rule.
            const Thickness stem = ThicknessHelper::FromLengths(
                launcher::kDuplicateTreeStemXDp, 0.0, 0.0, bottom);
            const Thickness held = nextRows[slot].TreeStemMargin();
            if (held.Left != stem.Left || held.Top != stem.Top || held.Right != stem.Right
                || held.Bottom != stem.Bottom) {
                nextRows[slot].TreeStemMargin(stem);
            }
        }
        laps.Lap("rows.decor", nextRows.size());

        // Diff the instances, then move only what differs: both scans walk the stretch that is the
        // same object in both tables and stop at the first row that is not, so prefix and suffix
        // bound the rows left alone and everything between them is what gets replaced.  Getting
        // this backwards -- advancing while the rows differ -- silently degrades every pass into a
        // rebuild of the whole list, which recycles every container and re-runs the item theme
        // animations the same-instance reuse exists to avoid.  The new tables are installed before
        // the first mutation because InsertAt/RemoveAt raise SelectionChanged on the way, and that
        // handler answers "which file is this row?" from rows/rowSlots -- which therefore have to
        // describe the list the handler is being asked about, not the one it is leaving.
        std::size_t prefix = 0;
        const std::size_t shared = std::min<std::size_t>(items.Size(), nextRows.size());
        while (prefix < shared
            && items.GetAt(static_cast<std::uint32_t>(prefix)) == nextRows[prefix]) {
            ++prefix;
        }
        std::size_t suffix = 0;
        while (suffix < shared - prefix
            && items.GetAt(static_cast<std::uint32_t>(items.Size() - 1u - suffix))
                == nextRows[nextRows.size() - 1u - suffix]) {
            ++suffix;
        }
        laps.Lap("rows.diff", prefix + suffix);
        const std::size_t removeCount = items.Size() - prefix - suffix;
        const std::size_t insertEnd = nextRows.size() - suffix;
        std::swap(implementation->rows, nextRows);
        std::swap(implementation->rowSlots, nextSlots);
        // Removing at the same index repeatedly is what drops the stretch: each removal pulls the
        // tail one place up, so the row after the stretch arrives exactly where the next one goes.
        const auto mutatedAt = std::chrono::steady_clock::now();
        for (std::size_t removed = 0; removed < removeCount; ++removed) {
            items.RemoveAt(static_cast<std::uint32_t>(prefix));
        }
        for (std::size_t index = prefix; index < insertEnd; ++index) {
            items.InsertAt(static_cast<std::uint32_t>(index), implementation->rows[index]);
        }
        omni::diag::LatencyLog::Instance().Phase("rows.mutate",
            std::chrono::steady_clock::now() - mutatedAt,
            static_cast<std::uint64_t>(removeCount + (insertEnd > prefix ? insertEnd - prefix : 0)));

        // A reused row item is the ordinary case in a streamed batch: the container never changes
        // hands, so no event fires, and only a pass over the realized rows can notice that the
        // file behind a row has become a different file.
        implementation->rowNamesDirty = true;

        // The Active Result survives by identity, which is the only thing that outlives a batch that
        // inserted copies above it or a group that closed underneath it.
        int restored = -1;
        if (previousItem != nullptr) {
            for (std::size_t index = 0; index < implementation->rows.size(); ++index) {
                if (implementation->rows[index] == previousItem) {
                    restored = static_cast<int>(index);
                    break;
                }
            }
        }
        if (restored >= 0) {
            ResultList().SelectedIndex(restored);
        }
        else if (!implementation->rows.empty() && ResultList().SelectedIndex() < 0) {
            ResultList().SelectedIndex(0);
            restored = 0;
        }
        laps.Lap("rows.keep", static_cast<std::uint64_t>(restored + 1));
        return restored;
    }

    void MainWindow::ResetRendered()
    {
        if (!implementation) {
            return;
        }
        // See SyncRowSlots: emptying the list is a change of hands like any other.
        ++implementation->listMutations;
        ResultList().Items().Clear();
        ResultList().SelectedIndex(-1);
        implementation->rendered.clear();
        implementation->listedHits.clear();
        implementation->rows.clear();
        implementation->rowSlots.clear();
        implementation->copyHits.clear();
        implementation->copyGroups.clear();
        implementation->hoverObjectId = 0;
        implementation->pinnedObjectId = 0;
        implementation->hoverCandidateId = 0;
        implementation->pendingChevronId = 0;
        AbortDuplicateHover();
    }

    // Moves the cost of the first answer out of the first answer.
    //
    // The recorder put the first populated render of a session at 10-17 ms inside the list's layout
    // where every later render of the same fifty rows costs 3 ms.  What the first one pays for is
    // the row template, and the template is the same whatever the rows say, so a bounded number of
    // empty rows realises it just as well as fifty real ones do.  Two guards keep the warm-up
    // honest: it runs while the window is hidden, and it runs only while nothing else owns the list.
    //
    // It runs in slices because a guard can only be checked between slices.  Twelve containers and
    // the layout that realises them measured 58 ms on the UI thread, and a hotkey that arrives at
    // millisecond five waits for all of it; four rows a tick puts one slice of UI thread between the
    // key and the card, and the ticks in between are ordinary dispatcher turns in which that key is
    // taken and that card is drawn.
    void MainWindow::WarmResultRows()
    {
        if (!implementation) {
            return;
        }
        if (implementation->rowsWarmed) {
            if (implementation->warmTimer) {
                implementation->warmTimer.Stop();
            }
            return;
        }
        // Every tick counts as an attempt whether it advanced the warm-up or not, so one budget
        // bounds two different waits: a launcher that stays open far longer than it is ever shut,
        // and a slice that throws before it can report itself.
        ++implementation->warmAttempts;
        // Two facts have to hold and both are about not disturbing somebody: the window has to be
        // out of the way, and the list has to be the warm-up's.  The results host deliberately is not
        // one of them -- it stays open after the first card, so conditioning on it made every attempt
        // after the first show give up, which is the bug the recorder showed as a warm-up that never
        // appears in the log.  Its visibility is saved and handed back, so opening it here is a
        // statement about layout and not about the launcher.
        const bool mine = implementation->warmGeometryLive
            ? implementation->listMutations == implementation->warmListEpoch
            : ResultList().Items().Size() == 0;
        const bool blocked = implementation->windowHandle == nullptr
            || IsWindowVisible(implementation->windowHandle)
            || !mine;
        if (blocked) {
            // Checked on every tick and not only at the start, because the whole reason to slice is
            // that the card can arrive in the middle.  Whatever was borrowed goes back before the
            // wait begins.
            ReleaseWarmRowsGeometry();
            if (implementation->warmTimer) {
                // A blocked tick puts the patient interval back.  Slices re-arm at a frame, and a
                // warm-up that kept that period while watching an open card would spend its entire
                // budget before the launcher was shut again.  The first wait stays the long one,
                // from the delay the timer was created with, so start-up is never competed with.
                implementation->warmTimer.Interval(std::chrono::milliseconds{ WarmRetryDelayMs });
                if (implementation->warmAttempts >= MaxWarmRowAttempts) {
                    implementation->rowsWarmed = true;
                    implementation->warmTimer.Stop();
                }
            }
            return;
        }
        const std::int32_t sliceEnd = std::min(
            WarmRowCount, implementation->warmRowsDone + WarmRowSlice);
        const int rowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        try {
            const auto list = ResultList();
            const auto surface = LauncherSurface();
            const auto items = list.Items();
            if (!implementation->warmGeometryLive) {
                // Saved on the first slice, from a launcher the warm-up has not spoken for yet.  It
                // lives in the window rather than on a stack frame because two slices are two
                // dispatcher callbacks, which is the only reason the fields exist.
                implementation->warmHostVisibility = ResultsHost().Visibility();
                implementation->warmListVisibility = list.Visibility();
                implementation->warmListMaxHeight = list.MaxHeight();
                implementation->warmListEpoch = implementation->listMutations;
                implementation->warmGeometryLive = true;
                ResultsHost().Visibility(Visibility::Visible);
                list.Visibility(Visibility::Visible);
            }
            // Re-stated on every slice.  The list is not merely short while the card is shut: the
            // geometry pass collapses it outright and sets its maximum to zero for an empty answer,
            // and a collapsed element is never measured -- which is why the first attempts reported
            // twelve items, a surface of the right height, and a list of zero.  The window itself is
            // left alone and the preview column is told not to answer for its own size, because the
            // card is not really open and none of this may ask the window to grow.
            surface.Height(static_cast<double>(WarmSurfaceChromeDp + WarmRowCount * rowHeightDp));
            list.MaxHeight(static_cast<double>(sliceEnd * rowHeightDp));
            list.Height(static_cast<double>(sliceEnd * rowHeightDp));
            const RestoreFlag measuring{ implementation->measuringPreviewBody };
            implementation->measuringPreviewBody = true;
            omni::diag::ScopedPhase warm("rows.warm", 0);
            for (std::int32_t index = implementation->warmRowsDone; index < sliceEnd; ++index) {
                try {
                    items.Append(make<implementation::ResultItem>());
                }
                catch (...) {
                    break;
                }
            }
            // Read back rather than trusting sliceEnd.  The count is what the launcher later trusts
            // about how many rows are its own, so an Append that gave up part-way has to show in it.
            implementation->warmRowsDone = static_cast<std::int32_t>(items.Size());
            list.UpdateLayout();
            // The number this reports is how many row containers the layout actually made.  It is the
            // whole point of the phase: a warm-up that realised zero rows warmed nothing, and without
            // the count that failure is indistinguishable from a warm-up that worked.
            warm.Detail(CountRowContainers(list, 0));
            // Three heights and two counts, at zero cost.  Which of them is zero is the diagnosis:
            // a root that kept the height of the last card was never re-measured, which means a
            // hidden window does not lay out and no amount of handing it geometry will help; a root
            // that did re-measure but a surface that did not take the height is a layout question
            // about how the island arranges its root element.
            auto& log = omni::diag::LatencyLog::Instance();
            const auto dp = [](double const value) {
                return static_cast<std::uint64_t>(std::max(0.0, value));
            };
            log.Phase("rows.warm.root", std::chrono::microseconds{ 0 }, dp(RootGrid().ActualHeight()));
            log.Phase("rows.warm.surf", std::chrono::microseconds{ 0 }, dp(surface.ActualHeight()));
            log.Phase("rows.warm.list", std::chrono::microseconds{ 0 }, dp(list.ActualHeight()));
            log.Phase("rows.warm.items", std::chrono::microseconds{ 0 }, items.Size());
            log.Phase("rows.warm.load", std::chrono::microseconds{ 0 }, list.IsLoaded() ? 1ULL : 0ULL);
        }
        catch (...) {
            // A warm-up that failed is a warm-up that did not happen.  The path it exercises is the
            // one the first real answer uses, and that one reports its own failures; the attempt
            // budget is what keeps a slice that fails every time from becoming a permanent timer.
        }
        if (implementation->warmRowsDone >= WarmRowCount) {
            FinishWarmRows();
            return;
        }
        if (implementation->warmTimer) {
            implementation->warmTimer.Interval(std::chrono::milliseconds{ WarmSliceDelayMs });
        }
    }

    // Hands back what the warm-up borrowed.
    //
    // The three heights go back always: nothing else in the launcher writes them, and leaving them
    // borrowed would keep an empty list measurable for the rest of the session.  The rows, the host
    // and the list's own visibility and maximum go back only while the list is still the warm-up's,
    // which the mutation counter decides -- an answer that landed between two slices owns all of
    // those now, and clearing any of them to tidy up after a warm-up would throw away rows the
    // person is reading.
    void MainWindow::ReleaseWarmRowsGeometry()
    {
        if (!implementation || !implementation->warmGeometryLive) {
            return;
        }
        implementation->warmGeometryLive = false;
        // Read the borrowed state into locals and drop the live flag before anything that can throw,
        // so a property that refuses its value cannot leave the warm-up believing it still holds the
        // launcher.
        const auto borrowed = static_cast<std::uint32_t>(
            std::max<std::int32_t>(0, implementation->warmRowsDone));
        const bool ours = implementation->warmListEpoch == implementation->listMutations;
        const auto hostVisibility = implementation->warmHostVisibility;
        const auto listVisibility = implementation->warmListVisibility;
        const auto listMaxHeight = implementation->warmListMaxHeight;
        implementation->warmRowsDone = 0;
        implementation->warmHostVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        implementation->warmListVisibility = Microsoft::UI::Xaml::Visibility::Collapsed;
        implementation->warmListMaxHeight = std::numeric_limits<double>::quiet_NaN();
        try {
            const auto list = ResultList();
            if (ours) {
                if (list.Items().Size() == borrowed) {
                    list.Items().Clear();
                }
                list.SelectedIndex(-1);
                list.MaxHeight(listMaxHeight);
                list.Visibility(listVisibility);
                ResultsHost().Visibility(hostVisibility);
            }
            list.Height(std::numeric_limits<double>::quiet_NaN());
            LauncherSurface().Height(std::numeric_limits<double>::quiet_NaN());
        }
        catch (...) {
            // The borrowed values left the fields either way and the next render commits the shape it
            // wants.  A warm-up that could not put its own change back left the launcher where the
            // answer already had it.
        }
    }

    // The template has been paid for.  The warm-up does not run again this session, and the launcher
    // gets its card back at once.
    void MainWindow::FinishWarmRows()
    {
        if (!implementation) {
            return;
        }
        implementation->rowsWarmed = true;
        if (implementation->warmTimer) {
            implementation->warmTimer.Stop();
        }
        ReleaseWarmRowsGeometry();
    }

    // The tallest card the surface may commit to right now.  Guide 2.6 makes the ceiling a property
    // of the browsing mode and guide 3.1 makes it a property of the space under the anchor, so
    // neither half can be a constant any more; the arithmetic itself stays in the pure table so
    // LogicProbe drives it without a window, and this only resolves scale and monitor.
    int MainWindow::MaxSurfaceHeightDp()
    {
        if (!implementation) {
            return LauncherIdleHeightDp;
        }
        const int rowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        int workHeightDp = 0;
        int anchorOffsetDp = 0;
        int dpi = 96;
        if (implementation->windowHandle != nullptr) {
            const UINT windowDpi = GetDpiForWindow(implementation->windowHandle);
            if (windowDpi != 0) {
                dpi = static_cast<int>(windowDpi);
            }
            MONITORINFO monitorInfo{};
            monitorInfo.cbSize = sizeof(monitorInfo);
            if (GetMonitorInfoW(MonitorFromWindow(implementation->windowHandle,
                    MONITOR_DEFAULTTONEAREST), &monitorInfo) != FALSE) {
                RECT const& work = monitorInfo.rcWork;
                // rcWork and the stored anchor are both physical pixels, so they become dp with the
                // same MulDiv and never mix units.  An unplaced surface (anchorTop 0) has no offset
                // to charge the work area with.
                workHeightDp = MulDiv(work.bottom - work.top, 96, dpi);
                const int offset = implementation->anchorTop > work.top
                    ? implementation->anchorTop - work.top
                    : 0;
                anchorOffsetDp = MulDiv(offset, 96, dpi);
            }
        }
        // Two demands on the same card: the rows the design table allows, and -- with the preview
        // open -- the inspector column's own need to show what it holds.  The taller of the two
        // sets the design ceiling and the work area keeps the last word, so a demand that does not
        // fit degrades into a preview that scrolls rather than a card hanging off the screen.
        int designHeightDp = launcher::SurfaceHeightCeilingDp(implementation->expandedBrowse, rowHeightDp);
        designHeightDp = std::max(designHeightDp,
            launcher::PreviewSurfaceCeilingDp(implementation->previewBodyDp));
        const int boxCeilingDp = launcher::ClampHeightToWorkAreaDp(designHeightDp, workHeightDp, anchorOffsetDp);
        // LauncherClientPixelSize adds the slit back when it turns a committed content height into a
        // window height, so the ceiling every caller here compares against is the box minus that
        // slit -- counted once, in this one place, which is also what makes the compact ceiling
        // (526 dp of content in a 532 dp box) agree with the rectangle it produces.
        return std::max(LauncherIdleHeightDp, boxCeilingDp - LauncherCardInsetYDp);
    }

    // The part of the inspector column that is not the preview box: its padding, the rows above and
    // below the box, and the gap on either side of it.  It has to be added up from the siblings
    // rather than subtracted from the panel, because the panel is however tall the card happens to
    // be while the box is clamped inside its band -- taking the difference of those two reads the
    // clamp and the card's slack as chrome, which makes the card grow in several visible steps
    // instead of one.
    int MainWindow::PreviewPanelChromeDp()
    {
        const auto panel = DetailsPanel();
        if (!panel) {
            return 0;
        }
        const auto inner = panel.Child().try_as<Grid>();
        if (!inner) {
            return 0;
        }
        const auto padding = panel.Padding();
        double chrome = padding.Top + padding.Bottom;
        const int rows = static_cast<int>(inner.RowDefinitions().Size());
        chrome += inner.RowSpacing() * (rows > 1 ? rows - 1 : 0);
        // Without the box there is no sibling to leave out, so the sum would silently become the
        // whole panel -- a chrome that grows with the card is precisely the feedback this function
        // exists to avoid.  An unconnected box therefore means "no measurement", not a wrong one.
        const auto box = PreviewBox();
        if (!box) {
            return 0;
        }
        const auto children = inner.Children();
        for (std::uint32_t index = 0; index < children.Size(); ++index) {
            const auto child = children.GetAt(index);
            // The one sibling with slack is the box itself; everything else sizes to its content,
            // which is what makes a collapsed row contribute nothing here without special casing.
            if (child == box) {
                continue;
            }
            if (const auto element = child.try_as<FrameworkElement>()) {
                chrome += element.ActualHeight();
            }
        }
        return chrome > 0.0 ? static_cast<int>(chrome + 0.5) : 0;
    }

    // Guide 6.1 with the preview open: the card commits to whatever the inspector column needs, even
    // when the rows need less, and the list is what leaves the space.  That is the trade -- showing
    // the preview whole outranks packing the list -- and the column's demand already goes through
    // MaxSurfaceHeightDp, so the work area decides what actually survives.
    // The one hook every change to the inspector column's content uses.  The demand is a measurement
    // and a measurement needs the layout pass that its own content requires, which no caller here
    // has yet run -- so the ask is for a reading a layout later, and the newest ask wins.  Nothing is
    // lost when the timer is missing: the panel's own SizeChanged and the render pass both still read
    // the column, so the worst case is a demand that settles one pass later, never a demand that
    // never arrives.
    void MainWindow::RequestPreviewMeasurement()
    {
        if (!implementation || !implementation->previewMeasureTimer) {
            return;
        }
        implementation->previewMeasureTimer.Stop();
        // A visible bitmap is the one demand that is a constant rather than a measurement: the box
        // asks for the top of its band whatever the image, and the chrome the demand is charged on
        // is a sum of paddings and fixed rows -- never of the card.  Once the panel has been laid
        // out that is everything the read needs, so taking it here instead of one timer later drops
        // the whole deferred measurement out of the path that opens an image preview most often.
        // Text keeps waiting: its demand is the scroll extent, which only a layout pass produces.
        if (implementation->previewEnabled) {
            if (const auto panel = DetailsPanel(); panel
                && panel.Visibility() == Visibility::Visible && panel.ActualHeight() > 0.0) {
                if (const auto image = DetailsPreviewImage();
                    image && image.Visibility() == Visibility::Visible) {
                    UpdatePreviewBodyDp();
                    return;
                }
            }
        }
        implementation->previewMeasureTimer.Start();
    }

    void MainWindow::UpdatePreviewBodyDp()
    {
        if (!implementation || implementation->measuringPreviewBody) {
            return;
        }
        // Every part the measurement reads is looked up by name, so a window whose connect step did
        // not run hands back null rather than a value.  That is a reason to measure nothing, not a
        // reason to throw on the way there, and it has to be settled before anything is marked as
        // being measured -- otherwise a failed read would leave the reentry guard stuck down.
        const auto panel = DetailsPanel();
        const auto box = PreviewBox();
        const auto image = DetailsPreviewImage();
        const auto scroll = DetailsPreviewScroll();
        const auto list = ResultList();
        if (!panel || !box || !image || !scroll || !list) {
            return;
        }
        implementation->measuringPreviewBody = true;
        int demandDp = 0;
        const bool open = implementation->previewEnabled
            && panel.Visibility() == Visibility::Visible;
        if (open && panel.ActualHeight() > 0.0) {
            int wantedDp = 0;
            if (image.Visibility() == Visibility::Visible) {
                // A bitmap spreads into whatever it is given, so there is nothing to measure.  The box
                // asks for the top of its band and the work area decides what it gets.
                wantedDp = launcher::kPreviewBoxMaxDp;
            }
            else {
                // Reading the extent is XAML being asked for the laid-out height of the snippet, which
                // is the one measurement in this pass that can drag a layout behind it.  It is timed so
                // the cost gets a name instead of hiding inside render.body.
                double extent = 0.0;
                {
                    const omni::diag::ScopedPhase measure("preview.measure");
                    extent = scroll.ExtentHeight();
                }
                // The scroll extent is the snippet laid out at the width it has, so it moves with the
                // column width and never with the card height.  The box's own 12 dp padding, both
                // faces, is what turns a text height into a box height.
                if (extent > 0.0) {
                    wantedDp = static_cast<int>(extent + 24.0 + 0.5);
                }
            }
            demandDp = launcher::PreviewBodyDemandDp(
                static_cast<int>(std::max(0.0, list.MaxHeight())),
                PreviewPanelChromeDp(), wantedDp);
        }
        implementation->measuringPreviewBody = false;
        if (demandDp == implementation->previewBodyDp) {
            return;
        }
        const RestoreFlag restore{ implementation->releasingPreviewBody };
        // Releasing a demand the user withdrew -- switch off, selection gone, column collapsed -- is a
        // change of shape, so the card hands the height straight back instead of keeping it because
        // the fold happens to be smaller than a row.  A demand that merely changed size, the same box
        // holding a shorter snippet, still goes through the slack band, which is what keeps the card
        // from twitching on every keystroke.
        implementation->releasingPreviewBody = implementation->previewBodyDp > 0 && demandDp == 0;
        implementation->previewBodyDp = demandDp;
        UpdateResultGeometry(false);
    }

    void MainWindow::UpdateResultGeometry(bool animate)
    {
        if (!implementation) {
            return;
        }
        // Guide 2.4.6 point 3: one call site, one geometry snapshot, at most one commit per tick.  A
        // render pass asks for geometry more than once -- the inspector column measures itself and the
        // tail of the pass spends that measurement -- and no message is pumped between the two, so the
        // first answer was never on screen when the second replaced it.  Inside a pass the ask is noted
        // and the pass commits once, from the state it actually finishes in.
        if (implementation->geometryBatching) {
            implementation->geometryBatchPending = true;
            implementation->geometryBatchAnimate = implementation->geometryBatchAnimate || animate;
            return;
        }
        // Counted over the rows rather than the batch: an open group puts copies on the card, and a
        // copy is a row that costs a row -- guide 7.2 says so in as many words by giving a copy the
        // same fixed height and the same semantics as an ordinary result.
        const int visibleRows = static_cast<int>(std::min<std::size_t>(implementation->rows.size(),
            static_cast<std::size_t>(launcher::VisibleRowsFor(implementation->expandedBrowse))));
        const int resultRowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        int listHeightDp = visibleRows * resultRowHeightDp;
        const int headerHeightDp = ResultHeaderHeightDp;
        // Both call sites set the status row before asking for geometry, so its cost is known here.
        const int statusChromeDp = StatusPanel().Visibility() == Visibility::Visible
            ? StatusChromeDp
            : 0;
        int maxHeightDp = MaxSurfaceHeightDp() - SearchBoxHeightDp - ResultChromeHeightDp
            - headerHeightDp - statusChromeDp;
        if (implementation->noMatchVisible) {
            maxHeightDp -= NoMatchHeightDp;
        }
        maxHeightDp = std::max(maxHeightDp, resultRowHeightDp);
        listHeightDp = std::min(listHeightDp, maxHeightDp);
        if (implementation->rows.empty() || implementation->noMatchVisible) {
            listHeightDp = 0;
        }
        ResultList().MaxHeight(static_cast<double>(listHeightDp));
        ResultList().Visibility(listHeightDp == 0 ? Visibility::Collapsed : Visibility::Visible);
        // Guide 2.4.3 names the only events allowed to fold the surface back onto the search
        // box -- a cleared query, an explicit close, an explicit exit from search -- and 2.4.4
        // point 6 forbids folding for a filter that answered empty: a confirmed zero keeps the
        // tab row and one message row.  Deriving the header from listHeightDp is what made a
        // no-match answer lose the six tabs along with the list, and with them the preview
        // switch and the Tab key, because all three of those live inside the header.
        const bool idleShape = implementation->rows.empty()
            && !implementation->noMatchVisible
            && omni::insights::IsBlankQuery(SearchBox().Text().c_str());
        const int headerDp = idleShape ? 0 : headerHeightDp;
        ResultHeader().Visibility(idleShape ? Visibility::Collapsed : Visibility::Visible);
        // 蓝色流韵中的极简搜索栏.png and §5 together give an empty box nothing but the search box:
        // no Tab row, no result shell, no progress row.  Reserving the 90 dp of card chrome for a
        // box that holds no query is what let a launcher sitting in the tray grow into an empty
        // card, and what made the Tab row blink in and out between keystrokes, so the resting
        // pill height is a shape decision here rather than a number the callers have to remember.
        // The preview's claim on the body, spent against the same ceiling the rows were clamped to.
        // The list keeps its own smaller MaxHeight, so it still lays out only its rows and the rest
        // of the card is the whitespace the preview bought.
        int bodyHeightDp = listHeightDp;
        if (!implementation->rows.empty() && !implementation->noMatchVisible
            && implementation->previewBodyDp > bodyHeightDp) {
            bodyHeightDp = std::min(implementation->previewBodyDp, maxHeightDp);
        }
        const int totalHeightDp = idleShape
            ? LauncherIdleHeightDp
            : SearchBoxHeightDp + ResultChromeHeightDp + statusChromeDp + headerDp
                + (implementation->noMatchVisible ? NoMatchHeightDp : bodyHeightDp);
        ApplyLauncherHeight(totalHeightDp, animate);
        if (idleShape) {
            CollapseLauncherSurfacePanels();
        }
    }

    void MainWindow::ApplyDensity()
    {
        if (!implementation) {
            return;
        }
        const int rowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        for (std::int32_t index = 0; index < static_cast<std::int32_t>(ResultList().Items().Size()); ++index) {
            if (auto container = ResultList().ContainerFromIndex(index)
                .try_as<Microsoft::UI::Xaml::Controls::ListViewItem>()) {
                container.MinHeight(static_cast<double>(rowHeightDp));
            }
        }
        // The stem stops at the centre of the last copy, and the centre is a function of the row
        // height, so the connectors are recomputed rather than left at the previous density.
        SyncRowSlots();
        UpdateResultGeometry(false);
    }


    // The pill alone is the resting shape and the card is the working shape, so this decides which
    // panels exist and what the pill is filled with -- nothing else.  It used to also repaint the root
    // grid with the pill colour, inset the pill inside a wider card and hand the leftover band to a
    // halo window; all three are how a white outer frame ended up drawn around the surface.  The
    // bounding box now is the pill, so there is no leftover band to paint.
    void MainWindow::SetLauncherChrome(bool expanded)
    {
        if (!implementation || implementation->chromeExpanded == expanded) {
            return;
        }
        implementation->chromeExpanded = expanded;
        // Guide 3.3: no third frame may wrap the two surfaces, so the root paints nothing in either
        // shape.  Whatever the pill and the card do not cover is outside the region and is the
        // desktop's, which is what 01_idle_search_only.png and 02_results_preview_off.png show.
        const Media::SolidColorBrush none{ Windows::UI::Color{ 0, 0, 0, 0 } };
        RootGrid().Background(none);
        LauncherSurface().Margin(Thickness{});
        PillHost().Margin(Thickness{});
        SearchBox().Background(expanded ? implementation->pillBackground
            : Microsoft::UI::Xaml::Media::Brush{
                Microsoft::UI::Xaml::Media::SolidColorBrush{ RestingPillColour(
                    RootGrid().ActualTheme() == ElementTheme::Dark) } });
        if (!expanded) {
            // The pill never carries the card body, whichever path decided the shape.
            CollapseLauncherSurfacePanels();
        }
    }


    void MainWindow::CollapseLauncherSurfacePanels()
    {
        // One authority for the idle shape: the pill carries the search box and nothing else.
        // StatusPanel owns the busy hint and ResultsHost owns the list and the no-match panel, so
        // collapsing those three is the whole surface.
        FilterPanel().Visibility(Visibility::Collapsed);
        StatusPanel().Visibility(Visibility::Collapsed);
        ResultsHost().Visibility(Visibility::Collapsed);
    }

    // One place decides the silhouette, and it is a pure function of the current rectangle, so every
    // caller that moves or reshapes the window can simply call this and cannot get the order wrong.
    void MainWindow::ApplyLauncherRegion()
    {
        if (!implementation || implementation->windowHandle == nullptr) {
            return;
        }
        ApplyLauncherWindowRegion(implementation->windowHandle, implementation->regionMemo,
            implementation->revealClipPx);
    }

    // Guide 3.2 gives the preview switch the width and the shape the height, so opening the
    // second column is one width change and nothing else.  The cap is the work area of the
    // monitor the launcher is actually on, converted with that window's DPI rather than the
    // primary monitor's, and the preview column is derived from the width that survives the
    // cap so a narrow screen narrows both instead of pushing the list off screen.
    void MainWindow::ApplySurfaceWidth()
    {
        if (!implementation) {
            return;
        }
        int workWidthDp = 0;
        int roomWidthDp = 0;
        int dpi = 96;
        if (implementation->windowHandle != nullptr) {
            const UINT windowDpi = GetDpiForWindow(implementation->windowHandle);
            if (windowDpi != 0) {
                dpi = static_cast<int>(windowDpi);
            }
            MONITORINFO monitorInfo{};
            monitorInfo.cbSize = sizeof(monitorInfo);
            if (GetMonitorInfoW(MonitorFromWindow(implementation->windowHandle,
                    MONITOR_DEFAULTTONEAREST), &monitorInfo) != FALSE) {
                workWidthDp = MulDiv(monitorInfo.rcWork.right - monitorInfo.rcWork.left, 96, dpi);
                // Guide 3.1 lets the second column grow towards the right and forbids the search
                // box from moving, while AnchorLeft keeps an over-wide window inside the work
                // area by moving its left edge -- which moves the box.  So the ceiling is the
                // room the anchored left edge actually has, not the monitor: a preview column
                // that would run past the right edge narrows the surface instead of sliding.
                int compactWidth = 0;
                int compactHeight = 0;
                CompactWindowSize(implementation->windowHandle, static_cast<UINT>(dpi),
                    compactWidth, compactHeight);
                const int left = AnchorLeft(implementation->anchorCentreX, compactWidth,
                    compactWidth, monitorInfo.rcWork);
                roomWidthDp = MulDiv(monitorInfo.rcWork.right - left, 96, dpi);
            }
        }
        implementation->surfaceWidthDp = insights::launcher::CapWidthToRightEdgeDp(
            insights::launcher::ClampWidthDp(
                implementation->previewEnabled ? insights::launcher::kPreviewWidthDp
                    : insights::launcher::kCompactWidthDp,
                workWidthDp),
            roomWidthDp);
        if (auto panel = DetailsPanel()) {
            panel.Width(static_cast<double>(insights::launcher::PreviewColumnDp(
                implementation->surfaceWidthDp)));
        }
        // Either way the column's demand has just moved: on, because a different column width
        // re-flows the snippet and a re-flowed snippet is a different height; off, because a column
        // that is not on screen is owed no height at all.
        RequestPreviewMeasurement();
        // Off hides the column immediately.  On hands it back to the one authority that knows
        // whether there is an Active Result to put in it, so the switch cannot invent an empty
        // right column.
        if (!implementation->previewEnabled) {
            if (auto panel = DetailsPanel()) {
                panel.Visibility(Visibility::Collapsed);
            }
            return;
        }
        UpdateDetailsPanel();
    }

    // The single writer of the surface rectangle (guide 2.4.3).  Nothing else may call SetWindowPos
    // on this window: the anchor, the width and the height all come from implementation, and the
    // region is rebuilt from the rectangle that was just written so the cut can never lag the paint.
    void MainWindow::ApplyWindowHeight(int heightDp)
    {
        if (!implementation || implementation->windowHandle == nullptr) {
            return;
        }
        const int clamped = std::max(heightDp, LauncherIdleHeightDp);
        const UINT dpi = GetDpiForWindow(implementation->windowHandle);
        if (dpi == 0) {
            return;
        }
        int width = 0;
        int height = 0;
        LauncherClientPixelSize(implementation->surfaceWidthDp, implementation->chromeExpanded,
            clamped, dpi, width, height);
        ClientSizeToWindowSize(implementation->windowHandle, width, height);
        implementation->currentHeightDp = clamped;
        // Guide 3.1: the pill's anchor is fixed for the whole session.  The box grows downwards, and
        // when the preview switch opens the second column it grows outwards from the same centre.
        // Reading the anchor back off the current rectangle is what used to make the box walk, so
        // both numbers are stored at placement time and only ever replaced by an explicit re-place.
        const bool placed = implementation->anchorCentreX != 0 || implementation->anchorTop != 0;
        MONITORINFO monitorInfo{};
        monitorInfo.cbSize = sizeof(monitorInfo);
        RECT const fallback{ 0, 0, width, 0 };
        RECT const& work = GetMonitorInfoW(MonitorFromWindow(implementation->windowHandle,
            MONITOR_DEFAULTTONEAREST), &monitorInfo) != FALSE ? monitorInfo.rcWork : fallback;
        int compactWidth = 0;
        int compactHeight = 0;
        CompactWindowSize(implementation->windowHandle, dpi, compactWidth, compactHeight);
        const int left = placed
            ? AnchorLeft(implementation->anchorCentreX, width, compactWidth, work) : 0;
        const int top = placed ? implementation->anchorTop : 0;
        RECT current{};
        const bool haveRect = GetWindowRect(implementation->windowHandle, &current) != FALSE;
        // Eased steps round to the same pixels more often than not, and a SetWindowPos that changes
        // nothing still re-arranges the tree and re-presents the window, so it is skipped outright.
        if (haveRect && current.right - current.left == width && current.bottom - current.top == height
            && current.left == left && current.top == top) {
            // Nothing to move, but the silhouette is no longer keyed on the rectangle alone: a
            // reveal can finish with its clip released at a height the window already holds.  The
            // memo makes the extra ask a comparison when it really is unchanged.
            ApplyLauncherRegion();
            return;
        }
        // The launcher is topmost from the moment it is placed and stays that way for the session,
        // so almost every resize here asks the window manager for a Z-order it already holds.
        // Naming the order only when the extended style does not already carry it takes the whole
        // Z pass out of the common case and changes nothing a person can see.
        const bool alreadyTopmost =
            (GetWindowLongPtrW(implementation->windowHandle, GWL_EXSTYLE) & WS_EX_TOPMOST) != 0;
        const UINT flags = SWP_NOACTIVATE | (haveRect ? 0u : SWP_NOMOVE)
            | (alreadyTopmost ? SWP_NOZORDER : 0u);
        const auto windowAt = std::chrono::steady_clock::now();
        SetWindowPos(implementation->windowHandle, HWND_TOPMOST, left, top, width, height, flags);
        // Move and clip are two separate bills from the window manager, and only one of them is
        // proportional to the shape.  Naming the move lets the cost of a reveal tick be attributed
        // instead of being read off a single number that hides both.
        omni::diag::LatencyLog::Instance().Phase("window.setpos",
            std::chrono::steady_clock::now() - windowAt,
            static_cast<std::uint64_t>(height));
        ApplyLauncherRegion();
        omni::diag::LatencyLog::Instance().Phase("window.resize",
            std::chrono::steady_clock::now() - windowAt,
            static_cast<std::uint64_t>(height));
    }

    void MainWindow::AdvanceReveal()
    {
        if (!implementation || implementation->revealTimer == nullptr) {
            return;
        }
        const UINT dpi = GetDpiForWindow(implementation->windowHandle);
        const int scale = dpi == 0 ? 96 : static_cast<int>(dpi);
        const auto elapsedMs = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - implementation->revealStarted).count();
        if (elapsedMs <= 0) {
            return;
        }
        const long long scaled = elapsedMs * 1000 / RevealDurationMs;
        const int progress = scaled >= 1000 ? 1000 : static_cast<int>(scaled);
        if (progress >= 1000 || implementation->targetHeightDp <= implementation->revealFromDp) {
            implementation->revealTimer.Stop();
            implementation->revealClipPx = 0;
            ApplyWindowHeight(implementation->targetHeightDp);
            // The rectangle normally reached the target before the ramp started, so the commit above
            // changes nothing and never reaches the silhouette.  The last frame of a reveal is the
            // one that has to be exact, so the full shape is asked for by name.
            ApplyLauncherRegion();
            return;
        }
        // The window already carries the target height -- AdjustWindowBounds put it there when it
        // armed the timer -- so an ordinary tick moves the clip and nothing else.  That is one
        // SetWindowRgn per frame in place of a resize that re-lays out the tree every time.
        if (implementation->currentHeightDp != implementation->targetHeightDp) {
            // Unless something else moved the window underneath the ramp.  Then the rectangle goes
            // back to the target first with the clip held where the reveal began, which makes the
            // catch-up invisible, and the following ticks carry on from the eased position.
            implementation->revealClipPx = MulDiv(implementation->revealFromDp, scale, 96);
            ApplyWindowHeight(implementation->targetHeightDp);
            return;
        }
        const int delta = implementation->targetHeightDp - implementation->revealFromDp;
        const int eased = implementation->revealFromDp
            + MulDiv(delta, EaseOutCubic(progress), 1000);
        // Guide v1.4.2 2.4.5 ignores a height step under one or two physical pixels.  The clip is
        // charged the same rule: below a pixel the two frames are the same pixels, and asking for a
        // region that redraws the client is not free even when it is the cheap half.
        const int clipPx = MulDiv(eased, scale, 96);
        if (clipPx == implementation->revealClipPx) {
            return;
        }
        implementation->revealClipPx = clipPx;
        ApplyLauncherRegion();
    }

    void MainWindow::SetStatusPanelVisible(bool visible)
    {
        StatusPanel().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
    }

    void MainWindow::SetNoMatchVisible(bool visible)
    {
        if (!implementation) {
            return;
        }
        implementation->noMatchVisible = visible;
        NoMatchPanel().Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
    }

    void MainWindow::ShowBusy(bool busy)
    {
        BusyText().Visibility(busy ? Visibility::Visible : Visibility::Collapsed);
        // mock 2 leaves no permanent status row, so "正在搜索…" has to bring the row with it; the
        // terminal render pass takes it away again once there is an answer to look at.
        if (busy) {
            SetStatusPanelVisible(true);
        }
    }

    void MainWindow::ShowDelayedBusy()
    {
        if (!implementation) {
            return;
        }
        bool stillWaiting = false;
        {
            std::lock_guard lock{ implementation->mutex };
            stillWaiting = implementation->searchInFlight;
        }
        if (stillWaiting) {
            ShowBusy(true);
        }
    }

    void MainWindow::AnnounceResultCount(std::wstring const& text)
    {
        if (!implementation) {
            return;
        }
        implementation->pendingAnnouncement = text;
        if (implementation->announceTimer) {
            implementation->announceTimer.Stop();
            implementation->announceTimer.Start();
        }
    }

    void MainWindow::FlushAnnouncement()
    {
        if (!implementation) {
            return;
        }
        const std::wstring text = implementation->pendingAnnouncement;
        implementation->pendingAnnouncement.clear();
        const winrt::hstring value{ text };
        LiveRegion().Text(value);
        Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(LiveRegion(), value);
    }

    bool MainWindow::IsOfflinePath(std::wstring const& path)
    {
        if (!implementation || path.empty()) {
            return false;
        }
        std::lock_guard lock{ implementation->mutex };
        for (std::wstring const& prefix : implementation->offlineRootPrefixes) {
            if (IsPathUnder(path, prefix)) {
                return true;
            }
        }
        return false;
    }

    void MainWindow::RequestCancel()
    {
        if (!implementation) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->searchInFlight && implementation->inFlightRequestId != 0
                && implementation->pendingCancels.size() < MaxPendingCancels) {
                implementation->pendingCancels.push_back(implementation->inFlightRequestId);
            }
        }
        implementation->signal.notify_all();
    }

    void MainWindow::RequestIndexToggle()
    {
        if (!implementation) {
            return;
        }
        bool pausedBefore = false;
        bool rejected = false;
        {
            std::lock_guard lock{ implementation->mutex };
            pausedBefore = implementation->indexPaused;
            const std::uint32_t command = pausedBefore ? 2u : 1u;
            std::deque<std::uint32_t>& queue = implementation->pendingControls;
            if (!queue.empty() && queue.back() == command) {
                // 84 + bounded queues: repeated toggles coalesce into one request.
                return;
            }
            if (queue.size() >= MaxPendingControls) {
                rejected = true;
            }
            else {
                queue.push_back(command);
            }
        }
        if (rejected) {
            ShowStatus(L"索引控制请求过多，请稍后再试。");
            return;
        }
        implementation->signal.notify_all();
        ShowStatus(pausedBefore ? L"正在恢复索引\x2026" : L"正在暂停索引\x2026");
    }

    void MainWindow::DrainControlQueues(SearchClient& client)
    {
        if (!implementation) {
            return;
        }
        std::deque<std::uint64_t> cancels;
        std::deque<std::uint32_t> controls;
        {
            std::lock_guard lock{ implementation->mutex };
            cancels.swap(implementation->pendingCancels);
            controls.swap(implementation->pendingControls);
        }
        for (const std::uint64_t requestId : cancels) {
            try {
                client.CancelSearch(requestId);
            }
            catch (...) {
                // 9: cancelling a superseded request is best-effort; late results are
                // already rejected by the search generation guard.
            }
        }
        for (const std::uint32_t command : controls) {
            try {
                if (command == 1) {
                    client.PauseIndexing();
                }
                else if (command == 2) {
                    client.ResumeIndexing();
                }
            }
            catch (...) {
                // A failed control command surfaces through the next status poll.
            }
        }
        // Only a drain that actually did something owes the UI a status refresh.
        // RefreshStatus() bumps statusGeneration, which is exactly the predicate
        // StatusWorker waits on, so an unconditional post here made every pass
        // schedule the next one: the worker polled GetIndexStatus as fast as the
        // pipe could answer, for the whole life of the process - hidden launcher
        // included - and every poll is a forwarded ingest-plane round trip whose
        // handler scans the durable heavy queue.
        if (!cancels.empty() || !controls.empty()) {
            PostToUi([this] { RefreshStatus(); });
        }
    }

    std::optional<std::wstring> MainWindow::SelectedPath()
    {
        std::optional<std::wstring> path;
        {
            std::lock_guard lock{ implementation->mutex };
            const std::optional<SearchResult> hit = SlotHit(ResultList().SelectedIndex());
            if (!hit.has_value()) {
                return std::nullopt;
            }
            path = hit->path;
        }
        return path && !path->empty() ? std::optional{ *path } : std::nullopt;
    }

    void MainWindow::OpenSelectedResult()
    {
        const std::optional<std::wstring> path = SelectedPath();
        if (!path) {
            return;
        }
        if (IsOfflinePath(*path)) {
            // 34: an offline source has to explain itself instead of surfacing a generic
            // ShellExecute failure the user cannot act on.
            ShowStatus(L"该文件所在的源当前离线，请先连接设备后再打开。");
            return;
        }
        // 50 #24: opening a path is delegated to the platform capability layer.
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current().OpenPath(*path);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome, L"无法打开该文件") });
            return;
        }
        // Guide 2.6: the expanded surface is a browsing mode the user is still in, so opening a row
        // leaves it up; the compact surface is a transient and retires as soon as it has done its job.
        if (!implementation->expandedBrowse) {
            HideLauncher();
        }
    }

    void MainWindow::RevealSelectedResult()
    {
        const std::optional<std::wstring> path = SelectedPath();
        if (!path) {
            return;
        }
        // 50 #14: Reveal opens the parent folder and selects the item. 50 #24: the launcher
        // asks the capability layer instead of calling into the shell itself.
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current()
            .RevealAndSelect(*path);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome,
                L"无法在资源管理器中显示该文件") });
        }
    }

    void MainWindow::OpenTerminalForSelected()
    {
        const std::optional<std::wstring> path = SelectedPath();
        if (!path || !implementation) {
            return;
        }
        if (IsOfflinePath(*path)) {
            // 35: Open has to say the source is offline instead of failing silently.
            ShowStatus(L"该文件所在的源当前离线，请先连接设备后再打开终端。");
            return;
        }
        // 50 #24: the launcher passes a preference; the platform layer owns the executable,
        // the argument string and the working directory (83).
        const omni::platform::TerminalPreference preference =
            omni::platform::ParseTerminalPreference(implementation->terminal);
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current()
            .OpenTerminalHere(*path, preference, implementation->terminal);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome,
                L"无法启动终端") });
        }
    }

    void MainWindow::ShowSelectedContextMenu()
    {
        const std::optional<std::wstring> path = SelectedPath();
        if (!path || implementation->windowHandle == nullptr) {
            return;
        }
        HMENU menu = CreatePopupMenu();
        if (menu == nullptr) {
            ShowStatus(L"无法显示上下文菜单");
            return;
        }
        // 50 #12: the entry set is fixed to Open, Reveal and Select, the system context menu
        // and Open Terminal Here. 50 #13/#24: an entry only appears when the capability layer
        // reports the platform really provides it, so nothing is ever faked.
        const omni::platform::ShellCapabilitySet capabilities =
            omni::platform::ShellService::Current().Capabilities();
        bool appended = false;
        if (capabilities.openPath) {
            AppendMenuW(menu, MF_STRING, CommandOpen, L"打开文件");
            appended = true;
        }
        if (capabilities.revealAndSelect) {
            AppendMenuW(menu, MF_STRING, CommandReveal, L"在文件管理器中显示");
            appended = true;
        }
        const bool trailing = capabilities.systemContextMenu || capabilities.openTerminalHere;
        if (appended && trailing) {
            AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
        }
        if (capabilities.systemContextMenu) {
            AppendMenuW(menu, MF_STRING, CommandSystemMenu, L"系统右键菜单…");
        }
        if (capabilities.openTerminalHere) {
            AppendMenuW(menu, MF_STRING, CommandTerminal, L"在此处打开终端");
        }
        POINT cursor{};
        GetCursorPos(&cursor);
        SetForegroundWindow(implementation->windowHandle);
        // Guide 12: the result menu owns the foreground for the duration of the pump, so the focus
        // loss it causes may not destroy its host; the guard covers the pump only, not the command
        // the pump returns, because 打开 legitimately retires the compact surface afterwards.
        implementation->ownMenuInFlight = true;
        const UINT command = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            cursor.x, cursor.y, implementation->windowHandle, nullptr);
        implementation->ownMenuInFlight = false;
        DestroyMenu(menu);
        if (command == CommandOpen) {
            OpenSelectedResult();
        }
        else if (command == CommandReveal) {
            RevealSelectedResult();
        }
        else if (command == CommandSystemMenu) {
            ShowShellContextMenu();
        }
        else if (command == CommandTerminal) {
            OpenTerminalForSelected();
        }
    }

    void MainWindow::ShowShellContextMenu()
    {
        const std::optional<std::wstring> path = SelectedPath();
        if (!path || !implementation) {
            return;
        }
        // 50 #24: the native menu is a platform capability. The launcher asks the capability
        // layer for it and reports the structured failure; 50 #13: nothing is simulated.
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current()
            .ShowSystemContextMenu(implementation->windowHandle, *path);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome,
                L"无法加载 shell 上下文菜单") });
        }
    }

    void MainWindow::ShowStatus(hstring const& text)
    {
        SetStatusPanelVisible(true);
        StatusText().Text(text);
        // §5 gives an empty box no body to read a notice in, and the idle pill does not grow for
        // one, so a notice that arrives while the launcher is still the pill would be invisible.
        // The tray is the surface the launcher always owns, so the notice goes there rather than
        // being swallowed; the text itself stays in StatusText for the next card pass.
        if (!implementation || implementation->chromeExpanded || !implementation->trayAdded
            || text.empty()) {
            return;
        }
        NOTIFYICONDATAW& tray = implementation->trayIcon;
        const std::wstring notice{ text };
        wcsncpy_s(tray.szInfo, notice.c_str(), _TRUNCATE);
        wcsncpy_s(tray.szInfoTitle, L"OmniRepere", _TRUNCATE);
        const UINT flagsBefore = tray.uFlags;
        tray.uFlags = NIF_INFO;
        tray.dwInfoFlags = NIIF_INFO;
        Shell_NotifyIconW(NIM_MODIFY, &tray);
        // NIM_MODIFY copies the structure, so the balloon fields are cleared afterwards and a later
        // tooltip-only update cannot re-show a notice that has already been read.
        tray.uFlags = flagsBefore;
        tray.szInfo[0] = L'\0';
        tray.szInfoTitle[0] = L'\0';
    }

    void MainWindow::RefreshStatus()
    {
        {
            std::lock_guard lock{ implementation->mutex };
            ++implementation->statusGeneration;
        }
        implementation->signal.notify_all();
    }

    void MainWindow::StatusWorker()
    {
        SearchClient client;
        // The generation this worker has caught up with is monotonic for its whole life. A
        // local copy reset on every outer pass would keep the wait predicate permanently
        // true, and a hidden launcher would then call GetIndexStatus as fast as the pipe
        // allows instead of waiting for the next RefreshStatus (1 bounded I/O, 13 idle CPU).
        std::uint64_t generation = 0;
        while (true) {
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this, generation]
                {
                    return implementation->exitRequested
                        || implementation->statusGeneration != generation
                        || !implementation->pendingCancels.empty()
                        || !implementation->pendingControls.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                generation = implementation->statusGeneration;
            }

            while (true) {
                // 84: tray-driven cancel/pause requests ride this same worker and its
                // single connection, so no second client or unbounded task queue exists.
                DrainControlQueues(client);
                IndexStatus status;
                bool unavailable = false;
                try {
                    status = client.GetIndexStatus();
                }
                catch (...) {
                    unavailable = true;
                }
                bool current = false;
                {
                    std::lock_guard lock{ implementation->mutex };
                    if (!unavailable) {
                        // The tray label has to stay truthful even while the launcher is
                        // hidden, so the pause flag is cached before the visibility gate.
                        implementation->indexPaused = status.paused;
                    }
                    current = !implementation->exitRequested
                        && implementation->launcherVisible
                        && generation == implementation->statusGeneration;
                }
                if (!current) {
                    break;
                }
                PostToUi([this, generation, status = std::move(status), unavailable]
                {
                    RenderStatus(generation, status, unavailable);
                });
                {
                    std::unique_lock lock{ implementation->mutex };
                    implementation->signal.wait_for(lock, std::chrono::seconds{ 5 }, [this, generation]
                    {
                        return implementation->exitRequested
                            || implementation->statusGeneration != generation
                            || !implementation->pendingCancels.empty()
                            || !implementation->pendingControls.empty();
                    });
                }
            }
        }
    }

    void MainWindow::RenderStatus(std::uint64_t generation, IndexStatus status, bool unavailable)
    {
        std::wstring offlineLeaf;
        std::size_t offlineCount = 0;
        {
            std::lock_guard lock{ implementation->mutex };
            if (!implementation->launcherVisible || generation != implementation->statusGeneration) {
                return;
            }
            implementation->indexPaused = status.paused;
            // 34/37: offline sources are remembered as bounded physical prefixes, never as
            // lossy strings, so open/reveal/terminal can refuse them without re-parsing.
            implementation->offlineRootPrefixes.clear();
            for (IndexRootStatus const& root : status.roots) {
                if (!root.offline || root.path.empty()) {
                    continue;
                }
                ++offlineCount;
                if (offlineLeaf.empty()) {
                    offlineLeaf = PathLeafName(root.path);
                }
                if (implementation->offlineRootPrefixes.size() < MaxOfflineRoots) {
                    implementation->offlineRootPrefixes.push_back(root.path);
                }
            }
        }

        // 27/35: the row carries only what changes the meaning of the rows on screen.  A healthy
        // index is not a message, yet the ready sentence used to occupy the row above the results on
        // every refresh; LaunchStatusLine now returns empty for it and the row goes away, because the
        // state board for that sentence is the Advanced Surface (insights::StatusLine).  Layout stays
        // stable because the numbers only ever appeared with a state that needed them.
        insights::LaunchStatusInput input;
        input.daemonUnavailable = unavailable;
        input.noRoots = status.roots.empty();
        input.paused = status.paused;
        input.pendingWork = status.pendingChanges != 0 || status.heavyPending != 0;
        input.contentIncomplete = status.contentDocs < status.objectDocs;
        input.objectDocs = status.objectDocs;
        input.contentDocs = status.contentDocs;
        input.offlineCount = offlineCount;
        input.offlineLeaf = offlineLeaf;
        input.hotkeyNotice = implementation->hotkeyStatus;
        const std::wstring text = insights::LaunchStatusLine(input);
        if (text.empty()) {
            // Nothing left to say, so the band is taken away instead of showing an empty strip; the
            // busy hint alone decides whether the row still has a reason to exist, which is the same
            // rule the search completion path applies.
            StatusText().Text(L"");
            SetStatusPanelVisible(BusyText().Visibility() == Visibility::Visible);
            return;
        }
        ShowStatus(winrt::hstring{ text });
    }

    void MainWindow::OnDetailsOpenClicked(IInspectable const&, RoutedEventArgs const&)
    {
        OpenSelectedResult();
    }

    void MainWindow::OnDetailsRevealClicked(IInspectable const&, RoutedEventArgs const&)
    {
        RevealSelectedResult();
    }


    void MainWindow::ClearResults()
    {
        if (!implementation) {
            return;
        }
        ResetRendered();
        ClearPreview();
        if (implementation->busyTimer) {
            implementation->busyTimer.Stop();
        }
        if (implementation->announceTimer) {
            implementation->announceTimer.Stop();
        }
        implementation->pendingAnnouncement.clear();
        ShowBusy(false);
        SetNoMatchVisible(false);
        ResultsHost().Visibility(Visibility::Collapsed);
        FilterPanel().Visibility(Visibility::Collapsed);
        // The histogram belonged to the text that is now gone; a later query that happens to reuse
        // that text still has to earn its numbers from a fresh batch.
        implementation->typeFilterCountsQuery.clear();
        implementation->unfilteredHits.clear();
        implementation->unfilteredHitsQuery.clear();
        implementation->unfilteredHitsComplete = false;
        SetStatusPanelVisible(false);
        AdjustWindowBounds(LauncherIdleHeightDp, false);
        UpdateDetailsPanel();
    }

    void MainWindow::ShowLauncher()
    {
        if (!implementation) {
            return;
        }
        const HWND windowHandle = implementation->windowHandle;
        if (windowHandle == nullptr) {
            return;
        }
        if (IsWindowVisible(windowHandle)) {
            HideLauncher();
            return;
        }
        // A fresh invoke is the compact surface (guide 2.6: S4 is entered by a command, not by the
        // passage of time), except when the tray asked for it by name -- and then Esc has to hide
        // rather than fold, because there is no compact state behind it.
        const bool startExpanded = implementation->openExpandedRequested;
        implementation->openExpandedRequested = false;
        implementation->expandedBrowse = startExpanded;
        implementation->expandedFromTray = startExpanded;
        // Guide 2.5/10.4: the surface the user is about to look at has to be the one the settings
        // describe, so a pinned preview default is re-applied on every show.
        ApplyPinnedPreviewDefault();
        // 4: the show trace starts before any placement or activation work so the
        // measured hotkey-to-visible cost includes the whole ShowLauncher path.
        implementation->showTraceId = omni::diag::LatencyLog::Instance().BeginTrace(omni::diag::TraceKind::Show);
        // 43.2: the launcher belongs to the monitor the user just acted on, which is the
        // monitor under the cursor rather than whichever one owns the hidden window.
        POINT cursor{};
        const bool haveCursor = GetCursorPos(&cursor) != FALSE;
        const HMONITOR monitor = haveCursor
            ? MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
            : MonitorFromWindow(windowHandle, MONITOR_DEFAULTTONEAREST);
        MONITORINFO monitorInfo{};
        monitorInfo.cbSize = sizeof(monitorInfo);
        // The scale comes from the monitor the launcher is about to be drawn on, not from the
        // window: WM_DPICHANGED is only delivered to visible windows, and this one is still hidden
        // while it is measured, moved and sized below, so the window's own reading would be the
        // scale of wherever it was parked when it was last hidden.
        const UINT dpi = omni::platform::dpi::DpiForPlacement(monitor, windowHandle);
        // An empty box opens as the pill alone, exactly as 蓝色流韵中的极简搜索栏.png draws it; a box
        // that still carries a query opens as the card at its resting content height and the geometry
        // pass at the end of this function corrects that in place.
        const bool hasQuery = !SearchBox().Text().empty();
        const int initialContentDp = hasQuery ? SearchBoxHeightDp + ResultChromeHeightDp
            + ResultHeaderHeightDp : LauncherIdleHeightDp;
        SetLauncherChrome(hasQuery);
        int width = 0;
        int height = 0;
        LauncherClientPixelSize(implementation->surfaceWidthDp, hasQuery, initialContentDp, dpi,
            width, height);
        ClientSizeToWindowSize(windowHandle, width, height);
        if (GetMonitorInfoW(monitor, &monitorInfo) != FALSE) {
            RECT const& work = monitorInfo.rcWork;
            // rcWork is already physical pixels, so the vertical offset is a plain
            // percentage of the work area; scaling it by dpi again would double-apply it.
            const int workWidth = work.right - work.left;
            const int workHeight = work.bottom - work.top;
            const int centreX = work.left + workWidth / 2;
            const int y = work.top + MulDiv(workHeight, LauncherVerticalOffsetPercent, 100);
            // This is the only place the surface is placed, and the only place its anchor moves.
            // Every later resize derives from these two numbers, so guide 3.1 -- the pill keeps one
            // vertical baseline and one horizontal centre through every state -- holds by
            // construction rather than because each caller remembered to re-centre.  The anchor is
            // the centre of the work area, not the centre of the window that is about to be written:
            // the left edge the window gets is the compact left edge (see AnchorLeft), so the box
            // grows to the right when the preview column opens instead of sliding sideways.
            int compactWidth = 0;
            int compactHeight = 0;
            CompactWindowSize(windowHandle, dpi, compactWidth, compactHeight);
            const int x = AnchorLeft(centreX, width, compactWidth, work);
            implementation->anchorCentreX = centreX;
            implementation->anchorTop = y;
            SetWindowPos(windowHandle, HWND_TOPMOST, x, y, width, height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW);
            ApplyLauncherRegion();
        }
        implementation->currentHeightDp = initialContentDp;
        implementation->targetHeightDp = initialContentDp;
        implementation->revealFromDp = initialContentDp;
        // One session per show: the committed height is already the shape on screen, so a parked
        // fold and a finished-answer flag from the last show must not survive into this one.
        implementation->pendingRefitDp = 0;
        implementation->lastBatchFinal = false;
        if (implementation->refitTimer) {
            implementation->refitTimer.Stop();
        }
        ShowWindow(windowHandle, SW_SHOW);
        SetForegroundWindow(windowHandle);
        // Visible now, so the scale above is no longer an estimate.  Rebuild the rectangle from
        // dp at the dpi Windows actually reports; when the two agree the pixel rectangle is
        // unchanged and ApplyWindowHeight returns without touching the window at all.
        ApplyWindowHeight(initialContentDp);
        SearchBox().Focus(FocusState::Keyboard);
        // Guide 5.2/10.1: on invoke the retained query is either selected, so the first character
        // replaces it, or cleared, so the box opens empty with the caret at the start.
        if (implementation->selectAllOnInvoke) {
            SearchBox().SelectAll();
        }
        else {
            SearchBox().Select(0, 0);
        }
        // 4: "shown" is the activation call and "painted" is the next composition frame.
        omni::diag::LatencyLog::Instance().MarkShown(implementation->showTraceId);
        AttachPaintProbe(implementation->showTraceId);
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->launcherVisible = true;
            implementation->pointerPosition = {};
            implementation->hasPointerPosition = false;
        }
        SetWindowFocused(true);
        if (SearchBox().Text().empty()) {
            // 7.1: an empty box on show means "start over", never "replay the last list".
            if (implementation->refineTimer) {
                implementation->refineTimer.Stop();
            }
            implementation->lastDispatchedQuery.clear();
            {
                std::lock_guard lock{ implementation->mutex };
                implementation->pendingQuery.clear();
                ++implementation->searchGeneration;
                implementation->hits.clear();
                ResetVisibleOrderLocked();
            }
        RequestCancel();
            ClearResults();
        }
        else {
            UpdateResultGeometry(false);
        }
        RefreshStatus();
    }

    // Everything keeps one fixed window and replaces the list inside it, which is why it never
    // looks undecided.  This launcher has two shapes, so it resizes at the shape changes; in
    // between them insights::DecideLauncherHeight keeps the card still.  Growth is immediate -- a
    // card must never hide the rows it already has -- and a fold waits for a final batch plus a
    // pause in the input, which is what makes the height monotone across a typing burst.
    void MainWindow::ApplyLauncherHeight(int naturalHeightDp, bool animate)
    {
        if (!implementation) {
            return;
        }
        // The slack band is what stops a status row or a dp of batch arithmetic from resizing the card.
        // A released preview column is neither of those: on a text snippet the fold it asks for is
        // smaller than one row, so without this the card would keep the height the column was owed.
        const insights::LauncherHeightPolicy policy{ LauncherIdleHeightDp, MaxSurfaceHeightDp(),
            implementation->releasingPreviewBody ? 0 : GeometryRefitSlackDp };
        // The committed height is the one the window already asked for, which AdjustWindowBounds
        // is the only writer of, so the policy can never be reasoning about a height that drifted
        // away from the rectangle on screen.
        const insights::LauncherHeightDecision decision = insights::DecideLauncherHeight(policy,
            naturalHeightDp, implementation->targetHeightDp, implementation->lastBatchFinal);
        // Whatever the outcome, this request supersedes the fold parked by an earlier one.
        if (implementation->refitTimer) {
            implementation->refitTimer.Stop();
        }
        implementation->pendingRefitDp = 0;
        switch (decision.action) {
        case insights::LauncherHeightAction::ApplyIdle:
            // Back to the pill.  A shape change, mandated by the design authority, so it never
            // waits for a pause.
            AdjustWindowBounds(LauncherIdleHeightDp, false);
            return;
        case insights::LauncherHeightAction::Apply:
            AdjustWindowBounds(decision.heightDp, animate);
            return;
        case insights::LauncherHeightAction::Defer:
            implementation->pendingRefitDp = decision.heightDp;
            if (implementation->refitTimer) {
                implementation->refitTimer.Start();
            }
            return;
        case insights::LauncherHeightAction::None:
        default:
            return;
        }
    }

    // Records how long the UI thread actually went between two beats.  Absent beats mean the thread
    // was inside something; beats with a queued callback outstanding mean the dispatcher had work and
    // did not take it.  Only a gap is written, so an idle launcher logs nothing.
    void MainWindow::RecordUiBeat()
    {
        if (!implementation || !omni::diag::LatencyLog::Instance().Enabled()) {
            return;
        }
        const auto now = std::chrono::steady_clock::now();
        const auto gapMs = std::chrono::duration_cast<std::chrono::milliseconds>(
            now - implementation->lastBeat).count();
        implementation->lastBeat = now;
        if (gapMs >= UiBeatReportMs) {
            auto& log = omni::diag::LatencyLog::Instance();
            log.Phase("ui.beat",
                std::chrono::milliseconds{ gapMs },
                static_cast<std::uint64_t>(std::max(0,
                    implementation->queuedCallbacks.load(std::memory_order_relaxed))));
            // Which kind of gap this was.  Windows coalesces the timers of a window that is neither
            // in the foreground nor visible, and a beat that is late for that reason is not a UI
            // thread that was stuck -- the distinction is the difference between a bug worth chasing
            // and the operating system doing what it does.  bit0 in the foreground, bit1 visible.
            const auto handle = implementation->windowHandle;
            log.Phase("ui.beat.fg", std::chrono::milliseconds{ gapMs },
                (handle != nullptr && GetForegroundWindow() == handle ? 1ULL : 0ULL)
                | (handle != nullptr && IsWindowVisible(handle) ? 2ULL : 0ULL));
        }
    }

    void MainWindow::RefitLauncherHeight()
    {
        if (!implementation) {
            return;
        }
        const int pending = implementation->pendingRefitDp;
        implementation->pendingRefitDp = 0;
        if (pending <= LauncherIdleHeightDp || pending >= implementation->targetHeightDp) {
            return;
        }
        // Input that arrived during the pause re-committed the window through ApplyLauncherHeight,
        // so the fold only ever fires against the height this window is still holding.
        AdjustWindowBounds(pending, false);
    }

    // The launcher's one height request (guide 2.4.3 names WindowHost as the only writer).  Bookkeeping
    // happens here; the window manager is billed only by CommitLauncherBounds below.
    void MainWindow::AdjustWindowBounds(int heightDp, bool animate)
    {
        if (!implementation || implementation->windowHandle == nullptr) {
            return;
        }
        const int target = std::max(LauncherIdleHeightDp, std::min(heightDp, MaxSurfaceHeightDp()));
        // Anything taller than the pill is a card, and only a card may wear the card chrome, so the
        // shape follows the height instead of being tracked separately.
        SetLauncherChrome(target > LauncherIdleHeightDp);
        // Guide 2.4.6: during a burst of typing or filter switching the content moves and the native
        // window does not.  A fold that is not a shape change waits out GeometryHoldMs, because every
        // commit is a SetWindowPos plus a full-window SetWindowRgn -- tens of milliseconds of UI thread
        // that used to be paid again for every frame of a burst.  Three things are never parked: growth
        // (2.4.5 forbids a card hiding rows it already has), entering or leaving the pill (the design
        // authority mandates those immediately), and a preview demand the user has just withdrawn.
        const bool shapeChange = target <= LauncherIdleHeightDp
            || implementation->currentHeightDp <= LauncherIdleHeightDp;
        const bool growing = target > implementation->currentHeightDp;
        const bool revealRunning = implementation->revealTimer != nullptr
            && implementation->revealTimer.IsRunning();
        if (!animate && !shapeChange && (!growing || !revealRunning)
            && !implementation->releasingPreviewBody && !implementation->flushingParkedHeight
            && implementation->geometryHoldTimer != nullptr) {
            const bool firstFold = implementation->parkedHeightDp == 0;
            implementation->parkedHeightDp = target;
            const auto now = std::chrono::steady_clock::now();
            if (firstFold) {
                implementation->parkedSince = now;
            }
            const auto ageMs = static_cast<int>(
                std::chrono::duration_cast<std::chrono::milliseconds>(
                    now - implementation->parkedSince).count());
            const int remainingMs = GeometryHoldMaxMs - ageMs;
            implementation->geometryHoldTimer.Stop();
            if (remainingMs <= 0) {
                FlushParkedLauncherHeight();
                return;
            }
            // Re-armed against the age, not the full pause: a burst that never stops must still commit
            // the card it now owes, so the wait shrinks towards zero as the park gets older.
            implementation->geometryHoldTimer.Interval(std::chrono::milliseconds{
                std::min(growing ? GeometryMergeMs : GeometryHoldMs, remainingMs) });
            implementation->geometryHoldTimer.Start();
            return;
        }
        // Whatever this commit is, it supersedes the fold the hold was still sitting on.
        implementation->parkedHeightDp = 0;
        if (implementation->geometryHoldTimer != nullptr) {
            implementation->geometryHoldTimer.Stop();
        }
        CommitLauncherBounds(target, animate);
    }

    // The parked fold, finally committed.  It goes straight to the window instead of asking
    // insights::DecideLauncherHeight again: the policy reads targetHeightDp as "the height already
    // committed", and by the time the hold expires that number IS the parked fold, so a second decision
    // would conclude that the card already has what it is being asked for and do nothing.
    void MainWindow::FlushParkedLauncherHeight()
    {
        if (!implementation) {
            return;
        }
        const int parked = implementation->parkedHeightDp;
        implementation->parkedHeightDp = 0;
        if (parked <= 0) {
            return;
        }
        if (implementation->geometryHoldTimer != nullptr) {
            implementation->geometryHoldTimer.Stop();
        }
        const RestoreFlag restore{ implementation->flushingParkedHeight };
        implementation->flushingParkedHeight = true;
        CommitLauncherBounds(parked, false);
    }

    void MainWindow::CommitLauncherBounds(int target, bool animate)
    {
        if (!implementation || implementation->windowHandle == nullptr) {
            return;
        }
        // The committed height and the height someone has asked for are now two different facts: a
        // merged geometry request is parked for a frame, and during that frame the policy must still
        // believe the card is the height the window actually is.  Recording a parked ask as though it
        // were committed made DecideLauncherHeight answer "it already has that" and swallow the
        // growth, so the number is written here, by the only function that puts it on screen.
        implementation->targetHeightDp = target;
        // A reveal that is already running keeps its clock and simply re-aims at the new height.
        // Restarting the ramp from wherever the first one had got to is a visible re-acceleration,
        // and during a streamed answer that is the ordinary case rather than the edge.
        if (implementation->revealTimer != nullptr
            && implementation->revealTimer.IsRunning()
            && target > implementation->currentHeightDp) {
            return;
        }
        // Only growth animates; shrinking has to be immediate so the launcher can
        // never cover the caret while the user is still typing.
        const bool canAnimate = animate
            && !implementation->reducedMotion
            && !SystemDisablesAnimations()
            && implementation->revealTimer != nullptr
            && implementation->currentHeightDp > 0
            && target > implementation->currentHeightDp;
        if (!canAnimate) {
            if (implementation->revealTimer) {
                implementation->revealTimer.Stop();
            }
            implementation->revealFromDp = target;
            implementation->revealClipPx = 0;
            ApplyWindowHeight(target);
            return;
        }
        implementation->revealFromDp = implementation->currentHeightDp;
        implementation->revealStarted = std::chrono::steady_clock::now();
        const UINT dpi = GetDpiForWindow(implementation->windowHandle);
        implementation->revealClipPx = MulDiv(implementation->revealFromDp,
            dpi == 0 ? 96 : static_cast<int>(dpi), 96);
        // One rectangle for the whole ramp.  The card opens to its target height in a single window
        // call and the clip does the moving afterwards, so the animation pays one layout pass
        // instead of one per frame; at the first frame the clip is exactly where the window was, so
        // the taller rectangle costs nothing a person can see.
        implementation->revealTimer.Stop();
        ApplyWindowHeight(target);
        implementation->revealTimer.Start();
    }

    // Guide 9.2: the tray's "open full search" enters S4 on this same surface.  A surface that is
    // already on screen changes mode -- the user can see the compact state, so Esc may fold into it;
    // a hidden one is placed directly in the expanded state, where Esc hides (guide 2.6).
    void MainWindow::ShowLauncherExpanded()
    {
        if (!implementation) {
            return;
        }
        if (implementation->windowHandle != nullptr && IsWindowVisible(implementation->windowHandle)) {
            SetExpandedBrowse(true);
            return;
        }
        implementation->openExpandedRequested = true;
        ShowLauncher();
    }

    void MainWindow::HideLauncher()
    {
        if (!implementation) {
            return;
        }
        // 4: the hide trace starts before any teardown so the measured hotkey-to-hidden
        // cost covers the whole HideLauncher path, mirroring how ShowLauncher begins its trace.
        const std::uint64_t hideTrace = omni::diag::LatencyLog::Instance().BeginTrace(
            omni::diag::TraceKind::Hide);
        // 27: the preview belongs to the visible launcher; hiding drops it and releases the bitmap.
        ClearPreview();
        // 27/45: nothing may keep firing while the launcher is hidden, so every timer is
        // stopped and every transient hover/announcement intent is dropped.
        if (implementation->debounceTimer) {
            implementation->debounceTimer.Stop();
        }
        if (implementation->refineTimer) {
            implementation->refineTimer.Stop();
        }
        implementation->lastDispatchedQuery.clear();
        implementation->lastInputAt = {};
        if (implementation->busyTimer) {
            implementation->busyTimer.Stop();
        }
        if (implementation->hoverTimer) {
            implementation->hoverTimer.Stop();
        }
        if (implementation->collapseTimer) {
            implementation->collapseTimer.Stop();
        }
        if (implementation->scrollSettleTimer) {
            implementation->scrollSettleTimer.Stop();
        }
        if (implementation->announceTimer) {
            implementation->announceTimer.Stop();
        }
        if (implementation->revealTimer) {
            implementation->revealTimer.Stop();
        }
        implementation->revealClipPx = 0;
        if (implementation->refitTimer) {
            implementation->refitTimer.Stop();
        }
        implementation->pendingRefitDp = 0;
        implementation->pointerButtonDown = false;
        implementation->pendingChevronId = 0;
        implementation->pendingAnnouncement.clear();
        AbortDuplicateHover();
        // 9: an in-flight query has to stop consuming daemon resources once hidden.
        RequestCancel();
        SetWindowFocused(false);
        DetachPaintProbe();
        if (implementation->windowHandle != nullptr) {
            // Hiding an owner does not hide the windows it owns, so the halo goes with the launcher.
                ShowWindow(implementation->windowHandle, SW_HIDE);
        }
        omni::diag::LatencyLog::Instance().MarkShown(hideTrace);
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->launcherVisible = false;
            implementation->hoverObjectId = 0;
            ++implementation->statusGeneration;
        }
        implementation->signal.notify_all();
    }

    void MainWindow::AttachPaintProbe(std::uint64_t traceId)
    {
        // 4: the paint number needs exactly one composition callback, and only while the
        // opt-in diagnostics log is enabled; the handler removes itself once it has fired.
        if (!implementation || traceId == 0 || !omni::diag::LatencyLog::Instance().Enabled()
            || implementation->paintProbeAttached) {
            return;
        }
        implementation->paintProbeToken =
            Microsoft::UI::Xaml::Media::CompositionTarget::Rendering([this, traceId](auto const&, auto const&)
            {
                omni::diag::LatencyLog::Instance().MarkPainted(traceId);
                DetachPaintProbe();
            });
        implementation->paintProbeAttached = true;
    }

    void MainWindow::DetachPaintProbe()
    {
        // 30.1: the paint probe only exists while one show trace is open, so the launcher
        // never keeps a per-frame callback alive and never redraws just for diagnostics.
        if (!implementation || !implementation->paintProbeAttached) {
            return;
        }
        Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(implementation->paintProbeToken);
        implementation->paintProbeToken = {};
        implementation->paintProbeAttached = false;
    }

    void MainWindow::ShowSettings()
    {
        if (implementation->settingsWindow != nullptr) {
            implementation->settingsWindow.Activate();
            return;
        }

        auto settings = winrt::make<SettingsWindow>();
        settings.PreferencesChanged([weak = get_weak()](auto const&, auto const&)
        {
            if (auto window = weak.get()) {
                window->ApplyPreferences();
            }
        });
        // A WinUI 3 Window must not lose its last strong reference inside its own Closed
        // dispatch: Microsoft.UI.Xaml.dll is still unwinding that window, and releasing it
        // here faulted the whole process (0xC0000005 in Microsoft.UI.Xaml.dll, reproducible
        // on every close of the settings window).  The handler therefore keeps one strong
        // reference of its own for the remainder of the dispatch and hands it to a dispatcher
        // frame that drops it one turn later.  The capture is a weak reference, so a settings
        // window that outlives the launcher can never write through a dead MainWindow.
        settings.Closed([weak = get_weak()](IInspectable const& sender,
            IInspectable const&)
        {
            auto const self = weak.get();
            if (!self || !self->implementation) {
                return;
            }
            const auto dispatcher = self->implementation->dispatcher;
            Microsoft::UI::Xaml::Window grave = sender.as<Microsoft::UI::Xaml::Window>();
            self->implementation->settingsWindow = nullptr;
            const bool deferred = dispatcher.TryEnqueue(
                [grave = std::move(grave)]() mutable { grave = nullptr; });
            if (!deferred) {
                grave = nullptr;
            }
        });
        implementation->settingsWindow = settings;
        settings.Activate();
        settings.AppWindow().ResizeClient(Windows::Graphics::SizeInt32{ 860, 680 });
        winrt::get_self<implementation::SettingsWindow>(settings)->BeginLoad();
    }

    void MainWindow::ShowTrayMenu()
    {
        if (!implementation) {
            return;
        }
        const HWND windowHandle = implementation->windowHandle;
        if (windowHandle == nullptr) {
            return;
        }
        bool paused = false;
        {
            std::lock_guard lock{ implementation->mutex };
            paused = implementation->indexPaused;
        }
        HMENU menu = CreatePopupMenu();
        if (menu == nullptr) {
            return;
        }
        // 84: the tray is the only control surface available while the launcher is hidden.
        AppendMenuW(menu, MF_STRING, TrayShow, L"搜索");
        // Guide 9.2: the expanded browsing mode is reachable from the tray as well as by Ctrl+Enter.
        AppendMenuW(menu, MF_STRING, TrayExpanded, L"打开完整搜索");
        AppendMenuW(menu, MF_STRING, TraySettings, L"设置");
        AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
        AppendMenuW(menu, MF_STRING, TrayToggleIndexing, paused ? L"继续索引" : L"暂停索引");
        AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
        AppendMenuW(menu, MF_STRING, TrayExit, L"退出 OmniRepere GUI");
        POINT cursor{};
        if (GetCursorPos(&cursor) == FALSE) {
            RECT windowRect{};
            GetWindowRect(windowHandle, &windowRect);
            cursor.x = windowRect.left;
            cursor.y = windowRect.top;
        }
        // The popup has to own the foreground so a click outside dismisses it. The chosen
        // command is posted back through WM_COMMAND so ShellWindowProc stays the single
        // place where tray commands are interpreted.
        SetForegroundWindow(windowHandle);
        // Guide 12: the popup takes the foreground, which deactivates this window, and the deferred
        // focus-loss hide must not tear down the owner of the menu still on screen.  The guard ends
        // with the menu, before the command is posted, so a chosen 搜索 is not swallowed by it.
        implementation->ownMenuInFlight = true;
        const UINT command = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            cursor.x, cursor.y, windowHandle, nullptr);
        implementation->ownMenuInFlight = false;
        DestroyMenu(menu);
        PostMessageW(windowHandle, WM_NULL, 0, 0);
        if (command == 0) {
            return;
        }
        PostMessageW(windowHandle, WM_COMMAND, MAKEWPARAM(command, 0), 0);
    }

    template <>
    void MainWindowT<MainWindow>::InitializeComponent()
    {
        if (!_contentLoaded) {
            _contentLoaded = true;
            const winrt::Windows::Foundation::Uri resourceLocator{ L"ms-appx:///MainWindow.xaml" };
            Microsoft::UI::Xaml::Application::LoadComponent(
                *this, resourceLocator, Microsoft::UI::Xaml::Controls::Primitives::ComponentResourceLocation::Application);
        }
    }

    template <>
    void MainWindowT<MainWindow>::Connect(std::int32_t, IInspectable const& target)
    {
        auto element = target.try_as<Microsoft::UI::Xaml::FrameworkElement>();
        if (!element) {
            return;
        }
        auto self = static_cast<MainWindow*>(this);
        const winrt::hstring name = element.Name();
        if (std::find(self->connectedNames.begin(), self->connectedNames.end(), name.c_str())
            != self->connectedNames.end()) {
            return;
        }
        self->connectedNames.emplace_back(name.c_str());
        if (name == L"RootGrid") {
            RootGrid(target.as<Microsoft::UI::Xaml::Controls::Grid>());
            RootGrid().KeyDown({ self, &MainWindow::OnRootKeyDown });
            RootGrid().PreviewKeyDown({ self, &MainWindow::OnLauncherPreviewKeyDown });
        }
        else if (name == L"SearchBox") {
            SearchBox(target.as<Microsoft::UI::Xaml::Controls::TextBox>());
            SearchBox().TextChanged({ self, &MainWindow::OnSearchTextChanged });
            SearchBox().KeyDown({ self, &MainWindow::OnSearchKeyDown });
        }
        else if (name == L"LauncherSurface") {
            LauncherSurface(target.as<Microsoft::UI::Xaml::Controls::Grid>());
        }
        else if (name == L"PillHost") {
            PillHost(target.as<Microsoft::UI::Xaml::Controls::Grid>());
        }
        else if (name == L"ResultHeader") {
            ResultHeader(target.as<Microsoft::UI::Xaml::Controls::Grid>());
        }
        else if (name == L"FilterPanel") {
            FilterPanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
        }
        else if (name == L"StatusText") {
            StatusText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"ResultList") {
            ResultList(target.as<Microsoft::UI::Xaml::Controls::ListView>());
            ResultList().KeyDown({ self, &MainWindow::OnResultKeyDown });
            ResultList().SelectionChanged({ self, &MainWindow::OnResultSelectionChanged });
            ResultList().DoubleTapped({ self, &MainWindow::OnResultActivated });
            ResultList().RightTapped({ self, &MainWindow::OnResultRightTapped });
            ResultList().ContainerContentChanging({ self, &MainWindow::OnResultContainerChanging });
            ResultList().PointerMoved({ self, &MainWindow::OnResultPointerMoved });
            ResultList().PointerPressed({ self, &MainWindow::OnResultPointerPressed });
            ResultList().PointerReleased({ self, &MainWindow::OnResultPointerReleased });
            ResultList().PointerWheelChanged({ self, &MainWindow::OnResultPointerWheelChanged });
            ResultList().PointerExited({ self, &MainWindow::OnResultPointerExited });
        }
        else if (name == L"DetailsPanel") {
            DetailsPanel(target.as<Microsoft::UI::Xaml::Controls::Border>());
        }
        else if (name == L"ResultsCard") {
            ResultsCard(target.as<Microsoft::UI::Xaml::Controls::Border>());
        }
        else if (name == L"DetailsIcon") {
            DetailsIcon(target.as<Microsoft::UI::Xaml::Controls::FontIcon>());
        }
        else if (name == L"DetailsChip") {
            DetailsChip(target.as<Microsoft::UI::Xaml::Controls::Border>());
        }
        else if (name == L"DetailsShellIcon") {
            DetailsShellIcon(target.as<Microsoft::UI::Xaml::Controls::Image>());
        }
        else if (name == L"PreviewBox") {
            PreviewBox(target.as<Microsoft::UI::Xaml::Controls::Border>());
        }
        else if (name == L"DetailsPreviewScroll") {
            DetailsPreviewScroll(target.as<Microsoft::UI::Xaml::Controls::ScrollViewer>());
        }
        else if (name == L"DetailsPreviewImage") {
            DetailsPreviewImage(target.as<Microsoft::UI::Xaml::Controls::Image>());
        }
        else if (name == L"DetailsTitle" || name == L"DetailsSubtitle"
            || name == L"DetailsPreview" || name == L"DetailsPathText"
            || name == L"DetailsModifiedText" || name == L"DetailsSizeText"
            || name == L"DetailsTypeText" || name == L"DetailsMediaLabel"
            || name == L"DetailsStatusLabel" || name == L"DetailsMediaText"
            || name == L"DetailsStatusText") {
            auto textBlock = target.as<Microsoft::UI::Xaml::Controls::TextBlock>();
            if (name == L"DetailsTitle") {
                DetailsTitle(textBlock);
            }
            else if (name == L"DetailsSubtitle") {
                DetailsSubtitle(textBlock);
            }
            else if (name == L"DetailsPreview") {
                DetailsPreview(textBlock);
            }
            else if (name == L"DetailsPathText") {
                DetailsPathText(textBlock);
            }
            else if (name == L"DetailsModifiedText") {
                DetailsModifiedText(textBlock);
            }
            else if (name == L"DetailsSizeText") {
                DetailsSizeText(textBlock);
            }
            else if (name == L"DetailsTypeText") {
                DetailsTypeText(textBlock);
            }
            else if (name == L"DetailsMediaLabel") {
                DetailsMediaLabel(textBlock);
            }
            else if (name == L"DetailsStatusLabel") {
                DetailsStatusLabel(textBlock);
            }
            else if (name == L"DetailsMediaText") {
                DetailsMediaText(textBlock);
            }
            else {
                DetailsStatusText(textBlock);
            }
        }
        else if (name == L"DetailsOpenButton" || name == L"DetailsRevealButton") {
            auto button = target.as<Microsoft::UI::Xaml::Controls::Button>();
            if (name == L"DetailsOpenButton") {
                DetailsOpenButton(button);
                button.Click({ self, &MainWindow::OnDetailsOpenClicked });
            }
            else {
                DetailsRevealButton(button);
                button.Click({ self, &MainWindow::OnDetailsRevealClicked });
            }
        }
        else if (name == L"AllFilter" || name == L"DocumentFilter" || name == L"ImageFilter"
            || name == L"VideoFilter" || name == L"AudioFilter" || name == L"OtherFilter") {
            auto button = target.as<Microsoft::UI::Xaml::Controls::Primitives::ToggleButton>();
            if (name == L"AllFilter") {
                AllFilter(button);
            }
            else if (name == L"DocumentFilter") {
                DocumentFilter(button);
            }
            else if (name == L"ImageFilter") {
                ImageFilter(button);
            }
            else if (name == L"VideoFilter") {
                VideoFilter(button);
            }
            else if (name == L"AudioFilter") {
                AudioFilter(button);
            }
            else {
                OtherFilter(button);
            }
            button.Click({ self, &MainWindow::OnFilterChanged });
            button.KeyDown({ self, &MainWindow::OnFilterKeyDown });
        }
        else if (name == L"PreviewToggle") {
            PreviewToggle(target.as<Microsoft::UI::Xaml::Controls::CheckBox>());
            PreviewToggle().Checked({ self, &MainWindow::OnPreviewToggleChanged });
            PreviewToggle().Unchecked({ self, &MainWindow::OnPreviewToggleChanged });
        }
        else if (name == L"StatusPanel") {
            StatusPanel(target.as<Microsoft::UI::Xaml::Controls::Grid>());
        }
        else if (name == L"BusyText") {
            BusyText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"LiveRegion") {
            LiveRegion(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"ResultsHost") {
            ResultsHost(target.as<Microsoft::UI::Xaml::Controls::Grid>());
        }
        else if (name == L"NoMatchPanel") {
            NoMatchPanel(target.as<Microsoft::UI::Xaml::Controls::StackPanel>());
        }
        else if (name == L"NoMatchText") {
            NoMatchText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
    }

    template <>
    void MainWindowT<MainWindow>::DisconnectUnloadedObject(std::int32_t)
    {
        throw winrt::hresult_invalid_argument{ L"No unloadable objects to disconnect." };
    }

    template <>
    void MainWindowT<MainWindow>::UnloadObject(Microsoft::UI::Xaml::DependencyObject const&)
    {
        throw winrt::hresult_invalid_argument{ L"No unloadable objects." };
    }

    template <>
    Microsoft::UI::Xaml::Markup::IComponentConnector MainWindowT<MainWindow>::GetBindingConnector(
        std::int32_t, IInspectable const&)
    {
        return nullptr;
    }
}
