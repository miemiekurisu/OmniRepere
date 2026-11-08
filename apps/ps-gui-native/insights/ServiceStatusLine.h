#pragma once

// The status strip under the scan-position tab: two independent progress lines (light
// census/index work and heavy deep analysis), plus the label of the service button.
// Everything here is pure and free of WinUI types so LogicProbe can drive it without a
// window; the renderer in SettingsWindow.cpp only assigns the results to XAML elements.
#include "insights/IndexStats.h"

#include <cstddef>
#include <cstdint>
#include <limits>
#include <optional>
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

    // A count that the peer has clamped at u64::MAX is a lower bound, never an
    // exact number.  The marker is part of the text so a truncated queue cannot
    // read as a settled total (KI-2026-11-01-02).
    inline std::wstring BoundCountText(std::uint64_t value, bool saturated)
    {
        return saturated ? L"≥ " + CountText(value) : CountText(value);
    }

    // The percentage a lane may show as a bar.  It is the same value the text
    // line renders, from the same inputs and the same 99% cap, so the bar and
    // the sentence can never disagree.  `nullopt` means "no honest fraction":
    // the service is down, the counters are unreadable, the census has not
    // landed, or the peer saturated a counter.  The renderer hides the bar in
    // that case instead of drawing a made-up number.
    inline std::optional<unsigned long long> ServiceLightProgressPercent(
        bool connected,
        bool counts,
        std::uint64_t indexedFiles,
        std::uint64_t expectedFiles,
        std::uint64_t skippedFiles,
        std::uint64_t pendingChanges,
        bool censusPending = false,
        bool censusSettled = true)
    {
        if (!connected || !counts || !censusSettled || expectedFiles == 0) {
            return std::nullopt;
        }
        const std::uint64_t completed = SaturatingAdd(indexedFiles, skippedFiles);
        const bool converged = completed >= expectedFiles
            && pendingChanges == 0 && !censusPending;
        const std::uint64_t counted = completed < expectedFiles ? completed : expectedFiles;
        unsigned long long percent = ProgressPercent(counted, expectedFiles);
        if (!converged && percent >= 100) {
            percent = 99;
        }
        return percent;
    }

    // Heavy lane fraction: `done / (done + pending)`, again capped at 99 while
    // any row is still outstanding.  A saturated census has no direction, so
    // it yields no bar at all (KI-2026-11-01-02).
    inline std::optional<unsigned long long> ServiceHeavyProgressPercent(
        bool connected,
        bool counts,
        std::uint64_t heavyDone,
        std::uint64_t heavyPending,
        std::uint64_t heavyInFlight,
        bool heavyPendingSaturated,
        bool heavyDoneSaturated)
    {
        if (!connected || !counts || heavyPendingSaturated || heavyDoneSaturated) {
            return std::nullopt;
        }
        const std::uint64_t total = SaturatingAdd(heavyDone, heavyPending);
        if (total == 0) {
            return std::nullopt;
        }
        const bool complete = heavyPending == 0 && heavyInFlight == 0;
        const std::uint64_t counted = heavyDone < total ? heavyDone : total;
        unsigned long long percent = ProgressPercent(counted, total);
        if (!complete && percent >= 100) {
            percent = 99;
        }
        return percent;
    }

    // Light-task progress: the filesystem census and the indexing of that
    // census.  It owns the file denominator; the heavy lane owns its own object
    // denominator, so neither backlog may cap the other (KI-2026-11-08).
    //
    // `expectedFiles` is the honest census denominator (`visited + skipped`)
    // the backend publishes after a complete scan.  Completion is measured on
    // the same numerator: a skipped file is finished work, not a missing one.
    // `censusPending` is true while at least one enabled root still reports
    // `needsReconcile`; its published denominator then belongs to the previous
    // walk, so the line may show a percentage but must never claim completion.
    //
    // `censusSettled` is false while any enabled root has not published a
    // census yet.  The engine registers roots asynchronously and reports the
    // live counters of an unregistered root as zeros, so summing such a frame
    // yields a denominator that covers only part of the tree.  A partial sum
    // must never be divided: the line then reports progress without a
    // percentage and without a fabricated total (KI-2026-11-08 startup frame).
    inline std::wstring ServiceLightProgressLine(
        bool connected,
        bool counts,
        std::uint64_t indexedFiles,
        std::uint64_t expectedFiles,
        std::uint64_t skippedFiles,
        std::uint64_t pendingChanges,
        bool paused,
        bool censusPending = false,
        bool censusSettled = true)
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
        const std::uint64_t completed = SaturatingAdd(indexedFiles, skippedFiles);
        // Light work converges when the census is fully walked, no queued
        // change is left to apply, and no root is asking to be re-walked.
        // Heavy backlog is deliberately absent from this predicate: it is
        // reported on its own line.
        const bool denominatorKnown = censusSettled && expectedFiles != 0;
        const bool converged = denominatorKnown && completed >= expectedFiles
            && pendingChanges == 0 && !censusPending;
        const std::optional<unsigned long long> lanePercent = ServiceLightProgressPercent(
            connected, counts, indexedFiles, expectedFiles, skippedFiles, pendingChanges,
            censusPending, censusSettled);

        std::wstring progress;
        if (!denominatorKnown) {
            // No census has landed yet.  Claiming a denominator from `indexed + pending`
            // would report "100%" while the tree is still being walked.
            progress = L"轻任务 · 正在扫描 · 已索引 " + CountText(indexedFiles);
        }
        else {
            // The lane label and its own percentage lead the line.  Light and
            // heavy work have independent denominators, so neither percentage
            // may read as the progress of the whole index (KI-2026-11-08).
            progress = L"轻任务进度 " + std::to_wstring(lanePercent.value_or(0)) + L"% · 共 "
                + CountText(expectedFiles) + L" 个文件 · 已索引 " + CountText(indexedFiles);
        }
        if (skippedFiles > 0) {
            progress += L" · 跳过 " + CountText(skippedFiles);
        }
        if (censusPending && denominatorKnown) {
            // The counters may already line up with the previous census.  Say the
            // tree is still being walked instead of letting the arithmetic win.
            progress += L" · 正在扫描";
        }
        if (denominatorKnown) {
            if (paused) {
                progress += L" · 已暂停";
            }
            if (converged) {
                progress += L" · 轻任务已完成";
            }
        }
        else if (paused) {
            progress += L" · 已暂停";
        }
        if (pendingChanges > 0) {
            progress += L" · 待处理 " + CountText(pendingChanges);
        }
        return progress;
    }

    // Heavy-task progress: deep analysis over the source set.  The denominator
    // is `done + pending`; a finished job drops its durable pending row as it
    // writes the completion marker, so the two ranges are disjoint and
    // `heavyInFlight` must NOT be added again (its row is still pending).
    //
    // Returns an empty string when the status is unreadable: the light line
    // already owns the "service unavailable" wording, and an empty line is
    // collapsed by the renderer instead of repeating the failure twice.
    inline std::wstring ServiceHeavyProgressLine(
        bool connected,
        bool counts,
        std::uint64_t heavyDone,
        std::uint64_t heavyPending,
        std::uint64_t heavyInFlight,
        bool heavyPendingSaturated,
        bool heavyDoneSaturated,
        bool heavyEnabled)
    {
        if (!connected || !counts) {
            return std::wstring{};
        }
        const std::uint64_t total = SaturatingAdd(heavyDone, heavyPending);
        if (total == 0 && heavyInFlight == 0) {
            return heavyEnabled ? std::wstring{ L"重任务 · 暂无任务" }
                                : std::wstring{ L"重任务 · 未启用" };
        }
        if (total == 0) {
            // The peer claims work in flight without a durable row.  Report what
            // is observable and do not invent a denominator.
            std::wstring progress = L"重任务 · 进行中 " + CountText(heavyInFlight);
            if (!heavyEnabled) {
                progress += L"（未启用）";
            }
            return progress;
        }

        // A saturated counter is a lower bound, never an exact depth
        // (KI-2026-11-01-02).  A percentage computed from a lower-bound
        // denominator is an upper bound of the real progress, and with a
        // saturated numerator it has no direction at all, so neither case is
        // rendered as a plain percentage.
        const bool totalSaturated = heavyPendingSaturated || heavyDoneSaturated;
        const bool complete = heavyPending == 0 && heavyInFlight == 0;
        const std::optional<unsigned long long> lanePercent = ServiceHeavyProgressPercent(
            connected, counts, heavyDone, heavyPending, heavyInFlight,
            heavyPendingSaturated, heavyDoneSaturated);
        std::wstring progress = L"重任务";
        if (totalSaturated) {
            progress += heavyDoneSaturated ? L" · 计数饱和" : L" · 深度截断";
        }
        else {
            progress += L"进度 " + std::to_wstring(lanePercent.value_or(0)) + L"%";
        }
        progress += L" · 已完成 " + BoundCountText(heavyDone, heavyDoneSaturated)
            + L" / 共 " + BoundCountText(total, totalSaturated);
        if (heavyPending > 0) {
            progress += L" · 未完成 " + BoundCountText(heavyPending, heavyPendingSaturated);
        }
        if (heavyInFlight > 0) {
            progress += L" · 进行中 " + CountText(heavyInFlight);
        }
        if (!heavyEnabled && heavyPending > 0) {
            // Nothing will drain this backlog while the lane is off; say so
            // instead of implying progress that cannot happen.
            progress += L"（未启用）";
        }
        if (complete) {
            progress += L" · 重任务已完成";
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
