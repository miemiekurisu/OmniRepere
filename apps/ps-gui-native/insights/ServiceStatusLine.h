#pragma once

// The status strip under the scan-position tab: one line that answers "is the index service
// alive, and how far has it got", plus the label of the service button.  Everything here is
// pure and free of WinUI types so LogicProbe can drive it without a window; the renderer in
// SettingsWindow.cpp only assigns the results to XAML elements.
#include "insights/IndexStats.h"

#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>

namespace omni::insights
{
    // Longest grouped decimal for a u64: "18,446,744,073,709,551,615" is 20 digits and
    // 6 separators.
    inline constexpr std::size_t MaxCountChars = 26;

    // Grouped decimal, so a million-file corpus reads as "1,000,000" rather than a wall
    // of digits.
    inline std::wstring CountText(std::uint64_t value)
    {
        const std::wstring digits = std::to_wstring(value);
        std::wstring grouped;
        grouped.reserve(digits.size() + digits.size() / 3);
        for (std::size_t index = 0; index < digits.size(); ++index) {
            if (index != 0 && (digits.size() - index) % 3 == 0) {
                grouped += L',';
            }
            grouped += digits[index];
        }
        return grouped;
    }

    // Percentage with no overflow window.  `indexed * 100` would wrap for any counter
    // above u64::MAX / 100, so the ratio is taken first; it cannot exceed 1 by
    // construction, and the two early exits cover total == 0 and a saturated numerator.
    inline unsigned long long ProgressPercent(std::uint64_t indexed, std::uint64_t total)
    {
        if (total == 0 || indexed >= total) {
            return 100;
        }
        const long double ratio = static_cast<long double>(indexed)
            / static_cast<long double>(total);
        const long double scaled = ratio * 100.0L;
        if (scaled <= 0.0L) {
            return 0;
        }
        return scaled >= 100.0L ? 100 : static_cast<unsigned long long>(scaled);
    }

    // The progress line.
    //
    // `expectedFiles` is the honest census denominator (`visited + skipped`) the backend
    // publishes after a complete scan.  Completion is measured on the same numerator: a
    // skipped file is finished work, not a missing one.
    inline std::wstring ServiceProgressLine(
        bool connected,
        bool counts,
        std::uint64_t indexedFiles,
        std::uint64_t expectedFiles,
        std::uint64_t skippedFiles,
        std::uint64_t pendingChanges,
        std::uint64_t heavyPending,
        std::uint64_t heavyInFlight,
        bool heavyPendingSaturated,
        bool heavyEnabled,
        bool paused)
    {
        if (!connected) {
            return L"后台索引服务未连接";
        }
        if (!counts) {
            // IndexStatus is the only source for the counts.  Saying so beats rendering
            // the zeros of an empty snapshot, which would read as "0 files, all done".
            return L"索引状态暂不可读";
        }
        // SaturatingAdd comes from insights/IndexStats.h; a peer that lies must not wrap
        // the line into "fewer files than exist".
        const std::uint64_t indexed = indexedFiles;
        const std::uint64_t completed = SaturatingAdd(indexed, skippedFiles);

        std::wstring progress;
        if (expectedFiles == 0) {
            // No census has landed yet.  Claiming a denominator from `indexed + pending`
            // would report "100%" while the tree is still being walked.
            progress = L"已索引 " + CountText(indexed);
        }
        else {
            progress = L"共 " + CountText(expectedFiles) + L" 个文件 · 已索引 "
                + CountText(indexed);
        }
        if (skippedFiles > 0) {
            progress += L" · 跳过 " + CountText(skippedFiles);
        }
        if (expectedFiles == 0) {
            progress += L" · 正在扫描";
        }
        else {
            // The census denominator only describes filesystem work.  A deep
            // analysis backlog is not part of that fraction, so 100% may only
            // appear once every lane is converged; until then the honest
            // reading is "at most 99%".  KI-2026-11-01-01.
            const bool converged = completed >= expectedFiles
                && pendingChanges == 0
                && heavyPending == 0
                && heavyInFlight == 0
                && !heavyPendingSaturated;
            const std::uint64_t counted = completed < expectedFiles ? completed : expectedFiles;
            unsigned long long percent = ProgressPercent(counted, expectedFiles);
            if (!converged && percent >= 100) {
                percent = 99;
            }
            progress += L" · 进度 " + std::to_wstring(percent) + L"%";
            if (pendingChanges > 0) {
                progress += L" · 待处理 " + CountText(pendingChanges);
            }
            if (converged) {
                progress += L" · 已完成";
            }
        }
        // Backlog evidence is useful even before a census has landed: a scan
        // can be running while the heavy lane is already grinding, or stuck
        // with the lane disabled.  Kept outside the denominator branch so the
        // line never hides outstanding deep-analysis work.
        if (heavyPending > 0) {
            // A saturated census is a lower bound, never an exact depth
            // (KI-2026-11-01-02).  Keep the ">=" visible so a truncated
            // backlog is not mistaken for the whole queue.
            progress += L" · 重型任务 "
                + (heavyPendingSaturated ? std::wstring{ L"≥" } : std::wstring{})
                + CountText(heavyPending);
            if (!heavyEnabled) {
                // Nothing will drain this backlog while the lane is off;
                // say so instead of implying progress that cannot happen.
                progress += L"（未启用）";
            }
        }
        if (heavyInFlight > 0) {
            progress += L" · 进行中 " + CountText(heavyInFlight);
        }
        if (paused) {
            progress += L" · 已暂停";
        }
        return progress;
    }

    // One button, two meanings.  A busy worker's label wins over the lamp so a second
    // click cannot race the action that is already running.
    inline std::wstring ServiceControlText(
        bool connected, bool busy, std::wstring const& busyText)
    {
        if (busy) {
            return busyText.empty() ? std::wstring{ L"处理中…" } : busyText;
        }
        return connected ? std::wstring{ L"关闭服务" } : std::wstring{ L"启动服务" };
    }
}
