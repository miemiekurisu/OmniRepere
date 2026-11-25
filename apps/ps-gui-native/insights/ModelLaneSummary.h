#pragma once
// Summary line for the Settings > 模型与推理 six-lane panel.
//
// The panel paints one lamp per lane plus a single tally above it.  That tally
// must agree with the lamps, so it is derived from the same `ready`/`enabled`
// bytes the lamps read.  Keeping the derivation here, free of WinUI and IPC,
// lets LogicProbe pin the wording and the denominator without a window or a
// daemon; the renderer passes its own lane range.
//
// Vocabulary pinned with the panel help text:
//   green  lane.ready
//   red    lane.enabled && !lane.ready
//   grey   !lane.enabled (the user switched it off, not a missing artifact)
#include <cstddef>
#include <string>

namespace omni::insights
{
    struct ModelLaneTally
    {
        std::size_t total{};
        std::size_t ready{};
        std::size_t enabled{};
        std::size_t notReady{};
    };

    // `lanes` is any range whose elements expose `ready` and `enabled`.  A
    // disabled lane is never counted as ready even if its bytes happen to be
    // resident: the user asked for it to be absent, and the summary must not
    // claim coverage the user turned off.
    template <typename LaneRange>
    inline ModelLaneTally TallyModelLanes(LaneRange const& lanes)
    {
        ModelLaneTally tally;
        for (auto const& lane : lanes) {
            ++tally.total;
            if (!lane.enabled) {
                continue;
            }
            ++tally.enabled;
            if (lane.ready) {
                ++tally.ready;
            }
            else {
                ++tally.notReady;
            }
        }
        return tally;
    }

    // The denominator is the answer's own length, never a constant that a
    // catalog change could leave pointing at the wrong lane count.
    template <typename LaneRange>
    inline std::wstring FormatModelLaneSummary(LaneRange const& lanes)
    {
        const ModelLaneTally tally = TallyModelLanes(lanes);
        if (tally.total == 0) {
            return L"尚未刷新模型状态";
        }
        std::wstring summary = L"就绪 " + std::to_wstring(tally.ready) + L"/"
            + std::to_wstring(tally.total);
        if (tally.notReady != 0) {
            summary += L" · 未就绪 " + std::to_wstring(tally.notReady);
        }
        if (tally.enabled != tally.total) {
            summary += L" · 未启用 " + std::to_wstring(tally.total - tally.enabled);
        }
        return summary;
    }
}
