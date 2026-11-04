#pragma once

// Where the index is allowed to report itself.
//
// The launcher is a search box with results under it, so insights/LaunchStatus.h only lets it speak
// when a state changes the meaning of the rows on screen.  That decision moved the whole state board
// here, to Settings -> 走扫描位置, because this is the pane that owns the scan roots and therefore
// the only surface where "the index is ready" is an answer to a question somebody is asking.
//
// Two lines, two different questions.  The left line answers "how is the folder I picked doing", so
// it is per root: enabled, walked file count, watcher, reconcile, offline, permission skips.  The
// right line is fixed and right-aligned, and answers "how is the whole index doing" regardless of
// the selection: root count, walked files across every root, content documents, pending work.
//
// Pure string logic on purpose, so LogicProbe can pin every branch, every counter extreme and the
// saturating sum without a window, a pipe or a daemon.

#include "insights/LaunchStatus.h"

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace omni::insights
{
    // One scan root as the daemon reported it (ipc::IndexRootStatus projected onto the strings this
    // header is allowed to print).  A path is passed in only because the row leads with it; the
    // caller keeps it bounded the same way the settings list already does.
    struct RootStatsInput
    {
        std::wstring path;
        bool enabled = false;
        bool watcherAlive = false;
        bool needsReconcile = false;
        bool offline = false;
        std::uint64_t indexedFiles = 0;
        std::uint64_t permissionDeniedSkips = 0;
    };

    // Everything the fixed right-hand line needs.  `indexedFiles` is the sum over the roots, which
    // is what "all folders" means; objectDocs and contentDocs are the index's own counters and stay
    // separate numbers because they count different things.
    struct IndexTotalsInput
    {
        bool daemonUnavailable = false;
        bool paused = false;
        std::size_t rootCount = 0;
        std::uint64_t indexedFiles = 0;
        std::uint64_t objectDocs = 0;
        std::uint64_t contentDocs = 0;
        std::uint64_t pendingChanges = 0;
        std::uint64_t heavyPending = 0;
    };

    // Decimal with ASCII thousands separators.  Length is bounded by the digits of a u64, so the
    // worst case is 26 characters and no caller needs a second cap.
    inline std::wstring GroupCount(std::uint64_t value)
    {
        const std::wstring digits = std::to_wstring(value);
        std::wstring grouped;
        grouped.reserve(digits.size() + digits.size() / 3ull + 1ull);
        for (std::size_t index = 0; index < digits.size(); ++index) {
            if (index > 0ull && (digits.size() - index) % 3ull == 0ull) {
                grouped += L",";
            }
            grouped += digits[index];
        }
        return grouped;
    }

    // Sum without wrap: a corrupt peer that lies about a per-root count saturates at u64 max rather
    // than reporting fewer files than exist (repo rule: never rely on release-mode wrap).
    inline std::uint64_t SaturatingAdd(std::uint64_t left, std::uint64_t right)
    {
        constexpr std::uint64_t max = 18446744073709551615ull;
        return left > max - right ? max : left + right;
    }

    // Directory separators as the wire can spell them.  A path comparison must not care which one
    // arrived, and must not treat them as ordinary characters, or "E:\Pic" would swallow
    // "E:\Pictures".
    inline bool IsRootSeparator(wchar_t character)
    {
        return character == L'\\' || character == L'/';
    }

    // ASCII case fold plus separator normalization.  Windows keeps the spelling of a path but
    // compares it case-insensitively, and the daemon echoes back whatever the user typed, so the
    // compare folds ASCII only.  Non-ASCII path characters compare exactly, which is what two
    // byte-identical registrations need; keeping the fold here (no OS API) is what lets LogicProbe
    // pin every branch without a window, a pipe or a daemon.
    inline wchar_t FoldPathCharacter(wchar_t character)
    {
        if (character >= L'A' && character <= L'Z') {
            return static_cast<wchar_t>(character - L'A' + L'a');
        }
        return IsRootSeparator(character) ? L'\\' : character;
    }

    // Length after dropping trailing separators, while keeping a lone separator and a drive root
    // recognisable ("C:\" trims to "C:", a lone "\" stays one character).
    inline std::size_t TrimmedPathLength(std::wstring const& path)
    {
        std::size_t length = path.size();
        while (length > 1ull && IsRootSeparator(path[length - 1ull])) {
            --length;
        }
        return length;
    }

    // True when `later` names the same directory as `earlier` or lives below it.  This is the test
    // that decides whether a scan root is already covered by an ancestor root.
    inline bool PathCoversOrEquals(std::wstring const& earlier, std::wstring const& later)
    {
        const std::size_t left = TrimmedPathLength(earlier);
        const std::size_t right = TrimmedPathLength(later);
        if (left == 0ull || right < left) {
            return false;
        }
        for (std::size_t index = 0; index < left; ++index) {
            if (FoldPathCharacter(earlier[index]) != FoldPathCharacter(later[index])) {
                return false;
            }
        }
        // The shared prefix is all of `earlier`.  Equal lengths mean the same directory; a longer
        // `later` only counts as nested when it continues with a separator, so "E:\Pic" does not
        // swallow "E:\Pictures".
        return right == left || IsRootSeparator(later[left]);
    }

    // Deduplicated, saturating sum of one counter across roots.  `paths` and `counts` are parallel
    // and in wire order.  A root nested inside, or identical to, an earlier root is skipped: the
    // backend walks it twice (once for the ancestor, once for itself), so summing the raw counters
    // reports more files than the disk holds.  The root count is bounded by the daemon's own root
    // cap, which is why the quadratic scan here is acceptable.
    inline std::uint64_t SumUniqueRootCounts(std::vector<std::wstring> const& paths,
        std::vector<std::uint64_t> const& counts)
    {
        std::uint64_t total = 0;
        for (std::size_t index = 0; index < paths.size(); ++index) {
            if (index >= counts.size()) {
                break;
            }
            bool covered = false;
            for (std::size_t earlier = 0; earlier < index; ++earlier) {
                if (PathCoversOrEquals(paths[earlier], paths[index])) {
                    covered = true;
                    break;
                }
            }
            if (!covered) {
                total = SaturatingAdd(total, counts[index]);
            }
        }
        return total;
    }

    // Convenience for a caller that already holds RootStatsInput rows.
    inline std::uint64_t TotalIndexedFiles(std::vector<RootStatsInput> const& roots)
    {
        std::vector<std::wstring> paths;
        std::vector<std::uint64_t> counts;
        paths.reserve(roots.size());
        counts.reserve(roots.size());
        for (RootStatsInput const& root : roots) {
            paths.push_back(root.path);
            counts.push_back(root.indexedFiles);
        }
        return SumUniqueRootCounts(paths, counts);
    }

    // The badge at the right edge of a list row.  It stays short because the row is one line tall;
    // the detail the row has no room for belongs to the band below the list.
    inline std::wstring RootRowBadge(RootStatsInput const& root)
    {
        std::wstring line = root.enabled ? L"已启用" : L"已暂停";
        AppendStatusSegment(line, GroupCount(root.indexedFiles) + L" 个文件");
        if (root.offline) {
            AppendStatusSegment(line, L"离线");
        }
        return line;
    }

    // The left half of the band: the selected folder only.  The path leads because a person
    // recognises a directory by its name, and every later segment is a state word.
    inline std::wstring RootStatsLine(RootStatsInput const& root, bool indexingPaused)
    {
        std::wstring line = root.path;
        AppendStatusSegment(line, root.enabled ? L"已启用" : L"此位置已暂停");
        AppendStatusSegment(line, L"已索引 " + GroupCount(root.indexedFiles) + L" 个文件");
        AppendStatusSegment(line, root.watcherAlive ? L"实时监听运行中" : L"实时监听未运行");
        if (root.needsReconcile) {
            AppendStatusSegment(line, L"有外部变更待整理");
        }
        if (root.offline) {
            AppendStatusSegment(line, L"源当前离线");
        }
        if (root.permissionDeniedSkips != 0ull) {
            AppendStatusSegment(line, L"无权限跳过 " + GroupCount(root.permissionDeniedSkips));
        }
        if (indexingPaused) {
            AppendStatusSegment(line, L"后台索引已暂停");
        }
        return line;
    }

    // Nothing selected is a state of the band, not an error, so it says what unlocks the detail.
    inline std::wstring RootStatsHintLine()
    {
        return L"选中一个扫描位置即可查看该目录的扫描与索引情况";
    }

    // The fixed right half: one sentence for the whole index, then the counters behind it.  A daemon
    // that is not answering owns the line on its own, because every counter beside it would be the
    // last answer from before it went quiet, which is exactly the kind of statement this band is not
    // allowed to make.
    inline std::wstring IndexTotalsLine(IndexTotalsInput const& totals)
    {
        if (totals.daemonUnavailable) {
            return L"后台未响应，索引状态未知";
        }
        std::wstring line;
        if (totals.rootCount == 0ull) {
            line = L"尚未配置扫描位置";
        }
        else if (totals.paused) {
            line = L"索引已暂停";
        }
        else if (totals.pendingChanges != 0ull || totals.heavyPending != 0ull) {
            line = L"正在后台索引";
        }
        else if (totals.contentDocs < totals.objectDocs) {
            line = L"内容索引仍在完善";
        }
        else {
            line = L"索引已就绪";
        }
        AppendStatusSegment(line, L"全部 " + std::to_wstring(totals.rootCount) + L" 个位置");
        AppendStatusSegment(line, L"文件 " + GroupCount(totals.indexedFiles));
        AppendStatusSegment(line, L"内容 " + GroupCount(totals.contentDocs));
        if (totals.pendingChanges != 0ull) {
            AppendStatusSegment(line, L"待处理 " + GroupCount(totals.pendingChanges));
        }
        if (totals.heavyPending != 0ull) {
            AppendStatusSegment(line, L"深度待处理 " + GroupCount(totals.heavyPending));
        }
        return line;
    }
}
