#include "pch.h"
#include "MainWindow.h"
#include "MainWindow.g.cpp"
#include "ipc/SearchClient.h"
#include "ipc/SearchCancellation.h"
#include "ipc/ProtocolContract.h"
#include "insights/TypeFilter.h"
#include "ipc/Diagnostics.h"
#include "ipc/CrashGuard.h"
#include "BackgroundService.h"
#include "insights/Insights.h"
#include "insights/Hotkey.h"
#include "insights/Appearance.h"
#include "insights/DuplicatePresentation.h"
#include "insights/DuplicateExpansionCache.h"
#include "insights/DuplicateExpansionCensus.h"
#include "insights/KindGlyph.h"
#include "insights/KeyState.h"
#include "insights/LaunchStatus.h"
#include "insights/LauncherGeometry.h"
#include "insights/LauncherLayout.h"
#include "insights/LauncherSession.h"
#include "insights/FileMeta.h"
#include "insights/Preferences.h"
#include "insights/PreviewCache.h"
#include "insights/PdfPageRender.h"
#include "insights/ResultContextMenu.h"
#include "insights/ResultDedupe.h"
#include "insights/SearchMatchHighlight.h"
#include "insights/ResultRowNavigation.h"
#include "insights/RenderPacing.h"
#include "insights/RowReconcile.h"
#include "insights/MenuAnchor.h"
#include "insights/Marquee.h"
#include "SettingsWindow.h"
#include "platform/ShellCapabilities.h"
#include "platform/NativeResultMenu.h"
#include "platform/MonitorDpi.h"
#include "platform/ShellIcons.h"
#include "resource.h"
#include <shlobj.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Microsoft.UI.Xaml.Shapes.h>
#include <winrt/Windows.UI.Text.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.Foundation.Collections.h>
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
#include <cstdlib>
#include <fstream>
#include <optional>
#include <unordered_map>
#include <unordered_set>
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
        // Temporary diagnostic switch for the group-affordance investigation.  The environment is
        // read once, so a normal run pays one guarded check and never creates a file: the previous
        // version opened gui-affordance-trace.log unconditionally and wrote into the working
        // directory of every launch, which is not acceptable in a shipped launcher.
        bool AffordanceTraceEnabled() noexcept
        {
            static bool const enabled = []
            {
                // _dupenv_s instead of std::getenv: the project builds with deprecation warnings
                // as errors, and the CRT flags getenv as unsafe.  The allocation is freed here.
                char* value = nullptr;
                std::size_t length = 0;
                if (_dupenv_s(&value, &length, "OMNI_GUI_TRACE") != 0) {
                    return false;
                }
                const bool present = value != nullptr;
                std::free(value);
                return present;
            }();
            return enabled;
        }

        void TraceAffordance(char const* const what) noexcept
        {
            if (!AffordanceTraceEnabled()) {
                return;
            }
            try {
                std::ofstream out{"gui-affordance-trace.log", std::ios::app};
                out << what << '\n';
            }
            catch (...) {
            }
        }
    }

    namespace
    {
        // A hand-written connector field stays empty when the XAML runtime never raises Connect,
        // and calling a method on an empty projected object is an access violation rather than an
        // exception.  This helper keeps a missing field from taking the process down.
        template <typename Element>
        void SetElementVisibility(Element const& element, Visibility value)
        {
            if (element) {
                element.Visibility(value);
            }
        }

        constexpr UINT TrayCallbackMessage = WM_APP + 1;
        constexpr UINT_PTR HotkeyId = 1;
        // The one glyph the display layer draws for a folder hit (insights/KindGlyph.cpp).  A
        // repaint sweep only has the row properties, not the SearchHit, so this literal is how a
        // folder row is recognised as a directory without adding a field to the projection.
        constexpr wchar_t FolderGlyph[] = L"\uE8D5";

        // Pure: the shell icon cache key for one row.  A folder hit carries kind "folder" and may
        // arrive without a trailing separator, which NormalizeShellIconKey cannot see, so the
        // caller's directory fact wins over the path shape.  A refused key leaves the row on the
        // coloured chip, exactly as before.
        bool ResolveShellIconKey(
            std::wstring const& path,
            bool directory,
            std::wstring& key)
        {
            if (directory) {
                key.assign(platform::ShellIconDirectoryKey);
                return true;
            }
            return platform::NormalizeShellIconKey(path, key);
        }

        // PR-5.4: paint one document answer with typographic hierarchy instead of a single flat
        // paragraph.  Status, notice and footer are smaller and italic; a locator the engine proved
        // is semibold and sits on its own line, and pieces are separated by one blank line.  The
        // control stays the TextBlock the XAML declares, so the scroll extent the card measures is
        // the same value it measured before, and every string was already bounded by
        // BuildDocumentPreviewView rather than by this painter.
        //
        // The result rows paint an exact hit red and a fuzzy near-miss blue; the passage uses the
        // same rule so a reader can see why the answer surfaced.  A Run carries no Background, so
        // a hit is marked with colour plus SemiBold, and the body is split into Runs rather than
        // handed over as one string.  Spans arrive grouped (all exact, then all similar) and the
        // matcher truncates its scan to MaxHighlightTextUnits, so they are sorted and clipped here
        // before any Run is built; the span cap keeps one passage from exploding into thousands of
        // inlines on the UI thread.
        constexpr std::size_t MaxPreviewHighlightSpans = 24;

        // v40 (A2): the engine hands back match spans as UTF-8 byte ranges inside the evidence
        // snippet, because that is what the wire carries.  A WinUI Run indexes UTF-16 code
        // units, and one astral character is 4 bytes but 2 units, so casting a byte offset to a
        // unit index paints the wrong glyph on every row past a non-BMP character.  This walks
        // the decoded snippet once and returns unit ranges; a boundary inside a multi-byte
        // sequence keeps pointing at the last completed character, and a range whose end is not
        // on a character boundary is refused rather than allowed to cut a surrogate pair.
        std::vector<std::pair<std::size_t, std::size_t>> Utf8SpansToUtf16(
            std::wstring const& text,
            std::vector<std::pair<std::uint32_t, std::uint32_t>> const& spans)
        {
            std::vector<std::pair<std::size_t, std::size_t>> converted;
            if (spans.empty() || text.empty()) {
                return converted;
            }
            std::vector<std::size_t> boundaries;
            boundaries.reserve(text.size() * 3u + 1u);
            boundaries.push_back(0);
            std::size_t utf16 = 0;
            for (std::size_t index = 0; index < text.size();) {
                const wchar_t first = text[index];
                std::size_t units = 1;
                std::size_t bytes = 1;
                if (first >= 0xD800 && first <= 0xDBFF && index + 1 < text.size()
                    && text[index + 1] >= 0xDC00 && text[index + 1] <= 0xDFFF) {
                    units = 2;
                    bytes = 4;
                }
                else {
                    const auto code = static_cast<std::uint32_t>(first);
                    bytes = code <= 0x7Fu ? 1u : code <= 0x7FFu ? 2u : 3u;
                }
                for (std::size_t inner = 1; inner < bytes; ++inner) {
                    boundaries.push_back(utf16);
                }
                utf16 += units;
                boundaries.push_back(utf16);
                index += units;
            }
            const std::size_t byteUnits = boundaries.size() - 1u;
            for (std::pair<std::uint32_t, std::uint32_t> const& span : spans) {
                if (converted.size() >= MaxPreviewHighlightSpans) {
                    break;
                }
                const std::size_t start = span.first;
                const std::size_t end = span.second;
                if (start >= end || end > byteUnits) {
                    continue;
                }
                // An end boundary that sits inside a multi-byte character resolves to the same
                // unit as its start; that is a malformed span and painting it would be a
                // guess, so it is dropped.
                if (boundaries[end] <= boundaries[start]) {
                    continue;
                }
                converted.emplace_back(boundaries[start], boundaries[end]);
            }
            return converted;
        }

        void PaintDocumentPreview(TextBlock const& block, insights::DocumentPreviewView const& view,
            Media::SolidColorBrush const& labelBrush, Media::SolidColorBrush const& toneBrush,
            std::wstring_view query,
            std::vector<std::pair<std::uint32_t, std::uint32_t>> const& serverSpans,
            std::wstring const& evidenceSnippet, Media::SolidColorBrush const& exactBrush,
            Media::SolidColorBrush const& similarBrush)
        {
            auto inlines = block.Inlines();
            inlines.Clear();
            auto const appendBreak = [&inlines] { inlines.Append(Documents::LineBreak{}); };
            auto const appendTone = [&inlines, &toneBrush](std::wstring const& text) {
                Documents::Run run;
                run.Text(winrt::hstring{ text });
                run.FontSize(12.5);
                run.FontStyle(Windows::UI::Text::FontStyle::Italic);
                run.Foreground(toneBrush);
                inlines.Append(run);
            };
            // One contiguous slice of the passage.  A false `matched` means plain body text;
            // otherwise the slice is a hit and gets the red/blue foreground plus the weight that
            // stays legible in a screenshot without a background wash behind it.
            auto const appendSlice = [&inlines](std::wstring const& text, std::size_t start,
                                          std::size_t length,
                                          Media::SolidColorBrush const& matchBrush,
                                          bool matched) {
                if (length == 0) {
                    return;
                }
                Documents::Run run;
                run.Text(winrt::hstring{ text.substr(start, length) });
                if (matched) {
                    run.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
                    run.Foreground(matchBrush);
                }
                inlines.Append(run);
            };
            std::vector<omni::insights::MatchHighlightSpan> serverSpans16;
            for (std::pair<std::size_t, std::size_t> const& unitSpan :
                Utf8SpansToUtf16(evidenceSnippet, serverSpans)) {
                serverSpans16.push_back(omni::insights::MatchHighlightSpan{
                    static_cast<std::int32_t>(unitSpan.first),
                    static_cast<std::int32_t>(unitSpan.second - unitSpan.first),
                    omni::insights::MatchHighlightKind::Exact });
            }
            auto const appendBody = [&appendSlice, &query, &exactBrush, &similarBrush,
                                     &serverSpans16,
                                     &evidenceSnippet](std::wstring const& text) {
                std::vector<omni::insights::MatchHighlightSpan> spans;
                // The server span belongs where the evidence snippet sits inside this piece,
                // and the painter has no idea which piece that is.  The snippet and the
                // passage are both bounded by the daemon, so a prefix match locates it; the
                // probe halves until it fits, which also survives a cropped BodyPrefix piece.
                bool serverPainted = false;
                if (!serverSpans16.empty() && !evidenceSnippet.empty() && !text.empty()) {
                    std::size_t probe = evidenceSnippet.size() < 96u
                        ? evidenceSnippet.size()
                        : 96u;
                    while (probe >= 8u) {
                        const std::size_t position = text.find(evidenceSnippet.substr(0, probe));
                        if (position != std::wstring::npos) {
                            for (omni::insights::MatchHighlightSpan span : serverSpans16) {
                                if (static_cast<std::size_t>(span.start) >= probe
                                    || static_cast<std::size_t>(span.start)
                                            + static_cast<std::size_t>(span.length) > probe) {
                                    continue;
                                }
                                span.start += static_cast<std::int32_t>(position);
                                spans.push_back(span);
                            }
                            serverPainted = !spans.empty();
                            break;
                        }
                        probe /= 2u;
                    }
                }
                if (!query.empty() && !text.empty()) {
                    // A scanned page's OCR body separates every glyph, so the preview pass is
                    // the one place a CJK needle may skip the separators (KI-2026-11-13-04).
                    // The local pass supplies the blue near-miss marks; a range it shares with
                    // a server-proven red span is skipped, because red owns the overlap.
                    std::vector<omni::insights::MatchHighlightSpan> local =
                        omni::insights::FindMatchHighlights(std::wstring_view{ text }, query,
                            true);
                    for (omni::insights::MatchHighlightSpan const& candidate : local) {
                        if (candidate.start < 0 || candidate.length <= 0) {
                            continue;
                        }
                        const std::int32_t candidateEnd = candidate.start + candidate.length;
                        if (serverPainted) {
                            bool overlaps = false;
                            for (omni::insights::MatchHighlightSpan const& proven : spans) {
                                const std::int32_t provenEnd = proven.start + proven.length;
                                if (!(candidateEnd <= proven.start || provenEnd <= candidate.start)) {
                                    overlaps = true;
                                    break;
                                }
                            }
                            if (overlaps) {
                                continue;
                            }
                        }
                        spans.push_back(candidate);
                    }
                    std::sort(spans.begin(), spans.end(),
                        [](omni::insights::MatchHighlightSpan const& left,
                            omni::insights::MatchHighlightSpan const& right) {
                            return left.start < right.start;
                        });
                }
                const std::size_t textUnits = text.size();
                std::size_t cursor = 0;
                std::size_t painted = 0;
                for (omni::insights::MatchHighlightSpan const& span : spans) {
                    if (painted >= MaxPreviewHighlightSpans) {
                        break;
                    }
                    if (span.start < 0 || span.length <= 0) {
                        continue;
                    }
                    const std::size_t start = static_cast<std::size_t>(span.start);
                    const std::size_t length = static_cast<std::size_t>(span.length);
                    if (start >= textUnits || length > textUnits - start) {
                        continue;
                    }
                    if (start < cursor) {
                        // A later span that starts inside an already painted hit would duplicate
                        // text if it were honoured; red is emitted first and owns that overlap.
                        continue;
                    }
                    appendSlice(text, cursor, start - cursor, exactBrush, false);
                    appendSlice(text, start, length,
                        span.kind == omni::insights::MatchHighlightKind::Exact ? exactBrush
                                                                               : similarBrush,
                        true);
                    cursor = start + length;
                    ++painted;
                }
                appendSlice(text, cursor, textUnits - cursor, exactBrush, false);
            };
            if (!view.status.empty()) {
                Documents::Run run;
                run.Text(winrt::hstring{ view.status });
                run.Foreground(toneBrush);
                inlines.Append(run);
                return;
            }
            if (!view.notice.empty()) {
                appendTone(view.notice);
                appendBreak();
                // The notice is a caption over the passage, not part of it: one blank line keeps the
                // evidence starting on a fresh rhythm instead of reading as a continuation.
                appendBreak();
            }
            bool first = true;
            for (insights::DocumentPreviewPiece const& piece : view.pieces) {
                if (!first) {
                    appendBreak();
                    appendBreak();
                }
                first = false;
                if (!piece.label.empty()) {
                    Documents::Run label;
                    label.Text(winrt::hstring{ piece.label });
                    label.FontSize(12.5);
                    label.FontWeight(Windows::UI::Text::FontWeights::SemiBold());
                    label.Foreground(labelBrush);
                    inlines.Append(label);
                    appendBreak();
                }
                appendBody(piece.text);
            }
            if (!view.footer.empty()) {
                appendBreak();
                appendBreak();
                appendTone(view.footer);
            }
        }

        // The plan builder and the popup dispatcher must agree on these integers, so the
        // aliases are bound to the enum rather than duplicating the literals.
        // KI-2026-11-14-02/03: the duplicate-group verbs.  1005 and 1006 arrive through the
        // 多文件操作 submenu of a parent row; 1007 is the single-location verb of a copy row.
        constexpr int CommandOpen = static_cast<int>(insights::resultmenu::Open);
        constexpr int CommandReveal = static_cast<int>(insights::resultmenu::Reveal);
        constexpr int CommandSystemMenu = static_cast<int>(insights::resultmenu::SystemMenu);
        constexpr int CommandTerminal = static_cast<int>(insights::resultmenu::Terminal);
        constexpr int CommandDeleteOtherCopies =
            static_cast<int>(insights::resultmenu::DeleteOtherCopies);
        constexpr int CommandDeleteAllCopies =
            static_cast<int>(insights::resultmenu::DeleteAllCopies);
        constexpr int CommandDeleteCurrent = static_cast<int>(insights::resultmenu::DeleteCurrent);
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
        constexpr int ResultTrayHeightDp = launcher::kTrayHeightDp;
        // One page per gesture is the bound, but a gesture is not always one settle cycle: a long
        // scroll keeps the settle timer alive, so gating on "the wheel stopped" alone left the card
        // stuck on page one until the person lifted their fingers.  This cooldown is the second
        // door: after this much time the wheel may spend another page inside the same gesture.
        constexpr auto WheelPageCooldown = std::chrono::milliseconds{ 200 };
        // The visible row count belongs to the browsing mode, so the geometry pass reads
        // launcher::VisibleRowsFor(expandedBrowse) instead of a fixed cap.
        //
        // It is a CEILING and not the number of live rows.  One page is what the card commits to
        // showing (launcher::VisibleRowsFor), and the rest of an answer is paged in as the person
        // scrolls to the bottom; this constant is only the hard bound that stops "scroll" from
        // becoming "every row the daemon is allowed to name".  Measured, this was the tab-switch
        // cost: a fifty-row answer inside a seven-row viewport spent 27-73 ms clearing rows nobody
        // could see, at about 1.4 ms per collection notification.
        constexpr std::size_t MaxRenderedResults = 1000;
        constexpr std::size_t MaxPendingCancels = 8;
        constexpr std::size_t MaxPendingControls = 4;
        // v33: a document body that overruns its deadline is cancelled through the status worker,
        // so its queue needs a hard bound of its own.  16 is more than one arrow-through can leave
        // in flight: the request lane itself is newest-wins and only one send is ever outstanding.
        constexpr std::size_t MaxPendingPreviewCancels = 16;
        // KI-06: how long the column waits for a body before it asks the daemon to drop the work.
        // The daemon clamps its own copy to [1000, 5000] and answers a terminal Tier-0 frame, so
        // the column keeps the evidence sentence it already had instead of an empty box.
        constexpr int DefaultPreviewDeadlineMs = 2500;
        constexpr std::size_t MaxOfflineRoots = 32;
        constexpr std::size_t MaxLocationChars = 96;
        // v30 evidence rows may name the chapter/heading a body hit came from.
        // The daemon already bounds the label to 256 bytes; this is the tighter
        // presentation budget so a long heading cannot stretch the evidence line
        // past the row height the list reserved for it.
        constexpr std::size_t MaxEvidenceSectionChars = 48;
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
        // How long an action's own answer stays on the card.  Long enough to read a Chinese
        // sentence twice, short enough that it never becomes part of the layout the person works
        // in; a second notice restarts the countdown rather than queueing dismissals.
        constexpr int ToastVisibleMs = 5000;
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

        insights::PreviewCacheKey PreviewCacheKeyFor(std::uint64_t objectId, std::wstring const& path,
            std::uint64_t stamp)
        {
            insights::PreviewCacheKey key;
            key.objectId = objectId;
            key.path = insights::PreviewCachePathKey(path);
            key.stamp = stamp;
            key.decodeWidth = static_cast<std::uint32_t>(PreviewDecodePixelWidth);
            return key;
        }

        // The page form of the same key.  A raster of page 12 and a raster of page 13 of one file
        // share a path, a stamp and a width, so the page and the renderer version have to be part
        // of the identity or the second page would be handed the first one's pixels.  The plain
        // form above keeps page 0 and renderer 0, so the only thing this overload adds is the
        // page identity on top of the same object/path/stamp trail.
        insights::PreviewCacheKey PreviewCacheKeyFor(std::uint64_t objectId, std::wstring const& path,
            std::uint64_t stamp, std::uint32_t renderWidth, std::uint32_t page,
            std::uint32_t rendererVersion)
        {
            insights::PreviewCacheKey key = PreviewCacheKeyFor(objectId, path, stamp);
            key.decodeWidth = renderWidth;
            key.page = page;
            key.rendererVersion = rendererVersion;
            return key;
        }

        // The per-character fold behind every path, kind and extension key in this file.
        //
        // std::towlower is a locale lookup rather than a table read.  A path key for a
        // fifty-hit batch called it about three thousand times and spent 1.6 ms of the
        // render pass doing it (_tmp/bench-results/gui-diag: render.dedupe p50 1.61 ms,
        // and a tab click runs the pass several times), which is more of one click's frame
        // budget than the daemon answer that caused it.  The C locale the process runs in
        // folds ASCII A-Z onto a-z and nothing else, so that range is answered from two
        // comparisons; anything above U+007F keeps std::towlower and therefore keeps its
        // Unicode case folding.  Path identity is also better pinned this way: a process
        // that inherited a Turkish locale would otherwise fold 'I' to dotless i and split
        // one file into two path keys.
        inline wchar_t AsciiCaseFold(wchar_t character)
        {
            if (character >= L'A' && character <= L'Z') {
                return static_cast<wchar_t>(character + (L'a' - L'A'));
            }
            return character < 0x80 ? character : static_cast<wchar_t>(std::towlower(character));
        }

        std::wstring NormalizeLower(std::wstring value)
        {
            for (wchar_t& character : value) {
                character = AsciiCaseFold(character);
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
                character = character == L'/' ? L'\\' : AsciiCaseFold(character);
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

        // Diagnostics: read one bounded decimal environment value.  Anything absent or malformed
        // reads as the fallback, so a normal launch is untouched and a typo can never become a big
        // loop.  The accumulator is clamped as it goes, so it cannot overflow a uint32.
        std::uint32_t EnvironmentU32(wchar_t const* name, std::uint32_t fallback, std::uint32_t hardMax)
        {
            wchar_t buffer[32]{};
            const DWORD length = GetEnvironmentVariableW(name, buffer, static_cast<DWORD>(std::size(buffer)));
            if (length == 0 || length >= std::size(buffer)) {
                return fallback;
            }
            std::uint64_t value = 0;
            for (DWORD index = 0; index < length; ++index) {
                const wchar_t character = buffer[index];
                if (character < L'0' || character > L'9') {
                    return fallback;
                }
                value = value * 10 + static_cast<std::uint64_t>(character - L'0');
                if (value > hardMax) {
                    return hardMax;
                }
            }
            return static_cast<std::uint32_t>(value);
        }

        std::wstring EnvironmentText(wchar_t const* name, std::wstring fallback)
        {
            wchar_t buffer[512]{};
            const DWORD length = GetEnvironmentVariableW(name, buffer, static_cast<DWORD>(std::size(buffer)));
            if (length == 0 || length >= std::size(buffer)) {
                return fallback;
            }
            return std::wstring(buffer, length);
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
        // always reachable on this build, and the scroll viewer is the one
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

        // Finds one of a realized row's two text bands by its XAML automation id.  The template
        // owns those ids, so this is a lookup through the template's control tree rather than a
        // field of ours; the walk is depth bounded for the same reason the list walk is.
        ScrollViewer FindRowMarquee(DependencyObject const& root, wchar_t const* automationId,
            std::uint32_t depth)
        {
            constexpr std::uint32_t MaxMarqueeWalkDepth = 24;
            if (root == nullptr || automationId == nullptr || depth > MaxMarqueeWalkDepth) {
                return nullptr;
            }
            if (auto const viewer = root.try_as<ScrollViewer>()) {
                if (Microsoft::UI::Xaml::Automation::AutomationProperties::GetAutomationId(root)
                    == winrt::hstring{ automationId }) {
                    return viewer;
                }
            }
            const std::int32_t count = Media::VisualTreeHelper::GetChildrenCount(root);
            for (std::int32_t index = 0; index < count; ++index) {
                if (auto const found = FindRowMarquee(
                        Media::VisualTreeHelper::GetChild(root, index), automationId, depth + 1)) {
                    return found;
                }
            }
            return nullptr;
        }

        // Finds one of a realized row's two text bands by its XAML automation id.  The template
        // owns those ids, so this is the same template walk FindRowMarquee does; it returns the
        // TextBlock the highlighters are written on rather than the viewer that scrolls it.
        // The same template walk as FindRowTextBlock, for the three affordance Buttons.  A
        // DataTemplate element never reaches the page's connector, so this is where its Click is
        // attached: once per realized container, after layout has built the row.
        Button FindRowButton(DependencyObject const& root, std::wstring_view automationId,
            std::uint32_t depth)
        {
            constexpr std::uint32_t MaxButtonWalkDepth = 24;
            if (root == nullptr || automationId.empty() || depth > MaxButtonWalkDepth) {
                return nullptr;
            }
            if (auto const button = root.try_as<Button>()) {
                const winrt::hstring actual =
                    Microsoft::UI::Xaml::Automation::AutomationProperties::GetAutomationId(root);
                if (std::wstring_view{ actual.c_str(), actual.size() } == automationId) {
                    return button;
                }
            }
            const std::int32_t count = Media::VisualTreeHelper::GetChildrenCount(root);
            for (std::int32_t index = 0; index < count; ++index) {
                if (auto const found = FindRowButton(
                        Media::VisualTreeHelper::GetChild(root, index), automationId, depth + 1)) {
                    return found;
                }
            }
            return nullptr;
        }

        TextBlock FindRowTextBlock(DependencyObject const& root, wchar_t const* automationId,
            std::uint32_t depth)
        {
            constexpr std::uint32_t MaxTextWalkDepth = 24;
            if (root == nullptr || automationId == nullptr || depth > MaxTextWalkDepth) {
                return nullptr;
            }
            if (auto const block = root.try_as<TextBlock>()) {
                if (Microsoft::UI::Xaml::Automation::AutomationProperties::GetAutomationId(root)
                    == winrt::hstring{ automationId }) {
                    return block;
                }
            }
            const std::int32_t count = Media::VisualTreeHelper::GetChildrenCount(root);
            for (std::int32_t index = 0; index < count; ++index) {
                if (auto const found = FindRowTextBlock(
                        Media::VisualTreeHelper::GetChild(root, index), automationId, depth + 1)) {
                    return found;
                }
            }
            return nullptr;
        }

        // Rebuilds the row's highlighters from the display string the row is bound to.  That string
        // is the item's own Title or Location -- the Location one is already the middle-elided path
        // the row draws -- and it is deliberately not read back from the TextBlock: a virtualizing
        // list hands a recycled container its new item before the one-way binding has written the
        // new string, so block.Text() here can still hold the previous row's text, and a range
        // computed against it then lands on whatever the new row happens to spell at those offsets.
        // Clear first: the block is recycled and the previous row's ranges would otherwise stay
        // attached to this one's string.
        void ApplyTextHighlight(TextBlock const& block, winrt::hstring const& text,
            std::wstring_view query, Media::SolidColorBrush const& exactBrush,
            Media::SolidColorBrush const& exactBackground,
            Media::SolidColorBrush const& similarBrush,
            Media::SolidColorBrush const& similarBackground)
        {
            if (!block) {
                return;
            }
            block.TextHighlighters().Clear();
            if (query.empty() || text.empty()) {
                return;
            }
            const auto spans = omni::insights::FindMatchHighlights(
                std::wstring_view{ text.c_str(), text.size() }, query);
            if (spans.empty()) {
                return;
            }
            Microsoft::UI::Xaml::Documents::TextHighlighter exact{};
            exact.Foreground(exactBrush);
            exact.Background(exactBackground);
            Microsoft::UI::Xaml::Documents::TextHighlighter similar{};
            similar.Foreground(similarBrush);
            similar.Background(similarBackground);
            for (auto const& span : spans) {
                const Microsoft::UI::Xaml::Documents::TextRange range{ span.start, span.length };
                if (span.kind == omni::insights::MatchHighlightKind::Exact) {
                    exact.Ranges().Append(range);
                }
                else {
                    similar.Ranges().Append(range);
                }
            }
            if (exact.Ranges().Size() > 0) {
                block.TextHighlighters().Append(exact);
            }
            if (similar.Ranges().Size() > 0) {
                block.TextHighlighters().Append(similar);
            }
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
            // The count line is the one no-file row that belongs to the open group.  Pointer
            // hover there must hold the group instead of starting the leave timer; blank padding
            // past the answer has no such owner.
            bool overflow = false;
        };

        // The rows and the batch offsets one open group owns.  Kept together so a re-render can
        // refresh a group in place instead of re-deriving every copy on every streamed batch.
        struct CopyGroup
        {
            // Where this group's rows start in copyHits, so RowSlot can name them by index.
            std::size_t firstHit{};
            // One row per entry of copyHits, index-parallel with it.
            std::vector<winrt::OmniRepere::ResultItem> items;
            // Index-parallel with `items`: true when that row is a *similar* version rather than
            // the same content at another path.  The two kinds share one list and one set of
            // verbs (guide 7.2), but the row still has to say which it is, and a delete has to
            // keep the group open whichever kind it removed.
            std::vector<bool> childSimilar;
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
            item.SimilarBadge(winrt::hstring{});
            item.SimilarVisibility(Visibility::Collapsed);
            // A count line owns no group of its own; the chevron lives on the parent above it.
            item.GroupVisibility(Visibility::Collapsed);
            item.MediaHint(winrt::hstring{});
            item.MediaHintVisibility(Visibility::Collapsed);
            item.OfflineBadge(winrt::hstring{});
            item.OfflineVisibility(Visibility::Collapsed);
            item.ChevronGlyph(insights::ExpansionChevronGlyph(false));
            item.Expanded(false);
            item.PinnedExpanded(false);
            // The count line is itself a button (guide 7.2): the whole sentence expands the group,
            // and the template button that carries the hit target is only shown on this row.
            item.OverflowActionVisibility(Visibility::Visible);
        }

        // Paint one of the positions that hold a page open past the end of the answer.  Like the
        // count line above it there is no hit behind the row, so it goes through no RenderItem and
        // queues neither the stat worker nor the icon worker; unlike the count line it says nothing
        // either, which is the whitespace guide 2.4.3 chose for an answer shorter than a page.
        // Every property the row template binds is reset here because the object comes out of the
        // position pool, where a real row was sitting until this answer replaced it.
        void RenderBlankRow(winrt::OmniRepere::ResultItem const& item)
        {
            item.ObjectId(0);
            item.Title(winrt::hstring{});
            item.Path(winrt::hstring{});
            item.PathText(winrt::hstring{});
            item.Location(winrt::hstring{});
            item.KindText(winrt::hstring{});
            item.SourceText(winrt::hstring{});
            item.ModifiedText(winrt::hstring{});
            item.SizeText(winrt::hstring{});
            item.Glyph(winrt::hstring{});
            item.Icon(nullptr);
            item.ShellIconVisibility(Visibility::Collapsed);
            item.ChipVisibility(Visibility::Collapsed);
            item.Evidence(winrt::hstring{});
            // RenderItem leaves this one Visible for every real row and lets the empty text hold
            // the line (9.3).  A blank has no line to hold, and both icon faces are already gone.
            item.EvidenceVisibility(Visibility::Collapsed);
            item.Metadata(winrt::hstring{});
            item.MetadataVisibility(Visibility::Collapsed);
            item.DuplicateBadge(winrt::hstring{});
            item.DuplicateCount(0);
            item.DuplicateVisibility(Visibility::Collapsed);
            item.SimilarBadge(winrt::hstring{});
            item.SimilarVisibility(Visibility::Collapsed);
            item.GroupVisibility(Visibility::Collapsed);
            item.OverflowActionVisibility(Visibility::Collapsed);
            item.MediaHint(winrt::hstring{});
            item.MediaHintVisibility(Visibility::Collapsed);
            item.OfflineBadge(winrt::hstring{});
            item.OfflineVisibility(Visibility::Collapsed);
            item.ChevronGlyph(winrt::hstring{});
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
        // One exit per process: WM_CLOSE and the tray Exit can both arrive while the stop
        // thread is still waiting for the daemon to drain.
        std::atomic_bool exitStarted{ false };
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
        // UI-thread-only and diagnostics-only: the earliest moment this process can name for the
        // question currently being asked.  Stamped by the first character of a burst, carried across
        // the coalescing pause and the debounce timer, and consumed by whichever dispatch finally
        // opens a trace -- which is why it lives here rather than inside the trace.  `lastInputAt`
        // above cannot stand in for it: that one is rewritten on every character and belongs to the
        // coalescer, so it always describes the last keystroke rather than the first.
        std::chrono::steady_clock::time_point pendingInputAt{};
        // UI-thread-only state for the opt-in show and hide latency traces.
        std::uint64_t showTraceId{};
        winrt::event_token paintProbeToken{};
        bool paintProbeAttached{};
        // Row names are owed a pass (see SyncRowNames) and whether the layout hook that runs it
        // is on this list yet.  Both are UI-thread-only.
        bool rowNamesDirty = false;
        bool rowNamesAttached = false;
        winrt::event_token rowNamesToken{};
        // One queued highlight pass at a time.  A query change owns the paint even when the rows
        // themselves do not move, and a list with nothing to re-lay-out never raises LayoutUpdated,
        // so a pass that waits only for layout can be owed forever.
        bool rowHighlightSyncQueued = false;
        // Retries are counted per pass, not per row: one stale pass costs one unit however many
        // rows are waiting for their binding.  Three consecutive stale passes are the ceiling --
        // a binding that never settles must not spin the dispatcher -- and a clean pass restores
        // the budget so a later batch gets its own retries.  An unhighlighted row is better than
        // one marked at the wrong offset.
        int rowHighlightRetryBudget = 3;
        bool rowHighlightPassStale = false;
        // Diagnostics-only: realized blocks whose Text had not caught up with the item they hold
        // when a pass wired them.  That is the stale-binding window which used to paint a query's
        // ranges onto the previous row's offsets; reported as rows.textStale while tracing.
        std::uint64_t staleTextBlocks = 0;
        // The query the realized rows are painted against, plus the two brushes the highlighters
        // hand to TextRange.  UI-thread-only: RenderResults stamps the query, WireItemContainer
        // reads it, and no brush crosses a worker boundary.
        std::wstring highlightQuery;
        Media::SolidColorBrush exactHighlightBrush{ nullptr };
        Media::SolidColorBrush similarHighlightBrush{ nullptr };
        Media::SolidColorBrush exactHighlightBackgroundBrush{ nullptr };
        Media::SolidColorBrush similarHighlightBackgroundBrush{ nullptr };
        bool highlightBrushesDark = false;
        bool highlightBrushesValid = false;
        // PR-5.4: the preview's label and tone brushes, same lazy-rebuild rule as the highlight
        // pair above.  Separate slots because the preview repaints on its own schedule and must not
        // depend on a result row having been wired first.
        Media::SolidColorBrush previewLabelBrush{ nullptr };
        Media::SolidColorBrush previewToneBrush{ nullptr };
        bool previewBrushesDark = false;
        bool previewBrushesValid = false;
        // The render coalescer: one slot for the newest frame that has not been painted, whether its
        // trip to the UI thread is still queued, and when the last pass actually ran.  Under `mutex`
        // because the search worker fills the slot and the UI thread drains it.
        std::function<void()> pendingRender;
        // Whether the frame holding the slot ends an answer, and so is not subject to the spacing.
        bool pendingRenderNow = false;
        bool renderPumpQueued = false;
        // The page-merge hand-off.  Same one-slot shape as the render coalescer, but it is never
        // coalesced away: a page reply mutates the batch and the in-flight flag, and losing it to a
        // paint that arrived first would wedge paging until the answer changed identity.  Under
        // `mutex` because the search worker fills the slot and the UI thread drains it.
        std::function<void()> pendingPageMerge;
        bool pageMergePumpQueued = false;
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
        // The ResultItem objects behind the list, one per list position, kept for the life of the
        // window.  Rows are pooled by position rather than by file on purpose: a type tab paints a
        // different slice of the same answer, so every position changes hands, and when the object
        // changes with it WinUI reads the SetAt as "this container is wrong" and hands the page to
        // the recycle queue -- 3.4 ms per container with the row template, 1.7 ms with an empty one
        // (_tmp/bench-results/gui-diag/base2 vs /minimal1).  The same object at the same position
        // costs the differ nothing, and the list nothing.  Bounded by the render cap the page window
        // already applied, so the pool can never outgrow the rows the list was allowed to hold.
        std::vector<winrt::OmniRepere::ResultItem> rowPool;
        // Which of the pooled positions are currently painted blank, index-parallel with rowPool.
        // A blank position that is still blank owes nothing to the next pass.  Blankout is 28
        // property writes, and a type tab moves six positions from answer to whitespace at once:
        // 5.1 ms of a 17 ms click went into resetting rows that had not changed (gui-diag/prevon,
        // rows.build).  A wrong flag in the conservative direction costs a repaint, never a row.
        std::vector<char> poolBlank;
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
        // How many of `rows` name a file.  The positions past this count are blanks held open for
        // the page (see insights::RowListCapacity), so every question about the answer itself --
        // is it empty, how far do the arrows go, how tall does the card have to be -- reads this
        // rather than rows.size().  UI-thread-only, like the two tables it counts.
        std::size_t realRowCount{};
        // The row window the last render pass committed to, kept for the row pass that follows it:
        // one page of positions, so a type tab that answers shorter leaves the containers where
        // they are instead of releasing the ones it no longer needs.
        std::size_t rowWindow{};
        // One observable source for the list. A row pass replaces it with a single
        // CollectionChanged reset: per-row SetAt/InsertAt made WinUI rebuild every realized
        // container (34 mutations = 93 ms measured on a type-tab switch).
        winrt::Windows::Foundation::Collections::IObservableVector<winrt::OmniRepere::ResultItem>
            rowCollection{ nullptr };
        // Last row the render pass scrolled to, so an unchanged active row costs no layout.
        int lastActiveRow = -1;
        std::uint64_t lastActiveGeneration = 0;
        // UI-thread-only transaction guard; intermediate selection events cannot
        // read the new row metadata against the old ListView contents.
        bool updatingRows{};
        // The copies an open group shows, synthesised from the batch the row already has.  Rebuilt
        // together with rowSlots in one call, so an index in rowSlots is only ever read against the
        // copyHits that were produced with it.
        std::vector<SearchResult> copyHits;
        // Bounded without a policy: guide 7.2 allows one hovered group and one pinned group, and
        // pinnedObjectId/hoverObjectId are the only keys this is ever asked for.
        std::unordered_map<std::int64_t, CopyGroup> copyGroups;
        // KI-2026-11-14-04: the full answer to a group, kept per (token, generation) so pressing
        // "另有 N 个文件" lists every location instead of bouncing back to the main list with the
        // same three samples.  UI-thread-only; bounded by kMaxCachedGroups x kMaxCachedGroupMembers.
        omni::insights::duplicates::ExpansionCache expansionCache;
        // The members of an opened similarity group, keyed by the object id of the row that owns
        // it.  Bounded by kMaxCachedGroups x kMaxCachedGroupMembers, generation-scoped, and filled
        // only from PostToUi, so it needs no lock of its own.
        omni::insights::duplicates::SimilarCache similarCache;
        // UI-thread-only: the verb the person chose while the census was still on the wire.  One
        // slot is the whole bound; a second click replaces the first before either can delete.
        std::optional<PendingBatchDuplicate> pendingBatchDuplicate;
        // The one-shot deadline for the verb above.  Armed whenever the slot is engaged, stopped
        // whenever it is taken or cancelled, so a session never carries a running timer.
        Microsoft::UI::Dispatching::DispatcherQueueTimer batchExpansionDeadlineTimer{ nullptr };
        // One answer in flight per group is enough; four slots let a quick hover between groups
        // queue without unbounded growth, and the same token is never queued twice.
        struct GroupExpansionRequest
        {
            omni::insights::duplicates::GroupToken token{};
            std::uint64_t generation{ 0 };
        };
        std::deque<GroupExpansionRequest> groupExpansionRequests; // guarded by mutex
        std::optional<std::thread> groupExpansionWorker;          // guarded by mutex
        // The same one-answer-in-flight shape for similarity groups, whose identity is the owning
        // row's object id because there is no stored token to name them.
        struct SimilarExpansionRequest
        {
            std::int64_t objectId{ 0 };
            std::uint64_t generation{ 0 };
        };
        std::deque<SimilarExpansionRequest> similarExpansionRequests; // guarded by mutex
        std::optional<std::thread> similarExpansionWorker;            // guarded by mutex
        // KI-2026-11-14-02/03: one Recycle call at a time, four clicks deep at most.  The shell
        // call runs off the UI thread and never under `mutex`; the queue is only ever touched
        // under it.  A destructive job carries the generation whose rows asked for it so a reply
        // that lands after a new query does not refresh the wrong list.
        struct DuplicateDeleteJob
        {
            std::vector<std::wstring> targets;
            std::uint64_t generation{ 0 };
            // The parent row whose group must stay open after a successful delete, or 0.  A
            // delete on one member is an operation on the group; folding the group shut on the
            // refresh that follows would look like the click had closed it instead.
            std::int64_t keepExpandedObjectId{ 0 };
        };
        std::deque<DuplicateDeleteJob> duplicateDeleteRequests; // guarded by mutex
        std::optional<std::thread> duplicateDeleteWorker;      // guarded by mutex
        std::vector<std::wstring> offlineRootPrefixes;
        std::int64_t hoverObjectId{};
        std::int64_t pinnedObjectId{};
        // The group the person asked to open in full (the overflow line).  While a group is open
        // it draws a bounded first page of members; this id lifts that bound for exactly one group.
        // UI-thread-only, cleared whenever the group closes or the answer changes.
        std::int64_t fullyExpandedObjectId{};
        // Set by the delete worker on the UI thread when a batch that removed one member of a group
        // lands.  RenderResults consumes it after the answer is refreshed and re-opens the group,
        // so deleting one copy does not fold the group the person was working in.  UI-thread-only.
        std::int64_t pendingKeepExpandedObjectId{};
        std::int64_t hoverCandidateId{};
        std::int64_t pendingChevronId{};
        // A body click arms the group it wants open; the release performs it, exactly as the
        // chevron press/release pair does, so a drag that starts on a row never opens anything.
        std::int64_t pendingExpandId{};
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
        // Whether the batch behind those counts is only part of the answer.  When it is, every
        // number is a lower bound and the labels say so with "+".
        bool typeFilterCountsMore = false;
        // The count a single type tab answered with when it went out as an extension set.  The
        // histogram above describes the unfiltered batch and is the only number the other five
        // tabs have, but it cannot describe one tab's own answer: a top-K of fifty videos counts
        // zero documents while the document tab is holding ten txt files.  Keyed by the query text
        // like the histogram, and cleared when a complete unfiltered batch makes the histogram
        // authoritative again.
        std::array<std::size_t, omni::insights::TypeFilterCount> typeFilterNarrowedCounts{};
        std::array<bool, omni::insights::TypeFilterCount> typeFilterNarrowedKnown{};
        std::array<bool, omni::insights::TypeFilterCount> typeFilterNarrowedMore{};
        std::wstring typeFilterNarrowedQuery;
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
        // Whether the batch above came back from a request that ASKED for the ANN leg and finished.
        // That is the only positive evidence the GUI gets that it is holding the fused answer rather
        // than the lexical pass that ran ahead of it, and without it a type tab cannot claim to have
        // its whole answer while semantics are switched on: the daemon sends the tab as an extension
        // filter, extension-only filters keep semantic recall suppressed inside its own second phase,
        // so a fused unfiltered batch is a superset of anything the tab request can add.
        // Deliberately one-way within a batch -- only a semantic frame sets it, and a batch that is
        // not this batch any more clears it -- because a local tab projection re-paints this same
        // batch and must not talk itself out of the answer it just proved.
        bool unfilteredHitsSemantic = false;
        // Which batch unfilteredHitsSemantic was earned by.  Generation 0 is never dispatched, so it
        // means "no batch", which is what an error path and a fresh window both want.
        std::uint64_t unfilteredHitsGeneration = 0;
        // The projected answer: this batch, under the selected type tab, before the page window has
        // trimmed it.  Kept whole so scrolling to the bottom can reveal the next page out of memory
        // the card already owns -- the wire protocol carries query and top_k and no offset, so the
        // answer a person can reach is exactly one batch and the tray says so when it runs out.
        // Bounded by MaxRenderedResults, replaced wholesale per pass, never a growing history.
        std::vector<SearchResult> candidateHits;
        // How deep into candidateHits the card is showing.  Page one is one viewport, and a new
        // generation or a different tab is a new question, which starts again on page one.
        int candidatePage = 1;
        std::uint64_t candidateGeneration = 0;
        std::uint32_t candidateFilter = 0;
        // The size of candidateHits, i.e. how many results the answer is known to have.  The tray and
        // the "is there a next page?" test both read this instead of the live row count, which is a
        // window into it.
        std::size_t projectedTotal = 0;
        // Wire paging state (ADR-IPC-WIRE-005).  The batch above is only the first page of the
        // answer; candidateNextCursor is the daemon cursor into the ranking that batch was cut
        // from, and candidateTotal is that ranking size.  All three belong to one answer, so a new
        // generation or a different type tab retires them together.
        std::optional<std::uint64_t> candidateNextCursor;
        std::size_t candidateTotal = 0;
        bool candidateHasTotal = false;
        // Bumped whenever the answer on screen changes identity.  A page reply carries the epoch it
        // was asked under, so a reply that outlived its answer is dropped instead of being appended
        // to rows it does not belong to.
        std::uint64_t answerEpoch = 0;
        // At most one wire page is outstanding: a scroll that fires while a request is in flight
        // queues nothing, which keeps a fast wheel burst from opening a pipe per notch.
        bool pageRequestInFlight = false;
        bool pageRequestExhausted = false;
        bool pageRequestFailed = false;
        // The page job the worker owes the UI.  Written under the mutex when RequestNextResultPage
        // accepts a request and consumed by SearchWorker, which runs requests on its own thread --
        // paging must never use the UI thread, because a deep page costs the daemon a full rerank.
        bool pendingPage = false;
        std::uint64_t pendingPageCursor = 0;
        std::uint64_t pendingPageEpoch = 0;
        std::uint64_t pendingPageGeneration = 0;
        std::uint32_t pendingPageFilter = 0;
        std::size_t pendingPageTopK = 0;
        SearchFilters pendingPageFilters;
        SearchOptions pendingPageOptions;
        std::wstring pendingPageQuery;
        // Whether the footer under the list is on the card.  Geometry needs to know before it commits
        // a height, so it is state rather than something read back off the element.
        bool trayVisible = false;
        // Whether the list was last told it may scroll.  The wheel is off while the answer fits one
        // page (see UpdateResultGeometry), and the value is kept so a geometry pass that does not
        // change it writes no property at all.
        bool listScrollable{ true };
        // One downward gesture may pull at most one page.  Reset when the wheel settles, so a long
        // answer is walked page by page instead of being realized all at once.
        bool wheelPageConsumed{ false };
        // When that page was spent, so the cooldown above can let a continuous scroll keep walking
        // instead of waiting for the settle timer that a continuous scroll never lets fire.
        std::chrono::steady_clock::time_point wheelPageConsumedAt{};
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
        // True only for the render that spends the settled marker: the final batch of the generation
        // a tab click started.  It lets that one fold skip the settle pause and the fold park.  The
        // geometry pass clears it on read, so no later pass can inherit it.
        bool lastBatchSettled{ false };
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
        bool selectAllOnInvoke{ false };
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
        // KI-2026-11-17-02: the batch-delete confirmation is a modal owned by this window.  The
        // focus loss it causes is the dialog taking the foreground, not the person leaving, so the
        // host must not be hidden while it is up: hiding an owner hides the dialog with it.
        bool duplicateConfirmInFlight{};
        // KI-2026-11-21-01: the dialog object itself, held for as long as ShowAsync is in flight.
        // The operation keeps it alive, but this reference is the one cleared from the UI thread
        // when the answer lands, so a launcher closed mid-dialog releases it exactly once.
        Microsoft::UI::Xaml::Controls::ContentDialog duplicateConfirmDialog{ nullptr };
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
        // The selected row's horizontal reveal.  Two bands per row -- title and folder -- each
        // with its own distance and phase, driven by one repeating timer that only runs while at
        // least one band is actually scrolling.  UI-thread-only, like every other row fact.
        struct MarqueeBand
        {
            Microsoft::UI::Xaml::Controls::ScrollViewer viewer{ nullptr };
            omni::insights::Marquee marquee{};
            // The offset last pushed into the ScrollViewer.  Holds and snap backs repeat the same
            // value for thousands of ticks; re-issuing ChangeView there costs a scroll update for
            // no visible pixel.
            double appliedOffsetPx{ 0.0 };
        };
        std::array<MarqueeBand, 2> marqueeBands{};
        Microsoft::UI::Dispatching::DispatcherQueueTimer marqueeTimer{ nullptr };
        std::chrono::steady_clock::time_point marqueeLastTick{};
        // The list virtualizes, so a reveal asked for before layout found a container stays owed
        // and the layout hook retries it.  A row the panel never realizes simply never scrolls.
        bool marqueeDirty{};
        Microsoft::UI::Dispatching::DispatcherQueueTimer scrollSettleTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer announceTimer{ nullptr };
        // The toast is transient state, not layout: nothing below reads it when it computes the
        // window height, so a notice can appear and retire without moving a row.
        Microsoft::UI::Dispatching::DispatcherQueueTimer toastTimer{ nullptr };
        Media::SolidColorBrush toastErrorBrush{ nullptr };
        Media::SolidColorBrush toastInfoBrush{ nullptr };
        bool toastBrushesDark{ false };
        bool toastBrushesValid{ false };
        Microsoft::UI::Dispatching::DispatcherQueueTimer revealTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer refitTimer{ nullptr };
        // Re-arms the render coalescer when a frame arrives inside RenderCoalesceMs of the last pass.
        Microsoft::UI::Dispatching::DispatcherQueueTimer renderTimer{ nullptr };
        // Diagnostic heartbeat.  A queue-wait number alone cannot say whether the UI thread was inside
        // something for those milliseconds or merely did not dispatch, and those two need opposite
        // fixes; a beat that names its own gap answers it without wrapping the code being measured.
        Microsoft::UI::Dispatching::DispatcherQueueTimer beatTimer{ nullptr };
        std::chrono::steady_clock::time_point lastBeat{};
        // Diagnostics only: the zero-input tab walk.  tabSelfTestSteps is the countdown and at the
        // same time the only "am I running" flag, so a launch without the environment variable costs
        // one integer and no timer; tabSelfTestStep numbers the walk for the log.
        Microsoft::UI::Dispatching::DispatcherQueueTimer tabSelfTestTimer{ nullptr };
        int tabSelfTestSteps{};
        std::uint32_t tabSelfTestStep{};
        std::wstring tabSelfTestTerm;
        // Diagnostics only: the summon/hide walk that proves a hide ends the session.  Same shape as
        // the tab walk above -- counter, step and a repeating timer -- so a launch without the
        // variable pays for a few bytes and no timer.
        Microsoft::UI::Dispatching::DispatcherQueueTimer sessionSelfTestTimer{ nullptr };
        int sessionSelfTestSteps{};
        std::uint32_t sessionSelfTestStep{};
        std::wstring sessionSelfTestTerm;
        // Latched when any step of the walk disagreed with the setting it ran under, so the tail of
        // the log carries one verdict a reader can check without decoding every payload.
        bool sessionSelfTestFailed{};
        // True only while the walk's own step is inside HideLauncher.  That hide is the walk asking
        // for it, not a person closing the card, so it must not disarm a tab walk still running.
        bool sessionSelfTestHiding{};
        // Diagnostics: the walk survives a hide when this is set.  On an unattended desktop the
        // launcher cannot always take the foreground, the card folds back within a second of
        // coming up, and the walk disarmed itself before it had a single tab switch to measure.
        // Holding the surface up keeps the thing under test -- the realisation loop -- running.
        bool tabSelfTestHold{};
        // Diagnostics only: the duplicate-verb walk.  Same shape as the tab walk -- counter, step,
        // term and one repeating timer -- so a launch without the variable pays four fields and no
        // timer.  duplicateSelfTestFired latches the single click the walk is allowed to raise.
        Microsoft::UI::Dispatching::DispatcherQueueTimer duplicateSelfTestTimer{ nullptr };
        // Fires once in the confirm walk to close the dialog the way a person cancelling it would,
        // so the async completion path and the in-flight flag are exercised without a mouse.
        Microsoft::UI::Dispatching::DispatcherQueueTimer duplicateConfirmSelfTestTimer{ nullptr };
        int duplicateSelfTestSteps{};
        std::uint32_t duplicateSelfTestStep{};
        std::wstring duplicateSelfTestTerm;
        bool duplicateSelfTestFired{};
        // True only while the walk owns the verb.  ExecuteDuplicateAction stops at the plan instead
        // of opening the confirmation and queueing a Recycle, so a destructive path can be verified
        // against a real library without anything leaving the disk.
        bool duplicateSelfTestDryRun{};
        // The confirm walk narrows the dry run: it stops at the dialog instead of at the plan, and
        // it refuses to queue.  Without it the flow ends before the dialog exists, so the one thing
        // KI-2026-11-21-01 changes would stay unverified on every automated run.
        bool duplicateSelfTestStopAtConfirm{};
        // Diagnostics only: the count-line walk.  Same shape as the duplicate walk above; the two
        // flags latch the one group it expands and the verdict it reached, so the tail of the log
        // carries one number a reader can check without decoding every step.
        Microsoft::UI::Dispatching::DispatcherQueueTimer overflowSelfTestTimer{ nullptr };
        int overflowSelfTestSteps{};
        std::uint32_t overflowSelfTestStep{};
        std::wstring overflowSelfTestTerm;
        bool overflowSelfTestFired{};
        bool overflowSelfTestFailed{};
        // Set only while the self-test presents the launcher: the surface is shown without raising
        // it and without taking the caret, so a measurement never moves the window in use.
        bool passivePresent{};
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
        // True only while an explicit filter-tab switch is committing its own paint.  A tab click is
        // settled input rather than a typing burst, so the fold it produces skips both the settle
        // pause and the fold park and reaches the window inside the click.  UI-thread-only, restored
        // by RestoreFlag at the end of ApplyTypeFilter.
        bool filterSwitchCommit{ false };
        // The generation a tab click started, or 0 for none.  The click's own paint is provisional, so
        // the fold it owes is committed by this generation's final batch instead; RenderResults spends
        // the marker on that one frame and every new question clears it.  UI-thread-only.
        std::uint64_t settledGeometryGeneration{};
        // Worker-thread queues: bounded, drained by the status worker.
        std::deque<std::uint64_t> pendingCancels;
        std::deque<std::uint32_t> pendingControls;
        std::uint64_t inFlightRequestId{};
        // v33 KI-05/KI-06: the document lane gets the same discipline as search.  The request id is
        // learned from RequestDocumentPreview's onSent hook (it has to be known even when the daemon
        // never answers), a bounded cancel queue rides the status worker, and one dispatcher timer
        // is armed per send.  The queue is guarded by the window mutex like pendingCancels; the id
        // and the arm instant are UI-thread-only.
        std::deque<std::uint64_t> pendingPreviewCancels;
        std::uint64_t inFlightDocumentPreviewRequestId{};
        std::chrono::steady_clock::time_point documentPreviewDeadlineAt{};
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
        // PR-2: the document body lane.  previewHit and previewPath already name the row under the
        // highlight, so this queue carries only the identity the worker must re-verify.  It is the
        // same one-entry newest-wins hand-off as previewRequests and therefore bounded by
        // construction.  The body and the identity it belongs to are UI-thread-only, and the
        // identity is what keeps a late answer from describing a row the person has left.
        struct DocumentPreviewRequest
        {
            std::uint64_t generation{};
            SearchResult hit;
            // The bytes the daemon must re-verify.  Pulled from metaCache on the UI thread at
            // request time, because the worker cannot touch that cache: a launcher hit usually
            // carries no indexed size/mtime, and without these two fields the daemon would skip
            // the very check that keeps a changed file from answering with indexed text.
            std::optional<std::uint64_t> expectedSize;
            std::optional<std::int64_t> expectedMtimeMs;
        };
        std::deque<DocumentPreviewRequest> documentPreviewRequests;
        std::optional<std::thread> documentPreviewWorker;
        Microsoft::UI::Dispatching::DispatcherQueueTimer documentPreviewTimer{ nullptr };
        Microsoft::UI::Dispatching::DispatcherQueueTimer documentPreviewDeadlineTimer{ nullptr };
        std::uint64_t documentPreviewObjectId{};
        std::wstring documentPreviewPath;
        // PR-5.4: the formatted answer, kept as the pieces the inspector paints.  The plain
        // formatter is still the source of the status sentences; the view is what the column
        // renders so a label can stand apart from its excerpt.
        omni::insights::DocumentPreviewView documentPreviewView;
        // v40 (A2): the selected hit's server-proven match spans and the exact snippet they
        // describe, carried alongside the painted view so a query change can repaint the
        // passage without re-reading the selected row.
        std::vector<std::pair<std::uint32_t, std::uint32_t>> documentPreviewHighlightSpans;
        std::wstring documentPreviewEvidenceSnippet;
        // PR-5.2: the reply the body was formatted from, kept because the OCR frames are painted
        // from the passage geometry and not from the body text.  The page raster and the body race
        // each other, so whichever lands second needs the other's half to draw the answer.
        std::optional<omni::ipc::DocumentPreviewContent> documentPreviewContent;
        // The raster size the frames were last mapped for.  Uniform stretch means a resize
        // invalidates every coordinate, so the pair is what tells RepaintOcrOverlay that the
        // canvas has to be rebuilt rather than left alone on each measurement pass.
        double ocrOverlaySlotWidth{};
        double ocrOverlaySlotHeight{};
        bool documentPreviewShown{};
        // PR-3: the page raster lane.  A PDF hit names a 1-based page, and the inspector draws that
        // page in the right band while the excerpt keeps the left one.  The hand-off is the same
        // single-entry newest-wins queue as the body lane: bounded by construction, and the hit that
        // travels with it is what lets a late answer prove it still describes the row on screen.
        struct PdfPageRequest
        {
            std::uint64_t generation{};
            SearchResult hit;
            std::uint32_t page{};
            // Owned by the request, not by the window: the worker polls this token for the whole
            // render, so a request that has already left the queue still has a live token to stop.
            std::shared_ptr<std::atomic<bool>> cancel;
        };
        std::deque<PdfPageRequest> pdfPageRequests;
        std::optional<std::thread> pdfPageWorker;
        // The cancellation token of the render in flight, shared with the request that armed it.
        // A new request or a closed preview flips it; the worker still owns the local reference it
        // is polling, so the token stays alive until that render returns.
        std::shared_ptr<std::atomic<bool>> pdfPageCancel;
        Microsoft::UI::Dispatching::DispatcherQueueTimer pdfPageTimer{ nullptr };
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
                if (pdfPageCancel) {
                    // A render already inside the PDF runtime cannot be asked to stop any other way;
                    // the token makes the worker abandon the page as soon as the call returns instead
                    // of holding the window open for the whole timeout.
                    pdfPageCancel->store(true, std::memory_order_relaxed);
                }
                for (PdfPageRequest& request : pdfPageRequests) {
                    if (request.cancel) {
                        request.cancel->store(true, std::memory_order_relaxed);
                    }
                }
                pdfPageRequests.clear();
                duplicateDeleteRequests.clear();
                similarExpansionRequests.clear();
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
            if (documentPreviewWorker) {
                documentPreviewWorker->join();
            }
            if (groupExpansionWorker) {
                groupExpansionWorker->join();
            }
            if (similarExpansionWorker) {
                similarExpansionWorker->join();
            }
            if (duplicateDeleteWorker) {
                duplicateDeleteWorker->join();
            }
            if (pdfPageWorker) {
                pdfPageWorker->join();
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
            tabSelfTestTimer = nullptr;
            duplicateSelfTestTimer = nullptr;
            duplicateConfirmSelfTestTimer = nullptr;
            overflowSelfTestTimer = nullptr;
            // A walk that was cut short by a hide, an exit or a crash must never leave the
            // dry-run switch armed: the next real menu verb would then reach the planner and stop
            // silently, which reads exactly like "the menu has no function".
            duplicateSelfTestDryRun = false;
            duplicateSelfTestStopAtConfirm = false;
            busyTimer = nullptr;
            hoverTimer = nullptr;
            collapseTimer = nullptr;
            scrollSettleTimer = nullptr;
            announceTimer = nullptr;
            revealTimer = nullptr;
            refitTimer = nullptr;
            refineTimer = nullptr;
            previewTimer = nullptr;
            documentPreviewTimer = nullptr;
            documentPreviewDeadlineTimer = nullptr;
            batchExpansionDeadlineTimer = nullptr;
            pdfPageTimer = nullptr;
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
                L"DetailsPreviewImage", L"DetailsPdfPage", L"DetailsIcon", L"DetailsChip",
                L"DetailsShellIcon",
                L"DetailsTitle", L"DetailsSubtitle", L"ResultHeader", L"ResultList",
                L"NoMatchPanel", L"NoMatchText", L"StatusText",
                L"ResultTray", L"ResultTrayText", L"ResultTrayLoadMore",
                L"BusyText", L"LiveRegion", L"AllFilter", L"DocumentFilter",
                L"ImageFilter", L"VideoFilter", L"AudioFilter", L"OtherFilter",
                 L"SearchBox", L"PillHost", L"PreviewToggle", L"PreviewBox"
            });
            for (const auto* name : controlNames) {
                if (auto element = content.FindName(name)) {
                    MainWindowT<MainWindow>::Connect(0, element);
                } else {
                    char trace[160];
                    std::snprintf(trace, sizeof trace, "connect unresolved=%ls", name);
                    TraceAffordance(trace);
                }
            }
        }
        implementation = std::make_unique<Implementation>();
        implementation->dispatcher = DispatcherQueue();
        // The list owns one source collection for its lifetime. Replacing its contents is a
        // single reset event; rebinding ItemsSource per pass would throw the virtualizing
        // panel away and re-realize it.
        implementation->rowCollection =
            winrt::single_threaded_observable_vector<winrt::OmniRepere::ResultItem>();
        if (ResultList()) {
            ResultList().ItemsSource(implementation->rowCollection);
        }
        // A row's automation name belongs to the container that shows it, and the container is
        // only knowable once the virtualizing generator has finished placing rows, which is
        // here.  The hook lives as long as the list does -- the list is what raises it, so there
        // is nothing for it to outlive -- and while nothing is owed it costs one bool.
        if (ResultList()) {
            implementation->rowNamesAttached = true;
            implementation->rowNamesToken = ResultList().LayoutUpdated(
                [this](IInspectable const&, IInspectable const&)
                {
                    // Raised by the engine on every layout pass, so this is one of the boundaries
                    // where an exception has no caller: it becomes a stowed exception and the
                    // process fails fast in the middle of a tab switch.
                    omni::diag::GuardedBoundary("layout.rowNames", [this] { SyncRowNames(); });
                });
        }
        auto timer = DispatcherQueue().CreateTimer();
        timer.Interval(std::chrono::milliseconds{ CoalesceInputDelayMs });
        timer.IsRepeating(false);
        timer.Tick([weak = get_weak()](auto const&, auto const&)
        {
            if (auto window = weak.get()) {
                omni::diag::GuardedBoundary("timer.debounce",
                    [window] { window->SubmitPendingSearch(); });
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
        // The reveal only ticks while a selected row overflows, so an idle launcher carries no
        // animation cost at all.  The interval comes from the state machine that consumes it.
        implementation->marqueeTimer = CreateTimer(
            insights::MarqueeTiming{}.tickMs, true, [this] { AdvanceMarquee(); });
        // 18.2: the settle pause in front of the one and only R1 action of the preview column.
        implementation->previewTimer = CreateTimer(PreviewEnrichDelayMs, false, [this]
        {
            if (!implementation || !implementation->previewActive) {
                return;
            }
            RequestPreviewImage(implementation->previewGeneration, implementation->previewPath);
        });
        // PR-2: the settle pause in front of the one document-body request.  With the enrich delay
        // at 0 PreparePreview hands the row to the worker on its own call stack; this timer exists
        // for the hover delay, where a pointer that keeps moving must not issue a round trip per row.
        implementation->documentPreviewTimer = CreateTimer(PreviewEnrichDelayMs, false, [this]
        {
            if (!implementation || !implementation->previewActive) {
                return;
            }
            SearchResult hit;
            std::uint64_t generation = 0;
            {
                std::lock_guard lock{ implementation->mutex };
                if (!implementation->previewActive) {
                    return;
                }
                generation = implementation->previewGeneration;
                hit = implementation->previewHit;
            }
            if (hit.objectId == 0
                || !omni::insights::KindWantsDocumentPreview(hit.kind, hit.path)) {
                return;
            }
            RequestDocumentPreview(generation, hit);
        });
        // KI-06: one shot per send.  A fire that belongs to an arm the previous request left behind
        // re-arms for the remainder instead of cancelling a request that was only just made; only a
        // fire at or past the recorded deadline clears the slot and queues the cancel.
        implementation->documentPreviewDeadlineTimer = CreateTimer(DefaultPreviewDeadlineMs, false,
            [this]
            {
                if (!implementation) {
                    return;
                }
                std::chrono::milliseconds remaining{ 0 };
                {
                    std::lock_guard lock{ implementation->mutex };
                    if (implementation->exitRequested || !implementation->previewActive
                        || implementation->inFlightDocumentPreviewRequestId == 0) {
                        return;
                    }
                    const auto now = std::chrono::steady_clock::now();
                    if (now < implementation->documentPreviewDeadlineAt) {
                        remaining = std::chrono::duration_cast<std::chrono::milliseconds>(
                            implementation->documentPreviewDeadlineAt - now)
                            + std::chrono::milliseconds{ 1 };
                    }
                    else {
                        const std::uint64_t requestId =
                            implementation->inFlightDocumentPreviewRequestId;
                        implementation->inFlightDocumentPreviewRequestId = 0;
                        if (implementation->pendingPreviewCancels.size()
                            < MaxPendingPreviewCancels) {
                            implementation->pendingPreviewCancels.push_back(requestId);
                        }
                    }
                }
                if (remaining.count() > 0) {
                    if (implementation->documentPreviewDeadlineTimer) {
                        implementation->documentPreviewDeadlineTimer.Interval(remaining);
                        implementation->documentPreviewDeadlineTimer.Start();
                    }
                    return;
                }
                implementation->signal.notify_all();
            });
        // KI-2026-11-14-02 pending edge: the wait for the group census a batch duplicate verb
        // depends on.  One shot, armed per verb and never repeating, so an idle window runs no
        // timer at all; an early fire re-arms for the remainder instead of wrapping around.
        implementation->batchExpansionDeadlineTimer = CreateTimer(
            insights::duplicates::kPendingBatchExpansionTimeoutMs, false,
            [this] { ExpirePendingBatchDuplicate(); });
        // PR-3: the same settle pause in front of the page raster.  The timer reads the hit and the
        // generation at fire time, so a pointer that moved on before the pause expired never renders
        // a page for a row the person has left.
        implementation->pdfPageTimer = CreateTimer(PreviewEnrichDelayMs, false, [this]
        {
            if (!implementation || !implementation->previewActive) {
                return;
            }
            SearchResult hit;
            std::uint64_t generation = 0;
            {
                std::lock_guard lock{ implementation->mutex };
                if (!implementation->previewActive) {
                    return;
                }
                generation = implementation->previewGeneration;
                hit = implementation->previewHit;
            }
            if (hit.objectId == 0 || !hit.page || *hit.page == 0
                || !omni::insights::IsPdfPath(hit.path)) {
                return;
            }
            RequestPdfPage(generation, hit, *hit.page);
        });
        implementation->announceTimer = CreateTimer(AnnounceDelayMs, false, [this] { FlushAnnouncement(); });
        implementation->toastTimer = CreateTimer(ToastVisibleMs, false, [this] { HideToast(); });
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
        // Diagnostics only, and they return without creating a timer unless the round count is set.
        StartTabSelfTest();
        StartSessionSelfTest();
        StartDuplicateSelfTest();
        StartOverflowSelfTest();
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
                client.GetSetting(L"gui.invoke_select_all"), false);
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
        // The highlight brushes are literal colors, so a theme switch invalidates them; the first
        // row pass after this rebuilds the pair against ActualTheme.
        implementation->highlightBrushesValid = false;
        implementation->previewBrushesValid = false;
        implementation->rowNamesDirty = true;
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
                // Tick bodies are WinRT delegates, which are noexcept: an exception leaving one is
                // converted to an HRESULT and fail-fasts the process later.
                omni::diag::GuardedBoundary("timer.tick", action);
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
                omni::diag::GuardedBoundary("post.toUi", action);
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

    // The page counterpart of PostRender, deliberately without the coalescer.  Two frames of one
    // answer can be dropped for each other because the newer one describes a superset of what the
    // older would paint; a page reply cannot be dropped at all, because it is the only thing that
    // will ever clear pageRequestInFlight.  Only one page is in flight by construction, so a slot
    // that holds one action is a queue of exactly the right size and a second post is a bug the
    // guard in MergeResultPage already absorbs.
    void MainWindow::PostPageMerge(std::function<void()> action)
    {
        if (!implementation || !action) {
            return;
        }
        bool enqueue = false;
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->pendingPageMerge = std::move(action);
            if (!implementation->pageMergePumpQueued) {
                implementation->pageMergePumpQueued = true;
                enqueue = true;
            }
        }
        if (!enqueue) {
            return;
        }
        if (!implementation->dispatcher.TryEnqueue([weak = get_weak()]
            {
                if (const auto window = weak.get()) {
                    window->RunPageMerge();
                }
            })) {
            // The window is going away and the reply has nowhere to land.  The merge is dropped with
            // the state it would have cleared, which only matters if the window survives, and it
            // does not: a dispatcher that refuses the callback has already stopped pumping UI work.
            std::lock_guard lock{ implementation->mutex };
            implementation->pageMergePumpQueued = false;
            implementation->pendingPageMerge = nullptr;
        }
    }

    void MainWindow::RunPageMerge()
    {
        if (!implementation) {
            return;
        }
        std::function<void()> action;
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->pageMergePumpQueued = false;
            action = std::move(implementation->pendingPageMerge);
            implementation->pendingPageMerge = nullptr;
        }
        if (!action) {
            return;
        }
        // Outside the lock: a merge reads the batch and repaints, and both take the mutex.
        omni::diag::GuardedBoundary("page.merge", action);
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
        omni::diag::GuardedBoundary("render.pump", action);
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
                client.GetSetting(L"gui.invoke_select_all"), false);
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
        // Same invalidation as the reload path: the pair is built from ActualTheme, which the
        // RequestedTheme write above has just changed.
        implementation->highlightBrushesValid = false;
        implementation->previewBrushesValid = false;
        implementation->rowNamesDirty = true;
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
            // 4: the moment the hotkey reached its handler, which is the earliest moment this process
            // is able to name.  Whatever time the message spent queued before the UI thread got to it
            // is not observable from here, so no number in the log claims to include it.  The braces
            // are what let a case own a timestamp at all.
        {
            const auto invokedAt = std::chrono::steady_clock::now();
            if (wParam == HotkeyId && self != nullptr) {
                self->ShowLauncher(invokedAt);
            }
            return 0;
        }
        case WM_CLOSE:
            // The launcher is frameless, but Alt+F4 and the AppWindow close gesture still
            // arrive here.  Closing the window is the person quitting the program, not hiding
            // the pill, so it takes the same path as the tray Exit: owned daemons stop, then
            // WM_QUIT ends the message loop.
            if (self != nullptr) {
                if (self->implementation != nullptr && self->implementation->trayAdded) {
                    Shell_NotifyIconW(NIM_DELETE, &self->implementation->trayIcon);
                    self->implementation->trayAdded = false;
                }
                self->BeginExit();
                return 0;
            }
            break;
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
                self->ShowLauncher(std::chrono::steady_clock::now());
            }
            else if (self != nullptr && lParam == WM_RBUTTONUP) {
                self->ShowTrayMenu();
            }
            return 0;
        case WM_COMMAND:
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayShow) {
                self->ShowLauncher(std::chrono::steady_clock::now());
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayHide) {
                self->HideLauncher();
                return 0;
            }
            if (self != nullptr && HIWORD(wParam) == 0 && LOWORD(wParam) == TrayExpanded) {
                self->ShowLauncherExpanded(std::chrono::steady_clock::now());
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
                self->BeginExit();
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
        TraceAffordance("text-changed");
        if (!implementation) {
            return;
        }
        // 4: a question starts when the person starts asking it, not when the code gets round to
        // opening a trace.  Every consumer below clears this, so a stamp is never inherited by an
        // answer that did not ask for it.
        if (omni::diag::LatencyLog::Instance().Enabled()
            && implementation->pendingInputAt.time_since_epoch().count() == 0) {
            implementation->pendingInputAt = std::chrono::steady_clock::now();
        }
        // An Asian input method builds one word across several keystrokes, and TextChanged fires
        // for every intermediate form: "zhongw" is not a question, it is a syllable on its way to
        // becoming one.  The edit control paints the composition itself, so nothing is hidden --
        // the query simply starts at the committed string.  This is the same guard the key
        // handlers already use, extended to the dispatch that used to fire underneath it.
        if (IsImeComposing(implementation->windowHandle)) {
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
            // The box was emptied, which withdraws the question this stamp belongs to.
            implementation->pendingInputAt = {};
            // P1-04: a blank box is not "no news", it is a request to stop.  Without this the
            // daemon keeps producing a batch that the generation guard then throws away, so the
            // person pays for work they explicitly cancelled.
            RequestCancel();
            std::lock_guard lock{ implementation->mutex };
            implementation->pendingQuery.clear();
            ++implementation->searchGeneration;
            implementation->settledGeometryGeneration = 0;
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
                ShowContextMenuForActiveRow();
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
        if (!implementation || implementation->windowHandle == nullptr) {
            return;
        }
        // The expanded surface is a browsing mode the user chose, so it keeps its place; guide 10.1
        // makes "失焦自动隐藏" a compact-state default with an explicit opt-out for the expanded one.
        // KI-2026-11-17-02: a remembered batch verb and its confirmation are transient states of a
        // click that is still being carried out.  Hiding in either one would clear the query (the
        // census answer is then discarded by generation) or hide the owner of the modal dialog.
        const bool hide = omni::insights::duplicates::ShouldHideLauncherOnFocusLoss(
            implementation->blurHideOnFocusLoss, implementation->expandedBrowse,
            IsWindowVisible(implementation->windowHandle) != FALSE,
            implementation->ownMenuInFlight,
            omni::platform::ShellService::IsSystemContextMenuTracking(),
            implementation->pendingBatchDuplicate.has_value(),
            implementation->duplicateConfirmInFlight);
        if (!hide) {
            return;
        }
        HideLauncher();
    }

    bool MainWindow::StepTypeFilter(bool forward)
    {
        if (!implementation) {
            return false;
        }
        const auto filterPanel = FilterPanel();
        if (!filterPanel || filterPanel.Visibility() != Visibility::Visible) {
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
            ShowContextMenuForActiveRow();
        }
        else if (key == Windows::System::VirtualKey::Application) {
            arguments.Handled(true);
            ShowContextMenuForActiveRow();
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
        if (!implementation) {
            return;
        }
        // The row the pointer named, not whatever happened to be selected: a right-click on the
        // blank padding past the answer names no file and must not open a menu for a stale row.
        const int slot = SlotIndexFromSource(arguments.OriginalSource());
        if (slot < 0) {
            return;
        }
        std::optional<omni::insights::MenuAnchor> anchor =
            MenuAnchorForSlot(slot, arguments.GetPosition(RootGrid()));
        if (!anchor.has_value()) {
            return;
        }
        AbortDuplicateHover();
        implementation->pointerButtonDown = false;
        ResultList().SelectedIndex(slot);
        if (!PinCopyRowForMenu(*anchor)) {
            return;
        }
        ShowSelectedContextMenu(*anchor);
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
        // The decisive question about the same event, asked in _tmp/bench-results/tabwalk: the panel
        // sometimes paints seven rows in twelve milliseconds and sometimes exactly one row per frame,
        // and those are the two answers to "did layout hand me this container, or did the deferred
        // realisation step hand it to me one at a time?".  detail carries the layout flag in bit 16 and
        // the row position in the low bits; the phase rides along as microseconds so an analyser that
        // only reads durations keeps reading a number that means something.
        if (omni::diag::LatencyLog::Instance().Enabled()) {
            // WinUI 3 projects neither InLayoutUpdate nor Phase, so the recycle flag is the one
            // fact left that separates "the panel is building this row" from "the panel is handing
            // the old row back".  The flag is written as its own phase so the gap histogram keeps
            // reading xaml.container unchanged.
            //
            // The read is guarded because it is a cross-apartment property call made from inside a
            // XAML callback, and C++/WinRT turns a failing HRESULT into a C++ exception.  An
            // exception that leaves a XAML event handler does not come back to us: it surfaces as a
            // stowed exception (0xc000027b) inside Microsoft.UI.Xaml.dll and takes the process with
            // it, which is what the first version of this probe did on the very first container.
            // A diagnostic that can kill the thing it is measuring is not a diagnostic.  The same
            // shape is the leading suspect for the IME crash: a throwing property behind a XAML
            // binding or handler has no path back to this code.
            try {
                const std::uint64_t flags =
                    (args.InRecycleQueue() ? 0x10000ull : 0ull)
                    | (static_cast<std::uint64_t>(args.ItemIndex()) + 1ull);
                omni::diag::LatencyLog::Instance().Phase("xaml.container.flag",
                    std::chrono::steady_clock::duration::zero(), flags);
            } catch (...) {
                omni::diag::LatencyLog::Instance().Phase("xaml.container.flag",
                    std::chrono::steady_clock::duration::zero(), 0x80000000ull);
            }
        }
        // The event says which row changed hands and hands over no container for it, and asking
        // the generator for one mid-pass is where a row used to pick up another row's name.  All
        // this can honestly do is say that a pass is owed; SyncRowNames runs it once the list has
        // been laid out and the container can speak for itself.
        implementation->rowNamesDirty = true;
        // Only the selected row owns a moving band.  Any other row changing hands is unrelated to
        // the reveal, and stopping on every streamed container would drag the marquee back to the
        // origin several times per second.
        const std::int32_t selected = ResultList().SelectedIndex();
        if (selected >= 0 && static_cast<std::int64_t>(args.ItemIndex()) == selected) {
            // The container the band lives in is the one being recycled, so the stale viewer is
            // released before the panel takes the row away.
            StopRowMarquee();
            implementation->marqueeDirty = true;
        }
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
                if (slot >= 0
                    && static_cast<std::size_t>(slot) < implementation->rowSlots.size()) {
                    const RowSlot& entry =
                        implementation->rowSlots[static_cast<std::size_t>(slot)];
                    if (insights::IsNoFileRowSlot(entry.listed, entry.copy)) {
                        // The count line belongs to the open group, so holding the pointer there
                        // must not start the leave timer.  It no longer expands anything: guide
                        // 7.2 makes expansion a click, so a pointer that merely passes over the
                        // line leaves the group exactly as the person left it.  Blank padding
                        // belongs to nothing and still closes a hover-opened group.
                        const bool overflow = entry.overflow;
                        AbortDuplicateHover();
                        if (overflow) {
                            if (implementation->collapseTimer) {
                                implementation->collapseTimer.Stop();
                            }
                        }
                        else {
                            ScheduleHoverCollapse();
                        }
                        return;
                    }
                    // Re-entering any row of the open group cancels a leave timer that was armed
                    // when the pointer crossed the gap between two rows.
                    if (implementation->collapseTimer) {
                        implementation->collapseTimer.Stop();
                    }
                }
                const bool copyRow = slot >= 0
                    && static_cast<std::size_t>(slot) < implementation->rowSlots.size()
                    && insights::IsFileRowSlot(
                        implementation->rowSlots[static_cast<std::size_t>(slot)].listed,
                        implementation->rowSlots[static_cast<std::size_t>(slot)].copy)
                    && implementation->rowSlots[static_cast<std::size_t>(slot)].listed < 0
                    && implementation->rowSlots[static_cast<std::size_t>(slot)].copy >= 0;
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
                // Guide 7.2 (revision): a group opens on a click and only on a click.  Hovering a
                // row that owns copies used to arm a delay timer, which made the list feel like it
                // moved under the pointer; the hover path now only makes the row active.
                AbortDuplicateHover();
                return;
            }
            auto parent = Media::VisualTreeHelper::GetParent(element);
            element = parent.try_as<FrameworkElement>();
        }
        AbortDuplicateHover();
        ScheduleHoverCollapse();
    }

    bool MainWindow::HandleNoFileRowPress(int slot)
    {
        if (!implementation || slot < 0
            || static_cast<std::size_t>(slot) >= implementation->rowSlots.size()) {
            return false;
        }
        const RowSlot& entry = implementation->rowSlots[static_cast<std::size_t>(slot)];
        if (!insights::IsNoFileRowSlot(entry.listed, entry.copy)) {
            return false;
        }
        // Read the ownership before PinOverflowGroup rebuilds rowSlots: the reference above is gone
        // the moment the group expands.  A press on the count line still pins the group it counts,
        // so the click does not fold the copy list back into the main answer, and a press on the
        // blank padding past the answer stops the hover timer instead of arming a chevron.
        const bool overflow = entry.overflow;
        implementation->pendingChevronId = 0;
        implementation->pendingExpandId = 0;
        AbortDuplicateHover();
        if (overflow) {
            if (!PinOverflowGroup(slot)) {
                ShowStatus(L"无法展开重复组，请稍后重试");
            }
            if (implementation->collapseTimer) {
                implementation->collapseTimer.Stop();
            }
        }
        omni::diag::LatencyLog::Instance().Phase("overflow.press",
            std::chrono::microseconds{ 0 },
            (overflow ? 1ull : 0ull)
            | (static_cast<std::uint64_t>(slot) << 1)
            | ((static_cast<std::uint64_t>(ResultList().SelectedIndex()) + 1ull) << 16));
        return true;
    }

    void MainWindow::OnResultPointerPressed(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        implementation->pointerButtonDown = true;
        AbortDuplicateHover();
        implementation->pendingChevronId = 0;
        implementation->pendingExpandId = 0;
        // One walk resolves exactly what the pointer landed on and which row it is inside.  The
        // automation id is read before the list-item test: an affordance sits inside the row, so
        // a walk that stopped at the first ListViewItem would never see it.  Capturing the *first*
        // recognised affordance matters: the pointer path climbs from the innermost glyph outward,
        // so the nearest ancestor wins over any outer badge or row container.
        insights::ResultHitAffordance affordance = insights::ResultHitAffordance::Body;
        bool affordanceRecognized = false;
        // An affordance that is already a Button raises Click by itself.  Arming the press/release
        // fallback as well would open the group on release and close it again on Click.
        bool buttonClickWired = false;
        FrameworkElement itemElement = nullptr;
        FrameworkElement element = arguments.OriginalSource().try_as<FrameworkElement>();
        while (element) {
            insights::ResultHitAffordance hit = insights::ResolveHitAffordance(
                Automation::AutomationProperties::GetAutomationId(element));
            // A template-scoped name often does not survive on the runtime element, so the arrow
            // is also recognised by its x:Name; any other empty-id element stays a Body so the
            // innermost wrapper of a plain row still counts as a body click.
            if (hit == insights::ResultHitAffordance::Body && element.Name() == L"ChevronButton") {
                hit = insights::ResultHitAffordance::Chevron;
            }
            if (!affordanceRecognized && hit != insights::ResultHitAffordance::Body
                && hit != insights::ResultHitAffordance::None) {
                affordance = hit;
                affordanceRecognized = true;
                if (element.try_as<Button>() != nullptr) {
                    buttonClickWired = element.Tag() != nullptr;
                }
            }
            if (itemElement == nullptr && element.try_as<ListViewItem>() != nullptr) {
                itemElement = element;
            }
            auto parent = Media::VisualTreeHelper::GetParent(element);
            element = parent.try_as<FrameworkElement>();
        }
        if (itemElement == nullptr) {
            return;
        }
        const int slot = SlotIndexFromSource(itemElement);
        const insights::ResultTapDecision decision = insights::ResolveResultTap(
            affordance, slot, implementation->rowSlots, implementation->rowSlots.size());
        switch (decision.action) {
        case insights::ResultTapAction::ToggleGroup:
            // 13.3: the press arms the toggle and the release performs it, so a drag that
            // starts on the arrow does not flip the group.  A copy row carries its parent's
            // identity, and that identity is the group the arrow belongs to.  A Button hit is
            // left to OnGroupAffordanceClick: only the non-button fallback arms here.
            {
                char trace[256];
                std::snprintf(trace, sizeof trace, "press affordance=%d click=%d slot=%d",
                    static_cast<int>(affordance), buttonClickWired ? 1 : 0, slot);
                TraceAffordance(trace);
            }
            // The three affordances are Buttons in the template, but this page never receives a
            // Click connection for a template element (the generated connector is not compiled),
            // so the Button would swallow the gesture and nothing would toggle.  Arm the release
            // path for a Button too; OnGroupAffordanceClick stays the owner if a future connector
            // does wire Click, and the release path is then the only one that fires.
            if (!buttonClickWired) {
                implementation->pendingChevronId = RowIdFromSource(itemElement);
            }
            break;
        case insights::ResultTapAction::ExpandGroup:
            // A body click opens the group and never closes it.  The release performs the open,
            // and a press that turns into a drag therefore changes nothing; the native list still
            // receives the press unhandled so selection and the inspector keep working.
            implementation->pendingExpandId = RowIdFromSource(itemElement);
            break;
        case insights::ResultTapAction::ExpandOverflow:
            // A row that names no file is a label, not an answer.  Leaving the press unhandled
            // lets the native ListView hand the selection to that label, which is what used to
            // fold the copies back into the main answer.  The press is consumed here, after the
            // helper has pinned the group; the diagnostic walk reaches the same helper, so the
            // two cannot drift.
            // HandleNoFileRowPress reports a failed pin itself, so one failure produces one status.
            // When the hit landed on the overflow Button itself, its Click already owns the
            // gesture: running the press fallback here would pin, rebuild the rows, and then let
            // Click re-resolve a slot that now names a different row, which the helper rejects
            // with a spurious failure bubble.  Leave that case to OnGroupAffordanceClick.
            if (buttonClickWired) {
                break;
            }
            HandleNoFileRowPress(slot);
            arguments.Handled(true);
            break;
        case insights::ResultTapAction::None:
        default:
            break;
        }
    }

    void MainWindow::OnResultPointerReleased(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        implementation->pointerButtonDown = false;
        const std::int64_t expandId = implementation->pendingExpandId;
        implementation->pendingExpandId = 0;
        const std::int64_t pending = implementation->pendingChevronId;
        implementation->pendingChevronId = 0;
        if (expandId != 0) {
            const std::int64_t releasedRowId = RowIdFromSource(arguments.OriginalSource());
            if (releasedRowId == 0 || releasedRowId == expandId) {
                EnsureGroupExpanded(FindRenderedItem(expandId));
            }
        }
        if (pending != 0) {
            char trace[256];
            std::snprintf(trace, sizeof trace, "release pending=%lld", static_cast<long long>(pending));
            TraceAffordance(trace);
            const std::int64_t releasedRowId = RowIdFromSource(arguments.OriginalSource());
            if (releasedRowId == 0 || releasedRowId == pending) {
                HandleChevronToggle(FindRenderedItem(pending));
            }
        }
        // 21.3: pointer interaction must not steal focus away from the text box.
        SearchBox().Focus(FocusState::Programmatic);
    }

    void MainWindow::OnGroupAffordanceClick(IInspectable const& sender, RoutedEventArgs const&)
    {
        if (!implementation || sender == nullptr) {
            return;
        }
        // The affordance is read from the button that raised Click, so the same handler serves the
        // arrow (fold), the count capsules (open only) and the overflow line (open the group in
        // full).  The row is then found through the ListViewItem above it, exactly as the pointer
        // walk does: the automation id lives on the template element, not on the row.
        FrameworkElement source = sender.try_as<FrameworkElement>();
        if (source == nullptr) {
            return;
        }
        const insights::ResultHitAffordance affordance = insights::ResolveHitAffordance(
            Automation::AutomationProperties::GetAutomationId(source));
        if (affordance == insights::ResultHitAffordance::Body
            || affordance == insights::ResultHitAffordance::None) {
            return;
        }
        const int slot = SlotIndexFromSource(sender);
        char trace[256];
        std::snprintf(trace, sizeof trace, "click affordance=%d slot=%d slots=%zu rows=%zu",
            static_cast<int>(affordance), slot, implementation->rowSlots.size(),
            implementation->rows.size());
        TraceAffordance(trace);
        const insights::ResultTapDecision decision = insights::ResolveResultTap(
            affordance, slot, implementation->rowSlots, implementation->rowSlots.size());
        std::snprintf(trace, sizeof trace, "click action=%d row=%d",
            static_cast<int>(decision.action), decision.row);
        TraceAffordance(trace);
        switch (decision.action) {
        case insights::ResultTapAction::ExpandOverflow:
            // The overflow line opens the whole group; a failure pins nothing and the helper
            // reports it through the status bar, so one failed pin produces one message.
            HandleNoFileRowPress(slot);
            break;
        case insights::ResultTapAction::ToggleGroup:
        case insights::ResultTapAction::ExpandGroup:
            if (decision.row < 0
                || static_cast<std::size_t>(decision.row) >= implementation->rows.size()) {
                return;
            }
            // A copy row names no group of its own; ResolveResultTap already returned the parent
            // that owns it, so the group is read from that parent and never from the member.
            {
                const auto owner = FindRenderedItem(
                    implementation->rows[static_cast<std::size_t>(decision.row)].ObjectId());
                if (decision.action == insights::ResultTapAction::ToggleGroup) {
                    HandleChevronToggle(owner);
                }
                else {
                    EnsureGroupExpanded(owner);
                }
            }
            break;
        case insights::ResultTapAction::None:
        default:
            break;
        }
    }

    void MainWindow::OnResultPointerWheelChanged(IInspectable const&, Input::PointerRoutedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        // ScrollViewer marks the wheel handled whenever it actually scrolls, so a plain event
        // subscription only sees the notches it refused.  The handler is registered
        // handled-events-too (see Connect), and the delta is what turns a downward notch into a
        // page request in the preview shape, where the list is exactly one page tall.
        const double delta = arguments.GetCurrentPoint(ResultList()).Properties().MouseWheelDelta();
        {
            // 9.2: scrolling the result list freezes the visible order.
            std::lock_guard lock{ implementation->mutex };
            implementation->resultsInteracted = true;
        }
        SetListScrolling(true);
        AbortDuplicateHover();
        if (delta < 0.0) {
            MaybeExtendOnWheelDown();
        }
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
        // A tab click is a settled interaction, so the geometry of its answer is committed inside the
        // click rather than behind the settle pause and the fold park: left to those, the card reached
        // the height of the answer 300 + 80 ms later -- and later still when Windows coalesced a
        // background window's timers, which put the resize on screen long after the answer and read
        // as a second hitch.  The commitment is done by the marker this flag arms in DispatchSearch,
        // not by the projection painted below it: a provisional slice is filtered from the previous
        // answer, so its row count is a guess and a fold sized to it is a resize the click never owed.
        const RestoreFlag switchCommit{ implementation->filterSwitchCommit };
        implementation->filterSwitchCommit = true;
        // A fold still parked by the keystroke before the click predates the click.
        implementation->parkedHeightDp = 0;
        if (implementation->geometryHoldTimer != nullptr) {
            implementation->geometryHoldTimer.Stop();
        }
        // A tab click is its own question and is measured by its own filter trace.  Any keystroke
        // still parked here predates the click, and the local-answer path further down never
        // dispatches at all, so an unconsumed stamp would date some later, unrelated answer.
        implementation->pendingInputAt = {};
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
            // A local answer is this click's whole answer and dispatches nothing, so the generation
            // it paints on is the one the click started.
            {
                std::lock_guard lock{ implementation->mutex };
                implementation->settledGeometryGeneration = implementation->searchGeneration;
            }
            // filter.switch is the number the user feels, and until now most of it had no name:
            // only the tab write and the label write were timed, so the rest of the click read
            // as one unexplained ~19 ms.  These two halves say whether a click is spent asking
            // the daemon or painting the projection, which are opposite fixes.
            omni::diag::ScopedPhase const paintPhase("filter.paint");
            if (!PaintTypeFilterProjection(query, filterTrace, true)) {
                omni::diag::LatencyLog::Instance().RenderDone(filterTrace, 0, true);
            }
            return;
        }
        {
            omni::diag::ScopedPhase const dispatchPhase("filter.dispatch");
            DispatchSearch(query);
        }
        // DispatchSearch opened a fresh generation for this click and armed it as settled, because
        // filterSwitchCommit is still set here.  Its answer -- not the projection painted below --
        // is the batch whose fold belongs inside the click, so the projection is reported as
        // provisional and cannot spend the marker the answer needs.
        omni::diag::ScopedPhase const paintPhase("filter.paint");
        if (!PaintTypeFilterProjection(query, filterTrace, false)) {
            omni::diag::LatencyLog::Instance().RenderDone(filterTrace, 0, false);
        }
    }

    void MainWindow::NoteTypeFilterCounts(std::vector<SearchResult> const& hits,
        std::wstring const& query, bool more)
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
        implementation->typeFilterCountsMore = more;
        // A batch that finished short of the cap is the whole answer for every tab, so it also
        // supersedes any narrowed count recorded earlier: keeping the old one would let a tab quote
        // a number the authoritative histogram just disproved.
        if (!more) {
            implementation->typeFilterNarrowedCounts = {};
            implementation->typeFilterNarrowedKnown = {};
            implementation->typeFilterNarrowedMore = {};
            implementation->typeFilterNarrowedQuery.clear();
        }
        RefreshTypeFilterLabels(query);
    }

    void MainWindow::NoteNarrowedTypeFilterCount(std::uint32_t filterIndex, std::size_t count,
        std::wstring const& query, bool more)
    {
        const std::uint32_t selected = omni::insights::NormalizeTypeFilterIndex(filterIndex);
        // 全部 is a view over a batch rather than a classification of a row, and a blank query never
        // produces an answer, so neither can own a narrowed count.
        if (selected == omni::insights::TypeFilterAll || omni::insights::IsBlankQuery(query)) {
            return;
        }
        // The slots describe one text.  A different text starts from a clean slate rather than
        // quoting a count from the previous question, which is the same rule the histogram follows.
        if (implementation->typeFilterNarrowedQuery != query) {
            implementation->typeFilterNarrowedCounts = {};
            implementation->typeFilterNarrowedKnown = {};
            implementation->typeFilterNarrowedMore = {};
            implementation->typeFilterNarrowedQuery = query;
        }
        implementation->typeFilterNarrowedCounts[selected] = count;
        implementation->typeFilterNarrowedKnown[selected] = true;
        implementation->typeFilterNarrowedMore[selected] = more;
    }

    void MainWindow::RefreshTypeFilterLabels(std::wstring const& query)
    {
        // The histogram belongs to one query text and to the unfiltered batch of that text.  Once
        // the text changes the tabs fall back to their bare names rather than quoting a number
        // that no longer holds, which is the honest version of a stale count.
        const bool haveCounts = !implementation->typeFilterCountsQuery.empty()
            && implementation->typeFilterCountsQuery == query;
        // Two batches can speak for a tab, and they answer different questions.  A narrowed count is
        // the tab's own answer -- the batch it asked for with an extension set contains only rows of
        // that type -- so it wins whenever it belongs to this text.  The unfiltered histogram is the
        // only number the other five tabs have, and it is only honest for this text as well.
        const bool haveNarrowed = !implementation->typeFilterNarrowedQuery.empty()
            && implementation->typeFilterNarrowedQuery == query;
        const auto label = [this, haveCounts, haveNarrowed](std::uint32_t const index) -> std::wstring
        {
            // Normalized before it indexes the array: the tab count is a compile-time constant, so
            // a stray index must wrap onto a real tab rather than read past the end of it.
            const std::uint32_t normalized = omni::insights::NormalizeTypeFilterIndex(index);
            if (haveNarrowed && implementation->typeFilterNarrowedKnown[normalized]) {
                const std::size_t count = implementation->typeFilterNarrowedCounts[normalized];
                return implementation->typeFilterNarrowedMore[normalized]
                    ? omni::insights::TypeFilterTabLabelMore(index, count)
                    : omni::insights::TypeFilterTabLabel(index, count);
            }
            if (!haveCounts) {
                return omni::insights::TypeFilterTabName(index);
            }
            const std::size_t count = implementation->typeFilterCounts[normalized];
            return implementation->typeFilterCountsMore
                ? omni::insights::TypeFilterTabLabelMore(index, count)
                : omni::insights::TypeFilterTabLabel(index, count);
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
        // The remaining case is a question asked with the ANN leg switched on.  It is still a local
        // answer once the batch in hand is the fused one -- the daemon answers an extension-filtered
        // request with the lexical leg for that filter, every lexical match is by construction inside
        // the fused batch, and a batch that finished below its top-K is the whole of that batch.  A
        // batch that has not had its ANN leg yet proves nothing about the fused answer, so it still
        // goes out on the pipe.
        return !semantic || implementation->unfilteredHitsSemantic;
    }

    // Paints the selected tab out of the batch that is already held.  It goes through RenderResults
    // rather than a copy of its logic, so the pooled rows, the tab histogram, the geometry pass and
    // the preview projection behave identically to a daemon frame -- including refusing a generation
    // this window no longer owns.
    bool MainWindow::PaintTypeFilterProjection(std::wstring const& query, std::uint64_t traceId,
        bool settledAnswer)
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
        RenderResults(generation, std::wstring{}, std::vector<SearchResult>{},
            settledAnswer, traceId, false, false, false,
            &implementation->unfilteredHits);
        if (!settledAnswer && implementation->busyTimer) {
            // A provisional slice is not this click's answer: the daemon is still working on the
            // generation the click dispatched, and the busy hint stays on screen until that frame
            // lands -- whether or not the held batch happened to cover the whole answer before the
            // tab narrowed it.
            implementation->busyTimer.Start();
        }
        return true;
    }

    // The footer under the rows answers two questions that are not the same question: how many results
    // the answer has, and whether the card is holding all of them.  They differ because the batch stops
    // at the daemon's top-K while the card stops at one page, and a footer that conflated them would
    // promise a row the wire cannot deliver -- there is no offset on the pipe, so "load more" only ever
    // means "the rest of what this one batch already returned".  The text is written only when it
    // changed, so paging through a settled answer costs no property writes.
    void MainWindow::RefreshResultTray()
    {
        if (!implementation) {
            return;
        }
        const auto tray = ResultTray();
        if (!tray) {
            return;
        }
        const int pageRows = std::max(1, launcher::VisibleRowsFor(implementation->expandedBrowse));
        const std::size_t listed = implementation->listedHits.size();
        // "More" has two honest sources: rows already folded into the batch but not yet painted, and
        // a wire walk that can still return rows.  Reaching top-K is not a promise that a total
        // exists -- only a reported total says what the answer really holds.
        const bool moreLocal = implementation->candidateHits.size() > listed;
        const bool moreWire = !implementation->pageRequestFailed
            && !implementation->pageRequestExhausted
            && (implementation->candidateNextCursor.has_value()
                || (!implementation->candidateHasTotal
                    && implementation->candidateHits.size() >= implementation->topK));
        const bool held = moreLocal || moreWire;
        const bool capped = !implementation->candidateHasTotal
            && implementation->candidateHits.size() >= implementation->topK;
        const bool show = !implementation->noMatchVisible && listed != 0
            && (launcher::ShowsResultTray(static_cast<long long>(implementation->projectedTotal),
                    pageRows)
                || held);
        // Geometry reads this flag, so it is set even on the way out: a footer that stopped drawing
        // while the card still reserved its line would leave a band of nothing at the bottom.
        implementation->trayVisible = show;
        if (!show) {
            if (const auto more = ResultTrayLoadMore();
                more && more.Visibility() != Visibility::Collapsed) {
                more.Visibility(Visibility::Collapsed);
            }
            if (tray.Visibility() != Visibility::Collapsed) {
                tray.Visibility(Visibility::Collapsed);
            }
            return;
        }
        // The count is what is on the card, not the batch in hand and not top-K: claiming "50+" for a
        // page of seven was a promise the wire could not keep.  A real total is still reported when
        // the daemon sent one.
        std::wstring message;
        if (implementation->candidateHasTotal) {
            const std::wstring total = std::to_wstring(implementation->candidateTotal);
            message = held ? L"共 " + total + L" 个结果 · 继续下滑加载更多"
                           : L"已显示全部 " + total + L" 个结果";
        }
        else {
            const std::wstring shown = std::to_wstring(listed);
            if (held) {
                message = L"已显示前 " + shown + L" 条 · 继续下滑加载更多";
            }
            else if (capped) {
                message = L"已显示前 " + shown + L" 条 · 结果不止这些";
            }
            else {
                message = L"已显示全部 " + shown + L" 个结果";
            }
        }
        const winrt::hstring wanted{ message };
        if (const auto label = ResultTrayText(); label && label.Text() != wanted) {
            label.Text(wanted);
        }
        if (const auto more = ResultTrayLoadMore()) {
            const auto wantedVisibility = held ? Visibility::Visible : Visibility::Collapsed;
            if (more.Visibility() != wantedVisibility) {
                more.Visibility(wantedVisibility);
            }
        }
        if (tray.Visibility() != Visibility::Visible) {
            tray.Visibility(Visibility::Visible);
        }
    }

    // A click on the footer asks the same question the wheel asks.  ExtendResultPage already refuses
    // when a page is in flight, when the walk is exhausted and when the batch is fully on the card,
    // so the button cannot double-spend a page even if the click lands mid-round-trip.
    void MainWindow::OnResultTrayLoadMore(IInspectable const&, Microsoft::UI::Xaml::RoutedEventArgs const&)
    {
        if (!implementation) {
            return;
        }
        ExtendResultPage();
    }

    // Pages the card one viewport deeper into the answer it already holds.  Bounded by construction:
    // the window it asks for grows by one viewport per call, is capped by the row-window constant and
    // again by the render cap, and the function refuses as soon as the batch fits inside the window --
    // which it must, because the batch is at most top-K rows.  So a scroll at the bottom of a long
    // answer stops costing anything once the whole batch is on the card.
    bool MainWindow::ExtendResultPage()
    {
        if (!implementation || implementation->candidateHits.empty()) {
            return false;
        }
        const int pageRows = std::max(1, launcher::VisibleRowsFor(implementation->expandedBrowse));
        const std::size_t window = std::min<std::size_t>(MaxRenderedResults,
            static_cast<std::size_t>(launcher::PagedRowWindow(
                implementation->candidatePage, pageRows)));
        if (implementation->candidateHits.size() > window) {
            ++implementation->candidatePage;
            // Same generation, same tab, same batch: the pass repaints, and the pageExtension flag is
            // what keeps it from reporting a batch that did not arrive.
            RenderResults(implementation->candidateGeneration, std::wstring{},
                std::vector<SearchResult>{}, implementation->lastBatchFinal, 0, false, false, true,
                &implementation->candidateHits);
            return true;
        }
        // The batch in hand is exhausted.  Ask the daemon for the next slice of the same ranking;
        // the reply lands on the worker and MergeResultPage appends it, so a scroll costs a queued
        // job and never a blocked UI thread.
        return RequestNextResultPage();
    }

    // Queues one page request for the answer on screen.  The cursor is the daemon offset into the
    // ranking the first batch was cut from, so the walk stays one coherent order rather than a
    // concatenation of per-call rankings.  Bounded twice: at most one request is in flight, and the
    // card stops at MaxRenderedResults regardless of how much ranking the daemon still has.
    bool MainWindow::RequestNextResultPage()
    {
        if (!implementation) {
            return false;
        }
        // The catch-all tab is the client-side complement of the four named sets -- the daemon has
        // no predicate for "everything those do not claim", so a page requested under that tab would
        // append rows the tab is defined not to show.  It pages locally only.
        if (implementation->typeFilter == omni::insights::TypeFilterOther) {
            return false;
        }
        std::lock_guard lock{ implementation->mutex };
        if (implementation->pageRequestInFlight || implementation->pageRequestExhausted
            || implementation->pageRequestFailed) {
            return false;
        }
        if (implementation->candidateHits.size() >= MaxRenderedResults) {
            implementation->pageRequestExhausted = true;
            return false;
        }
        // The daemon cuts every page from the same fusion window the streamed batch came from
        // (ADR-IPC-WIRE-005), so a streamed answer without a cursor continues exactly where the rows
        // on screen stop.  Starts at zero were the pre-alignment workaround: they folded a prefix the
        // card already held, added nothing, and made one scroll look like a no-op.
        std::uint64_t cursor = static_cast<std::uint64_t>(implementation->candidateHits.size());
        if (implementation->candidateNextCursor.has_value()) {
            cursor = *implementation->candidateNextCursor;
        }
        else if (implementation->candidateHasTotal && implementation->candidateTotal == 0) {
            // The answer is known to be empty; there is nothing to walk.
            implementation->pageRequestExhausted = true;
            return false;
        }
        // The daemon rejects a cursor at or past its ceiling, and beyond it no row is ranked.
        if (cursor >= omni::ipc::wire::MaxTopK) {
            implementation->pageRequestExhausted = true;
            return false;
        }
        implementation->pageRequestInFlight = true;
        implementation->pendingPage = true;
        implementation->pendingPageCursor = cursor;
        implementation->pendingPageEpoch = implementation->answerEpoch;
        implementation->pendingPageGeneration = implementation->candidateGeneration;
        implementation->pendingPageFilter = implementation->typeFilter;
        implementation->pendingPageQuery = implementation->generationQuery;
        implementation->pendingPageTopK = implementation->topK;
        implementation->pendingPageFilters = CurrentFilters();
        implementation->pendingPageOptions = implementation->submittedOptions;
        implementation->signal.notify_all();
        return true;
    }

    // Folds a page reply into the batch the card holds.  Runs on the UI thread, after the worker has
    // done the IPC round trip.  A reply whose epoch, generation or tab has moved on is dropped whole:
    // appending it would describe a ranking the current answer never asked for.  A failed reply ends
    // the walk but keeps the rows already on screen -- a page that could not load is not an answer
    // that went away.
    void MainWindow::MergeResultPage(std::uint64_t generation, std::uint32_t filter,
        std::uint64_t cursor, std::uint64_t epoch, std::vector<SearchResult> hits, bool hasTotal,
        std::size_t total, std::optional<std::uint64_t> nextCursor, std::wstring error)
    {
        if (!implementation) {
            return;
        }
        if (generation != implementation->candidateGeneration || epoch != implementation->answerEpoch
            || filter != implementation->candidateFilter) {
            return;
        }
        // The cursor identifies the request, not just the answer: a duplicate or retried reply for an
        // older offset has the same generation, epoch and tab, and folding it again would move the
        // walk backwards over rows the card already holds.  Only RequestNextResultPage writes this
        // field, and it writes it on the UI thread, which is where this comparison runs.
        if (cursor != implementation->pendingPageCursor) {
            return;
        }
        implementation->pageRequestInFlight = false;
        if (!error.empty()) {
            implementation->pageRequestFailed = true;
            RefreshResultTray();
            return;
        }
        if (hasTotal) {
            implementation->candidateTotal = total;
            implementation->candidateHasTotal = true;
        }
        // Fold exactly like the display boundary does: object id first, then the normalized path, and
        // the better score wins.  Order is otherwise the ranking order, so a page appends behind the
        // rows already read instead of re-sorting under the person.
        const std::size_t before = implementation->candidateHits.size();
        std::vector<SearchResult> merged;
        merged.reserve(std::min<std::size_t>(MaxRenderedResults, before + hits.size()));
        std::unordered_set<std::uint64_t> seenIds;
        std::unordered_set<std::wstring> seenPaths;
        seenIds.reserve(before);
        seenPaths.reserve(before);
        for (SearchResult& hit : implementation->candidateHits) {
            if (hit.objectId != 0) {
                seenIds.insert(hit.objectId);
            }
            if (!hit.path.empty()) {
                seenPaths.insert(NormalizePathKey(TrimTrailingSeparators(hit.path)));
            }
            merged.push_back(std::move(hit));
        }
        std::size_t added = 0;
        for (SearchResult& hit : hits) {
            std::wstring pathKey;
            if (!hit.path.empty()) {
                pathKey = NormalizePathKey(TrimTrailingSeparators(hit.path));
            }
            if ((hit.objectId != 0 && seenIds.count(hit.objectId) != 0)
                || (!pathKey.empty() && seenPaths.count(pathKey) != 0)) {
                continue;
            }
            if (merged.size() >= MaxRenderedResults) {
                break;
            }
            if (hit.objectId != 0) {
                seenIds.insert(hit.objectId);
            }
            if (!pathKey.empty()) {
                seenPaths.insert(std::move(pathKey));
            }
            merged.push_back(std::move(hit));
            ++added;
        }
        implementation->candidateHits = std::move(merged);
        implementation->candidateNextCursor = nextCursor;
        if (!nextCursor.has_value()) {
            implementation->pageRequestExhausted = true;
        }
        if (implementation->candidateHits.size() >= MaxRenderedResults) {
            implementation->pageRequestExhausted = true;
        }
        // One viewport deeper per delivered page, but only when the page actually widened the answer:
        // the cursor-zero fold of a streamed batch normally adds a handful of boundary rows, and an
        // empty fold must not turn the wheel into a page turn that shows nothing new.
        if (added > 0) {
            ++implementation->candidatePage;
            // The gate stays spent: the cooldown in MaybeExtendOnWheelDown re-opens it, so a fast
            // scroll walks one page at a time instead of one page per round trip.
            RenderResults(implementation->candidateGeneration, std::wstring{},
                std::vector<SearchResult>{}, implementation->lastBatchFinal, 0, false, false, true,
                &implementation->candidateHits);
            return;
        }
        // No new row, but the walk advanced: repaint the footer so the count and the "more" state
        // stay honest without paying for a row pass.
        RefreshResultTray();
    }

    // The scroll position is the only signal that someone has run out of rows, and reading it is
    // cheap: the viewer is found by walking a bounded stretch of the visual tree, and the answer is
    // three doubles.  One row of tolerance is what makes the next page arrive before the last one runs
    // out rather than after the wheel has hit a wall.
    void MainWindow::MaybeExtendForScroll()
    {
        if (!implementation || implementation->candidateHits.empty()) {
            return;
        }
        auto const viewer = FindListScrollViewer(ResultList(), 0);
        if (!viewer) {
            return;
        }
        const double rowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        if (!launcher::ScrolledNearEndDp(viewer.ExtentHeight(), viewer.ViewportHeight(),
                viewer.VerticalOffset(), rowHeightDp)) {
            return;
        }
        ExtendResultPage();
    }

    // The preview shape has no scroll extent to run out of, so the wheel has to be read as the
    // request itself.  Bounded by the same page window ExtendResultPage already enforces, and by
    // the one-page-per-gesture gate, so a flick cannot walk the batch faster than a settle cycle.
    void MainWindow::MaybeExtendOnWheelDown()
    {
        if (!implementation || implementation->candidateHits.empty()) {
            return;
        }
        const bool held = implementation->candidateHits.size() > implementation->listedHits.size();
        bool nearEnd = false;
        if (implementation->listScrollable) {
            if (auto const viewer = FindListScrollViewer(ResultList(), 0)) {
                const double rowHeightDp = implementation->density == insights::GuiDensity::Compact
                    ? CompactResultRowHeightDp
                    : ResultRowHeightDp;
                nearEnd = launcher::ScrolledNearEndDp(viewer.ExtentHeight(),
                    viewer.ViewportHeight(), viewer.VerticalOffset(), rowHeightDp);
            }
        }
        const auto now = std::chrono::steady_clock::now();
        const long long sincePage = std::chrono::duration_cast<std::chrono::milliseconds>(
            now - implementation->wheelPageConsumedAt).count();
        // A spent page re-opens after the cooldown even when the gesture never settles, so a long
        // continuous scroll still walks one page at a time instead of stopping at page one.
        const bool consumed = implementation->wheelPageConsumed
            && !launcher::WheelPageCooldownElapsed(true, sincePage, WheelPageCooldown.count());
        if (!launcher::WheelPullsNextPage(held, implementation->listScrollable, nearEnd, consumed)) {
            return;
        }
        if (ExtendResultPage()) {
            implementation->wheelPageConsumed = true;
            implementation->wheelPageConsumedAt = now;
        }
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
        // Taken and cleared before anything can leave this function.  Every early exit below -- a
        // box that went blank, a query over the byte cap -- is a dispatch that opens no trace, so a
        // stamp allowed to outlive them would date the next unrelated answer by however long the
        // person paused between the two questions.
        const std::chrono::steady_clock::time_point inputAt = implementation->pendingInputAt;
        implementation->pendingInputAt = {};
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
                // A blank box is not a click's question, so it owns no settled geometry either.
                implementation->settledGeometryGeneration = 0;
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
        // Only a new generation is the answer to that keystroke.  A semantic refine sits behind the
        // settle pause deliberately, so dating it from the keystroke would book an intentional wait
        // as latency; its line honestly reports inputQueueMs=-1.
        if (newGeneration) {
            omni::diag::LatencyLog::Instance().MarkInputAt(traceId, inputAt);
        }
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
                // A keystroke is a typing burst, not a click: it must not inherit a click's marker, or
                // its final batch would fold through a pause it is not part of.  A dispatch made from
                // a tab click arms its own generation instead, so that answer folds inside the click.
                implementation->settledGeometryGeneration = implementation->filterSwitchCommit
                    ? implementation->searchGeneration
                    : 0;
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
        const auto resultsHost = ResultsHost();
        const bool surfaceShown = resultsHost && resultsHost.Visibility() == Visibility::Visible;
        // A tab click re-asks the same query under a narrower tab, so the card the person is looking
        // at is still the right card: folding it to the chrome height and growing it back to the
        // answer was two window resizes per click, and the pair is what read as a hitch.  Only the
        // settled answer the click itself armed may commit the geometry.
        const bool keepSurface = surfaceShown || implementation->filterSwitchCommit;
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
        SetElementVisibility(FilterPanel(), Visibility::Visible);
        // mock 2/3/4 carry no permanent status row, so the row only earns height when it has
        // something the person still has to read: a notice.  The busy hint asks for the row
        // itself, in ShowBusy.
        const auto statusText = StatusText();
        SetStatusPanelVisible(statusText && !statusText.Text().empty());
        if (keepSurface) {
            // Leave the card exactly as it stands; RenderResults resizes it once the batch is here,
            // so nothing moves while the new answer is in flight.
            SetElementVisibility(resultsHost, Visibility::Visible);
        }
        else {
            SetElementVisibility(resultsHost, Visibility::Collapsed);
            AdjustWindowBounds(SearchBoxHeightDp + ResultChromeHeightDp, false);
        }
    }

    void MainWindow::SearchWorker()
    // A worker thread is a thread entry point: nothing above it can report a
    // failure, so an exception that escapes becomes std::terminate and the launcher
    // disappears.  The loop loses one feature instead, and the log says which.
    try
    {
        SearchClient client;
        while (true) {
            std::wstring query;
            SearchFilters filters;
            SearchOptions options;
            std::uint64_t generation = 0;
            std::uint64_t traceId = 0;
            // A page job is taken only when the query queue is empty, so a keystroke always outranks
            // a scroll.  The copy is taken under the mutex that guards the pending slots; the fields
            // themselves stay untouched afterwards, because MergeResultPage matches the reply against
            // the cursor that asked for it and a cleared cursor would refuse every answer.
            bool pageJob = false;
            std::uint64_t pageCursor = 0;
            std::uint64_t pageEpoch = 0;
            std::uint64_t pageGeneration = 0;
            std::uint32_t pageFilter = 0;
            std::size_t pageTopK = 0;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested || !implementation->pendingQuery.empty()
                        || implementation->pendingPage;
                });
                if (implementation->exitRequested) {
                    return;
                }
                if (!implementation->pendingQuery.empty()) {
                    query = implementation->pendingQuery;
                    filters = implementation->pendingFilters;
                    options = implementation->submittedOptions;
                    generation = implementation->searchGeneration;
                    traceId = implementation->pendingTraceId;
                    implementation->pendingTraceId = 0;
                    implementation->pendingQuery.clear();
                    implementation->searchInFlight = true;
                }
                else {
                    pageJob = true;
                    pageCursor = implementation->pendingPageCursor;
                    pageEpoch = implementation->pendingPageEpoch;
                    pageGeneration = implementation->pendingPageGeneration;
                    pageFilter = implementation->pendingPageFilter;
                    pageTopK = implementation->pendingPageTopK;
                    query = implementation->pendingPageQuery;
                    filters = implementation->pendingPageFilters;
                    options = implementation->pendingPageOptions;
                    implementation->pendingPage = false;
                }
            }
            if (pageJob) {
                // One bounded page cut from the same ranking the streamed batch came from.  The reply
                // leaves this thread through PostPageMerge, which is the only path that can clear the
                // in-flight flag, so a transport failure still ends the walk instead of wedging it.
                SearchRequest pageRequest;
                pageRequest.query = std::move(query);
                pageRequest.topK = pageTopK;
                pageRequest.filters = std::move(filters);
                pageRequest.options = std::move(options);
                SearchReply pageReply;
                try {
                    pageReply = client.SearchPage(pageRequest, pageCursor);
                } catch (...) {
                    pageReply.hits.clear();
                    pageReply.nextCursor.reset();
                    pageReply.hasTotal = false;
                    pageReply.error = L"daemon is unavailable";
                }
                PostPageMerge([this, pageGeneration, pageFilter, pageCursor, pageEpoch,
                    hasTotal = pageReply.hasTotal, total = pageReply.total,
                    nextCursor = pageReply.nextCursor, error = std::move(pageReply.error),
                    hits = std::move(pageReply.hits)]
                {
                    MergeResultPage(pageGeneration, pageFilter, pageCursor, pageEpoch,
                        std::move(hits), hasTotal, total, nextCursor, std::move(error));
                });
                continue;
            }

            omni::diag::LatencyLog::Instance().WorkerStart(traceId);
            SearchRequest request;
            request.query = query;
            request.topK = implementation->topK;
            request.filters = std::move(filters);
            request.options = std::move(options);
            // Read once here, outside the stream callback.  Whether the ANN leg was asked for is a
            // property of the request this worker owns, and the callback is written so that it holds
            // nothing but what it needs -- reading the request from inside it would mean capturing it.
            const bool semanticRequested = request.options.semantic;
            omni::diag::LatencyLog::Instance().RequestSent(traceId);
            SearchReply reply;
            try {
                reply = client.StreamSearchFiltered(request,
                [this, generation, traceId, semanticRequested](SearchReply const& batch)
            {
                omni::diag::LatencyLog::Instance().CountFrame(traceId);
                if (!batch.startFrame) {
                    omni::diag::LatencyLog::Instance().FirstFrame(traceId,
                        static_cast<std::uint32_t>(batch.hits.size()));
                }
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
                        // Start has no ranking. Painting it would discard the
                        // previous generation's reusable rows just before the
                        // lexical batch arrives, and reset the reorder window.
                        if (batch.startFrame) {
                            return;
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
                    // Read on the worker, not on the UI thread.  Whether the ANN leg was asked for is a
                    // property of the frame being painted, not of whatever the box has moved on to
                    // asking by the time the UI thread gets here, and submittedOptions has already
                    // moved ahead of a refine that is in flight.
                    const bool semanticFrame = semanticRequested;
                    PostRender([this, generation, traceId, semanticFrame, error = std::move(error),
                        hits = std::move(hits)]
                    {
                        RenderResults(generation, error, std::move(hits), false, traceId, false,
                            semanticFrame);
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
                const bool semanticFrame = request.options.semantic;
                omni::diag::LatencyLog::Instance().FinalFrame(traceId,
                    static_cast<std::uint32_t>(hits.size()));
                PostRender([this, generation, traceId, refineAfterEmpty, semanticFrame,
                    error = std::move(reply.error), hits = std::move(hits)]
                {
                    RenderResults(generation, error, std::move(hits), true, traceId, refineAfterEmpty,
                        semanticFrame);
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
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.search", std::current_exception());
    }

    void MainWindow::RenderResults(std::uint64_t generation, std::wstring const& error,
        std::vector<SearchResult> hits, bool final, std::uint64_t traceId, bool refineFollows,
        bool semanticFrame, bool pageExtension, std::vector<SearchResult> const* heldBatch)
    {
        if (!implementation) {
            return;
        }
        std::wstring batchQuery;
        bool filteredBatch = false;
        bool settledFrame = false;
        {
            std::lock_guard lock{ implementation->mutex };
            if (generation != implementation->searchGeneration) {
                return;
            }
            batchQuery = implementation->generationQuery;
            filteredBatch = implementation->generationUsesExtensionFilter;
            // The marker is read and spent under the same lock that vouches for the generation, and
            // only a frame that is the whole answer may spend it: a page turn is more of the same
            // answer and a provisional projection is not the answer at all.  A failed answer is not
            // an answer either, so an error frame must not spend it.
            if (error.empty()
                && omni::insights::LauncherFoldFrameMaySpendMarker(final, pageExtension)) {
                settledFrame = omni::insights::LauncherFoldBatchIsSettled(
                    final, generation, implementation->settledGeometryGeneration);
                if (settledFrame) {
                    implementation->settledGeometryGeneration = 0;
                }
            }
        }
        // Rows are painted against the question they answer.  A streamed frame can arrive while
        // the person is already typing the next word, so the query is stamped from the generation
        // under the lock above rather than read from the input box down here.  A change owes a
        // naming pass even when the row objects themselves did not move, because the highlighters
        // live on the containers and not on the bound items.
        if (implementation->highlightQuery != batchQuery) {
            implementation->highlightQuery = batchQuery;
            implementation->rowNamesDirty = true;
            implementation->rowHighlightRetryBudget = 3;
            // A list whose rows did not move raises no LayoutUpdated, so a query change has to
            // ask for its own pass; without it the previous question's ranges stay on screen.
            ScheduleRowHighlightSync();
            // The passage is painted from the same query as the rows.  A streamed frame can replace
            // the answer while the selected row itself is not re-prepared, so the text column is
            // repainted here instead of keeping the previous question's colours.  The painter is
            // bounded, and this block only runs when the query actually changed.
            if (implementation->documentPreviewShown) {
                if (auto preview = DetailsPreview()) {
                    EnsurePreviewBrushes();
                    EnsureHighlightBrushes();
                    PaintDocumentPreview(preview, implementation->documentPreviewView,
                        implementation->previewLabelBrush, implementation->previewToneBrush,
                        implementation->highlightQuery,
                        implementation->documentPreviewHighlightSpans,
                        implementation->documentPreviewEvidenceSnippet,
                        implementation->exactHighlightBrush,
                        implementation->similarHighlightBrush);
                }
            }
        }
        // A page window belongs to an answer, not to a render pass.  A new generation is a new
        // question and a different type tab is a different narrowing of it, so either one starts
        // again at the top of its own answer; a later frame for the same question -- the streamed
        // batch, the semantic refine, a local tab projection -- keeps whatever depth the person has
        // scrolled to, because yanking a card back to row one under someone who is reading row
        // thirty is the one thing a streaming answer must never do.
        // A pending group verb is cancelled here when the rows it was captured from are retired.
        // That notice has to survive the status clear below, so it is remembered and re-posted
        // after the panel geometry has settled instead of being wiped with the old answer.
        const bool droppedPendingBatch =
            (generation != implementation->candidateGeneration
                || implementation->typeFilter != implementation->candidateFilter)
            && implementation->pendingBatchDuplicate.has_value();
        if (generation != implementation->candidateGeneration
            || implementation->typeFilter != implementation->candidateFilter) {
            implementation->candidateGeneration = generation;
            implementation->candidateFilter = implementation->typeFilter;
            // The rows that named this verb are about to be replaced, so the pin is reset by the
            // render pass that follows; collapsing it here would rebuild rows that are already
            // on their way out.
            CancelPendingBatchDuplicate(winrt::hstring{}, false);
            // KI-2026-11-14-04: a new question is a new answer, so every cached group answer and
            // every queued expansion belongs to a generation the pointer can no longer open.
            implementation->expansionCache.Clear();
            {
                std::lock_guard lock{ implementation->mutex };
                implementation->groupExpansionRequests.clear();
            }
            implementation->candidatePage = 1;
            // A new question retires the walk into the old answer: its cursor indexes a ranking
            // this query never asked for, and its epoch is what drops a page reply that is still
            // on the wire.  The pending page is cleared under the mutex because the worker owns it.
            implementation->candidateNextCursor.reset();
            implementation->candidateTotal = 0;
            implementation->candidateHasTotal = false;
            implementation->pageRequestInFlight = false;
            implementation->pageRequestExhausted = false;
            implementation->pageRequestFailed = false;
            ++implementation->answerEpoch;
            {
                std::lock_guard lock{ implementation->mutex };
                implementation->pendingPage = false;
            }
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
        // The one frame a tab click's marker may be spent on: the final batch of the generation the
        // click started, decided above.  The geometry pass clears this on read, so no later pass can
        // inherit it.
        implementation->lastBatchSettled = settledFrame;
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
                    // paints from, and it certainly does not prove that the ANN leg ran.
                    implementation->unfilteredHits.clear();
                    implementation->unfilteredHitsQuery.clear();
                    implementation->unfilteredHitsComplete = false;
                    implementation->unfilteredHitsSemantic = false;
                    implementation->unfilteredHitsGeneration = 0;
                    // A failed answer is not the answer a tab click was promised, so the marker it
                    // armed retires here.  Leaving it armed would let a later frame of the same
                    // generation -- a retry, a refine -- fold as though the click had been answered
                    // without ever showing the fold was owed to a batch that succeeded.
                    implementation->settledGeometryGeneration = 0;
                }
            }
            ResetRendered();
            implementation->trayVisible = false;
            SetElementVisibility(ResultTray(), Visibility::Collapsed);
            const std::wstring message = omni::ipc::IsDaemonTransportFailure(error)
                ? std::wstring{ L"正在重新连接索引服务\x2026" }
                : L"搜索失败：" + error;
            ShowStatus(winrt::hstring{ message });
            SetStatusPanelVisible(true);
            SetElementVisibility(FilterPanel(), Visibility::Visible);
            if (filteredBatch) {
                RefreshTypeFilterLabels(batchQuery);
            }
            else {
                NoteTypeFilterCounts({}, batchQuery, false);
            }
            SetNoMatchVisible(final);
            UpdateResultGeometry(false);
            // A failed answer owes no picture either.  ResetRendered drops the rows without touching
            // the preview on purpose -- every caller repaints what it is about to show -- and here
            // what it shows is an empty list, so the picture of the file that is no longer listed has
            // to be withdrawn before the inspector decides what the column has left to describe.
            ClearPreview();
            UpdateDetailsPanel();
            omni::diag::LatencyLog::Instance().RenderDone(traceId, 0, final);
            return;
        }
        // Defensive fold at the display boundary: the daemon already folds content groups and
        // nested-root aliases, but an older daemon or a partially assembled batch must not paint
        // the same physical file twice.  Deduping before the counts keeps the tab totals, the
        // projected total, the page window and the listed rows describing one answer.  A batch this
        // window recorded was folded on the way in, so folding it again spends a pass and an
        // allocation to prove that the answer is still the same answer -- which is what a tab click
        // used to do, and it measured 1.6 ms of an 18 ms paint.
        // Whether the batch is the whole answer.  Measured before the fold below: folding only
        // shrinks the batch, so a batch that filled the cap is still "more" even if a duplicate
        // row was dropped on the way in -- a count that only ever under-claims is honest either
        // way.  Without a daemon total, only a final batch short of the top-K cap can prove that
        // no matching row exists outside it.
        const std::size_t batchRows = heldBatch != nullptr ? heldBatch->size() : hits.size();
        const bool moreRowsThanBatch = !(final && batchRows < implementation->topK);
        if (heldBatch == nullptr) {
            hits = omni::insights::DedupeHits(std::move(hits),
                [](SearchResult const& hit) { return hit.objectId; },
                [](SearchResult const& hit) {
                    return hit.path.empty()
                        ? std::wstring{}
                        : NormalizePathKey(TrimTrailingSeparators(hit.path));
                },
                [](SearchResult const& candidate, SearchResult const& current) {
                    return candidate.score > current.score;
                });
        }
        phase("render.dedupe", heldBatch != nullptr ? heldBatch->size() : hits.size());
        // Counted here, before the projection and before the render cap.  An unfiltered batch is the
        // only batch that can speak for all six tabs, so it owns the histogram.  An answer that
        // carries an extension set speaks for exactly one tab: recounting it into the histogram
        // would report five zeros and one total, so its row count is recorded on that tab alone and
        // the histogram is left describing the unfiltered batch it came from.
        if (filteredBatch) {
            // A page turn is more of an answer already counted, and its rows arrive under the same
            // tab, so recounting it would only let the label chase a window that grows with the
            // scroll.  The first batch is what the tab's own count describes.
            if (!pageExtension) {
                // A provisional projection and a local answer paint from the batch this window
                // already holds, and only that batch can say how many of its rows are in this tab.
                // Reading the incoming frame there reports zero for every filtered repaint -- the
                // rows live in the held batch -- and would overwrite a count the daemon just sent.
                std::vector<SearchResult> const& counted =
                    heldBatch != nullptr ? *heldBatch : hits;
                // A frame with no rows that is not the whole answer is a provisional projection or
                // an empty streamed frame.  It cannot prove the tab holds nothing, so it records
                // nothing; a final empty batch is a real answer of zero.
                if (!counted.empty() || final) {
                    std::size_t matching = 0;
                    for (SearchResult const& hit : counted) {
                        if (omni::insights::MatchesTypeFilter(
                                implementation->typeFilter, hit.kind, hit.path)) {
                            ++matching;
                        }
                    }
                    NoteNarrowedTypeFilterCount(implementation->typeFilter, matching, batchQuery,
                        moreRowsThanBatch);
                }
                RefreshTypeFilterLabels(batchQuery);
            }
        }
        else if (pageExtension || heldBatch != nullptr) {
            // The histogram, the six labels and the batch kept for the tabs all describe an answer
            // that has just arrived.  A page turn is the same answer with more of it on screen, so
            // recounting it would spend a keystroke's worth of label writes to say nothing, and
            // re-recording the batch would let the window into it masquerade as the whole of it.
            // A tab painted from the recorded batch is the same case from the other side: the
            // numbers already on the labels are the numbers for this exact batch, and writing the
            // batch back over itself was a second deep copy of all fifty hits per click.
        }
        else {
            NoteTypeFilterCounts(hits, batchQuery, moreRowsThanBatch);
            // Keep the whole batch for the six tabs to be projected from -- recorded before the
            // projection and before the render cap have had their say, because a tab has to be able
            // to answer for rows the cap trimmed.  An answer that finished short of the cap cannot
            // have a matching file outside it, and that is what later lets a tab paint from here
            // instead of waiting for the pipe.
            std::lock_guard lock{ implementation->mutex };
            if (generation == implementation->searchGeneration) {
                const bool freshBatch = generation != implementation->unfilteredHitsGeneration
                    || implementation->unfilteredHitsQuery != batchQuery;
                implementation->unfilteredHitsGeneration = generation;
                implementation->unfilteredHitsQuery = batchQuery;
                implementation->unfilteredHits = hits;
                implementation->unfilteredHitsComplete
                    = final && hits.size() < implementation->topK;
                if (freshBatch) {
                    implementation->unfilteredHitsSemantic = false;
                }
                if (semanticFrame && final) {
                    implementation->unfilteredHitsSemantic = true;
                }
            }
        }
        // The type tabs are a projection over this batch: the counts above read the whole batch and
        // the list below shows the selected slice, which is why the tab that is underlined reports a
        // total larger than the rows on screen.  Projecting before the cap also means the cap trims
        // what the person can reach rather than what was counted.
        phase("render.counts", heldBatch != nullptr ? heldBatch->size() : hits.size());
        // Narrow to the selected tab.  A held batch belongs to the window, so its slice is copied
        // rather than moved out -- which is still the cheap direction, because a tab usually matches
        // a fraction of the batch while the call site copy it replaces was the whole of it.
        if (heldBatch != nullptr) {
            if (pageExtension) {
                // The batch kept for paging is already narrowed to this tab, and the page window
                // below reads it directly, so there is nothing to narrow here.
            }
            else if (implementation->typeFilter == omni::insights::TypeFilterAll) {
                hits = *heldBatch;
            }
            else {
                hits.reserve(heldBatch->size());
                for (SearchResult const& hit : *heldBatch) {
                    if (omni::insights::MatchesTypeFilter(
                        implementation->typeFilter, hit.kind, hit.path)) {
                        hits.push_back(hit);
                    }
                }
            }
        }
        else if (implementation->typeFilter != omni::insights::TypeFilterAll) {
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
        // One answer, one page window.  The batch stays whole in candidateHits and the card is handed
        // the first rows of it, because a batch of fifty used to become fifty live rows to answer a
        // question whose first page is seven -- and a pass that clears fourteen to fifty live rows
        // measured 27..73 ms, about 1.4 ms per item notification, which is the lag this paging exists
        // to remove.  The render cap stays as the outer bound on the window, so paging deeper into one
        // answer can never grow the visual tree past what the card was already allowed to hold.
        // The answer this pass pages from: the narrowed batch in hand, or -- for a page turn inside
        // a batch the window already keeps -- that batch itself, read without a copy.
        std::vector<SearchResult> const& source
            = pageExtension && heldBatch != nullptr ? *heldBatch : hits;
        implementation->projectedTotal = source.size();
        const int pageRows = std::max(1, launcher::VisibleRowsFor(implementation->expandedBrowse));
        const std::size_t rowWindow = std::min<std::size_t>(MaxRenderedResults,
            static_cast<std::size_t>(launcher::PagedRowWindow(
                implementation->candidatePage, pageRows)));
        // The row pass pads a short answer out to one page so that a type tab can replace the
        // answer without taking containers away from the panel.  Releasing a realized container
        // costs about what painting one does -- 1.77..2.13 ms each, six of them in a row on a
        // switch to a shorter tab -- and the padded positions come out of the same position-keyed
        // pool, so the differ below finds nothing to move.  The window is the page and not the
        // paged window: positions past one page only exist while the answer itself fills them, so
        // a deep page can never inflate the padding held under a short answer.  Both shapes pad
        // now.  An answer-shaped card has no room for positions it does not show, which is why the
        // list is told it may not scroll while the answer fits one page (see UpdateResultGeometry).
        implementation->rowWindow = static_cast<std::size_t>(pageRows);
        std::vector<SearchResult> page;
        page.reserve(std::min(source.size(), rowWindow));
        for (std::size_t index = 0; index < source.size() && index < rowWindow; ++index) {
            page.push_back(source[index]);
        }
        // A page turn arrives holding a copy of the batch the card already has, so refreshing it here
        // would copy the whole answer to record that nothing new arrived.
        if (!pageExtension) {
            implementation->candidateHits = std::move(hits);
            implementation->wheelPageConsumed = false;
        }
        hits = std::move(page);
        phase("render.project", hits.size());
        // 33: streaming batches reuse the bound ResultItem instances instead of rebuilding every
        // row, so a late batch costs one pass over the changed tail rather than a full visual-tree
        // rebuild.  The reuse is keyed on the position in the page (see rowPool) and not on the
        // file, because the reuse the panel actually pays for is the container's, not the object's.
        // RenderItem writes every property the row template binds and compares before it writes, so
        // a slot that changes occupant repaints only the parts that differ from the last occupant.
        std::vector<winrt::OmniRepere::ResultItem> next;
        next.reserve(hits.size());
        for (std::size_t index = 0; index < hits.size(); ++index) {
            if (index == implementation->rowPool.size()) {
                implementation->rowPool.push_back(make<implementation::ResultItem>());
                implementation->poolBlank.push_back(0);
            }
            winrt::OmniRepere::ResultItem const& item = implementation->rowPool[index];
            implementation->poolBlank[index] = 0;
            RenderItem(item, hits[index]);
            next.push_back(item);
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
            implementation->fullyExpandedObjectId = 0;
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
        if (implementation->pendingExpandId != 0
            && FindRenderedItem(implementation->pendingExpandId) == nullptr) {
            implementation->pendingExpandId = 0;
        }
        // A batch that removed one member of an open group asked for that group to stay open.
        // Re-pin it before the expansion pass so the surviving members are rebuilt in place
        // instead of folding the group back to the main list.  The row may legitimately be gone
        // (the whole group was asked for), and then there is nothing to keep open.
        if (implementation->pendingKeepExpandedObjectId != 0) {
            const std::int64_t keepId = implementation->pendingKeepExpandedObjectId;
            implementation->pendingKeepExpandedObjectId = 0;
            if (FindRenderedItem(keepId) != nullptr) {
                std::optional<insights::duplicates::GroupToken> token;
                std::uint16_t similar = 0;
                {
                    std::lock_guard lock{ implementation->mutex };
                    for (SearchResult const& listed : implementation->listedHits) {
                        if (static_cast<std::int64_t>(listed.objectId) == keepId) {
                            token = listed.groupToken;
                            similar = listed.similar;
                            break;
                        }
                    }
                }
                if (token || similar != 0) {
                    implementation->pinnedObjectId = keepId;
                    implementation->hoverObjectId = 0;
                    if (token) {
                        RequestGroupExpansion(*token, generation);
                    }
                    if (similar != 0) {
                        RequestSimilarExpansion(keepId, generation);
                    }
                }
            }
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
        const int activeRow = SyncRowSlots(false);
        phase("rows.slots", implementation->rows.size());
        // Only a new active row needs a layout pass: scrolling to the row already on screen was a
        // full measure on every repaint and bought nothing.  There used to be a third trigger here,
        // "the collection was just reset", because a reset drops the scroll offset and the card then
        // has to re-anchor.  The row pass no longer resets -- it moves the changed middle -- so the
        // offset survives a batch and the anchor only follows the row the person is on.
        if (activeRow >= 0
            && (activeRow != implementation->lastActiveRow
                || generation != implementation->lastActiveGeneration)) {
            ScrollRowIntoView(ResultList(), activeRow);
            implementation->lastActiveRow = activeRow;
            implementation->lastActiveGeneration = generation;
        }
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
        const auto statusText = StatusText();
        const auto busyText = BusyText();
        if (final && statusText && !statusText.Text().empty()) {
            statusText.Text(L"");
        }
        SetStatusPanelVisible((busyText && busyText.Visibility() == Visibility::Visible)
            || (statusText && !statusText.Text().empty()));
        if (droppedPendingBatch) {
            ShowStatus(L"搜索结果已更新，删除操作已取消；请重新选择");
        }
        // The type tabs are always part of the results surface.  Gating them on the query text made
        // the row appear for a `文档:` prefix and vanish for a plain word, which the mockups never do.
        SetElementVisibility(FilterPanel(), Visibility::Visible);
        SetNoMatchVisible(showNoMatch);
        // Before the geometry batch opens, because the tray is one of the bands the pass commits: the
        // footer decides its own visibility and geometry is the only reader of it.
        RefreshResultTray();
        // An answer that has not arrived yet is not an answer with nothing in it, and with the inspector
        // open the card has already committed to a page of body.  Folding the host for the stretch
        // between two batches threw the card -- and every row inside it -- away and rebuilt it a frame
        // later, which is the realisation the fixed page exists to avoid.  The pill still folds: a blank
        // box owes nothing but the search box.
        // Only the pill folds here.  A confirmed zero keeps its own message row, and a question whose
        // batch has not landed keeps the card it already owns -- folding the host for that stretch
        // threw away every realised row and rebuilt it a frame later, and it also left the surface
        // "not shown", which is what made DispatchSearch open a 70 dp chrome strip on the next click.
        const bool interimFold = implementation->listedHits.empty() && !showNoMatch
            && omni::insights::IsBlankQuery(SearchBox().Text().c_str());
        SetElementVisibility(ResultsHost(),
            interimFold ? Visibility::Collapsed : Visibility::Visible);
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
        omni::diag::LatencyLog::Instance().RenderDone(traceId,
            static_cast<std::uint32_t>(implementation->listedHits.size()), final);
        // Two things do not belong to a page turn: the announcement, which describes an answer that has
        // just stopped changing rather than more of one that had already stopped, and the viewport
        // warm, which would spend the speculative lane on rows a scroll asked for.
        if (!final || pageExtension) {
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
        const std::int64_t objectId = static_cast<std::int64_t>(hit.objectId);
        if (item.ObjectId() != objectId) {
            item.ObjectId(objectId);
        }
        // Listary-style row: files and folders share one list, a folder is titled with its own
        // name and the line underneath names the directory that holds it.  Only the display text
        // changes here: the shell icon key, the dedup key and every file action keep receiving the
        // raw physical path, so a trailing separator on a folder hit is preserved.
        const omni::insights::ResultPathPresentation pathPresentation =
            omni::insights::PresentResultPath(hit.kind, hit.name, hit.path);
        const winrt::hstring title{ pathPresentation.title };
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
        if (ResolveShellIconKey(hit.path, pathPresentation.directory, iconKey)) {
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
        // RC doc preview PR-1: the row names the document family the excerpt came from and
        // reads the same label the inspector uses, so the two surfaces cannot disagree.
        std::wstring const evidenceLabel = omni::insights::EvidenceSourceLabel(hit);
        std::wstring evidence = evidenceLabel;
        if (!hit.evidenceSnippet.empty()) {
            evidence = evidenceLabel.empty()
                ? hit.evidenceSnippet
                : evidenceLabel + L" · “" + hit.evidenceSnippet + L"”";
        }
        if (hit.extraMatches != 0) {
            if (!evidence.empty()) {
                evidence += L" · ";
            }
            evidence += L"另有 " + std::to_wstring(hit.extraMatches) + L" 处匹配";
        }
        // v40 (A3): a near-duplicate count rides on the row itself so the user does
        // not have to open the inspector to learn that several versions exist.  It
        // is a separate claim from the exact-duplicate badge: `similar` counts
        // distinct files that are close but not byte-identical, and the two are
        // never summed because that would present one census of two populations.
        if (hit.similar != 0) {
            if (!evidence.empty()) {
                evidence += L" · ";
            }
            evidence += L"另有 " + std::to_wstring(hit.similar) + L" 个相似版本";
        }
        // v30: the label is carried verbatim so the preview request can reuse it
        // as a locator; the row only names it, and clamps it for display.
        if (hit.section && !hit.section->empty()) {
            if (!evidence.empty()) {
                evidence += L" · ";
            }
            evidence += L"章节 " + omni::insights::Clamp(*hit.section, MaxEvidenceSectionChars);
        }
        const winrt::hstring value{ evidence };
        if (item.Evidence() != value) {
            item.Evidence(value);
        }
        if (item.EvidenceVisibility() != Visibility::Visible) {
            item.EvidenceVisibility(Visibility::Visible);
        }

        const winrt::hstring location{
            ElidePathMiddle(pathPresentation.parent, MaxLocationChars) };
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
        const winrt::hstring metadataValue{ metadata };
        if (item.Metadata() != metadataValue) {
            item.Metadata(metadataValue);
        }
        // The metadata slot shares its line with the always-present location, so
        // collapsing it cannot move anything.
        const Visibility metadataVisibility =
            metadata.empty() ? Visibility::Collapsed : Visibility::Visible;
        if (item.MetadataVisibility() != metadataVisibility) {
            item.MetadataVisibility(metadataVisibility);
        }
        const winrt::hstring kindText{ hit.kind };
        if (item.KindText() != kindText) {
            item.KindText(kindText);
        }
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
        const winrt::hstring modifiedText{ modifiedMs
            ? FormatTime(*modifiedMs)
            : std::wstring{} };
        if (item.ModifiedText() != modifiedText) {
            item.ModifiedText(modifiedText);
        }
        const winrt::hstring sizeText{ sizeBytes
            ? FormatSize(*sizeBytes)
            : std::wstring{} };
        if (item.SizeText() != sizeText) {
            item.SizeText(sizeText);
        }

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

        if (hit.similar != 0) {
            item.SimilarBadge(std::wstring{ L"另有 " } + std::to_wstring(hit.similar) +
                              L" 个相似版本");
            item.SimilarVisibility(Visibility::Visible);
        }
        else {
            item.SimilarBadge(winrt::hstring{});
            item.SimilarVisibility(Visibility::Collapsed);
        }

        if (hit.page) {
            item.MediaHint(std::wstring{ L"页 " } + std::to_wstring(*hit.page));
            item.MediaHintVisibility(Visibility::Visible);
        }
        else if (hit.slide) {
            item.MediaHint(std::wstring{ L"幻灯片 " } + std::to_wstring(*hit.slide));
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
        // Guide 7.2: one group is one row.  A row that owns either kind of member -- copies of
        // the same content or similar versions -- gets the one chevron and one expanded list,
        // never two.  ApplyExpansionState re-applies the real chevron state right after this.
        item.GroupVisibility(
            (hit.duplicates != 0 || hit.similar != 0) ? Visibility::Visible
                                                      : Visibility::Collapsed);
        item.ChevronGlyph(insights::ExpansionChevronGlyph(false));
        item.Expanded(false);
        item.PinnedExpanded(false);
        item.OverflowActionVisibility(Visibility::Collapsed);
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
    // A worker thread is a thread entry point: nothing above it can report a
    // failure, so an exception that escapes becomes std::terminate and the launcher
    // disappears.  The loop loses one feature instead, and the log says which.
    try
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
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.fileMeta", std::current_exception());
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
    // A worker thread is a thread entry point: nothing above it can report a
    // failure, so an exception that escapes becomes std::terminate and the launcher
    // disappears.  The loop loses one feature instead, and the log says which.
    try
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
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.shellIcon", std::current_exception());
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
            const std::wstring glyph{ item.Glyph() };
            std::wstring itemKey;
            if (!ResolveShellIconKey(path, glyph == FolderGlyph, itemKey)) {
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
        const auto panel = DetailsPanel();
        const auto list = ResultList();
        const auto icon = DetailsIcon();
        const auto title = DetailsTitle();
        const auto subtitleElement = DetailsSubtitle();
        const auto preview = DetailsPreview();
        const auto pathText = DetailsPathText();
        const auto modifiedText = DetailsModifiedText();
        const auto sizeText = DetailsSizeText();
        const auto mediaLabelElement = DetailsMediaLabel();
        const auto mediaTextElement = DetailsMediaText();
        const auto statusTextElement = DetailsStatusText();
        const auto statusLabelElement = DetailsStatusLabel();
        const auto typeText = DetailsTypeText();
        if (!panel) {
            return;
        }
        const winrt::OmniRepere::ResultItem item = SelectedItem();
        // The row answers for the location it shows, not for the batch entry it was born from: an
        // open group puts several physical locations on screen under one objectId, and the inspector
        // has to describe the one under the highlight.  Asked by list position through the same
        // table the hover and the shell actions use, so all three always agree.
        std::optional<SearchResult> hit = SlotHit(list ? list.SelectedIndex() : -1);
        if (item == nullptr || !hit.has_value()) {
            panel.Visibility(Visibility::Collapsed);
            return;
        }
        panel.Visibility(Visibility::Visible);
        if (icon) {
            icon.Glyph(item.Glyph());
        }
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
        if (title) {
            title.Text(item.Title());
        }
        const std::wstring typeName{ omni::insights::ResultTypeName(hit->kind, hit->path) };
        const bool directoryHit = omni::insights::IsDirectoryHit(hit->kind, hit->path);
        std::wstring subtitle{ typeName };
        // A folder's indexed size is not rendered: the byte count either belongs to the directory
        // entry itself or is missing, and neither answers "how big is this folder".
        if (hit->indexedSize && !directoryHit) {
            subtitle += L" \xB7 " + FormatSize(*hit->indexedSize);
        }
        if (subtitleElement) {
            subtitleElement.Text(winrt::hstring{ subtitle });
        }
        if (preview) {
            // PR-2: once the daemon has answered for this exact object, the body it sent is the
            // column's text.  Every other repaint path -- a render pass, a metadata arrival -- used
            // to overwrite it with the row's evidence sentence, so the identity is re-checked here
            // instead of trusting that the last writer was the preview.
            // A folded group puts several locations under one object id, and the answer was
            // produced for one of them; both halves of the identity are compared so a status
            // sentence about a stale copy cannot be painted onto a sibling copy.
            if (implementation->documentPreviewShown
                && implementation->documentPreviewObjectId != 0
                && implementation->documentPreviewObjectId == hit->objectId
                && implementation->documentPreviewPath == hit->path) {
                EnsurePreviewBrushes();
                EnsureHighlightBrushes();
                PaintDocumentPreview(preview, implementation->documentPreviewView,
                    implementation->previewLabelBrush, implementation->previewToneBrush,
                    implementation->highlightQuery,
                    implementation->documentPreviewHighlightSpans,
                    implementation->documentPreviewEvidenceSnippet,
                    implementation->exactHighlightBrush, implementation->similarHighlightBrush);
            }
            else {
                preview.Text(item.Evidence());
            }
        }
        if (pathText) {
            pathText.Text(item.Path());
        }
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
        if (modifiedText) {
            modifiedText.Text(winrt::hstring{ modifiedMs
                ? FormatTime(*modifiedMs)
                : std::wstring{} });
        }
        if (sizeText) {
            sizeText.Text(winrt::hstring{ sizeBytes && !directoryHit
                ? FormatSizeWithBytes(*sizeBytes)
                : std::wstring{} });
        }
        // mock 4 draws 文件信息 as one row per fact, and only the facts it knows.  The media row
        // therefore names itself after whatever the hit actually matched on, and the status row
        // only appears for a source the daemon reported as offline.
        std::wstring mediaLabel;
        std::wstring mediaText;
        if (hit->page) {
            mediaLabel = L"匹配页码";
            mediaText = std::wstring{ L"第 " } + std::to_wstring(*hit->page) + L" 页";
        }
        else if (hit->slide) {
            mediaLabel = L"匹配幻灯片";
            mediaText = std::wstring{ L"第 " } + std::to_wstring(*hit->slide) + L" 张幻灯片";
        }
        else if (hit->section && !hit->section->empty()) {
            // v30: a human-readable heading lane label (EPUB chapter, Batch 4C
            // heading).  Same display budget as the result row so the two
            // surfaces cannot disagree about the same hit.
            mediaLabel = L"匹配章节";
            mediaText = omni::insights::Clamp(*hit->section, MaxEvidenceSectionChars);
        }
        else if (hit->bestTimestampSeconds) {
            mediaLabel = L"匹配时间点";
            mediaText = FormatMediaTimestamp(*hit->bestTimestampSeconds);
        }
        if (mediaLabelElement) {
            mediaLabelElement.Text(winrt::hstring{ mediaLabel });
            mediaLabelElement.Visibility(mediaText.empty() ? Visibility::Collapsed : Visibility::Visible);
        }
        if (mediaTextElement) {
            mediaTextElement.Text(winrt::hstring{ mediaText });
            mediaTextElement.Visibility(mediaText.empty() ? Visibility::Collapsed : Visibility::Visible);
        }
        const bool offline = IsOfflinePath(hit->path);
        if (statusTextElement) {
            statusTextElement.Visibility(offline ? Visibility::Visible : Visibility::Collapsed);
        }
        if (statusLabelElement) {
            statusLabelElement.Visibility(offline ? Visibility::Visible : Visibility::Collapsed);
        }
        if (offline && statusTextElement) {
            // 35: the badge keeps the literal token so it stays greppable.
            statusTextElement.Text(winrt::hstring{ L"离线 Offline" });
        }
        std::wstring extension;
        const std::size_t lastSeparator = hit->path.find_last_of(L"\\/");
        const std::size_t lastDot = hit->path.find_last_of(L'.');
        if (!directoryHit && hit->kind == L"file" && lastDot != std::wstring::npos
            && (lastSeparator == std::wstring::npos || lastDot > lastSeparator)) {
            extension = hit->path.substr(lastDot + 1u);
        }
        // mock 4 spells the type out as "Microsoft Word 文档 (.docx)"; the raw business kind only
        // survives when there is no extension to name the format from.
        if (typeText) {
            typeText.Text(winrt::hstring{ extension.empty()
                ? typeName
                : typeName + L" (." + extension + L")" });
        }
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
        // A blank is the page holding itself open, not a row.  It is drawn as nothing and a pointer
        // that lands on it means "the whitespace under a short answer", which must leave the Active
        // Result and the inspector on whatever real row held them.  The tail line of an open group
        // is the other row with no objectId and it does take clicks, which is why the test also
        // asks for no title.  Containers are recycled between items, so the flag goes both ways.
        // A template Button has no page-level connector, so its Click is attached here, once per
        // container.  The Tag marks the button as wired; the pointer path reads the same mark and
        // stands down so one click cannot toggle twice (release fallback plus Click).
        if (container.Tag() == nullptr) {
            bool wired = false;
            for (std::wstring_view id : insights::kGroupAffordanceIds) {
                if (auto const button = FindRowButton(container, id, 0)) {
                    // The Tag is the one mark both wiring passes honour.  Connect may already have
                    // attached Click to this very Button, and a second handler would toggle the
                    // group twice per click.
                    if (button.Tag() == nullptr) {
                        button.Tag(winrt::box_value(true));
                        button.Click({ this, &MainWindow::OnGroupAffordanceClick });
                    }
                    wired = true;
                }
            }
            if (wired) {
                container.Tag(winrt::box_value(true));
            }
        }
        const bool blank = item.ObjectId() == 0 && item.Title().empty();
        if (container.IsHitTestVisible() == blank) {
            container.IsHitTestVisible(!blank);
        }
        // The row is painted from the query of the answer it belongs to, not from whatever the
        // input box holds by the time layout runs: a recycled container can outlive a keystroke,
        // and reading the live text there would paint the next question onto the previous answer.
        const std::wstring_view query = implementation->highlightQuery;
        if (blank || query.empty()) {
            if (auto block = FindRowTextBlock(container, L"TitleText", 0)) {
                if (block.TextHighlighters().Size() > 0) {
                    block.TextHighlighters().Clear();
                }
            }
            if (auto block = FindRowTextBlock(container, L"LocationText", 0)) {
                if (block.TextHighlighters().Size() > 0) {
                    block.TextHighlighters().Clear();
                }
            }
            return;
        }
        EnsureHighlightBrushes();
        // The item, not the container, is the authority for what the row will show.  Both strings
        // are read once so a pass cannot compute one row's ranges against another row's text.
        const winrt::hstring titleText = item.Title();
        const winrt::hstring locationText = item.Location();
        const bool traced = omni::diag::LatencyLog::Instance().Enabled();
        bool stale = false;
        if (auto block = FindRowTextBlock(container, L"TitleText", 0)) {
            if (block.Text() != titleText) {
                // The container already holds its item but the one-way binding has not written
                // the new string yet.  Painting this row's ranges against the previous text
                // would put them at the wrong offsets, so drop them and let one queued pass
                // repaint once the text has caught up.
                if (block.TextHighlighters().Size() > 0) {
                    block.TextHighlighters().Clear();
                }
                stale = true;
                if (traced) {
                    ++implementation->staleTextBlocks;
                }
            }
            else {
                ApplyTextHighlight(block, titleText, query,
                    implementation->exactHighlightBrush,
                    implementation->exactHighlightBackgroundBrush,
                    implementation->similarHighlightBrush,
                    implementation->similarHighlightBackgroundBrush);
            }
        }
        if (auto block = FindRowTextBlock(container, L"LocationText", 0)) {
            if (block.Text() != locationText) {
                if (block.TextHighlighters().Size() > 0) {
                    block.TextHighlighters().Clear();
                }
                stale = true;
                if (traced) {
                    ++implementation->staleTextBlocks;
                }
            }
            else {
                ApplyTextHighlight(block, locationText, query,
                    implementation->exactHighlightBrush,
                    implementation->exactHighlightBackgroundBrush,
                    implementation->similarHighlightBrush,
                    implementation->similarHighlightBackgroundBrush);
            }
        }
        if (stale) {
            implementation->rowNamesDirty = true;
            // The pass, not this row, owns the retry: one stale row and fifty stale rows cost the
            // same unit, and SyncRowNames queues the next low-priority pass once the loop ends.
            implementation->rowHighlightPassStale = true;
        }
    }

    void MainWindow::EnsureHighlightBrushes()
    {
        if (!implementation) {
            return;
        }
        // The two colors are theme pairs rather than one pair with opacity: red and blue both have
        // to keep their contrast on a light card and on the dark surface, and a single hue that
        // happened to read on both would be too pale on one of them.  Reading ActualTheme resolves
        // ElementTheme::Default, which is what the window runs with when the person follows the
        // system theme.
        const bool dark = RootGrid().ActualTheme() == ElementTheme::Dark;
        if (implementation->highlightBrushesValid && implementation->highlightBrushesDark == dark) {
            return;
        }
        implementation->highlightBrushesDark = dark;
        implementation->highlightBrushesValid = true;
        implementation->exactHighlightBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0xFF, 0xFF, 0x6B, 0x6B }
                 : Windows::UI::Color{ 0xFF, 0xC4, 0x2B, 0x1C } };
        implementation->similarHighlightBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0xFF, 0x4C, 0xC2, 0xFF }
                 : Windows::UI::Color{ 0xFF, 0x00, 0x78, 0xD4 } };
        // The wash under a match is what makes the colour readable on a 13 dp path whose matched
        // folder name sits between two ellipses: a foreground tint alone disappears into the grey
        // of LauncherMetaBrush.  Alpha stays low enough that the row does not turn into a marker
        // stripe, and the two hues keep the red/blue distinction the reader is meant to see.
        implementation->exactHighlightBackgroundBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0x3D, 0xFF, 0x6B, 0x6B }
                 : Windows::UI::Color{ 0x2E, 0xC4, 0x2B, 0x1C } };
        implementation->similarHighlightBackgroundBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0x36, 0x4C, 0xC2, 0xFF }
                 : Windows::UI::Color{ 0x24, 0x00, 0x78, 0xD4 } };
    }

    void MainWindow::EnsurePreviewBrushes()
    {
        if (!implementation) {
            return;
        }
        // Same source of truth as the highlight pair: ActualTheme resolves ElementTheme::Default to
        // the theme the system asked for, so following the system and an explicit choice both land
        // on the right side.  The values are the LauncherTitleBrush / LauncherMetaLabelBrush tokens;
        // they are literal here because Run.Foreground takes an IInspectable and this painter owns
        // no XAML binding to re-evaluate on a theme switch.
        const bool dark = RootGrid().ActualTheme() == ElementTheme::Dark;
        if (implementation->previewBrushesValid && implementation->previewBrushesDark == dark) {
            return;
        }
        implementation->previewBrushesDark = dark;
        implementation->previewBrushesValid = true;
        implementation->previewLabelBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0xFF, 0xFF, 0xFF, 0xFF }
                 : Windows::UI::Color{ 0xFF, 0x11, 0x18, 0x27 } };
        implementation->previewToneBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0xFF, 0x9A, 0x9A, 0x9A }
                 : Windows::UI::Color{ 0xFF, 0x8A, 0x93, 0xA3 } };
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
    void MainWindow::ScheduleRowHighlightSync()
    {
        if (!implementation || implementation->rowHighlightSyncQueued) {
            return;
        }
        implementation->rowHighlightSyncQueued = true;
        if (!implementation->dispatcher.TryEnqueue(
                Microsoft::UI::Dispatching::DispatcherQueuePriority::Low,
                [weak = get_weak()]
                {
                    if (const auto window = weak.get()) {
                        window->RunRowHighlightSync();
                    }
                })) {
            // The window is already shutting its dispatcher down, so no pass will run and the flag
            // must not be left holding a slot nobody can release.
            implementation->rowHighlightSyncQueued = false;
        }
    }

    void MainWindow::RunRowHighlightSync()
    {
        if (!implementation) {
            return;
        }
        implementation->rowHighlightSyncQueued = false;
        SyncRowNames();
    }

    void MainWindow::SyncRowNames()
    {
        if (!implementation || implementation->updatingRows) {
            return;
        }
        // A reveal owed from before layout is measured here, because this hook runs exactly when
        // the panel has finished placing rows.  It is cleared on success and re-set when the row
        // is still unrealized or its bands have no viewport yet.
        if (implementation->marqueeDirty) {
            StartRowMarquee();
        }
        if (!implementation->rowNamesDirty) {
            return;
        }
        implementation->rowNamesDirty = false;
        // Bounded by the render cap rather than by the batch, because this is the list's own item
        // count: a position the virtualizing panel has not realized answers with no container, and
        // asking it costs nothing beyond that.  WireItemContainer is a no-op for exactly those.
        const std::int32_t count = static_cast<std::int32_t>(ResultList().Items().Size());
        // The question the audit could not answer: a pass over fifty positions that finds no
        // container at all means the panel virtualised the rows and every one of them is heavy when
        // it is placed, while fifty containers means the cost is in the rows themselves.  The two
        // need opposite fixes.  The count rides along on a pass that was going to happen anyway and
        // asks the list no layout question, so unlike the warm-up this recorder cannot change what
        // the list does -- which is the whole reason it is allowed to sit here at all.
        const bool traced = omni::diag::LatencyLog::Instance().Enabled();
        const auto namesAt = std::chrono::steady_clock::now();
        std::int32_t realized = 0;
        implementation->staleTextBlocks = 0;
        implementation->rowHighlightPassStale = false;
        for (std::int32_t index = 0; index < count; ++index) {
            if (auto container = ResultList().ContainerFromIndex(index).try_as<ListViewItem>()) {
                ++realized;
                WireItemContainer(container, container.Content().try_as<winrt::OmniRepere::ResultItem>());
            }
        }
        if (implementation->rowHighlightPassStale) {
            // Low priority lets the pending layout and binding writes run first.  The budget is
            // per pass and the dispatcher queue dedups the request, so a pass with fifty stale
            // rows queues exactly one retry.
            if (implementation->rowHighlightRetryBudget > 0) {
                --implementation->rowHighlightRetryBudget;
                ScheduleRowHighlightSync();
            }
        }
        else {
            // Once every realized row's text matched its item, the episode is over and a later
            // batch (a streamed page, a scroll) starts with a full budget again.
            implementation->rowHighlightRetryBudget = 3;
        }
        if (traced) {
            const auto returnedAt = std::chrono::steady_clock::now();
            omni::diag::LatencyLog::Instance().Phase("rows.realized", returnedAt - namesAt,
                static_cast<std::uint64_t>(realized));
            // Zero once the fix that reads the bound item rather than the recycled block is in
            // place and the bindings have settled; a non-zero count names how many rows were wired
            // while their Text still held the previous row's string.
            omni::diag::LatencyLog::Instance().Phase("rows.textStale",
                std::chrono::steady_clock::duration{ 0 },
                implementation->staleTextBlocks);
            // How tall the list is on screen, in dp, sitting beside the number of rows the panel
            // actually made.  The pair is what the audit was missing: eight rows in a viewport that
            // fits eight says the row itself costs, eight rows in a viewport that fits three says the
            // panel is placing rows nobody can see, and those two want opposite fixes.
            // ActualHeight is a read of what layout already computed, so unlike UpdateLayout it asks
            // the list to do nothing; before the first measure it is NaN, which reports as zero
            // along with any other non-finite or negative value rather than as a wrapped number.
            const auto viewportAt = std::chrono::steady_clock::now();
            const double viewportDp = ResultList().ActualHeight();
            const auto measuredAt = std::chrono::steady_clock::now();
            omni::diag::LatencyLog::Instance().Phase("rows.viewport", measuredAt - viewportAt,
                viewportDp > 0.0 && viewportDp < 1.0e9 ? static_cast<std::uint64_t>(viewportDp) : 0);
        }
    }

    // The selected row is the only row whose text moves.  Everything below is UI-thread-only:
    // the timer, the containers it measures and the phases it advances.
    void MainWindow::StartRowMarquee()
    {
        if (!implementation) {
            return;
        }
        implementation->marqueeDirty = false;
        const int selected = ResultList().SelectedIndex();
        if (implementation->reducedMotion || SystemDisablesAnimations()
            || implementation->listScrolling || implementation->updatingRows || selected < 0
            || implementation->windowHandle == nullptr
            || !IsWindowVisible(implementation->windowHandle)) {
            StopRowMarquee();
            return;
        }
        ListViewItem container{ nullptr };
        if (auto const realized = ResultList()
                .ContainerFromIndex(static_cast<std::uint32_t>(selected)).try_as<ListViewItem>()) {
            container = realized;
        }
        if (container == nullptr) {
            // The panel has not realized the selected row yet.  Leaving the work owed lets the
            // layout hook retry; StopRowMarquee released any band that belonged to the old row.
            implementation->marqueeDirty = true;
            StopRowMarquee();
            return;
        }
        constexpr wchar_t const* bandIds[2] = { L"TitleMarquee", L"LocationMarquee" };
        bool anyRunning = false;
        bool unmeasured = false;
        for (std::size_t index = 0; index < implementation->marqueeBands.size(); ++index) {
            auto& band = implementation->marqueeBands[index];
            // The band is about to point at another row.  The row it leaves must not keep a
            // half-scrolled offset: once this container is recycled it would show a name starting
            // mid-word with no ellipsis, which reads as corrupt data rather than as an overflow.
            if (band.viewer) {
                band.viewer.ChangeView(winrt::Windows::Foundation::IReference<double>{ 0.0 },
                    nullptr, nullptr, true);
                band.viewer = nullptr;
                band.appliedOffsetPx = 0.0;
            }
            band.marquee.Stop();
            band.viewer = FindRowMarquee(container, bandIds[index], 0);
            if (band.viewer == nullptr) {
                continue;
            }
            // A recycled band keeps whatever offset its last occupant left, and a marquee that
            // begins mid-word is the one thing this feature must never do.
            band.viewer.ChangeView(winrt::Windows::Foundation::IReference<double>{ 0.0 }, nullptr, nullptr, true);
            band.appliedOffsetPx = 0.0;
            const double extent = band.viewer.ExtentWidth();
            const double viewport = band.viewer.ViewportWidth();
            if (!std::isfinite(extent) || !std::isfinite(viewport)
                || extent <= 0.0 || viewport <= 0.0) {
                unmeasured = true;
                continue;
            }
            const double distance = extent - viewport;
            if (!std::isfinite(distance) || distance < 1.0) {
                continue;
            }
            if (band.marquee.Start(distance)) {
                anyRunning = true;
            }
        }
        if (!anyRunning) {
            implementation->marqueeDirty = unmeasured;
            StopRowMarquee();
            return;
        }
        implementation->marqueeLastTick = std::chrono::steady_clock::now();
        if (implementation->marqueeTimer) {
            implementation->marqueeTimer.Start();
        }
    }

    void MainWindow::AdvanceMarquee()
    {
        if (!implementation) {
            return;
        }
        const auto now = std::chrono::steady_clock::now();
        if (implementation->marqueeLastTick.time_since_epoch().count() == 0) {
            implementation->marqueeLastTick = now;
            return;
        }
        const auto elapsed = std::chrono::duration_cast<std::chrono::milliseconds>(
            now - implementation->marqueeLastTick).count();
        implementation->marqueeLastTick = now;
        if (elapsed <= 0) {
            return;
        }
        const int step = static_cast<int>(std::min<std::int64_t>(
            elapsed, omni::insights::MaxMarqueeAdvanceMs));
        bool anyRunning = false;
        for (auto& band : implementation->marqueeBands) {
            if (!band.marquee.Running()) {
                continue;
            }
            band.marquee.Advance(step);
            if (band.viewer) {
                const double offset = band.marquee.OffsetPx();
                if (offset != band.appliedOffsetPx) {
                    band.viewer.ChangeView(winrt::Windows::Foundation::IReference<double>{ offset },
                        nullptr, nullptr, true);
                    band.appliedOffsetPx = offset;
                }
            }
            anyRunning = anyRunning || band.marquee.Running();
        }
        if (!anyRunning) {
            StopRowMarquee();
        }
    }

    void MainWindow::StopRowMarquee()
    {
        if (!implementation) {
            return;
        }
        if (implementation->marqueeTimer) {
            implementation->marqueeTimer.Stop();
        }
        for (auto& band : implementation->marqueeBands) {
            band.marquee.Stop();
            if (band.viewer) {
                // Leaving a recycled band one pixel off the origin would be indistinguishable from
                // a row that simply does not fit, so the offset is released with the reference.
                band.viewer.ChangeView(winrt::Windows::Foundation::IReference<double>{ 0.0 }, nullptr, nullptr, true);
                band.viewer = nullptr;
            }
            band.appliedOffsetPx = 0.0;
        }
        implementation->marqueeLastTick = {};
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

    // How far the arrows and Page keys may go.  The list holds the page as well as the answer, and
    // a position that names no file is not a row somebody can be standing on: the Active Result,
    // the inspector and Quick Look all answer "nothing" for it, so a walk that reached it would
    // look like a row that lost its file.  Clamped by the collection too, because the count is
    // published with the tables but the list itself is reconciled after them.
    int MainWindow::NavigableRowCount()
    {
        if (!implementation) {
            return 0;
        }
        const std::size_t limit = std::min(implementation->realRowCount,
            static_cast<std::size_t>(ResultList().Items().Size()));
        const std::size_t files =
            insights::ResultFileRowCount(implementation->rowSlots, limit);
        return static_cast<int>(files < insights::MaxResultRowIndex
            ? files : insights::MaxResultRowIndex);
    }

    void MainWindow::SelectNext()
    {
        if (!implementation) {
            return;
        }
        const std::size_t limit = std::min(implementation->realRowCount,
            static_cast<std::size_t>(ResultList().Items().Size()));
        if (insights::ResultFileRowCount(implementation->rowSlots, limit) == 0) {
            return;
        }
        AbortDuplicateHover();
        int next = insights::NextResultFileRow(
            implementation->rowSlots, limit, ResultList().SelectedIndex());
        if (next < 0) {
            next = insights::LastResultFileRow(implementation->rowSlots, limit);
        }
        if (next < 0) {
            return;
        }
        ResultList().SelectedIndex(next);
        ScrollRowIntoView(ResultList(), next);
        // The arrow key reached the last row the card is holding.  Whether the answer has more to give
        // is a size comparison against the batch, so the key that reveals it costs nothing when it is
        // already showing everything there is.
        if (next >= insights::LastResultFileRow(implementation->rowSlots, limit)) {
            ExtendResultPage();
        }
    }

    void MainWindow::SelectPrevious()
    {
        if (!implementation) {
            return;
        }
        const std::size_t limit = std::min(implementation->realRowCount,
            static_cast<std::size_t>(ResultList().Items().Size()));
        if (insights::ResultFileRowCount(implementation->rowSlots, limit) == 0) {
            return;
        }
        AbortDuplicateHover();
        int previous = insights::PreviousResultFileRow(
            implementation->rowSlots, limit, ResultList().SelectedIndex());
        if (previous < 0) {
            previous = insights::FirstResultFileRow(implementation->rowSlots, limit);
        }
        if (previous < 0) {
            return;
        }
        ResultList().SelectedIndex(previous);
        ScrollRowIntoView(ResultList(), previous);
    }

    // Guide 5/11: PageDown/PageUp move the Active Result by one screenful of rows -- the same page
    // the window height committed to -- and clamp at the ends rather than wrapping.  At or below the
    // page size the step degenerates to one row, so a short list cannot jump past its own end.
    void MainWindow::PageResults(bool forward)
    {
        if (!implementation) {
            return;
        }
        const std::size_t limit = std::min(implementation->realRowCount,
            static_cast<std::size_t>(ResultList().Items().Size()));
        if (insights::ResultFileRowCount(implementation->rowSlots, limit) == 0) {
            return;
        }
        AbortDuplicateHover();
        const int count = NavigableRowCount();
        const int page = insights::launcher::VisibleRowCount(count) > 0
            ? insights::launcher::VisibleRowCount(count) : 1;
        int next = insights::PageResultFileRow(implementation->rowSlots, limit,
            ResultList().SelectedIndex(), page, forward);
        if (next < 0) {
            next = forward
                ? insights::LastResultFileRow(implementation->rowSlots, limit)
                : insights::FirstResultFileRow(implementation->rowSlots, limit);
        }
        if (next < 0) {
            return;
        }
        ResultList().SelectedIndex(next);
        ScrollRowIntoView(ResultList(), next);
        if (forward
            && next >= insights::LastResultFileRow(implementation->rowSlots, limit)) {
            ExtendResultPage();
        }
    }

    bool MainWindow::ToggleSelectedDuplicate(bool expand)
    {
        const auto item = SelectedItem();
        if (item == nullptr || item.GroupVisibility() == Visibility::Collapsed) {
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
            // Guide 7.2: the one chevron belongs to the group, whatever kind of member it holds.
            // Only an explicit click pins a group; nothing expands from hover.
            const bool expand = parent.GroupVisibility() == Visibility::Visible
                && objectId != 0 && objectId == implementation->pinnedObjectId;
            if (parent.Expanded() != expand) {
                parent.Expanded(expand);
            }
            const bool pinned = objectId != 0 && objectId == implementation->pinnedObjectId;
            if (parent.PinnedExpanded() != pinned) {
                parent.PinnedExpanded(pinned);
            }
            wchar_t const* const glyph = insights::ExpansionChevronGlyph(expand);
            if (wcscmp(parent.ChevronGlyph().c_str(), glyph) != 0) {
                parent.ChevronGlyph(glyph);
            }
            if (!expand || objectId == 0 || index >= implementation->listedHits.size()) {
                continue;
            }
            SearchResult const& hit = implementation->listedHits[index];
            // Guide 7.1: the badge counts physical locations and the expansion lists them.  The
            // parent row already names one of them -- its own path -- so the rows below carry only
            // the other locations.  Re-listing the parent's path put the same physical file on
            // screen twice, once as the opened group and once as its first child, which reads as a
            // failed dedupe.  The parent stays the actionable row for its own location.  The wire
            // carries only a handful of samples per hit, so beyond those the group ends with one
            // line that counts what it cannot name.
            // The set of child rows is the same rule in both places: duplicate groups are easy to
            // count twice because the parent already names one location.  Keep it in the tested
            // header instead of growing a second copy here.
            // KI-2026-11-14-04: the batch carries only a handful of samples.  When the engine has
            // already answered the full group for this (token, generation), list all of it;
            // otherwise fall back to the samples the row itself carries until the worker replies.
            std::vector<insights::duplicates::CopySample> samples;
            std::vector<insights::duplicates::CopySample> const* cached = nullptr;
            if (hit.groupToken) {
                cached = implementation->expansionCache.Find(
                    *hit.groupToken, implementation->candidateGeneration);
            }
            if (cached != nullptr) {
                samples = *cached;
            }
            else {
                samples.reserve(hit.duplicateSamples.size());
                for (GroupSample const& sample : hit.duplicateSamples) {
                    insights::duplicates::CopySample candidate;
                    candidate.objectId = sample.objectId;
                    candidate.path = sample.path;
                    candidate.name = sample.name;
                    candidate.key = NormalizePathKey(TrimTrailingSeparators(sample.path));
                    samples.push_back(std::move(candidate));
                }
            }
            const std::wstring parentKey =
                NormalizePathKey(TrimTrailingSeparators(hit.path));
            const std::vector<insights::duplicates::CopySample> children =
                insights::duplicates::ChildLocations(hit.objectId, parentKey, samples);
            // The same row may own both kinds of member: exact copies of its content plus the
            // near-duplicates the similarity plane named.  Guide 7.2 makes that one list behind
            // one arrow, so the neighbour answer joins the copies here instead of opening a second
            // group.  A location the two answers both name is exact by definition -- the same
            // bytes beat a similarity score -- so it enters once, unmarked.
            std::vector<insights::duplicates::CopySample> similarChildren;
            if (hit.similar != 0) {
                std::vector<insights::duplicates::CopySample> const* similarCached =
                    implementation->similarCache.Find(
                        static_cast<std::uint64_t>(hit.objectId),
                        implementation->candidateGeneration);
                if (similarCached != nullptr) {
                    similarChildren = insights::duplicates::ChildLocations(
                        hit.objectId, parentKey, *similarCached);
                }
            }
            auto identityOf = [](insights::duplicates::CopySample const& sample)
            {
                return sample.key.empty()
                    ? NormalizePathKey(TrimTrailingSeparators(sample.path))
                    : sample.key;
            };
            std::vector<SearchResult> copies;
            std::vector<bool> copyIsSimilar;
            std::vector<std::wstring> copyKeys;
            copies.reserve(children.size() + similarChildren.size());
            copyIsSimilar.reserve(copies.capacity());
            copyKeys.reserve(copies.capacity());
            for (insights::duplicates::CopySample const& child : children) {
                SearchResult copy = CopyRowHit(hit, child.path);
                if (!child.name.empty()) {
                    copy.name = child.name;
                }
                copyKeys.push_back(identityOf(child));
                copyIsSimilar.push_back(false);
                copies.push_back(std::move(copy));
            }
            for (insights::duplicates::CopySample const& child : similarChildren) {
                const std::wstring key = identityOf(child);
                bool listed = false;
                for (std::wstring const& kept : copyKeys) {
                    if (kept == key) {
                        listed = true;
                        break;
                    }
                }
                if (listed) {
                    continue;
                }
                SearchResult copy = CopyRowHit(hit, child.path);
                if (!child.name.empty()) {
                    copy.name = child.name;
                }
                copyKeys.push_back(key);
                copyIsSimilar.push_back(true);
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
            // The group opens with a bounded first page: three member rows and the "expand more"
            // line.  Only an explicit press on that line lifts the bound for this one group, which
            // keeps the list short while still telling the person how much it holds.
            const bool fully = objectId == implementation->fullyExpandedObjectId;
            const std::size_t shown = std::min<std::size_t>(
                insights::duplicates::VisibleMemberCount(
                    static_cast<std::uint32_t>(copies.size()), fully),
                copies.size());
            for (std::size_t copy = 0; copy < shown; ++copy) {
                // Same slot as the previous pass, so the row keeps its container: a streamed
                // batch that leaves the group open must not flicker the copies.
                winrt::OmniRepere::ResultItem& row = copy < group->items.size()
                    ? group->items[copy]
                    : group->items.emplace_back(make<implementation::ResultItem>());
                RenderItem(row, copies[copy]);
                // The badge says which kind of member this row is.  The parent names the copy the
                // person asked about, so only the members below it are marked: exact copies say
                // 相同文件 and near-duplicates say 相似文件.  Both keep the one list and the one
                // set of verbs (guide 7.2).
                if (copyIsSimilar[copy]) {
                    row.DuplicateBadge(winrt::hstring{});
                    row.DuplicateCount(0);
                    row.DuplicateVisibility(Visibility::Collapsed);
                    row.SimilarBadge(insights::duplicates::SimilarMemberBadge());
                    row.SimilarVisibility(Visibility::Visible);
                }
                else {
                    row.DuplicateBadge(insights::duplicates::ExactMemberBadge());
                    row.DuplicateCount(0);
                    row.DuplicateVisibility(Visibility::Visible);
                    row.SimilarBadge(winrt::hstring{});
                    row.SimilarVisibility(Visibility::Collapsed);
                }
                row.GroupVisibility(Visibility::Collapsed);
                row.OverflowActionVisibility(Visibility::Collapsed);
                implementation->copyHits.push_back(copies[copy]);
            }
            // ResultItem is a WinRT projected type with no default constructor, so a growing
            // resize would instantiate an impossible value-construct path.  The loop above only
            // ever appends or reuses slots, so trimming the tail here is all that remains.
            group->items.erase(
                group->items.begin() + static_cast<std::ptrdiff_t>(shown),
                group->items.end());
            group->childSimilar.assign(copyIsSimilar.begin(),
                copyIsSimilar.begin() + static_cast<std::ptrdiff_t>(shown));
            // The parent row is itself one of the counted locations, so the wire counts below it
            // are what the list still has to name.  A page that stops at three members leaves the
            // rest behind the "expand more" line, and that line says both totals so the one list
            // never hides that it holds exact copies and near-duplicates.
            const std::uint32_t totalMembers =
                static_cast<std::uint32_t>(hit.duplicates)
                + static_cast<std::uint32_t>(hit.similar);
            const std::uint32_t shownCount = static_cast<std::uint32_t>(shown);
            const std::uint32_t hiddenCount =
                totalMembers > shownCount ? totalMembers - shownCount : 0u;
            std::uint32_t shownSimilar = 0;
            for (std::size_t copy = 0; copy < shown; ++copy) {
                if (copyIsSimilar[copy]) {
                    ++shownSimilar;
                }
            }
            const std::uint32_t hiddenSimilar =
                static_cast<std::uint32_t>(hit.similar) > shownSimilar
                ? static_cast<std::uint32_t>(hit.similar) - shownSimilar
                : 0u;
            const std::wstring hidden =
                insights::duplicates::SummarizeHiddenMembers(hiddenCount, hiddenSimilar);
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
        // Guide 7.2: an exact-copy group carries its sample rows on the wire, so opening it shows
        // members immediately.  A similar group carries none -- the neighbour plane only answers
        // when asked -- so an explicit click has to ask here.  Without this the expanded group is
        // an empty shell until the count line is pressed a second time, which is what made a
        // "另有 1 个相似版本" row look unexpandable.
        if (expand && pinned && item.GroupVisibility() != Visibility::Collapsed
            && item.SimilarVisibility() == Visibility::Visible) {
            std::uint64_t generation = 0;
            {
                std::lock_guard lock{ implementation->mutex };
                generation = implementation->candidateGeneration;
            }
            RequestSimilarExpansion(objectId, generation);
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
                // Folding the group drops the "show every member" grant: the next open starts
                // again at the first page, which is the shape the guide gives a fresh group.
                implementation->fullyExpandedObjectId = 0;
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
        // An explicit open is a settled shape change, not a reveal: the card must take its new
        // height in one window call so the rows below do not animate under the pointer.
        UpdateResultGeometry(false);
    }

    void MainWindow::HandleChevronToggle(winrt::OmniRepere::ResultItem const& item)
    {
        if (!implementation || item == nullptr || item.GroupVisibility() == Visibility::Collapsed) {
            return;
        }
        // 13.3: the arrow is an explicit pin; clicking a pinned arrow releases it.
        SetRowExpanded(item, implementation->pinnedObjectId != item.ObjectId(), true);
    }

    bool MainWindow::EnsureGroupExpanded(winrt::OmniRepere::ResultItem const& item)
    {
        if (!implementation || item == nullptr || item.ObjectId() == 0) {
            return false;
        }
        // A row with no group carries a collapsed visibility, which is also the only state in
        // which a body click should stay silent: there is nothing to open and the list keeps the
        // click for selection.
        if (item.GroupVisibility() == Visibility::Collapsed) {
            return false;
        }
        const std::int64_t objectId = item.ObjectId();
        // A similar group carries no members on the wire, so a row that reads as open can still
        // be an empty shell.  Ask the engine here even when the row is already pinned or a hover
        // opened it: the early returns below skip SetRowExpanded, and SetRowExpanded is the only
        // other place that issues this request.  Without it a second body click on an already
        // open group does nothing and the members never arrive.
        if (item.SimilarVisibility() == Visibility::Visible) {
            std::uint64_t generation = 0;
            bool cached = false;
            {
                std::lock_guard lock{ implementation->mutex };
                generation = implementation->candidateGeneration;
                cached = implementation->similarCache.Find(
                    static_cast<std::uint64_t>(objectId), generation) != nullptr;
            }
            if (!cached) {
                RequestSimilarExpansion(objectId, generation);
            }
        }
        // Already pinned: the rows are on screen and rebuilding them under the pointer is the
        // flicker an open-on-click is supposed to avoid.  A hover-opened group is promoted in
        // place instead of being rebuilt.
        if (implementation->pinnedObjectId == objectId) {
            return true;
        }
        if (implementation->hoverObjectId == objectId
            && item.Expanded()) {
            implementation->pinnedObjectId = objectId;
            implementation->hoverObjectId = 0;
            implementation->hoverCandidateId = 0;
            if (implementation->hoverTimer) {
                implementation->hoverTimer.Stop();
            }
            return true;
        }
        SetRowExpanded(item, true, true);
        return true;
    }

    bool MainWindow::PinOverflowGroup(int slot)
    {
        if (!implementation || slot < 0
            || static_cast<std::size_t>(slot) >= implementation->rowSlots.size()) {
            return false;
        }
        // Read the row's identity before pinning: SetRowExpanded rebuilds rowSlots, so a reference
        // into it would dangle by the time the call returns.
        if (!implementation->rowSlots[static_cast<std::size_t>(slot)].overflow) {
            return false;
        }
        const std::size_t limit = std::min(
            implementation->realRowCount,
            std::min(implementation->rowSlots.size(), implementation->rows.size()));
        const int owner = insights::OwningParentRowForSlot(implementation->rowSlots, limit, slot);
        if (owner < 0 || static_cast<std::size_t>(owner) >= implementation->rows.size()) {
            return false;
        }
        const std::int64_t objectId =
            implementation->rows[static_cast<std::size_t>(owner)].ObjectId();
        if (objectId == 0) {
            return false;
        }
        const winrt::OmniRepere::ResultItem parent = FindRenderedItem(objectId);
        if (parent == nullptr || parent.GroupVisibility() == Visibility::Collapsed) {
            return false;
        }
        // Capture the group identity before SetRowExpanded rebuilds rowSlots: the owner slot names
        // the batch row this overflow line belongs to, and that row carries the token the engine
        // expands.
        std::optional<insights::duplicates::GroupToken> token;
        std::uint16_t similar = 0;
        const std::size_t ownerListed = static_cast<std::size_t>(
            implementation->rowSlots[static_cast<std::size_t>(owner)].listed);
        if (ownerListed < implementation->listedHits.size()) {
            token = implementation->listedHits[ownerListed].groupToken;
            similar = implementation->listedHits[ownerListed].similar;
        }
        // The count line has nothing to name when neither a group token nor a similar count came
        // with the row.  Fail loudly before touching the rows: the caller turns false into a
        // status bubble, and the user is told why the line did not expand instead of watching a
        // group silently fold back to the main list.
        if (!token && similar == 0) {
            return false;
        }
        const std::uint64_t generation = implementation->candidateGeneration;
        // Only a group that is already showing every member can swallow the press: rebuilding rows
        // that are already on screen would flicker for nothing.  A census request that was lost
        // with an earlier generation still has to be re-asked, because the row reads as "expanded"
        // and nothing else ever re-asks the engine.
        if (objectId == implementation->pinnedObjectId
            && implementation->fullyExpandedObjectId == objectId) {
            if (token) {
                RequestGroupExpansion(*token, generation);
            }
            if (similar != 0) {
                RequestSimilarExpansion(objectId, generation);
            }
            return true;
        }
        // The count line is the label of the group above it, so pressing it keeps that group open
        // rather than letting a leave timer fold the list the person is reading.  It is also the
        // one press that lifts the bounded first page: the grant is recorded before the rows are
        // rebuilt so ApplyExpansionState lists every member the group has, and the census request
        // below fills in the members the batch did not carry.
        implementation->fullyExpandedObjectId = objectId;
        SetRowExpanded(parent, true, true);
        if (token) {
            RequestGroupExpansion(*token, generation);
        }
        if (similar != 0) {
            RequestSimilarExpansion(objectId, generation);
        }
        return true;
    }

    bool MainWindow::RequestGroupExpansion(
        insights::duplicates::GroupToken const& token, std::uint64_t generation)
    {
        if (!implementation) {
            return false;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested
                || generation != implementation->candidateGeneration) {
                return false;
            }
            if (implementation->expansionCache.Find(token, generation) != nullptr) {
                return true;
            }
            // Identity is the pair, not the token alone: a group token is stamped with the
            // generation that produced it, and a stale request for the same token would otherwise
            // occupy the queue slot and make the fresh click wait forever on an answer that can
            // never match this generation.
            for (auto queued = implementation->groupExpansionRequests.begin();
                queued != implementation->groupExpansionRequests.end();) {
                if (queued->token == token) {
                    if (queued->generation == generation) {
                        return true;
                    }
                    queued = implementation->groupExpansionRequests.erase(queued);
                }
                else {
                    ++queued;
                }
            }
            // Four slots are enough for a quick hover between groups; the oldest request loses so
            // the hand-off can never grow with the answer.
            while (implementation->groupExpansionRequests.size()
                >= insights::duplicates::kMaxCachedGroups) {
                implementation->groupExpansionRequests.pop_front();
            }
            implementation->groupExpansionRequests.push_back(
                Implementation::GroupExpansionRequest{ token, generation });
            if (!implementation->groupExpansionWorker) {
                try {
                    implementation->groupExpansionWorker =
                        std::thread{ [this] { GroupExpansionWorker(); } };
                }
                catch (...) {
                    implementation->groupExpansionRequests.clear();
                    omni::diag::RecordBoundaryThrow("request.groupExpansion.spawn",
                        std::current_exception());
                    return false;
                }
            }
        }
        implementation->signal.notify_all();
        return true;
    }

    void MainWindow::GroupExpansionWorker()
    // A worker thread is a thread entry point: an exception that escapes becomes std::terminate and
    // the launcher disappears.  The loop loses the answer instead, and the log names the boundary.
    try
    {
        SearchClient client;
        std::wstring error;
        while (true) {
            Implementation::GroupExpansionRequest request;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested
                        || !implementation->groupExpansionRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                request = implementation->groupExpansionRequests.front();
                implementation->groupExpansionRequests.pop_front();
            }
            error.clear();
            std::vector<SearchResult> hits = client.ExpandContentGroup(
                request.token, insights::duplicates::kMaxCachedGroupMembers, error);
            // KI-2026-11-17-01: an empty answer is not a census, whether or not the client also
            // reported an error.  The engine answers an unknown or expired token with an empty
            // Vec and no error at all, so a success test that only looks at `error` would cache
            // zero rows as the whole group and leave every batch verb refusing forever.
            if (hits.empty()) {
                // The group keeps the samples the batch already gave it; one failed expansion is
                // not worth a retry storm against a daemon that just refused.
                omni::diag::RecordBoundaryFailure("worker.groupExpansion.empty", 0,
                    error.empty() ? L"content group answer was empty"
                                  : error.c_str());
                PostToUi([this, token = request.token, generation = request.generation]
                {
                    if (!implementation || generation != implementation->candidateGeneration) {
                        return;
                    }
                    if (implementation->pendingBatchDuplicate
                        && implementation->pendingBatchDuplicate->state.hasToken
                        && implementation->pendingBatchDuplicate->state.token == token
                        && implementation->pendingBatchDuplicate->state.generation == generation) {
                        // The verb cannot run without the census it was waiting for.  Dropping the
                        // pending click is the honest outcome: nothing was deleted and the person can
                        // try again once the daemon answers.
                        CancelPendingBatchDuplicate(
                            L"无法展开重复组，删除操作已取消；请稍后重试", true);
                        return;
                    }
                    // The click that asked for the rows (PinOverflowGroup) gets an answer too: a
                    // silent no-op reads as a broken menu.  Nothing is cached here, so the next
                    // click asks the engine again instead of reusing an empty answer.
                    ShowStatus(L"无法展开重复组，请稍后重试");
                });
                continue;
            }
            std::vector<insights::duplicates::CopySample> samples;
            samples.reserve(hits.size());
            for (SearchResult const& hit : hits) {
                insights::duplicates::CopySample sample;
                sample.objectId = hit.objectId;
                sample.path = hit.path;
                sample.name = hit.name;
                sample.key = NormalizePathKey(TrimTrailingSeparators(hit.path));
                samples.push_back(std::move(sample));
            }
            PostToUi([this, token = request.token, generation = request.generation,
                samples = std::move(samples)]() mutable
            {
                if (!implementation) {
                    return;
                }
                if (generation != implementation->candidateGeneration) {
                    // The rows this census was asked for are retired.  A pending batch verb that
                    // still waits for exactly this answer can never be completed, so it is
                    // cancelled out loud instead of being left to run out its deadline against
                    // rows that no longer exist.
                    if (implementation->pendingBatchDuplicate
                        && implementation->pendingBatchDuplicate->state.hasToken
                        && implementation->pendingBatchDuplicate->state.token == token
                        && implementation->pendingBatchDuplicate->state.generation == generation) {
                        CancelPendingBatchDuplicate(
                            L"搜索结果已更新，删除操作已取消；请重新选择", true);
                    }
                    return;
                }
                implementation->expansionCache.Store(token, generation, std::move(samples));
                ApplyExpansionState();
                SyncRowSlots();
                UpdateResultGeometry(false);
                // A batch verb clicked before this answer landed now has its census.  Rebuild the
                // snapshot from the cache, never from the rows, and continue into the ordinary
                // confirmation path so every physical location is named before anything is
                // recycled.
                if (implementation->pendingBatchDuplicate
                    && implementation->pendingBatchDuplicate->state.hasToken
                    && implementation->pendingBatchDuplicate->state.token == token
                    && implementation->pendingBatchDuplicate->state.generation == generation) {
                    // Merge before the verb leaves the slot.  Taking it first and then failing left
                    // the pin behind and the bad answer cached, so the next click waited out the
                    // deadline against rows that could never complete the snapshot.  A failure now
                    // drops that entry and releases the pin through the shared cancel exit.
                    DuplicateMenuState completed = implementation->pendingBatchDuplicate->state;
                    if (!MergeExpansionCensus(completed)) {
                        implementation->expansionCache.Erase(token, generation);
                        CancelPendingBatchDuplicate(
                            L"无法应用重复组展开结果，删除操作已取消", true);
                        return;
                    }
                    std::optional<PendingBatchDuplicate> pending = TakePendingBatchDuplicate();
                    if (!pending) {
                        return;
                    }
                    ExecuteDuplicateAction(pending->action, completed);
                }
            });
        }
    }
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.groupExpansion", std::current_exception());
    }

    bool MainWindow::RequestSimilarExpansion(std::int64_t objectId, std::uint64_t generation)
    {
        if (!implementation || objectId <= 0) {
            return false;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested
                || generation != implementation->candidateGeneration) {
                return false;
            }
            if (implementation->similarCache.Find(static_cast<std::uint64_t>(objectId),
                generation) != nullptr) {
                return true;
            }
            // Same identity rule as the token queue: the object id is only unique inside the
            // generation that produced the rows, so a request left over from a retired answer is
            // dropped instead of blocking the fresh click behind an answer that can never match.
            for (auto queued = implementation->similarExpansionRequests.begin();
                queued != implementation->similarExpansionRequests.end();) {
                if (queued->objectId == objectId) {
                    if (queued->generation == generation) {
                        return true;
                    }
                    queued = implementation->similarExpansionRequests.erase(queued);
                }
                else {
                    ++queued;
                }
            }
            while (implementation->similarExpansionRequests.size()
                >= insights::duplicates::kMaxCachedGroups) {
                implementation->similarExpansionRequests.pop_front();
            }
            implementation->similarExpansionRequests.push_back(
                Implementation::SimilarExpansionRequest{ objectId, generation });
            if (!implementation->similarExpansionWorker) {
                try {
                    implementation->similarExpansionWorker =
                        std::thread{ [this] { SimilarExpansionWorker(); } };
                }
                catch (...) {
                    implementation->similarExpansionRequests.clear();
                    omni::diag::RecordBoundaryThrow("request.similarExpansion.spawn",
                        std::current_exception());
                    return false;
                }
            }
        }
        implementation->signal.notify_all();
        return true;
    }

    void MainWindow::SimilarExpansionWorker()
    // Thread entry point: an escaping exception is std::terminate.  The answer is lost instead and
    // the log names the boundary, exactly as the token worker does.
    try
    {
        SearchClient client;
        std::wstring error;
        while (true) {
            Implementation::SimilarExpansionRequest request;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested
                        || !implementation->similarExpansionRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                request = implementation->similarExpansionRequests.front();
                implementation->similarExpansionRequests.pop_front();
            }
            error.clear();
            // Root 0 lets the daemon resolve the owning live root itself (HEAD c5076c3); a row
            // that names a similarity count always belongs to a scanned root.
            std::vector<SearchResult> hits = client.FindSimilar(0,
                static_cast<std::uint64_t>(request.objectId),
                insights::duplicates::kMaxCachedGroupMembers, error);
            // An empty answer is not a census.  The row claims neighbours, so zero rows means the
            // neighbour plane could not answer (or the row was retired); caching that would make
            // the group permanently unexpandable for this generation.
            if (hits.empty()) {
                omni::diag::RecordBoundaryFailure("worker.similarExpansion.empty", 0,
                    error.empty() ? L"similar group answer was empty" : error.c_str());
                PostToUi([this, objectId = request.objectId, generation = request.generation]
                {
                    if (!implementation || generation != implementation->candidateGeneration) {
                        return;
                    }
                    if (implementation->pendingBatchDuplicate
                        && !implementation->pendingBatchDuplicate->state.hasToken
                        && implementation->pendingBatchDuplicate->state.input.kind
                            == insights::duplicates::DuplicateGroupKind::Similar
                        && implementation->pendingBatchDuplicate->state.objectId == objectId
                        && implementation->pendingBatchDuplicate->state.generation == generation) {
                        // The verb cannot run without the enumeration it was waiting for.
                        CancelPendingBatchDuplicate(
                            L"无法展开相似组，删除操作已取消；请稍后重试", true);
                        return;
                    }
                    ShowStatus(L"无法展开相似组，请稍后重试");
                });
                continue;
            }
            std::vector<insights::duplicates::CopySample> samples;
            samples.reserve(hits.size());
            for (SearchResult const& hit : hits) {
                insights::duplicates::CopySample sample;
                sample.objectId = hit.objectId;
                sample.path = hit.path;
                sample.name = hit.name;
                sample.key = NormalizePathKey(TrimTrailingSeparators(hit.path));
                samples.push_back(std::move(sample));
            }
            PostToUi([this, objectId = request.objectId, generation = request.generation,
                samples = std::move(samples)]() mutable
            {
                if (!implementation) {
                    return;
                }
                if (generation != implementation->candidateGeneration) {
                    if (implementation->pendingBatchDuplicate
                        && !implementation->pendingBatchDuplicate->state.hasToken
                        && implementation->pendingBatchDuplicate->state.input.kind
                            == insights::duplicates::DuplicateGroupKind::Similar
                        && implementation->pendingBatchDuplicate->state.objectId == objectId
                        && implementation->pendingBatchDuplicate->state.generation == generation) {
                        CancelPendingBatchDuplicate(
                            L"搜索结果已更新，删除操作已取消；请重新选择", true);
                    }
                    return;
                }
                implementation->similarCache.Store(static_cast<std::uint64_t>(objectId),
                    generation, std::move(samples));
                ApplyExpansionState();
                SyncRowSlots();
                UpdateResultGeometry(false);
                // A batch verb clicked before this answer landed now has its enumeration.  The
                // snapshot is rebuilt from the row's own wire count plus the cache, never from the
                // rows on screen, and then continues into the ordinary confirmation path.
                if (implementation->pendingBatchDuplicate
                    && !implementation->pendingBatchDuplicate->state.hasToken
                    && implementation->pendingBatchDuplicate->state.input.kind
                        == insights::duplicates::DuplicateGroupKind::Similar
                    && implementation->pendingBatchDuplicate->state.objectId == objectId
                    && implementation->pendingBatchDuplicate->state.generation == generation) {
                    insights::MenuAnchor anchor;
                    anchor.valid = true;
                    anchor.copyRow = false;
                    anchor.path = implementation->pendingBatchDuplicate->state.input.currentPath;
                    anchor.objectId = objectId;
                    anchor.kind = insights::duplicates::DuplicateGroupKind::Similar;
                    const std::optional<DuplicateMenuState> completed =
                        CaptureDuplicateMenuState(anchor);
                    if (!completed.has_value()) {
                        CancelPendingBatchDuplicate(
                            L"无法应用相似组展开结果，删除操作已取消", true);
                        return;
                    }
                    std::optional<PendingBatchDuplicate> pending = TakePendingBatchDuplicate();
                    if (!pending) {
                        return;
                    }
                    ExecuteDuplicateAction(pending->action, *completed);
                }
            });
        }
    }
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.similarExpansion", std::current_exception());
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
        implementation->fullyExpandedObjectId = 0;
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

    void MainWindow::OnResultSelectionChanged(
        IInspectable const&, SelectionChangedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        // The row under the caret changed hands, so its reveal is owed a fresh measure even while
        // a render transaction is running: the layout hook that runs afterwards is what retries.
        implementation->marqueeDirty = true;
        if (implementation->updatingRows) {
            return;
        }
        const int selected = ResultList().SelectedIndex();
        if (selected >= 0
            && static_cast<std::size_t>(selected) < implementation->rowSlots.size()
            && insights::IsNoFileRowSlot(
                implementation->rowSlots[static_cast<std::size_t>(selected)].listed,
                implementation->rowSlots[static_cast<std::size_t>(selected)].copy)) {
            // A native ListView still selects a row that names no file.  Put the Active Result
            // back before the inspector or preview reads it; a row without a file is a label, not
            // an answer.
            RepairSelectionAfterNoFileRow(arguments);
        }
        // Guide 6.1: the Active Result may have moved by keyboard or pointer; the right column
        // follows it instead of showing a stale object.
        UpdateDetailsPanel();
        UpdatePreview();
        // Post it so the attempt happens after this frame's layout; if the panel has still not
        // realized the row, the layout hook keeps the work owed rather than inventing a container.
        PostToUi([this] { StartRowMarquee(); });
    }

    void MainWindow::RepairSelectionAfterNoFileRow(
        SelectionChangedEventArgs const& arguments)
    {
        if (!implementation) {
            return;
        }
        const std::size_t limit = std::min(
            implementation->realRowCount,
            static_cast<std::size_t>(ResultList().Items().Size()));
        // The selection has already moved onto the label by the time this runs; the pair recorded
        // here is what tells a log reader whether the repair moved the caret back up the list.
        const int repairedFrom = ResultList().SelectedIndex();
        int target = -1;
        // A press on the count line asks for the group above it.  When the native list still hands
        // that label the selection, the caret belongs to that group and not to whatever row held it
        // before; preferring the pinned group's own row is what keeps the repair from arrowing out
        // of the copies the person just asked to see.
        if (implementation->pinnedObjectId != 0 && repairedFrom >= 0
            && static_cast<std::size_t>(repairedFrom) < implementation->rowSlots.size()
            && implementation->rowSlots[static_cast<std::size_t>(repairedFrom)].overflow) {
            const int owner = insights::OwningParentRowForSlot(
                implementation->rowSlots, limit, repairedFrom);
            if (owner >= 0 && static_cast<std::size_t>(owner) < implementation->rows.size()
                && implementation->rows[static_cast<std::size_t>(owner)].ObjectId()
                    == implementation->pinnedObjectId) {
                target = owner;
            }
        }
        // The row that held the Active Result before this change is the only honest target.
        // RemovedItems is the one place the list still names it after the selection moved.
        const auto removed = arguments.RemovedItems();
        for (std::uint32_t index = removed.Size(); index > 0 && target < 0; --index) {
            const auto removedItem =
                removed.GetAt(index - 1).try_as<winrt::OmniRepere::ResultItem>();
            if (removedItem == nullptr) {
                continue;
            }
            const std::int64_t objectId = removedItem.ObjectId();
            if (objectId == 0) {
                continue;
            }
            for (std::size_t row = 0; row < limit; ++row) {
                if (implementation->rows[row] != removedItem) {
                    continue;
                }
                const RowSlot& slot = implementation->rowSlots[row];
                if (insights::IsFileRowSlot(slot.listed, slot.copy)
                    && implementation->rows[row].ObjectId() == objectId) {
                    target = static_cast<int>(row);
                }
                break;
            }
            if (target < 0) {
                for (std::size_t row = 0; row < limit; ++row) {
                    const RowSlot& slot = implementation->rowSlots[row];
                    if (insights::IsFileRowSlot(slot.listed, slot.copy)
                        && implementation->rows[row].ObjectId() == objectId) {
                        target = static_cast<int>(row);
                        break;
                    }
                }
            }
        }
        if (target < 0) {
            target = insights::NearestResultFileRow(
                implementation->rowSlots, limit, ResultList().SelectedIndex());
        }
        {
            const RestoreFlag updating{ implementation->updatingRows };
            implementation->updatingRows = true;
            ResultList().SelectedIndex(target);
        }
        omni::diag::LatencyLog::Instance().Phase("overflow.repair",
            std::chrono::microseconds{ 0 },
            ((static_cast<std::uint64_t>(repairedFrom) + 1ull)
                | ((static_cast<std::uint64_t>(target) + 1ull) << 16)));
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
            implementation->documentPreviewRequests.clear();
            // v33: the body already on the wire is told to stop.  The answer it still produces is
            // refused by the generation below, so the cancel is a courtesy to the daemon's parser.
            if (implementation->inFlightDocumentPreviewRequestId != 0) {
                if (implementation->pendingPreviewCancels.size() < MaxPendingPreviewCancels) {
                    implementation->pendingPreviewCancels.push_back(
                        implementation->inFlightDocumentPreviewRequestId);
                }
                implementation->inFlightDocumentPreviewRequestId = 0;
            }
            implementation->documentPreviewObjectId = 0;
            implementation->documentPreviewPath.clear();
            implementation->documentPreviewView = omni::insights::DocumentPreviewView{};
            implementation->documentPreviewHighlightSpans.clear();
            implementation->documentPreviewEvidenceSnippet.clear();
            implementation->documentPreviewContent.reset();
            implementation->documentPreviewShown = false;
            // PR-3: the page lane is cancelled the same way.  The token of the render in flight and
            // the token of anything still queued are both flipped, so neither survives the column.
            if (implementation->pdfPageCancel) {
                implementation->pdfPageCancel->store(true, std::memory_order_relaxed);
            }
            for (Implementation::PdfPageRequest& request : implementation->pdfPageRequests) {
                if (request.cancel) {
                    request.cancel->store(true, std::memory_order_relaxed);
                }
            }
            implementation->pdfPageRequests.clear();
        }
        implementation->signal.notify_all();
        if (implementation->previewTimer) {
            implementation->previewTimer.Stop();
        }
        if (implementation->documentPreviewTimer) {
            implementation->documentPreviewTimer.Stop();
        }
        if (implementation->documentPreviewDeadlineTimer) {
            implementation->documentPreviewDeadlineTimer.Stop();
        }
        if (implementation->pdfPageTimer) {
            implementation->pdfPageTimer.Stop();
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
            Grid::SetColumnSpan(text, 2);
        }
        if (auto image = DetailsPreviewImage()) {
            Grid::SetColumnSpan(image, 2);
        }
        if (auto page = DetailsPdfPage()) {
            page.Source(nullptr);
            page.Visibility(Visibility::Collapsed);
        }
        // PR-5.2: the frames belong to the row and the raster, so both halves leave together.
        PaintOcrOverlay(0);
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
        // A new Active Result inherits nothing from the last one.  The body, the pending flag and
        // the identity are the projection of exactly one row, so they are reset before that row is
        // read; otherwise the repaint paths could keep describing the previous document.
        implementation->documentPreviewShown = false;
        implementation->documentPreviewView = omni::insights::DocumentPreviewView{};
        implementation->documentPreviewHighlightSpans.clear();
        implementation->documentPreviewEvidenceSnippet.clear();
        implementation->documentPreviewContent.reset();
        implementation->documentPreviewObjectId = 0;
        implementation->documentPreviewPath.clear();
        // The previous row no longer owes its body.  The cancel is queued rather than sent here:
        // ClearPreview and PreparePreview both run on the UI thread, and the status worker owns
        // the only status connection.
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->inFlightDocumentPreviewRequestId != 0) {
                if (implementation->pendingPreviewCancels.size() < MaxPendingPreviewCancels) {
                    implementation->pendingPreviewCancels.push_back(
                        implementation->inFlightDocumentPreviewRequestId);
                }
                implementation->inFlightDocumentPreviewRequestId = 0;
            }
        }
        implementation->signal.notify_all();
        if (implementation->documentPreviewTimer) {
            implementation->documentPreviewTimer.Stop();
        }
        if (implementation->documentPreviewDeadlineTimer) {
            implementation->documentPreviewDeadlineTimer.Stop();
        }
        if (implementation->pdfPageTimer) {
            implementation->pdfPageTimer.Stop();
        }
        if (auto page = DetailsPdfPage()) {
            page.Source(nullptr);
            page.Visibility(Visibility::Collapsed);
        }
        // A row without a raster takes the whole box again; the page column is empty rather than
        // leaving the excerpt squeezed into the left band of a box that has nothing beside it.
        if (auto scroll = DetailsPreviewScroll()) {
            Grid::SetColumnSpan(scroll, 2);
        }
        if (auto image = DetailsPreviewImage()) {
            Grid::SetColumnSpan(image, 2);
        }
        PaintOcrOverlay(0);
        bool wantsImage = false;
        bool wantsDocument = false;
        bool wantsPdfPage = false;
        std::uint32_t pdfPage = 0;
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
                // The row must be a document family the backend parses, and it must carry the
                // object id the daemon re-verifies the text against.  A row without one can still
                // show its evidence sentence; it cannot ask for a body it cannot identify.
                wantsDocument = omni::insights::KindWantsDocumentPreview(
                    implementation->previewHit.kind, implementation->previewHit.path)
                    && implementation->previewHit.objectId != 0
                    && !implementation->previewPath.empty();
                // PR-3: a PDF hit carries a 1-based page.  The object id is required because the
                // cache and the present path both re-verify the row by identity, and the extension
                // keeps a non-PDF document that happens to carry a page from reaching the renderer.
                wantsPdfPage = implementation->previewHit.page
                    && *implementation->previewHit.page > 0
                    && implementation->previewHit.objectId != 0
                    && omni::insights::IsPdfPath(implementation->previewPath);
                if (wantsPdfPage) {
                    pdfPage = *implementation->previewHit.page;
                }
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
        // PR-2: the body obeys the same hover rule as a picture -- a disabled hover refresh leaves
        // the evidence sentence in place, and a live hover delay is the settle pause.  A document
        // and a picture are disjoint extension families, so the two lanes never run for one row.
        if (wantsDocument && !hoverRefreshDisabled) {
            const std::uint32_t delayMs = fromHover && implementation->previewHoverDelayMs > 0
                ? implementation->previewHoverDelayMs
                : static_cast<std::uint32_t>(PreviewEnrichDelayMs);
            if (delayMs == 0) {
                SearchResult armed;
                {
                    std::lock_guard lock{ implementation->mutex };
                    armed = implementation->previewHit;
                }
                RequestDocumentPreview(generation, armed);
            }
            else if (implementation->documentPreviewTimer) {
                implementation->documentPreviewTimer.Interval(std::chrono::milliseconds{
                    static_cast<int>(delayMs) });
                implementation->documentPreviewTimer.Start();
            }
        }
        // PR-3: the page raster obeys the same hover rule as the body -- a disabled hover refresh
        // leaves only the excerpt, and a live hover delay is the settle pause.  A cached page is
        // painted here, in the frame the row was selected in, and never waits for the renderer.
        const bool pdfReplayed = wantsPdfPage && ReuseCachedPdfPage(generation, pdfPage);
        if (wantsPdfPage && !pdfReplayed && !hoverRefreshDisabled) {
            const std::uint32_t delayMs = fromHover && implementation->previewHoverDelayMs > 0
                ? implementation->previewHoverDelayMs
                : static_cast<std::uint32_t>(PreviewEnrichDelayMs);
            if (delayMs == 0) {
                SearchResult armed;
                {
                    std::lock_guard lock{ implementation->mutex };
                    armed = implementation->previewHit;
                }
                RequestPdfPage(generation, armed, pdfPage);
            }
            else if (implementation->pdfPageTimer) {
                implementation->pdfPageTimer.Interval(std::chrono::milliseconds{
                    static_cast<int>(delayMs) });
                implementation->pdfPageTimer.Start();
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
        // PR-3: a page that is already up owns the narrow right band.  ApplyPreview runs after the
        // cached-page replay and after every text/image paint, so without this the two-column
        // geometry a page established would be flattened back to one full-width column and the
        // excerpt would paint underneath the page.  The page control itself is never touched here:
        // PresentPdfPage and ReuseCachedPdfPage own its source and visibility.
        if (auto page = DetailsPdfPage()) {
            const bool pageVisible = page.Visibility() == Visibility::Visible;
            if (auto text = DetailsPreviewScroll()) {
                Grid::SetColumnSpan(text, pageVisible && !showImage ? 1 : 2);
            }
            if (auto imageElement = DetailsPreviewImage()) {
                Grid::SetColumnSpan(imageElement, pageVisible ? 1 : 2);
            }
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
                && implementation->previewCache.Find(PreviewCacheKeyFor(slot->objectId, slot->path, stamp))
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
        // The cap is spent on rows that can be previewed.  The page past the end of the answer is
        // drawn as nothing and asks the projection for nothing, so a queue that counted it would
        // warm fewer real rows for nothing in return.  `items` stays the collection count: the
        // extent below is divided by it, and blanks are part of what the panel lays out.
        const int rows = static_cast<int>(
            std::min<std::size_t>(implementation->realRowCount,
                static_cast<std::size_t>(items)));
        if (rows <= 0) {
            return;
        }
        std::vector<int> ordered;
        ordered.reserve(MaxPreviewViewportRows);
        const auto append = [&ordered, rows](int index)
        {
            if (index < 0 || index >= rows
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
    // A worker thread is a thread entry point: nothing above it can report a
    // failure, so an exception that escapes becomes std::terminate and the launcher
    // disappears.  The loop loses one feature instead, and the log says which.
    try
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
                // A video source cannot be decoded by WIC here, and the
                // ingest plane's cached first keyframe is the only bitmap a
                // video row ever shows.  A miss therefore stays blank instead
                // of spending a bounded read on a container this decoder
                // cannot open.
                const bool sourceIsVideo = omni::insights::HasVideoExtension(path);
                std::optional<std::uint64_t> declared = hit.indexedSize;
                if (!declared) {
                    WIN32_FILE_ATTRIBUTE_DATA data{};
                    if (GetFileAttributesExW(path.c_str(), GetFileExInfoStandard, &data) != FALSE) {
                        declared = (static_cast<std::uint64_t>(data.nFileSizeHigh) << 32)
                            | data.nFileSizeLow;
                    }
                }
                if (!sourceIsVideo && declared && *declared <= MaxPreviewFallbackSourceBytes) {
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
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.preview", std::current_exception());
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

    void MainWindow::RequestDocumentPreview(std::uint64_t generation, SearchResult const& hit)
    {
        if (!implementation || hit.objectId == 0 || hit.path.empty()) {
            return;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive
                || generation != implementation->previewGeneration) {
                return;
            }
            Implementation::DocumentPreviewRequest request;
            request.generation = generation;
            request.hit = hit;
            // metaCache is UI-thread-only and this call runs on the UI thread, so the stat a
            // rendered row already paid for is the freshest identity on hand.  The indexed fields
            // remain the fallback: absent on the launcher path, exact whenever present.
            omni::insights::FileMeta meta;
            if (implementation->metaCache.Get(hit.path, meta)) {
                request.expectedSize = meta.sizeBytes;
                if (meta.modifiedMs
                    && *meta.modifiedMs
                        <= static_cast<std::uint64_t>(
                            std::numeric_limits<std::int64_t>::max())) {
                    request.expectedMtimeMs = static_cast<std::int64_t>(*meta.modifiedMs);
                }
            }
            if (!request.expectedSize) {
                request.expectedSize = hit.indexedSize;
            }
            if (!request.expectedMtimeMs && hit.indexedMtimeMs
                && *hit.indexedMtimeMs
                    <= static_cast<std::uint64_t>(std::numeric_limits<std::int64_t>::max())) {
                request.expectedMtimeMs =
                    static_cast<std::int64_t>(*hit.indexedMtimeMs);
            }
            implementation->documentPreviewRequests.assign(1u, std::move(request));
            if (!implementation->documentPreviewWorker) {
                // A launcher that cannot create one more thread still has rows to draw.  The body
                // degrades to the evidence sentence the column already holds instead of letting a
                // std::system_error escape into the XAML callback that asked for the preview.
                try {
                    implementation->documentPreviewWorker =
                        std::thread{ [this] { DocumentPreviewWorker(); } };
                }
                catch (...) {
                    implementation->documentPreviewRequests.clear();
                    omni::diag::RecordBoundaryThrow("request.docPreview.spawn",
                        std::current_exception());
                    return;
                }
            }
        }
        implementation->signal.notify_all();
    }

    void MainWindow::DocumentPreviewWorker()
    // A worker thread is a thread entry point: an exception that escapes becomes std::terminate and
    // the launcher disappears.  The loop loses the body instead, and the log names the boundary.
    try
    {
        SearchClient client;
        while (true) {
            Implementation::DocumentPreviewRequest request;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested
                        || !implementation->documentPreviewRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                request = std::move(implementation->documentPreviewRequests.front());
                implementation->documentPreviewRequests.pop_front();
                // A row the person has already left is dropped rather than asked for: its body
                // would be refused on arrival anyway, and the round trip is the cost this check
                // exists to avoid.
                if (!implementation->previewActive
                    || request.generation != implementation->previewGeneration) {
                    continue;
                }
            }
            omni::ipc::DocumentPreviewRequest wire;
            wire.objectId = request.hit.objectId;
            wire.path = request.hit.path;
            // The identity was snapshotted on the UI thread; the worker only forwards it.
            wire.expectedSize = request.expectedSize;
            wire.expectedMtimeMs = request.expectedMtimeMs;
            // A page number the hit actually carries is the only position worth naming.  The
            // daemon answers None when it cannot prove one, and the formatter then writes no prefix.
            if (request.hit.page && *request.hit.page > 0) {
                wire.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Page;
                wire.locator.page = *request.hit.page;
            }
            else if (request.hit.slide && *request.hit.slide > 0) {
                wire.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Slide;
                wire.locator.slide = *request.hit.slide;
            }
            else if (request.hit.section && !request.hit.section->empty()) {
                // v30: the label is exactly what the engine stored for the
                // matched heading, so the re-parse can open that chapter
                // instead of the whole-body prefix.  The decoder only accepts
                // a non-empty label within the daemon's own byte bound.
                wire.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Section;
                wire.locator.section = *request.hit.section;
            }
            wire.mode = omni::ipc::DocumentPreviewMode::TextContext;
            wire.maxChars = omni::ipc::MaxDocumentPreviewChars;
            omni::ipc::DocumentPreviewContent content;
            std::wstring error;
            bool ok = false;
            const auto ipcAt = std::chrono::steady_clock::now();
            // v33 KI-06: the deadline starts when the frame leaves, not when the answer arrives.
            // A daemon that stalls never calls back, so the id has to be captured on the send side.
            const std::uint64_t requestGeneration = request.generation;
            const std::uint64_t requestObjectId = request.hit.objectId;
            const std::wstring requestPath = request.hit.path;
            // onSent runs synchronously on this worker thread right after the frame leaves, so the
            // id it hands back is the one this iteration has to reason about.
            std::uint64_t sentRequestId = 0;
            try {
                ok = client.RequestDocumentPreview(wire, content, error,
                    [this, requestGeneration, requestObjectId, requestPath,
                        &sentRequestId](std::uint64_t requestId)
                    {
                        sentRequestId = requestId;
                        PostToUi([this, requestGeneration, requestObjectId, requestPath, requestId]
                        {
                            if (!implementation) {
                                return;
                            }
                            std::lock_guard lock{ implementation->mutex };
                            if (implementation->exitRequested || !implementation->previewActive
                                || requestGeneration != implementation->previewGeneration
                                || implementation->previewHit.objectId != requestObjectId
                                || implementation->previewPath != requestPath) {
                                return;
                            }
                            implementation->inFlightDocumentPreviewRequestId = requestId;
                            implementation->documentPreviewDeadlineAt =
                                std::chrono::steady_clock::now()
                                + std::chrono::milliseconds{ DefaultPreviewDeadlineMs };
                            if (implementation->documentPreviewDeadlineTimer) {
                                implementation->documentPreviewDeadlineTimer.Stop();
                                implementation->documentPreviewDeadlineTimer.Start();
                            }
                        });
                    });
            }
            catch (...) {
                // The column falls back to a fixed sentence; a transport failure is a missing
                // body, not an error dialog in the middle of a search.
                ok = false;
                content = omni::ipc::DocumentPreviewContent{};
            }
            omni::diag::LatencyLog::Instance().Phase("preview.document.ipc",
                std::chrono::steady_clock::now() - ipcAt, ok ? 1u : 0u);
            PostToUi([this, generation = request.generation, hit = std::move(request.hit),
                content = std::move(content), ok, requestId = sentRequestId]
            {
                PresentDocumentPreview(generation, hit, content, ok, requestId);
            });
        }
    }
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.docPreview", std::current_exception());
    }

    void MainWindow::PresentDocumentPreview(std::uint64_t generation, SearchResult const& hit,
        omni::ipc::DocumentPreviewContent const& content, bool ok, std::uint64_t requestId)
    {
        if (!implementation) {
            return;
        }
        // A transport failure and a daemon status are both "no body", but they read differently to
        // a person, and the status vocabulary is fixed by BuildDocumentPreviewView.
        omni::insights::DocumentPreviewView view = ok
            ? omni::insights::BuildDocumentPreviewView(content)
            : omni::insights::DocumentPreviewView{};
        if (!ok) {
            view.status = L"文档预览暂时不可用。";
        }
        if (ok && view.bodyPrefix) {
            // The crop scans a bounded body prefix with the same matcher the painter uses.  Read
            // the query under the lock, but run the scan outside it so the window mutex is never
            // held for a match pass.
            std::wstring highlightQuery;
            {
                std::lock_guard lock{ implementation->mutex };
                if (implementation->exitRequested) {
                    return;
                }
                highlightQuery = implementation->highlightQuery;
            }
            omni::insights::LocateDocumentPreviewMatch(view, highlightQuery);
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested) {
                return;
            }
            if (!implementation->previewActive
                || generation != implementation->previewGeneration) {
                return;
            }
            if (implementation->previewHit.objectId != hit.objectId
                || implementation->previewPath != hit.path) {
                return;
            }
            // v33: a body that belongs to a superseded request for this same row is dropped.  Zero
            // is not a mismatch: it means the local deadline already fired and cleared the slot, and
            // the daemon's terminal Tier-0 answer is still the right body for this row.
            if (implementation->inFlightDocumentPreviewRequestId != 0
                && requestId != implementation->inFlightDocumentPreviewRequestId) {
                return;
            }
            implementation->inFlightDocumentPreviewRequestId = 0;
            implementation->documentPreviewView = std::move(view);
            implementation->documentPreviewHighlightSpans = hit.highlightSpans;
            implementation->documentPreviewEvidenceSnippet = hit.evidenceSnippet;
            // PR-5.2: the geometry rides with the same reply, and keeping it here is what lets the
            // frames draw whether this answer beat the raster or arrived after it.
            implementation->documentPreviewContent =
                ok ? std::optional<omni::ipc::DocumentPreviewContent>{ content } : std::nullopt;
            implementation->documentPreviewObjectId = hit.objectId;
            implementation->documentPreviewPath = hit.path;
            implementation->documentPreviewShown = true;
        }
        if (implementation->documentPreviewDeadlineTimer) {
            implementation->documentPreviewDeadlineTimer.Stop();
        }
        if (auto preview = DetailsPreview()) {
            // The body goes in through the element the XAML already declares rather than through
            // ApplyPreview, whose contract is a picture; the column measures itself afterwards.
            EnsurePreviewBrushes();
            EnsureHighlightBrushes();
            PaintDocumentPreview(preview, implementation->documentPreviewView,
                implementation->previewLabelBrush, implementation->previewToneBrush,
                implementation->highlightQuery,
                implementation->documentPreviewHighlightSpans,
                implementation->documentPreviewEvidenceSnippet,
                implementation->exactHighlightBrush, implementation->similarHighlightBrush);
        }
        ApplyPreview(generation);
        if (hit.page && *hit.page > 0) {
            PaintOcrOverlay(*hit.page);
        }
        RequestPreviewMeasurement();
    }

    void MainWindow::RequestPdfPage(std::uint64_t generation, SearchResult const& hit,
        std::uint32_t page)
    {
        // The row has to prove three things before a renderer is allowed to open it: an identity the
        // daemon re-verifies, a 1-based page the hit actually carries, and an extension that agrees
        // with the one the glyph table draws.  Anything else would either render another file's page
        // or claim a page for a document the backend never parsed.
        if (!implementation || hit.objectId == 0 || hit.path.empty() || page == 0
            || !hit.page || *hit.page != page || !omni::insights::IsPdfPath(hit.path)) {
            return;
        }
        // The token belongs to this request, not to the window: a request that has already left the
        // queue still has to be stoppable while its render is inside the PDF runtime.  The worker
        // keeps its own reference, so the token lives exactly as long as that render does.
        auto cancel = std::make_shared<std::atomic<bool>>(false);
        bool spawnFailed = false;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive
                || generation != implementation->previewGeneration) {
                return;
            }
            // Newest wins: the render already in flight and everything queued behind it describe a
            // row the person has left.  Both tokens are flipped before the queue is replaced so the
            // worker can abandon the old page at its next poll instead of finishing it.
            if (implementation->pdfPageCancel) {
                implementation->pdfPageCancel->store(true, std::memory_order_relaxed);
            }
            for (Implementation::PdfPageRequest& queued : implementation->pdfPageRequests) {
                if (queued.cancel) {
                    queued.cancel->store(true, std::memory_order_relaxed);
                }
            }
            implementation->pdfPageRequests.clear();
            Implementation::PdfPageRequest request;
            request.generation = generation;
            request.hit = hit;
            request.page = page;
            request.cancel = cancel;
            implementation->pdfPageRequests.push_back(std::move(request));
            implementation->pdfPageCancel = cancel;
            if (!implementation->pdfPageWorker) {
                try {
                    implementation->pdfPageWorker = std::thread{ [this] { PdfPageWorker(); } };
                }
                catch (...) {
                    implementation->pdfPageRequests.clear();
                    implementation->pdfPageCancel.reset();
                    omni::diag::RecordBoundaryThrow("request.pdfPage.spawn",
                        std::current_exception());
                    spawnFailed = true;
                }
            }
        }
        if (!spawnFailed) {
            implementation->signal.notify_all();
        }
    }

    void MainWindow::PdfPageWorker()
    // A worker thread is a thread entry point: an exception that escapes becomes std::terminate and
    // the launcher disappears.  The loop loses the page instead, and the log names the boundary.
    try
    {
        while (true) {
            Implementation::PdfPageRequest request;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested
                        || !implementation->pdfPageRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                request = std::move(implementation->pdfPageRequests.front());
                implementation->pdfPageRequests.pop_front();
                // A row the person has already left is dropped rather than rendered: its page would
                // be refused on arrival anyway, and the raster is the cost this check exists to avoid.
                if (!implementation->previewActive
                    || request.generation != implementation->previewGeneration
                    || (request.cancel && request.cancel->load(std::memory_order_relaxed))) {
                    continue;
                }
            }
            const auto started = std::chrono::steady_clock::now();
            omni::insights::PdfPageOutcome outcome = omni::insights::RenderPdfPage(
                request.hit.path, request.page, omni::insights::PdfRenderMaxWidth,
                request.cancel.get());
            omni::diag::LatencyLog::Instance().Phase("preview.pdf.render",
                std::chrono::steady_clock::now() - started, outcome.ok ? 1u : 0u);
            PostToUi([this, generation = request.generation, hit = std::move(request.hit),
                page = request.page, outcome = std::move(outcome)]() mutable
            {
                // The surface can be a megapixel, so it travels into the UI call by move rather than
                // being copied through the dispatcher capture.
                PresentPdfPage(generation, hit, page, std::move(outcome));
            });
        }
    }
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.pdfPage", std::current_exception());
    }

    void MainWindow::PresentPdfPage(std::uint64_t generation, SearchResult const& hit,
        std::uint32_t page, omni::insights::PdfPageOutcome outcome)
    {
        if (!implementation) {
            return;
        }
        // A page cancelled by a newer request or a closed preview must not repaint the column: the
        // answer that replaces it owns the pixels, and this one would only flicker them away first.
        if (outcome.cancelled) {
            return;
        }
        // The identity is checked before the raster is painted: a surface that belongs to a row the
        // person has left would otherwise pay for a megapixel upload it then throws away.
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested
                || !implementation->previewActive
                || generation != implementation->previewGeneration) {
                return;
            }
            // The worker may finish after the Active Result moved; the object id, the path and the
            // page number together are the proof that this raster still describes the row on screen.
            if (implementation->previewHit.objectId != hit.objectId
                || implementation->previewPath != hit.path
                || !implementation->previewHit.page
                || *implementation->previewHit.page != page) {
                return;
            }
        }
        Media::ImageSource painted{ nullptr };
        if (outcome.ok && !outcome.surface.IsEmpty()) {
            omni::diag::ScopedPhase paint("preview.pdf.paint");
            painted = PaintPreviewSurface(outcome.surface);
            paint.Detail(outcome.surface.width);
        }
        if (painted != nullptr) {
            if (auto image = DetailsPdfPage()) {
                image.Source(painted);
                image.Visibility(Visibility::Visible);
            }
            // The excerpt keeps the left band: the page is the second half of one answer, not a
            // replacement for the text that names what was matched.
            if (auto scroll = DetailsPreviewScroll()) {
                Grid::SetColumnSpan(scroll, 1);
            }
            if (auto image = DetailsPreviewImage()) {
                Grid::SetColumnSpan(image, 1);
            }
            RememberPdfPage(hit, page, painted,
                omni::insights::PreviewDecodedBytes(outcome.surface.width, outcome.surface.height));
            PaintOcrOverlay(page);
        }
        else {
            // A page the renderer declined leaves the excerpt the whole box instead of squeezing it
            // into a band beside nothing.
            if (auto image = DetailsPdfPage()) {
                image.Source(nullptr);
                image.Visibility(Visibility::Collapsed);
            }
            if (auto scroll = DetailsPreviewScroll()) {
                Grid::SetColumnSpan(scroll, 2);
            }
            if (auto image = DetailsPreviewImage()) {
                Grid::SetColumnSpan(image, 2);
            }
            PaintOcrOverlay(0);
        }
        RequestPreviewMeasurement();
    }

    bool MainWindow::ReuseCachedPdfPage(std::uint64_t generation, std::uint32_t page)
    {
        // detail 1 means the column painted a cached page and the person waited for no render.
        omni::diag::ScopedPhase replay("preview.pdf.replay");
        if (!implementation || page == 0) {
            return false;
        }
        SearchResult hit;
        std::wstring path;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive
                || generation != implementation->previewGeneration) {
                return false;
            }
            hit = implementation->previewHit;
            path = implementation->previewPath;
            if (hit.objectId == 0 || !hit.page || *hit.page != page) {
                return false;
            }
        }
        if (path.empty()) {
            return false;
        }
        const std::uint64_t stamp = PreviewStampFor(hit);
        if (stamp == 0) {
            return false;
        }
        auto* const entry = implementation->previewCache.Find(
            PreviewCacheKeyFor(hit.objectId, path, stamp, omni::insights::PdfRenderMaxWidth, page,
                omni::insights::PdfRendererVersion));
        // A page entry carries no `source`: it is not a preview file the daemon named but pixels this
        // window rasterised itself, so only the bitmap has to prove the entry is usable.
        if (entry == nullptr || entry->value.bitmap == nullptr) {
            return false;
        }
        const Media::ImageSource bitmap = entry->value.bitmap;
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested || !implementation->previewActive
                || generation != implementation->previewGeneration
                || implementation->previewPath != path
                || !implementation->previewHit.page
                || *implementation->previewHit.page != page) {
                return false;
            }
        }
        if (auto image = DetailsPdfPage()) {
            image.Source(bitmap);
            image.Visibility(Visibility::Visible);
        }
        if (auto scroll = DetailsPreviewScroll()) {
            Grid::SetColumnSpan(scroll, 1);
        }
        if (auto image = DetailsPreviewImage()) {
            Grid::SetColumnSpan(image, 1);
        }
        PaintOcrOverlay(page);
        replay.Detail(1);
        RequestPreviewMeasurement();
        return true;
    }

    void MainWindow::RememberPdfPage(omni::ipc::SearchResult const& hit, std::uint32_t page,
        Microsoft::UI::Xaml::Media::ImageSource const& bitmap, std::size_t bytes)
    {
        // detail 1 = a page entered the ledger, 0 = it was declined or could not be named.
        omni::diag::ScopedPhase record("preview.pdf.record");
        if (!implementation || bitmap == nullptr || page == 0 || hit.path.empty()) {
            return;
        }
        const std::uint64_t stamp = PreviewStampFor(hit);
        if (stamp == 0) {
            return;
        }
        const omni::insights::PreviewCacheKey key = PreviewCacheKeyFor(hit.objectId, hit.path, stamp,
            omni::insights::PdfRenderMaxWidth, page, omni::insights::PdfRendererVersion);
        Implementation::PreviewCacheEntries evicted;
        implementation->previewCache.Reconcile(
            [](Implementation::PreviewCacheMap::Entry const& entry)
            {
                return PreviewSurfaceBytes(entry.value.bitmap);
            }, evicted);
        Implementation::PreviewValue value;
        value.bitmap = bitmap;
        // `source` stays empty on purpose: the page is not the daemon's preview file, and leaving it
        // empty is what keeps ReuseCachedPreview from mistaking a page for an image decode.
        if (implementation->previewCache.Insert(key,
            bytes == 0 ? omni::insights::PreviewCacheReservationBytes : bytes,
            std::move(value), evicted)) {
            record.Detail(1);
        }
    }

    // PR-5.2: the OCR frames on top of a rasterised page.  The geometry the daemon returns is
    // measured in the decoded source image's pixels, and the raster here is the same page at a
    // different size, so every box is mapped twice: source pixels -> raster pixels, then raster
    // pixels -> the slot the Image holds.  Uniform stretch keeps the aspect and centres the
    // picture, which is where the two offsets come from.  A page whose passages carry no geometry,
    // or a raster that is not on screen, answers with no frames rather than with invented ones.
    void MainWindow::PaintOcrOverlay(std::uint32_t page)
    {
        if (!implementation) {
            return;
        }
        const auto canvas = DetailsOcrOverlay();
        if (!canvas) {
            return;
        }
        // Clearing first is what makes this call double as "the answer is gone": every caller that
        // drops the raster or the row reaches here with page 0 and leaves an empty canvas behind.
        canvas.Children().Clear();
        canvas.Visibility(Visibility::Collapsed);
        implementation->ocrOverlaySlotWidth = 0.0;
        implementation->ocrOverlaySlotHeight = 0.0;
        if (page == 0) {
            return;
        }
        std::optional<omni::ipc::DocumentPreviewContent> content;
        {
            std::lock_guard lock{ implementation->mutex };
            if (!implementation->previewActive) {
                return;
            }
            content = implementation->documentPreviewContent;
        }
        if (!content || content->status != omni::ipc::DocumentPreviewStatus::Ok) {
            return;
        }
        const auto image = DetailsPdfPage();
        if (!image || image.Visibility() != Visibility::Visible) {
            return;
        }
        const auto source = image.Source();
        if (source == nullptr) {
            return;
        }
        const auto bitmap = source.try_as<Media::Imaging::WriteableBitmap>();
        if (!bitmap) {
            return;
        }
        const double pixelWidth = static_cast<double>(bitmap.PixelWidth());
        const double pixelHeight = static_cast<double>(bitmap.PixelHeight());
        const double slotWidth = image.ActualWidth();
        const double slotHeight = image.ActualHeight();
        if (pixelWidth <= 0.0 || pixelHeight <= 0.0 || slotWidth <= 0.0 || slotHeight <= 0.0) {
            // The element is visible but has not been arranged yet; the next measurement pass sees
            // a real size and paints.  Recording 0 here is what makes that pass repaint.
            return;
        }
        // The frames are bounded twice over: three passages of at most 32 boxes each is the wire
        // contract, and the total is capped again so a corrupt reply cannot turn into an unbounded
        // visual tree.
        constexpr std::size_t MaxOverlayFrames = 128;
        const double scale = (slotWidth / pixelWidth < slotHeight / pixelHeight)
            ? slotWidth / pixelWidth
            : slotHeight / pixelHeight;
        const double offsetX = (slotWidth - pixelWidth * scale) * 0.5;
        const double offsetY = (slotHeight - pixelHeight * scale) * 0.5;
        const Media::SolidColorBrush stroke{ Windows::UI::Color{ 0xFF, 0x2E, 0x8B, 0x57 } };
        const Media::SolidColorBrush fill{ Windows::UI::Color{ 0x26, 0x2E, 0x8B, 0x57 } };
        std::size_t painted = 0;
        for (auto const& segment : content->segments) {
            if (painted >= MaxOverlayFrames) {
                break;
            }
            if (segment.locator.kind != omni::ipc::DocumentPreviewLocatorKind::Page
                || segment.locator.page != page || !segment.geometry.has_value()) {
                continue;
            }
            const auto& geometry = *segment.geometry;
            if (geometry.imageWidth == 0 || geometry.imageHeight == 0) {
                continue;
            }
            const double sourceScaleX =
                pixelWidth / static_cast<double>(geometry.imageWidth);
            const double sourceScaleY =
                pixelHeight / static_cast<double>(geometry.imageHeight);
            for (auto const& box : geometry.boxes) {
                if (painted >= MaxOverlayFrames) {
                    break;
                }
                if (box.x0 < 0 || box.y0 < 0 || box.x1 <= box.x0 || box.y1 <= box.y0) {
                    continue;
                }
                const double left = offsetX + static_cast<double>(box.x0) * sourceScaleX * scale;
                const double top = offsetY + static_cast<double>(box.y0) * sourceScaleY * scale;
                const double width = static_cast<double>(box.x1 - box.x0) * sourceScaleX * scale;
                const double height = static_cast<double>(box.y1 - box.y0) * sourceScaleY * scale;
                if (!(width > 0.0) || !(height > 0.0)) {
                    continue;
                }
                Shapes::Rectangle frame;
                frame.Width(width);
                frame.Height(height);
                frame.Stroke(stroke);
                frame.StrokeThickness(1.0);
                frame.Fill(fill);
                Canvas::SetLeft(frame, left);
                Canvas::SetTop(frame, top);
                canvas.Children().Append(frame);
                ++painted;
            }
        }
        // The size is recorded whether or not a frame was found: a page with no measured passages
        // is a settled answer, and leaving 0 there would rebuild an empty canvas on every pass.
        implementation->ocrOverlaySlotWidth = slotWidth;
        implementation->ocrOverlaySlotHeight = slotHeight;
        if (painted != 0) {
            canvas.Visibility(Visibility::Visible);
        }
    }

    void MainWindow::RepaintOcrOverlay()
    {
        if (!implementation) {
            return;
        }
        const auto image = DetailsPdfPage();
        if (!image || image.Visibility() != Visibility::Visible || image.Source() == nullptr) {
            return;
        }
        // A page raster spreads into whatever the column gives it, so an unchanged size means every
        // frame is still where it was painted and this pass owes nothing.
        if (image.ActualWidth() == implementation->ocrOverlaySlotWidth
            && image.ActualHeight() == implementation->ocrOverlaySlotHeight) {
            return;
        }
        std::optional<std::uint32_t> page;
        {
            std::lock_guard lock{ implementation->mutex };
            if (!implementation->previewActive) {
                return;
            }
            page = implementation->previewHit.page;
        }
        if (!page || *page == 0) {
            return;
        }
        PaintOcrOverlay(*page);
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
        auto* const entry = implementation->previewCache.Find(PreviewCacheKeyFor(hit.objectId, path, stamp));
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
        auto* const entry = implementation->previewCache.Find(PreviewCacheKeyFor(hit.objectId, hit.path, stamp));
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
        const omni::insights::PreviewCacheKey key = PreviewCacheKeyFor(hit.objectId, hit.path, stamp);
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

    // Guide 7.2 (revision): a group opens on a click and only on a click.  The hover path is gone
    // -- nothing arms it, and a pointer resting on a row must never move the list under the hand
    // that is reading it.  The timer and this callback stay because the dispatcher timer they feed
    // is also the one AbortDuplicateHover and ScheduleHoverCollapse stop; keeping the sink inert
    // means no future change can resurrect hover expansion by starting that timer again.
    void MainWindow::CompleteDuplicateHover()
    {
        if (!implementation) {
            return;
        }
        implementation->hoverCandidateId = 0;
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
            // Same moment, opposite question: the warm asks what is now visible, this asks whether
            // what is visible has run out.  After the warm on purpose, so a page turn never spends the
            // speculative lane on rows the wheel has already scrolled past.
            MaybeExtendForScroll();
            // The gesture is over, so the next wheel burst may spend its one page.
            implementation->wheelPageConsumed = false;
            // The selection may have been virtualized away mid-gesture; the reveal is re-measured
            // once the wheel has stopped rather than fighting the list for the viewport.
            implementation->marqueeDirty = true;
            PostToUi([this] { StartRowMarquee(); });
            return;
        }
        AbortDuplicateHover();
        // A list being wheeled is not a place for horizontal motion.
        StopRowMarquee();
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
    int MainWindow::SyncRowSlots(bool refreshSelection)
    {
        if (!implementation) {
            return -1;
        }
        // The row pass in four named parts.  Its total was on the record and its inside was not, so
        // every number this function spends now says which of the four scans spent it: building the
        // next tables, decorating the duplicate tree, diffing against the live list, and restoring
        // the Active Result.  A lap costs one steady_clock read and one conditional log line.
        LapTimer laps;
        const auto items = ResultList().Items();
        const int previousSelection = ResultList().SelectedIndex();
        // The Active Result comes back by file and not by row object.  Row objects are pooled by
        // position now, so identity would answer "the same slot", which after a type tab is the
        // same row showing a different file -- the Active Result would stay put while the file it
        // named had left the answer.  DedupeHits makes objectId unique across the batch, so it is
        // the one key that survives a projection, a page window and an inserted copy row.
        std::int64_t previousObjectId = 0;
        if (previousSelection >= 0 && static_cast<std::size_t>(previousSelection) < items.Size()) {
            if (winrt::OmniRepere::ResultItem const previous = items
                .GetAt(static_cast<std::uint32_t>(previousSelection))
                .try_as<winrt::OmniRepere::ResultItem>()) {
                previousObjectId = previous.ObjectId();
            }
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
                nextSlots.push_back(RowSlot{ -1, -1, true });
            }
        }
        // The positions past the answer stay on the list, painted blank.  Releasing a realized
        // container costs about what painting one does -- 1.77..2.13 ms each, measured inside the
        // collection notification on a type-tab switch (_tmp/bench-results/gui-diag) -- and a type
        // tab changes the length of the answer, which used to take six containers away at once.
        // The blanks come out of the same position-keyed pool as the real rows, so the object at a
        // position survives its occupant and the differ below finds nothing to move.  A pool slot
        // is only ever a blank or a parent, never both in one pass: the parents own pool indices
        // below rendered.size() and padding starts at the full row count, which is never smaller.
        const std::size_t realRows = nextRows.size();
        // A confirmed zero under a real question keeps the page as well.  Emptying the list made
        // the panel release every realized container in one notification (7 releases, 9.3 ms on a
        // tab walk) and realize them one per frame when the next tab answered again (43 ms, with a
        // UI callback queued 42.7 ms behind it); a blank position costs nothing to paint and draws
        // nothing, so the zero the person reads is still the no-match message.  Only a blank query,
        // which has no card at all, owns no page.
        const std::size_t rowPositions = insights::RowListPositionCount(realRows,
            implementation->rowWindow,
            omni::insights::IsBlankQuery(SearchBox().Text().c_str()));
        for (std::size_t position = realRows; position < rowPositions; ++position) {
            if (position == implementation->rowPool.size()) {
                implementation->rowPool.push_back(make<implementation::ResultItem>());
                implementation->poolBlank.push_back(1);
            }
            winrt::OmniRepere::ResultItem const& blank = implementation->rowPool[position];
            if (implementation->poolBlank[position] == 0) {
                RenderBlankRow(blank);
                implementation->poolBlank[position] = 1;
            }
            nextRows.push_back(blank);
            nextSlots.push_back(RowSlot{ -1, -1 });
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
            // Mockup 02 draws a hairline between consecutive rows only.  The first row of a batch
            // has nothing above it to divide from, and above a blank there is no row at all.
            const Visibility divider = slot == 0 || slot >= realRows
                ? Visibility::Collapsed
                : Visibility::Visible;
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

        int restored = -1;
        std::uint64_t mutationCount = 0;
        {
            const RestoreFlag updating{ implementation->updatingRows };
            implementation->updatingRows = true;
            implementation->realRowCount = realRows;
            std::swap(implementation->rows, nextRows);
            std::swap(implementation->rowSlots, nextSlots);
            const auto mutatedAt = std::chrono::steady_clock::now();
            // Identity first: a streamed batch that only appended rows keeps the same prefix and
            // costs zero collection events. Anything else moves only the middle the batch changed.
            // ReplaceAll used to own that case with one reset, but a reset is what the virtualizing
            // panel reads as "every container is wrong": it discards the page and re-realizes it
            // after this function has already returned, which is why rows.slots cost 120 ms while
            // the rows.mutate lap inside it read 4 us. The differ bounds the work to the changed
            // middle and raises one targeted RangeChanged per edit, so a reused container stays
            // reused and the scroll offset a reset threw away is not owed back by a re-anchor.
            auto& collection = implementation->rowCollection;
            const std::size_t previousSize = collection.Size();
            const std::size_t nextSize = implementation->rows.size();
            bool unchanged = previousSize == nextSize;
            for (std::uint32_t index = 0; unchanged && index < previousSize; ++index) {
                unchanged = collection.GetAt(index) == implementation->rows[index];
            }
            if (!unchanged) {
                omni::insights::ReconcileRows(previousSize, nextSize,
                    [this](std::size_t const live, std::size_t const wanted)
                    {
                        return implementation->rowCollection.GetAt(static_cast<std::uint32_t>(live))
                            == implementation->rows[wanted];
                    },
                    [this, &mutationCount](std::size_t const index)
                    {
                        implementation->rowCollection.SetAt(static_cast<std::uint32_t>(index),
                            implementation->rows[index]);
                        ++mutationCount;
                    },
                    [this, &mutationCount](std::size_t const index)
                    {
                        implementation->rowCollection.RemoveAt(static_cast<std::uint32_t>(index));
                        ++mutationCount;
                    },
                    [this, &mutationCount](std::size_t const index)
                    {
                        implementation->rowCollection.InsertAt(static_cast<std::uint32_t>(index),
                            implementation->rows[index]);
                        ++mutationCount;
                    });
            }
            omni::diag::LatencyLog::Instance().Phase("rows.mutate",
                std::chrono::steady_clock::now() - mutatedAt, mutationCount);
            implementation->rowNamesDirty = true;
            if (previousObjectId != 0) {
                for (std::size_t index = 0; index < implementation->rows.size(); ++index) {
                    if (implementation->rows[index].ObjectId() == previousObjectId) {
                        restored = static_cast<int>(index);
                        break;
                    }
                }
            }
            if (restored < 0 && implementation->realRowCount != 0) {
                restored = 0;
            }
            ResultList().SelectedIndex(restored);
        }
        laps.Lap("rows.keep", static_cast<std::uint64_t>(restored + 1));
        // RenderResults refreshes both after the entire batch is installed. Expansion and
        // density changes call this directly and owe exactly one refresh of the final row.
        if (refreshSelection) {
            UpdateDetailsPanel();
            UpdatePreview();
        }
        return restored;
    }

    void MainWindow::ResetRendered()
    {
        if (!implementation) {
            return;
        }
        // Every row is about to be released, so the bands must stop before the containers do.
        StopRowMarquee();
        implementation->marqueeDirty = false;
        // Emptying the list is a change of hands like any other: Clear() and the dropped selection
        // raise the same removal and selection events the row pass guards against, and those handlers
        // answer "which file is this row?" out of the row tables.  Clearing the tables first would
        // have them read an empty list against the rows of the answer that is leaving; letting the
        // events through would repaint the inspector twice over a card that is on its way out.  So
        // the metadata goes first, the collection second, and both inside the transaction guard.
        // This function performs no refresh of its own: every caller already repaints the panels it
        // is about to show, and doing it here as well would spend a repaint nobody can see.
        {
            const RestoreFlag updating{ implementation->updatingRows };
            implementation->updatingRows = true;
            implementation->rendered.clear();
            implementation->listedHits.clear();
            implementation->rows.clear();
            implementation->rowSlots.clear();
            implementation->realRowCount = 0;
            // The objects keep whatever their last occupant left on them and the list no longer
            // says which of them were whitespace, so no flag survives a reset.
            implementation->poolBlank.assign(implementation->poolBlank.size(), 0);
            implementation->copyHits.clear();
            implementation->copyGroups.clear();
            // The page window and the answer it indexes go together: leaving a deeper window behind
            // would let the next answer of the same generation open straight into rows it has not
            // painted, and leaving the tray text up would report a total nobody can scroll to.
            implementation->candidateHits.clear();
            implementation->projectedTotal = 0;
            implementation->candidatePage = 1;
            implementation->trayVisible = false;
            implementation->hoverObjectId = 0;
            implementation->pinnedObjectId = 0;
            implementation->fullyExpandedObjectId = 0;
            implementation->hoverCandidateId = 0;
            implementation->pendingChevronId = 0;
            implementation->pendingExpandId = 0;
            AbortDuplicateHover();
            implementation->rowCollection.Clear();
            ResultList().SelectedIndex(-1);
        }
        // The rows that carried these ranges are gone; the query goes with them so a container
        // released into the pool cannot be handed a stale plan when it is placed again.
        implementation->highlightQuery.clear();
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
        // The footer is ink the design table predates, and it is one bounded line.  Charging it to the
        // ceiling instead of to the rows is what lets a full page stay a full page when the total shows
        // up: taking it out of the rows would trade half a row of results for one line of text.
        if (implementation->trayVisible) {
            designHeightDp += ResultTrayHeightDp;
        }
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
                // A page raster spreads the same way a picture does: it is a constant demand, not a
                // measurement of text, so the deferred pass is skipped for it too.
                if (const auto page = DetailsPdfPage();
                    page && page.Visibility() == Visibility::Visible) {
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
        const auto page = DetailsPdfPage();
        const auto scroll = DetailsPreviewScroll();
        const auto list = ResultList();
        if (!panel || !box || !image || !page || !scroll || !list) {
            return;
        }
        implementation->measuringPreviewBody = true;
        // PR-5.2: the frames are mapped in the raster's on-screen coordinates, so the pass that
        // notices a new column size is the pass that has to move them.
        RepaintOcrOverlay();
        int demandDp = 0;
        const bool open = implementation->previewEnabled
            && panel.Visibility() == Visibility::Visible;
        if (open && panel.ActualHeight() > 0.0) {
            int wantedDp = 0;
            if (image.Visibility() == Visibility::Visible
                || page.Visibility() == Visibility::Visible) {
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
                // column width and never with the card height.  The box's own vertical padding, both
                // faces, is what turns a text height into a box height; reading it off the element
                // keeps the demand correct when the padding token changes rather than baking a
                // second copy of the number into this arithmetic.
                const double boxPaddingDp = box.Padding().Top + box.Padding().Bottom;
                if (extent > 0.0) {
                    wantedDp = static_cast<int>(extent + boxPaddingDp + 0.5);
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
        const int pageRows = std::max(1, launcher::VisibleRowsFor(implementation->expandedBrowse));
        const int visibleRows = static_cast<int>(
            std::min<std::size_t>(implementation->realRowCount,
                static_cast<std::size_t>(pageRows)));
        const int resultRowHeightDp = implementation->density == insights::GuiDensity::Compact
            ? CompactResultRowHeightDp
            : ResultRowHeightDp;
        // One page of rows, so called because it is also the page the arrows turn and the window the
        // preview column is measured against.
        const int pageHeightDp = pageRows * resultRowHeightDp;
        // Guide 2.4.3 names the only events allowed to fold the surface back onto the search box -- a
        // cleared query, an explicit close, an explicit exit from search -- and 2.4.4 point 6 forbids
        // folding for a filter that answered empty.  It is settled here rather than below because the
        // shape of the body depends on it: the pill is the one answer that owes no page.
        const bool blankQuery = omni::insights::IsBlankQuery(SearchBox().Text().c_str());
        const bool idleShape = implementation->realRowCount == 0
            && !implementation->noMatchVisible
            && blankQuery;
        // A zero-row batch for a question that has been asked is the answer still arriving, not an
        // answer with nothing in it, and the card must not fold for it -- see
        // insights::LauncherAnswerStillArriving for why that fold was the tab-switch stutter.
        const bool awaitingFirstBatch = omni::insights::LauncherAnswerStillArriving(blankQuery,
            static_cast<int>(std::min<std::size_t>(implementation->realRowCount,
                static_cast<std::size_t>(std::numeric_limits<int>::max()))),
            implementation->noMatchVisible);
        // With the inspector open the card is a fixed shape: the page is the body whether or not the
        // answer fills it, and what is left under a short answer is the whitespace the design chose --
        // the alternative is a card that changes height on every keystroke because the row count did.
        // An answer with nothing in it belongs inside that rule too, and not only for symmetry.  A page
        // that folded away for an empty tab and came back for the next one took the list down with it,
        // and the list pays for coming back up by realising every container it owns: measured on a tab
        // walk at about 20 ms a row, one per frame, near 140 ms of UI thread for seven rows with the
        // collection itself untouched.  The fixed page is what makes a tab switch cost nothing.
        const bool inspectorBody = implementation->previewEnabled && !idleShape;
        // Recomputed rather than read straight off the flag: geometry is called from paths that did
        // not just repaint the tray, and a band charged to a footer that stopped drawing is a band of
        // nothing at the bottom of the card.  While the inspector is open the band belongs to the card
        // even when the footer has nothing to say, because a footer that comes and goes moves the page
        // resting on top of it, and moving the page is the one thing this function exists to avoid.
        const int trayDp = inspectorBody
            ? ResultTrayHeightDp
            : implementation->trayVisible && implementation->realRowCount != 0
                    && !implementation->noMatchVisible
                ? ResultTrayHeightDp
                : 0;
        int listHeightDp = inspectorBody ? pageHeightDp : visibleRows * resultRowHeightDp;
        const int headerHeightDp = ResultHeaderHeightDp;
        // Both call sites set the status row before asking for geometry, so its cost is known here.
        const int statusChromeDp = StatusPanel().Visibility() == Visibility::Visible
            ? StatusChromeDp
            : 0;
        int maxHeightDp = MaxSurfaceHeightDp() - SearchBoxHeightDp - ResultChromeHeightDp
            - headerHeightDp - statusChromeDp - trayDp;
        if (implementation->noMatchVisible && !inspectorBody) {
            maxHeightDp -= NoMatchHeightDp;
        }
        maxHeightDp = std::max(maxHeightDp, resultRowHeightDp);
        // The body a card already owns is the body it keeps until a batch replaces it.  Derived from
        // the committed height rather than from a second stored number, so it cannot drift away from
        // the rectangle on screen, and clamped to one row so the very first question still opens a
        // card instead of a chrome-only strip the next batch has to grow.
        if (!inspectorBody && awaitingFirstBatch) {
            const int chromeDp = SearchBoxHeightDp + ResultChromeHeightDp + headerHeightDp
                + statusChromeDp + trayDp;
            listHeightDp = std::max(listHeightDp,
                omni::insights::LauncherHeldBodyDp(implementation->targetHeightDp, chromeDp,
                    resultRowHeightDp, maxHeightDp));
        }
        listHeightDp = std::min(listHeightDp, maxHeightDp);
        if (!inspectorBody && (idleShape || implementation->noMatchVisible)) {
            listHeightDp = 0;
        }
        ResultList().MaxHeight(static_cast<double>(listHeightDp));
        // Collapsing the list is how an empty answer gets charged twice: the message costs a row, and
        // the element pool leaves with the visibility, so the next answer pays for realisation from
        // scratch.  With the inspector open the list therefore stays realised and an empty answer draws
        // nothing inside the page it already holds.
        ResultList().Visibility(listHeightDp == 0 ? Visibility::Collapsed : Visibility::Visible);
        // The list holds a whole page of positions (see insights::RowListCapacity) while the card
        // only pays for the rows it shows, so the padded tail sits below MaxHeight.  A tail that
        // can be scrolled to is whitespace under a short answer, so the wheel is off exactly while
        // every real row fits the height just committed: in that shape no position past the answer
        // is reachable, and in any other the pad is empty and the scroll is how the rest arrives.
        // Measured against the committed height and not the page, because a card clamped by the
        // work area shows fewer rows than a page and those rows still have to be reachable.  The
        // window is 1000 rows at most (MaxRenderedResults) and a row a few dozen dp, so the
        // product is nowhere near a signed overflow.
        const bool scrollable = static_cast<long long>(implementation->realRowCount)
                * static_cast<long long>(resultRowHeightDp)
            > static_cast<long long>(listHeightDp);
        if (implementation->listScrollable != scrollable) {
            implementation->listScrollable = scrollable;
            ScrollViewer::SetVerticalScrollMode(ResultList(),
                scrollable ? ScrollMode::Enabled : ScrollMode::Disabled);
        }
        // Deriving the header from listHeightDp is what made a no-match answer lose the six tabs along
        // with the list, and with them the preview switch and the Tab key, because all three of those
        // live inside the header.  A confirmed zero keeps the tab row and one message row.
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
        // The inspector demand used to be the taller demand and therefore the card height, which is
        // how a snippet measured against a 340 dp box opened a card taller than the page beside it.
        // Now the page is the body and the column lives inside it -- the preview box scrolls, the card
        // does not -- which is also what stops an answer growing past a page from moving the picture.
        const int bodyHeightDp = listHeightDp;
        const int totalHeightDp = idleShape
            ? LauncherIdleHeightDp
            : SearchBoxHeightDp + ResultChromeHeightDp + statusChromeDp + headerDp + trayDp
                + (implementation->noMatchVisible && !inspectorBody ? NoMatchHeightDp : bodyHeightDp);
        // What the card actually committed to, next to what the list was allowed to keep.  A tab
        // switch that is supposed to be a no-op must produce one pair of these, or none; a switch that
        // produces one pair per row is moving the page under the panel that is trying to realise it.
        if (omni::diag::LatencyLog::Instance().Enabled()) {
            omni::diag::LatencyLog::Instance().Phase("geom.card",
                std::chrono::steady_clock::duration::zero(),
                static_cast<std::uint64_t>(totalHeightDp));
            omni::diag::LatencyLog::Instance().Phase("geom.list",
                std::chrono::steady_clock::duration::zero(),
                static_cast<std::uint64_t>(listHeightDp));
        }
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
            // A notice is anchored to the bottom of the card.  In the pill that point is the
            // search box itself, so the shape that has no footer to float over retires it.
            HideToast();
        }
    }


    void MainWindow::CollapseLauncherSurfacePanels()
    {
        // One authority for the idle shape: the pill carries the search box and nothing else.
        // StatusPanel owns the busy hint and ResultsHost owns the list and the no-match panel, so
        // collapsing those three is the whole surface.
        SetElementVisibility(FilterPanel(), Visibility::Collapsed);
        SetElementVisibility(StatusPanel(), Visibility::Collapsed);
        SetElementVisibility(ResultsHost(), Visibility::Collapsed);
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
        // The column width is what decides whether a name or folder overflows, so a width change
        // owes the selected row a fresh measurement.
        implementation->marqueeDirty = true;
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
        SetElementVisibility(StatusPanel(), visible ? Visibility::Visible : Visibility::Collapsed);
    }

    void MainWindow::SetNoMatchVisible(bool visible)
    {
        if (!implementation) {
            return;
        }
        implementation->noMatchVisible = visible;
        SetElementVisibility(NoMatchPanel(), visible ? Visibility::Visible : Visibility::Collapsed);
    }

    void MainWindow::ShowBusy(bool busy)
    {
        SetElementVisibility(BusyText(), busy ? Visibility::Visible : Visibility::Collapsed);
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
        std::deque<std::uint64_t> previewCancels;
        {
            std::lock_guard lock{ implementation->mutex };
            cancels.swap(implementation->pendingCancels);
            controls.swap(implementation->pendingControls);
            previewCancels.swap(implementation->pendingPreviewCancels);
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
        for (const std::uint64_t requestId : previewCancels) {
            try {
                client.CancelDocumentPreview(requestId);
            }
            catch (...) {
                // v33: the daemon's own deadline still answers the request, so a lost cancel only
                // costs the parser the work it was already doing.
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
        if (!cancels.empty() || !controls.empty() || !previewCancels.empty()) {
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
        if (const std::optional<std::wstring> path = SelectedPath()) {
            OpenPath(*path);
        }
    }

    void MainWindow::OpenPath(std::wstring const& path)
    {
        if (!implementation || path.empty()) {
            return;
        }
        if (IsOfflinePath(path)) {
            // 34: an offline source has to explain itself instead of surfacing a generic
            // ShellExecute failure the user cannot act on.
            ShowStatus(L"该文件所在的源当前离线，请先连接设备后再打开。");
            return;
        }
        // 50 #24: opening a path is delegated to the platform capability layer.
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current().OpenPath(path);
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
        if (const std::optional<std::wstring> path = SelectedPath()) {
            RevealPath(*path);
        }
    }

    void MainWindow::RevealPath(std::wstring const& path)
    {
        if (!implementation || path.empty()) {
            return;
        }
        // 50 #14: Reveal opens the parent folder and selects the item. 50 #24: the launcher
        // asks the capability layer instead of calling into the shell itself.
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current()
            .RevealAndSelect(path);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome,
                L"无法在资源管理器中显示该文件") });
        }
    }

    void MainWindow::OpenTerminalForSelected()
    {
        if (const std::optional<std::wstring> path = SelectedPath()) {
            OpenTerminalPath(*path);
        }
    }

    void MainWindow::OpenTerminalPath(std::wstring const& path)
    {
        if (!implementation || path.empty()) {
            return;
        }
        if (IsOfflinePath(path)) {
            // 35: Open has to say the source is offline instead of failing silently.
            ShowStatus(L"该文件所在的源当前离线，请先连接设备后再打开终端。");
            return;
        }
        // 50 #24: the launcher passes a preference; the platform layer owns the executable,
        // the argument string and the working directory (83).
        const omni::platform::TerminalPreference preference =
            omni::platform::ParseTerminalPreference(implementation->terminal);
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current()
            .OpenTerminalHere(path, preference, implementation->terminal);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome,
                L"无法启动终端") });
        }
    }

    // The anchor a context menu acts on, captured before the popup starts.  Pointer events hand in
    // the click they actually saw; the keyboard path asks for the row centre because it has no
    // pointer.  Both paths resolve the same row tables under the mutex and only then touch XAML,
    // so the answer names one file for the whole menu, whatever the daemon streams while it is open.
    std::optional<omni::insights::MenuAnchor> MainWindow::MenuAnchorForSlot(int slot,
        std::optional<winrt::Windows::Foundation::Point> clickDip)
    {
        if (!implementation || implementation->windowHandle == nullptr || slot < 0) {
            return std::nullopt;
        }
        std::wstring path;
        std::int64_t objectId = 0;
        bool copyRow = false;
        omni::insights::duplicates::DuplicateGroupKind kind =
            omni::insights::duplicates::DuplicateGroupKind::Duplicate;
        {
            std::lock_guard lock{ implementation->mutex };
            if (static_cast<std::size_t>(slot) >= implementation->rowSlots.size()) {
                return std::nullopt;
            }
            const std::optional<SearchResult> hit = SlotHit(slot);
            if (!hit.has_value() || hit->path.empty() || hit->objectId == 0) {
                return std::nullopt;
            }
            const RowSlot& entry = implementation->rowSlots[static_cast<std::size_t>(slot)];
            copyRow = omni::insights::IsCopyRowSlot(entry.listed, entry.copy);
            if (copyRow) {
                // A child row's kind is the group's per-child flag: exact copies share the
                // parent's content, similar children are different files.  The owning parent
                // row is the only link from a child slot back to its CopyGroup.
                const int owner = omni::insights::OwningParentRowForSlot(
                    implementation->rowSlots, implementation->rowSlots.size(), slot);
                if (owner >= 0) {
                    const RowSlot& ownerEntry =
                        implementation->rowSlots[static_cast<std::size_t>(owner)];
                    if (ownerEntry.listed >= 0
                        && static_cast<std::size_t>(ownerEntry.listed)
                            < implementation->listedHits.size()) {
                        const SearchResult& ownerHit =
                            implementation->listedHits[static_cast<std::size_t>(ownerEntry.listed)];
                        const auto group = implementation->copyGroups.find(
                            static_cast<std::int64_t>(ownerHit.objectId));
                        if (group != implementation->copyGroups.end()
                            && entry.copy >= 0
                            && static_cast<std::size_t>(entry.copy) < group->second.childSimilar.size()
                            && group->second.childSimilar[static_cast<std::size_t>(entry.copy)]) {
                            kind = omni::insights::duplicates::DuplicateGroupKind::Similar;
                        }
                    }
                }
            }
            else if (entry.listed >= 0
                && static_cast<std::size_t>(entry.listed) < implementation->listedHits.size()) {
                // A merged group (identical plus similar) counts as the duplicate kind: it holds
                // at least one exact copy, and the exact wording is the more specific promise.
                const SearchResult& parentHit =
                    implementation->listedHits[static_cast<std::size_t>(entry.listed)];
                if (parentHit.duplicates == 0 && parentHit.similar != 0) {
                    kind = omni::insights::duplicates::DuplicateGroupKind::Similar;
                }
            }
            path = hit->path;
            objectId = static_cast<std::int64_t>(hit->objectId);
        }
        // The tables and the list are published together, but a stale slot must never reach
        // ContainerFromIndex; the collection raises for an index past its end.
        if (static_cast<std::size_t>(slot) >= static_cast<std::size_t>(ResultList().Items().Size())) {
            return std::nullopt;
        }
        double anchorXDip = 0.0;
        double anchorYDip = 0.0;
        if (clickDip.has_value()) {
            anchorXDip = static_cast<double>(clickDip->X);
            anchorYDip = static_cast<double>(clickDip->Y);
        }
        else {
            bool haveCentre = false;
            if (const auto element = ResultList().ContainerFromIndex(static_cast<std::uint32_t>(slot))
                    .try_as<FrameworkElement>()) {
                if (const auto transform = element.TransformToVisual(RootGrid())) {
                    const Windows::Foundation::Point centre = transform.TransformPoint(
                        Windows::Foundation::Point{
                            static_cast<float>(element.ActualWidth() / 2.0),
                            static_cast<float>(element.ActualHeight() / 2.0) });
                    anchorXDip = static_cast<double>(centre.X);
                    anchorYDip = static_cast<double>(centre.Y);
                    haveCentre = std::isfinite(anchorXDip) && std::isfinite(anchorYDip);
                }
            }
            if (!haveCentre) {
                // ContainerFromIndex answers null for virtualized rows on this build.  The rows
                // are one fixed height, so the list own extent recovers it from the list itself.
                double rowHeightDip = 0.0;
                double scrollOffsetDip = 0.0;
                if (const auto viewer = FindListScrollViewer(ResultList(), 0)) {
                    const std::uint32_t count = ResultList().Items().Size();
                    if (count != 0 && viewer.ExtentHeight() > 1.0) {
                        rowHeightDip = viewer.ExtentHeight() / static_cast<double>(count);
                    }
                    scrollOffsetDip = viewer.VerticalOffset();
                }
                if (rowHeightDip <= 0.0) {
                    rowHeightDip = implementation->density == insights::GuiDensity::Compact
                        ? static_cast<double>(CompactResultRowHeightDp)
                        : static_cast<double>(ResultRowHeightDp);
                }
                // The slot arithmetic is relative to the list own viewport, so both axes need the
                // list origin inside RootGrid: the popup lands on the row, not on the window corner.
                double listLeftDip = 0.0;
                double listTopDip = 0.0;
                if (const auto transform = ResultList().TransformToVisual(RootGrid())) {
                    const Windows::Foundation::Point listOrigin = transform.TransformPoint(
                        Windows::Foundation::Point{ 0.0f, 0.0f });
                    listLeftDip = static_cast<double>(listOrigin.X);
                    listTopDip = static_cast<double>(listOrigin.Y);
                }
                const double listWidthDip = static_cast<double>(ResultList().ActualWidth());
                anchorXDip = listLeftDip + listWidthDip / 2.0;
                anchorYDip = listTopDip + static_cast<double>(slot) * rowHeightDip - scrollOffsetDip
                    + rowHeightDip / 2.0;
            }
        }
        long long anchorXPx = 0;
        long long anchorYPx = 0;
        const unsigned dpi = GetDpiForWindow(implementation->windowHandle);
        if (!omni::insights::ScaleDipToPixels(anchorXDip, dpi, anchorXPx)
            || !omni::insights::ScaleDipToPixels(anchorYDip, dpi, anchorYPx)) {
            return std::nullopt;
        }
        POINT origin{};
        if (!ClientToScreen(implementation->windowHandle, &origin)) {
            return std::nullopt;
        }
        omni::insights::MenuAnchor anchor;
        anchor.valid = true;
        anchor.copyRow = copyRow;
        anchor.path = std::move(path);
        anchor.objectId = objectId;
        anchor.slot = slot;
        anchor.kind = kind;
        anchor.anchorXPx = anchorXPx + origin.x;
        anchor.anchorYPx = anchorYPx + origin.y;
        if (!omni::insights::ValidateMenuAnchor(anchor)) {
            return std::nullopt;
        }
        return anchor;
    }

    std::optional<omni::insights::MenuAnchor> MainWindow::MenuAnchorForActiveRow()
    {
        if (!implementation) {
            return std::nullopt;
        }
        const int slot = ResultList().SelectedIndex();
        if (slot < 0 || SelectedItem() == nullptr) {
            return std::nullopt;
        }
        return MenuAnchorForSlot(slot, std::nullopt);
    }

    // Right-clicking one location of an open group is an operation on that location, so the group
    // stays open: a hover expansion becomes a pin before the pointer leaves for the popup, and the
    // Active Result is put back on the physical row that was clicked.  SyncRowSlots restores the
    // selection by objectId, which every copy shares with its parent, so leaving it to that pass
    // would silently retarget the menu at the parent location.
    bool MainWindow::PinCopyRowForMenu(omni::insights::MenuAnchor const& anchor)
    {
        if (!implementation) {
            return false;
        }
        if (!omni::insights::ShouldPinForContextMenu(anchor)) {
            return true;
        }
        const winrt::OmniRepere::ResultItem parent = FindRenderedItem(anchor.objectId);
        if (parent == nullptr || parent.GroupVisibility() == Visibility::Collapsed) {
            return false;
        }
        if (parent.ObjectId() == implementation->pinnedObjectId) {
            // Already pinned: no row moved, so the click anchor still names this physical row.
            return true;
        }
        SetRowExpanded(parent, true, true);
        const std::wstring wanted = NormalizePathKey(TrimTrailingSeparators(anchor.path));
        int found = -1;
        {
            std::lock_guard lock{ implementation->mutex };
            int normalizedMatch = -1;
            for (std::size_t index = 0; index < implementation->rowSlots.size(); ++index) {
                const std::optional<SearchResult> hit = SlotHit(static_cast<int>(index));
                if (!hit.has_value()) {
                    continue;
                }
                if (hit->path == anchor.path) {
                    found = static_cast<int>(index);
                    break;
                }
                if (normalizedMatch < 0
                    && NormalizePathKey(TrimTrailingSeparators(hit->path)) == wanted) {
                    normalizedMatch = static_cast<int>(index);
                }
            }
            if (found < 0) {
                found = normalizedMatch;
            }
        }
        if (found < 0) {
            return false;
        }
        ResultList().SelectedIndex(found);
        return true;
    }

    void MainWindow::ShowContextMenuForActiveRow()
    {
        std::optional<omni::insights::MenuAnchor> anchor = MenuAnchorForActiveRow();
        if (!anchor.has_value() || !PinCopyRowForMenu(*anchor)) {
            return;
        }
        // Pinning can collapse another group, so the Active Result may have moved.  Its centre is
        // the honest anchor for a keyboard invocation, where there is no pointer to honour.
        if (omni::insights::ShouldPinForContextMenu(*anchor)) {
            anchor = MenuAnchorForActiveRow();
            if (!anchor.has_value()) {
                return;
            }
        }
        ShowSelectedContextMenu(*anchor);
    }

    // KI-2026-11-14-02/03: what the duplicate menu has to know before it opens.  The popup is a
    // modal pump, so the group is captured once here and every verb later acts on this snapshot --
    // never on "whatever the list says now".  The capture is memory-only: no daemon call, no
    // filesystem query, so a right-click costs one walk over the visible hits and nothing that a
    // network volume could stall.
    std::optional<MainWindow::DuplicateMenuState> MainWindow::CaptureDuplicateMenuState(
        omni::insights::MenuAnchor const& anchor)
    {
        if (!implementation) {
            return std::nullopt;
        }
        // A copy row shares its parent's object id, so the id names the parent hit for both kinds
        // of row; the path is what separates the physical locations inside the group.
        std::uint16_t duplicates = 0;
        std::uint16_t similar = 0;
        std::wstring parentPath;
        std::optional<insights::duplicates::GroupToken> token;
        std::vector<GroupSample> samples;
        std::uint64_t generation = 0;
        bool found = false;
        {
            std::lock_guard lock{ implementation->mutex };
            generation = implementation->candidateGeneration;
            const std::uint64_t objectId = static_cast<std::uint64_t>(anchor.objectId);
            for (SearchResult const& listed : implementation->listedHits) {
                if (listed.objectId != objectId) {
                    continue;
                }
                duplicates = listed.duplicates;
                similar = listed.similar;
                parentPath = listed.path;
                token = listed.groupToken;
                samples = listed.duplicateSamples;
                found = true;
                break;
            }
        }
        // A row without a wire count names no group, and a row without its own path cannot be one
        // location of anything.  Both are "no menu", never a guess at a neighbouring row.
        if (!found || parentPath.empty() || (duplicates == 0 && similar == 0)) {
            return std::nullopt;
        }

        DuplicateMenuState state;
        state.generation = generation;
        state.objectId = anchor.objectId;
        state.hasToken = token.has_value();
        if (token) {
            state.token = *token;
        }
        insights::duplicates::DuplicateActionInput& input = state.input;
        // The wire count is the number of *additional* copies, so the group has one more location:
        // the row itself.  At the engine's storage ceiling the count is a floor, and the batch
        // verbs must not claim to have enumerated a group the engine stopped recording.
        input.kind = anchor.kind;
        // The duplicate census is merged first against the duplicate-only total; the similar
        // members are appended afterwards and the final total is recomputed below.  Merging a
        // partial snapshot against the combined total would make MergeCachedCensus reject a
        // complete duplicate answer merely because the similarity rows were not in yet.
        input.declaredTotal = static_cast<std::size_t>(duplicates) + 1u;
        input.groupSaturated =
            duplicates >= insights::duplicates::kSaturatedAdditionalLocations;
        input.currentPath = anchor.path;
        input.currentKey = NormalizePathKey(TrimTrailingSeparators(anchor.path));

        // The caller may hand the parent path and the expanded child paths in any order; identity
        // is the same normalized key the expansion uses, so one physical file can never become two
        // targets because its casing or a trailing separator differs.
        auto addLocation = [&input](std::wstring const& path)
        {
            if (path.empty()
                || input.locations.size() >= insights::duplicates::kMaxDuplicateActionInputs) {
                return;
            }
            insights::duplicates::DuplicateLocation location;
            location.path = path;
            location.key = NormalizePathKey(TrimTrailingSeparators(location.path));
            for (insights::duplicates::DuplicateLocation const& kept : input.locations) {
                if (insights::duplicates::DuplicateLocationKey(kept) == location.key) {
                    return;
                }
            }
            input.locations.push_back(std::move(location));
        };

        addLocation(parentPath);
        addLocation(anchor.path);
        // KI-2026-11-14-04 answered this token for this generation, so the cached list is a
        // census of the group the engine stores and both batch verbs may name it.  Without an
        // answer the list is only the handful of samples the search reply carried.
        bool duplicateComplete = false;
        if (duplicates != 0) {
            duplicateComplete = MergeExpansionCensus(state);
            if (!duplicateComplete) {
                for (GroupSample const& sample : samples) {
                    addLocation(sample.path);
                }
            }
        }
        // A similar group has no engine token; its census is the bounded neighbour answer the
        // window asked `similar_to` for and cached for this generation.  Absent that answer the
        // list is only what the search reply said the count was, and both batch verbs must refuse.
        bool similarComplete = similar == 0;
        if (similar != 0) {
            if (std::vector<insights::duplicates::CopySample> const* cached =
                    implementation->similarCache.Find(static_cast<std::uint64_t>(anchor.objectId),
                        generation)) {
                for (insights::duplicates::CopySample const& member : *cached) {
                    addLocation(member.path);
                }
                similarComplete = true;
            }
        }
        input.declaredTotal = static_cast<std::size_t>(duplicates)
            + static_cast<std::size_t>(similar) + 1u;
        // Both halves of a merged group have to be enumerated before the snapshot is a census.
        input.expansionComplete = duplicateComplete && similarComplete;
        input.groupSaturated =
            duplicates >= insights::duplicates::kSaturatedAdditionalLocations
            || similar >= insights::duplicates::kSaturatedAdditionalLocations;
        return state;
    }

    // UI-thread-only: the cache is written only from PostToUi, so this merge needs no lock.  The
    // answer is a census for exactly this token and generation; merging it twice is the same as
    // merging it once, which lets the click path retry safely when a reply races the menu.
    bool MainWindow::MergeExpansionCensus(DuplicateMenuState& state)
    {
        if (!implementation || !state.hasToken) {
            return false;
        }
        std::vector<insights::duplicates::CopySample> const* cached =
            implementation->expansionCache.Find(state.token, state.generation);
        if (cached == nullptr) {
            return false;
        }
        // The cached vector is written only after a non-empty answer for exactly this token and
        // generation, but "non-empty" is still not "complete": the equality and identity checks in
        // MergeCachedCensus are what decide whether this snapshot may claim the whole group.  A
        // failed merge leaves the snapshot untouched, so a later retry cannot inherit half a census.
        insights::duplicates::DuplicateActionInput merged;
        if (!insights::duplicates::MergeCachedCensus(state.input, *cached, merged)) {
            return false;
        }
        state.input = std::move(merged);
        return true;
    }

    // KI-2026-11-14-02 pending edge: the one place that drops a remembered verb.  The deadline is
    // stopped before the slot is cleared, so a tick that is already queued finds nothing to
    // cancel; the verb is returned so a caller that already holds the census can continue with it.
    std::optional<MainWindow::PendingBatchDuplicate> MainWindow::TakePendingBatchDuplicate()
    {
        if (!implementation || !implementation->pendingBatchDuplicate) {
            return std::nullopt;
        }
        if (implementation->batchExpansionDeadlineTimer) {
            implementation->batchExpansionDeadlineTimer.Stop();
        }
        std::optional<PendingBatchDuplicate> pending =
            std::move(implementation->pendingBatchDuplicate);
        implementation->pendingBatchDuplicate.reset();
        return pending;
    }

    // KI-2026-11-14-02 pending edge: every refusal and the deadline share this exit, so the pin and
    // the status sentence cannot drift apart from the slot.  Nothing here runs a delete.
    void MainWindow::CancelPendingBatchDuplicate(winrt::hstring const& status, bool rollbackPin)
    {
        std::optional<PendingBatchDuplicate> pending = TakePendingBatchDuplicate();
        if (!pending) {
            return;
        }
        // SetRowExpanded rebuilds rowSlots, so the row is refetched and the ownership is re-read:
        // a pin the person released while the census was on the wire is never re-closed.
        if (rollbackPin
            && insights::duplicates::ShouldRollbackPendingPin(pending->pinnedByPending,
                pending->state.objectId, implementation->pinnedObjectId)) {
            const winrt::OmniRepere::ResultItem parent =
                FindRenderedItem(pending->state.objectId);
            if (parent != nullptr) {
                SetRowExpanded(parent, false, true);
            }
        }
        if (!status.empty()) {
            // A cancellation the person must read cannot be written to a surface a focus loss has
            // already hidden: the click would look like it did nothing.  Only a user-facing notice
            // re-presents the window; the silent cancels (new generation, replaced click) pass an
            // empty status and leave visibility exactly as the person left it.
            if (implementation->windowHandle != nullptr
                && !IsWindowVisible(implementation->windowHandle)) {
                ShowWindow(implementation->windowHandle, SW_SHOW);
                SetForegroundWindow(implementation->windowHandle);
            }
            ShowStatus(status);
        }
    }

    // A fire that arrives a hair early is not a timeout: it re-arms for the remainder.  Only a fire
    // at or past the stored deadline cancels, and cancellation never runs a delete.
    void MainWindow::ExpirePendingBatchDuplicate()
    {
        if (!implementation || !implementation->pendingBatchDuplicate) {
            return;
        }
        const insights::duplicates::PendingBatchDeadline deadline =
            implementation->pendingBatchDuplicate->deadline;
        const auto now = std::chrono::steady_clock::now();
        if (!insights::duplicates::PendingBatchExpired(now, deadline)) {
            if (implementation->batchExpansionDeadlineTimer) {
                implementation->batchExpansionDeadlineTimer.Interval(
                    insights::duplicates::PendingBatchRemaining(now, deadline));
                implementation->batchExpansionDeadlineTimer.Start();
            }
            return;
        }
        CancelPendingBatchDuplicate(L"展开重复组超时，删除操作已取消；请重试", true);
    }

    // KI-2026-11-14-02/03: one menu verb, from the captured group to a confirmed Recycle call.
    // The plan is the only authority on what may be deleted; this function never builds a target
    // list of its own.
    void MainWindow::ExecuteDuplicateAction(insights::duplicates::DuplicateAction action,
        DuplicateMenuState const& state)
    {
        if (!implementation) {
            return;
        }
        insights::duplicates::DuplicateActionInput input = state.input;
        input.action = action;
        const insights::duplicates::DuplicateActionPlan plan =
            insights::duplicates::PlanDuplicateAction(input);
        // KI-2026-11-18-08: one line for "the verb reached the planner", packed so a log reader can
        // tell a refusal that still owes a census from one that can never run.  No path or name is
        // recorded: Section 32 keeps personal text out of diagnostics.
        omni::diag::LatencyLog::Instance().Phase("dupself.enter",
            std::chrono::microseconds{ 0 },
            static_cast<std::uint64_t>(input.action)
            | (plan.allowed ? (1ull << 2) : 0ull)
            | (plan.needsCensus ? (1ull << 3) : 0ull)
            | (state.hasToken ? (1ull << 4) : 0ull)
            | (input.expansionComplete ? (1ull << 5) : 0ull)
            | (static_cast<std::uint64_t>(input.locations.size()) << 8)
            | (static_cast<std::uint64_t>(plan.targets.size()) << 20)
            | (static_cast<std::uint64_t>(input.declaredTotal) << 32));
        if (implementation->duplicateSelfTestDryRun) {
            // Diagnostics only.  The detail packs the decision so one line answers "did the verb
            // reach the planner" and "was the census still missing": bit0 allowed, bit1 needsCensus,
            // bit40 hasToken, bits 8..39 the number of named targets.
            auto& log = omni::diag::LatencyLog::Instance();
            log.Phase("dupself.plan", std::chrono::microseconds{ 0 },
                (plan.allowed ? 1ull : 0ull) | (plan.needsCensus ? 2ull : 0ull)
                | (static_cast<std::uint64_t>(plan.targets.size()) << 8)
                | (state.hasToken ? (1ull << 40) : 0ull));
            log.Phase("dupself.declared", std::chrono::microseconds{ 0 },
                static_cast<std::uint64_t>(state.input.declaredTotal));
        }
        if (!plan.allowed) {
            // The refusal text's length is enough to tell which rule fired without logging it.
            omni::diag::LatencyLog::Instance().Phase("dupself.refused",
                std::chrono::microseconds{ 0 },
                static_cast<std::uint64_t>(plan.refusal.size()));
            // A batch verb refused solely because the census is still on the wire is recoverable:
            // remember the exact verb and snapshot, ask the engine, and run it when the answer
            // lands.  Every other refusal (foreign group, saturated group, corrupt input) stays a
            // refusal.  The Recycle still goes through PlanFileOperation, so the person sees a
            // confirmation naming every location before anything leaves the disk.
            if (plan.needsCensus && state.hasToken) {
                // A reply may have landed between menu capture and this click.  Merging first
                // turns that race into the ordinary confirmation instead of a pending click that
                // would wait forever for an answer already in the cache.
                DuplicateMenuState completed = state;
                if (MergeExpansionCensus(completed)) {
                    ExecuteDuplicateAction(action, completed);
                    return;
                }
                // A reply for this token is already cached and still cannot complete the snapshot.
                // Asking the engine again would decode the same rows, so the verb is refused now
                // and the unusable entry is dropped: otherwise RequestGroupExpansion short-circuits
                // on it and the click would sit out the whole census deadline before saying so.
                if (implementation->expansionCache.Find(state.token, state.generation) != nullptr) {
                    implementation->expansionCache.Erase(state.token, state.generation);
                    ShowStatus(L"重复组信息与搜索结果不一致，删除操作已取消；请重新搜索后再试");
                    return;
                }
                // A second click replaces the first wait.  Anything the first verb pinned is
                // inherited rather than released here, so the group does not blink closed between
                // two clicks on the same parent and no orphan pin survives the replacement.
                bool inheritedPin = false;
                if (implementation->pendingBatchDuplicate) {
                    const std::int64_t previousId =
                        implementation->pendingBatchDuplicate->state.objectId;
                    inheritedPin = implementation->pendingBatchDuplicate->pinnedByPending
                        && previousId == state.objectId;
                    CancelPendingBatchDuplicate(winrt::hstring{}, false);
                }
                PendingBatchDuplicate pending{};
                pending.state = state;
                pending.action = action;
                pending.deadline = insights::duplicates::ArmPendingBatchDeadline(
                    std::chrono::steady_clock::now());
                pending.pinnedByPending = inheritedPin;
                implementation->pendingBatchDuplicate = std::move(pending);
                // The census arrives on the UI thread as new rows beneath the parent, and
                // ApplyExpansionState materialises a group only for the pinned or hovered hit.
                // Pin the parent open for this verb so the answer lands in place: a collapsed
                // parent would take the rows back to the main list and the confirmation that
                // follows would have no location to name.  The row is refetched because
                // SetRowExpanded rebuilds rowSlots.
                bool pinnedHere = false;
                if (!inheritedPin && state.objectId != 0
                    && implementation->pinnedObjectId != state.objectId) {
                    const winrt::OmniRepere::ResultItem parent = FindRenderedItem(state.objectId);
                    if (parent != nullptr
                        && parent.GroupVisibility() != Visibility::Collapsed) {
                        SetRowExpanded(parent, true, true);
                        pinnedHere = true;
                    }
                }
                implementation->pendingBatchDuplicate->pinnedByPending =
                    inheritedPin || pinnedHere;
                if (!RequestGroupExpansion(state.token, state.generation)) {
                    // The click never runs, so it must not leave the group pinned either; the
                    // shared exit releases only a pin this verb owns.
                    CancelPendingBatchDuplicate(
                        L"搜索结果已更新，删除操作已取消；请重新选择", true);
                    return;
                }
                if (implementation->batchExpansionDeadlineTimer) {
                    implementation->batchExpansionDeadlineTimer.Interval(
                        insights::duplicates::PendingBatchRemaining(
                            std::chrono::steady_clock::now(),
                            implementation->pendingBatchDuplicate->deadline));
                    implementation->batchExpansionDeadlineTimer.Start();
                }
                ShowStatus(L"正在展开重复组，随后会请求确认");
                return;
            }
            if (input.kind == insights::duplicates::DuplicateGroupKind::Similar) {
                // A similarity group has no engine token, so its census is the bounded neighbour
                // answer the window asked `similar_to` for.  A cached answer that still cannot
                // complete the snapshot must not be re-requested: the same rows would decode again
                // and the click would sit out the whole deadline.  Drop it and say why instead.
                const std::uint64_t objectId = static_cast<std::uint64_t>(state.objectId);
                if (implementation->similarCache.Find(objectId, state.generation) != nullptr) {
                    implementation->similarCache.Erase(objectId);
                    ShowStatus(L"相似组信息与搜索结果不一致，删除操作已取消；请重新搜索后再试");
                    return;
                }
                // Remember the verb exactly as the duplicate path does, pin the group open so the
                // rows land in place, and run it when the enumeration arrives.
                bool inheritedPin = false;
                if (implementation->pendingBatchDuplicate) {
                    const std::int64_t previousId =
                        implementation->pendingBatchDuplicate->state.objectId;
                    inheritedPin = implementation->pendingBatchDuplicate->pinnedByPending
                        && previousId == state.objectId;
                    CancelPendingBatchDuplicate(winrt::hstring{}, false);
                }
                PendingBatchDuplicate pending{};
                pending.state = state;
                pending.action = action;
                pending.deadline = insights::duplicates::ArmPendingBatchDeadline(
                    std::chrono::steady_clock::now());
                pending.pinnedByPending = inheritedPin;
                implementation->pendingBatchDuplicate = std::move(pending);
                bool pinnedHere = false;
                if (!inheritedPin && state.objectId != 0
                    && implementation->pinnedObjectId != state.objectId) {
                    const winrt::OmniRepere::ResultItem parent = FindRenderedItem(state.objectId);
                    if (parent != nullptr
                        && parent.GroupVisibility() != Visibility::Collapsed) {
                        SetRowExpanded(parent, true, true);
                        pinnedHere = true;
                    }
                }
                implementation->pendingBatchDuplicate->pinnedByPending =
                    inheritedPin || pinnedHere;
                if (!RequestSimilarExpansion(state.objectId, state.generation)) {
                    CancelPendingBatchDuplicate(
                        L"搜索结果已更新，删除操作已取消；请重新选择", true);
                    return;
                }
                if (implementation->batchExpansionDeadlineTimer) {
                    implementation->batchExpansionDeadlineTimer.Interval(
                        insights::duplicates::PendingBatchRemaining(
                            std::chrono::steady_clock::now(),
                            implementation->pendingBatchDuplicate->deadline));
                    implementation->batchExpansionDeadlineTimer.Start();
                }
                ShowStatus(L"正在展开相似组，随后会请求确认");
                return;
            }
            ShowStatus(hstring{ plan.refusal });
            return;
        }

        if (implementation->duplicateSelfTestDryRun
            && !implementation->duplicateSelfTestStopAtConfirm) {
            // The walk stops where the confirmation dialog would begin.  Every path the dialog
            // would name has already been produced by the same planner, and nothing is queued, so
            // a dry run against a real library cannot recycle a file.
            omni::diag::LatencyLog::Instance().Phase("dupself.dryrun", std::chrono::microseconds{ 0 },
                static_cast<std::uint64_t>(plan.targets.size()));
            return;
        }
        insights::FileOperationRequest request;
        request.operation = insights::FileOperation::Recycle;
        request.targets.reserve(plan.targets.size());
        bool sourceOffline = false;
        for (insights::duplicates::DuplicateLocation const& target : plan.targets) {
            insights::FileOperationTarget entry;
            entry.name = PathLeafName(target.path);
            entry.path = target.path;
            entry.directory = false;
            request.targets.push_back(std::move(entry));
            // One offline source makes the whole batch refuse: a Recycle that half-succeeds is
            // worse than a sentence saying the device is gone.
            if (!sourceOffline && IsOfflinePath(target.path)) {
                sourceOffline = true;
            }
        }
        request.sourceOffline = sourceOffline;

        const insights::FileOperationPlan filePlan = insights::PlanFileOperation(request);
        if (!insights::PlanIsExecutable(filePlan)) {
            ShowStatus(hstring{ filePlan.refusal });
            return;
        }
        if (filePlan.needsConfirmation) {
            // Doc 66 asks the confirmation to name every physical object, and the planner already
            // bounded the list.  The body is bounded too so a corrupt frame cannot make the dialog
            // allocate without limit.
            constexpr std::size_t kMaxConfirmationChars = 4000;
            std::wstring text = filePlan.primaryLabel;
            text += L"\n\n";
            for (std::wstring const& line : filePlan.lines) {
                if (text.size() + line.size() + 2u > kMaxConfirmationChars) {
                    break;
                }
                text += line;
                text += L'\n';
            }
            if (text.size() > kMaxConfirmationChars) {
                text.resize(kMaxConfirmationChars);
                // A path may end in an emoji or another astral character.  Cutting between the
                // two UTF-16 units would leave an unpaired surrogate, which the dialog renders as
                // a replacement glyph and which is not a truthful description of any file.
                if (!text.empty() && text.back() >= 0xD800 && text.back() <= 0xDBFF) {
                    text.pop_back();
                }
            }
            // KI-2026-11-17-02: the dialog is hosted by this window's XamlRoot, so a hidden host
            // would leave it nowhere to appear.  Re-present the host first and keep the in-flight
            // flag set for as long as the dialog is up, so the focus loss the dialog causes cannot
            // hide the host that owns it.
            if (!IsWindowVisible(implementation->windowHandle)) {
                ShowWindow(implementation->windowHandle, SW_SHOW);
            }
            SetForegroundWindow(implementation->windowHandle);
            std::vector<std::wstring> targets;
            targets.reserve(plan.targets.size());
            for (insights::duplicates::DuplicateLocation const& target : plan.targets) {
                targets.push_back(target.path);
            }
            ShowDuplicateConfirmDialog(std::move(targets), filePlan.title, std::move(text),
                state.generation, state.objectId);
            return;
        }

        std::vector<std::wstring> targets;
        targets.reserve(plan.targets.size());
        for (insights::duplicates::DuplicateLocation const& target : plan.targets) {
            targets.push_back(target.path);
        }
        QueueDuplicateTargets(std::move(targets), state.generation, state.objectId);
    }

    void MainWindow::QueueDuplicateTargets(std::vector<std::wstring> targets,
        std::uint64_t generation, std::int64_t keepExpandedObjectId)
    {
        if (implementation && implementation->duplicateSelfTestStopAtConfirm) {
            // The confirm walk proves the dialog and its decision wiring, never the Recycle: it
            // reports the count it would have queued and leaves the library untouched.
            omni::diag::LatencyLog::Instance().Phase("dupself.confirm.queue",
                std::chrono::microseconds{ 0 },
                static_cast<std::uint64_t>(targets.size()));
            return;
        }
        const bool queued = QueueDuplicateDelete(std::move(targets), generation,
            keepExpandedObjectId);
        omni::diag::LatencyLog::Instance().Phase("dupself.queue",
            std::chrono::microseconds{ 0 }, queued ? 1ull : 0ull);
        if (!queued) {
            ShowToast(L"删除任务繁忙，请稍后重试", true);
        }
    }

    // KI-2026-11-21-01: the destructive confirmation is the platform's ContentDialog rather than a
    // MessageBox, so the answer arrives through an async operation instead of a nested modal loop.
    // The body is already bounded by PlanFileOperation (twelve lines, 260 chars each); the scroll
    // surface bounds the layout, not the data, and the primary button is never the default key.
    void MainWindow::ShowDuplicateConfirmDialog(std::vector<std::wstring> targets,
        std::wstring title, std::wstring text, std::uint64_t generation,
        std::int64_t keepExpandedObjectId)
    {
        if (!implementation || targets.empty()) {
            return;
        }
        // One confirmation at a time: a second ShowAsync while another dialog is up throws, and
        // either way the person would be answering a dialog they cannot see.
        if (implementation->duplicateConfirmInFlight) {
            ShowToast(L"已有删除确认在进行，请先处理该对话框", true);
            return;
        }
        const auto root = RootGrid();
        if (!root) {
            ShowToast(L"无法显示删除确认，请稍后重试", true);
            return;
        }
        const auto xamlRoot = root.XamlRoot();
        if (!xamlRoot) {
            ShowToast(L"无法显示删除确认，请稍后重试", true);
            return;
        }
        ContentDialog dialog;
        dialog.XamlRoot(xamlRoot);
        dialog.Title(box_value(hstring{ title }));
        TextBlock body;
        body.Text(hstring{ text });
        body.TextWrapping(TextWrapping::Wrap);
        ScrollViewer scroller;
        scroller.Content(body);
        scroller.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroller.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        scroller.MaxHeight(260);
        dialog.Content(scroller);
        dialog.PrimaryButtonText(L"移入回收站");
        dialog.CloseButtonText(L"取消");
        // A destructive verb is never the default key: Enter closes, it does not delete.
        dialog.DefaultButton(ContentDialogButton::Close);
        implementation->duplicateConfirmDialog = dialog;
        implementation->duplicateConfirmInFlight = true;
        try {
            const auto operation = dialog.ShowAsync();
            // The completion can arrive off the UI thread, and the flag, the dialog reference and
            // the status bar all belong to the UI thread.  The decision is posted so every XAML
            // touch stays on the dispatcher; a launcher that died in between drops both.
            operation.Completed([weak = get_weak(), targets, generation, keepExpandedObjectId](
                auto const& sender,
                winrt::Windows::Foundation::AsyncStatus status)
            {
                ContentDialogResult result = ContentDialogResult::None;
                if (status == winrt::Windows::Foundation::AsyncStatus::Completed) {
                    result = sender.GetResults();
                }
                if (const auto self = weak.get()) {
                    self->PostToUi([weak, targets, generation, keepExpandedObjectId,
                        confirmed = result == ContentDialogResult::Primary]
                    {
                        if (const auto inner = weak.get()) {
                            // The window can outlive its implementation: teardown resets the
                            // unique_ptr while the dispatcher is still draining posted work.
                            if (!inner->implementation) {
                                return;
                            }
                            inner->implementation->duplicateConfirmInFlight = false;
                            inner->implementation->duplicateConfirmDialog = nullptr;
                            if (inner->implementation->duplicateSelfTestStopAtConfirm) {
                                omni::diag::LatencyLog::Instance().Phase("dupself.confirm.result",
                                    std::chrono::microseconds{ 0 }, confirmed ? 1ull : 0ull);
                            }
                            if (confirmed) {
                                inner->QueueDuplicateTargets(targets, generation,
                                    keepExpandedObjectId);
                            }
                        }
                    });
                }
            });
            if (implementation->duplicateSelfTestStopAtConfirm) {
                // Nobody is holding a mouse in a diagnostic run, so the walk closes its own dialog
                // through the same Hide a cancel performs: the completion, the flag reset and the
                // post back to the UI thread all run for real.
                omni::diag::LatencyLog::Instance().Phase("dupself.confirm.shown",
                    std::chrono::microseconds{ 0 },
                    static_cast<std::uint64_t>(targets.size()));
                implementation->duplicateConfirmSelfTestTimer = CreateTimer(1500, false, [this]
                {
                    if (!implementation || !implementation->duplicateConfirmDialog) {
                        return;
                    }
                    implementation->duplicateConfirmDialog.Hide();
                    omni::diag::LatencyLog::Instance().Phase("dupself.confirm.close",
                        std::chrono::microseconds{ 0 }, 0);
                });
                if (implementation->duplicateConfirmSelfTestTimer != nullptr) {
                    implementation->duplicateConfirmSelfTestTimer.Start();
                }
            }
        } catch (...) {
            implementation->duplicateConfirmInFlight = false;
            implementation->duplicateConfirmDialog = nullptr;
            omni::diag::RecordBoundaryThrow("duplicate.confirm.show", std::current_exception());
            ShowToast(L"无法显示删除确认，请稍后重试", true);
        }
    }

    bool MainWindow::QueueDuplicateDelete(std::vector<std::wstring> targets,
        std::uint64_t generation, std::int64_t keepExpandedObjectId)
    {
        if (!implementation || targets.empty()) {
            return false;
        }
        {
            std::lock_guard lock{ implementation->mutex };
            if (implementation->exitRequested) {
                return false;
            }
            // A destructive request is never dropped to make room for another: a full hand-off
            // refuses the click and the user decides again.
            constexpr std::size_t kMaxPendingDuplicateDeletes = 4;
            if (implementation->duplicateDeleteRequests.size()
                >= kMaxPendingDuplicateDeletes) {
                return false;
            }
            Implementation::DuplicateDeleteJob job;
            job.targets = std::move(targets);
            job.generation = generation;
            job.keepExpandedObjectId = keepExpandedObjectId;
            implementation->duplicateDeleteRequests.push_back(std::move(job));
            if (!implementation->duplicateDeleteWorker) {
                try {
                    implementation->duplicateDeleteWorker =
                        std::thread{ [this] { DuplicateDeleteWorker(); } };
                }
                catch (...) {
                    implementation->duplicateDeleteRequests.pop_back();
                    omni::diag::RecordBoundaryThrow("request.duplicateDelete.spawn",
                        std::current_exception());
                    return false;
                }
            }
        }
        implementation->signal.notify_all();
        return true;
    }

    void MainWindow::DuplicateDeleteWorker()
    // A worker thread is a thread entry point: an exception that escapes becomes std::terminate and
    // the launcher disappears.  A failed batch loses one delete, and the log names the boundary.
    try
    {
        while (true) {
            Implementation::DuplicateDeleteJob job;
            {
                std::unique_lock lock{ implementation->mutex };
                implementation->signal.wait(lock, [this]
                {
                    return implementation->exitRequested
                        || !implementation->duplicateDeleteRequests.empty();
                });
                if (implementation->exitRequested) {
                    return;
                }
                job = std::move(implementation->duplicateDeleteRequests.front());
                implementation->duplicateDeleteRequests.pop_front();
            }
            try {
                // Doc 66: a read-only source disables the action and says why.  The check runs on
                // this worker, never on the UI thread, and a batch that touches one read-only
                // volume is refused whole so it cannot half-succeed across volumes.
                bool readOnlyVolume = false;
                for (std::wstring const& target : job.targets) {
                    if (omni::platform::ShellService::Current().VolumeIsReadOnly(target)) {
                        readOnlyVolume = true;
                        break;
                    }
                }
                if (readOnlyVolume) {
                    PostToUi([this]
                    {
                        if (implementation) {
                            ShowToast(L"所在卷为只读，未删除任何文件", true);
                        }
                    });
                    continue;
                }
                // The shell call runs off the UI thread and never under `mutex`; the explorer
                // Recycle dialog can take as long as the volume needs.
                omni::platform::ShellFileOperationJob shell;
                shell.operation = omni::platform::ShellFileOperation::Recycle;
                shell.sources = std::move(job.targets);
                shell.permanentDelete = false;
                const omni::platform::ShellOutcome outcome =
                    omni::platform::ShellService::Current().RunFileOperation(shell, nullptr);
                if (outcome.Succeeded()) {
                    PostToUi([this, generation = job.generation,
                        keepExpandedObjectId = job.keepExpandedObjectId]
                    {
                        if (!implementation) {
                            return;
                        }
                        // The answer belongs to the click, not to the index: the status row is
                        // recomputed from daemon state on the next tick and would erase it.
                        ShowToast(L"已移入回收站", false);
                        if (generation == implementation->candidateGeneration) {
                            // The token describes a group whose members just changed, so a cached
                            // census is stale even when the token matches.
                            implementation->expansionCache.Clear();
                            if (keepExpandedObjectId > 0) {
                                implementation->similarCache.Erase(
                                    static_cast<std::uint64_t>(keepExpandedObjectId));
                            }
                            {
                                std::lock_guard lock{ implementation->mutex };
                                implementation->groupExpansionRequests.clear();
                            }
                            // Deleting one member is an operation on the group, so the refreshed
                            // answer must not fold the group the person was working in.
                            implementation->pendingKeepExpandedObjectId = keepExpandedObjectId;
                            SubmitPendingSearch();
                        }
                    });
                }
                else {
                    // Doc 66: a cancelled operation is a decision the person just made, so the
                    // window stays quiet for it rather than reporting their own cancel back.
                    if (outcome.kind == omni::platform::ShellErrorKind::Cancelled) {
                        continue;
                    }
                    const std::wstring message =
                        omni::platform::ShellService::DescribeFailure(outcome, L"无法删除文件");
                    PostToUi([this, message]
                    {
                        if (implementation) {
                            ShowToast(hstring{ message }, true);
                        }
                    });
                }
            }
            catch (...) {
                omni::diag::RecordBoundaryThrow("worker.duplicateDelete.job",
                    std::current_exception());
            }
        }
    }
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.duplicateDelete",
            std::current_exception());
    }

    void MainWindow::ShowSelectedContextMenu(omni::insights::MenuAnchor const& anchor)
    {
        if (!implementation || implementation->windowHandle == nullptr
            || !omni::insights::ValidateMenuAnchor(anchor)) {
            return;
        }
        // 50 #12: the entry set is fixed to Open, Reveal and Select, the system context menu
        // and Open Terminal Here. 50 #13/#24: an entry only appears when the capability layer
        // reports the platform really provides it, so nothing is ever faked.
        const omni::platform::ShellCapabilitySet capabilities =
            omni::platform::ShellService::Current().Capabilities();
        // KI-2026-11-14-02/03: captured before the popup pumps.  A group verb acts on this group,
        // not on a row that a streaming answer may have put under the pointer meanwhile.  The
        // menu only offers the verbs the platform can actually honour (50 #13).
        const std::optional<DuplicateMenuState> duplicateState =
            capabilities.canRecycle ? CaptureDuplicateMenuState(anchor) : std::nullopt;
        insights::resultmenu::Input input;
        input.openPath = capabilities.openPath;
        input.revealAndSelect = capabilities.revealAndSelect;
        // A parent row without its group token cannot ask the engine to enumerate the group, so the
        // batch verbs could only refuse after the click.  The submenu is therefore offered only
        // when the snapshot can actually reach a census.  A copy row keeps its single-file verb:
        // that one names the location the person pointed at and needs no census.
        input.hasDuplicateGroup = duplicateState.has_value()
            && (anchor.copyRow || duplicateState->hasToken
                || duplicateState->input.kind == insights::duplicates::DuplicateGroupKind::Similar);
        // The kind only changes wording; both kinds share the same verbs and the same refusal
        // rules, so the popup must be told which group the snapshot describes.
        input.kind = anchor.kind;
        input.copyRow = anchor.copyRow;
        input.systemContextMenu = capabilities.systemContextMenu;
        input.openTerminalHere = capabilities.openTerminalHere;
        // The plan is pure and pinned by LogicProbe; the native builder is pinned by
        // ShellProbe.  This function only supplies the capability input and dispatches the
        // command the popup hands back.
        HMENU menu = platform::BuildNativeResultMenu(
            insights::resultmenu::BuildResultContextMenu(input));
        if (menu == nullptr) {
            ShowStatus(L"无法显示上下文菜单");
            return;
        }
        SetForegroundWindow(implementation->windowHandle);
        // Guide 12: the result menu owns the foreground for the duration of the pump, so the focus
        // loss it causes may not destroy its host; the guard covers the pump only, not the command
        // the pump returns, because 打开 legitimately retires the compact surface afterwards.
        implementation->ownMenuInFlight = true;
        const UINT command = TrackPopupMenuEx(menu, TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            static_cast<int>(anchor.anchorXPx), static_cast<int>(anchor.anchorYPx),
            implementation->windowHandle, nullptr);
        implementation->ownMenuInFlight = false;
        DestroyMenu(menu);
        // The command acts on the path the menu was opened for, never on "whatever is selected now":
        // the answer can be replaced while the popup is up, and the verb must still name the row
        // the user pointed at.
        if (command == CommandOpen) {
            OpenPath(anchor.path);
        }
        else if (command == CommandReveal) {
            RevealPath(anchor.path);
        }
        else if (command == CommandSystemMenu) {
            ShowShellContextMenu(anchor);
        }
        else if (command == CommandTerminal) {
            OpenTerminalPath(anchor.path);
        }
        else if (command == CommandDeleteOtherCopies || command == CommandDeleteAllCopies
            || command == CommandDeleteCurrent) {
            if (duplicateState.has_value()) {
                const insights::duplicates::DuplicateAction action =
                    command == CommandDeleteOtherCopies
                    ? insights::duplicates::DuplicateAction::DeleteOtherCopies
                    : command == CommandDeleteAllCopies
                    ? insights::duplicates::DuplicateAction::DeleteAllCopies
                    : insights::duplicates::DuplicateAction::DeleteCurrent;
                ExecuteDuplicateAction(action, *duplicateState);
            }
        }
    }

    void MainWindow::ShowShellContextMenu(omni::insights::MenuAnchor const& anchor)
    {
        if (!implementation || !omni::insights::ValidateMenuAnchor(anchor)) {
            return;
        }
        // 50 #24: the native menu is a platform capability. The launcher asks the capability
        // layer for it and reports the structured failure; 50 #13: nothing is simulated.
        // The anchor captured at the right-click travels with the call: the platform layer hands
        // the same point to TrackPopupMenuEx and to IContextMenu::InvokeCommand.
        const omni::platform::ShellOutcome outcome = omni::platform::ShellService::Current()
            .ShowSystemContextMenu(implementation->windowHandle, anchor.path,
                anchor.anchorXPx, anchor.anchorYPx);
        if (!outcome.Succeeded()) {
            ShowStatus(hstring{ omni::platform::ShellService::DescribeFailure(outcome,
                L"无法加载 shell 上下文菜单") });
        }
    }

    void MainWindow::ShowStatus(hstring const& text)
    {
        SetStatusPanelVisible(true);
        if (const auto statusText = StatusText()) {
            statusText.Text(text);
        }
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

    void MainWindow::ShowToast(hstring const& text, bool failure)
    {
        if (!implementation || text.empty()) {
            return;
        }
        // The card is the only shape with a footer to float over.  In the pill the notice keeps the
        // surface that already existed for it -- the status row, and the tray balloon ShowStatus
        // raises when the row would be invisible.
        const auto host = ToastHost();
        const auto body = ToastText();
        if (!host || !body || !implementation->chromeExpanded) {
            ShowStatus(text);
            return;
        }
        EnsureToastBrushes();
        const Media::SolidColorBrush accent = failure
            ? implementation->toastErrorBrush : implementation->toastInfoBrush;
        // Severity is carried twice -- the rail and the glyph -- because the body text is the one
        // part that has to stay legible in both themes, and a red-on-white sentence alone would
        // not survive the dark surface.
        if (const auto rail = ToastRail()) {
            rail.Background(accent);
        }
        if (const auto icon = ToastIcon()) {
            icon.Foreground(accent);
            icon.Glyph(failure ? L"\xE783" : L"\xE73E");
        }
        body.Text(text);
        SetElementVisibility(host, Visibility::Visible);
        if (implementation->toastTimer) {
            // Newest wins: a second answer retires the older one now and restarts the countdown,
            // so two overlapping dismissals can never take down a message that just appeared.
            implementation->toastTimer.Stop();
            implementation->toastTimer.Start();
        }

    }

    void MainWindow::HideToast()
    {
        if (!implementation) {
            return;
        }
        if (implementation->toastTimer) {
            implementation->toastTimer.Stop();
        }
        SetElementVisibility(ToastHost(), Visibility::Collapsed);
    }

    void MainWindow::EnsureToastBrushes()
    {
        if (!implementation) {
            return;
        }
        // Same source of truth as EnsureHighlightBrushes: ActualTheme resolves ElementTheme::Default,
        // which is what the window runs with when the person follows the system theme.  The two hues
        // are the ones the row highlights already teach -- red is wrong, blue is worth knowing -- so
        // a notice and a match speak the same colour language.
        const bool dark = RootGrid().ActualTheme() == ElementTheme::Dark;
        if (implementation->toastBrushesValid && implementation->toastBrushesDark == dark) {
            return;
        }
        implementation->toastBrushesDark = dark;
        implementation->toastBrushesValid = true;
        implementation->toastErrorBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0xFF, 0xFF, 0x6B, 0x6B }
                 : Windows::UI::Color{ 0xFF, 0xC4, 0x2B, 0x1C } };
        implementation->toastInfoBrush = Media::SolidColorBrush{
            dark ? Windows::UI::Color{ 0xFF, 0x4C, 0xC2, 0xFF }
                 : Windows::UI::Color{ 0xFF, 0x00, 0x78, 0xD4 } };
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
    // A worker thread is a thread entry point: nothing above it can report a
    // failure, so an exception that escapes becomes std::terminate and the launcher
    // disappears.  The loop loses one feature instead, and the log says which.
    try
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
                        || !implementation->pendingPreviewCancels.empty()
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
                            || !implementation->pendingPreviewCancels.empty()
                            || !implementation->pendingControls.empty();
                    });
                }
            }
        }
    }
    catch (...)
    {
        omni::diag::RecordBoundaryThrow("worker.status", std::current_exception());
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
            if (const auto statusText = StatusText()) {
                statusText.Text(L"");
            }
            const auto busyText = BusyText();
            SetStatusPanelVisible(busyText && busyText.Visibility() == Visibility::Visible);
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
        // The rows that named this group and the generation that could still answer for it are
        // gone.  A click waiting for that census must not survive into a list it no longer
        // describes, even though the token check would also reject it later.
        // The list is rebuilt immediately below, so no per-row pin is folded here.
        CancelPendingBatchDuplicate(winrt::hstring{}, false);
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
        SetElementVisibility(ResultsHost(), Visibility::Collapsed);
        SetElementVisibility(FilterPanel(), Visibility::Collapsed);
        // The histogram belonged to the text that is now gone; a later query that happens to reuse
        // that text still has to earn its numbers from a fresh batch.
        implementation->typeFilterCountsQuery.clear();
        implementation->typeFilterCountsMore = false;
        implementation->unfilteredHits.clear();
        implementation->unfilteredHitsQuery.clear();
        implementation->unfilteredHitsComplete = false;
        SetStatusPanelVisible(false);
        AdjustWindowBounds(LauncherIdleHeightDp, false);
        UpdateDetailsPanel();
    }

    void MainWindow::ShowLauncher(std::chrono::steady_clock::time_point invokedAt)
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
        // A launcher invoked after it was hidden starts from an empty box unless the retained-
        // query option is on: replaying the query the person just dismissed would also reopen the
        // list they dismissed it with, and the height chosen below depends on the box actually shown.
        if (!implementation->selectAllOnInvoke && !SearchBox().Text().empty()) {
            SearchBox().Text(L"");
        }
        // 4: the show trace starts before any placement or activation work so the
        // measured hotkey-to-visible cost includes the whole ShowLauncher path.
        implementation->showTraceId = omni::diag::LatencyLog::Instance().BeginTrace(omni::diag::TraceKind::Show);
        // 4: the "hotkey to visible" number is dated from the moment the show command reached its
        // handler, not from the moment this function happened to begin its own work.  A caller with
        // no honest moment to offer -- the redirect from a second instance, the first show of a
        // session -- leaves the epoch, and the log line reports -1 instead of a number nobody
        // measured.
        omni::diag::LatencyLog::Instance().MarkInputAt(implementation->showTraceId, invokedAt);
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
        {
            std::lock_guard lock{ implementation->mutex };
            implementation->settledGeometryGeneration = 0;
        }
        implementation->lastBatchFinal = false;
        implementation->lastBatchSettled = false;
        implementation->parkedHeightDp = 0;
        implementation->parkedSince = {};
        if (implementation->refitTimer) {
            implementation->refitTimer.Stop();
        }
        if (implementation->geometryHoldTimer) {
            implementation->geometryHoldTimer.Stop();
        }
        ShowWindow(windowHandle, SW_SHOW);
        if (!implementation->passivePresent) {
            SetForegroundWindow(windowHandle);
        }
        // Visible now, so the scale above is no longer an estimate.  Rebuild the rectangle from
        // dp at the dpi Windows actually reports; when the two agree the pixel rectangle is
        // unchanged and ApplyWindowHeight returns without touching the window at all.
        ApplyWindowHeight(initialContentDp);
        if (!implementation->passivePresent) {
            SearchBox().Focus(FocusState::Keyboard);
        }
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
        // A settled batch is final by construction, but the predicate is written so that settled
        // status can never override the final gate: a batch still streaming is never folded.
        const bool effectiveFinal = implementation->lastBatchFinal || implementation->lastBatchSettled;
        const insights::LauncherHeightDecision decision = insights::DecideLauncherHeight(policy,
            naturalHeightDp, implementation->targetHeightDp, effectiveFinal);
        // Only the click's own paint, or the final batch of the generation the click started, sets
        // this; see ApplyTypeFilter for why a click is settled input.  A settled batch is one-shot:
        // taking it here means a later geometry pass by any other caller cannot inherit it.
        const bool settledBatch = implementation->lastBatchSettled;
        implementation->lastBatchSettled = false;
        // A tab click's own projection is provisional: the batch it slices was answered for the
        // query, not for the tab, so its row count is not the row count the click will end on.
        // Letting that slice commit a fold bought a shrink followed by the answer's growth -- two
        // SetWindowPos + SetWindowRgn pairs for one click, recorded as 554 -> 226 -> 554 dp with
        // 13 ms and 8 ms spent on the UI thread for the second pair alone.  The click is still
        // settled input: DispatchSearch arms settledGeometryGeneration and only the answer's final
        // batch spends it, so that frame is the one carrying settledBatch and the only one allowed
        // to fold inside the click.
        const bool immediate = settledBatch;
        // Diagnostic only, and only for the clicks this flag exists for: the decision's inputs and
        // its outcome, so a retest can say whether a click's fold committed, parked, or -- the case
        // worth catching -- was suppressed because the batch it painted was not final.
        if (immediate && omni::diag::LatencyLog::Instance().Enabled()) {
            omni::diag::LatencyLog::Instance().Phase("geom.tab.dec",
                std::chrono::steady_clock::duration::zero(),
                static_cast<std::uint64_t>(decision.action) * 2
                    + (effectiveFinal ? 1 : 0));
            omni::diag::LatencyLog::Instance().Phase("geom.tab.req",
                std::chrono::steady_clock::duration::zero(),
                static_cast<std::uint64_t>(std::max(0, naturalHeightDp)));
            omni::diag::LatencyLog::Instance().Phase("geom.tab.com",
                std::chrono::steady_clock::duration::zero(),
                static_cast<std::uint64_t>(std::max(0, implementation->targetHeightDp)));
        }
        // Whatever the outcome, this request supersedes the fold parked by an earlier one.
        if (implementation->refitTimer) {
            implementation->refitTimer.Stop();
        }
        implementation->pendingRefitDp = 0;
        switch (decision.action) {
        case insights::LauncherHeightAction::ApplyIdle:
            // Back to the pill.  A shape change, mandated by the design authority, so it never
            // waits for a pause.
            AdjustWindowBounds(LauncherIdleHeightDp, false, immediate);
            return;
        case insights::LauncherHeightAction::Apply:
            AdjustWindowBounds(decision.heightDp, animate, immediate);
            return;
        case insights::LauncherHeightAction::Defer:
            // A settled answer is the one case the pause was never protecting: there is no next
            // batch to undo the fold, so inside a tab click the fold goes straight to the window.
            if (immediate) {
                AdjustWindowBounds(decision.heightDp, animate, true);
                return;
            }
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

    // Diagnostics: arm the zero-input tab walk.  Everything here is gated on an environment
    // variable, so the shipping path is one read and a return.
    void MainWindow::StartTabSelfTest()
    {
        if (!implementation) {
            return;
        }
        const std::uint32_t rounds = EnvironmentU32(L"OMNIREPERE_GUI_TABSELF", 0, 512);
        if (rounds == 0) {
            return;
        }
        implementation->tabSelfTestTerm = EnvironmentText(L"OMNIREPERE_GUI_TABSELFTERM", L"e");
        implementation->tabSelfTestStep = 0;
        implementation->tabSelfTestHold = EnvironmentU32(L"OMNIREPERE_GUI_TABSELFHOLD", 0, 1) != 0;
        // Two steps of framing -- plant the query, then put the surface on screen -- and after that
        // one step per tab per round.  The query enters through the real TextChanged handler, and the
        // tabs move through the same entry point a click uses, so the walk runs the chain a person
        // triggers without a keystroke, a click, or the foreground.
        implementation->tabSelfTestSteps =
            static_cast<int>(rounds * omni::insights::TypeFilterCount) + 2;
        const std::uint32_t intervalMs = EnvironmentU32(L"OMNIREPERE_GUI_TABSELFMS", 700, 60000);
        implementation->tabSelfTestTimer = CreateTimer(static_cast<int>(intervalMs), true,
            [this] { AdvanceTabSelfTest(); });
        if (implementation->tabSelfTestTimer != nullptr) {
            implementation->tabSelfTestTimer.Start();
        }
    }

    // One step of the walk.  The step number is what the log carries, so a parse can line a step up
    // with the filter.switch line its own call stack produced.
    void MainWindow::AdvanceTabSelfTest()
    {
        if (!implementation || implementation->tabSelfTestSteps <= 0) {
            return;
        }
        const std::uint32_t step = implementation->tabSelfTestStep++;
        if (step == 0) {
            if (auto box = SearchBox()) {
                box.Text(winrt::hstring{ implementation->tabSelfTestTerm });
            }
        }
        else if (step == 1) {
            // ShowLauncher toggles, so it only presents while the surface is still hidden.  The query
            // is already in the box by now, which is what makes the surface come up as the results
            // card rather than the idle pill -- the shape every tab switch is actually felt in.
            if (implementation->windowHandle == nullptr || !IsWindowVisible(implementation->windowHandle)) {
                implementation->passivePresent = true;
                ShowLauncher();
                implementation->passivePresent = false;
            }
        }
        else {
            ApplyTypeFilter((step - 1u) % omni::insights::TypeFilterCount);
        }
        const int remaining = --implementation->tabSelfTestSteps;
        omni::diag::LatencyLog::Instance().Phase("tab.selftest", std::chrono::microseconds{ 0 }, step);
        if (remaining <= 0 && implementation->tabSelfTestTimer != nullptr) {
            implementation->tabSelfTestTimer.Stop();
        }
    }

    // Diagnostics: arm the duplicate-verb walk.  The verb under test is the one a right-click hands
    // back through ShowSelectedContextMenu, so the walk reaches the same ExecuteDuplicateAction the
    // menu command reaches -- including the census round trip a batch verb waits for -- and then
    // stops at the plan.  Nothing is confirmed and nothing is deleted.
    void MainWindow::StartDuplicateSelfTest()
    {
        if (!implementation) {
            return;
        }
        const std::uint32_t polls = EnvironmentU32(L"OMNIREPERE_GUI_DUPSELF", 0, 120);
        if (polls == 0) {
            return;
        }
        implementation->duplicateSelfTestTerm =
            EnvironmentText(L"OMNIREPERE_GUI_DUPSELFTERM", L"e");
        implementation->duplicateSelfTestStep = 0;
        // Two framing steps -- plant the query, present the card -- then one poll per tick.
        implementation->duplicateSelfTestSteps = static_cast<int>(polls) + 2;
        implementation->duplicateSelfTestFired = false;
        implementation->duplicateSelfTestDryRun = true;
        implementation->duplicateSelfTestStopAtConfirm =
            EnvironmentU32(L"OMNIREPERE_GUI_DUPSELF_CONFIRM", 0, 1) == 1;
        const std::uint32_t intervalMs = EnvironmentU32(L"OMNIREPERE_GUI_DUPSELFMS", 700, 60000);
        implementation->duplicateSelfTestTimer = CreateTimer(static_cast<int>(intervalMs), true,
            [this] { AdvanceDuplicateSelfTest(); });
        if (implementation->duplicateSelfTestTimer != nullptr) {
            implementation->duplicateSelfTestTimer.Start();
        }
    }

    void MainWindow::AdvanceDuplicateSelfTest()
    {
        if (!implementation || implementation->duplicateSelfTestSteps <= 0) {
            return;
        }
        const std::uint32_t step = implementation->duplicateSelfTestStep++;
        auto& log = omni::diag::LatencyLog::Instance();
        if (step == 0) {
            if (auto box = SearchBox()) {
                box.Text(winrt::hstring{ implementation->duplicateSelfTestTerm });
            }
            log.Phase("dupself.plant", std::chrono::microseconds{ 0 }, 0);
        }
        else if (step == 1) {
            if (implementation->windowHandle == nullptr
                || !IsWindowVisible(implementation->windowHandle)) {
                implementation->passivePresent = true;
                ShowLauncher();
                implementation->passivePresent = false;
            }
            log.Phase("dupself.present", std::chrono::microseconds{ 0 }, 0);
        }
        else {
            // The walk never clicks twice: one verb per run keeps the log readable and stops a group
            // that keeps answering from being pinned open over and over.
            std::vector<omni::insights::MenuAnchor> candidates;
            std::size_t listed = 0;
            {
                std::lock_guard lock{ implementation->mutex };
                listed = implementation->listedHits.size();
                for (SearchResult const& hit : implementation->listedHits) {
                    if (hit.duplicates == 0 || candidates.size() >= 4) {
                        continue;
                    }
                    omni::insights::MenuAnchor anchor{};
                    anchor.valid = true;
                    anchor.path = hit.path;
                    anchor.objectId = static_cast<std::int64_t>(hit.objectId);
                    candidates.push_back(std::move(anchor));
                }
            }
            log.Phase("dupself.listed", std::chrono::microseconds{ 0 },
                static_cast<std::uint64_t>(listed));
            log.Phase("dupself.candidates", std::chrono::microseconds{ 0 },
                static_cast<std::uint64_t>(candidates.size()));
            if (listed == 0 && !implementation->duplicateSelfTestFired) {
                // The walk starts with the window, so its first query can outrun the daemons the
                // supervisor is still bringing up.  Alternating empty and term produces a real
                // text change each tick, which is what re-arms the search instead of re-sending
                // an identical query the box would swallow.
                if (auto box = SearchBox()) {
                    box.Text((step % 2u) == 0u
                        ? winrt::hstring{}
                        : winrt::hstring{ implementation->duplicateSelfTestTerm });
                }
            }
            if (!candidates.empty() && !implementation->duplicateSelfTestFired
                && !implementation->pendingBatchDuplicate) {
                implementation->duplicateSelfTestFired = true;
                const std::optional<DuplicateMenuState> state =
                    CaptureDuplicateMenuState(candidates.front());
                if (!state.has_value()) {
                    log.Phase("dupself.capture_failed", std::chrono::microseconds{ 0 }, 0);
                }
                else {
                    log.Phase("dupself.fire", std::chrono::microseconds{ 0 },
                        static_cast<std::uint64_t>(state->input.declaredTotal));
                    ExecuteDuplicateAction(
                        insights::duplicates::DuplicateAction::DeleteOtherCopies, *state);
                }
            }
        }
        const int remaining = --implementation->duplicateSelfTestSteps;
        if (remaining <= 0) {
            if (implementation->duplicateSelfTestTimer != nullptr) {
                implementation->duplicateSelfTestTimer.Stop();
            }
            // The walk releases the pin it caused, so a diagnostic run leaves the list as it found it.
            if (implementation->pinnedObjectId != 0) {
                const winrt::OmniRepere::ResultItem parent =
                    FindRenderedItem(implementation->pinnedObjectId);
                if (parent != nullptr) {
                    SetRowExpanded(parent, false, true);
                }
            }
            implementation->duplicateSelfTestDryRun = false;
            log.Phase("dupself.done", std::chrono::microseconds{ 0 }, 0);
        }
    }

    // Diagnostics: arm the count-line walk.  The row this presses is the one the person clicks when
    // a group has more locations than the wire sampled, so the walk expands a real truncated group,
    // lands the native selection on that label on purpose and then reaches the press through the
    // same helper a mouse press uses.  Nothing is shown, raised or focused.
    void MainWindow::StartOverflowSelfTest()
    {
        if (!implementation) {
            return;
        }
        const std::uint32_t polls = EnvironmentU32(L"OMNIREPERE_GUI_OVERFLOWSELF", 0, 120);
        if (polls == 0) {
            return;
        }
        implementation->overflowSelfTestTerm =
            EnvironmentText(L"OMNIREPERE_GUI_OVERFLOWSELFTERM", L"中兴");
        implementation->overflowSelfTestStep = 0;
        implementation->overflowSelfTestSteps = static_cast<int>(polls) + 2;
        implementation->overflowSelfTestFired = false;
        implementation->overflowSelfTestFailed = false;
        const std::uint32_t intervalMs =
            EnvironmentU32(L"OMNIREPERE_GUI_OVERFLOWSELFMS", 700, 60000);
        implementation->overflowSelfTestTimer = CreateTimer(static_cast<int>(intervalMs), true,
            [this] { AdvanceOverflowSelfTest(); });
        if (implementation->overflowSelfTestTimer != nullptr) {
            implementation->overflowSelfTestTimer.Start();
        }
    }

    void MainWindow::AdvanceOverflowSelfTest()
    {
        if (!implementation || implementation->overflowSelfTestSteps <= 0) {
            return;
        }
        const std::uint32_t step = implementation->overflowSelfTestStep++;
        auto& log = omni::diag::LatencyLog::Instance();
        if (step == 0) {
            if (auto box = SearchBox()) {
                box.Text(winrt::hstring{ implementation->overflowSelfTestTerm });
            }
            log.Phase("overflowself.plant", std::chrono::microseconds{ 0 }, 0);
        }
        else if (step == 1) {
            if (implementation->windowHandle == nullptr
                || !IsWindowVisible(implementation->windowHandle)) {
                implementation->passivePresent = true;
                ShowLauncher();
                implementation->passivePresent = false;
            }
            log.Phase("overflowself.present", std::chrono::microseconds{ 0 }, 0);
        }
        else if (!implementation->overflowSelfTestFired) {
            // The count line only exists while the wire's sample list is shorter than the group: a
            // hit carries three samples, so four or more additional locations guarantee that the
            // expansion cannot name every file and the "另有 N 个文件" row is drawn.
            std::int64_t groupId = 0;
            std::uint32_t locations = 0;
            {
                std::lock_guard lock{ implementation->mutex };
                for (SearchResult const& hit : implementation->listedHits) {
                    if (hit.duplicates < 4 || !hit.groupToken.has_value()) {
                        continue;
                    }
                    groupId = static_cast<std::int64_t>(hit.objectId);
                    locations = static_cast<std::uint32_t>(hit.duplicates) + 1u;
                    break;
                }
            }
            if (groupId == 0) {
                if (auto box = SearchBox()) {
                    // Alternating empty and term makes every tick a real change, which is what
                    // re-arms a search whose first frame arrived before the daemons were up.
                    box.Text((step % 2u) == 0u
                        ? winrt::hstring{}
                        : winrt::hstring{ implementation->overflowSelfTestTerm });
                }
            }
            else {
                const winrt::OmniRepere::ResultItem parent = FindRenderedItem(groupId);
                if (parent != nullptr) {
                    implementation->overflowSelfTestFired = true;
                    // Open the group the way the arrow does, with the wire's three samples; the
                    // count line then names the rest.
                    SetRowExpanded(parent, true, true);
                    auto findOverflow = [this, groupId]() -> int {
                        const std::size_t limit = std::min(
                            implementation->realRowCount,
                            std::min(implementation->rowSlots.size(),
                                implementation->rows.size()));
                        for (std::size_t slot = 0; slot < limit; ++slot) {
                            if (!implementation->rowSlots[slot].overflow) {
                                continue;
                            }
                            const int owner = insights::OwningParentRowForSlot(
                                implementation->rowSlots, limit, static_cast<int>(slot));
                            if (owner >= 0
                                && static_cast<std::size_t>(owner) < implementation->rows.size()
                                && implementation->rows[static_cast<std::size_t>(owner)]
                                    .ObjectId() == groupId) {
                                return static_cast<int>(slot);
                            }
                        }
                        return -1;
                    };
                    int checks = 0;
                    const int labelSlot = findOverflow();
                    log.Phase("overflowself.expanded", std::chrono::microseconds{ 0 },
                        static_cast<std::uint64_t>(locations)
                            | (static_cast<std::uint64_t>(labelSlot + 1) << 32));
                    if (labelSlot >= 0) {
                        checks |= 1 << 0;
                        // Start the caret away from the group so the repair cannot pass by
                        // accident: only the pinned-group rule can bring it back inside.
                        int otherSlot = -1;
                        const std::size_t limit = std::min(
                            implementation->realRowCount,
                            std::min(implementation->rowSlots.size(),
                                implementation->rows.size()));
                        for (std::size_t slot = 0; slot < limit; ++slot) {
                            const std::optional<SearchResult> hit = SlotHit(static_cast<int>(slot));
                            if (hit.has_value()
                                && static_cast<std::int64_t>(hit->objectId) != groupId) {
                                otherSlot = static_cast<int>(slot);
                                break;
                            }
                        }
                        if (otherSlot >= 0) {
                            const RestoreFlag updating{ implementation->updatingRows };
                            implementation->updatingRows = true;
                            ResultList().SelectedIndex(otherSlot);
                        }
                        // The worst case, forced on purpose: the native list still hands the
                        // label the selection, and the repair has to land inside the group.
                        ResultList().SelectedIndex(labelSlot);
                        const int selected = ResultList().SelectedIndex();
                        const std::optional<SearchResult> active = SlotHit(selected);
                        if (selected >= 0 && active.has_value()
                            && static_cast<std::int64_t>(active->objectId) == groupId) {
                            checks |= 1 << 1;
                        }
                        log.Phase("overflowself.repair", std::chrono::microseconds{ 0 },
                            static_cast<std::uint64_t>(selected + 1));
                        // The press itself, through the entry point a mouse press reaches.
                        if (HandleNoFileRowPress(findOverflow())) {
                            checks |= 1 << 2;
                        }
                        if (implementation->pinnedObjectId == groupId) {
                            checks |= 1 << 3;
                        }
                        if (parent.GroupVisibility() == Visibility::Visible) {
                            checks |= 1 << 4;
                        }
                        if ((checks & 0x1E) != 0x1E) {
                            implementation->overflowSelfTestFailed = true;
                        }
                    }
                    else {
                        implementation->overflowSelfTestFailed = true;
                    }
                    log.Phase("overflowself.verdict", std::chrono::microseconds{ 0 },
                        static_cast<std::uint64_t>(checks));
                    if (implementation->pinnedObjectId != 0) {
                        const winrt::OmniRepere::ResultItem pinned =
                            FindRenderedItem(implementation->pinnedObjectId);
                        if (pinned != nullptr) {
                            SetRowExpanded(pinned, false, true);
                        }
                    }
                }
            }
        }
        const int remaining = --implementation->overflowSelfTestSteps;
        if (remaining <= 0) {
            if (implementation->overflowSelfTestTimer != nullptr) {
                implementation->overflowSelfTestTimer.Stop();
            }
            log.Phase("overflowself.done", std::chrono::microseconds{ 0 },
                implementation->overflowSelfTestFailed ? 1ull : 0ull);
        }
    }

    // Diagnostics: arm the summon/hide walk.  A hide is supposed to end the session that typed the
    // query, so the next summon opens on an empty box rather than on an answer nobody asked for.
    // The walk runs that chain through the same entry points the hotkey and the close use -- plant,
    // show, hide, show again -- without a keystroke, a click or the foreground.
    void MainWindow::StartSessionSelfTest()
    {
        if (!implementation) {
            return;
        }
        const std::uint32_t rounds = EnvironmentU32(L"OMNIREPERE_GUI_SESSIONSELF", 0, 64);
        if (rounds == 0) {
            return;
        }
        implementation->sessionSelfTestTerm = EnvironmentText(L"OMNIREPERE_GUI_SESSIONSELFTERM", L"e");
        implementation->sessionSelfTestStep = 0;
        implementation->sessionSelfTestFailed = false;
        // Four steps per round: plant the query, summon, hide, summon again.
        implementation->sessionSelfTestSteps = static_cast<int>(rounds) * 4;
        const std::uint32_t intervalMs = EnvironmentU32(L"OMNIREPERE_GUI_SESSIONSELFMS", 700, 60000);
        implementation->sessionSelfTestTimer = CreateTimer(static_cast<int>(intervalMs), true,
            [this] { AdvanceSessionSelfTest(); });
        if (implementation->sessionSelfTestTimer != nullptr) {
            implementation->sessionSelfTestTimer.Start();
        }
    }

    // One step of the walk.  The payload carries the step's phase in the low half and that phase's
    // checks in the high half, so a reader gets "did the box empty" from the same line that says
    // which step produced it.
    void MainWindow::AdvanceSessionSelfTest()
    {
        if (!implementation || implementation->sessionSelfTestSteps <= 0) {
            return;
        }
        const std::uint32_t step = implementation->sessionSelfTestStep++;
        const std::uint32_t phase = step % 4u;
        // The expected shape of the box depends on the retained-query setting: "clear" (the
        // default) must open empty, "keep" must still hold the text and select it.  The walk reads
        // the same field ShowLauncher reads, so both modes are asserted instead of one being
        // reported as a failure that is really a setting change (P2-07).
        const bool keepMode = implementation->selectAllOnInvoke;
        std::uint64_t checks = 0;
        bool stepOk = false;
        if (auto box = SearchBox()) {
            if (phase == 0) {
                box.Text(winrt::hstring{ implementation->sessionSelfTestTerm });
                const bool typed = !box.Text().empty();
                checks = typed ? 1ULL : 0ULL;
                stepOk = typed;
            }
            else if (phase == 1) {
                if (implementation->windowHandle == nullptr
                    || !IsWindowVisible(implementation->windowHandle)) {
                    implementation->passivePresent = true;
                    ShowLauncher();
                    implementation->passivePresent = false;
                }
                const bool visible = implementation->windowHandle != nullptr
                    && IsWindowVisible(implementation->windowHandle);
                const bool hasText = !box.Text().empty();
                // bit0 visible, bit1 text present, bit2 keep mode in force.
                checks = (visible ? 1ULL : 0ULL) | (hasText ? 2ULL : 0ULL)
                    | (keepMode ? 4ULL : 0ULL);
                stepOk = visible && hasText == keepMode;
            }
            else if (phase == 2) {
                // The claim under test: the hide withdraws the text it was holding.  hadText and
                // visible are read first, because they say whether this hide ended a session that
                // was still on screen or a card that had already folded itself away.
                const bool hadText = !box.Text().empty();
                const bool visible = implementation->windowHandle != nullptr
                    && IsWindowVisible(implementation->windowHandle);
                implementation->sessionSelfTestHiding = true;
                HideLauncher();
                implementation->sessionSelfTestHiding = false;
                const bool emptied = box.Text().empty();
                checks = (hadText ? 1ULL : 0ULL) | (visible ? 2ULL : 0ULL)
                    | (emptied ? 4ULL : 0ULL);
                stepOk = visible && emptied;
            }
            else {
                // The second summon: the box must come up empty.  The walk puts the surface back
                // the way it found it -- hidden -- so a diagnostic run on somebody's desktop does
                // not leave a card sitting there after it is done.
                implementation->passivePresent = true;
                ShowLauncher();
                implementation->passivePresent = false;
                const bool visible = implementation->windowHandle != nullptr
                    && IsWindowVisible(implementation->windowHandle);
                const bool emptied = box.Text().empty();
                checks = (visible ? 1ULL : 0ULL) | (emptied ? 2ULL : 0ULL);
                stepOk = visible && emptied;
                implementation->sessionSelfTestHiding = true;
                HideLauncher();
                implementation->sessionSelfTestHiding = false;
            }
        }
        if (!stepOk) {
            implementation->sessionSelfTestFailed = true;
        }
        const int remaining = --implementation->sessionSelfTestSteps;
        auto& log = omni::diag::LatencyLog::Instance();
        log.Phase("session.selftest", std::chrono::microseconds{ 0 },
            static_cast<std::uint64_t>(phase) | (checks << 32));
        if (remaining <= 0) {
            // 1 = every step matched the setting it ran under; 0 = at least one did not.
            log.Phase("session.selftest.verdict", std::chrono::microseconds{ 0 },
                implementation->sessionSelfTestFailed ? 0ULL : 1ULL);
            if (implementation->sessionSelfTestTimer != nullptr) {
                implementation->sessionSelfTestTimer.Stop();
            }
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
    void MainWindow::AdjustWindowBounds(int heightDp, bool animate, bool immediate)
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
        // `immediate` is the fourth: an explicit tab click is settled input, and the fold it produces
        // belongs on screen inside the click rather than at the end of a pause it is not part of.
        const bool shapeChange = target <= LauncherIdleHeightDp
            || implementation->currentHeightDp <= LauncherIdleHeightDp;
        const bool growing = target > implementation->currentHeightDp;
        const bool revealRunning = implementation->revealTimer != nullptr
            && implementation->revealTimer.IsRunning();
        const insights::LauncherFoldInputs foldInputs{ immediate, animate, shapeChange, growing,
            revealRunning, implementation->releasingPreviewBody,
            implementation->flushingParkedHeight, implementation->geometryHoldTimer != nullptr };
        if (insights::DecideLauncherFold(foldInputs) == insights::LauncherFoldDisposition::Park) {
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
    void MainWindow::ShowLauncherExpanded(std::chrono::steady_clock::time_point invokedAt)
    {
        if (!implementation) {
            return;
        }
        if (implementation->windowHandle != nullptr && IsWindowVisible(implementation->windowHandle)) {
            SetExpandedBrowse(true);
            return;
        }
        implementation->openExpandedRequested = true;
        ShowLauncher(invokedAt);
    }

    void MainWindow::HideLauncher()
    {
        if (!implementation) {
            return;
        }
        if (implementation->tabSelfTestHold && implementation->tabSelfTestSteps > 0) {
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
        // A hidden launcher owes no answer, and the next show must not inherit this keystroke.
        implementation->pendingInputAt = {};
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
        // A hidden launcher has no row to reveal, and the container that carries the bands is
        // about to be released with the surface.
        StopRowMarquee();
        implementation->marqueeDirty = false;
        if (implementation->announceTimer) {
            implementation->announceTimer.Stop();
        }
        // A notice belongs to the session that caused it.  The next invoke is a new question and
        // must not open with a sentence about a delete nobody can still see.
        HideToast();
        if (implementation->revealTimer) {
            implementation->revealTimer.Stop();
        }
        implementation->revealClipPx = 0;
        if (implementation->refitTimer) {
            implementation->refitTimer.Stop();
        }
        // A hide ends the session, so the fold the hold was standing on and the height it would have
        // committed must not survive it: the timer would otherwise fire against the next show's
        // window and shrink the card to a height from a question nobody is looking at any more.
        if (implementation->geometryHoldTimer) {
            implementation->geometryHoldTimer.Stop();
        }
        implementation->parkedHeightDp = 0;
        implementation->parkedSince = {};
        implementation->lastBatchFinal = false;
        implementation->lastBatchSettled = false;
        // Hiding abandons the walk: a hidden list has no containers to re-realise, so a step spent
        // on it measures nothing.  The guard is what lets the launcher's own startup hide pass
        // through -- the surface begins hidden, and both the constructor and the app hide it before
        // anybody has asked for it -- without disarming a walk that owes its first step.
        if (implementation->tabSelfTestStep > 0 && !implementation->sessionSelfTestHiding) {
            implementation->tabSelfTestSteps = 0;
            if (implementation->tabSelfTestTimer) {
                implementation->tabSelfTestTimer.Stop();
            }
        }
        implementation->pendingRefitDp = 0;
        implementation->pointerButtonDown = false;
        implementation->pendingChevronId = 0;
        implementation->pendingExpandId = 0;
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
        // A hide ends the session that typed the query, so the next invoke is a new question: the
        // text would otherwise come back as a list nobody asked for and a box that looks mid-query.
        // The clear runs after the window is hidden, so the empty box is never painted; the
        // TextChanged handler then withdraws the old search instead of dispatching a new one.
        if (auto box = SearchBox()) {
            // Read the box once: the predicate needs the text, and clearing it must go back to
            // the same control rather than re-resolving a projection that could be gone.
            if (omni::insights::ClearQueryOnHide(std::wstring{ box.Text() })) {
                box.Text(L"");
            }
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

    void MainWindow::BeginExit()
    {
        // In the staged product the launcher and its daemons are one program to the user: quitting
        // the GUI must not leave personal-searchd/indexd/queryd behind.  Only the supervisor this
        // process spawned is ours; a daemon that was already running when the GUI started is left
        // untouched, and in that case the call returns immediately.
        if (!implementation || implementation->exitStarted.exchange(true)) {
            return;
        }
        auto dispatcher = DispatcherQueue();
        std::thread{ [dispatcher]
        {
            omni::ipc::SearchClient client;
            omni::gui::StopOwnedBackgroundService(
                client, std::chrono::milliseconds{ omni::gui::ServiceStopTimeoutMs });
            // WM_QUIT belongs to the thread that owns the message loop; this callback runs there.
            dispatcher.TryEnqueue([]
            {
                PostQuitMessage(0);
            });
        } }.detach();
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
        // The label must match what BeginExit does: an owned supervisor is stopped with the GUI,
        // an attached one keeps running.
        AppendMenuW(menu, MF_STRING, TrayExit,
            omni::gui::OwnsBackgroundService() ? L"退出 OmniRepere（停止后台服务）"
                                               : L"退出 OmniRepere（后台服务继续运行）");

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
        // A template element has no page-level name: its x:Name lives in the template's own
        // name scope and FindName cannot reach it.  The XAML runtime still calls this connector
        // for every template instance that carries an event handler, so the automation id is the
        // stable handle.  Wiring Click here keeps the Button the owner of its gesture; the
        // pointer fallback in OnResultPointerPressed deliberately stands down for a Button.
        const winrt::hstring automationId =
            Microsoft::UI::Xaml::Automation::AutomationProperties::GetAutomationId(element);
        // ResolveHitAffordance answers Body for an element with no automation id -- that is a
        // hit-test result, not a group control.  Only the three real group ids own a Click here;
        // every page-scope element (empty id) must fall through to the name wiring below, or
        // StatusPanel/SearchBox and their neighbours stay {nullptr} and the first geometry pass
        // dereferences nothing.
        if (insights::IsGroupAffordance(insights::ResolveHitAffordance(
                std::wstring_view{ automationId.c_str(), automationId.size() }))) {
            char trace[256];
            std::snprintf(trace, sizeof trace, "connect toggle=%ls", automationId.c_str());
            TraceAffordance(trace);
            if (auto button = target.try_as<Microsoft::UI::Xaml::Controls::Button>()) {
                // A Button can be connected here and by WireItemContainer, and two Click handlers
                // toggle twice: the group opens and closes in one click, which reads as nothing
                // happening.  The Tag is the one mark both passes honour, so the handler is
                // attached only when no earlier pass has claimed the button.
                if (button.Tag() == nullptr) {
                    button.Tag(winrt::box_value(true));
                    button.Click({ self, &MainWindow::OnGroupAffordanceClick });
                }
            }
            return;
        }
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
            // handledEventsToo: ListViewItem marks a pointer press and release handled, so a
            // plain PointerPressed subscription never fires and a click on the row arrow, the
            // count capsule or the overflow line does nothing.  The same mechanism already
            // serves the wheel handler just below.
            ResultList().AddHandler(
                winrt::Microsoft::UI::Xaml::UIElement::PointerPressedEvent(),
                winrt::box_value(winrt::Microsoft::UI::Xaml::Input::PointerEventHandler{
                    self, &MainWindow::OnResultPointerPressed }),
                true);
            ResultList().AddHandler(
                winrt::Microsoft::UI::Xaml::UIElement::PointerReleasedEvent(),
                winrt::box_value(winrt::Microsoft::UI::Xaml::Input::PointerEventHandler{
                    self, &MainWindow::OnResultPointerReleased }),
                true);
            // handledEventsToo: a ScrollViewer that actually scrolled marks the wheel handled, and
            // the freeze plus the preview-shape paging still have to see the gesture.
            ResultList().AddHandler(
                winrt::Microsoft::UI::Xaml::UIElement::PointerWheelChangedEvent(),
                winrt::box_value(winrt::Microsoft::UI::Xaml::Input::PointerEventHandler{
                    self, &MainWindow::OnResultPointerWheelChanged }),
                true);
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
        else if (name == L"DetailsPdfPage") {
            DetailsPdfPage(target.as<Microsoft::UI::Xaml::Controls::Image>());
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
        else if (name == L"ResultTray") {
            ResultTray(target.as<Microsoft::UI::Xaml::Controls::Grid>());
        }
        else if (name == L"ResultTrayText") {
            ResultTrayText(target.as<Microsoft::UI::Xaml::Controls::TextBlock>());
        }
        else if (name == L"ResultTrayLoadMore") {
            ResultTrayLoadMore(target.as<Microsoft::UI::Xaml::Controls::Button>());
            ResultTrayLoadMore().Click({ self, &MainWindow::OnResultTrayLoadMore });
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
