#include "pch.h"
#include "tests/LogicProbe.h"
#include "insights/Actions.h"
#include "insights/AnalysisPrompt.h"
#include "insights/Appearance.h"
#include "insights/BoundedActionQueue.h"
#include "insights/DuplicateFileActions.h"
#include "insights/DuplicateExpansionCensus.h"
#include "insights/DuplicateExpansionCache.h"
#include "insights/SimilarGroupCache.h"
#include "insights/DuplicatePresentation.h"
#include "insights/PendingBatchPolicy.h"
#include "insights/FileOperations.h"
#include "insights/History.h"
#include "insights/IndexStats.h"
#include "insights/Hotkey.h"
#include "insights/Insights.h"
#include "insights/KeyState.h"
#include "insights/KindGlyph.h"
#include "insights/ModelDownload.h"
#include "insights/ModelLaneSummary.h"
#include "insights/MediaToolsFolder.h"
#include "insights/LaunchStatus.h"
#include "insights/Onboarding.h"
#include "insights/Marquee.h"
#include "insights/LauncherGeometry.h"
#include "insights/LauncherLayout.h"
#include "insights/LauncherSession.h"
#include "insights/Preferences.h"
#include "insights/ServiceStatusLine.h"
#include "insights/PreviewCache.h"
#include "insights/PreviewDecode.h"
#include "insights/PdfPageRender.h"
#include "insights/ResultContextMenu.h"
#include "insights/ResultDedupe.h"
#include "insights/SearchMatchHighlight.h"
#include "insights/ResultRowNavigation.h"
#include "insights/RenderPacing.h"
#include "insights/TypeFilter.h"
#include "insights/VlmRuntimeSettings.h"
#include "insights/Workspace.h"
#include "ipc/ProtocolContract.h"
#include "ipc/SearchClient.h"
#include "ipc/SearchCancellation.h"
#include "ipc/WireFormat.h"
#include "platform/MonitorDpi.h"
#include "platform/NetworkPath.h"
#include "platform/StartupRegistration.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <cmath>
#include <chrono>
#include <deque>
#include <stdexcept>
#include <cstdint>
#include <fstream>
#include <functional>
#include <map>
#include <mutex>
#include <random>
#include <atomic>
#include <thread>
#include <limits>
#include <set>
#include <span>
#include <vector>

// ASCII-only labels: the result file is parsed by a harness, not read by a person.
namespace
{
    using namespace omni::insights;
    namespace insights = omni::insights;
    using omni::ipc::GroupSample;
    using omni::ipc::RootInfo;
    using omni::ipc::SceneHit;
    using omni::ipc::SearchResult;
    using omni::ipc::wire::ByteReader;
    using omni::ipc::wire::ByteWriter;
    using omni::ipc::wire::DecodeEvidence;
    using omni::ipc::wire::DecodeContentGroupPayload;
    using omni::ipc::wire::DecodeHitListPayload;
    using omni::ipc::wire::MaxWireStringBytes;

    std::wstring g_out;
    unsigned int g_passed = 0;
    unsigned int g_failed = 0;

    void Check(bool condition, wchar_t const* label,
        std::wstring const& detail = std::wstring{});

    void CheckCount(std::size_t actual, std::size_t expected, wchar_t const* label);

    std::string ToUtf8(std::wstring const& text)
    {
        if (text.empty()) {
            return std::string{};
        }
        const int needed = WideCharToMultiByte(CP_UTF8, 0, text.c_str(),
            static_cast<int>(text.size()), nullptr, 0, nullptr, nullptr);
        if (needed <= 0) {
            return std::string{};
        }
        std::vector<char> buffer(static_cast<size_t>(needed), 0);
        WideCharToMultiByte(CP_UTF8, 0, text.c_str(), static_cast<int>(text.size()),
            buffer.data(), needed, nullptr, nullptr);
        return std::string{ buffer.data(), static_cast<size_t>(needed) };
    }

    void TestSearchCancellationLogic()
    {
        constexpr std::size_t maxPendingCancels = 3u;
        std::deque<std::uint64_t> cancels;
        Check(!omni::ipc::QueueSupersededSearchCancel(cancels, false, 7u, maxPendingCancels),
            L"searchcancel.inactive_request_is_not_queued");
        Check(cancels.empty(), L"searchcancel.inactive_request_leaves_queue_empty");
        Check(!omni::ipc::QueueSupersededSearchCancel(cancels, true, 0u, maxPendingCancels),
            L"searchcancel.zero_request_id_is_not_queued");
        Check(cancels.empty(), L"searchcancel.zero_request_id_leaves_queue_empty");
        Check(omni::ipc::QueueSupersededSearchCancel(cancels, true, 7u, maxPendingCancels),
            L"searchcancel.first_request_is_queued");
        Check(omni::ipc::QueueSupersededSearchCancel(cancels, true, 8u, maxPendingCancels),
            L"searchcancel.second_request_is_queued");
        Check(omni::ipc::QueueSupersededSearchCancel(cancels, true, 9u, maxPendingCancels),
            L"searchcancel.third_request_is_queued");
        Check(cancels.size() == maxPendingCancels && cancels.front() == 7u && cancels.back() == 9u,
            L"searchcancel.queue_preserves_order_at_cap");
        Check(!omni::ipc::QueueSupersededSearchCancel(cancels, true, 10u, maxPendingCancels),
            L"searchcancel.request_above_cap_is_refused");
        Check(cancels.size() == maxPendingCancels, L"searchcancel.cap_prevents_queue_growth");
        cancels.clear();
        Check(!omni::ipc::QueueSupersededSearchCancel(cancels, true, 11u, 0u),
            L"searchcancel.zero_cap_refuses_request");
        Check(cancels.empty(), L"searchcancel.zero_cap_leaves_queue_empty");
    }

    void TestPreferencesLogic()
    {
        Check(insights::DefaultInvokeSelectAll,
            L"preferences.invoke_select_all_default_keeps_query");
        Check(insights::ToggleFromSetting(L"", insights::DefaultInvokeSelectAll),
            L"preferences.invoke_select_all_unset_keeps_query");
        CheckCount(insights::DefaultHoverDelayMs, 1000u, L"preferences.hover_delay_default");
        CheckCount(insights::MinimumHoverDelayMs, 500u, L"preferences.hover_delay_minimum");
        CheckCount(insights::MaximumHoverDelayMs, 3000u, L"preferences.hover_delay_maximum");
        CheckCount(insights::HoverDelayOptions.size(), 5u, L"preferences.hover_delay_option_count");
        Check(insights::HoverDelayOptions.front() == insights::MinimumHoverDelayMs
            && insights::HoverDelayOptions.back() == insights::MaximumHoverDelayMs,
            L"preferences.hover_delay_option_bounds");

        CheckCount(insights::HoverDelayFromSetting(L"", L""), 1000u,
            L"preferences.hover_delay_unset_falls_back");
        CheckCount(insights::HoverDelayFromSetting(L"", L"1"), 1000u,
            L"preferences.hover_delay_legacy_on_falls_back");
        CheckCount(insights::HoverDelayFromSetting(L"", L"0"), 0u,
            L"preferences.hover_delay_legacy_off_is_disabled");
        CheckCount(insights::HoverDelayFromSetting(L"   ", L""), 1000u,
            L"preferences.hover_delay_whitespace_falls_back");
        CheckCount(insights::HoverDelayFromSetting(L"   ", L"1"), 1000u,
            L"preferences.hover_delay_whitespace_legacy_on_falls_back");
        CheckCount(insights::HoverDelayFromSetting(L"0", L""), 0u,
            L"preferences.hover_delay_zero_is_disabled");
        CheckCount(insights::HoverDelayFromSetting(L"499", L""), 500u,
            L"preferences.hover_delay_below_minimum_clamps");
        CheckCount(insights::HoverDelayFromSetting(L"500", L""), 500u,
            L"preferences.hover_delay_minimum_is_exact");
        CheckCount(insights::HoverDelayFromSetting(L"3000", L""), 3000u,
            L"preferences.hover_delay_maximum_is_exact");
        CheckCount(insights::HoverDelayFromSetting(L"3001", L""), 3000u,
            L"preferences.hover_delay_above_maximum_clamps");
        CheckCount(insights::HoverDelayFromSetting(
            std::wstring(insights::MaxPreferenceSettingChars, L'9'), L""),
            insights::MaximumHoverDelayMs, L"preferences.hover_delay_maximum_length_is_bounded");
        CheckCount(insights::HoverDelayFromSetting(
            std::wstring(insights::MaxPreferenceSettingChars + 1u, L'9'), L""),
            insights::DefaultHoverDelayMs, L"preferences.hover_delay_too_long_falls_back");
        CheckCount(insights::HoverDelayFromSetting(L"  OFF  ", L""), 0u,
            L"preferences.hover_delay_disabled_text_is_normalized");
        CheckCount(insights::HoverDelayFromSetting(L"1000ms", L""), 1000u,
            L"preferences.hover_delay_invalid_suffix_falls_back");

        Check(insights::HoverDelayOptionIndex(499u) == 0u,
            L"preferences.hover_delay_index_below_minimum_maps_to_first");
        Check(insights::HoverDelayOptionIndex(500u) == 0u,
            L"preferences.hover_delay_index_minimum_maps_to_first");
        Check(insights::HoverDelayOptionIndex(1500u) == 2u,
            L"preferences.hover_delay_index_boundary_maps_to_option");
        Check(insights::HoverDelayOptionIndex(3000u) == 4u,
            L"preferences.hover_delay_index_maximum_maps_to_last");
        Check(insights::HoverDelayOptionValue(0u) == 500u,
            L"preferences.hover_delay_value_minimum_is_menu_value");
        Check(insights::HoverDelayOptionValue(4u) == 3000u,
            L"preferences.hover_delay_value_maximum_is_menu_value");
        Check(insights::HoverDelayOptionValue(5u) == 1000u,
            L"preferences.hover_delay_value_after_boundary_falls_back");
        Check(insights::HoverDelayOptionValue(std::numeric_limits<std::uint32_t>::max()) == 1000u,
            L"preferences.hover_delay_value_index_max_falls_back");

        Check(insights::ReducedMotionFromPreference(L"") == false,
            L"preferences.reduced_motion_unset_is_off");
        Check(insights::ReducedMotionFromPreference(L"1") == true,
            L"preferences.reduced_motion_on_is_explicit");
        Check(insights::ReducedMotionFromPreference(L"0") == false,
            L"preferences.reduced_motion_off_is_explicit");
        Check(insights::SearchFuzzyFromPreference(L"") == true,
            L"preferences.fuzzy_unset_falls_back");
        Check(insights::SearchFuzzyFromPreference(L"0") == false,
            L"preferences.fuzzy_off_is_explicit");
        Check(insights::SearchSemanticFromPreference(L"0") == false,
            L"preferences.semantic_off_is_explicit");
        Check(insights::SearchSemanticFromPreference(L"2") == true,
            L"preferences.semantic_invalid_falls_back");
        Check(insights::ToggleFromSetting(std::wstring(insights::MaxPreferenceSettingChars, L'1'), false) == false,
            L"preferences.toggle_maximum_length_is_bounded");
        Check(insights::ToggleFromSetting(std::wstring(insights::MaxPreferenceSettingChars + 1u, L'1'), true) == true,
            L"preferences.toggle_too_long_falls_back");
        Check(insights::ToggleSettingValue(true) == L"1", L"preferences.toggle_value_on");
        Check(insights::ToggleSettingValue(false) == L"0", L"preferences.toggle_value_off");

        // Guide 10.4 preview hover delay.  Its "off" value is a first-class choice rather than a
        // legacy fallback, so the whole ladder -- unset, every off-word, zero, the floor, the
        // ceiling, past the ceiling, junk, and the length bound -- is pinned on both sides.
        CheckCount(insights::DefaultPreviewHoverDelayMs, 150u, L"preferences.preview_hover_default");
        CheckCount(insights::MinimumPreviewHoverDelayMs, 100u, L"preferences.preview_hover_minimum");
        CheckCount(insights::MaximumPreviewHoverDelayMs, 5000u, L"preferences.preview_hover_maximum");
        CheckCount(insights::PreviewHoverDelayOptions.size(), 4u,
            L"preferences.preview_hover_option_count");
        Check(insights::PreviewHoverDelayOptions.front() == insights::DefaultPreviewHoverDelayMs,
            L"preferences.preview_hover_first_option_is_the_default");
        Check(insights::PreviewHoverDelayOptions.back() <= insights::MaximumPreviewHoverDelayMs,
            L"preferences.preview_hover_options_fit_the_ceiling");
        Check(insights::PreviewHoverDelayFromSetting(L"")
            == insights::DefaultPreviewHoverDelayMs, L"preferences.preview_hover_unset_falls_back");
        Check(insights::PreviewHoverDelayFromSetting(L"   ")
            == insights::DefaultPreviewHoverDelayMs, L"preferences.preview_hover_blank_falls_back");
        Check(insights::PreviewHoverDelayFromSetting(L"off") == 0u,
            L"preferences.preview_hover_off_is_disabled");
        Check(insights::PreviewHoverDelayFromSetting(L"OFF") == 0u,
            L"preferences.preview_hover_off_is_case_insensitive");
        Check(insights::PreviewHoverDelayFromSetting(L" off ") == 0u,
            L"preferences.preview_hover_off_ignores_spaces");
        Check(insights::PreviewHoverDelayFromSetting(L"none") == 0u,
            L"preferences.preview_hover_none_is_disabled");
        Check(insights::PreviewHoverDelayFromSetting(L"no") == 0u,
            L"preferences.preview_hover_no_is_disabled");
        Check(insights::PreviewHoverDelayFromSetting(L"false") == 0u,
            L"preferences.preview_hover_false_is_disabled");
        Check(insights::PreviewHoverDelayFromSetting(L"0") == 0u,
            L"preferences.preview_hover_zero_is_disabled");
        Check(insights::PreviewHoverDelayFromSetting(L"99") == insights::MinimumPreviewHoverDelayMs,
            L"preferences.preview_hover_below_floor_clamps");
        Check(insights::PreviewHoverDelayFromSetting(L"100") == 100u,
            L"preferences.preview_hover_floor_is_exact");
        Check(insights::PreviewHoverDelayFromSetting(L"101") == 101u,
            L"preferences.preview_hover_above_floor_is_exact");
        Check(insights::PreviewHoverDelayFromSetting(L"5000") == 5000u,
            L"preferences.preview_hover_ceiling_is_exact");
        Check(insights::PreviewHoverDelayFromSetting(L"5001") == 5000u,
            L"preferences.preview_hover_above_ceiling_clamps");
        Check(insights::PreviewHoverDelayFromSetting(L"99999999999999999999") == 5000u,
            L"preferences.preview_hover_saturates_instead_of_wrapping");
        Check(insights::PreviewHoverDelayFromSetting(
            std::wstring(insights::MaxPreferenceSettingChars, L'9')) == 5000u,
            L"preferences.preview_hover_maximum_length_parses");
        Check(insights::PreviewHoverDelayFromSetting(
            std::wstring(insights::MaxPreferenceSettingChars + 1u, L'9'))
            == insights::DefaultPreviewHoverDelayMs,
            L"preferences.preview_hover_too_long_falls_back");
        Check(insights::PreviewHoverDelayFromSetting(L"300ms")
            == insights::DefaultPreviewHoverDelayMs, L"preferences.preview_hover_suffix_falls_back");
        Check(insights::PreviewHoverDelayFromSetting(L"-1")
            == insights::DefaultPreviewHoverDelayMs, L"preferences.preview_hover_negative_falls_back");
        Check(insights::PreviewHoverDelayFromSetting(L" 3 0 0 ") == 300u,
            L"preferences.preview_hover_ignores_inner_spaces");
        // Picker index 0 is "off", so the ladder is one longer than the option table.
        CheckCount(insights::PreviewHoverDelayOptionValue(0u), 0u,
            L"preferences.preview_hover_option_zero_is_off");
        CheckCount(insights::PreviewHoverDelayOptionValue(1u), 150u,
            L"preferences.preview_hover_option_one_is_the_default");
        CheckCount(insights::PreviewHoverDelayOptionValue(2u), 300u,
            L"preferences.preview_hover_option_two_is_exact");
        CheckCount(insights::PreviewHoverDelayOptionValue(3u), 500u,
            L"preferences.preview_hover_option_three_is_exact");
        CheckCount(insights::PreviewHoverDelayOptionValue(4u), 1000u,
            L"preferences.preview_hover_option_last_is_exact");
        CheckCount(insights::PreviewHoverDelayOptionValue(5u),
            insights::DefaultPreviewHoverDelayMs, L"preferences.preview_hover_option_past_last_falls_back");
        CheckCount(insights::PreviewHoverDelayOptionValue(std::numeric_limits<std::uint32_t>::max()),
            insights::DefaultPreviewHoverDelayMs, L"preferences.preview_hover_option_huge_falls_back");
        // The reverse map rounds up: a shorter hover delay than the user asked for is the failure
        // mode guide 12 actually cares about.
        CheckCount(insights::PreviewHoverDelayOptionIndex(0u), 0u,
            L"preferences.preview_hover_index_zero_stays_off");
        CheckCount(insights::PreviewHoverDelayOptionIndex(1u), 1u,
            L"preferences.preview_hover_index_smallest_rounds_up");
        CheckCount(insights::PreviewHoverDelayOptionIndex(149u), 1u,
            L"preferences.preview_hover_index_below_option_rounds_up");
        CheckCount(insights::PreviewHoverDelayOptionIndex(150u), 1u,
            L"preferences.preview_hover_index_at_option_is_exact");
        CheckCount(insights::PreviewHoverDelayOptionIndex(151u), 2u,
            L"preferences.preview_hover_index_above_option_rounds_up");
        CheckCount(insights::PreviewHoverDelayOptionIndex(1000u), 4u,
            L"preferences.preview_hover_index_last_option");
        CheckCount(insights::PreviewHoverDelayOptionIndex(5000u), 4u,
            L"preferences.preview_hover_index_past_options_clamps");
        CheckCount(insights::PreviewHoverDelayOptionIndex(std::numeric_limits<std::uint32_t>::max()), 4u,
            L"preferences.preview_hover_index_huge_clamps");
        Check(insights::PreviewHoverDelaySettingValue(0) == L"off",
            L"preferences.preview_hover_setting_zero_is_off_text");
        Check(insights::PreviewHoverDelaySettingValue(300) == L"300",
            L"preferences.preview_hover_setting_number_is_plain");
        // The round trip the settings panel actually performs.
        for (std::uint32_t index = 0; index <= insights::PreviewHoverDelayOptions.size(); ++index) {
            const std::uint32_t delay = insights::PreviewHoverDelayOptionValue(index);
            const std::uint32_t stored = insights::PreviewHoverDelayFromSetting(
                insights::PreviewHoverDelaySettingValue(delay));
            Check(stored == delay && insights::PreviewHoverDelayOptionIndex(stored) == index,
                (std::wstring{ L"preferences.preview_hover_round_trip_" }
                    + std::to_wstring(index)).c_str());
        }

        CheckCount(insights::DefaultVideoAsrSeconds, 600u,
            L"preferences.video_asr_default");
        CheckCount(insights::MaximumVideoAsrSeconds, 3600u,
            L"preferences.video_asr_maximum");
        Check(!insights::ParseVideoAsrSeconds(L"").has_value(),
            L"preferences.video_asr_empty_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"   ").has_value(),
            L"preferences.video_asr_whitespace_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"abc").has_value(),
            L"preferences.video_asr_text_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"-1").has_value(),
            L"preferences.video_asr_negative_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"1.5").has_value(),
            L"preferences.video_asr_fraction_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"600 1").has_value(),
            L"preferences.video_asr_inner_space_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"3601").has_value(),
            L"preferences.video_asr_above_ceiling_is_rejected");
        Check(!insights::ParseVideoAsrSeconds(L"99999999999999999999").has_value(),
            L"preferences.video_asr_huge_is_rejected_without_wrapping");
        Check(!insights::ParseVideoAsrSeconds(
            std::wstring(insights::MaxPreferenceSettingChars + 1u, L'9')).has_value(),
            L"preferences.video_asr_too_long_is_rejected");
        Check(insights::ParseVideoAsrSeconds(L"0").value_or(1u) == 0u,
            L"preferences.video_asr_zero_is_exact");
        Check(insights::ParseVideoAsrSeconds(L"1").value_or(0u) == 1u,
            L"preferences.video_asr_minimum_positive_is_exact");
        Check(insights::ParseVideoAsrSeconds(L"600").value_or(0u) == 600u,
            L"preferences.video_asr_default_value_is_exact");
        Check(insights::ParseVideoAsrSeconds(L" 600 ").value_or(0u) == 600u,
            L"preferences.video_asr_surrounding_spaces_are_forgiven");
        Check(insights::ParseVideoAsrSeconds(L"3600").value_or(0u) == 3600u,
            L"preferences.video_asr_ceiling_is_exact");

        // The master switch is a pure projection of the five persisted lanes.  Each lane
        // must be able to turn it on alone, and the all-off tuple must turn it off.
        Check(!insights::AnyAnalysisLaneEnabled(false, false, false, 0, false),
            L"preferences.analysis_master_off_when_every_lane_is_off");
        Check(insights::AnyAnalysisLaneEnabled(true, false, false, 0, false),
            L"preferences.analysis_master_on_for_llm");
        Check(insights::AnyAnalysisLaneEnabled(false, true, false, 0, false),
            L"preferences.analysis_master_on_for_clip");
        Check(insights::AnyAnalysisLaneEnabled(false, false, true, 0, false),
            L"preferences.analysis_master_on_for_video_frames");
        Check(insights::AnyAnalysisLaneEnabled(false, false, false, 1, false),
            L"preferences.analysis_master_on_for_one_asr_second");
        Check(insights::AnyAnalysisLaneEnabled(false, false, false, 0, true),
            L"preferences.analysis_master_on_for_concepts");
        Check(!insights::AnyAnalysisLaneEnabled(false, false, false, 0, false),
            L"preferences.analysis_master_zero_asr_is_off");
        Check(insights::AnyAnalysisLaneEnabled(false, false, false,
                insights::MaximumVideoAsrSeconds, false),
            L"preferences.analysis_master_on_at_asr_ceiling");
        Check(insights::AnyAnalysisLaneEnabled(true, true, true,
                insights::MaximumVideoAsrSeconds, true),
            L"preferences.analysis_master_on_when_all_lanes_are_on");
        Check(!insights::AnyAnalysisLaneEnabled(false, false, false, 0, false),
            L"preferences.analysis_master_all_off_round_trip");
    }

    void Line(std::wstring const& text)
    {
        if (g_out.empty()) {
            return;
        }
        std::ofstream stream{ g_out, std::ios::app | std::ios::binary };
        if (stream) {
            stream << ToUtf8(text) << "\r\n";
        }
    }

    void Check(bool condition, wchar_t const* label, std::wstring const& detail)
    {
        if (condition) {
            ++g_passed;
            Line(std::wstring{ L"ok " } + label + (detail.empty() ? std::wstring{} : L" " + detail));
        }
        else {
            ++g_failed;
            Line(std::wstring{ L"FAIL " } + label + (detail.empty() ? std::wstring{} : L" " + detail));
        }
    }

    void CheckEq(std::wstring const& actual, wchar_t const* expected, wchar_t const* label)
    {
        Check(actual == expected, label, L"actual=" + actual);
    }

    void CheckEq(std::wstring const& actual, std::wstring const& expected, wchar_t const* label)
    {
        Check(actual == expected, label, L"actual=" + actual + L" expected=" + expected);
    }

    void CheckCount(std::size_t actual, std::size_t expected, wchar_t const* label)
    {
        Check(actual == expected, label,
            L"actual=" + std::to_wstring(actual) + L" expected=" + std::to_wstring(expected));
    }

    SearchResult MakeHit(std::wstring kind, std::wstring name, std::wstring path)
    {
        SearchResult hit;
        hit.kind = std::move(kind);
        hit.name = std::move(name);
        hit.path = std::move(path);
        return hit;
    }

    // The settings strip under the scan-position tab.  Every branch is exercised here so a
    // regression in the wording is caught by `--logic-probe --case all` instead of by looking
    // at the panel.
    void TestServiceStatusLine()
    {
        CheckCount(insights::MaxCountChars, 26u, L"statusline.max_count_chars");

        CheckCount(insights::CountText(0).size(), 1u, L"statusline.count_zero_length");
        Check(insights::CountText(0) == L"0", L"statusline.count_zero");
        Check(insights::CountText(999) == L"999", L"statusline.count_below_group");
        Check(insights::CountText(1000) == L"1,000", L"statusline.count_first_group");
        Check(insights::CountText(1234567) == L"1,234,567", L"statusline.count_two_groups");
        Check(insights::CountText(std::numeric_limits<std::uint64_t>::max())
            == L"18,446,744,073,709,551,615", L"statusline.count_u64_max");
        CheckCount(insights::CountText(std::numeric_limits<std::uint64_t>::max()).size(),
            insights::MaxCountChars, L"statusline.count_u64_max_fits_bound");

        CheckCount(insights::ProgressPercent(0u, 0u), 100u, L"statusline.percent_zero_total");
        CheckCount(insights::ProgressPercent(0u, 1u), 0u, L"statusline.percent_none_done");
        CheckCount(insights::ProgressPercent(1u, 2u), 50u, L"statusline.percent_half");
        CheckCount(insights::ProgressPercent(99u, 100u), 99u, L"statusline.percent_truncates");
        CheckCount(insights::ProgressPercent(100u, 100u), 100u, L"statusline.percent_complete");
        CheckCount(insights::ProgressPercent(101u, 100u), 100u,
            L"statusline.percent_numerator_above_total_clamps");
        CheckCount(insights::ProgressPercent(std::numeric_limits<std::uint64_t>::max(),
            std::numeric_limits<std::uint64_t>::max()), 100u,
            L"statusline.percent_u64_max_is_complete");

        CheckEq(insights::BoundCountText(725u, false), L"725",
            L"statusline.bound_count_exact");
        CheckEq(insights::BoundCountText(725u, true), L"≥ 725",
            L"statusline.bound_count_lower_bound");

        std::uint64_t total = 0;
        total = insights::SaturatingAdd(total, 1u);
        CheckCount(total, 1u, L"statusline.saturate_add_from_zero");
        total = insights::SaturatingAdd(total, std::numeric_limits<std::uint64_t>::max());
        Check(total == std::numeric_limits<std::uint64_t>::max(),
            L"statusline.saturate_add_saturates");
        total = insights::SaturatingAdd(total, std::numeric_limits<std::uint64_t>::max());
        Check(total == std::numeric_limits<std::uint64_t>::max(),
            L"statusline.saturate_add_at_limit_stays");

        // Each lane's bar fraction is produced by the same pure function that
        // writes its sentence, so the two can never disagree.  A lane without
        // an honest denominator must report no fraction at all: the renderer
        // hides its bar instead of drawing a fabricated number.
        Check(!insights::ServiceLightProgressPercent(false, true, 1u, 1u, 0u, 0u).has_value(),
            L"statusline.light_percent_disconnected");
        Check(!insights::ServiceLightProgressPercent(true, false, 1u, 1u, 0u, 0u).has_value(),
            L"statusline.light_percent_counts_unavailable");
        Check(!insights::ServiceLightProgressPercent(true, true, 0u, 0u, 0u, 0u).has_value(),
            L"statusline.light_percent_zero_denominator");
        Check(!insights::ServiceLightProgressPercent(true, true, 12u, 725u, 0u, 0u, false, false)
            .has_value(), L"statusline.light_percent_unsettled_census");
        CheckCount(insights::ServiceLightProgressPercent(true, true, 0u, 725u, 0u, 0u)
            .value_or(999u), 0u, L"statusline.light_percent_none_done");
        CheckCount(insights::ServiceLightProgressPercent(true, true, 500u, 1000u, 0u, 0u)
            .value_or(999u), 50u, L"statusline.light_percent_half");
        CheckCount(insights::ServiceLightProgressPercent(true, true, 717u, 725u, 8u, 0u)
            .value_or(999u), 100u, L"statusline.light_percent_skips_count_as_finished");
        CheckCount(insights::ServiceLightProgressPercent(true, true, 725u, 725u, 0u, 1u)
            .value_or(999u), 99u, L"statusline.light_percent_pending_caps_below_complete");
        CheckCount(insights::ServiceLightProgressPercent(true, true, 725u, 725u, 0u, 0u, true)
            .value_or(999u), 99u, L"statusline.light_percent_rescan_caps_below_complete");
        CheckCount(insights::ServiceLightProgressPercent(true, true, 800u, 725u, 0u, 0u)
            .value_or(999u), 100u, L"statusline.light_percent_numerator_above_total_clamps");

        Check(!insights::ServiceHeavyProgressPercent(false, true, 1u, 1u, 0u, false, false)
            .has_value(), L"statusline.heavy_percent_disconnected");
        Check(!insights::ServiceHeavyProgressPercent(true, false, 1u, 1u, 0u, false, false)
            .has_value(), L"statusline.heavy_percent_counts_unavailable");
        Check(!insights::ServiceHeavyProgressPercent(true, true, 0u, 0u, 0u, false, false)
            .has_value(), L"statusline.heavy_percent_no_tasks");
        Check(!insights::ServiceHeavyProgressPercent(true, true, 1u, 1u, 0u, true, false)
            .has_value(), L"statusline.heavy_percent_pending_saturated");
        Check(!insights::ServiceHeavyProgressPercent(true, true, 1u, 1u, 0u, false, true)
            .has_value(), L"statusline.heavy_percent_done_saturated");
        CheckCount(insights::ServiceHeavyProgressPercent(true, true, 0u, 2u, 0u, false, false)
            .value_or(999u), 0u, L"statusline.heavy_percent_zero_done");
        CheckCount(insights::ServiceHeavyProgressPercent(true, true, 1u, 1u, 0u, false, false)
            .value_or(999u), 50u, L"statusline.heavy_percent_half");
        CheckCount(insights::ServiceHeavyProgressPercent(true, true, 717u, 8u, 0u, false, false)
            .value_or(999u), 98u, L"statusline.heavy_percent_partial");
        CheckCount(insights::ServiceHeavyProgressPercent(true, true, 725u, 0u, 0u, false, false)
            .value_or(999u), 100u, L"statusline.heavy_percent_complete");
        CheckCount(insights::ServiceHeavyProgressPercent(true, true, 725u, 2u, 1u, false, false)
            .value_or(999u), 99u, L"statusline.heavy_percent_in_flight_caps_below_complete");

        // Property sweep: the fraction is bounded, agrees with completion, and
        // the sentence always starts with exactly that fraction.
        for (std::uint64_t indexed = 0; indexed <= 30; ++indexed) {
            for (std::uint64_t skipped = 0; skipped <= 3; ++skipped) {
                const std::optional<unsigned long long> percent =
                    insights::ServiceLightProgressPercent(
                        true, true, indexed, 30u, skipped, 0u);
                Check(percent.has_value(), L"statusline.light_percent_sweep_present");
                Check(*percent <= 100u, L"statusline.light_percent_sweep_bounded");
                const std::wstring line = insights::ServiceLightProgressLine(
                    true, true, indexed, 30u, skipped, 0u, false);
                const std::wstring prefix =
                    L"轻任务进度 " + std::to_wstring(*percent) + L"%";
                Check(line.rfind(prefix, 0) == 0, L"statusline.light_percent_sweep_matches_text");
                if (indexed + skipped >= 30u) {
                    Check(*percent == 100u, L"statusline.light_percent_sweep_complete");
                }
                else {
                    Check(*percent < 100u, L"statusline.light_percent_sweep_partial");
                }
            }
        }
        for (std::uint64_t done = 0; done <= 30; ++done) {
            for (std::uint64_t pending = 0; pending <= 5; ++pending) {
                const std::optional<unsigned long long> percent =
                    insights::ServiceHeavyProgressPercent(
                        true, true, done, pending, 0u, false, false);
                if (done + pending == 0u) {
                    Check(!percent.has_value(), L"statusline.heavy_percent_sweep_empty");
                    continue;
                }
                Check(percent.has_value(), L"statusline.heavy_percent_sweep_present");
                Check(*percent <= 100u, L"statusline.heavy_percent_sweep_bounded");
                const std::wstring line = insights::ServiceHeavyProgressLine(
                    true, true, done, pending, 0u, false, false, true);
                const std::wstring prefix =
                    L"重任务进度 " + std::to_wstring(*percent) + L"%";
                Check(line.rfind(prefix, 0) == 0, L"statusline.heavy_percent_sweep_matches_text");
                if (pending == 0u) {
                    Check(*percent == 100u, L"statusline.heavy_percent_sweep_complete");
                }
                else {
                    Check(*percent < 100u, L"statusline.heavy_percent_sweep_partial");
                }
            }
        }

        // Light task: the census/index fraction only.  A heavy backlog must
        // never cap this line (KI-2026-11-08).
        Check(insights::ServiceLightProgressLine(false, false, 0u, 0u, 0u, 0u, false)
            == L"后台索引服务未连接", L"statusline.disconnected");
        Check(insights::ServiceLightProgressLine(false, true, 725u, 725u, 8u, 0u, true)
            == L"后台索引服务未连接", L"statusline.disconnected_ignores_paused");
        Check(insights::ServiceLightProgressLine(true, false, 0u, 0u, 0u, 0u, false)
            == L"索引状态暂不可读", L"statusline.counts_unavailable");

        Check(insights::ServiceLightProgressLine(true, true, 12u, 0u, 0u, 0u, false)
            == L"轻任务 · 正在扫描 · 已索引 12", L"statusline.no_census_scanning");
        Check(insights::ServiceLightProgressLine(true, true, 12u, 0u, 3u, 0u, false)
            == L"轻任务 · 正在扫描 · 已索引 12 · 跳过 3", L"statusline.no_census_with_skips");
        Check(insights::ServiceLightProgressLine(true, true, 12u, 0u, 0u, 2u, false)
            == L"轻任务 · 正在扫描 · 已索引 12 · 待处理 2",
            L"statusline.no_census_with_pending");
        Check(insights::ServiceLightProgressLine(true, true, 12u, 0u, 0u, 0u, true)
            == L"轻任务 · 正在扫描 · 已索引 12 · 已暂停",
            L"statusline.no_census_paused");

        Check(insights::ServiceLightProgressLine(true, true, 717u, 725u, 8u, 0u, false)
            == L"轻任务进度 100% · 共 725 个文件 · 已索引 717 · 跳过 8 · 轻任务已完成",
            L"statusline.complete_census");
        Check(insights::ServiceLightProgressLine(true, true, 500u, 1000u, 0u, 12u, false)
            == L"轻任务进度 50% · 共 1,000 个文件 · 已索引 500 · 待处理 12",
            L"statusline_in_progress_with_pending");
        Check(insights::ServiceLightProgressLine(true, true, 500u, 1000u, 0u, 0u, true)
            == L"轻任务进度 50% · 共 1,000 个文件 · 已索引 500 · 已暂停",
            L"statusline_paused");
        // A skip is finished work: indexed + skipped reaching the census completes the line
        // even though the numerator saturates above the denominator.
        Check(insights::ServiceLightProgressLine(true, true, 800u, 1000u, 300u, 0u, false)
            == L"轻任务进度 100% · 共 1,000 个文件 · 已索引 800 · 跳过 300 · 轻任务已完成",
            L"statusline_skips_count_as_completed");
        // A peer that sends u64::MAX must not wrap the line (AGENTS.md 4).
        Check(insights::ServiceLightProgressLine(true, true,
            std::numeric_limits<std::uint64_t>::max(),
            std::numeric_limits<std::uint64_t>::max(),
            std::numeric_limits<std::uint64_t>::max(), 0u, false)
            == L"轻任务进度 100% · 共 18,446,744,073,709,551,615 个文件"
               L" · 已索引 18,446,744,073,709,551,615"
               L" · 跳过 18,446,744,073,709,551,615 · 轻任务已完成",
            L"statusline_u64_max_does_not_wrap");
        // Pending changes still block the light completion badge.
        Check(insights::ServiceLightProgressLine(true, true, 725u, 725u, 0u, 4u, false)
            == L"轻任务进度 99% · 共 725 个文件 · 已索引 725 · 待处理 4",
            L"statusline_pending_blocks_complete_badge");
        // The regression this change exists for: a heavy backlog no longer
        // caps the light fraction at 99%.
        Check(insights::ServiceLightProgressLine(true, true, 725u, 725u, 0u, 0u, false)
            == L"轻任务进度 100% · 共 725 个文件 · 已索引 725 · 轻任务已完成",
            L"statusline_light_is_not_capped_by_heavy_backlog");
        // A root that still needs a reconcile has not published a settled census.
        // The counters may match the previous denominator, so the light line may
        // show a percentage but must not claim completion (KI-2026-11-08).
        Check(insights::ServiceLightProgressLine(true, true, 725u, 725u, 0u, 0u, false, true)
            == L"轻任务进度 99% · 共 725 个文件 · 已索引 725 · 正在扫描",
            L"statusline_census_pending_caps_completion");
        Check(insights::ServiceLightProgressLine(true, true, 500u, 1000u, 0u, 0u, false, true)
            == L"轻任务进度 50% · 共 1,000 个文件 · 已索引 500 · 正在扫描",
            L"statusline_census_pending_mid_scan");
        Check(insights::ServiceLightProgressLine(true, true, 725u, 725u, 0u, 0u, true, true)
            == L"轻任务进度 99% · 共 725 个文件 · 已索引 725 · 正在扫描 · 已暂停",
            L"statusline_census_pending_paused");
        Check(insights::ServiceLightProgressLine(true, true, 725u, 725u, 0u, 4u, false, true)
            == L"轻任务进度 99% · 共 725 个文件 · 已索引 725 · 正在扫描 · 待处理 4",
            L"statusline_census_pending_with_pending_changes");
        // No census at all plus a pending reconcile keeps the scan wording and
        // still refuses a fabricated denominator.
        Check(insights::ServiceLightProgressLine(true, true, 12u, 0u, 0u, 0u, false, true)
            == L"轻任务 · 正在扫描 · 已索引 12",
            L"statusline_census_pending_without_denominator");

        // Startup frame: the engine registers enabled roots asynchronously and
        // reports an unregistered root's live counters as zeros, so a sum taken
        // then covers part of the tree.  Dividing it reported "99%, 15,660
        // files" for a 140,566-file corpus (KI-2026-11-08 startup frame).  An
        // unsettled census must drop the denominator, never scale it.
        Check(insights::ServiceLightProgressLine(true, true, 15524u, 15660u, 136u, 0u, false, true, false)
            == L"轻任务 · 正在扫描 · 已索引 15,524 · 跳过 136",
            L"statusline_unsettled_census_drops_denominator");
        Check(insights::ServiceLightProgressLine(true, true, 15524u, 15660u, 0u, 0u, true, false, false)
            == L"轻任务 · 正在扫描 · 已索引 15,524 · 已暂停",
            L"statusline_unsettled_census_paused");
        Check(insights::ServiceLightProgressLine(true, true, 725u, 725u, 0u, 4u, false, false, false)
            == L"轻任务 · 正在扫描 · 已索引 725 · 待处理 4",
            L"statusline_unsettled_census_keeps_pending_changes");
        // Settled and empty: the census is honest, so a zero denominator is
        // still "scanning" (the wire cannot tell an empty root apart).
        Check(insights::ServiceLightProgressLine(true, true, 0u, 0u, 0u, 0u, false, false, true)
            == L"轻任务 · 正在扫描 · 已索引 0",
            L"statusline_settled_empty_census");

        // Heavy task: its own denominator.  `heavyInFlight` is deliberately
        // absent from the addition because those rows are still pending.
        Check(insights::ServiceHeavyProgressLine(false, false, 0u, 0u, 0u, false, false, true)
            == L"", L"statusline.heavy_absent_when_disconnected");
        Check(insights::ServiceHeavyProgressLine(true, false, 0u, 0u, 0u, false, false, true)
            == L"", L"statusline.heavy_absent_when_counts_unavailable");
        Check(insights::ServiceHeavyProgressLine(true, true, 0u, 0u, 0u, false, false, true)
            == L"重任务 · 暂无任务", L"statusline.heavy_idle_enabled");
        Check(insights::ServiceHeavyProgressLine(true, true, 0u, 0u, 0u, false, false, false)
            == L"重任务 · 未启用", L"statusline.heavy_idle_disabled");
        // A peer claiming in-flight work without a durable row is not given a
        // fabricated denominator.
        Check(insights::ServiceHeavyProgressLine(true, true, 0u, 0u, 1u, false, false, true)
            == L"重任务 · 进行中 1", L"statusline.heavy_in_flight_without_rows");

        Check(insights::ServiceHeavyProgressLine(true, true, 717u, 8u, 0u, false, false, true)
            == L"重任务进度 98% · 已完成 717 / 共 725 · 未完成 8",
            L"statusline.heavy_partial");
        Check(insights::ServiceHeavyProgressLine(true, true, 725u, 0u, 0u, false, false, true)
            == L"重任务进度 100% · 已完成 725 / 共 725 · 重任务已完成",
            L"statusline.heavy_complete");
        Check(insights::ServiceHeavyProgressLine(true, true, 725u, 2u, 1u, false, false, true)
            == L"重任务进度 99% · 已完成 725 / 共 727 · 未完成 2 · 进行中 1",
            L"statusline.heavy_pending_and_in_flight");
        // A saturated backlog is a lower bound, and never reads as done.  A
        // percentage from a lower-bound denominator would point the wrong way,
        // so the line names the truncation and drops the fraction.
        Check(insights::ServiceHeavyProgressLine(true, true, 725u, 4097u, 1u, true, false, true)
            == L"重任务 · 深度截断 · 已完成 725 / 共 ≥ 4,822 · 未完成 ≥ 4,097 · 进行中 1",
            L"statusline.heavy_saturated_backlog_is_lower_bound");
        // Only the numerator saturated: the denominator is a settled total and
        // the ratio has no direction either, so it is not rendered.
        Check(insights::ServiceHeavyProgressLine(true, true,
            std::numeric_limits<std::uint64_t>::max(), 2u, 0u, false, true, true)
            == L"重任务 · 计数饱和 · 已完成 ≥ 18,446,744,073,709,551,615"
               L" / 共 ≥ 18,446,744,073,709,551,615 · 未完成 2",
            L"statusline.heavy_done_saturated_is_lower_bound");
        // Deep analysis off with a backlog: nothing will drain it, so say so
        // and do not claim completion.
        Check(insights::ServiceHeavyProgressLine(true, true, 0u, 2u, 0u, false, false, false)
            == L"重任务进度 0% · 已完成 0 / 共 2 · 未完成 2（未启用）",
            L"statusline.heavy_disabled_with_backlog");
        Check(insights::ServiceHeavyProgressLine(true, true,
            std::numeric_limits<std::uint64_t>::max(),
            std::numeric_limits<std::uint64_t>::max(), 0u, false, false, true)
            == L"重任务进度 99% · 已完成 18,446,744,073,709,551,615"
               L" / 共 18,446,744,073,709,551,615"
               L" · 未完成 18,446,744,073,709,551,615",
            L"statusline.heavy_u64_max_does_not_wrap");

        Check(insights::ServiceControlText(true, false, L"") == L"关闭服务",
            L"statusline.button_connected_closes");
        Check(insights::ServiceControlText(false, false, L"") == L"启动服务",
            L"statusline.button_disconnected_starts");
        Check(insights::ServiceControlText(true, true, L"") == L"处理中…",
            L"statusline.button_busy_default");
        Check(insights::ServiceControlText(false, true, L"启动中…") == L"启动中…",
            L"statusline.button_busy_text_wins");
    }

    void TestAppearanceLogic()
    {
        Check(ThemeFromSetting(L"") == GuiTheme::System,
            L"appearance.theme_unset_follows_system");
        Check(ThemeFromSetting(L"   ") == GuiTheme::System,
            L"appearance.theme_blank_follows_system");
        Check(ThemeFromSetting(L" SYSTEM ") == GuiTheme::System,
            L"appearance.theme_system_is_normalized");
        Check(ThemeFromSetting(L"Light") == GuiTheme::Light,
            L"appearance.theme_light_is_exact");
        Check(ThemeFromSetting(L"DARK") == GuiTheme::Dark,
            L"appearance.theme_dark_is_normalized");
        Check(ThemeFromSetting(L"neither") == GuiTheme::System,
            L"appearance.theme_unknown_follows_system");
        Check(ThemeFromSetting(std::wstring(MaxAppearanceSettingChars, L's')) == GuiTheme::System,
            L"appearance.theme_maximum_length_is_bounded");
        Check(ThemeFromSetting(std::wstring(MaxAppearanceSettingChars + 1u, L's')) == GuiTheme::System,
            L"appearance.theme_over_maximum_falls_back");

        Check(DensityFromSetting(L"") == GuiDensity::Standard,
            L"appearance.density_unset_is_standard");
        Check(DensityFromSetting(L"  ") == GuiDensity::Standard,
            L"appearance.density_blank_is_standard");
        Check(DensityFromSetting(L"STANDARD") == GuiDensity::Standard,
            L"appearance.density_standard_is_normalized");
        Check(DensityFromSetting(L"compact") == GuiDensity::Compact,
            L"appearance.density_compact_is_exact");
        Check(DensityFromSetting(L"tight") == GuiDensity::Standard,
            L"appearance.density_unknown_is_standard");
        Check(DensityFromSetting(std::wstring(MaxAppearanceSettingChars, L'c')) == GuiDensity::Standard,
            L"appearance.density_maximum_length_is_bounded");
        Check(DensityFromSetting(std::wstring(MaxAppearanceSettingChars + 1u, L'c')) == GuiDensity::Standard,
            L"appearance.density_over_maximum_falls_back");

        Check(!ReducedMotionFromSetting(L""), L"appearance.motion_unset_is_enabled");
        Check(!ReducedMotionFromSetting(L"  1 "), L"appearance.motion_surroundings_are_not_ignored");
        Check(!ReducedMotionFromSetting(L"0"), L"appearance.motion_zero_is_enabled");
        Check(ReducedMotionFromSetting(L"1"), L"appearance.motion_one_is_reduced");
        Check(!ReducedMotionFromSetting(std::wstring(MaxAppearanceSettingChars, L'1')),
            L"appearance.motion_long_value_is_enabled");

        CheckEq(ThemeSettingValue(GuiTheme::System), ThemeSystemValue,
            L"appearance.system_writes_system");
        CheckEq(ThemeSettingValue(GuiTheme::Light), ThemeLightValue,
            L"appearance.light_writes_light");
        CheckEq(ThemeSettingValue(GuiTheme::Dark), ThemeDarkValue,
            L"appearance.dark_writes_dark");
        CheckEq(DensitySettingValue(GuiDensity::Standard), DensityStandardValue,
            L"appearance.standard_writes_standard");
        CheckEq(DensitySettingValue(GuiDensity::Compact), DensityCompactValue,
            L"appearance.compact_writes_compact");

        CheckEq(ThemeDisplayText(GuiTheme::System), L"跟随系统",
            L"appearance.system_display_is_authoritative");
        CheckEq(ThemeDisplayText(GuiTheme::Light), L"浅色",
            L"appearance.light_display_is_authoritative");
        CheckEq(ThemeDisplayText(GuiTheme::Dark), L"深色",
            L"appearance.dark_display_is_authoritative");
        CheckEq(DensityDisplayText(GuiDensity::Standard), L"标准",
            L"appearance.standard_display_is_authoritative");
        CheckEq(DensityDisplayText(GuiDensity::Compact), L"紧凑",
            L"appearance.compact_display_is_authoritative");

        Check(!ThemeFromIndex(-1).has_value(), L"appearance.theme_index_before_range_is_absent");
        Check(ThemeFromIndex(0) == GuiTheme::System, L"appearance.theme_index_minimum_is_system");
        Check(ThemeFromIndex(1) == GuiTheme::Light, L"appearance.theme_index_middle_is_light");
        Check(ThemeFromIndex(2) == GuiTheme::Dark, L"appearance.theme_index_maximum_is_dark");
        Check(!ThemeFromIndex(3).has_value(), L"appearance.theme_index_after_range_is_absent");
        Check(ThemeIndexOf(GuiTheme::System) == 0, L"appearance.system_index_is_zero");
        Check(ThemeIndexOf(GuiTheme::Light) == 1, L"appearance.light_index_is_one");
        Check(ThemeIndexOf(GuiTheme::Dark) == 2, L"appearance.dark_index_is_two");

        Check(!DensityFromIndex(-1).has_value(), L"appearance.density_index_before_range_is_absent");
        Check(DensityFromIndex(0) == GuiDensity::Standard,
            L"appearance.density_index_minimum_is_standard");
        Check(DensityFromIndex(1) == GuiDensity::Compact,
            L"appearance.density_index_maximum_is_compact");
        Check(!DensityFromIndex(2).has_value(), L"appearance.density_index_after_range_is_absent");
        Check(DensityIndexOf(GuiDensity::Standard) == 0, L"appearance.standard_index_is_zero");
        Check(DensityIndexOf(GuiDensity::Compact) == 1, L"appearance.compact_index_is_one");

        Check(RowPaddingVerticalFor(GuiDensity::Standard) == StandardRowPaddingVertical,
            L"appearance.standard_row_padding_is_declared");
        Check(RowPaddingVerticalFor(GuiDensity::Compact) == CompactRowPaddingVertical,
            L"appearance.compact_row_padding_is_declared");
        Check(GroupPaddingVerticalFor(GuiDensity::Standard) == StandardGroupPaddingVertical,
            L"appearance.standard_group_padding_is_declared");
        Check(GroupPaddingVerticalFor(GuiDensity::Compact) == CompactGroupPaddingVertical,
            L"appearance.compact_group_padding_is_declared");
        Check(DetailsPaddingVerticalFor(GuiDensity::Standard) == StandardDetailsPaddingVertical,
            L"appearance.standard_details_padding_is_declared");
        Check(DetailsPaddingVerticalFor(GuiDensity::Compact) == CompactDetailsPaddingVertical,
            L"appearance.compact_details_padding_is_declared");
    }

    // The launcher height policy: grow now, hold, or fold later.  Every rule and every bound in
    // insights/DecideLauncherHeight is driven here, including the three ways a caller can hand over
    // a policy that has to be repaired rather than trusted.
    void TestMonitorDpiLogic()
    {
        using namespace omni::platform::dpi;

        // A monitor query that could not be answered reports 0, and 0 must never reach the MulDiv
        // that sizes the window: it would ask for a zero-height launcher.
        Check(ClampDpi(0) == FallbackDpi, L"dpi.clamp_zero_becomes_fallback");
        Check(ClampDpi(MinimumDpi - 1) == FallbackDpi, L"dpi.clamp_below_minimum_becomes_fallback");
        Check(ClampDpi(MinimumDpi) == MinimumDpi, L"dpi.clamp_minimum_is_identity");
        Check(ClampDpi(MinimumDpi + 1) == MinimumDpi + 1, L"dpi.clamp_above_minimum_is_identity");
        Check(ClampDpi(120) == 120, L"dpi.clamp_125_percent_is_identity");
        Check(ClampDpi(MaximumDpi) == MaximumDpi, L"dpi.clamp_maximum_is_identity");
        Check(ClampDpi(MaximumDpi + 1) == MaximumDpi, L"dpi.clamp_above_maximum_is_clamped");
        Check(ClampDpi(std::numeric_limits<unsigned int>::max()) == MaximumDpi,
            L"dpi.clamp_unsigned_max_is_clamped");

        // The monitor wins because it is the scale the window is about to be drawn at; the window
        // reading is only the fallback, and it is the one that is stale for a hidden window.
        Check(ChooseMonitorDpi(120, 96) == 120, L"dpi.monitor_wins_over_window");
        Check(ChooseMonitorDpi(192, 120) == 192, L"dpi.monitor_wins_over_stale_window");
        Check(ChooseMonitorDpi(0, 120) == 120, L"dpi.window_is_fallback_when_monitor_query_fails");
        Check(ChooseMonitorDpi(0, 0) == FallbackDpi, L"dpi.nothing_known_is_fallback");
        Check(ChooseMonitorDpi(48, 120) == MinimumDpi, L"dpi.nonsense_monitor_reading_is_clamped");
        Check(ChooseMonitorDpi(0, 600) == MaximumDpi, L"dpi.nonsense_window_reading_is_clamped");

        // The guards that keep a handle we do not have out of shcore and out of user32.
        Check(QueryMonitorDpi(nullptr) == 0, L"dpi.null_monitor_reports_failure");
        Check(DpiForPlacement(nullptr, nullptr) == FallbackDpi, L"dpi.nothing_to_ask_falls_back");

        // What the fix buys, expressed as the ratio MulDiv consumes rather than as a design constant
        // that lives inside MainWindow.cpp: at 125 % every dp becomes 1.25 device pixels, so a pill
        // sized for 96 on that panel is a quarter short in both axes.
        Check(MulDiv(100, static_cast<int>(ChooseMonitorDpi(120, 96)), 96) == 125,
            L"dpi.sizing_at_125_percent_grows_by_a_quarter");
        Check(MulDiv(100, static_cast<int>(ChooseMonitorDpi(0, 96)), 96) == 100,
            L"dpi.sizing_at_100_percent_is_identity");
    }

    // Guide 5.1/7.1 owns one sentence: the badge counts physical locations, the wire counts
    // additional copies, and a group the backend could not finish counting is a floor.  Every branch
    // of that translation runs here, including the boundary the wire saturates on.
    void TestDuplicatePresentationLogic()
    {
        namespace dup = omni::insights::duplicates;

        // Zero additional copies is one location, which is not an aggregate: no badge, no arrow,
        // nothing to expand.  This is the case that used to print "×1".
        const dup::Presentation single = dup::Describe(0);
        Check(!single.aggregate, L"duplicate.single_is_not_an_aggregate");
        Check(single.exact, L"duplicate.single_is_exact");
        Check(single.locations == 1, L"duplicate.single_has_one_location");
        Check(single.badge.empty(), L"duplicate.single_has_no_badge");
        Check(single.summary.empty(), L"duplicate.single_has_no_summary");

        // The smallest aggregate: the row plus one more place.
        const dup::Presentation pair = dup::Describe(1);
        Check(pair.aggregate, L"duplicate.pair_is_an_aggregate");
        Check(pair.exact, L"duplicate.pair_is_exact");
        Check(pair.locations == 2, L"duplicate.pair_counts_the_row_too");
        Check(pair.badge == L"\xD7""2", L"duplicate.pair_badge_is_two_locations");
        Check(pair.summary == L"2 个位置", L"duplicate.pair_summary_names_locations");

        // Ordinary middle of the range.
        Check(dup::Describe(3).locations == 4, L"duplicate.four_locations");
        Check(dup::Describe(3).badge == L"\xD7""4", L"duplicate.four_badge");

        // The saturation boundary the wire documents: 63 additional copies is still a census, 64 is
        // the engine saying "at least", so the badge has to stop claiming exactness.
        const dup::Presentation before = dup::Describe(63);
        Check(before.exact && before.locations == 64, L"duplicate.just_below_the_floor_is_exact");
        Check(before.badge == L"\xD7""64", L"duplicate.just_below_the_floor_has_no_plus");
        Check(before.summary == L"64 个位置", L"duplicate.just_below_the_floor_is_counted");
        const dup::Presentation floor = dup::Describe(64);
        Check(floor.aggregate && !floor.exact, L"duplicate.the_floor_is_a_floor");
        Check(floor.locations == 65, L"duplicate.the_floor_counts_the_row_too");
        Check(floor.badge == L"\xD7""65+", L"duplicate.the_floor_admits_being_open_ended");
        Check(floor.summary == L"至少 65 个位置", L"duplicate.the_floor_says_at_least");
        Check(!dup::Describe(65535).exact, L"duplicate.the_wire_maximum_is_still_a_floor");

        // Absurd input, which a hostile frame can carry: checked arithmetic saturates into the
        // open-ended branch instead of wrapping into a count that looks plausible.
        const dup::Presentation absurd = dup::Describe((std::numeric_limits<std::uint32_t>::max)());
        Check(!absurd.exact, L"duplicate/u32_max_is_a_floor");
        Check(absurd.locations == (std::numeric_limits<std::uint32_t>::max)(),
            L"duplicate/u32_max_does_not_wrap");
        Check(absurd.badge.size() <= dup::kMaxBadgeChars, L"duplicate/badge_stays_bounded");
        Check(absurd.summary.size() <= dup::kMaxBadgeChars + 8,
            L"duplicate/summary_stays_bounded");

        // The wording a group gets wherever it is shown, and its own edges.
        Check(dup::SummarizeLocations(0).empty(), L"duplicate/no_locations_says_nothing");
        Check(dup::SummarizeLocations(1).empty(), L"duplicate/one_location_says_nothing");
        Check(dup::SummarizeLocations(2) == L"2 个位置", L"duplicate/two_locations_is_plain");
        Check(dup::SummarizeLocations(64) == L"64 个位置", L"duplicate/sixty_four_is_plain");
        Check(dup::SummarizeLocations(65) == L"至少 65 个位置", L"duplicate/sixty_five_is_a_floor");

        // The trailing row of an expansion, which says how many locations the wire could not name.
        // The open-ended branch has to be inherited: a group that stopped at the storage ceiling is
        // a count the engine halted at, so the remainder it hides is not a census either.
        Check(dup::SummarizeHiddenLocations(0, 0).empty(), L"duplicate/nothing_hidden_says_nothing");
        Check(dup::SummarizeHiddenLocations(1, 1).empty(), L"duplicate/one_location_hides_nothing");
        Check(dup::SummarizeHiddenLocations(3, 3).empty(), L"duplicate/a_full_expansion_says_nothing");
        Check(dup::SummarizeHiddenLocations(3, 4).empty(),
            L"duplicate/more_listed_than_present_says_nothing");
        Check(dup::SummarizeHiddenLocations(1, 0) == L"点击展开更多（另有 1 个文件）",
            L"duplicate/a_hidden_location_is_named");
        Check(dup::SummarizeHiddenLocations(7, 4) == L"点击展开更多（另有 3 个文件）",
            L"duplicate/the_trailing_row_counts_the_remainder");
        Check(dup::SummarizeHiddenLocations(64, 1) == L"点击展开更多（另有 63 个文件）",
            L"duplicate/one_below_the_ceiling_stays_exact");
        Check(dup::SummarizeHiddenLocations(65, 1) == L"点击展开更多（至少另有 64 个文件）",
            L"duplicate/the_floor_hedges_the_remainder_too");
        const std::wstring hiddenAtTheCeiling = dup::SummarizeHiddenLocations(
            (std::numeric_limits<std::uint32_t>::max)(), 1);
        Check(hiddenAtTheCeiling.find(L"4294967294") != std::wstring::npos,
            L"duplicate/the_hidden_count_does_not_wrap");
        for (std::uint32_t locations = 1; locations <= 70; ++locations) {
            Check(dup::SummarizeHiddenLocations(locations, locations).empty(),
                L"duplicate/a_complete_expansion_never_adds_a_row");
        }
        // Exact copies and similar versions share one expanded list and one set of verbs; the
        // member badge is the only thing that tells the two kinds apart on screen, so its wording
        // is pinned here rather than left to a literal in the window.
        Check(dup::SimilarMemberBadge() == L"相似文件",
            L"duppresentation.similar_member_badge_is_spelled_out");
        Check(dup::ExactMemberBadge() == L"相同文件",
            L"duppresentation.exact_member_badge_is_spelled_out");

        // A group opens with a bounded first page; only the overflow request lifts the bound, so
        // the list keeps its shape until the person asks for the rest.
        Check(dup::VisibleMemberCount(0, false) == 0u,
            L"duppresentation.empty_group_shows_no_member_rows");
        Check(dup::VisibleMemberCount(0, true) == 0u,
            L"duppresentation.empty_group_stays_empty_when_fully_expanded");
        Check(dup::VisibleMemberCount(1, false) == 1u,
            L"duppresentation.a_short_group_shows_all_of_it");
        Check(dup::VisibleMemberCount(dup::kInitialExpandedMembers - 1u, false)
                == dup::kInitialExpandedMembers - 1u,
            L"duppresentation.just_below_the_page_shows_all");
        Check(dup::VisibleMemberCount(dup::kInitialExpandedMembers, false)
                == dup::kInitialExpandedMembers,
            L"duppresentation.the_page_exactly_fills");
        Check(dup::VisibleMemberCount(dup::kInitialExpandedMembers + 1u, false)
                == dup::kInitialExpandedMembers,
            L"duppresentation.one_past_the_page_is_capped");
        Check(dup::VisibleMemberCount((std::numeric_limits<std::uint32_t>::max)(), false)
                == dup::kInitialExpandedMembers,
            L"duppresentation.a_huge_group_is_still_capped");
        Check(dup::VisibleMemberCount(dup::kInitialExpandedMembers + 1u, true)
                == dup::kInitialExpandedMembers + 1u,
            L"duppresentation.fully_expanded_shows_every_member");
        Check(dup::VisibleMemberCount((std::numeric_limits<std::uint32_t>::max)(), true)
                == (std::numeric_limits<std::uint32_t>::max)(),
            L"duppresentation.fully_expanded_does_not_clamp");

        // The wire's exact sample is capped at three rows while duplicates can be any count up to
        // the storage ceiling.  The trailing line must use the wire census, not the page size, or a
        // five-copy group with three samples never gets an overflow row at all.  The similar count
        // travels the opposite way: it names members the neighbour plane has, but neither the batch
        // nor an expansion cache has produced their rows yet, so it is never a member by itself.
        {
            const dup::MergedTotals empty = dup::MergedMemberTotals(0, 0, 0);
            Check(empty.members == 0u && empty.similar == 0u,
                L"duppresentation.merged_empty_group_has_no_members");
            const dup::MergedTotals shortPage =
                dup::MergedMemberTotals(3, 0, 5);
            Check(shortPage.members == 5u && shortPage.similar == 0u,
                L"duppresentation.merged_wire_census_beats_the_sample_page");
            const dup::MergedTotals exactOnly = dup::MergedMemberTotals(3, 0, 0);
            Check(exactOnly.members == 3u && exactOnly.similar == 0u,
                L"duppresentation.merged_page_is_a_lower_bound");
            // Release blocker: a row badges "另有 1 个相似版本" while its SimilarCache is cold.
            // The group holds no rows, so it must not grow an overflow line that can never expand.
            const dup::MergedTotals pendingSimilar = dup::MergedMemberTotals(0, 0, 0);
            Check(pendingSimilar.members == 0u && pendingSimilar.similar == 0u,
                L"duppresentation.pending_similar_is_not_a_hidden_member");
            // Once the neighbour answer is cached its rows are real members of the one list.
            const dup::MergedTotals cachedSimilar = dup::MergedMemberTotals(1, 1, 0);
            Check(cachedSimilar.members == 1u && cachedSimilar.similar == 1u,
                L"duppresentation.cached_similar_joins_the_list_as_a_member");
        }

        // Exact copies and similar versions share one merged list.  The exact plane's wire count
        // still bounds members the sample page cannot name; the similar plane contributes only the
        // rows that were actually cached, so its census is `sampledSimilar`, never the wire number.
        {
            const dup::MergedTotals disjoint =
                dup::MergedMemberTotals(2, 0, 2);
            Check(disjoint.members == 2u && disjoint.similar == 0u,
                L"duppresentation.merged_exact_census_keeps_its_lower_bound");
            const dup::MergedTotals cached =
                dup::MergedMemberTotals(3, 2, 2);
            Check(cached.members == 4u && cached.similar == 2u,
                L"duppresentation.merged_cached_similar_is_counted_once");
            const dup::MergedTotals pageExceedsWire =
                dup::MergedMemberTotals(12, 9, 2);
            Check(pageExceedsWire.members == 12u && pageExceedsWire.similar == 9u,
                L"duppresentation.merged_cached_similar_survives_the_sum");
        }

        // Boundaries: one member, the sample page edge, the storage ceiling and u32 saturation.
        {
            const dup::MergedTotals one = dup::MergedMemberTotals(1, 1, 0);
            Check(one.members == 1u && one.similar == 1u,
                L"duppresentation.merged_single_similar_member");
            const dup::MergedTotals pageEdge =
                dup::MergedMemberTotals(dup::kInitialExpandedMembers, 0, 0);
            Check(pageEdge.members == dup::kInitialExpandedMembers && pageEdge.similar == 0u,
                L"duppresentation.merged_sample_page_edge");
            const dup::MergedTotals ceiling =
                dup::MergedMemberTotals(3, 0, dup::kSaturatedAdditionalLocations);
            Check(ceiling.members == dup::kSaturatedAdditionalLocations && ceiling.similar == 0u,
                L"duppresentation.merged_storage_ceiling_is_a_floor");
            // A wire census at the ceiling plus a cached similar row must saturate, not wrap into
            // a small remainder the overflow line would then claim.
            const dup::MergedTotals saturatedWire =
                dup::MergedMemberTotals(1, 1,
                    (std::numeric_limits<std::uint32_t>::max)());
            Check(saturatedWire.members == (std::numeric_limits<std::uint32_t>::max)()
                    && saturatedWire.similar == 1u,
                L"duppresentation.merged_u32_census_and_similar_saturate_without_wrapping");
            const dup::MergedTotals clamped =
                dup::MergedMemberTotals(1, 5, 0);
            Check(clamped.members == 1u && clamped.similar == 1u,
                L"duppresentation.merged_sampled_similar_is_clamped_to_the_total");
        }

        // The trailing line: the count it names includes the similar members, and the similar
        // total only rides along when it is a real subset of that count.
        Check(dup::SummarizeHiddenMembers(0, 0).empty(),
            L"duppresentation.nothing_hidden_says_nothing");
        Check(dup::SummarizeHiddenMembers(0, 2).empty(),
            L"duppresentation.no_hidden_member_hides_no_similar_count_either");
        Check(dup::SummarizeHiddenMembers(1, 0) == L"点击展开更多，还有 1 个",
            L"duppresentation.one_hidden_member_is_named");
        Check(dup::SummarizeHiddenMembers(5, 0) == L"点击展开更多，还有 5 个",
            L"duppresentation.exact_only_remainder_has_no_similar_clause");
        Check(dup::SummarizeHiddenMembers(5, 2)
                == L"点击展开更多，还有 5 个（含 2 个相似文件）",
            L"duppresentation.similar_remainder_is_named_inside_the_total");
        Check(dup::SummarizeHiddenMembers(5, 5)
                == L"点击展开更多，还有 5 个（含 5 个相似文件）",
            L"duppresentation.all_similar_is_a_legal_subset");
        Check(dup::SummarizeHiddenMembers(5, 6) == L"点击展开更多，还有 5 个",
            L"duppresentation.a_similar_count_above_the_total_is_dropped_not_subtracted");
        Check(dup::SummarizeHiddenMembers((std::numeric_limits<std::uint32_t>::max)(), 1)
                == L"点击展开更多，还有 4294967295 个（含 1 个相似文件）",
            L"duppresentation.the_hidden_count_does_not_wrap");

        // One shared plan drives both the member rows and the trailing line.  A similar-only row
        // must never produce overflow: the neighbour census promises rows, not rows this pass can
        // draw, and the old window-derived total printed an unexpandable "还有 1 个（含 1 个相似
        // 文件）" over an empty group.
        {
            const dup::MergedPlan nothing = dup::PlanMergedGroup(0, 0, 0, false);
            Check(nothing.shown == 0u && nothing.hidden == 0u && nothing.hiddenSimilar == 0u,
                L"duppresentation.plan_empty_group_has_no_rows_and_no_overflow");
            Check(nothing.overflow.empty(),
                L"duppresentation.plan_empty_group_prints_no_trailing_line");

            // An exact wire census with no materialized sample still names a real member the
            // group token can expand, so the trailing line is legal here.
            const dup::MergedPlan wireOnly = dup::PlanMergedGroup(0, 0, 1, false);
            Check(wireOnly.shown == 0u && wireOnly.hidden == 1u && wireOnly.hiddenSimilar == 0u,
                L"duppresentation.plan_wire_only_exact_member_is_hidden_not_drawn");
            Check(wireOnly.overflow == L"点击展开更多，还有 1 个",
                L"duppresentation.plan_wire_only_exact_prints_the_trailing_line");

            // One materialized similar row is a drawn member, not a hidden census.
            const dup::MergedPlan similarRow = dup::PlanMergedGroup(0, 1, 0, false);
            Check(similarRow.shown == 1u && similarRow.hidden == 0u,
                L"duppresentation.plan_materialized_similar_row_is_drawn_without_overflow");
            Check(similarRow.overflow.empty(),
                L"duppresentation.plan_materialized_similar_row_prints_no_trailing_line");

            // A single exact copy needs no expansion row at all.
            const dup::MergedPlan oneCopy = dup::PlanMergedGroup(1, 0, 1, false);
            Check(oneCopy.shown == 1u && oneCopy.hidden == 0u && oneCopy.overflow.empty(),
                L"duppresentation.plan_one_exact_copy_needs_no_expansion");
        }

        // The first page is three rows.  Exact rows occupy the head, so a census larger than the
        // page leaves the tail hidden and the sentence names the exact remainder without a similar
        // clause unless a similar row is also beyond the page.
        {
            const dup::MergedPlan hiddenExact = dup::PlanMergedGroup(2, 1, 3, false);
            Check(hiddenExact.shown == dup::kInitialExpandedMembers,
                L"duppresentation.plan_page_is_bounded_to_three_members");
            Check(hiddenExact.hidden == 1u && hiddenExact.hiddenSimilar == 0u,
                L"duppresentation.plan_hidden_exact_member_is_not_counted_as_similar");
            Check(hiddenExact.overflow == L"点击展开更多，还有 1 个",
                L"duppresentation.plan_hidden_exact_member_prints_the_exact_clause");

            const dup::MergedPlan hiddenMixed = dup::PlanMergedGroup(1, 4, 5, false);
            Check(hiddenMixed.shown == dup::kInitialExpandedMembers,
                L"duppresentation.plan_mixed_page_stays_bounded");
            Check(hiddenMixed.hidden == 6u && hiddenMixed.hiddenSimilar == 2u,
                L"duppresentation.plan_hidden_similar_is_the_tail_of_the_census");
            Check(hiddenMixed.overflow
                    == L"点击展开更多，还有 6 个（含 2 个相似文件）",
                L"duppresentation.plan_hidden_mixed_group_names_both_kinds");
        }

        // Fully expanded draws every materialized row and prints no trailing line when the census
        // is covered.
        {
            const dup::MergedPlan full = dup::PlanMergedGroup(4, 0, 4, true);
            Check(full.shown == 4u && full.hidden == 0u && full.overflow.empty(),
                L"duppresentation.plan_fully_expanded_group_prints_no_overflow");
        }

        // Hostile frames: an exact/similar pair near u32::MAX saturates instead of wrapping into a
        // small hidden count that would claim a remainder which does not exist.
        {
            const dup::MergedPlan saturated = dup::PlanMergedGroup(
                (std::numeric_limits<std::uint32_t>::max)(), 1, 0, true);
            Check(saturated.shown == (std::numeric_limits<std::uint32_t>::max)(),
                L"duppresentation.plan_u32_saturation_does_not_wrap_the_page");
            Check(saturated.hidden == 0u && saturated.overflow.empty(),
                L"duppresentation.plan_u32_saturation_prints_no_overflow");
        }

        // The winrt projection carries an unsigned 64-bit object id through an int64_t slot, so a
        // legal id may be negative.  Only zero means "no object"; a sign test rejected every id at
        // or above 2^63 and silently dropped their neighbour requests.
        Check(!dup::HasObjectIdentity(0),
            L"duppresentation.zero_is_the_only_missing_object_identity");
        Check(dup::HasObjectIdentity(1),
            L"duppresentation.an_ordinary_object_id_is_present");
        Check(dup::HasObjectIdentity(-1),
            L"duppresentation.a_high_bit_object_id_is_present");
        Check(dup::HasObjectIdentity(std::numeric_limits<std::int64_t>::min()),
            L"duppresentation.the_lowest_int64_is_a_legal_object_id");
        Check(dup::HasObjectIdentity(std::numeric_limits<std::int64_t>::max()),
            L"duppresentation.the_highest_int64_is_a_legal_object_id");

        // The rows an opened group adds below its parent.  The parent already names its own
        // location, so feeding that path back as a child was the bug that made one file look like
        // two; every exclusion below is a distinct way the wire can repeat a location.
        const std::vector<dup::CopySample> noSamples;
        Check(dup::ChildLocations(7, L"c:/pictures/a.jpg", noSamples).empty(),
            L"duplicate/no_samples_makes_no_children");

        const dup::CopySample parentPath = { 8, L"C:\\Pictures\\A.jpg", L"A.jpg", L"c:/pictures/a.jpg" };
        const dup::CopySample parentObject = { 7, L"D:\\Mirror\\A.jpg", L"A.jpg", L"d:/mirror/a.jpg" };
        const dup::CopySample emptyPath = { 9, L"", L"", L"" };
        const std::vector<dup::CopySample> repeats = { parentPath, parentObject, emptyPath };
        Check(dup::ChildLocations(7, L"c:/pictures/a.jpg", repeats).empty(),
            L"duplicate/parent_path_object_and_empty_rows_are_dropped");

        // Same normalized key twice keeps the first occurrence only and preserves wire order.
        const dup::CopySample first = { 10, L"E:\\Backup\\A.jpg", L"first", L"e:/backup/a.jpg" };
        const dup::CopySample sameKey = { 11, L"F:\\Backup\\A.jpg", L"second", L"e:/backup/a.jpg" };
        const dup::CopySample distinct = { 12, L"G:\\Backup\\B.jpg", L"third", L"g:/backup/b.jpg" };
        const std::vector<dup::CopySample> ordered = { first, sameKey, distinct };
        const std::vector<dup::CopySample> children =
            dup::ChildLocations(7, L"c:/pictures/a.jpg", ordered);
        CheckCount(children.size(), 2u, L"duplicate/same_key_becomes_one_child");
        Check(children[0].name == L"first", L"duplicate/the_first_location_wins");
        Check(children[1].name == L"third", L"duplicate/distinct_locations_keep_wire_order");

        // A missing key falls back to the path, so an unnormalized sample cannot slip past either
        // the parent test or the duplicate test.
        const dup::CopySample unkeyed = { 13, L"c:/pictures/a.jpg", L"A.jpg", L"" };
        const dup::CopySample unkeyedAgain = { 14, L"c:/pictures/a.jpg", L"A.jpg", L"" };
        const std::vector<dup::CopySample> unkeyedRows = { unkeyed, unkeyedAgain };
        Check(dup::ChildLocations(7, L"c:/pictures/a.jpg", unkeyedRows).empty(),
            L"duplicate/unkeyed_parent_path_is_dropped");
        Check(dup::ChildLocations(7, L"", unkeyedRows).size() == 1u,
            L"duplicate/unkeyed_duplicates_become_one_child");

        // The wire ceiling is exactly where truncation would lose a real location: 64 samples all
        // distinct must all survive.
        std::vector<dup::CopySample> ceiling;
        ceiling.reserve(dup::kSaturatedAdditionalLocations);
        for (std::uint32_t sample = 0; sample < dup::kSaturatedAdditionalLocations; ++sample) {
            const std::wstring path = L"h:/backup/" + std::to_wstring(sample) + L".jpg";
            ceiling.push_back(dup::CopySample{ sample + 1u, path, path, path });
        }
        CheckCount(dup::ChildLocations(0, L"c:/pictures/a.jpg", ceiling).size(),
            dup::kSaturatedAdditionalLocations, L"duplicate/the_wire_ceiling_is_not_truncated");

        // The badge and the affordance agree, and the count they agree on is monotonic in the input.
        std::uint32_t previous = 0;
        for (std::uint32_t additional = 1; additional <= 70; ++additional) {
            const dup::Presentation step = dup::Describe(additional);
            Check(step.aggregate && !step.badge.empty() && !step.summary.empty(),
                L"duplicate/every_aggregate_wears_a_badge");
            Check(step.locations == additional + 1 && step.locations > previous,
                L"duplicate/locations_grow_with_the_group");
            previous = step.locations;
        }
    }


    // LauncherLayout.h is the size authority for the launcher bounding box, so every rule in it runs
    // here -- including the ones this dev box's single 2560x1440 monitor at 96 dpi never reaches.
    // Guide v1.4.2 3.2 owns the bands, 3.1 owns the anchor, and 3.3 owns the slit.
    void TestLauncherLayoutLogic()
    {
        namespace layout = omni::insights::launcher;

        // The design numbers stay inside the bands guide 3.2 states.  A constant retuned to fit a
        // mockup therefore fails here rather than quietly moving the launcher out of the spec.
        Check(layout::kPillHeightDp >= 54 && layout::kPillHeightDp <= 58,
            L"layout.pill_height_is_in_the_guide_band");
        Check(layout::kPillRadiusDp * 2 == layout::kPillHeightDp, L"layout.pill_is_a_stadium");
        Check(layout::kCompactWidthDp >= 720 && layout::kCompactWidthDp <= 760,
            L"layout.compact_width_is_in_the_guide_band");
        Check(layout::kPreviewWidthDp >= 1050 && layout::kPreviewWidthDp <= 1180,
            L"layout.preview_width_is_in_the_guide_band");
        Check(layout::kTabRowHeightDp >= 30 && layout::kTabRowHeightDp <= 40,
            L"layout.tab_row_is_in_the_guide_band");
        Check(layout::kResultRowHeightDp >= 58 && layout::kResultRowHeightDp <= 62,
            L"layout.result_row_is_in_the_guide_band");
        Check(layout::kVisibleRows >= 7 && layout::kVisibleRows <= 8,
            L"layout.visible_rows_are_in_the_guide_band");
        Check(layout::kPreviewColumnMinDp >= 300 && layout::kPreviewColumnMinDp <= 340,
            L"layout.preview_minimum_is_in_the_guide_band");
        Check(layout::kAnchorOffsetPercent >= 20 && layout::kAnchorOffsetPercent <= 25,
            L"layout.anchor_offset_is_in_the_guide_band");
        Check(layout::kEmptyRowHeightDp > 0 && layout::kEmptyRowHeightDp < layout::kResultRowHeightDp,
            L"layout.empty_row_is_a_row_and_not_a_card");

        // The copy-group stem is measured against the row box, which is what the row height commits
        // to: it runs to the bottom edge while the group continues below and stops at the centre of
        // the last copy, and the extent never leaves the box (MainWindow.cpp SyncRowSlots).
        Check(layout::TreeStemBottomDp(layout::kResultRowHeightDp, true) == 0.0,
            L"layout/the_stem_runs_to_the_bottom_of_its_box");
        Check(layout::TreeStemBottomDp(layout::kResultRowHeightDp, false)
            == layout::kResultRowHeightDp / 2.0, L"layout/the_last_stem_stops_at_the_centre");
        Check(layout::TreeStemBottomDp(layout::kCompactRowHeightDp, false)
            == layout::kCompactRowHeightDp / 2.0, L"layout/the_stem_follows_the_row_height");
        Check(layout::TreeStemBottomDp(0, false) == layout::kResultRowHeightDp / 2.0,
            L"layout/an_unusable_row_height_falls_back");
        Check(layout::TreeStemBottomDp(-8, true) == 0.0,
            L"layout/a_negative_row_height_cannot_invert_the_stem");
        Check(layout::kDuplicateTreeStemXDp > 0
            && layout::kDuplicateTreeStemXDp < layout::kDuplicateTreeGutterDp,
            L"layout/the_stem_lands_inside_the_gutter");
        Check(layout::kDuplicateTreeTickLengthDp > 0
            && layout::kDuplicateTreeStemXDp + layout::kDuplicateTreeTickLengthDp
                <= layout::kDuplicateTreeGutterDp,
            L"layout/the_tick_fits_inside_the_gutter");

        // Shape relationships: the pill is the roundest and tallest thing, the card is softer, the
        // compact row is the short one, and the slit is a slit rather than a second inset.
        Check(layout::kSlitDp > 0 && layout::kSlitDp < layout::kPillHeightDp, L"layout.slit_is_a_slit");
        Check(layout::kCardRadiusDp > 0 && layout::kCardRadiusDp < layout::kPillRadiusDp,
            L"layout.card_is_less_round_than_the_pill");
        Check(layout::kCompactRowHeightDp > 0
            && layout::kCompactRowHeightDp < layout::kResultRowHeightDp,
            L"layout.compact_row_is_shorter_than_the_standard_row");
        Check(layout::kMinWidthDp > 0 && layout::kMinWidthDp < layout::kCompactWidthDp
            && layout::kCompactWidthDp < layout::kPreviewWidthDp,
            L"layout.widths_are_ordered_minimum_compact_preview");
        Check(layout::kCardPaddingXDp >= 0 && layout::kCardPaddingTopDp > 0
            && layout::kCardPaddingBottomDp > 0, L"layout.card_padding_is_positive");

        // Width: the floor, identity above the floor, and a ceiling only when a work area is known.
        Check(layout::ClampWidthDp(0, 1920) == layout::kMinWidthDp, L"layout.width_zero_clamps_up");
        Check(layout::ClampWidthDp(-1, 1920) == layout::kMinWidthDp,
            L"layout.width_negative_clamps_up");
        Check(layout::ClampWidthDp(layout::kMinWidthDp - 1, 1920) == layout::kMinWidthDp,
            L"layout.width_below_floor_clamps_up");
        Check(layout::ClampWidthDp(layout::kMinWidthDp, 1920) == layout::kMinWidthDp,
            L"layout.width_at_floor_is_identity");
        Check(layout::ClampWidthDp(layout::kMinWidthDp + 1, 1920) == layout::kMinWidthDp + 1,
            L"layout.width_above_floor_is_identity");
        Check(layout::ClampWidthDp(layout::kCompactWidthDp, 1920) == layout::kCompactWidthDp,
            L"layout.width_compact_fits_a_normal_monitor");
        Check(layout::ClampWidthDp(layout::kPreviewWidthDp, 1920) == layout::kPreviewWidthDp,
            L"layout.width_preview_fits_a_normal_monitor");

        // A monitor query that could not be answered reports 0, and 0 must not be read as "a work
        // area zero dp wide": that would drop the launcher to the floor on every DPI race.
        Check(layout::ClampWidthDp(layout::kPreviewWidthDp, 0) == layout::kPreviewWidthDp,
            L"layout.width_unknown_work_area_does_not_cap");
        Check(layout::ClampWidthDp(layout::kCompactWidthDp, -1) == layout::kCompactWidthDp,
            L"layout.width_negative_work_area_does_not_cap");
        Check(layout::ClampWidthDp(layout::kPreviewWidthDp, 1000) == 1000,
            L"layout.width_narrow_work_area_caps");
        Check(layout::ClampWidthDp(layout::kPreviewWidthDp, layout::kPreviewWidthDp)
            == layout::kPreviewWidthDp, L"layout.width_work_area_boundary_is_identity");
        Check(layout::ClampWidthDp(layout::kPreviewWidthDp, layout::kPreviewWidthDp + 1)
            == layout::kPreviewWidthDp, L"layout.width_work_area_above_is_identity");
        // The work area wins even below the floor: a floor the monitor cannot show is not a floor.
        Check(layout::ClampWidthDp(layout::kCompactWidthDp, layout::kMinWidthDp - 1)
            == layout::kMinWidthDp - 1, L"layout.width_work_area_below_floor_still_wins");
        Check(layout::ClampWidthDp(std::numeric_limits<int>::max(),
            std::numeric_limits<int>::max()) == std::numeric_limits<int>::max(),
            L"layout.width_int_max_is_not_overflowed");

        // CapWidthToRightEdgeDp is the rule that keeps the pill still while the right column grows:
        // guide 3.1 lets the surface extend rightwards only as far as the work area allows, and the
        // compact width is the point past which there is nothing left to give up.
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, 1920) == layout::kPreviewWidthDp,
            L"layout.cap_room_fits_is_identity");
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, 946) == 946,
            L"layout.cap_narrow_room_is_the_room");
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, layout::kPreviewWidthDp)
            == layout::kPreviewWidthDp, L"layout.cap_room_boundary_is_identity");
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, layout::kPreviewWidthDp + 1)
            == layout::kPreviewWidthDp, L"layout.cap_room_above_is_identity");
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, layout::kPreviewWidthDp - 1)
            == layout::kPreviewWidthDp - 1, L"layout.cap_room_below_caps");
        // The compact width is the boundary: at it the cap still applies, one dp below the rule gives
        // up because the pill itself would have to shrink and move.
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, layout::kCompactWidthDp)
            == layout::kCompactWidthDp, L"layout.cap_at_compact_width_caps");
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, layout::kCompactWidthDp - 1)
            == layout::kPreviewWidthDp, L"layout.cap_below_compact_width_yields");
        // An unanswered room query must not narrow anything -- same discipline as ClampWidthDp.
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, 0) == layout::kPreviewWidthDp,
            L"layout.cap_unknown_room_does_not_cap");
        Check(layout::CapWidthToRightEdgeDp(layout::kPreviewWidthDp, -1) == layout::kPreviewWidthDp,
            L"layout.cap_negative_room_does_not_cap");
        // The compact surface is never the one that shrinks: whatever the room, it stays put, which
        // is exactly the "search box does not move" guarantee guide 3.1 is protecting.
        int compactMoveViolations = 0;
        for (int const room : { -1, 0, 1, 419, 420, 739, 740, 946, 1120, 1920,
            std::numeric_limits<int>::max() }) {
            if (layout::CapWidthToRightEdgeDp(layout::kCompactWidthDp, room)
                != layout::kCompactWidthDp) {
                ++compactMoveViolations;
            }
        }
        Check(compactMoveViolations == 0, L"layout.cap_never_moves_the_pill",
            L"violations=" + std::to_wstring(compactMoveViolations));
        Check(layout::CapWidthToRightEdgeDp(std::numeric_limits<int>::max(),
            std::numeric_limits<int>::max()) == std::numeric_limits<int>::max(),
            L"layout.cap_int_max_is_not_overflowed");
        Check(layout::CapWidthToRightEdgeDp(std::numeric_limits<int>::max(), 1920) == 1920,
            L"layout.cap_int_max_into_known_room");
        // A narrowed surface must still carry a usable preview column -- the reason the cap is the
        // preferred response to a narrow right edge rather than repositioning the surface.
        Check(layout::PreviewColumnDp(946) >= layout::kPreviewColumnMinDp,
            L"layout.cap_narrow_room_still_fits_a_preview_column",
            L"column=" + std::to_wstring(layout::PreviewColumnDp(946)));
        int capViolations = 0;
        for (int const desired : { 419, 420, 740, 1120, std::numeric_limits<int>::max() }) {
            for (int const room : { -1, 0, 1, 739, 740, 946, 1120, 1920 }) {
                const int capped = layout::CapWidthToRightEdgeDp(desired, room);
                const bool identity = capped == desired;
                const bool tookRoom = capped == room;
                const int smaller = desired < room ? desired : room;
                if ((!identity && !tookRoom) || capped < smaller) {
                    ++capViolations;
                }
                if (tookRoom && !identity && room < layout::kCompactWidthDp) {
                    ++capViolations;
                }
            }
        }
        Check(capViolations == 0, L"layout.cap_is_desired_or_the_room",
            L"violations=" + std::to_wstring(capViolations));

        int widthViolations = 0;
        for (int const desired : { -5, 0, 1, 419, 420, 421, 740, 1120, 5000 }) {
            for (int const work : { -1, 0, 1, 300, 419, 420, 1024, 1920 }) {
                const int width = layout::ClampWidthDp(desired, work);
                // The exact model: lift to the floor, then let a known work area take over.  The
                // cap is the last word, so a monitor narrower than the floor wins -- which is the
                // one behaviour a "width is between floor and work area" phrasing would get wrong.
                const int minimum = desired >= layout::kMinWidthDp ? desired
                    : layout::kMinWidthDp;
                const int expected = work > 0 && minimum > work ? work : minimum;
                if (width != expected || width <= 0) {
                    ++widthViolations;
                }
            }
        }
        Check(widthViolations == 0, L"layout.width_is_the_floor_then_the_work_area",
            L"violations=" + std::to_wstring(widthViolations));

        // Preview column, golden: guide 3.2 asks for 35-45 percent on the right lifted to a minimum
        // usable width, and an even split once the surface cannot hold both.  kPreviewColumnMinDp is
        // 320, so the branch boundary sits at 640 and the point where 40 percent reaches the minimum
        // sits at 800; both are tested on either side.
        struct PreviewRow
        {
            int widthDp;
            int columnDp;
            wchar_t const* label;
        };
        constexpr PreviewRow previewRows[] {
            { -1, 0, L"layout.preview_negative_width_is_zero" },
            { 0, 0, L"layout.preview_zero_width_is_zero" },
            { 1, 0, L"layout.preview_one_dp_splits_to_nothing" },
            { 419, 209, L"layout.preview_floor_width_splits_in_half" },
            { 420, 210, L"layout.preview_at_floor_splits_in_half" },
            { 639, 319, L"layout.preview_just_below_split_boundary_splits_in_half" },
            { 640, 320, L"layout.preview_at_split_boundary_lifts_to_minimum" },
            { 740, 320, L"layout.preview_compact_width_lifts_to_minimum" },
            { 799, 320, L"layout.preview_just_below_forty_percent_lifts_to_minimum" },
            { 800, 320, L"layout.preview_at_forty_percent_equals_minimum" },
            { 801, 320, L"layout.preview_just_above_forty_percent_is_still_minimum" },
            { 805, 322, L"layout.preview_above_forty_percent_takes_the_ratio" },
            { 1024, 409, L"layout.preview_common_laptop_width_takes_forty_percent" },
            { 1120, 448, L"layout.preview_design_width_takes_forty_percent" },
            { 1920, 768, L"layout.preview_wide_monitor_takes_forty_percent" },
        };
        for (PreviewRow const& row : previewRows) {
            const int column = layout::PreviewColumnDp(row.widthDp);
            Check(column == row.columnDp, row.label, L"width=" + std::to_wstring(row.widthDp)
                + L" actual=" + std::to_wstring(column) + L" expected="
                + std::to_wstring(row.columnDp));
        }
        // The two branches meet without a hole: the column never decreases as the surface widens.
        int monotoneViolations = 0;
        int previousColumn = -1;
        for (int width = 1; width <= 2048; width += 3) {
            const int column = layout::PreviewColumnDp(width);
            if (column < previousColumn || column > width || column < 0) {
                ++monotoneViolations;
            }
            previousColumn = column;
        }
        Check(monotoneViolations == 0, L"layout.preview_column_is_monotone_and_fits",
            L"violations=" + std::to_wstring(monotoneViolations));
        Check(layout::PreviewColumnDp(std::numeric_limits<int>::max()) > 0,
            L"layout.preview_int_max_does_not_overflow");
        // What the ratio buys on the width the launcher actually uses with the preview on: the list
        // keeps the majority of the surface, which is what keeps the rows readable.
        const int previewColumn = layout::PreviewColumnDp(layout::kPreviewWidthDp);
        const int listColumn = layout::kPreviewWidthDp - previewColumn;
        Check(previewColumn >= layout::kPreviewColumnMinDp, L"layout.preview_column_is_usable");
        Check(listColumn > previewColumn, L"layout.list_column_keeps_the_majority");
        Check(previewColumn * 100 <= layout::kPreviewWidthDp * 45,
            L"layout.preview_column_is_within_the_guide_ceiling");

        // Visible rows: the viewport before the list scrolls, negative and huge included.
        Check(layout::VisibleRowCount(std::numeric_limits<int>::min()) == 0,
            L"layout.rows_negative_is_empty");
        Check(layout::VisibleRowCount(-1) == 0, L"layout.rows_minus_one_is_empty");
        Check(layout::VisibleRowCount(0) == 0, L"layout.rows_zero_is_empty");
        Check(layout::VisibleRowCount(1) == 1, L"layout.rows_one_is_one");
        Check(layout::VisibleRowCount(layout::kVisibleRows - 1) == layout::kVisibleRows - 1,
            L"layout.rows_below_cap_is_identity");
        Check(layout::VisibleRowCount(layout::kVisibleRows) == layout::kVisibleRows,
            L"layout.rows_at_cap_is_identity");
        Check(layout::VisibleRowCount(layout::kVisibleRows + 1) == layout::kVisibleRows,
            L"layout.rows_above_cap_clamps");
        Check(layout::VisibleRowCount(std::numeric_limits<int>::max()) == layout::kVisibleRows,
            L"layout.rows_int_max_clamps");

        // Guide 2.6 S4: expanded browsing is the same surface with more rows, so the difference
        // between the two modes is a row count and nothing else.
        Check(layout::kExpandedVisibleRows > layout::kVisibleRows,
            L"layout.expanded_shows_more_rows");
        Check(layout::VisibleRowsFor(false) == layout::kVisibleRows,
            L"layout.rows_for_compact_is_the_guide_band");
        Check(layout::VisibleRowsFor(true) == layout::kExpandedVisibleRows,
            L"layout.rows_for_expanded_is_the_s4_capacity");

        // The bounding-box ceiling, restated from the constants so a retuned constant is caught.
        const int compactStandard = layout::kPillHeightDp + layout::kSlitDp + layout::kCardPaddingTopDp
            + layout::kTabRowHeightDp + layout::kVisibleRows * layout::kResultRowHeightDp
            + layout::kCardPaddingBottomDp;
        Check(layout::SurfaceHeightCeilingDp(false, layout::kResultRowHeightDp) == compactStandard,
            L"layout.ceiling_compact_standard_is_golden");
        const int compactDense = layout::kPillHeightDp + layout::kSlitDp + layout::kCardPaddingTopDp
            + layout::kTabRowHeightDp + layout::kVisibleRows * layout::kCompactRowHeightDp
            + layout::kCardPaddingBottomDp;
        Check(layout::SurfaceHeightCeilingDp(false, layout::kCompactRowHeightDp) == compactDense,
            L"layout.ceiling_compact_dense_is_golden");
        const int expandedStandard = layout::kPillHeightDp + layout::kSlitDp + layout::kCardPaddingTopDp
            + layout::kTabRowHeightDp + layout::kExpandedVisibleRows * layout::kResultRowHeightDp
            + layout::kCardPaddingBottomDp;
        Check(layout::SurfaceHeightCeilingDp(true, layout::kResultRowHeightDp) == expandedStandard,
            L"layout.ceiling_expanded_standard_is_golden");
        Check(layout::SurfaceHeightCeilingDp(true, layout::kCompactRowHeightDp)
            > layout::SurfaceHeightCeilingDp(false, layout::kCompactRowHeightDp),
            L"layout.ceiling_expanded_is_taller");
        // A row height that cannot be used is not an error the window host can act on: it falls
        // back to the standard row rather than collapsing the surface.
        Check(layout::SurfaceHeightCeilingDp(false, 0) == compactStandard,
            L"layout.ceiling_zero_row_falls_back");
        Check(layout::SurfaceHeightCeilingDp(false, -60) == compactStandard,
            L"layout.ceiling_negative_row_falls_back");
        Check(layout::SurfaceHeightCeilingDp(false, std::numeric_limits<int>::min()) == compactStandard,
            L"layout.ceiling_int_min_row_falls_back");
        // Widened multiply plus saturation: the exact row height where the product reaches the
        // ceiling, and one either side of it.
        const int saturatingRow = (layout::kMaxSurfaceHeightDp - layout::kPillHeightDp
            - layout::kSlitDp - layout::kCardPaddingTopDp - layout::kTabRowHeightDp
            - layout::kCardPaddingBottomDp) / layout::kExpandedVisibleRows;
        Check(layout::SurfaceHeightCeilingDp(true, saturatingRow - 1) < layout::kMaxSurfaceHeightDp,
            L"layout.ceiling_just_below_saturation_is_exact");
        Check(layout::SurfaceHeightCeilingDp(true, saturatingRow) == layout::kMaxSurfaceHeightDp,
            L"layout.ceiling_at_saturation");
        Check(layout::SurfaceHeightCeilingDp(true, saturatingRow + 1) == layout::kMaxSurfaceHeightDp,
            L"layout.ceiling_above_saturation_saturates");
        Check(layout::SurfaceHeightCeilingDp(true, std::numeric_limits<int>::max())
            == layout::kMaxSurfaceHeightDp, L"layout.ceiling_int_max_row_saturates");
        Check(layout::SurfaceHeightCeilingDp(false, std::numeric_limits<int>::max())
            == layout::kMaxSurfaceHeightDp, L"layout.ceiling_compact_int_max_row_saturates");

        // Guide 6.1 with the preview open: the inspector column asks for a card body, and the ask is
        // only real when it exceeds what the result rows already pay for.
        Check(layout::kPreviewBoxMinDp < layout::kPreviewBoxMaxDp,
            L"layout.preview_band_has_a_floor_and_a_ceiling");
        Check(layout::PreviewBodyDemandDp(420, 300, 0) == 0,
            L"layout.preview_demand_no_content_asks_for_nothing");
        Check(layout::PreviewBodyDemandDp(420, 300, -1) == 0,
            L"layout.preview_demand_negative_content_asks_for_nothing");
        Check(layout::PreviewBodyDemandDp(420, 300, -600) == 0,
            L"layout.preview_demand_large_negative_content_asks_for_nothing");
        // The rows already bought this much body, so opening the preview must not add a pixel.
        Check(layout::PreviewBodyDemandDp(600, 300, 300) == 0,
            L"layout.preview_demand_exactly_covered_by_rows_is_zero");
        Check(layout::PreviewBodyDemandDp(601, 300, 300) == 0,
            L"layout.preview_demand_one_over_covered_by_rows_is_zero");
        Check(layout::PreviewBodyDemandDp(599, 300, 300) == 600,
            L"layout.preview_demand_just_past_the_rows_is_the_body");
        // The wanted height is clamped into the band before the chrome is added, so neither an empty
        // snippet nor a whole manual drives the window.
        Check(layout::PreviewBodyDemandDp(0, 300, layout::kPreviewBoxMinDp)
            == 300 + layout::kPreviewBoxMinDp, L"layout.preview_demand_at_the_floor_is_golden");
        Check(layout::PreviewBodyDemandDp(0, 300, layout::kPreviewBoxMaxDp)
            == 300 + layout::kPreviewBoxMaxDp, L"layout.preview_demand_at_the_ceiling_is_golden");
        Check(layout::PreviewBodyDemandDp(0, 300, layout::kPreviewBoxMinDp - 1)
            == 300 + layout::kPreviewBoxMinDp, L"layout.preview_demand_below_the_floor_clamps_up");
        Check(layout::PreviewBodyDemandDp(0, 300, layout::kPreviewBoxMaxDp + 1)
            == 300 + layout::kPreviewBoxMaxDp, L"layout.preview_demand_above_the_ceiling_clamps_down");
        Check(layout::PreviewBodyDemandDp(0, 300, 1) == 300 + layout::kPreviewBoxMinDp,
            L"layout.preview_demand_one_pixel_clamps_to_the_floor");
        Check(layout::PreviewBodyDemandDp(0, 0, layout::kPreviewBoxMaxDp) == layout::kPreviewBoxMaxDp,
            L"layout.preview_demand_without_chrome_is_the_box");
        // A measurement that has not happened yet is zero, not a negative number the surface owes.
        Check(layout::PreviewBodyDemandDp(0, -50, 200) == 200,
            L"layout.preview_demand_negative_chrome_is_free");
        Check(layout::PreviewBodyDemandDp(-10, 0, layout::kPreviewBoxMinDp) == layout::kPreviewBoxMinDp,
            L"layout.preview_demand_negative_list_body_is_no_cover");
        Check(layout::PreviewBodyDemandDp(0, 0, std::numeric_limits<int>::max())
            == layout::kPreviewBoxMaxDp, L"layout.preview_demand_int_max_wanted_clamps");
        Check(layout::PreviewBodyDemandDp(0, std::numeric_limits<int>::max(), layout::kPreviewBoxMaxDp)
            == layout::kMaxSurfaceHeightDp, L"layout.preview_demand_int_max_chrome_saturates");
        Check(layout::PreviewBodyDemandDp(std::numeric_limits<int>::max(), 300,
            layout::kPreviewBoxMaxDp) == 0, L"layout.preview_demand_int_max_list_body_is_covered");

        // The same bounding box the rows are measured in, so the two demands are comparable and one
        // work-area clamp covers both.
        Check(layout::PreviewSurfaceCeilingDp(0) == 0, L"layout.preview_ceiling_no_demand_is_no_box");
        Check(layout::PreviewSurfaceCeilingDp(-1) == 0,
            L"layout.preview_ceiling_negative_demand_is_no_box");
        Check(layout::PreviewSurfaceCeilingDp(200) == layout::kPillHeightDp + layout::kSlitDp
            + layout::kCardPaddingTopDp + layout::kTabRowHeightDp + 200 + layout::kCardPaddingBottomDp,
            L"layout.preview_ceiling_is_golden");
        // An inspector asking for exactly one screen of rows has to produce exactly the card the rows
        // would have produced, or the two halves of the geometry pass are measuring different boxes.
        Check(layout::PreviewSurfaceCeilingDp(layout::kVisibleRows * layout::kResultRowHeightDp)
            == layout::SurfaceHeightCeilingDp(false, layout::kResultRowHeightDp),
            L"layout.preview_ceiling_matches_the_rows_it_replaces");
        Check(layout::PreviewSurfaceCeilingDp(201) > layout::PreviewSurfaceCeilingDp(200),
            L"layout.preview_ceiling_grows_with_the_demand");
        Check(layout::PreviewSurfaceCeilingDp(4096) == layout::kMaxSurfaceHeightDp,
            L"layout.preview_ceiling_at_the_limit_saturates");
        Check(layout::PreviewSurfaceCeilingDp(std::numeric_limits<int>::max())
            == layout::kMaxSurfaceHeightDp, L"layout.preview_ceiling_int_max_saturates");

        // Paging one answer.  The first page is exactly one viewport, which is the whole design: the
        // card holds what a person can see and asks for the rest only when they run out of rows.  The
        // multiply is widened and saturated rather than wrapped because the page counter climbs with
        // every scroll to the bottom of a long answer, and an overflow here would hand the render pass
        // a negative window.
        Check(layout::PagedRowWindow(0, layout::kVisibleRows) == 0,
            L"layout.page_window_no_pages_is_no_rows");
        Check(layout::PagedRowWindow(-1, layout::kVisibleRows) == 0,
            L"layout.page_window_negative_pages_is_no_rows");
        Check(layout::PagedRowWindow(std::numeric_limits<int>::min(), layout::kVisibleRows) == 0,
            L"layout.page_window_int_min_pages_is_no_rows");
        Check(layout::PagedRowWindow(1, 0) == 0, L"layout.page_window_no_page_rows_is_no_rows");
        Check(layout::PagedRowWindow(1, -layout::kResultRowHeightDp) == 0,
            L"layout.page_window_negative_page_rows_is_no_rows");
        Check(layout::PagedRowWindow(std::numeric_limits<int>::max(), 0) == 0,
            L"layout.page_window_int_max_pages_without_rows_is_no_rows");
        Check(layout::PagedRowWindow(1, layout::kVisibleRows) == layout::kVisibleRows,
            L"layout.page_window_first_page_is_one_viewport");
        Check(layout::PagedRowWindow(1, layout::kExpandedVisibleRows) == layout::kExpandedVisibleRows,
            L"layout.page_window_first_page_expanded_is_one_viewport");
        Check(layout::PagedRowWindow(2, layout::kVisibleRows)
            == 2 * layout::kVisibleRows, L"layout.page_window_second_page_is_two_viewports");
        Check(layout::PagedRowWindow(3, layout::kVisibleRows) > layout::PagedRowWindow(2, layout::kVisibleRows),
            L"layout.page_window_grows_with_the_page");
        Check(layout::PagedRowWindow(1, 1) == 1, L"layout.page_window_one_by_one_is_one");
        // The cap, and one row either side of it: the last window the render pass may be asked for,
        // the exact product that reaches it, and the first product that has to be clamped down.
        const int capBelowPages = (layout::kMaxRowWindow - 1) / layout::kVisibleRows;
        Check(layout::PagedRowWindow(capBelowPages, layout::kVisibleRows)
            == layout::kMaxRowWindow - 1, L"layout.page_window_one_below_the_cap_is_exact");
        Check(layout::PagedRowWindow(capBelowPages + 1, layout::kVisibleRows)
            == layout::kMaxRowWindow, L"layout.page_window_one_above_the_cap_saturates");
        const int exactCapRows = layout::kVisibleRows + 1;
        Check(layout::PagedRowWindow(layout::kMaxRowWindow / exactCapRows - 1, exactCapRows)
            == layout::kMaxRowWindow - exactCapRows, L"layout.page_window_two_below_the_cap_is_exact");
        Check(layout::PagedRowWindow(layout::kMaxRowWindow / exactCapRows, exactCapRows)
            == layout::kMaxRowWindow, L"layout.page_window_exactly_at_the_cap_is_the_cap");
        Check(layout::PagedRowWindow(std::numeric_limits<int>::max(), 1) == layout::kMaxRowWindow,
            L"layout.page_window_int_max_pages_saturates");
        Check(layout::PagedRowWindow(std::numeric_limits<int>::max(), std::numeric_limits<int>::max())
            == layout::kMaxRowWindow, L"layout.page_window_int_max_product_saturates_without_overflow");

        // The footer appears at the point where the card can no longer show everything it knows about
        // the question.  An answer that fits the page needs no footer: what is on screen IS the answer.
        Check(!layout::ShowsResultTray(0, layout::kVisibleRows),
            L"layout.tray_no_results_shows_nothing");
        Check(!layout::ShowsResultTray(-1, layout::kVisibleRows),
            L"layout.tray_negative_total_shows_nothing");
        Check(!layout::ShowsResultTray(layout::kVisibleRows - 1, layout::kVisibleRows),
            L"layout.tray_one_below_a_page_shows_nothing");
        Check(!layout::ShowsResultTray(layout::kVisibleRows, layout::kVisibleRows),
            L"layout.tray_exactly_a_page_shows_nothing");
        Check(layout::ShowsResultTray(layout::kVisibleRows + 1LL, layout::kVisibleRows),
            L"layout.tray_one_above_a_page_shows_the_total");
        Check(layout::ShowsResultTray(static_cast<long long>(layout::kMaxRowWindow), layout::kVisibleRows),
            L"layout.tray_deep_answer_shows_the_total");
        Check(!layout::ShowsResultTray(1, 0), L"layout.tray_without_page_rows_shows_nothing");
        Check(!layout::ShowsResultTray(layout::kMaxRowWindow, -layout::kVisibleRows),
            L"layout.tray_with_negative_page_rows_shows_nothing");
        Check(!layout::ShowsResultTray(layout::VisibleRowsFor(false), layout::VisibleRowsFor(false)),
            L"layout.tray_full_page_needs_no_footer");

        // Where the next page has to be brought in.  A list that does not scroll is not "at the end",
        // and the tolerance is one row so the page arrives before the wheel hits a wall.
        const double endPage = static_cast<double>(layout::kVisibleRows * layout::kResultRowHeightDp);
        const double endDeep = endPage * 3.0;
        const double endRow = static_cast<double>(layout::kResultRowHeightDp);
        Check(!layout::ScrolledNearEndDp(endPage, endPage, 0.0, endRow),
            L"layout.scroll_a_list_that_does_not_scroll_is_never_at_the_end");
        Check(!layout::ScrolledNearEndDp(endPage + 1.0, endPage, 0.0, 0.0),
            L"layout.scroll_one_pixel_of_extent_still_does_not_scroll");
        Check(!layout::ScrolledNearEndDp(endPage + 2.0, endPage, 0.0, 0.0),
            L"layout.scroll_at_the_top_of_a_scrolling_list_is_not_at_the_end");
        Check(layout::ScrolledNearEndDp(endPage + 2.0, endPage, 2.0, 0.0),
            L"layout.scroll_exactly_at_the_bottom_is_at_the_end");
        Check(!layout::ScrolledNearEndDp(endPage + 2.0, endPage, 1.0, 0.0),
            L"layout.scroll_one_pixel_above_the_bottom_is_not");
        Check(layout::ScrolledNearEndDp(endPage + 2.0, endPage, 3.0, 0.0),
            L"layout.scroll_past_the_bottom_is_at_the_end");
        const double endFloor = endDeep - endPage - endRow;
        Check(layout::ScrolledNearEndDp(endDeep, endPage, endFloor, endRow),
            L"layout.scroll_tolerance_edge_is_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, endPage, endFloor - 1.0, endRow),
            L"layout.scroll_one_below_the_tolerance_is_not_at_the_end");
        Check(layout::ScrolledNearEndDp(endDeep, endPage, endFloor + 1.0, endRow),
            L"layout.scroll_one_above_the_tolerance_is_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, endPage, -1.0, endRow),
            L"layout.scroll_negative_offset_counts_from_the_top");
        Check(!layout::ScrolledNearEndDp(endDeep, endPage, endFloor, -endRow),
            L"layout.scroll_negative_tolerance_is_no_tolerance");
        Check(!layout::ScrolledNearEndDp(endDeep, endPage, endFloor, -1.0e9),
            L"layout.scroll_huge_negative_tolerance_is_no_tolerance");
        Check(!layout::ScrolledNearEndDp(0.0, endPage, 0.0, endRow),
            L"layout.scroll_no_extent_is_not_at_the_end");
        Check(!layout::ScrolledNearEndDp(-endPage, endPage, 0.0, endRow),
            L"layout.scroll_negative_extent_is_not_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, 0.0, endDeep, endRow),
            L"layout.scroll_no_viewport_is_not_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, -endPage, endDeep, endRow),
            L"layout.scroll_negative_viewport_is_not_at_the_end");
        const double notANumber = std::numeric_limits<double>::quiet_NaN();
        Check(!layout::ScrolledNearEndDp(notANumber, endPage, 0.0, endRow),
            L"layout.scroll_nan_extent_is_not_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, notANumber, 0.0, endRow),
            L"layout.scroll_nan_viewport_is_not_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, endPage, notANumber, endRow),
            L"layout.scroll_nan_offset_is_not_at_the_end");
        Check(!layout::ScrolledNearEndDp(endDeep, endPage, 0.0, notANumber),
            L"layout.scroll_nan_tolerance_keeps_the_real_answer");
        Check(!layout::ScrolledNearEndDp(std::numeric_limits<double>::infinity(), endPage, 0.0, endRow),
            L"layout.scroll_infinite_extent_is_never_at_the_end");
        Check(layout::ScrolledNearEndDp(endDeep, endPage, std::numeric_limits<double>::infinity(), endRow),
            L"layout.scroll_infinite_offset_is_at_the_end");

        // The wheel is the page request when the page is the whole card.  Nothing held means no
        // page to pull, a scrolling list only pages at its end, the preview shape pages at any
        // downward notch, and a gesture that already spent its page stays quiet.
        Check(!layout::WheelPullsNextPage(false, false, false, false),
            L"layout.wheel_nothing_held_pulls_no_page");
        Check(!layout::WheelPullsNextPage(false, true, true, false),
            L"layout.wheel_nothing_held_at_end_pulls_no_page");
        Check(!layout::WheelPullsNextPage(true, true, false, false),
            L"layout.wheel_scrolling_list_not_at_end_pulls_nothing");
        Check(layout::WheelPullsNextPage(true, true, true, false),
            L"layout.wheel_scrolling_list_at_end_pulls_a_page");
        Check(layout::WheelPullsNextPage(true, false, false, false),
            L"layout.wheel_preview_page_pulls_without_extent");
        Check(!layout::WheelPullsNextPage(true, true, true, true),
            L"layout.wheel_consumed_gesture_pulls_nothing");
        Check(!layout::WheelPullsNextPage(true, false, false, true),
            L"layout.wheel_consumed_preview_gesture_pulls_nothing");

        // The one-page-per-gesture gate has a second door: a continuous scroll never lets the settle
        // timer fire, so a spent page re-opens on the clock alone.  A gate that was never spent is
        // open, a non-positive cooldown disables the gate, and a clock that went backwards keeps it
        // closed rather than trusting a negative age.
        Check(layout::WheelPageCooldownElapsed(false, 0, 200),
            L"layout.wheel_cooldown_not_consumed_is_open");
        Check(layout::WheelPageCooldownElapsed(false, -1, 200),
            L"layout.wheel_cooldown_not_consumed_ignores_the_clock");
        Check(!layout::WheelPageCooldownElapsed(true, 199, 200),
            L"layout.wheel_cooldown_199ms_stays_closed");
        Check(layout::WheelPageCooldownElapsed(true, 200, 200),
            L"layout.wheel_cooldown_200ms_reopens");
        Check(layout::WheelPageCooldownElapsed(true, 201, 200),
            L"layout.wheel_cooldown_201ms_reopens");
        Check(!layout::WheelPageCooldownElapsed(true, 0, 200),
            L"layout.wheel_cooldown_zero_age_stays_closed");
        Check(!layout::WheelPageCooldownElapsed(true, -1, 200),
            L"layout.wheel_cooldown_negative_age_stays_closed");
        Check(!layout::WheelPageCooldownElapsed(true, std::numeric_limits<long long>::min(), 200),
            L"layout.wheel_cooldown_clock_floor_stays_closed");
        Check(layout::WheelPageCooldownElapsed(true, 1, 0),
            L"layout.wheel_cooldown_zero_disables_the_gate");
        Check(layout::WheelPageCooldownElapsed(true, 1, -1),
            L"layout.wheel_cooldown_negative_disables_the_gate");
        Check(!layout::WheelPageCooldownElapsed(true, 1, std::numeric_limits<long long>::max()),
            L"layout.wheel_cooldown_huge_cooldown_stays_closed");
        Check(layout::WheelPageCooldownElapsed(true, std::numeric_limits<long long>::max(),
                std::numeric_limits<long long>::max()),
            L"layout.wheel_cooldown_max_age_and_cooldown_reopen");

        // The footer is one bounded line of ink, charged to the ceiling of the card rather than paid
        // for out of the rows -- so a full page stays a full page when the total turns up.
        Check(layout::kTrayHeightDp > 0 && layout::kTrayHeightDp < layout::kResultRowHeightDp,
            L"layout.tray_height_is_one_line_cheaper_than_a_row");
        Check(layout::kMaxRowWindow > layout::kExpandedVisibleRows,
            L"layout.row_window_cap_outranks_one_expanded_page");

        // Guide 3.1: a short work area shortens what is visible under the anchor; it never moves the
        // surface up, and an unanswered monitor query is not a limit.
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 0, 0) == compactStandard,
            L"layout.height_unknown_work_area_does_not_cap");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, -1, 0) == compactStandard,
            L"layout.height_negative_work_area_does_not_cap");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 4000, 0) == compactStandard,
            L"layout.height_tall_work_area_keeps_the_ceiling");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 400, 0) == 400,
            L"layout.height_short_work_area_caps");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 400, 100) == 300,
            L"layout.height_anchor_offset_is_subtracted");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 400, -10) == 400,
            L"layout.height_negative_anchor_offset_is_free");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 1000, -10) == compactStandard,
            L"layout.height_negative_offset_cannot_exceed_the_ceiling");
        // The pill is the floor: an anchor at or below the work-area bottom still shows the search
        // box rather than a zero-height surface.
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 400, 400) == layout::kPillHeightDp,
            L"layout.height_anchor_at_bottom_keeps_the_pill");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 400, 500) == layout::kPillHeightDp,
            L"layout.height_anchor_below_bottom_keeps_the_pill");
        Check(layout::ClampHeightToWorkAreaDp(0, 4000, 0) == layout::kPillHeightDp,
            L"layout.height_zero_ceiling_clamps_to_the_pill");
        Check(layout::ClampHeightToWorkAreaDp(-1, 4000, 0) == layout::kPillHeightDp,
            L"layout.height_negative_ceiling_clamps_to_the_pill");
        Check(layout::ClampHeightToWorkAreaDp(layout::kPillHeightDp - 1, 4000, 0)
            == layout::kPillHeightDp, L"layout.height_ceiling_below_pill_clamps");
        Check(layout::ClampHeightToWorkAreaDp(layout::kPillHeightDp, 4000, 0) == layout::kPillHeightDp,
            L"layout.height_pill_ceiling_is_identity");
        // Boundary: the anchor offset that leaves exactly the ceiling, and one dp either side.
        const int exactOffset = 4000 - compactStandard;
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 4000, exactOffset - 1)
            == compactStandard, L"layout.height_offset_just_below_leaves_the_ceiling");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 4000, exactOffset) == compactStandard,
            L"layout.height_offset_at_boundary_is_the_ceiling");
        Check(layout::ClampHeightToWorkAreaDp(compactStandard, 4000, exactOffset + 1)
            == compactStandard - 1, L"layout.height_offset_past_boundary_loses_one_dp");
        // A 32-bit work area height must not overflow the subtraction.
        Check(layout::ClampHeightToWorkAreaDp(compactStandard,
            std::numeric_limits<int>::max(), 0) == compactStandard,
            L"layout.height_int_max_work_area_does_not_overflow");
        Check(layout::ClampHeightToWorkAreaDp(std::numeric_limits<int>::max(), 1000, 0) == 1000,
            L"layout.height_int_max_ceiling_is_capped");
    }

    void TestLauncherGeometryLogic()
    {
        using namespace omni::insights;
        constexpr int idle = 49;
        constexpr int ceiling = 550;
        constexpr int slack = 32;
        const LauncherHeightPolicy policy{ idle, ceiling, slack };

        // Empty box: the pill, whatever number produced it.
        const LauncherHeightDecision below = DecideLauncherHeight(policy, 10, 400, true);
        Check(below.action == LauncherHeightAction::ApplyIdle, L"geometry.below_idle_folds");
        Check(below.heightDp == idle, L"geometry.below_idle_height_is_idle");
        
        const LauncherHeightDecision atIdle = DecideLauncherHeight(policy, idle, 400, true);
        Check(atIdle.action == LauncherHeightAction::ApplyIdle, L"geometry.at_idle_folds");

        // First card of a session establishes the floor, from a session that never opened one and
        // from a session that opened the pill.
        const LauncherHeightDecision first = DecideLauncherHeight(policy, 300, 0, true);
        Check(first.action == LauncherHeightAction::Apply, L"geometry.first_request_applies");
        Check(first.heightDp == 300, L"geometry.first_request_height");
        
        const LauncherHeightDecision fromPill = DecideLauncherHeight(policy, idle + 1, idle, false);
        Check(fromPill.action == LauncherHeightAction::Apply, L"geometry.pill_to_card_applies");
        Check(fromPill.heightDp == idle + 1, L"geometry.pill_to_card_is_not_deferred");

        // Clamping is the policy's job, not the caller's.
        const LauncherHeightDecision over = DecideLauncherHeight(policy, ceiling + 4000, idle, true);
        Check(over.heightDp == ceiling, L"geometry.above_ceiling_clamps");
        
        Check(over.action == LauncherHeightAction::Apply, L"geometry.above_ceiling_applies");

        // Growth is immediate, and equal is growth enough to re-assert the floor.
        const LauncherHeightDecision grew = DecideLauncherHeight(policy, 400, 300, false);
        Check(grew.action == LauncherHeightAction::Apply, L"geometry.growth_applies");
        
        const LauncherHeightDecision equal = DecideLauncherHeight(policy, 300, 300, false);
        Check(equal.action == LauncherHeightAction::Apply, L"geometry.equal_applies");
        Check(equal.heightDp == 300, L"geometry.equal_height");
        

        // The hysteresis band is inclusive at its edge and one dp past it.
        const LauncherHeightDecision atSlack = DecideLauncherHeight(policy, 300 - slack, 300, true);
        Check(atSlack.action == LauncherHeightAction::None, L"geometry.slack_edge_is_ignored");
        Check(atSlack.heightDp == 300, L"geometry.slack_edge_keeps_committed");
        
        const LauncherHeightDecision underSlack = DecideLauncherHeight(policy, 300 - slack + 1, 300, true);
        Check(underSlack.action == LauncherHeightAction::None, L"geometry.inside_slack_is_ignored");
        const LauncherHeightDecision pastSlack = DecideLauncherHeight(policy, 300 - slack - 1, 300, true);
        Check(pastSlack.action == LauncherHeightAction::Defer, L"geometry.past_slack_defers");
        Check(pastSlack.heightDp == 300 - slack - 1, L"geometry.past_slack_height");
        

        // A fold is not allowed while a generation is still streaming, however big the difference.
        const LauncherHeightDecision streaming = DecideLauncherHeight(policy, 140, 550, false);
        Check(streaming.action == LauncherHeightAction::None, L"geometry.streaming_never_folds");
        Check(streaming.heightDp == 550, L"geometry.streaming_keeps_committed");
        const LauncherHeightDecision settled = DecideLauncherHeight(policy, 140, 550, true);
        Check(settled.action == LauncherHeightAction::Defer, L"geometry.final_folds_after_pause");

        // Repaired policies: a non-positive idle would make the pill vanish, a ceiling under the
        // idle height would make every growth a fold, and a negative slack would disable the band.
        const LauncherHeightDecision pillCommitted = DecideLauncherHeight(policy, 400, 0, true);
        Check(pillCommitted.action == LauncherHeightAction::Apply, L"geometry.no_card_commits_apply");
        const LauncherHeightPolicy noIdle{ 0, ceiling, slack };
        const LauncherHeightDecision repairedIdle = DecideLauncherHeight(noIdle, 0, 400, true);
        Check(repairedIdle.action == LauncherHeightAction::ApplyIdle, L"geometry.zero_idle_still_folds");
        Check(repairedIdle.heightDp == 1, L"geometry.zero_idle_folds_to_one");
        const LauncherHeightPolicy tinyCeiling{ idle, idle - 9, slack };
        const LauncherHeightDecision repairedCeiling = DecideLauncherHeight(tinyCeiling, 100, 400, true);
        Check(repairedCeiling.action == LauncherHeightAction::ApplyIdle, L"geometry.ceiling_below_idle_is_repaired");
        const LauncherHeightPolicy noSlack{ idle, ceiling, -5 };
        const LauncherHeightDecision repairedSlack = DecideLauncherHeight(noSlack, 299, 300, true);
        Check(repairedSlack.action == LauncherHeightAction::Defer, L"geometry.negative_slack_is_repaired");

        // Where a fold lands.  A shrink with the merge timer armed is the only state that may wait.
        LauncherFoldInputs fold{};
        fold.haveHoldTimer = true;
        Check(DecideLauncherFold(fold) == LauncherFoldDisposition::Park,
            L"geometry.fold_shrink_parks");

        // Growth with no reveal running is still a fold for the merge timer: a burst of growth is
        // exactly what the short merge exists for.
        fold.growing = true;
        Check(DecideLauncherFold(fold) == LauncherFoldDisposition::Park,
            L"geometry.fold_grow_parks");

        // Growth inside a running reveal is settled -- the window is already being resized.
        fold.revealRunning = true;
        Check(DecideLauncherFold(fold) == LauncherFoldDisposition::Commit,
            L"geometry.fold_grow_in_reveal_commits");

        // A shrink inside a running reveal is not: the ramp is already heading somewhere smaller.
        fold.growing = false;
        Check(DecideLauncherFold(fold) == LauncherFoldDisposition::Park,
            L"geometry.fold_shrink_in_reveal_parks");

        // Two invariants over all 256 flag combinations, which is every state the gate can see: a
        // fold with no timer has nowhere to wait, and an explicit tab click never queues.  Neither
        // is a restatement of the gate -- they are the two promises the gate must keep.
        bool foldNeverParksWithoutTimer = true;
        bool foldExplicitClickNeverParks = true;
        for (int mask = 0; mask < 256; ++mask) {
            LauncherFoldInputs state{};
            state.immediate = (mask & 1) != 0;
            state.animate = (mask & 2) != 0;
            state.shapeChange = (mask & 4) != 0;
            state.growing = (mask & 8) != 0;
            state.revealRunning = (mask & 16) != 0;
            state.releasingPreviewBody = (mask & 32) != 0;
            state.flushingParkedHeight = (mask & 64) != 0;
            state.haveHoldTimer = (mask & 128) != 0;
            if (!state.haveHoldTimer
                && DecideLauncherFold(state) != LauncherFoldDisposition::Commit) {
                foldNeverParksWithoutTimer = false;
            }
            state.immediate = true;
            if (DecideLauncherFold(state) != LauncherFoldDisposition::Commit) {
                foldExplicitClickNeverParks = false;
            }
        }
        Check(foldNeverParksWithoutTimer, L"geometry.fold_never_parks_without_timer");
        Check(foldExplicitClickNeverParks, L"geometry.fold_explicit_click_never_parks");

        // A tab click's settled marker may fold exactly one frame: the final batch of its own
        // generation.  Provisional frames, superseded generations and the no-click sentinel never do.
        Check(LauncherFoldBatchIsSettled(true, 5, 5), L"geometry.settled_final_generation_folds");
        Check(!LauncherFoldBatchIsSettled(false, 5, 5),
            L"geometry.settled_provisional_does_not_fold");
        Check(!LauncherFoldBatchIsSettled(true, 4, 5),
            L"geometry.settled_older_generation_does_not_fold");
        Check(!LauncherFoldBatchIsSettled(true, 6, 5),
            L"geometry.settled_newer_generation_does_not_fold");
        Check(!LauncherFoldBatchIsSettled(true, 5, 0),
            L"geometry.settled_zero_marker_does_not_fold");
        Check(!LauncherFoldBatchIsSettled(true, 0, 0),
            L"geometry.settled_zero_sentinel_never_folds");
        Check(LauncherFoldBatchIsSettled(true, std::numeric_limits<std::uint64_t>::max(),
                std::numeric_limits<std::uint64_t>::max()),
            L"geometry.settled_max_generation_folds");

        // Only a frame that is the whole answer may spend that marker.  A page turn is more of the
        // same answer and a provisional projection is not the answer at all, so the effective rule
        // RenderResults applies is the conjunction, tested here over every input combination.
        Check(LauncherFoldFrameMaySpendMarker(true, false), L"geometry.settled_final_may_spend");
        Check(!LauncherFoldFrameMaySpendMarker(false, false),
            L"geometry.settled_provisional_may_not_spend");
        Check(!LauncherFoldFrameMaySpendMarker(true, true),
            L"geometry.settled_page_turn_may_not_spend");
        Check(!LauncherFoldFrameMaySpendMarker(false, true),
            L"geometry.settled_provisional_page_turn_may_not_spend");
        auto spendsMarker = [](bool finalBatch, bool pageExtension, std::uint64_t generation,
            std::uint64_t marker)
        {
            return LauncherFoldFrameMaySpendMarker(finalBatch, pageExtension)
                && LauncherFoldBatchIsSettled(finalBatch, generation, marker);
        };
        Check(spendsMarker(true, false, 7, 7), L"geometry.settled_daemon_final_spends_marker");
        Check(!spendsMarker(true, true, 7, 7),
            L"geometry.settled_page_turn_keeps_marker");
        Check(!spendsMarker(false, false, 7, 7),
            L"geometry.settled_projection_keeps_marker");
        Check(!spendsMarker(true, false, 6, 7),
            L"geometry.settled_superseded_keeps_marker");
        Check(!spendsMarker(true, false, 7, 0),
            L"geometry.settled_no_click_keeps_marker");

        // A zero-row batch only means "nothing found" when a question was actually asked.  The
        // predicate exists so the card holds its body for the frame in which the answer is still
        // arriving instead of folding to chrome and growing back; every combination is checked.
        Check(!LauncherAnswerStillArriving(true, 0, false),
            L"geometry.blank_query_owes_pill_not_body");
        Check(LauncherAnswerStillArriving(false, 0, false),
            L"geometry.pending_answer_is_still_arriving");
        Check(!LauncherAnswerStillArriving(false, 0, true),
            L"geometry.confirmed_zero_is_an_answer");
        Check(!LauncherAnswerStillArriving(false, 1, false),
            L"geometry.one_row_is_not_arriving");
        Check(!LauncherAnswerStillArriving(true, 0, true),
            L"geometry.blank_query_with_notice_is_not_arriving");
        Check(!LauncherAnswerStillArriving(true, 3, false),
            L"geometry.blank_query_with_rows_is_not_arriving");
        Check(LauncherAnswerStillArriving(false, -1, false),
            L"geometry.negative_rows_are_treated_as_empty");
        Check(!LauncherAnswerStillArriving(false, std::numeric_limits<int>::max(), false),
            L"geometry.max_rows_is_not_arriving");

        // The held body: what the committed rectangle has left after the bands already on screen,
        // floored at one row and capped at the ceiling the caller already clamped to.
        Check(LauncherHeldBodyDp(554, 106, 60, 448) == 448,
            L"geometry.held_body_is_ceiling_when_committed_is_taller");
        Check(LauncherHeldBodyDp(554, 160, 60, 394) == 394,
            L"geometry.held_body_accounts_for_status_band");
        Check(LauncherHeldBodyDp(340, 106, 60, 448) == 234,
            L"geometry.held_body_is_committed_minus_bands");
        Check(LauncherHeldBodyDp(56, 106, 60, 448) == 60,
            L"geometry.held_body_floors_at_one_row");
        Check(LauncherHeldBodyDp(56, 106, 60, 10) == 10,
            L"geometry.held_body_ceiling_wins_over_floor");
        Check(LauncherHeldBodyDp(0, 0, 0, 0) == 0, L"geometry.held_body_zero_zero");
        Check(LauncherHeldBodyDp(-5, 0, 0, 448) == 0,
            L"geometry.held_body_negative_committed_floors_at_zero");
        Check(LauncherHeldBodyDp(554, 600, 60, 448) == 60,
            L"geometry.held_body_bands_taller_than_card_still_one_row");
        Check(LauncherHeldBodyDp(std::numeric_limits<int>::max(), std::numeric_limits<int>::min(),
                60, 448) == 448,
            L"geometry.held_body_widens_before_subtracting");
        Check(LauncherHeldBodyDp(std::numeric_limits<int>::min(), std::numeric_limits<int>::max(),
                60, 448) == 60,
            L"geometry.held_body_extreme_negative_floors");
    }

    // The silhouette box list: the shape it cuts, the merge that keeps it short, and every refusal.
    // The oracle here is the textbook definition -- a rounded rectangle is the inner rectangle
    // inflated by a disc of radius r, so a pixel centre is inside when its distance to the inner
    // rectangle is at most r -- which shares no arithmetic with the incremental edge expression the
    // header uses.  Agreement between the two is therefore evidence rather than tautology.
    void TestLauncherSpanLogic()
    {
        using omni::insights::AppendRoundedLauncherSpans;
        using omni::insights::LauncherSpan;
        using omni::insights::MaxLauncherSpanEdgePx;
        using omni::insights::MaxLauncherSpans;

        // One box per kept pixel row, straight off the definition, with no offset applied.
        auto referenceRows = [](int width, int height, int radius)
        {
            std::vector<LauncherSpan> rows;
            int r = radius > 0 ? radius : 0;
            const int cap = (width < height ? width : height) / 2;
            if (r > cap) {
                r = cap;
            }
            const double radiusD = static_cast<double>(r);
            const double squared = radiusD * radiusD;
            const double innerRight = static_cast<double>(width) - radiusD;
            const double innerBottom = static_cast<double>(height) - radiusD;
            for (int y = 0; y < height; ++y) {
                const double cy = static_cast<double>(y) + 0.5;
                const double dy = cy < radiusD ? radiusD - cy
                    : (cy > innerBottom ? cy - innerBottom : 0.0);
                int left = width;
                int right = 0;
                for (int x = 0; x < width; ++x) {
                    const double cx = static_cast<double>(x) + 0.5;
                    const double dx = cx < radiusD ? radiusD - cx
                        : (cx > innerRight ? cx - innerRight : 0.0);
                    if (dx * dx + dy * dy > squared) {
                        continue;
                    }
                    if (x < left) {
                        left = x;
                    }
                    right = x + 1;
                }
                if (right > left) {
                    rows.push_back(LauncherSpan{ left, y, right, y + 1 });
                }
            }
            return rows;
        };

        // Paint a span list into a grid so two lists can be compared as pixel sets.
        auto rasterize = [](std::vector<LauncherSpan> const& spans, int width, int height,
            int offsetX, int offsetY)
        {
            std::vector<unsigned char> grid(static_cast<std::size_t>(width) * static_cast<std::size_t>(height), 0);
            for (LauncherSpan const& span : spans) {
                for (int y = span.top; y < span.bottom; ++y) {
                    for (int x = span.left; x < span.right; ++x) {
                        const int gx = x - offsetX;
                        const int gy = y - offsetY;
                        if (gx < 0 || gy < 0 || gx >= width || gy >= height) {
                            continue;
                        }
                        grid[static_cast<std::size_t>(gy) * static_cast<std::size_t>(width)
                            + static_cast<std::size_t>(gx)] = 1;
                    }
                }
            }
            return grid;
        };

        // The silhouette itself, at the sizes this launcher really cuts.
        struct SpanShapeCase
        {
            int width;
            int height;
            int radius;
            int offsetX;
            int offsetY;
            wchar_t const* name;
        };
        const SpanShapeCase shapes[] = {
            { 34, 34, 17, 0, 0, L"spans.shape_capsule_no_offset" },
            { 66, 66, 33, 1, 1, L"spans.shape_pill_at_one_fifty" },
            { 40, 24, 8, 3, 7, L"spans.shape_card_small_offset" },
            { 41, 25, 12, 2, 2, L"spans.shape_odd_edges" },
            { 20, 20, 1, 0, 0, L"spans.shape_radius_one" },
            { 20, 20, 999, 0, 0, L"spans.shape_radius_clamped_to_half" },
            { 1, 1, 0, 0, 0, L"spans.shape_single_pixel" },
            { 1, 1, 4, 0, 0, L"spans.shape_single_pixel_radius_clamped" },
            { 3, 3, 1, 1, 1, L"spans.shape_three_across" },
            { 5, 9, 2, 0, 4, L"spans.shape_tall_narrow" },
            { 12, 4, 0, 0, 0, L"spans.shape_sharp_corner" },
        };
        for (SpanShapeCase const& shape : shapes) {
            std::vector<LauncherSpan> reference =
                referenceRows(shape.width, shape.height, shape.radius);
            std::vector<LauncherSpan> spans;
            AppendRoundedLauncherSpans(shape.width, shape.height, shape.radius,
                shape.offsetX, shape.offsetY, spans);
            const std::vector<unsigned char> wanted =
                rasterize(reference, shape.width, shape.height, 0, 0);
            const std::vector<unsigned char> got =
                rasterize(spans, shape.width, shape.height, shape.offsetX, shape.offsetY);
            Check(wanted == got, shape.name);

            // Merging may only fold whole rows: the number of boxes is the number of distinct runs
            // of consecutive rows that share both edges, and never anything else.
            std::size_t runs = 0;
            for (std::size_t index = 0; index < reference.size(); ++index) {
                if (index == 0
                    || reference[index].left != reference[index - 1].left
                    || reference[index].right != reference[index - 1].right
                    || reference[index].top != reference[index - 1].bottom) {
                    ++runs;
                }
            }
            Check(spans.size() == runs, shape.name);
        }

        // Every box is real and inside the rectangle that was asked for.
        bool inBounds = true;
        bool ordered = true;
        for (SpanShapeCase const& shape : shapes) {
            std::vector<LauncherSpan> spans;
            AppendRoundedLauncherSpans(shape.width, shape.height, shape.radius,
                shape.offsetX, shape.offsetY, spans);
            for (std::size_t index = 0; index < spans.size(); ++index) {
                LauncherSpan const& span = spans[index];
                if (span.right <= span.left || span.bottom <= span.top
                    || span.left < shape.offsetX || span.top < shape.offsetY
                    || span.right > shape.offsetX + shape.width
                    || span.bottom > shape.offsetY + shape.height) {
                    inBounds = false;
                }
                if (index > 0 && (span.top < spans[index - 1].bottom
                    || span.top == spans[index - 1].top)) {
                    ordered = false;
                }
            }
        }
        Check(inBounds, L"spans.boxes_are_inside_the_requested_rectangle");
        Check(ordered, L"spans.boxes_are_ordered_and_disjoint");

        // The regression the merge exists to fix: comparing the stored (offset) box against the raw
        // row edges can never match, so every row became its own box.  Offsetting must not change
        // how many boxes a shape costs, only where they sit.
        {
            std::vector<LauncherSpan> flat;
            std::vector<LauncherSpan> shifted;
            AppendRoundedLauncherSpans(520, 700, 18, 0, 0, flat);
            AppendRoundedLauncherSpans(520, 700, 18, 1, 2, shifted);
            Check(flat.size() == shifted.size(), L"spans.offset_does_not_change_the_box_count");
            bool sameShape = !flat.empty() && shifted.size() == flat.size();
            for (std::size_t index = 0; sameShape && index < flat.size(); ++index) {
                sameShape = shifted[index].left == flat[index].left + 1
                    && shifted[index].right == flat[index].right + 1
                    && shifted[index].top == flat[index].top + 2
                    && shifted[index].bottom == flat[index].bottom + 2;
            }
            Check(sameShape, L"spans.offset_shifts_every_box_and_nothing_else");

            // Straight-body rows are one box, so a card of this size costs its two caps plus a
            // handful, not one box per row.  700 rows is the ceiling this guard is about.
            Check(flat.size() < 100, L"spans.card_merges_into_the_two_caps");
            Check(flat.size() >= 18, L"spans.card_still_carries_both_caps");
        }

        // Refusals append nothing at all: a shape the window manager would reject is not worth a
        // partially described silhouette.
        auto refuses = [](int width, int height, int radius, int offsetX, int offsetY)
        {
            std::vector<LauncherSpan> spans;
            AppendRoundedLauncherSpans(width, height, radius, offsetX, offsetY, spans);
            return spans.empty();
        };
        Check(refuses(0, 10, 4, 0, 0), L"spans.refuses_zero_width");
        Check(refuses(-1, 10, 4, 0, 0), L"spans.refuses_negative_width");
        Check(refuses(10, 0, 4, 0, 0), L"spans.refuses_zero_height");
        Check(refuses(10, -1, 4, 0, 0), L"spans.refuses_negative_height");
        Check(refuses(0, 0, 0, 0, 0), L"spans.refuses_degenerate_everywhere");
        Check(refuses(MaxLauncherSpanEdgePx + 1, 10, 4, 0, 0), L"spans.refuses_edge_above_maximum");
        Check(refuses(10, MaxLauncherSpanEdgePx + 1, 4, 0, 0), L"spans.refuses_height_above_maximum");
        Check(!refuses(MaxLauncherSpanEdgePx, 10, 0, 0, 0), L"spans.accepts_edge_at_maximum");
        Check(refuses(10, 10, 4, -1, 0), L"spans.refuses_negative_offset_x");
        Check(refuses(10, 10, 4, 0, -1), L"spans.refuses_negative_offset_y");

        // A buffer that is already at the hard bound is left exactly as it was.
        {
            std::vector<LauncherSpan> full(MaxLauncherSpans, LauncherSpan{ 0, 0, 1, 1 });
            AppendRoundedLauncherSpans(40, 40, 8, 0, 0, full);
            Check(full.size() == MaxLauncherSpans, L"spans.full_buffer_gains_nothing");
            Check(full.back().right == 1, L"spans.full_buffer_keeps_its_last_box");
            std::vector<LauncherSpan> almost(MaxLauncherSpans - 1, LauncherSpan{ 0, 0, 1, 1 });
            AppendRoundedLauncherSpans(40, 40, 0, 0, 0, almost);
            Check(almost.size() == MaxLauncherSpans, L"spans.one_slot_left_is_used");
        }

        // The bound holds for a shape far bigger than any window, and it holds from whatever the
        // buffer already held: a call that would overrun stops at the cap instead of growing, so a
        // caller can never be talked into an unbounded box list.  (No rounded rectangle actually
        // needs this many boxes -- a 9000 px capsule merges down to a few thousand runs -- which is
        // why the bound is exercised from a partly full buffer rather than from a shape.)
        {
            std::vector<LauncherSpan> capped(MaxLauncherSpans / 2, LauncherSpan{ 0, 0, 1, 1 });
            const std::size_t before = capped.size();
            AppendRoundedLauncherSpans(9000, 9000, 4500, 0, 0, capped);
            Check(capped.size() == MaxLauncherSpans, L"spans.count_stops_at_the_hard_bound");
            Check(before < MaxLauncherSpans, L"spans.bound_test_starts_below_the_bound");
            std::vector<LauncherSpan> alone;
            AppendRoundedLauncherSpans(9000, 9000, 4500, 0, 0, alone);
            Check(!alone.empty() && alone.size() < MaxLauncherSpans,
                L"spans.a_real_capsule_stays_well_below_the_bound");
        }
    }

    void TestTypeFilterLogic()
    {
        CheckEq(std::wstring{ DefaultHotkey }, L"alt+2", L"hotkey.default");
        for (std::uint32_t index = 0u; index < TypeFilterCount; ++index) {
            Check(NormalizeTypeFilterIndex(index) == index,
                L"typefilter.valid_index_is_preserved");
        }
        Check(NormalizeTypeFilterIndex(TypeFilterCount) == 0u,
            L"typefilter.boundary_after_wraps");
        {
            const std::uint32_t maximum = std::numeric_limits<std::uint32_t>::max();
            Check(maximum == 4294967295u, L"typefilter.maximum_input_is_u32_max");
            CheckCount(NormalizeTypeFilterIndex(maximum), 3u,
                L"typefilter.maximum_index_normalizes");
        }
        Check(StepTypeFilterIndex(0u, true) == 1u,
            L"typefilter.forward_from_all_selects_document");
        Check(StepTypeFilterIndex(4u, true) == 5u,
            L"typefilter.forward_from_audio_selects_other");
        Check(StepTypeFilterIndex(5u, true) == 0u,
            L"typefilter.forward_from_other_wraps_to_all");
        Check(StepTypeFilterIndex(0u, false) == 5u,
            L"typefilter.backward_from_all_wraps_to_other");
        Check(StepTypeFilterIndex(5u, false) == 4u,
            L"typefilter.backward_from_other_selects_audio");
        Check(StepTypeFilterIndex(4u, false) == 3u,
            L"typefilter.backward_from_audio_selects_video");
        Check(StepTypeFilterIndex(TypeFilterCount + 2u, true) == 3u,
            L"typefilter.forward_normalizes_before_step");
        Check(StepTypeFilterIndex(std::numeric_limits<std::uint32_t>::max(), false) == 2u,
            L"typefilter.backward_maximum_normalizes_before_step");
        // The whole cycle a person sees when they hold Tab, spelled out in the order the mock lists
        // the tabs, so a reversed or skipping step fails here before it reaches a window.
        {
            std::wstring forward;
            std::uint32_t index = TypeFilterAll;
            for (std::uint32_t step = 0u; step < TypeFilterCount; ++step) {
                forward += TypeFilterName(index);
                index = StepTypeFilterIndex(index, true);
            }
            CheckEq(forward, L"全部文档图片视频音频其他", L"typefilter.forward_cycle_matches_the_mock_order");
            std::wstring backward;
            index = TypeFilterAll;
            for (std::uint32_t step = 0u; step < TypeFilterCount; ++step) {
                backward += TypeFilterName(index);
                index = StepTypeFilterIndex(index, false);
            }
            CheckEq(backward, L"全部其他音频视频图片文档", L"typefilter.backward_cycle_is_the_reverse_order");
        }
        // Which way the cycle runs is decided by the Shift bit, so the mask is part of the same
        // contract: the held bit alone counts.  0x0001 is what an idle Shift measures on a
        // Chinese-IME desktop (Shift is the 中/文 toggle), and the launcher measured the projected
        // per-thread key state reporting Shift as held with nothing pressed; both reversed every
        // step above, which is why the direction now comes from the hardware state instead.
        Check(!IsAsyncKeyStateHeld(0x0000u), L"keystate.idle_is_not_held");
        Check(!IsAsyncKeyStateHeld(0x0001u), L"keystate.toggle_bit_is_not_held");
        Check(!IsAsyncKeyStateHeld(0x7FFFu), L"keystate.largest_value_without_the_held_bit_is_not_held");
        Check(IsAsyncKeyStateHeld(0x8000u), L"keystate.held_bit_is_held");
        Check(IsAsyncKeyStateHeld(0xFFFFu), L"keystate.sign_extended_short_is_held");
        Check(TypeFilterName(0u) == L"全部", L"typefilter.all_has_authoritative_label");
        Check(TypeFilterName(1u) == L"文档", L"typefilter.document_has_authoritative_label");
        Check(TypeFilterName(2u) == L"图片", L"typefilter.image_has_authoritative_label");
        Check(TypeFilterName(3u) == L"视频", L"typefilter.video_has_authoritative_label");
        Check(TypeFilterName(4u) == L"音频", L"typefilter.audio_has_authoritative_label");
        Check(TypeFilterName(5u) == L"其他", L"typefilter.other_has_authoritative_label");
        // Tabs 1..4 are also the request the launcher sends now, so those extension sets are the
        // whole classification and the two derived tabs own none: the all tab takes every row, the
        // catch-all is whatever the named sets do not claim.
        Check(TypeFilterExtensions(TypeFilterAll).empty(), L"typefilter.all_owns_no_extension");
        Check(TypeFilterExtensions(TypeFilterOther).empty(), L"typefilter.other_owns_no_extension");
        CheckCount(TypeFilterExtensions(1u).size(), 15u, L"typefilter.document_extension_count");
        CheckEq(TypeFilterExtensions(1u)[0], L"pdf", L"typefilter.document_first_extension");
        CheckCount(TypeFilterExtensions(2u).size(), 10u, L"typefilter.image_extension_count");
        CheckEq(TypeFilterExtensions(2u)[0], L"png", L"typefilter.image_first_extension");
        CheckCount(TypeFilterExtensions(3u).size(), 6u, L"typefilter.video_extension_count");
        CheckEq(TypeFilterExtensions(3u)[0], L"mp4", L"typefilter.video_first_extension");
        CheckCount(TypeFilterExtensions(4u).size(), 6u, L"typefilter.audio_extension_count");
        CheckEq(TypeFilterExtensions(4u)[0], L"mp3", L"typefilter.audio_first_extension");
        // A stale index normalises instead of running off the end of the table.
        Check(TypeFilterExtensions(TypeFilterCount).empty(),
            L"typefilter.extension_index_wraps_to_all");
        CheckCount(TypeFilterExtensions(TypeFilterCount + 1u).size(), 15u,
            L"typefilter.extension_index_wraps_to_document");
        // 4294967295 % 6 == 3, so the largest index a caller can hand over names the video set
        // rather than running off the end of the table.
        CheckCount(TypeFilterExtensions(std::numeric_limits<std::uint32_t>::max()).size(), 6u,
            L"typefilter.extension_maximum_index_wraps");
        Check(TypeFilterIndexForHit(L"note", L"note.md") == 5u,
            L"typefilter.note_hit_is_other");
        Check(TypeFilterIndexForHit(L"file", L"report.pdf") == 1u,
            L"typefilter.pdf_is_document");
        // Every extension the backend ingests as plain text must reach the document tab; when it
        // did not, a txt hit was counted under 其他 and the batch histogram under-reported 文档.
        Check(TypeFilterIndexForHit(L"file", L"readme.txt") == 1u,
            L"typefilter.txt_is_document");
        Check(TypeFilterIndexForHit(L"file", L"README.TXT") == 1u,
            L"typefilter.txt_extension_case_folds");
        Check(TypeFilterIndexForHit(L"file", L"cn.srt") == 1u,
            L"typefilter.srt_is_document");
        Check(TypeFilterIndexForHit(L"file", L"page.html") == 1u,
            L"typefilter.html_is_document");
        Check(TypeFilterIndexForHit(L"file", L"page.htm") == 1u,
            L"typefilter.htm_is_document");
        Check(TypeFilterIndexForHit(L"file", L"app.log") == 1u,
            L"typefilter.log_is_document");
        Check(TypeFilterIndexForHit(L"file", L"book.epub") == 1u,
            L"typefilter.epub_is_document");
        Check(TypeFilterIndexForHit(L"file", L"PHOTO.JPG") == 2u,
            L"typefilter.image_extension_case_folds");
        // The ASCII fast path inside the extension fold: bench-results/gui-diag traced
        // 1.6 ms of one render pass to std::towlower per character, so everything below
        // U+0080 now folds by code point and nothing else.  Letters outside A-Z keep
        // their own identity, digits survive, and a non-ASCII stem still reaches the
        // ASCII extension that decides the tab.
        Check(TypeFilterIndexForHit(L"file", L"Clip.MkV") == 3u,
            L"typefilter.mixed_case_extension_folds");
        Check(TypeFilterIndexForHit(L"file", L"clip.AVI") == 3u,
            L"typefilter.fold_range_lower_edge_A_folds");
        Check(TypeFilterIndexForHit(L"file", L"track.WAV") == 4u,
            L"typefilter.fold_uppercase_three_letter_extension_folds");
        Check(TypeFilterIndexForHit(L"file", L"song.M4A") == 4u,
            L"typefilter.digit_in_uppercase_extension_survives");
        Check(TypeFilterIndexForHit(L"file", L"报告.MP4") == 3u,
            L"typefilter.non_ascii_stem_with_ascii_extension_still_matches");
        Check(TypeFilterIndexForHit(L"file", L"快照.") == 5u,
            L"typefilter.largest_ascii_control_extension_is_other");
        Check(TypeFilterIndexForHit(L"file", L"快照.") == 5u,
            L"typefilter.first_non_ascii_extension_is_other");
        Check(TypeFilterIndexForHit(L"file", L"ЖУР.ЖУР") == 5u,
            L"typefilter.non_ascii_uppercase_extension_is_other");
        Check(TypeFilterIndexForHit(L"file", L"clip.mkv") == 3u,
            L"typefilter.mkv_is_video");
        Check(TypeFilterIndexForHit(L"file", L"song.flac") == 4u,
            L"typefilter.flac_is_audio");
        Check(TypeFilterIndexForHit(L"file", L"archive.zst") == 5u,
            L"typefilter.unknown_extension_is_other");
        Check(TypeFilterIndexForHit(L"file", L"folder.d/file") == 5u,
            L"typefilter.dot_before_separator_is_other");
        Check(TypeFilterIndexForHit(L"file", L"archive") == 5u,
            L"typefilter.file_without_extension_is_other");
        // A dot in a directory name is not an extension: the last separator bounds the search.
        Check(TypeFilterIndexForHit(L"file", L"C:\\dir.v8\\notes") == 5u,
            L"typefilter.directory_dot_does_not_become_extension");
        Check(TypeFilterIndexForHit(L"file", L"C:\\dir.v8\\notes.tar") == 5u,
            L"typefilter.unknown_extension_after_directory_dot_is_other");
        Check(TypeFilterIndexForHit(L"file", L"photo.jpeg") == 2u,
            L"typefilter.jpeg_is_image");
        Check(TypeFilterIndexForHit(L"file", L"photo.jpg.exe") == 5u,
            L"typefilter.double_extension_is_other");
        Check(TypeFilterIndexForHit(L"file", L"\\\\nas\\share\\a.mp3") == 4u,
            L"typefilter.unc_path_extension_still_reads");
        Check(TypeFilterIndexForHit(L"file", L"archive.") == 5u,
            L"typefilter.empty_extension_is_other");
        Check(TypeFilterIndexForHit(L"file",
            std::wstring(L"a.") + std::wstring(MaxTypeFilterExtensionChars, L'a')) == 5u,
            L"typefilter.maximum_unknown_extension_is_other");
        Check(TypeFilterIndexForHit(L"file",
            std::wstring(L"a.") + std::wstring(MaxTypeFilterExtensionChars + 1u, L'a')) == 5u,
            L"typefilter.overlong_extension_is_rejected");
        // Which rows are on screen under a selected tab.  全部 keeps everything, which is what lets
        // the counts describe the batch the person is actually reading.
        Check(MatchesTypeFilter(TypeFilterAll, L"note", L"note.md"),
            L"typefilter.all_keeps_business_rows");
        Check(MatchesTypeFilter(TypeFilterAll, L"file", L"archive.zst"),
            L"typefilter.all_keeps_unknown_rows");
        Check(MatchesTypeFilter(1u, L"file", L"report.pdf"), L"typefilter.document_tab_keeps_pdf");
        Check(!MatchesTypeFilter(1u, L"file", L"clip.mkv"), L"typefilter.document_tab_drops_video");
        Check(!MatchesTypeFilter(1u, L"note", L"note.md"), L"typefilter.document_tab_drops_note");
        Check(MatchesTypeFilter(TypeFilterOther, L"note", L"note.md"),
            L"typefilter.other_tab_keeps_note");
        Check(MatchesTypeFilter(TypeFilterOther, L"file", L"archive.zst"),
            L"typefilter.other_tab_keeps_unknown");
        Check(!MatchesTypeFilter(TypeFilterOther, L"file", L"report.pdf"),
            L"typefilter.other_tab_drops_pdf");
        // A stale selection normalises rather than matching nothing: 6 is 全部 again, and the
        // largest u32 is 其他 -- the one tab a pdf never reaches.
        Check(MatchesTypeFilter(TypeFilterCount, L"file", L"archive.zst"),
            L"typefilter.match_index_wraps_to_all");
        Check(!MatchesTypeFilter(std::numeric_limits<std::uint32_t>::max(), L"file", L"report.pdf"),
            L"typefilter.match_maximum_index_wraps_to_other");

        // A row is never its own 全部, so a stray all-index is counted once, in the catch-all.
        CheckCount(NormalizeTypeFilterHitIndex(TypeFilterAll), 5u,
            L"typefilter.hit_index_all_becomes_other");
        CheckCount(NormalizeTypeFilterHitIndex(TypeFilterCount), 5u,
            L"typefilter.hit_index_wrapped_all_becomes_other");
        CheckCount(NormalizeTypeFilterHitIndex(2u), 2u, L"typefilter.hit_index_named_is_kept");
        CheckCount(NormalizeTypeFilterHitIndex(std::numeric_limits<std::uint32_t>::max()), 5u,
            L"typefilter.hit_index_maximum_normalizes");

        // The histogram is the mock's arithmetic: the first number is the whole batch and the five
        // named tabs partition it.
        {
            const std::array<std::size_t, TypeFilterCount> nothing
                = TypeFilterHistogram(std::span<const std::uint32_t>{});
            for (std::size_t index = 0u; index < TypeFilterCount; index += 1) {
                CheckCount(nothing[index], 0u, L"typefilter.histogram_of_nothing_is_zero");
            }

            // 图片 (4) on screen, and 2 + 4 + 1 + 0 + 2 = 全部 (9).
            const std::array<std::uint32_t, 9> batch{ 1u, 1u, 2u, 2u, 2u, 2u, 3u, 5u, 5u };
            const std::array<std::size_t, TypeFilterCount> counts
                = TypeFilterHistogram(batch);
            CheckCount(counts[0], 9u, L"typefilter.histogram_all_counts_the_batch");
            CheckCount(counts[1], 2u, L"typefilter.histogram_document_count");
            CheckCount(counts[2], 4u, L"typefilter.histogram_image_count");
            CheckCount(counts[3], 1u, L"typefilter.histogram_video_count");
            CheckCount(counts[4], 0u, L"typefilter.histogram_audio_is_empty");
            CheckCount(counts[5], 2u, L"typefilter.histogram_other_count");
            std::size_t named = 0u;
            for (std::size_t index = 1u; index < TypeFilterCount; index += 1) {
                named += counts[index];
            }
            CheckCount(counts[0], named, L"typefilter.histogram_named_tabs_partition_the_batch");

            // One row is the smallest batch that can say anything.
            const std::array<std::uint32_t, 1> single{ 4u };
            const std::array<std::size_t, TypeFilterCount> one = TypeFilterHistogram(single);
            CheckCount(one[0], 1u, L"typefilter.histogram_single_row_total");
            CheckCount(one[4], 1u, L"typefilter.histogram_single_row_audio");

            // A stray 全部 and an out-of-range index cannot break the partition identity, and the
            // largest input the render path can hand over still adds up.
            const std::array<std::uint32_t, 3> stray{ TypeFilterAll,
                std::numeric_limits<std::uint32_t>::max(), 1u };
            const std::array<std::size_t, TypeFilterCount> folded = TypeFilterHistogram(stray);
            CheckCount(folded[0], 3u, L"typefilter.histogram_stray_total");
            CheckCount(folded[5], 2u, L"typefilter.histogram_stray_lands_in_other");
            CheckCount(folded[1], 1u, L"typefilter.histogram_stray_keeps_document");

            std::vector<std::uint32_t> large;
            large.reserve(4096u);
            for (std::uint32_t index = 0u; index < 4096u; index += 1) {
                large.push_back(1u + index % 5u);
            }
            const std::array<std::size_t, TypeFilterCount> big = TypeFilterHistogram(large);
            CheckCount(big[0], 4096u, L"typefilter.histogram_large_batch_total");
            std::size_t bigNamed = 0u;
            for (std::size_t index = 1u; index < TypeFilterCount; index += 1) {
                bigNamed += big[index];
            }
            CheckCount(big[0], bigNamed, L"typefilter.histogram_large_batch_partitions");
            CheckCount(big[1], 820u, L"typefilter.histogram_large_batch_document");
            CheckCount(big[4], 819u, L"typefilter.histogram_large_batch_audio");
        }

        // "图片 (4)" -- exact, because a rounded count would break the sum above.
        CheckEq(TypeFilterTabLabel(2u, 4u), L"\u56fe\u7247 (4)", L"typefilter.label_matches_the_mock");
        CheckEq(TypeFilterTabLabel(4u, 0u), L"\u97f3\u9891 (0)", L"typefilter.label_zero_is_exact");
        CheckEq(TypeFilterTabLabel(0u, 12u), L"\u5168\u90e8 (12)", L"typefilter.label_all_counts_the_batch");
        CheckEq(TypeFilterTabLabel(1u, 9u), L"\u6587\u6863 (9)", L"typefilter.label_below_ten");
        CheckEq(TypeFilterTabLabel(1u, 10u), L"\u6587\u6863 (10)", L"typefilter.label_boundary_at_ten");
        CheckEq(TypeFilterTabLabel(1u, 99u), L"\u6587\u6863 (99)", L"typefilter.label_below_hundred");
        CheckEq(TypeFilterTabLabel(1u, 100u), L"\u6587\u6863 (100)", L"typefilter.label_at_hundred");
        CheckEq(TypeFilterTabLabel(1u, 1000u), L"\u6587\u6863 (1000)", L"typefilter.label_above_hundred");
        CheckEq(TypeFilterTabLabel(TypeFilterCount, 1u), L"\u5168\u90e8 (1)", L"typefilter.label_index_wraps");
        // The same wrap as the extensions above: 4294967295 % 6 == 3 is the video tab.
        CheckEq(TypeFilterTabLabel(std::numeric_limits<std::uint32_t>::max(), 2u),
            L"\u89c6\u9891 (2)", L"typefilter.label_maximum_index_wraps");
        CheckEq(TypeFilterTabLabel(3u, std::numeric_limits<std::size_t>::max()),
            L"\u89c6\u9891 (" + std::to_wstring(std::numeric_limits<std::size_t>::max()) + L")",
            L"typefilter.label_size_max_is_exact");
        CheckEq(TypeFilterTabLabelMore(2u, 4u), L"\u56fe\u7247 (4+)", L"typefilter.more_label_matches_the_mock");
        // A lower bound of zero carries no information -- it read as "this tab is empty" beside a
        // tab that answered with rows -- so a zero count falls back to the bare name.
        CheckEq(TypeFilterTabLabelMore(4u, 0u), L"\u97f3\u9891", L"typefilter.more_label_zero_is_no_bound");
        CheckEq(TypeFilterTabLabelMore(1u, 0u), L"\u6587\u6863", L"typefilter.more_label_zero_document");
        CheckEq(TypeFilterTabLabelMore(TypeFilterAll, 0u), L"\u5168\u90e8", L"typefilter.more_label_zero_all");
        CheckEq(TypeFilterTabLabelMore(TypeFilterCount, 0u), L"\u5168\u90e8",
            L"typefilter.more_label_zero_index_wraps");
        CheckEq(TypeFilterTabLabelMore(1u, 9u), L"\u6587\u6863 (9+)", L"typefilter.more_label_below_ten");
        CheckEq(TypeFilterTabLabelMore(1u, 10u), L"\u6587\u6863 (10+)", L"typefilter.more_label_boundary_at_ten");
        CheckEq(TypeFilterTabLabelMore(1u, 99u), L"\u6587\u6863 (99+)", L"typefilter.more_label_below_hundred");
        CheckEq(TypeFilterTabLabelMore(1u, 100u), L"\u6587\u6863 (100+)", L"typefilter.more_label_at_hundred");
        CheckEq(TypeFilterTabLabelMore(1u, 1000u), L"\u6587\u6863 (1000+)", L"typefilter.more_label_above_hundred");
        CheckEq(TypeFilterTabLabelMore(TypeFilterCount, 1u), L"\u5168\u90e8 (1+)", L"typefilter.more_label_index_wraps");
        CheckEq(TypeFilterTabLabelMore(std::numeric_limits<std::uint32_t>::max(), 2u),
            L"\u89c6\u9891 (2+)", L"typefilter.more_label_maximum_index_wraps");
        CheckEq(TypeFilterTabLabelMore(3u, std::numeric_limits<std::size_t>::max()),
            L"\u89c6\u9891 (" + std::to_wstring(std::numeric_limits<std::size_t>::max()) + L"+)",
            L"typefilter.more_label_size_max_is_a_lower_bound");
        // A tab name without a count: what the strip shows while the histogram belongs to another
        // query, so no digit may survive into it.
        CheckEq(TypeFilterTabName(2u), L"\u56fe\u7247", L"typefilter.name_only_label_has_no_count");
        CheckEq(TypeFilterTabName(TypeFilterAll), L"\u5168\u90e8", L"typefilter.name_only_all");
        CheckEq(TypeFilterTabName(std::numeric_limits<std::uint32_t>::max()), L"\u89c6\u9891",
            L"typefilter.name_only_index_wraps");
        // Tabs 1..4 are the request the launcher sends: one extension set per tab.  The sets have to
        // stay disjoint, inside the wire cap, bare and lowercase, or the daemon answer and the
        // client classification would disagree about which tab a row belongs to.
        for (std::uint32_t first = 1u; first < TypeFilterOther; first += 1u) {
            const std::span<wchar_t const* const> extensions = TypeFilterExtensions(first);
            Check(!extensions.empty(), L"typefilter.requested_tab_owns_extensions");
            Check(extensions.size() <= omni::ipc::MaxSearchFilters,
                L"typefilter.requested_tab_fits_the_wire_cap");
            for (wchar_t const* const extension : extensions) {
                const std::wstring_view value{ extension };
                Check(!value.empty() && value.find(L".") == std::wstring_view::npos,
                    L"typefilter.requested_extension_is_bare");
                Check(TypeFilterIndexForHit(L"file", std::wstring{ L"x." } + std::wstring{ value })
                    == first, L"typefilter.requested_extension_classifies_to_its_own_tab");
                for (std::uint32_t second = first + 1u; second < TypeFilterOther; second += 1u) {
                    bool shared = false;
                    for (wchar_t const* const other : TypeFilterExtensions(second)) {
                        shared = shared || value == std::wstring_view{ other };
                    }
                    Check(!shared, L"typefilter.extension_sets_are_disjoint");
                }
            }
        }
        // The two derived tabs send nothing, which is what keeps the catch-all expressible.
        Check(TypeFilterExtensions(TypeFilterAll).empty(),
            L"typefilter.all_tab_sends_no_extension_filter");
        Check(TypeFilterExtensions(TypeFilterOther).empty(),
            L"typefilter.other_tab_sends_no_extension_filter");
        // The tab reaches the wire: one Extension token per extension, lowercased, inside the cap.
        {
            omni::ipc::SearchFilters tabFilters;
            for (wchar_t const* const extension : TypeFilterExtensions(2u)) {
                tabFilters.extensions.emplace_back(extension);
            }
            const std::vector<omni::ipc::SearchFilterToken> plan
                = omni::ipc::PlanSearchFilters(tabFilters);
            CheckCount(plan.size(), TypeFilterExtensions(2u).size(),
                L"typefilter.image_tab_plans_one_token_per_extension");
            bool everyTokenIsAnExtension = true;
            for (omni::ipc::SearchFilterToken const& token : plan) {
                everyTokenIsAnExtension = everyTokenIsAnExtension
                    && token.kind == omni::ipc::SearchFilterTokenKind::Extension
                    && !token.text.empty();
            }
            Check(everyTokenIsAnExtension, L"typefilter.image_tab_plan_is_extension_only");
            omni::ipc::SearchFilters upper;
            upper.extensions.push_back(L"JPG");
            CheckEq(omni::ipc::PlanSearchFilters(upper).at(0).text, L"jpg",
                L"typefilter.extension_filter_is_lowercased");
            // A tab set on its own is inside the cap; two sets at once would not be, and the encoder
            // is the thing that refuses rather than the daemon.
            Check(TypeFilterExtensions(1u).size() <= omni::ipc::MaxSearchFilters,
                L"typefilter.document_tab_fits_the_wire_cap");
        }
    }

    SceneHit MakeScene(std::uint32_t startSeconds, std::wstring label, std::wstring text)
    {
        SceneHit scene;
        scene.startSeconds = startSeconds;
        scene.label = std::move(label);
        scene.text = std::move(text);
        return scene;
    }

    const InfoRow* FindRow(std::vector<InfoRow> const& rows, wchar_t const* label)
    {
        for (auto const& row : rows) {
            if (row.label == label) {
                return &row;
            }
        }
        return nullptr;
    }

    const RelatedSection* FindSection(
        std::vector<RelatedSection> const& sections, wchar_t const* title)
    {
        for (auto const& section : sections) {
            if (section.title == title) {
                return &section;
            }
        }
        return nullptr;
    }

    void RunBreadcrumb()
    {
        Check(Breadcrumb(L"").empty(), L"breadcrumb.empty_is_empty");
        Check(Breadcrumb(L"report.txt").empty(), L"breadcrumb.bare_name_has_no_location");

        auto const driveOnly = Breadcrumb(L"C:\\report.txt");
        CheckCount(driveOnly.size(), 1u, L"breadcrumb.drive_root_count");
        Check(driveOnly.size() == 1u && driveOnly[0].label == L"C:" && driveOnly[0].path == L"C:",
            L"breadcrumb.drive_root_value");

        auto const nested = Breadcrumb(L"C:\\Work\\Notes\\report.md");
        CheckCount(nested.size(), 3u, L"breadcrumb.nested_count");
        Check(nested.size() == 3u && nested[0].path == L"C:" && nested[1].path == L"C:\\Work"
            && nested[2].path == L"C:\\Work\\Notes", L"breadcrumb.nested_prefixes_are_addressable");
        Check(nested.size() == 3u && nested[2].label == L"Notes", L"breadcrumb.file_is_not_a_segment");

        auto const forward = Breadcrumb(L"C:/Work/Notes/report.md");
        CheckCount(forward.size(), 3u, L"breadcrumb.forward_slash_count");

        std::wstring doubled = L"C:\\\\Work\\\\\\\\Notes\\\\report.md";
        CheckCount(Breadcrumb(doubled).size(), 3u, L"breadcrumb.repeated_separators_collapse");

        auto const unc = Breadcrumb(L"\\\\fs01\\media\\movies\\a.mkv");
        CheckCount(unc.size(), 2u, L"breadcrumb.unc_count");
        Check(unc.size() == 2u && unc[0].label == L"fs01" && unc[0].path == L"\\\\fs01\\media",
            L"breadcrumb.unc_root_merges_server_and_share");
        Check(unc.size() == 2u && unc[1].path == L"\\\\fs01\\media\\movies",
            L"breadcrumb.unc_nested_path");

        std::wstring deep = L"C:";
        for (std::size_t index = 0; index < 40u; ++index) {
            deep += L"\\d" + std::to_wstring(index);
        }
        deep += L"\\leaf.txt";
        auto const capped = Breadcrumb(deep);
        CheckCount(capped.size(), MaxBreadcrumbSegments, L"breadcrumb.deep_path_capped");
        Check(capped.size() == MaxBreadcrumbSegments && capped[1].label == L"\x2026",
            L"breadcrumb.deep_path_has_collapse_marker");
        Check(!capped.empty() && capped.back().label == L"d39", L"breadcrumb.deep_path_keeps_tail");

        std::wstring pathological = L"C:";
        for (std::size_t index = 0; index < 5000u; ++index) {
            pathological += L"\\x";
        }
        Check(Breadcrumb(pathological).size() <= MaxBreadcrumbSegments,
            L"breadcrumb.pathological_input_stays_bounded");
        for (auto const& segment : Breadcrumb(pathological)) {
            if (segment.label.size() > 256u) {
                Check(false, L"breadcrumb.segment_label_unbounded");
                return;
            }
        }
        Check(true, L"breadcrumb.segment_labels_bounded");

        std::wstring longName = L"C:\\Work\\" + std::wstring(4000u, L'n');
        auto const longSegment = Breadcrumb(longName);
        Check(longSegment.size() <= MaxBreadcrumbSegments, L"breadcrumb.long_name_bounded");
        Check(std::all_of(longSegment.begin(), longSegment.end(),
            [](BreadcrumbSegment const& segment) { return segment.label.size() <= 256u; }),
            L"breadcrumb.long_name_clamped");
    }

    void RunMatches()
    {
        auto const plain = MakeHit(L"file", L"a.txt", L"C:\\a.txt");
        auto const empty = BuildMatches(plain);
        CheckCount(empty.size(), 1u, L"matches.no_evidence_yields_one_row");
        Check(!empty.empty() && !empty[0].snippet.empty() && empty[0].source.empty(),
            L"matches.no_evidence_explains_itself");

        auto paged = MakeHit(L"document", L"book.pdf", L"C:\\book.pdf");
        paged.evidenceLabel = L"\x6b63\x6587";
        paged.evidenceSnippet = L"a matched sentence";
        paged.page = 7u;
        auto const pagedEntries = BuildMatches(paged);
        Check(!pagedEntries.empty() && pagedEntries[0].source == L"PDF 正文"
            && pagedEntries[0].locator.find(L"7") != std::wstring::npos,
            L"matches.page_locator");
        CheckEq(pagedEntries.empty() ? std::wstring{} : pagedEntries[0].snippet,
            L"a matched sentence", L"matches.snippet_verbatim");

        auto timed = MakeHit(L"video", L"clip.mkv", L"C:\\clip.mkv");
        timed.evidenceLabel = L"OCR";
        timed.evidenceSnippet = L"frame text";
        timed.bestTimestampSeconds = 65u;
        auto const timedEntries = BuildMatches(timed);
        Check(!timedEntries.empty() && !timedEntries[0].locator.empty()
            && timedEntries[0].locator.find(L":") != std::wstring::npos,
            L"matches.timestamp_locator");

        auto scenesHit = MakeHit(L"video", L"clip.mkv", L"C:\\clip.mkv");
        for (std::uint32_t index = 0; index < 12u; ++index) {
            scenesHit.scenes.push_back(MakeScene(index * 10u, L"scene-" + std::to_wstring(index),
                L"dialogue " + std::to_wstring(index)));
        }
        auto const sceneEntries = BuildMatches(scenesHit);
        CheckCount(sceneEntries.size(), 12u, L"matches.one_entry_per_scene");
        Check(sceneEntries.size() == 12u && sceneEntries[0].source == L"scene-0",
            L"matches.scene_label_is_the_source");

        auto quiet = MakeHit(L"video", L"clip.mkv", L"C:\\clip.mkv");
        for (std::uint32_t index = 0; index < 5u; ++index) {
            quiet.scenes.push_back(MakeScene(index, L"", L""));
        }
        auto const quietEntries = BuildMatches(quiet);
        CheckCount(quietEntries.size(), 1u, L"matches.empty_scene_text_is_skipped");

        auto flooded = MakeHit(L"video", L"clip.mkv", L"C:\\clip.mkv");
        for (std::uint32_t index = 0; index < 200u; ++index) {
            flooded.scenes.push_back(MakeScene(index, L"s", L"body"));
        }
        Check(BuildMatches(flooded).size() <= MaxMatchEntries, L"matches.scene_flood_capped");

        auto extra = MakeHit(L"document", L"book.pdf", L"C:\\book.pdf");
        extra.evidenceSnippet = L"first hit";
        extra.extraMatches = 3u;
        auto const extraEntries = BuildMatches(extra);
        Check(extraEntries.size() == 2u && extraEntries.back().snippet.find(L"3") != std::wstring::npos,
            L"matches.extra_match_summary_appended");

        auto huge = MakeHit(L"document", L"book.pdf", L"C:\\book.pdf");
        huge.evidenceSnippet = std::wstring(5000u, L'x');
        Check(BuildMatches(huge).front().snippet.size() <= MaxSnippetChars,
            L"matches.snippet_clamped");
    }

    // RC doc preview PR-1: a body excerpt is re-typed after the container the backend
    // actually parsed, and every non-body label survives untouched.  The result row and
    // the inspector both read EvidenceSourceLabel, so naming is decided in exactly one
    // place and cannot drift between the two surfaces.
    void RunDocumentEvidence()
    {
        auto bodyHit = [](std::wstring const& name) {
            SearchResult hit = MakeHit(L"file", name, L"C:\\Docs\\" + name);
            hit.evidenceLabel = L"正文";
            hit.evidenceSnippet = L"a matched sentence";
            return hit;
        };

        auto paged = bodyHit(L"book.pdf");
        paged.page = 17u;
        auto const pagedEntries = BuildMatches(paged);
        Check(!pagedEntries.empty() && pagedEntries[0].source == L"PDF 正文",
            L"docevidence.pdf_body_is_typed");
        Check(!pagedEntries.empty() && pagedEntries[0].locator == L"第 17 页",
            L"docevidence.pdf_page_locator_preserved");

        auto const slideEntries = BuildMatches(bodyHit(L"deck.pptx"));
        Check(!slideEntries.empty() && slideEntries[0].source == L"演示文稿文本",
            L"docevidence.pptx_body_is_typed");
        Check(!slideEntries.empty() && slideEntries[0].locator.empty(),
            L"docevidence.pptx_invents_no_slide");
        auto positionedSlide = bodyHit(L"deck.pptx");
        positionedSlide.slide = 3u;
        auto const positionedEntries = BuildMatches(positionedSlide);
        Check(!positionedEntries.empty() && positionedEntries[0].locator == L"第 3 张幻灯片",
            L"docevidence.pptx_slide_locator_preserved");

        CheckEq(EvidenceSourceLabel(bodyHit(L"memo.docx")), L"Word 文档正文",
            L"docevidence.docx_body_is_typed");
        // Legacy OLE containers are never parsed by the daemon; the excerpt keeps the plain label.
        CheckEq(EvidenceSourceLabel(bodyHit(L"legacy.doc")), L"正文",
            L"docevidence.legacy_doc_keeps_plain_label");
        CheckEq(EvidenceSourceLabel(bodyHit(L"sheet.xlsx")), L"电子表格内容",
            L"docevidence.xlsx_body_is_typed");
        CheckEq(EvidenceSourceLabel(bodyHit(L"legacy.xls")), L"正文",
            L"docevidence.legacy_xls_keeps_plain_label");
        CheckEq(EvidenceSourceLabel(bodyHit(L"book.epub")), L"电子书正文",
            L"docevidence.epub_body_is_typed");
        CheckEq(EvidenceSourceLabel(bodyHit(L"page.html")), L"网页正文",
            L"docevidence.html_body_is_typed");
        CheckEq(EvidenceSourceLabel(bodyHit(L"page.htm")), L"网页正文",
            L"docevidence.htm_body_is_typed");
        CheckEq(EvidenceSourceLabel(bodyHit(L"notes.txt")), L"正文",
            L"docevidence.txt_keeps_plain_label");
        CheckEq(EvidenceSourceLabel(bodyHit(L"readme.md")), L"正文",
            L"docevidence.md_keeps_plain_label");
        CheckEq(EvidenceSourceLabel(bodyHit(L"trace.log")), L"正文",
            L"docevidence.log_keeps_plain_label");
        CheckEq(EvidenceSourceLabel(bodyHit(L"movie.srt")), L"正文",
            L"docevidence.srt_keeps_plain_label");

        // Case-insensitive extensions: Windows hands us whatever the file was named.
        CheckEq(EvidenceSourceLabel(bodyHit(L"A.PDF")), L"PDF 正文",
            L"docevidence.uppercase_pdf_is_typed");
        CheckEq(EvidenceSourceLabel(bodyHit(L"B.Docx")), L"Word 文档正文",
            L"docevidence.mixedcase_docx_is_typed");

        // Unknown or absent extensions are never dressed up as a document.
        CheckEq(EvidenceSourceLabel(bodyHit(L"blob.bin")), L"正文",
            L"docevidence.unknown_extension_keeps_label");
        CheckEq(EvidenceSourceLabel(bodyHit(L"no_extension")), L"正文",
            L"docevidence.missing_extension_keeps_label");
        auto const dotted = MakeHit(L"file", L"nested", L"C:\\Docs\\a.pdf\\nested");
        CheckEq(EvidenceSourceLabel(dotted), std::wstring{},
            L"docevidence.dot_directory_is_not_a_pdf");

        // only a body hit is re-typed; other provenance labels are evidence in themselves
        for (wchar_t const* label : { L"文件名", L"路径", L"OCR", L"扩展名",
                L"文件夹匹配", L"章节", L"相关内容" }) {
            auto hit = MakeHit(L"file", L"book.pdf", L"C:\\Docs\\book.pdf");
            hit.evidenceLabel = label;
            hit.evidenceSnippet = L"a matched sentence";
            std::wstring const labelText =
                std::wstring{ L"docevidence.non_body_label_kept:" } + label;
            CheckEq(EvidenceSourceLabel(hit), std::wstring{ label }, labelText.c_str());
        }

        // empty label counts as a body hit only when there is an excerpt to attribute
        auto silent = MakeHit(L"file", L"book.pdf", L"C:\\Docs\\book.pdf");
        silent.evidenceSnippet = L"a matched sentence";
        CheckEq(EvidenceSourceLabel(silent), L"PDF 正文",
            L"docevidence.empty_label_with_snippet_is_typed");
        CheckEq(EvidenceSourceLabel(MakeHit(L"file", L"book.pdf", L"C:\\Docs\\book.pdf")),
            std::wstring{}, L"docevidence.empty_label_without_snippet_stays_empty");

        // a document with a body label but no excerpt says so without inventing a snippet
        auto unquoted = MakeHit(L"file", L"book.pdf", L"C:\\Docs\\book.pdf");
        unquoted.evidenceLabel = L"正文";
        auto const unquotedEntries = BuildMatches(unquoted);
        CheckCount(unquotedEntries.size(), 1u, L"docevidence.no_snippet_yields_one_row");
        Check(!unquotedEntries.empty()
            && unquotedEntries[0].snippet.rfind(L"PDF 正文命中", 0u) == 0u,
            L"docevidence.no_snippet_explains_with_typed_label");

        // The row keeps the excerpt and the typed label in separate fields, so the excerpt
        // spends the whole body budget on its own and the label never eats into it.
        auto flooded = bodyHit(L"book.pdf");
        flooded.evidenceSnippet = std::wstring(5000u, L'x');
        auto const floodedEntries = BuildMatches(flooded);
        Check(!floodedEntries.empty() && floodedEntries[0].source == L"PDF 正文",
            L"docevidence.flooded_row_keeps_typed_label");
        Check(!floodedEntries.empty()
            && floodedEntries[0].snippet.size() == MaxSnippetChars,
            L"docevidence.snippet_budget_is_the_full_body_limit");
        Check(!floodedEntries.empty() && floodedEntries[0].snippet.size() <= MaxSnippetChars,
            L"docevidence.snippet_stays_inside_bound");

        // QuickLook: the inspector body opens with the same typed label and stays bounded
        auto const looked = BuildQuickLook(paged, std::wstring{}, false);
        Check(looked.body.rfind(L"PDF 正文：“", 0u) == 0u,
            L"docevidence.quicklook_body_opens_with_label");
        Check(looked.body.size() <= MaxSnippetChars,
            L"docevidence.quicklook_body_stays_inside_bound");
        Check(looked.imagePath.empty(), L"docevidence.quicklook_document_has_no_bitmap");
        Check(looked.body.find(L"a matched sentence") != std::wstring::npos,
            L"docevidence.quicklook_body_carries_the_excerpt");

        auto const floodedLook = BuildQuickLook(flooded, std::wstring{}, false);
        Check(floodedLook.body.size() <= MaxSnippetChars,
            L"docevidence.quicklook_clamped_body_stays_inside_bound");
        Check(floodedLook.body.rfind(L"PDF 正文：“", 0u) == 0u,
            L"docevidence.quicklook_clamped_body_opens_with_label");

        // an empty body label keeps the raw excerpt, unchanged from the previous behaviour
        auto bare = MakeHit(L"file", L"blob.bin", L"C:\\Docs\\blob.bin");
        bare.evidenceSnippet = L"raw excerpt";
        CheckEq(BuildQuickLook(bare, std::wstring{}, false).body, L"raw excerpt",
            L"docevidence.quicklook_untyped_body_is_verbatim");

        // a document with nothing indexed explains the gap instead of pretending it is empty
        auto const docSilent = MakeHit(L"file", L"book.pdf", L"C:\\Docs\\book.pdf");
        CheckEq(BuildQuickLook(docSilent, std::wstring{}, false).body,
            L"这个文档还没有可显示的正文片段。",
            L"docevidence.quicklook_document_without_body_explains");
        CheckEq(BuildQuickLook(MakeHit(L"file", L"a.bin", L"C:\\Data\\a.bin"), std::wstring{},
            false).body,
            L"这个项目没有可显示的预览内容。",
            L"docevidence.quicklook_non_document_wording_unchanged");
    }

    // PR-2: the document-body lane.  The inspector asks the daemon for a body only for the
    // families the backend parses, and renders the answer with one fixed sentence per status
    // and a bounded body, so a wire answer can never grow the column or be called a document
    // the index cannot hold.
    void RunDocumentPreview()
    {
        for (wchar_t const* name : { L"a.pdf", L"a.docx", L"a.pptx", L"a.xlsx", L"a.epub",
                L"a.htm", L"a.html", L"a.txt", L"a.md", L"a.log", L"a.srt" }) {
            std::wstring const label = std::wstring{ L"docpreview.wants_body:" } + name;
            Check(KindWantsDocumentPreview(L"file", std::wstring{ L"C:\\Docs\\" } + name),
                label.c_str());
        }
        // Windows hands back whatever case the file was named with.
        Check(KindWantsDocumentPreview(L"file", L"C:\\Docs\\A.PDF"),
            L"docpreview.uppercase_extension_wants_body");
        Check(KindWantsDocumentPreview(L"document", L"C:\\Docs\\B.Docx"),
            L"docpreview.document_kind_wants_body");
        // Legacy binary Office containers are OLE2, not OOXML: the daemon has no
        // adapter, so the inspector must not ask for a body in either case spelling.
        for (wchar_t const* name : { L"a.doc", L"a.ppt", L"a.xls", L"a.DOC", L"a.PPT",
                L"a.XLS" }) {
            std::wstring const label =
                std::wstring{ L"docpreview.legacy_ole_wants_nothing:" } + name;
            Check(!KindWantsDocumentPreview(L"file", std::wstring{ L"C:\\Docs\\" } + name),
                label.c_str());
        }
        Check(!KindWantsDocumentPreview(L"file", L"C:\\Docs\\blob.bin"),
            L"docpreview.unknown_extension_wants_nothing");
        Check(!KindWantsDocumentPreview(L"file", L"C:\\Docs\\no_extension"),
            L"docpreview.missing_extension_wants_nothing");
        // A directory is never asked for text, however its name ends.
        Check(!KindWantsDocumentPreview(L"folder", L"C:\\Docs\\notes.txt"),
            L"docpreview.folder_named_like_a_document_wants_nothing");
        Check(!KindWantsDocumentPreview(L"file", L"C:\\Docs\\notes.txt\\"),
            L"docpreview.trailing_separator_is_a_directory");
        Check(!KindWantsDocumentPreview(L"file", std::wstring{}),
            L"docpreview.empty_path_wants_nothing");
        Check(!KindWantsDocumentPreview(L"file", L"C:\\Docs\\a.pdf\\nested"),
            L"docpreview.dot_directory_is_not_a_document");

        auto content = [](omni::ipc::DocumentPreviewStatus status) {
            omni::ipc::DocumentPreviewContent value;
            value.objectId = 42u;
            value.path = L"C:\\Docs\\book.pdf";
            value.status = status;
            return value;
        };
        using omni::ipc::DocumentPreviewStatus;
        CheckEq(FormatDocumentPreview(content(DocumentPreviewStatus::NotIndexed)),
            L"该文件不在当前索引中。", L"docpreview.not_indexed_sentence");
        CheckEq(FormatDocumentPreview(content(DocumentPreviewStatus::Stale)),
            L"文件已变化，索引内容已过期；请稍后重试或重新索引。",
            L"docpreview.stale_sentence");
        CheckEq(FormatDocumentPreview(content(DocumentPreviewStatus::NoText)),
            L"该格式没有可提取的正文。", L"docpreview.no_text_sentence");
        CheckEq(FormatDocumentPreview(content(DocumentPreviewStatus::Unsupported)),
            L"暂不支持该预览模式。", L"docpreview.unsupported_sentence");
        CheckEq(FormatDocumentPreview(content(DocumentPreviewStatus::ExtractSkipped)),
            L"该文件因索引限制或解析失败未能提取正文；可用原程序打开。",
            L"docpreview.extract_skipped_sentence");

        // Ok with every locator shape: each prefix is the verified position and nothing else.
        omni::ipc::DocumentPreviewContent body = content(DocumentPreviewStatus::Ok);
        body.source = omni::ipc::DocumentPreviewSource::Segment;
        omni::ipc::DocumentPreviewSegment page;
        page.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Page;
        page.locator.page = 3u;
        page.text = L"page alpha";
        omni::ipc::DocumentPreviewSegment slide;
        slide.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Slide;
        slide.locator.slide = 2u;
        slide.text = L"slide beta";
        omni::ipc::DocumentPreviewSegment section;
        section.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Section;
        section.locator.section = L"第 2 章";
        section.text = L"section gamma";
        omni::ipc::DocumentPreviewSegment plain;
        plain.locator.kind = omni::ipc::DocumentPreviewLocatorKind::None;
        plain.text = L"plain delta";
        body.segments = { page, slide, section, plain };
        body.moreSegments = 2u;
        CheckEq(FormatDocumentPreview(body),
            L"第 3 页 · page alpha\n\n第 2 张幻灯片 · slide beta\n\n第 2 章 · section gamma\n\nplain delta"
            L"\n另有 2 处相关片段",
            L"docpreview.ok_body_carries_prefixes_and_trailer");

        // An empty segment is skipped whole: no blank paragraph and no dangling separator.
        omni::ipc::DocumentPreviewContent holed = content(DocumentPreviewStatus::Ok);
        holed.source = omni::ipc::DocumentPreviewSource::Segment;
        omni::ipc::DocumentPreviewSegment silent;
        silent.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Page;
        silent.locator.page = 9u;
        holed.segments = { silent, page };
        CheckEq(FormatDocumentPreview(holed), L"第 3 页 · page alpha",
            L"docpreview.empty_segment_is_skipped");

        // A section with no label names no position rather than an empty one.
        omni::ipc::DocumentPreviewContent unlabeled = content(DocumentPreviewStatus::Ok);
        unlabeled.source = omni::ipc::DocumentPreviewSource::Segment;
        omni::ipc::DocumentPreviewSegment bare;
        bare.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Section;
        bare.text = L"only text";
        unlabeled.segments = { bare };
        CheckEq(FormatDocumentPreview(unlabeled), L"only text",
            L"docpreview.labeless_section_writes_no_prefix");

        // The RC body-prefix fallback says it is the file opening, not the verified hit.
        omni::ipc::DocumentPreviewContent prefix = content(DocumentPreviewStatus::Ok);
        prefix.source = omni::ipc::DocumentPreviewSource::BodyPrefix;
        prefix.segments = { plain };
        CheckEq(FormatDocumentPreview(prefix),
            L"正文开头（未定位命中片段）\n\nplain delta",
            L"docpreview.body_prefix_is_labelled");
        Check(FormatDocumentPreview(prefix).find(L"\u53e6\u6709") == std::wstring::npos,
            L"docpreview.body_prefix_claims_no_extra_matches");

        // Ok with nothing to show is a sentence, not an empty column.
        CheckEq(FormatDocumentPreview(content(DocumentPreviewStatus::Ok)),
            L"该文档没有可显示的正文片段。", L"docpreview.ok_without_segments_explains");

        // The daemon's text budget plus our own prefixes and trailer still have a hard cap.
        omni::ipc::DocumentPreviewContent flooded = content(DocumentPreviewStatus::Ok);
        flooded.source = omni::ipc::DocumentPreviewSource::Segment;
        omni::ipc::DocumentPreviewSegment wall;
        wall.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Page;
        wall.locator.page = 1u;
        wall.text = std::wstring(20000u, L'x');
        flooded.segments = { wall };
        flooded.moreSegments = 999u;
        std::wstring const clamped = FormatDocumentPreview(flooded);
        Check(clamped.size() <= omni::ipc::MaxDocumentPreviewChars + 256u,
            L"docpreview.body_stays_inside_hard_bound");
        Check(clamped.rfind(L"第 1 页 · x", 0u) == 0u,
            L"docpreview.clamped_body_keeps_its_prefix");

        // A body the daemon proved is the last line, so a trailer is never cut from it alone.
        Check(clamped.find(L"另有 999 处相关片段") != std::wstring::npos,
            L"docpreview.clamped_body_keeps_the_trailer");

        // PR-5.4: the same answer split into the pieces the inspector paints.  The view must carry
        // the same status vocabulary, a label only where the engine proved one, and no more than
        // the segment cap the wire decoder enforces.
        auto const skippedView =
            BuildDocumentPreviewView(content(DocumentPreviewStatus::ExtractSkipped));
        CheckEq(skippedView.status, L"该文件因索引限制或解析失败未能提取正文；可用原程序打开。",
            L"docpreview.extract_skipped_view_sentence");
        Check(skippedView.pieces.empty() && skippedView.notice.empty()
            && skippedView.footer.empty() && !skippedView.HasContent(),
            L"docpreview.extract_skipped_view_carries_no_body");
        auto const statusOnly = BuildDocumentPreviewView(content(DocumentPreviewStatus::NotIndexed));
        CheckEq(statusOnly.status, L"该文件不在当前索引中。",
            L"docpreview.view_status_sentence");
        Check(statusOnly.pieces.empty() && statusOnly.notice.empty()
            && statusOnly.footer.empty() && !statusOnly.HasContent(),
            L"docpreview.view_status_carries_no_body");
        auto const unknownStatus = BuildDocumentPreviewView(
            content(static_cast<DocumentPreviewStatus>(99)));
        CheckEq(unknownStatus.status, L"暂不支持该预览模式。",
            L"docpreview.view_unknown_status_degrades");
        auto const view = BuildDocumentPreviewView(body);
        Check(view.status.empty() && view.notice.empty() && view.HasContent(),
            L"docpreview.view_ok_has_content");
        Check(view.pieces.size() == MaxPreviewPieces,
            L"docpreview.view_piece_count_is_capped");
        CheckEq(view.pieces[0].label, L"第 3 页", L"docpreview.view_page_label");
        CheckEq(view.pieces[0].text, L"page alpha", L"docpreview.view_page_text");
        CheckEq(view.pieces[1].label, L"第 2 张幻灯片",
            L"docpreview.view_slide_label");
        CheckEq(view.pieces[2].label, L"第 2 章", L"docpreview.view_section_label");
        CheckEq(view.footer, L"另有 2 处相关片段", L"docpreview.view_footer_reports_more");
        auto const bareView = BuildDocumentPreviewView(unlabeled);
        Check(bareView.pieces.size() == 1u && bareView.pieces[0].label.empty(),
            L"docpreview.view_labeless_section_writes_no_label");
        CheckEq(bareView.pieces[0].text, L"only text",
            L"docpreview.view_labeless_section_keeps_text");
        auto const prefixView = BuildDocumentPreviewView(prefix);
        CheckEq(prefixView.notice, L"正文开头（未定位命中片段）",
            L"docpreview.view_body_prefix_is_labelled");
        Check(prefixView.pieces.size() == 1u && prefixView.footer.empty(),
            L"docpreview.view_body_prefix_claims_no_extra_matches");
        auto const emptyView = BuildDocumentPreviewView(content(DocumentPreviewStatus::Ok));
        CheckEq(emptyView.status, L"该文档没有可显示的正文片段。",
            L"docpreview.view_ok_without_segments_explains");
        Check(emptyView.pieces.empty() && emptyView.footer.empty(),
            L"docpreview.view_ok_without_segments_drops_trailer");
        auto const floodedView = BuildDocumentPreviewView(flooded);
        std::size_t painted = floodedView.status.size() + floodedView.notice.size()
            + floodedView.footer.size();
        for (DocumentPreviewPiece const& piece : floodedView.pieces) {
            painted += piece.label.size() + piece.text.size();
        }
        Check(painted <= omni::ipc::MaxDocumentPreviewChars + 256u,
            L"docpreview.view_stays_inside_hard_bound");
        Check(floodedView.pieces.size() == 1u
            && floodedView.pieces[0].label == L"第 1 页",
            L"docpreview.view_clamped_piece_keeps_its_label");
        CheckEq(floodedView.footer, L"另有 999 处相关片段",
            L"docpreview.view_clamped_body_keeps_the_trailer");

        // A segment the daemon left empty is skipped whole here too, so the painter never emits an
        // empty paragraph between two pieces.
        auto const holedView = BuildDocumentPreviewView(holed);
        Check(holedView.pieces.size() == 1u && holedView.pieces[0].label == L"第 3 页",
            L"docpreview.view_empty_segment_is_skipped");

        // Budget boundary: a label that would leave no room for its own excerpt ends the body, so
        // the column never shows a heading with nothing under it.
        std::size_t const budget = omni::ipc::MaxDocumentPreviewChars + 256u;
        std::size_t const labelCost = 128u + 2u;
        omni::ipc::DocumentPreviewContent starved = content(DocumentPreviewStatus::Ok);
        starved.source = omni::ipc::DocumentPreviewSource::Segment;
        omni::ipc::DocumentPreviewSegment longLabel;
        longLabel.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Section;
        longLabel.locator.section = std::wstring(200u, L'L');
        longLabel.text = std::wstring(budget - labelCost - 1u, L'x');
        omni::ipc::DocumentPreviewSegment following;
        following.locator.kind = omni::ipc::DocumentPreviewLocatorKind::Page;
        following.locator.page = 7u;
        following.text = L"never painted";
        starved.segments = { longLabel, following };
        auto const starvedView = BuildDocumentPreviewView(starved);
        Check(starvedView.pieces.size() == 1u,
            L"docpreview.view_label_without_room_ends_the_body");
        Check(starvedView.pieces[0].label.size() == 128u,
            L"docpreview.view_section_label_is_clamped");
        Check(starvedView.pieces[0].text.size() == budget - labelCost - 1u,
            L"docpreview.view_starved_piece_is_not_clamped");

        // KI-2026-11-13-05: a BodyPrefix answer is the opening of the file, not a passage the
        // daemon proved.  A hit past the painted window must still reach the column, so the crop
        // keeps a bounded excerpt around the first Exact (red) or Similar (blue) span and reports
        // honestly that the position is ours, not the engine's.
        Check(prefixView.bodyPrefix, L"docpreview.view_body_prefix_flag_is_set");
        Check(!view.bodyPrefix, L"docpreview.view_segment_is_not_a_body_prefix");

        MatchCropResult const emptyCrop = CropToFirstMatch(L"", L"needle");
        Check(!emptyCrop.matched && !emptyCrop.cropped && emptyCrop.text.empty(),
            L"docpreview.crop_empty_text_keeps_text");
        MatchCropResult const emptyQueryCrop = CropToFirstMatch(L"plain delta", L"");
        Check(!emptyQueryCrop.matched && emptyQueryCrop.text == L"plain delta",
            L"docpreview.crop_empty_query_keeps_text");
        MatchCropResult const missCrop = CropToFirstMatch(L"nothing here", L"needle");
        Check(!missCrop.matched && !missCrop.cropped && missCrop.text == L"nothing here",
            L"docpreview.crop_no_match_keeps_text");
        MatchCropResult const startCrop = CropToFirstMatch(L"needle in the opening", L"needle");
        Check(startCrop.matched && !startCrop.cropped
                && startCrop.text == L"needle in the opening",
            L"docpreview.crop_hit_at_start_keeps_text");

        // A hit past the window keeps a bounded lead-in plus its own trailing context, never the
        // whole file.
        std::wstring const farText = std::wstring(3000u, L'x') + L" needle tail";
        MatchCropResult const farCrop = CropToFirstMatch(farText, L"needle");
        Check(farCrop.matched && farCrop.cropped
                && farCrop.text.size() <= MaxPreviewCropUnits,
            L"docpreview.crop_hit_far_keeps_a_bounded_window");
        Check(farCrop.text.find(L"needle tail") != std::wstring::npos,
            L"docpreview.crop_hit_far_keeps_the_hit_and_its_tail");
        Check(farCrop.text.size() < farText.size(),
            L"docpreview.crop_hit_far_drops_the_earlier_body");

        // Red outranks blue: an earlier near-miss must not drag the window away from the exact hit,
        // because the painter would then mark only the typo and the reader would still wonder why
        // the row matched.
        std::wstring const exactLater = L"activty" + std::wstring(3000u, L'x') + L" activity";
        MatchCropResult const exactLaterCrop = CropToFirstMatch(exactLater, L"activity");
        Check(exactLaterCrop.matched
                && exactLaterCrop.text.find(L"activity") != std::wstring::npos
                && exactLaterCrop.text.find(L"activty") == std::wstring::npos,
            L"docpreview.crop_prefers_exact_over_earlier_similar");
        MatchCropResult const similarOnly = CropToFirstMatch(L"the activty log", L"activity");
        Check(similarOnly.matched && !similarOnly.cropped
                && similarOnly.text == L"the activty log",
            L"docpreview.crop_similar_hit_is_reported");

        // The window is measured in UTF-16 units, so a cut must not land between a surrogate pair.
        std::wstring paired;
        paired.append(759u, L'x');
        paired.push_back(static_cast<wchar_t>(0xD83D));
        paired.push_back(static_cast<wchar_t>(0xDE00));
        paired.append(239u, L'x');
        paired += L"needle";
        MatchCropResult const pairedCrop = CropToFirstMatch(paired, L"needle");
        Check(pairedCrop.matched && !pairedCrop.text.empty()
                && !IsLowSurrogate(pairedCrop.text.front()),
            L"docpreview.crop_surrogate_pair_is_not_split");

        // Whitespace the cut exposed is trimmed, but never the hit itself.
        std::wstring const spaced = L"prefix" + std::wstring(300u, L' ') + L"needle";
        MatchCropResult const spacedCrop = CropToFirstMatch(spaced, L"needle");
        Check(spacedCrop.matched && spacedCrop.text == L"needle",
            L"docpreview.crop_leading_whitespace_is_trimmed");

        // The locator only touches the unverified opening; a Segment answer keeps the engine's own
        // notice and excerpts intact.
        DocumentPreviewView located = prefixView;
        LocateDocumentPreviewMatch(located, L"delta");
        CheckEq(located.notice, L"正文片段（命中词已标出，位置未验证）",
            L"docpreview.locate_rewrites_notice_on_match");
        CheckEq(located.pieces[0].text, L"plain delta",
            L"docpreview.locate_keeps_a_near_hit_intact");
        DocumentPreviewView locatedMiss = prefixView;
        LocateDocumentPreviewMatch(locatedMiss, L"zzz");
        CheckEq(locatedMiss.notice, L"正文开头（未定位命中片段）",
            L"docpreview.locate_keeps_notice_when_no_match");
        CheckEq(locatedMiss.pieces[0].text, L"plain delta",
            L"docpreview.locate_keeps_text_when_no_match");
        DocumentPreviewView locatedEmpty = prefixView;
        LocateDocumentPreviewMatch(locatedEmpty, L"");
        CheckEq(locatedEmpty.notice, L"正文开头（未定位命中片段）",
            L"docpreview.locate_ignores_empty_query");
        DocumentPreviewView segmentView = view;
        LocateDocumentPreviewMatch(segmentView, L"alpha");
        CheckEq(segmentView.notice, L"", L"docpreview.locate_ignores_segment_source");
        CheckEq(segmentView.pieces[0].text, L"page alpha",
            L"docpreview.locate_keeps_segment_text");
    }

    void RunInfo()
    {
        auto hit = MakeHit(L"file", L"report.md", L"C:\\Work\\report.md");
        hit.indexedSize = 2048ull;
        hit.indexedMtimeMs = 1700000000000ull;
        hit.duplicates = 2u;
        auto const rows = BuildInfo(hit);
        Check(FindRow(rows, L"\x7c7b\x578b") != nullptr, L"info.kind_row_present");
        auto const* kind = FindRow(rows, L"\x7c7b\x578b");
        Check(kind != nullptr && kind->action == FilterAction::Kind && kind->actionValue == L"file",
            L"info.kind_row_offers_kind_filter");
        auto const* folder = FindRow(rows, L"\x4f4d\x7f6e");
        Check(folder != nullptr && folder->action == FilterAction::Folder
            && folder->actionValue == L"C:\\Work", L"info.location_row_offers_folder_filter");
        auto const* extension = FindRow(rows, L"\x6269\x5c55\x540d");
        Check(extension != nullptr && extension->action == FilterAction::Extension
            && extension->actionValue == L"md", L"info.extension_row_offers_extension_filter");
        CheckEq(FindRow(rows, L"\x5927\x5c0f") == nullptr ? std::wstring{}
            : FindRow(rows, L"\x5927\x5c0f")->value, L"2.0 KB", L"info.size_rendered");
        auto const* modified = FindRow(rows, L"\x4fee\x6539\x65f6\x95f4");
        Check(modified != nullptr && modified->action == FilterAction::SameDay
            && modified->actionValue == L"1700000000000",
            L"info.modified_row_offers_same_day_filter");
        Check(FindRow(rows, L"\x76f8\x540c\x5185\x5bb9") != nullptr, L"info.duplicate_count_row");
        Check(FindRow(rows, L"\x5143\x6570\x636e\x6765\x6e90") != nullptr,
            L"info.provenance_row_when_indexed");

        auto bare = MakeHit(L"folder", L"Work", L"C:\\Work");
        auto const bareRows = BuildInfo(bare);
        Check(FindRow(bareRows, L"\x4fee\x6539\x65f6\x95f4") == nullptr,
            L"info.missing_mtime_row_absent");
        Check(FindRow(bareRows, L"\x5143\x6570\x636e\x6765\x6e90") == nullptr,
            L"info.no_provenance_row_without_index_metadata");
        Check(FindRow(bareRows, L"\x5927\x5c0f") == nullptr, L"info.no_size_row_for_folder");
        Check(FindRow(bareRows, L"\x6269\x5c55\x540d") == nullptr, L"info.no_extension_row_for_bare_name");

        auto longPath = MakeHit(L"file", L"a.bin", L"C:\\" + std::wstring(3000u, L'd') + L"\\a.bin");
        auto const longRows = BuildInfo(longPath);
        Check(longRows.size() <= MaxInfoRows, L"info.row_count_capped");
        auto const* longFolder = FindRow(longRows, L"\x4f4d\x7f6e");
        Check(longFolder != nullptr && longFolder->value.size() <= 512u, L"info.value_clamped");

        Check(BuildPersonalRows(false, {}, false).empty(), L"personal.no_state_no_rows");
        std::vector<std::wstring> tags{ L"work", L"reading" };
        auto const personal = BuildPersonalRows(true, tags, true);
        CheckCount(personal.size(), 3u, L"personal.three_rows_for_full_state");
        CheckEq(personal.empty() ? std::wstring{} : personal[1].value, L"work\x3001reading",
            L"personal.tags_joined");
        std::vector<std::wstring> many;
        for (std::size_t index = 0; index < 500u; ++index) {
            many.push_back(std::wstring(100u, L't'));
        }
        auto const flooded = BuildPersonalRows(false, many, false);
        Check(flooded.size() <= MaxInfoRows, L"personal.tag_flood_row_capped");
        Check(!flooded.empty() && flooded.front().value.size() <= 256u, L"personal.tag_flood_clamped");
    }

    // Listary-style row presentation: files and folders share one result list.  A file keeps the
    // name the backend reported and shows the directory that contains it; a folder is titled with
    // its own leaf name and shows the directory that contains the folder.  The physical path is
    // never rewritten, and the folder rule is asserted to be the same one the glyph table uses.
    void RunPathPresentation()
    {
        auto file = PresentResultPath(L"file", L"report.md", L"C:\\Work\\report.md");
        Check(!file.directory, L"pathpresentation.file_not_directory");
        CheckEq(file.title, L"report.md", L"pathpresentation.file_title_is_name");
        CheckEq(file.parent, L"C:\\Work", L"pathpresentation.file_parent");

        auto folder = PresentResultPath(L"folder", L"Work", L"C:\\Data\\Work\\");
        Check(folder.directory, L"pathpresentation.folder_by_separator");
        CheckEq(folder.title, L"Work", L"pathpresentation.folder_title_is_leaf");
        CheckEq(folder.parent, L"C:\\Data", L"pathpresentation.folder_parent");

        auto folderKind = PresentResultPath(L"folder", L"", L"C:\\Data\\Work");
        Check(folderKind.directory, L"pathpresentation.folder_by_kind");
        CheckEq(folderKind.title, L"Work", L"pathpresentation.folder_kind_title_is_leaf");
        CheckEq(folderKind.parent, L"C:\\Data", L"pathpresentation.folder_kind_parent");

        auto driveRoot = PresentResultPath(L"folder", L"C:", L"C:\\");
        Check(driveRoot.directory, L"pathpresentation.drive_root_is_directory");
        CheckEq(driveRoot.title, L"C:", L"pathpresentation.drive_root_title");
        Check(driveRoot.parent.empty(), L"pathpresentation.drive_root_has_no_parent");

        auto slashRoot = PresentResultPath(L"folder", L"/", L"/");
        Check(slashRoot.parent.empty(), L"pathpresentation.posix_root_has_no_parent");
        CheckEq(slashRoot.title, L"/", L"pathpresentation.posix_root_title_is_name");

        auto uncRoot = PresentResultPath(L"folder", L"share", L"\\\\server\\share\\");
        Check(uncRoot.parent.empty(), L"pathpresentation.unc_root_has_no_parent");
        CheckEq(uncRoot.title, L"share", L"pathpresentation.unc_root_title");

        auto multiTrailing = PresentResultPath(L"folder", L"bar", L"C:\\foo\\bar\\\\\\\\");
        CheckEq(multiTrailing.title, L"bar", L"pathpresentation.multi_trailing_title");
        CheckEq(multiTrailing.parent, L"C:\\foo", L"pathpresentation.multi_trailing_parent");

        auto rootFile = PresentResultPath(L"file", L"a.txt", L"C:\\a.txt");
        CheckEq(rootFile.parent, L"C:\\", L"pathpresentation.root_file_parent_keeps_separator");

        // A dot belongs to the folder's name, never to an extension: "v1.0" is not a file of
        // type ".0", and the kind row must not offer a filter value the daemon rejects.
        auto dottedFolder = PresentResultPath(L"folder", L"v1.0", L"C:\\foo\\v1.0\\");
        CheckEq(dottedFolder.title, L"v1.0", L"pathpresentation.dotted_folder_title");
        CheckEq(ResultTypeName(L"folder", L"C:\\foo\\v1.0\\"),
            L"\x6587\x4ef6\x5939", L"pathpresentation.dotted_folder_type_name");
        auto const dottedRows = BuildInfo(MakeHit(L"folder", L"v1.0", L"C:\\foo\\v1.0\\"));
        Check(FindRow(dottedRows, L"\x6269\x5c55\x540d") == nullptr,
            L"pathpresentation.dotted_folder_has_no_extension_row");
        auto const* dottedKind = FindRow(dottedRows, L"\x7c7b\x578b");
        Check(dottedKind != nullptr && dottedKind->value == L"\x6587\x4ef6\x5939"
            && dottedKind->action == FilterAction::None,
            L"pathpresentation.folder_kind_row_without_filter");
        auto const* dottedLocation = FindRow(dottedRows, L"\x4f4d\x7f6e");
        Check(dottedLocation != nullptr && dottedLocation->value == L"C:\\foo"
            && dottedLocation->action == FilterAction::Folder,
            L"pathpresentation.folder_location_row");
        // A folder has no byte count of its own, so even a hit that happens to carry an indexed
        // size must not print one; the detail panel already applies the same rule.
        auto sizedFolder = MakeHit(L"folder", L"v1.0", L"C:\\foo\\v1.0\\");
        sizedFolder.indexedSize = 4096ull;
        Check(FindRow(BuildInfo(sizedFolder), L"\x5927\x5c0f") == nullptr,
            L"pathpresentation.folder_has_no_size_row");

        auto const chinese = std::wstring{ L"\x4e2d\x6587" };
        auto chineseFolder = PresentResultPath(L"folder", chinese, L"C:\\" + chinese + L"\\");
        CheckEq(chineseFolder.title, chinese, L"pathpresentation.chinese_title");
        CheckEq(chineseFolder.parent, L"C:\\", L"pathpresentation.chinese_parent_at_drive_root");

        auto const emoji = std::wstring{ L"\xD83D\xDE00" };
        auto emojiFolder = PresentResultPath(L"folder", emoji, L"D:\\x\\" + emoji + L"\\");
        CheckEq(emojiFolder.title, emoji, L"pathpresentation.emoji_title_survives");
        CheckEq(emojiFolder.parent, L"D:\\x", L"pathpresentation.emoji_parent");

        auto empty = PresentResultPath(L"file", L"", L"");
        Check(empty.title.empty() && empty.parent.empty() && !empty.directory,
            L"pathpresentation.empty_input_is_empty");

        auto separators = PresentResultPath(L"folder", L"", L"\\\\");
        Check(separators.directory && separators.title.empty() && separators.parent.empty(),
            L"pathpresentation.separators_only_names_nothing");

        auto bareName = PresentResultPath(L"file", L"README", L"README");
        Check(!bareName.directory && bareName.parent.empty(), L"pathpresentation.bare_name_has_no_parent");

        auto makefile = PresentResultPath(L"file", L"Makefile", L"C:\\src\\Makefile");
        Check(!makefile.directory && makefile.title == L"Makefile" && makefile.parent == L"C:\\src",
            L"pathpresentation.extensionless_file_is_not_folder");

        auto dottedFile = PresentResultPath(L"file", L"file", L"folder.d/file");
        Check(!dottedFile.directory, L"pathpresentation.dotted_directory_is_not_folder");
        CheckEq(dottedFile.parent, L"folder.d", L"pathpresentation.relative_parent");

        auto glyphIsFolder = [](std::wstring const& kind, std::wstring const& path) {
            return std::wstring{ ResultGlyph(kind, path) } == L"\uE8D5";
        };
        Check(glyphIsFolder(L"folder", L"C:\\foo\\"),
            L"pathpresentation.folder_glyph_by_kind");
        Check(glyphIsFolder(L"file", L"C:\\foo\\"),
            L"pathpresentation.folder_glyph_by_separator");
        Check(!glyphIsFolder(L"file", L"folder.d/file"),
            L"pathpresentation.dotted_file_not_folder_glyph");
        Check(ResultGlyphTint(L"folder", L"C:\\foo\\") == 0x008A8886u,
            L"pathpresentation.folder_tint_is_neutral");

        // The row glyph and the inspector label must answer the same question the same way.
        Check(IsDirectoryHit(L"folder", L"C:\\Work")
            == glyphIsFolder(L"folder", L"C:\\Work"),
            L"pathpresentation.folder_rule_agrees_by_kind");
        Check(IsDirectoryHit(L"file", L"C:\\Work\\")
            == glyphIsFolder(L"file", L"C:\\Work\\"),
            L"pathpresentation.folder_rule_agrees_by_separator");
        Check(IsDirectoryHit(L"file", L"folder.d/file")
            == glyphIsFolder(L"file", L"folder.d/file"),
            L"pathpresentation.folder_rule_agrees_on_file");
    }

    // Presentation-only drive mapping: the GUI shows the drive letter for a UNC path that a local
    // drive maps to; every other spelling stays byte-for-byte what the engine reported.  The
    // mapping table is injected so the test never depends on what is mounted on the build host.
    // A drive can map a sub-directory of a share (X: -> \\batocera\share\roms), which is why the
    // matcher has to take the longest UNC prefix on a component boundary rather than a share root.
    inline std::vector<omni::platform::network::MappedDrive> g_networkPathDrives;
    inline int g_networkPathEnumerations = 0;

    inline void ProbeDriveEnumerator(std::vector<omni::platform::network::MappedDrive>& out)
    {
        ++g_networkPathEnumerations;
        out = g_networkPathDrives;
    }

    void RunNetworkPath()
    {
        namespace net = omni::platform::network;

        std::vector<net::MappedDrive> const mappings{
            { L'Z', LR"(\\nas\media)" },
            { L'X', LR"(\\batocera\share\roms)" },
        };

        //  Share-level mapping: a UNC path below it becomes a drive path, the root becomes "Z:\".
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\film\a.mkv)", mappings),
            LR"(Z:\film\a.mkv)", L"networkpath.unc_file_maps_to_drive");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media)", mappings), LR"(Z:\)",
            L"networkpath.share_root_maps_to_drive_root");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\)", mappings), LR"(Z:\)",
            L"networkpath.share_trailing_separator_maps_to_drive_root");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\\\)", mappings), LR"(Z:\)",
            L"networkpath.multiple_trailing_separators");
        CheckEq(net::MapUncToDrive(LR"(//nas/media/forward)", mappings), LR"(Z:\forward)",
            L"networkpath.forward_slashes_accepted");
        CheckEq(net::MapUncToDrive(LR"(\\?\UNC\nas\media\deep\file)", mappings),
            LR"(Z:\deep\file)", L"networkpath.extended_unc_accepted");
        CheckEq(net::MapUncToDrive(LR"(\\?\unc\nas\media\x)", mappings), LR"(Z:\x)",
            L"networkpath.extended_unc_prefix_case_insensitive");
        CheckEq(net::MapUncToDrive(L"//?/UNC/nas/media/x", mappings), LR"(Z:\x)",
            L"networkpath.extended_unc_forward_slashes");
        CheckEq(net::MapUncToDrive(LR"(\\?\unc\NAS\Media\y)", mappings), LR"(Z:\y)",
            L"networkpath.extended_unc_mixed_case");
        CheckEq(net::MapUncToDrive(LR"(\\NAS\Media\Deep\File)", mappings),
            LR"(Z:\Deep\File)", L"networkpath.server_and_share_case_insensitive");
        std::vector<net::MappedDrive> const unicodeShare{
            { L'N', L"\\\\\u670D\u52A1\u5668\\\u5171\u4EAB" },
        };
        CheckEq(net::MapUncToDrive(L"\\\\\u670D\u52A1\u5668\\\u5171\u4EAB\\\u6587\u4EF6", unicodeShare),
            L"N:\\\u6587\u4EF6", L"networkpath.non_ascii_share_maps");

        //  Component boundary: a sibling name that merely starts with the share must not match.
        CheckEq(net::MapUncToDrive(LR"(\\nas\median\a)", mappings), LR"(\\nas\median\a)",
            L"networkpath.sibling_component_not_matched");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media2\a)", mappings), LR"(\\nas\media2\a)",
            L"networkpath.sibling_suffix_not_matched");
        CheckEq(net::MapUncToDrive(LR"(\\nas)", mappings), LR"(\\nas)",
            L"networkpath.server_without_share_untouched");

        //  Sub-directory mapping: X: stands for \\batocera\share\roms, not for the whole share.
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms\game.iso)", mappings),
            LR"(X:\game.iso)", L"networkpath.subdirectory_mapping_maps_child");
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms)", mappings), LR"(X:\)",
            L"networkpath.subdirectory_target_maps_to_drive_root");
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms\)", mappings), LR"(X:\)",
            L"networkpath.subdirectory_trailing_separator");
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms2\a)", mappings),
            LR"(\\batocera\share\roms2\a)", L"networkpath.subdirectory_sibling_not_matched");
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share)", mappings), LR"(\\batocera\share)",
            L"networkpath.subdirectory_parent_not_mapped");
        CheckEq(net::MapUncToDrive(LR"(\\BATOCERA\Share\ROMS\a.rom)", mappings),
            LR"(X:\a.rom)", L"networkpath.subdirectory_case_insensitive");

        //  Longest prefix wins: the sub-directory mapping beats a mapping of the parent share.
        std::vector<net::MappedDrive> const nested{
            { L'Y', LR"(\\batocera\share)" },
            { L'X', LR"(\\batocera\share\roms)" },
        };
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms\a)", nested), LR"(X:\a)",
            L"networkpath.longest_prefix_wins");
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\other\a)", nested), LR"(Y:\other\a)",
            L"networkpath.parent_mapping_still_applies");
        std::vector<net::MappedDrive> const orderFlipped{
            { L'X', LR"(\\batocera\share\roms)" },
            { L'Y', LR"(\\batocera\share)" },
        };
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms\a)", orderFlipped), LR"(X:\a)",
            L"networkpath.longest_prefix_independent_of_input_order");

        //  Non-UNC input, device namespaces and an empty table pass through untouched.
        CheckEq(net::MapUncToDrive(LR"(C:\Work\a.txt)", mappings), LR"(C:\Work\a.txt)",
            L"networkpath.local_path_untouched");
        CheckEq(net::MapUncToDrive(L"", mappings), L"", L"networkpath.empty_input");
        CheckEq(net::MapUncToDrive(LR"(\\?\C:\Windows\notepad.exe)", mappings),
            LR"(\\?\C:\Windows\notepad.exe)", L"networkpath.device_path_rejected");
        CheckEq(net::MapUncToDrive(LR"(\\.\pipe\omni)", mappings), LR"(\\.\pipe\omni)",
            L"networkpath.pipe_rejected");
        CheckEq(net::MapUncToDrive(LR"(\\?\Volume{0000}\x)", mappings),
            LR"(\\?\Volume{0000}\x)", L"networkpath.volume_guid_rejected");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\a)", std::vector<net::MappedDrive>{}),
            LR"(\\nas\media\a)", L"networkpath.empty_table_keeps_input");

        //  Targets are canonicalised: '/' separators, folded runs and a trailing separator all
        //  describe the same share, so a hand-written table behaves like a WNetGetConnection one.
        std::vector<net::MappedDrive> const oddTarget{
            { L'Q', LR"(//nas//media/)" },
            { L'R', LR"(C:\not-a-share)" },
            { L'1', LR"(\\nas\media)" },
        };
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\a)", oddTarget), LR"(Q:\a)",
            L"networkpath.target_canonicalised");
        CheckCount(oddTarget.size(), 3u, L"networkpath.fixture_has_invalid_entries");

        //  Drive to UNC: used for storage-form exclusion rules, not for display.
        CheckEq(net::MapDriveToUnc(LR"(Z:\film\a.mkv)", mappings),
            LR"(\\nas\media\film\a.mkv)", L"networkpath.drive_path_maps_to_unc");
        CheckEq(net::MapDriveToUnc(LR"(Z:\)", mappings), LR"(\\nas\media)",
            L"networkpath.drive_root_maps_to_share");
        CheckEq(net::MapDriveToUnc(LR"(z:\film\)", mappings), LR"(\\nas\media\film)",
            L"networkpath.lowercase_drive_and_trailing_separator");
        CheckEq(net::MapDriveToUnc(LR"(Z:/film/a.mkv)", mappings),
            LR"(\\nas\media\film\a.mkv)", L"networkpath.forward_slashes_normalised");
        CheckEq(net::MapDriveToUnc(LR"(Z:)", mappings), LR"(Z:)",
            L"networkpath.bare_drive_not_a_location");
        CheckEq(net::MapDriveToUnc(LR"(C:relative)", mappings), LR"(C:relative)",
            L"networkpath.drive_relative_untouched");
        CheckEq(net::MapDriveToUnc(LR"(\\nas\media\x)", mappings), LR"(\\nas\media\x)",
            L"networkpath.unc_input_untouched");
        CheckEq(net::MapDriveToUnc(LR"(Q:\a)", mappings), LR"(Q:\a)",
            L"networkpath.unmapped_drive_untouched");
        CheckEq(net::MapDriveToUnc(LR"(X:\game.iso)", mappings),
            LR"(\\batocera\share\roms\game.iso)", L"networkpath.subdirectory_drive_to_unc");
        CheckEq(net::MapDriveToUnc(LR"(X:\)", mappings), LR"(\\batocera\share\roms)",
            L"networkpath.subdirectory_drive_root_to_unc");

        //  Snapshot cache: one enumeration serves every repaint until the TTL expires; an empty
        //  table (no remote drive) is remembered longer than a populated one.
        g_networkPathDrives = mappings;
        g_networkPathEnumerations = 0;
        net::MappedDriveCache cache;
        auto const first = cache.Snapshot(&ProbeDriveEnumerator, 1'000);
        CheckCount(static_cast<std::size_t>(g_networkPathEnumerations), 1u,
            L"networkpath.cache_first_snapshot_enumerates");
        CheckCount(cache.RefreshCount(), 1u, L"networkpath.cache_refresh_counted");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\a)", first), LR"(Z:\a)",
            L"networkpath.cache_snapshot_maps");
        CheckEq(net::MapUncToDrive(LR"(\\batocera\share\roms\a)", first), LR"(X:\a)",
            L"networkpath.cache_snapshot_maps_subdirectory");
        cache.Snapshot(&ProbeDriveEnumerator, 30'999);
        CheckCount(static_cast<std::size_t>(g_networkPathEnumerations), 1u,
            L"networkpath.cache_positive_hit_before_ttl");
        cache.Snapshot(&ProbeDriveEnumerator, 31'000);
        CheckCount(static_cast<std::size_t>(g_networkPathEnumerations), 2u,
            L"networkpath.cache_positive_expires_at_ttl");
        //  A backwards clock step must not pin the old snapshot until wall time catches up.
        cache.Snapshot(&ProbeDriveEnumerator, 30'000);
        CheckCount(static_cast<std::size_t>(g_networkPathEnumerations), 3u,
            L"networkpath.cache_clock_regression_refreshes");

        g_networkPathDrives.clear();
        cache.Reset();
        CheckCount(cache.RefreshCount(), 0u, L"networkpath.cache_reset_clears_count");
        auto const empty = cache.Snapshot(&ProbeDriveEnumerator, 0);
        CheckCount(cache.RefreshCount(), 1u, L"networkpath.cache_empty_counts_refresh");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\a)", empty), LR"(\\nas\media\a)",
            L"networkpath.cache_empty_table_maps_nothing");
        cache.Snapshot(&ProbeDriveEnumerator, 59'999);
        CheckCount(cache.RefreshCount(), 1u, L"networkpath.cache_empty_hit_before_ttl");
        cache.Snapshot(&ProbeDriveEnumerator, 60'000);
        CheckCount(cache.RefreshCount(), 2u, L"networkpath.cache_empty_expires_at_ttl");

        //  A stalled enumerator must not poison the table; a failed refresh keeps the last one
        //  usable until the next attempt overwrites it.
        g_networkPathDrives = mappings;
        cache.Reset();
        auto const seeded = cache.Snapshot(&ProbeDriveEnumerator, 5'000);
        g_networkPathDrives.clear();
        auto const refreshed = cache.Snapshot(&ProbeDriveEnumerator, 40'000);
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\a)", refreshed), LR"(\\nas\media\a)",
            L"networkpath.cache_refresh_replaces_table");
        CheckEq(net::MapUncToDrive(LR"(\\nas\media\a)", seeded), LR"(Z:\a)",
            L"networkpath.cache_old_snapshot_still_usable");

        //  Arbitrary strings must never crash and never gain a drive that was not resolved.
        std::mt19937 generator(20261204u);
        const std::wstring alphabet = L"abZ:\\/?:. _";
        std::uniform_int_distribution<int> length(0, 40);
        std::uniform_int_distribution<std::size_t> pick(0, alphabet.size() - 1);
        for (int iteration = 0; iteration < 300; ++iteration) {
            std::wstring input;
            const int size = length(generator);
            for (int index = 0; index < size; ++index) {
                input.push_back(alphabet[pick(generator)]);
            }
            const std::wstring mapped = net::MapUncToDrive(input, mappings);
            const bool looks_mapped = mapped.size() >= 3
                && (mapped[0] == L'Z' || mapped[0] == L'X')
                && mapped[1] == L':' && mapped[2] == L'\\';
            Check(mapped == input || looks_mapped,
                L"networkpath.random_input_only_rewrites_unc");
            const std::wstring stored = net::MapDriveToUnc(input, mappings);
            const bool looks_unc = input.size() >= 3 && (input[0] == L'Z' || input[0] == L'z')
                && input[1] == L':' && (input[2] == L'\\' || input[2] == L'/');
            Check(stored == input || (looks_unc && stored.compare(0, 2, L"\\\\") == 0),
                L"networkpath.random_input_only_expands_mapped_drive");
        }

        //  Windows-facing helpers: local paths must round-trip without touching the drive table.
        CheckEq(net::DisplayPathForUnc(LR"(C:\Work\a.txt)"), LR"(C:\Work\a.txt)",
            L"networkpath.display_local_path_untouched");
        CheckEq(net::DisplayPathForUnc(L""), L"", L"networkpath.display_empty");
        CheckEq(net::DisplayPathForUnc(LR"(\\?\C:\Windows\notepad.exe)"),
            LR"(\\?\C:\Windows\notepad.exe)", L"networkpath.display_device_path_untouched");
        CheckEq(net::StoragePathForMappedDrive(LR"(\\nas-not-mounted-here\share\a.txt)"),
            LR"(\\nas-not-mounted-here\share\a.txt)", L"networkpath.storage_unc_untouched");
        CheckEq(net::StoragePathForMappedDrive(L"relative\\path"), L"relative\\path",
            L"networkpath.storage_relative_untouched");
        CheckEq(net::StoragePathForMappedDrive(LR"(C:\Work\a.txt)"), LR"(C:\Work\a.txt)",
            L"networkpath.storage_local_untouched");

        //  Real machine: every remote drive resolves, and its target (which may name a
        //  sub-directory) round-trips through both display and storage helpers.
        std::vector<net::MappedDrive> real;
        net::QueryMappedDrives(real);
        for (const net::MappedDrive& drive : real) {
            Check(drive.letter >= L'A' && drive.letter <= L'Z',
                L"networkpath.real_drive_letter_is_upper_ascii");
            Check(drive.target.size() >= 5 && drive.target.compare(0, 2, L"\\\\") == 0
                && drive.target.back() != L'\\',
                L"networkpath.real_drive_target_is_canonical_unc", L"unc=" + drive.target);
            CheckEq(net::QueryUncForDrive(drive.letter), drive.target,
                L"networkpath.real_drive_query_matches_table");

            const std::wstring probe = drive.target + L"\\probe.txt";
            std::wstring expectedDisplay;
            expectedDisplay.push_back(drive.letter);
            expectedDisplay.append(L":\\probe.txt");
            Check(net::DisplayPathForUnc(probe) == expectedDisplay,
                L"networkpath.real_drive_displays_as_letter", L"target=" + drive.target);
            Check(net::DisplayPathForUnc(probe).find(L"\\\\") == std::wstring::npos,
                L"networkpath.real_drive_display_hides_server");

            Check(net::StoragePathForMappedDrive(expectedDisplay) == probe,
                L"networkpath.real_drive_storage_expands_to_unc", L"target=" + drive.target);
        }
        if (real.empty()) {
            Line(L"SKIP networkpath.no_remote_drive_attached");
        }
    }    void RunRelated()
    {
        auto origin = MakeHit(L"video", L"a.mkv", L"C:\\Media\\a.mkv");
        origin.objectId = 1u;
        origin.duplicates = 2u;

        auto second = MakeHit(L"video", L"b.mkv", L"C:\\Media\\b.mkv");
        second.objectId = 2u;
        auto third = MakeHit(L"video", L"c.mkv", L"C:\\Media\\c.mkv");
        third.objectId = 3u;
        third.score = 7.4;
        auto fourth = MakeHit(L"video", L"d.mkv", L"C:\\Media\\d.mkv");
        fourth.objectId = 4u;
        fourth.score = 7.4;

        std::vector<SearchResult> duplicates{ second, third };
        std::vector<SearchResult> similar{ third, fourth };
        std::vector<SearchResult> neighbours{ fourth };
        auto const sections = BuildRelated(origin, duplicates, similar, neighbours,
            {}, false, false, std::wstring{});
        CheckCount(sections.size(), 3u, L"related.three_sections_without_personal_state");
        auto const* duplicateSection = FindSection(sections, L"\x76f8\x540c\x5185\x5bb9");
        auto const* similarSection = FindSection(sections, L"\x76f8\x4f3c\x5185\x5bb9");
        auto const* timeSection = FindSection(sections, L"\x540c\x65f6\x95f4\x9644\x8fd1");
        CheckCount(duplicateSection == nullptr ? 0u : duplicateSection->items.size(), 2u,
            L"related.duplicate_items");
        CheckCount(similarSection == nullptr ? 0u : similarSection->items.size(), 1u,
            L"related.overlap_deduplicated");
        Check(similarSection != nullptr && similarSection->items.size() == 1u
            && similarSection->items[0].objectId == 4u, L"related.dedupe_keeps_unseen_object");
        Check(similarSection != nullptr && similarSection->items.size() == 1u
            && similarSection->items[0].detail == L"\x8ddd\x79bb 7",
            L"related.distance_rendered_as_distance");
        CheckCount(timeSection == nullptr ? 0u : timeSection->items.size(), 0u,
            L"related.time_neighbours_all_seen");
        Check(timeSection != nullptr && !timeSection->emptyReason.empty(),
            L"related.empty_section_explains_itself");

        auto const empty = BuildRelated(origin, {}, {}, {}, {}, false, false, std::wstring{});
        CheckCount(empty.size(), 3u, L"related.empty_still_reports_sections");
        bool allReasoned = empty.size() == 3u;
        for (auto const& section : empty) {
            if (section.items.empty() && section.emptyReason.empty()) {
                allReasoned = false;
            }
        }
        Check(allReasoned, L"related.every_empty_section_has_a_reason");
        auto const* emptyDuplicates = FindSection(empty, L"\x76f8\x540c\x5185\x5bb9");
        Check(emptyDuplicates != nullptr && !emptyDuplicates->emptyReason.empty()
            && emptyDuplicates->items.empty(), L"related.counted_duplicates_explain_pending_list");

        auto const blocked = BuildRelated(origin, {}, {}, {}, {}, false, false,
            std::wstring{ L"blocked" });
        bool blockedPropagated = blocked.size() == 3u;
        for (auto const& section : blocked) {
            if (section.emptyReason != L"blocked") {
                blockedPropagated = false;
            }
        }
        Check(blockedPropagated, L"related.unavailable_reason_propagates");

        std::vector<SearchResult> many;
        for (std::uint64_t id = 10u; id < 60u; ++id) {
            SearchResult hit = MakeHit(L"video", L"x.mkv", L"C:\\Media\\x.mkv");
            hit.objectId = id;
            many.push_back(std::move(hit));
        }
        auto const flooded = BuildRelated(origin, many, many, many, {}, false, false,
            std::wstring{});
        Check(flooded.size() <= MaxRelatedSections, L"related.section_count_capped");
        auto const* floodedFirst = flooded.empty() ? nullptr : &flooded.front();
        Check(floodedFirst != nullptr && floodedFirst->items.size() == MaxRelatedItems,
            L"related.section_items_capped");
        std::size_t total = 0;
        for (auto const& section : flooded) {
            total += section.items.size();
        }
        Check(total <= MaxRelatedSections * MaxRelatedItems, L"related.total_items_bounded");

        auto weird = MakeHit(L"video", L"e.mkv", L"C:\\Media\\e.mkv");
        weird.objectId = 5u;
        weird.score = std::numeric_limits<double>::quiet_NaN();
        auto const nanSections = BuildRelated(origin, {}, { weird }, {}, {}, false, false,
            std::wstring{});
        auto const* nanSection = FindSection(nanSections, L"\x76f8\x4f3c\x5185\x5bb9");
        Check(nanSection != nullptr && nanSection->items.size() == 1u
            && nanSection->items[0].detail.empty(), L"related.nan_score_renders_no_distance");

        auto faraway = weird;
        faraway.objectId = 6u;
        faraway.score = 999.0;
        auto const farSections = BuildRelated(origin, {}, { faraway }, {}, {}, false, false,
            std::wstring{});
        auto const* farSection = FindSection(farSections, L"\x76f8\x4f3c\x5185\x5bb9");
        Check(farSection != nullptr && farSection->items.size() == 1u
            && farSection->items[0].detail.empty(), L"related.out_of_range_score_renders_no_distance");

        auto const marked = BuildRelated(origin, {}, {}, {}, { L"trip" }, true, true,
            std::wstring{});
        auto const* markSection = FindSection(marked, L"\x6807\x8bb0");
        Check(markSection != nullptr && markSection->items.size() == 1u
            && markSection->items[0].detail.find(L"\x5df2\x6536\x85cf") != std::wstring::npos,
            L"related.marker_section_reports_favourite");
        Check(markSection != nullptr && markSection->items.size() == 1u
            && markSection->items[0].detail.find(L"trip") != std::wstring::npos
            && markSection->items[0].detail.find(L"\x6709\x7b14\x8bb0") != std::wstring::npos,
            L"related.marker_section_reports_tags_and_note");

        std::vector<std::wstring> floodTags;
        for (std::size_t index = 0; index < 400u; ++index) {
            floodTags.push_back(std::wstring(80u, L't'));
        }
        auto const floodedMarks = BuildRelated(origin, {}, {}, {}, floodTags, true, true,
            std::wstring{});
        auto const* floodedMark = FindSection(floodedMarks, L"\x6807\x8bb0");
        Check(floodedMark != nullptr && floodedMark->items.size() == 1u
            && floodedMark->items[0].detail.size() <= 200u, L"related.marker_detail_bounded");

        auto orphan = MakeHit(L"file", L"z", L"");
        orphan.objectId = 9u;
        auto const blank = BuildRelated(origin, { orphan }, {}, {}, {}, false, false,
            std::wstring{ L"blocked" });
        auto const* blankSection = FindSection(blank, L"\x76f8\x540c\x5185\x5bb9");
        Check(blankSection != nullptr && blankSection->items.empty(),
            L"related.pathless_hit_is_dropped");
    }

    void RunStartupRegistration()
    {
        namespace startup = omni::platform::startup;
        std::wstring command;
        std::wstring failure;

        Check(startup::BuildStartupCommand(
            LR"(C:\Program Files\OmniRepere\OmniRepere.exe)", command, failure),
            L"startup.absolute_path_builds");
        CheckEq(command, LR"("C:\Program Files\OmniRepere\OmniRepere.exe" --autostart)",
            L"startup.absolute_path_is_quoted_with_switch");
        Check(failure.empty(), L"startup.absolute_path_has_no_failure");

        Check(startup::BuildStartupCommand(
            L"C:\\\u5DE5\u5177 \u76EE\u5F55\\\u5965\u7C73\u641C\u7D22.exe", command, failure),
            L"startup.unicode_path_builds");
        Check(command.find(L"\u5965\u7C73\u641C\u7D22.exe") != std::wstring::npos,
            L"startup.unicode_path_is_preserved");

        Check(startup::BuildStartupCommand(
            LR"(\\server\share\OmniRepere.exe)", command, failure),
            L"startup.unc_path_builds");
        Check(startup::BuildStartupCommand(
            L"C:/Tools/OmniRepere.exe", command, failure),
            L"startup.forward_slash_path_builds");

        command = L"sentinel";
        Check(!startup::BuildStartupCommand(L"", command, failure),
            L"startup.empty_path_rejected");
        Check(command.empty(), L"startup.failed_build_clears_command");

        auto const rejects = [](std::wstring_view path, wchar_t const* rejectedLabel,
            wchar_t const* clearedLabel, wchar_t const* reasonLabel)
        {
            std::wstring rejected;
            std::wstring reason;
            Check(!startup::BuildStartupCommand(path, rejected, reason), rejectedLabel);
            Check(rejected.empty(), clearedLabel);
            Check(!reason.empty(), reasonLabel);
        };
        rejects(L"OmniRepere.exe", L"startup.relative_path_rejected",
            L"startup.relative_path_clears_command", L"startup.relative_path_has_reason");
        rejects(L"C:OmniRepere.exe", L"startup.drive_relative_path_rejected",
            L"startup.drive_relative_clears_command", L"startup.drive_relative_has_reason");
        rejects(L"\\OmniRepere.exe", L"startup.root_relative_path_rejected",
            L"startup.root_relative_clears_command", L"startup.root_relative_has_reason");
        rejects(L"\\\\?\\C:\\Tools\\OmniRepere.exe", L"startup.device_path_rejected",
            L"startup.device_path_clears_command", L"startup.device_path_has_reason");
        rejects(L"C:\\Tools\\", L"startup.trailing_separator_rejected",
            L"startup.trailing_separator_clears_command",
            L"startup.trailing_separator_has_reason");
        rejects(L"C:\\Tools\\Omni\"Repere.exe", L"startup.quote_rejected",
            L"startup.quote_clears_command", L"startup.quote_has_reason");
        rejects(L"C:\\Tools\\Omni\tRepere.exe", L"startup.control_character_rejected",
            L"startup.control_character_clears_command",
            L"startup.control_character_has_reason");
        rejects(L"C:\\Tools\\Omni\x7fRepere.exe", L"startup.delete_character_rejected",
            L"startup.delete_character_clears_command",
            L"startup.delete_character_has_reason");
        std::wstring embeddedNul = L"C:\\Tools\\Omni";
        embeddedNul.push_back(L'\0');
        embeddedNul.append(L"Repere.exe");
        rejects(embeddedNul, L"startup.nul_rejected",
            L"startup.nul_clears_command", L"startup.nul_has_reason");

        const std::wstring underLimit = L"C:\\" + std::wstring(238u, L'a') + L".exe";
        Check(startup::BuildStartupCommand(underLimit, command, failure),
            L"startup.path_below_limit_builds");
        CheckCount(command.size(), 259u, L"startup.command_below_limit_is_259");
        const std::wstring atLimit = L"C:\\" + std::wstring(239u, L'a') + L".exe";
        Check(startup::BuildStartupCommand(atLimit, command, failure),
            L"startup.path_at_limit_builds");
        CheckCount(command.size(), 260u, L"startup.command_at_limit_is_260");
        const std::wstring overLimit = L"C:\\" + std::wstring(240u, L'a') + L".exe";
        Check(!startup::BuildStartupCommand(overLimit, command, failure),
            L"startup.path_above_limit_rejected");
        Check(command.empty(), L"startup.path_above_limit_clears_command");

        bool exists = true;
        std::wstring stored;
        failure.clear();
        Check(!startup::QueryStartupValue(L"", exists, stored, failure),
            L"startup.empty_value_name_rejected");
        const std::wstring longName(129u, L'n');
        Check(!startup::DeleteStartupValue(longName, failure),
            L"startup.long_value_name_rejected");
        Check(!startup::WriteStartupValue(L"bad\\name", L"command", failure),
            L"startup.separator_value_name_rejected");

        //  The real registry is exercised through a unique value name.  The production value name
        //  is never touched by the probe: this machine may have the application registered.
        const std::wstring tempName = L"OmniRepere.Tests."
            + std::to_wstring(GetCurrentProcessId()) + L"."
            + std::to_wstring(GetTickCount64());
        Check(startup::DeleteStartupValue(tempName, failure),
            L"startup.registry_cleanup_before");
        Check(startup::QueryStartupValue(tempName, exists, stored, failure),
            L"startup.registry_absent_query_succeeds");
        Check(!exists, L"startup.registry_absent_reports_missing");

        const std::wstring first = L"\"C:\\Tools\\OmniRepere.exe\" --autostart";
        Check(startup::WriteStartupValue(tempName, first, failure),
            L"startup.registry_write_succeeds");
        Check(startup::QueryStartupValue(tempName, exists, stored, failure),
            L"startup.registry_read_after_write_succeeds");
        Check(exists, L"startup.registry_read_reports_present");
        CheckEq(stored, first, L"startup.registry_round_trip");

        const std::wstring second = L"\"C:\\Tools\\Other.exe\" --autostart";
        Check(startup::WriteStartupValue(tempName, second, failure),
            L"startup.registry_overwrite_succeeds");
        Check(startup::QueryStartupValue(tempName, exists, stored, failure),
            L"startup.registry_read_after_overwrite_succeeds");
        CheckEq(stored, second, L"startup.registry_overwrite_round_trip");

        Check(!startup::WriteStartupValue(tempName, L"", failure),
            L"startup.registry_empty_command_rejected");
        const std::wstring longCommand(261u, L'x');
        Check(!startup::WriteStartupValue(tempName, longCommand, failure),
            L"startup.registry_long_command_rejected");
        Check(!startup::WriteStartupValue(tempName,
            L"\"C:\\Tools\\OmniRepere.exe\"\n--autostart", failure),
            L"startup.registry_newline_rejected");

        Check(startup::DeleteStartupValue(tempName, failure),
            L"startup.registry_delete_succeeds");
        Check(startup::QueryStartupValue(tempName, exists, stored, failure),
            L"startup.registry_query_after_delete_succeeds");
        Check(!exists, L"startup.registry_delete_removes_value");
        Check(startup::DeleteStartupValue(tempName, failure),
            L"startup.registry_delete_missing_is_success");
    }

    void RunQuickLook()
    {
        auto image = MakeHit(L"image", L"photo.jpg", L"C:\\Pictures\\photo.jpg");
        auto const previewed = BuildQuickLook(image, L"_tmp\\preview.jpg", true);
        Check(previewed.imagePath == L"_tmp\\preview.jpg", L"quicklook.image_uses_cached_preview");
        CheckEq(previewed.footnote, L"\x7f13\x5b58\x9884\x89c8\x56fe", L"quicklook.image_footnote");
        Check(!previewed.playable, L"quicklook.image_not_playable");

        auto const unpresent = BuildQuickLook(image, L"_tmp\\missing.jpg", false);
        Check(unpresent.imagePath.empty(), L"quicklook.missing_preview_file_not_referenced");
        CheckEq(unpresent.body,
            L"\x8fd9\x5f20\x56fe\x7247\x8fd8\x6ca1\x6709\x53ef\x7528\x7684\x7f13\x5b58\x9884\x89c8"
            L"\x3002", L"quicklook.image_without_cache_explains");

        auto video = MakeHit(L"video", L"clip.mkv", L"C:\\Media\\clip.mkv");
        video.scenes.push_back(MakeScene(65u, L"scene-1", L"motorcycle chase"));
        video.scenes.push_back(MakeScene(400u, L"scene-2", L"robot cartoon"));
        video.bestTimestampSeconds = 65u;
        auto const played = BuildQuickLook(video, std::wstring{}, false);
        Check(played.playable, L"quicklook.video_playable");
        Check(played.body.find(L"motorcycle chase") != std::wstring::npos
            && played.body.find(L"robot cartoon") != std::wstring::npos,
            L"quicklook.video_lists_scenes");
        Check(played.footnote.rfind(L"\x547d\x4e2d\x4f4d\x7f6e", 0u) == 0u,
            L"quicklook.video_footnote_is_hit_position");

        auto flooded = video;
        for (std::uint32_t index = 0; index < 400u; ++index) {
            flooded.scenes.push_back(MakeScene(index, L"s", std::wstring(300u, L'x')));
        }
        Check(BuildQuickLook(flooded, std::wstring{}, false).body.size() <= 4000u,
            L"quicklook.scene_flood_body_capped");

        auto text = MakeHit(L"document", L"note.txt", L"C:\\Notes\\note.txt");
        text.evidenceSnippet = std::wstring(5000u, L'y');
        Check(BuildQuickLook(text, std::wstring{}, false).body.size() <= MaxSnippetChars,
            L"quicklook.text_body_clamped_to_snippet");

        auto const silent = BuildQuickLook(MakeHit(L"file", L"a.bin", L"C:\\Data\\a.bin"),
            std::wstring{}, false);
        CheckEq(silent.body,
            L"\x8fd9\x4e2a\x9879\x76ee\x6ca1\x6709\x53ef\x663e\x793a\x7684\x9884\x89c8\x5185\x5bb9"
            L"\x3002", L"quicklook.no_content_explains_itself");
        CheckEq(silent.footnote, L"C:\\Data", L"quicklook.footnote_falls_back_to_folder");

        auto deep = MakeHit(L"file", L"a.bin", L"C:\\" + std::wstring(3000u, L'd') + L"\\a.bin");
        Check(BuildQuickLook(deep, std::wstring{}, false).footnote.size() <= 256u,
            L"quicklook.footnote_clamped");
        Check(BuildQuickLook(MakeHit(L"file", std::wstring(3000u, L'n'), L"C:\\a.bin"),
            std::wstring{}, false).headline.size() <= 512u, L"quicklook.headline_clamped");
    }

    void RunQuickLookOverlay()
    {
        // 19: the bitmap the right-hand preview renders has to come from a URI that a hostile
        // file name cannot forge.

        // The one predicate that decides whether an IPC round-trip is worth issuing.  The backend
        // reports most pictures with the generic `file` kind -- the photo plane is a separate index --
        // so the extension is what actually wires the bitmap, and it has to agree with the glyph the
        // row already shows.
        Check(KindWantsPreviewImage(L"image", L"C:\\a.png"),
            L"quicklook_overlay.image_kind_wants_preview");
        Check(KindWantsPreviewImage(L"photo", L"C:\\a.jpg"),
            L"quicklook_overlay.photo_kind_wants_preview");
        Check(KindWantsPreviewImage(L"video", L"C:\\a.mp4"),
            L"quicklook_overlay.video_asks_for_cached_cover");
        Check(!KindWantsPreviewImage(L"audio", L"C:\\a.mp3"),
            L"quicklook_overlay.audio_never_decoded");
        Check(!KindWantsPreviewImage(L"document", L"C:\\a.pdf"),
            L"quicklook_overlay.document_has_no_bitmap");
        Check(!KindWantsPreviewImage(std::wstring{}, std::wstring{}),
            L"quicklook_overlay.blank_kind_has_no_bitmap");
        Check(KindWantsPreviewImage(L"file", L"E:\\Pictures\\\x7ae.png"),
            L"quicklook_overlay.file_kind_png_wants_preview");
        Check(KindWantsPreviewImage(L"file", L"E:\\Pictures\\DSC00893.JPG"),
            L"quicklook_overlay.picture_extension_is_case_insensitive");
        Check(KindWantsPreviewImage(L"file", L"E:/Pictures/a.jpeg"),
            L"quicklook_overlay.forward_slash_picture_wants_preview");
        Check(KindWantsPreviewImage(L"file", L"C:\\Media\\a.mp4"),
            L"quicklook_overlay.file_kind_video_asks_for_cached_cover");
        Check(!KindWantsPreviewImage(L"file", L"C:\\Notes\\a.png.txt"),
            L"quicklook_overlay.document_ending_in_txt_has_no_bitmap");
        Check(!KindWantsPreviewImage(L"file", L"C:\\Data\\no_extension"),
            L"quicklook_overlay.no_extension_has_no_bitmap");
        Check(!KindWantsPreviewImage(L"file", L"C:\\Pictures\\a.png\\nested"),
            L"quicklook_overlay.nested_path_after_picture_extension_has_no_bitmap");

        Check(HasVideoExtension(L"C:\\Media\\A.MP4"),
            L"quicklook_overlay.video_extension_is_case_insensitive");
        Check(HasVideoExtension(L"C:/Media/a.m2ts"),
            L"quicklook_overlay.forward_slash_video_extension");
        Check(!HasVideoExtension(L"C:\\Notes\\a.mp4.txt"),
            L"quicklook_overlay.video_extension_must_be_last");
        Check(!HasVideoExtension(L"C:\\Movies\\a.mp4\\nested"),
            L"quicklook_overlay.dot_directory_is_not_a_video");


        // The bitmap the box renders is chosen by BuildQuickLook, not by the caller, so the same
        // picture decision has to hold on the way in: a `file` hit with a cached preview shows the
        // preview, and one without a cached preview says so instead of going blank.
        auto const png = MakeHit(L"file", L"\x7ae.png", L"E:\\Pictures\\\x7ae.png");
        CheckEq(BuildQuickLook(png, L"D:/data/previews/be9dbc9343cfaf76.jpg", true).imagePath,
            L"D:/data/previews/be9dbc9343cfaf76.jpg",
            L"quicklook_overlay.file_kind_picture_uses_cached_bitmap");
        Check(BuildQuickLook(png, std::wstring{}, false).imagePath.empty(),
            L"quicklook_overlay.file_kind_picture_without_cache_has_no_bitmap");
        CheckEq(BuildQuickLook(png, std::wstring{}, false).body,
            L"\x8fd9\x5f20\x56fe\x7247\x8fd8\x6ca1\x6709\x53ef\x7528\x7684\x7f13\x5b58\x9884\x89c8"
            L"\x3002", L"quicklook_overlay.file_kind_picture_explains_missing_cache");
        auto const cover = BuildQuickLook(MakeHit(L"file", L"a.mp4", L"C:\\Media\\a.mp4"),
            L"D:/data/previews/a.jpg", true);
        CheckEq(cover.imagePath, L"D:/data/previews/a.jpg",
            L"quicklook_overlay.video_hit_uses_cached_cover");
        CheckEq(cover.footnote, L"\x89c6\x9891\x9996\x5e27",
            L"quicklook_overlay.video_cover_names_the_source_frame");
        Check(BuildQuickLook(MakeHit(L"file", L"a.mp4", L"C:\\Media\\a.mp4"),
            std::wstring{}, false).imagePath.empty(),
            L"quicklook_overlay.video_without_cover_has_no_bitmap");
    }

    void RunWorkspace()
    {
        // The presentation rules behind the Full Search window (doc 14, 57, 59, 62, 63, 75).
        auto eq = [](wchar_t const* actual, wchar_t const* expected, wchar_t const* name)
        {
            CheckEq(std::wstring{ actual }, expected, name);
        };
        auto row = [](std::uint64_t id, double score, wchar_t const* name,
            std::optional<std::uint64_t> size, std::optional<std::uint64_t> modified)
        {
            SearchResult hit = MakeHit(L"document", name, L"C:\\Work\\x.txt");
            hit.objectId = id;
            hit.score = score;
            hit.indexedSize = size;
            hit.indexedMtimeMs = modified;
            return hit;
        };
        auto facetHit = [](std::uint64_t id, wchar_t const* kind, wchar_t const* name,
            wchar_t const* path, std::optional<std::uint64_t> modified)
        {
            SearchResult hit = MakeHit(kind, name, path);
            hit.objectId = id;
            hit.indexedMtimeMs = modified;
            return hit;
        };
        auto ids = [](std::vector<SearchResult> const& hits)
        {
            std::wstring line;
            for (SearchResult const& hit : hits) {
                if (!line.empty()) {
                    line += L",";
                }
                line += std::to_wstring(hit.objectId);
            }
            return line;
        };
        auto findItem = [](FacetGroup const& group, wchar_t const* label) -> const FacetItem*
        {
            for (FacetItem const& item : group.items) {
                if (item.label == label) {
                    return &item;
                }
            }
            return nullptr;
        };
        auto selectedCount = [](FacetGroup const& group)
        {
            std::size_t selected{};
            for (FacetItem const& item : group.items) {
                if (item.selected) {
                    ++selected;
                }
            }
            return selected;
        };

        // The four views, the four sorts, the four Inspector tabs.
        eq(ViewModeLabel(ViewMode::List), L"\u5217\u8868", L"workspace.view_list");
        eq(ViewModeLabel(ViewMode::Details), L"\u8be6\u60c5\u8868", L"workspace.view_details");
        eq(ViewModeLabel(ViewMode::Gallery), L"\u753b\u5eca", L"workspace.view_gallery");
        eq(ViewModeLabel(ViewMode::Timeline), L"\u65f6\u95f4\u7ebf", L"workspace.view_timeline");
        eq(SortModeLabel(SortMode::Relevance), L"\u76f8\u5173\u5ea6", L"workspace.sort_relevance");
        eq(SortModeLabel(SortMode::Name), L"\u540d\u79f0", L"workspace.sort_name");
        eq(SortModeLabel(SortMode::Size), L"\u5927\u5c0f", L"workspace.sort_size");
        eq(SortModeLabel(SortMode::Modified), L"\u4fee\u6539\u65f6\u95f4", L"workspace.sort_modified");
        eq(InspectorTabLabel(InspectorTab::Preview), L"\u9884\u89c8", L"workspace.tab_preview");
        eq(InspectorTabLabel(InspectorTab::Matches), L"\u5339\u914d", L"workspace.tab_matches");
        eq(InspectorTabLabel(InspectorTab::Info), L"\u4fe1\u606f", L"workspace.tab_info");
        eq(InspectorTabLabel(InspectorTab::Related), L"\u76f8\u5173", L"workspace.tab_related");

        // A lens always names itself, and "Find Similar" always names its dimension (doc 63).
        eq(LensKindLabel(LensKind::None), L"\u641c\u7d22", L"workspace.lens_none_is_search");
        eq(LensKindLabel(LensKind::Location), L"\u540c\u4e00\u4f4d\u7f6e", L"workspace.lens_location");
        eq(LensKindLabel(LensKind::Time), L"\u540c\u4e00\u65f6\u95f4", L"workspace.lens_time");
        eq(LensKindLabel(LensKind::Versions), L"\u7248\u672c\u4e0e\u526f\u672c", L"workspace.lens_versions");
        eq(LensKindLabel(LensKind::Similar), L"\u76f8\u4f3c", L"workspace.lens_similar");
        eq(LensKindLabel(LensKind::Usage), L"\u540c\u4e00\u4f7f\u7528", L"workspace.lens_usage");
        eq(SimilarDimensionLabel(SimilarDimension::Content), L"\u76f8\u4f3c\u5185\u5bb9\uff08\u5bf9\u8c61\u8bed\u4e49\u5411\u91cf\uff09",
            L"workspace.dimension_content");
        eq(SimilarDimensionLabel(SimilarDimension::Picture), L"\u76f8\u4f3c\u753b\u9762\uff08CLIP \u56fe\u50cf\u5411\u91cf\uff09",
            L"workspace.dimension_picture");
        eq(SimilarDimensionLabel(SimilarDimension::Text), L"\u76f8\u4f3c\u6587\u672c\uff08\u6b63\u6587\u8bed\u4e49\u5411\u91cf\uff09",
            L"workspace.dimension_text");
        eq(SimilarDimensionLabel(SimilarDimension::NearDuplicate), L"\u8fd1\u4f3c\u91cd\u590d\uff08simhash \u6307\u7eb9\uff09",
            L"workspace.dimension_duplicate");
        eq(DateBucketLabel(DateBucketAny), L"\u4e0d\u9650\u65f6\u95f4", L"workspace.bucket_any");
        eq(DateBucketLabel(DateBucketDay), L"\u6700\u8fd1 24 \u5c0f\u65f6", L"workspace.bucket_day");
        eq(DateBucketLabel(DateBucketWeek), L"\u6700\u8fd1 7 \u5929", L"workspace.bucket_week");
        eq(DateBucketLabel(DateBucketMonth), L"\u6700\u8fd1 30 \u5929", L"workspace.bucket_month");
        eq(DateBucketLabel(DateBucketEarlier), L"\u66f4\u65e9", L"workspace.bucket_earlier");
        eq(DateBucketLabel(DateBucketCount), L"\u4e0d\u9650\u65f6\u95f4", L"workspace.bucket_unknown_degrades");
        // A ComboBox index is external input; anything undefined falls back to the default.
        Check(ViewModeFromIndex(0u) == ViewMode::List, L"workspace.view_index_zero");
        Check(ViewModeFromIndex(2u) == ViewMode::Gallery, L"workspace.view_index_gallery");
        Check(ViewModeFromIndex(3u) == ViewMode::Timeline, L"workspace.view_index_timeline");
        Check(ViewModeFromIndex(4u) == ViewMode::List, L"workspace.view_index_past_end_degrades");
        Check(ViewModeFromIndex(std::numeric_limits<std::uint32_t>::max()) == ViewMode::List,
            L"workspace.view_index_u32_max_degrades");
        Check(SortModeFromIndex(3u) == SortMode::Modified, L"workspace.sort_index_modified");
        Check(SortModeFromIndex(4u) == SortMode::Relevance, L"workspace.sort_index_past_end");
        Check(SortModeFromIndex(std::numeric_limits<std::uint32_t>::max()) == SortMode::Relevance,
            L"workspace.sort_index_u32_max");
        Check(InspectorTabFromIndex(3u) == InspectorTab::Related, L"workspace.tab_index_related");
        Check(InspectorTabFromIndex(4u) == InspectorTab::Preview, L"workspace.tab_index_past_end");
        Check(InspectorTabFromIndex(std::numeric_limits<std::uint32_t>::max())
            == InspectorTab::Preview, L"workspace.tab_index_u32_max");

        // The Gallery only promises thumbnails for kinds that can have one (doc 57).
        Check(KindIsVisual(L"image"), L"workspace.visual_image");
        Check(KindIsVisual(L"PHOTO"), L"workspace.visual_case_insensitive");
        Check(KindIsVisual(L"Video"), L"workspace.visual_video");
        Check(!KindIsVisual(L""), L"workspace.visual_empty");
        Check(!KindIsVisual(L"pdf"), L"workspace.visual_pdf");
        Check(!KindIsVisual(L"images"), L"workspace.visual_prefix_is_not_a_match");
        Check(!KindIsVisual(L"vi"), L"workspace.visual_shorter_is_not_a_match");
        Check(!KindIsVisual(L"document"), L"workspace.visual_document");

        // Deterministic total order, including the rows the index knows nothing about.
        std::vector<SearchResult> sortable;
        sortable.push_back(row(1, 0.5, L"beta", 10ull, 100ull));
        sortable.push_back(row(2, 0.9, L"Alpha", std::nullopt, std::nullopt));
        sortable.push_back(row(3, std::numeric_limits<double>::quiet_NaN(), L"alpha", 40ull, 50ull));
        std::vector<SearchResult> byRelevance = sortable;
        SortHits(byRelevance, SortMode::Relevance);
        CheckEq(ids(byRelevance), L"2,1,3", L"workspace.sort_relevance_nan_is_neutral");
        std::vector<SearchResult> byName = sortable;
        SortHits(byName, SortMode::Name);
        CheckEq(ids(byName), L"2,3,1", L"workspace.sort_name_is_ascii_case_insensitive");
        std::vector<SearchResult> bySize = sortable;
        SortHits(bySize, SortMode::Size);
        CheckEq(ids(bySize), L"3,1,2", L"workspace.sort_size_unknown_goes_last");
        std::vector<SearchResult> byModified = sortable;
        SortHits(byModified, SortMode::Modified);
        CheckEq(ids(byModified), L"1,3,2", L"workspace.sort_modified_unknown_goes_last");

        std::vector<SearchResult> empty;
        SortHits(empty, SortMode::Name);
        Check(empty.empty(), L"workspace.sort_empty_is_safe");
        std::vector<SearchResult> single;
        single.push_back(row(7, 0.1, L"only", std::nullopt, std::nullopt));
        SortHits(single, SortMode::Modified);
        CheckEq(ids(single), L"7", L"workspace.sort_single_row_survives");
        std::vector<SearchResult> tied;
        tied.push_back(row(5, 0.3, L"same", 1ull, 1ull));
        tied.push_back(row(4, 0.3, L"same", 1ull, 1ull));
        SortHits(tied, SortMode::Size);
        CheckEq(ids(tied), L"4,5", L"workspace.sort_ties_break_on_object_id");

        // Folder rows lead file rows under every sort mode; the selected column
        // only orders rows inside each group.  Without this, sorting by size put
        // a directory between two files because its indexed size was zero.
        std::vector<SearchResult> mixed;
        SearchResult folderHigh = facetHit(14, L"folder", L"alpha-folder", L"C:\\Work\\alpha-folder\\",
            1000ull);
        folderHigh.score = 0.9;
        folderHigh.indexedSize = 1000ull;
        SearchResult folderLow = facetHit(12, L"folder", L"zeta-folder", L"C:\\Work\\zeta-folder\\",
            100ull);
        folderLow.score = 0.2;
        folderLow.indexedSize = 1ull;
        SearchResult fileHigh = facetHit(13, L"file", L"alpha.txt", L"C:\\Work\\alpha.txt",
            10ull);
        fileHigh.score = 0.8;
        fileHigh.indexedSize = 2ull;
        SearchResult fileLow = facetHit(11, L"file", L"zeta.txt", L"C:\\Work\\zeta.txt",
            2000ull);
        fileLow.score = 0.1;
        fileLow.indexedSize = 2000ull;
        mixed = { fileHigh, folderLow, fileLow, folderHigh };
        std::vector<SearchResult> mixedRelevance = mixed;
        SortHits(mixedRelevance, SortMode::Relevance);
        CheckEq(ids(mixedRelevance), L"14,12,13,11", L"workspace.sort_folders_lead_relevance");
        std::vector<SearchResult> mixedName = mixed;
        SortHits(mixedName, SortMode::Name);
        CheckEq(ids(mixedName), L"14,12,13,11", L"workspace.sort_folders_lead_name");
        std::vector<SearchResult> mixedSize = mixed;
        SortHits(mixedSize, SortMode::Size);
        CheckEq(ids(mixedSize), L"14,12,11,13", L"workspace.sort_folders_lead_size");
        std::vector<SearchResult> mixedModified = mixed;
        SortHits(mixedModified, SortMode::Modified);
        CheckEq(ids(mixedModified), L"14,12,11,13", L"workspace.sort_folders_lead_modified");

        // Doc 75: an incomplete page is reported as incomplete, never as an exact total.
        CheckEq(ResultCountLabel(0u, false), L"0 \u6761\u7ed3\u679c", L"workspace.count_zero");
        CheckEq(ResultCountLabel(1u, false), L"1 \u6761\u7ed3\u679c", L"workspace.count_one");
        CheckEq(ResultCountLabel(28u, true), L"28+ \u6761\u7ed3\u679c", L"workspace.count_more_results");
        std::wstring const hugeCount = ResultCountLabel(SIZE_MAX, true);
        Check(hugeCount.size() < 40u && hugeCount.find(L" \u6761\u7ed3\u679c") != std::wstring::npos,
            L"workspace.count_size_max_is_bounded", L"actual=" + hugeCount);

        // The single status line (doc 75).
        StatusInput full;
        full.bufferCount = 3u;
        full.resultCount = 28u;
        full.moreResults = true;
        full.semanticRefined = true;
        full.indexReady = true;
        full.elapsedMs = 42ull;
        CheckEq(StatusLine(full), L"\u7f13\u51b2\u533a 3 \u00b7 28+ \u6761\u7ed3\u679c \u00b7 \u5df2\u8bed\u4e49\u7cbe\u70bc \u00b7 \u7d22\u5f15\u5c31\u7eea \u00b7 42 ms",
            L"workspace.status_full");
        StatusInput cold;
        CheckEq(StatusLine(cold), L"\u7f13\u51b2\u533a 0 \u00b7 0 \u6761\u7ed3\u679c \u00b7 \u4ec5\u8bcd\u6cd5\u5339\u914d \u00b7 \u7d22\u5f15\u5efa\u7acb\u4e2d",
            L"workspace.status_cold_without_elapsed");
        StatusInput lexical;
        lexical.bufferCount = 1u;
        lexical.resultCount = 5u;
        lexical.semanticRefined = true;
        lexical.elapsedMs = 0ull;
        CheckEq(StatusLine(lexical), L"\u7f13\u51b2\u533a 1 \u00b7 5 \u6761\u7ed3\u679c \u00b7 \u5df2\u8bed\u4e49\u7cbe\u70bc \u00b7 \u7d22\u5f15\u5efa\u7acb\u4e2d \u00b7 0 ms",
            L"workspace.status_index_not_ready");
        StatusInput extreme;
        extreme.bufferCount = SIZE_MAX;
        extreme.resultCount = SIZE_MAX;
        extreme.moreResults = true;
        extreme.semanticRefined = true;
        extreme.indexReady = true;
        extreme.elapsedMs = std::numeric_limits<std::uint64_t>::max();
        Check(StatusLine(extreme).size() <= MaxStatusChars, L"workspace.status_bounded");
        // Doc 62: a lens is a derived temporary search and the window has to say so.
        std::wstring const explanation{ LensExplanation() };
        Check(explanation.find(L"\u4e34\u65f6\u641c\u7d22") != std::wstring::npos,
            L"workspace.lens_explains_temporary");
        Check(explanation.find(L"\u4fdd\u5b58") != std::wstring::npos,
            L"workspace.lens_explains_saving");

        std::vector<LensEntry> stack;
        Check(!PushLens(stack, LensEntry{ LensKind::None, L"x" }), L"workspace.lens_none_rejected");
        Check(stack.empty(), L"workspace.lens_none_changes_nothing");
        Check(!PopLens(stack), L"workspace.lens_pop_empty_is_false");
        Check(PushLens(stack, LensEntry{ LensKind::Similar, L"photo.jpg" }),
            L"workspace.lens_push_similar");
        CheckCount(stack.size(), 1u, L"workspace.lens_depth_after_one");
        Check(!PushLens(stack, LensEntry{ LensKind::Similar, L"photo.jpg" }),
            L"workspace.lens_duplicate_of_top_rejected");
        CheckCount(stack.size(), 1u, L"workspace.lens_duplicate_changes_nothing");
        Check(PushLens(stack, LensEntry{ LensKind::Location, L"C:\\Work" }),
            L"workspace.lens_push_location");
        CheckEq(LensBreadcrumb(L"\u62a5\u544a", stack),
            L"\u641c\u7d22\uff1a\u62a5\u544a > \u76f8\u4f3c\u4e8e\u201cphoto.jpg\u201d > \u540c\u4e00\u4f4d\u7f6e\u201cC:\\Work\u201d", L"workspace.lens_breadcrumb");
        Check(LensSegment(LensEntry{ LensKind::None, L"x" }).empty(),
            L"workspace.lens_segment_none_is_empty");
        CheckEq(LensSegment(LensEntry{ LensKind::Time, L"" }), L"\u540c\u4e00\u65f6\u95f4",
            L"workspace.lens_segment_without_argument");
        Check(PopLens(stack), L"workspace.lens_pop_reports_success");
        CheckCount(stack.size(), 1u, L"workspace.lens_depth_after_pop");
        CheckEq(LensBreadcrumb(L"\u62a5\u544a", stack), L"\u641c\u7d22\uff1a\u62a5\u544a > \u76f8\u4f3c\u4e8e\u201cphoto.jpg\u201d",
            L"workspace.lens_breadcrumb_after_pop");
        Check(PopLens(stack), L"workspace.lens_pop_last");
        Check(stack.empty(), L"workspace.lens_pop_empties_stack");
        CheckEq(LensBreadcrumb(L"\u62a5\u544a", stack), L"\u641c\u7d22\uff1a\u62a5\u544a", L"workspace.lens_breadcrumb_root_only");
        CheckEq(LensBreadcrumb(L"", stack), L"\u641c\u7d22\uff1a", L"workspace.lens_breadcrumb_empty_query");

        std::vector<LensEntry> deep;
        for (std::uint32_t index = 0u; index < MaxLensDepth; ++index) {
            PushLens(deep, LensEntry{ LensKind::Location, L"p" + std::to_wstring(index) });
        }
        CheckCount(deep.size(), MaxLensDepth, L"workspace.lens_depth_reaches_cap");
        Check(!PushLens(deep, LensEntry{ LensKind::Time, L"overflow" }),
            L"workspace.lens_depth_cap_rejects");
        CheckCount(deep.size(), MaxLensDepth, L"workspace.lens_depth_cap_is_stable");

        std::vector<LensEntry> clamped;
        Check(PushLens(clamped, LensEntry{ LensKind::Similar, std::wstring(200u, L'x') }),
            L"workspace.lens_long_argument_still_pushes");
        CheckCount(clamped.size(), 1u, L"workspace.lens_long_argument_depth");
        CheckCount(clamped[0].argument.size(), MaxLensArgumentChars,
            L"workspace.lens_argument_clamped");
        Check(!clamped[0].argument.empty() && clamped[0].argument.back() == L'\u2026',
            L"workspace.lens_argument_clamp_marks_truncation");
        std::wstring const clampedSegment = LensSegment(clamped[0]);
        Check(clampedSegment.size() <= MaxLensArgumentChars + 16u
            && clampedSegment.find(L'\u2026') != std::wstring::npos,
            L"workspace.lens_segment_clamped");

        std::vector<LensEntry> wide;
        PushLens(wide, LensEntry{ LensKind::Location, std::wstring(200u, L'a') });
        PushLens(wide, LensEntry{ LensKind::Time, std::wstring(200u, L'b') });
        PushLens(wide, LensEntry{ LensKind::Usage, std::wstring(200u, L'c') });
        std::wstring const wideCrumb = LensBreadcrumb(std::wstring(300u, L'q'), wide);
        CheckCount(wideCrumb.size(), MaxCrumbChars, L"workspace.lens_breadcrumb_clamped");
        Check(wideCrumb.rfind(L"\u641c\u7d22\uff1a", 0u) == 0u, L"workspace.lens_breadcrumb_keeps_query_prefix");
        Check(wideCrumb.find(L" > ") != std::wstring::npos, L"workspace.lens_breadcrumb_keeps_separators");
        // Doc 14/75: the REFINE column, from the rows that are actually on screen.
        const std::uint64_t now = 1760000000000ull;
        const std::uint64_t day = MillisecondsPerDay;
        std::vector<RootInfo> roots;
        roots.push_back(RootInfo{ 1, L"C:\\Work", L"\u5de5\u4f5c\u76d8", true });
        roots.push_back(RootInfo{ 2, L"D:\\\u6750\u6599", L"\u8d44\u6599\u76d8", true });
        roots.push_back(RootInfo{ 3, L"E:\\off", L"\u79bb\u7ebf\u76d8", false });
        std::vector<SearchResult> hits;
        hits.push_back(facetHit(11, L"image", L"a.png", L"C:\\Work\\a.png", now));
        hits.push_back(facetHit(12, L"pdf", L"b.pdf", L"D:\\\u6750\u6599\\b.pdf", now - 3ull * day));
        hits.push_back(facetHit(13, L"pdf", L"c.pdf", L"D:\\\u6750\u6599\\c.pdf", std::nullopt));
        hits.push_back(facetHit(14, L"", L"d.txt", L"\\\\server\\share\\d.txt", now - 400ull * day));
        hits.push_back(facetHit(15, L"pdf", L"e.pdf", L"C:\\Work\\e.pdf", now - 20ull * day));
        hits.push_back(facetHit(16, L"image", L"f.png", L"C:\\Work", now + 5000ull));

        std::vector<FacetGroup> const facets = BuildFacets(hits, roots, now, FacetSelection{}, {});
        CheckCount(facets.size(), MaxFacetGroups, L"workspace.facet_group_count");
        Check(facets.size() == MaxFacetGroups, L"workspace.facet_groups_available");
        if (facets.size() == MaxFacetGroups) {
            CheckEq(facets[0].title, L"\u7c7b\u578b", L"workspace.facet_title_type");
            CheckEq(facets[1].title, L"\u65f6\u95f4", L"workspace.facet_title_time");
            CheckEq(facets[2].title, L"\u6765\u6e90", L"workspace.facet_title_source");
            CheckEq(facets[3].title, L"\u5df2\u5b58\u641c\u7d22", L"workspace.facet_title_saved");

            CheckCount(facets[0].items.size(), 2u, L"workspace.facet_type_items");
            const FacetItem* pdf = findItem(facets[0], L"pdf");
            const FacetItem* image = findItem(facets[0], L"image");
            Check(pdf != nullptr && pdf->count == 3u, L"workspace.facet_type_pdf_count");
            Check(image != nullptr && image->count == 2u, L"workspace.facet_type_image_count");
            Check(pdf != nullptr && pdf->value == pdf->label, L"workspace.facet_type_value_is_label");
            CheckCount(selectedCount(facets[0]), 0u, L"workspace.facet_type_no_selection");

            CheckCount(facets[1].items.size(), 4u, L"workspace.facet_time_items");
            const FacetItem* today = findItem(facets[1], L"\u6700\u8fd1 24 \u5c0f\u65f6");
            const FacetItem* week = findItem(facets[1], L"\u6700\u8fd1 7 \u5929");
            const FacetItem* month = findItem(facets[1], L"\u6700\u8fd1 30 \u5929");
            const FacetItem* earlier = findItem(facets[1], L"\u66f4\u65e9");
            // The future-dated row clamps to age zero instead of underflowing the counter.
            Check(today != nullptr && today->count == 2u, L"workspace.facet_time_day_counts_future");
            CheckEq(today != nullptr ? today->value : L"?", L"1", L"workspace.facet_time_day_value");
            Check(week != nullptr && week->count == 1u, L"workspace.facet_time_week");
            CheckEq(week != nullptr ? week->value : L"?", L"2", L"workspace.facet_time_week_value");
            Check(month != nullptr && month->count == 1u, L"workspace.facet_time_month");
            Check(earlier != nullptr && earlier->count == 1u, L"workspace.facet_time_earlier");
            CheckEq(earlier != nullptr ? earlier->value : L"?", L"4",
                L"workspace.facet_time_earlier_value");

            CheckCount(facets[2].items.size(), 2u, L"workspace.facet_source_items");
            const FacetItem* work = findItem(facets[2], L"\u5de5\u4f5c\u76d8");
            const FacetItem* material = findItem(facets[2], L"\u8d44\u6599\u76d8");
            Check(work != nullptr && work->count == 3u, L"workspace.facet_source_work_count");
            Check(material != nullptr && material->count == 2u, L"workspace.facet_source_material_count");
            Check(findItem(facets[2], L"\u79bb\u7ebf\u76d8") == nullptr, L"workspace.facet_disabled_root_ignored");

            Check(facets[3].items.empty(), L"workspace.facet_saved_has_no_items");
            CheckEq(facets[3].emptyReason, L"\u8fd8\u6ca1\u6709\u4fdd\u5b58\u7684\u641c\u7d22\u3002\u586b\u597d\u5173\u952e\u8bcd\u540e\u6309\u300c\u4fdd\u5b58\u641c\u7d22\u300d\uff0c\u4e4b\u540e\u53ef\u4ee5\u5728\u8fd9\u91cc\u4e00\u952e\u91cd\u653e\u3002",
                L"workspace.facet_saved_explains_itself");
        }

        FacetSelection picked;
        picked.kind = L"pdf";
        picked.rootLabel = L"\u8d44\u6599\u76d8";
        picked.dateBucket = DateBucketWeek;
        std::vector<FacetGroup> const shown = BuildFacets(hits, roots, now, picked, {});
        if (shown.size() == MaxFacetGroups) {
            const FacetItem* pdf = findItem(shown[0], L"pdf");
            const FacetItem* image = findItem(shown[0], L"image");
            Check(pdf != nullptr && pdf->selected, L"workspace.facet_selection_type_on");
            Check(image != nullptr && !image->selected, L"workspace.facet_selection_type_off");
            CheckCount(selectedCount(shown[0]), 1u, L"workspace.facet_selection_type_single");
            CheckCount(selectedCount(shown[1]), 1u, L"workspace.facet_selection_time_single");
            const FacetItem* week = findItem(shown[1], L"\u6700\u8fd1 7 \u5929");
            Check(week != nullptr && week->selected, L"workspace.facet_selection_time_on");
            CheckCount(selectedCount(shown[2]), 1u, L"workspace.facet_selection_source_single");
            const FacetItem* material = findItem(shown[2], L"\u8d44\u6599\u76d8");
            Check(material != nullptr && material->selected, L"workspace.facet_selection_source_on");
        }

        FacetSelection stale;
        stale.kind = L"ppt";
        std::vector<FacetGroup> const unshaded = BuildFacets(hits, roots, now, stale, {});
        Check(unshaded.size() == MaxFacetGroups && selectedCount(unshaded[0]) == 0u,
            L"workspace.facet_stale_selection_shows_nothing_on");

        std::vector<FacetGroup> const nothing = BuildFacets({}, roots, now, FacetSelection{}, {});
        CheckCount(nothing.size(), MaxFacetGroups, L"workspace.facet_empty_group_count");
        if (nothing.size() == MaxFacetGroups) {
            CheckEq(nothing[0].emptyReason, L"\u8fd9\u6279\u7ed3\u679c\u6ca1\u6709\u53ef\u7528\u7684\u7c7b\u578b\u4fe1\u606f\u3002",
                L"workspace.facet_empty_type_explains");
            CheckEq(nothing[1].emptyReason, L"\u8fd9\u6279\u7ed3\u679c\u6ca1\u6709\u53ef\u7528\u7684\u4fee\u6539\u65f6\u95f4\u3002",
                L"workspace.facet_empty_time_explains");
            CheckEq(nothing[2].emptyReason, L"\u8fd9\u6279\u7ed3\u679c\u90fd\u4e0d\u5728\u5df2\u542f\u7528\u7684\u626b\u63cf\u4f4d\u7f6e\u5185\u3002",
                L"workspace.facet_empty_source_explains");
            Check(!nothing[3].emptyReason.empty(), L"workspace.facet_empty_saved_explains");
        }

        std::vector<FacetGroup> const noRoots = BuildFacets(hits, {}, now, FacetSelection{}, {});
        Check(noRoots.size() == MaxFacetGroups && noRoots[2].items.empty()
            && !noRoots[2].emptyReason.empty(), L"workspace.facet_without_roots_source_explains");
        Check(noRoots.size() == MaxFacetGroups && noRoots[0].items.size() == 2u,
            L"workspace.facet_without_roots_type_survives");

        std::vector<SearchResult> many;
        for (std::uint32_t index = 0u; index < 14u; ++index) {
            many.push_back(facetHit(index, (L"kind" + std::to_wstring(index)).c_str(), L"f", L"",
                std::nullopt));
        }
        std::vector<FacetGroup> const capped = BuildFacets(many, {}, now, FacetSelection{}, {});
        if (capped.size() == MaxFacetGroups) {
            CheckCount(capped[0].items.size(), MaxFacetItems + 1u, L"workspace.facet_cap_with_remainder");
            CheckEq(capped[0].items.front().label, L"kind0", L"workspace.facet_cap_first_label");
            CheckEq(capped[0].items[MaxFacetItems - 1u].label, L"kind7",
                L"workspace.facet_cap_last_ranked_label");
            const FacetItem* other = findItem(capped[0], L"\u5176\u4ed6\u7c7b\u578b");
            Check(other != nullptr && other->count == 2u, L"workspace.facet_remainder_count");
            Check(other != nullptr && other->value.empty(), L"workspace.facet_remainder_is_not_a_value");
        }

        // A folder row is folded out of path-only matches, and the daemon's kind filter does not
        // accept "folder": the type facet must count it into the remainder instead of offering a
        // token that would be rejected on click.
        std::vector<SearchResult> folded;
        folded.push_back(facetHit(1, L"pdf", L"report.pdf", L"C:\\Work\\report.pdf", now));
        folded.push_back(facetHit(2, L"folder", L"Work", L"C:\\Work\\", now));
        std::vector<FacetGroup> const withFolder =
            BuildFacets(folded, roots, now, FacetSelection{}, {});
        if (withFolder.size() == MaxFacetGroups) {
            Check(findItem(withFolder[0], L"folder") == nullptr,
                L"workspace.facet_folder_is_not_a_clickable_kind");
            const FacetItem* pdf = findItem(withFolder[0], L"pdf");
            Check(pdf != nullptr && pdf->count == 1u,
                L"workspace.facet_folder_keeps_the_file_kind");
            const FacetItem* other = findItem(withFolder[0], L"其他类型");
            Check(other != nullptr && other->count == 1u,
                L"workspace.facet_folder_counts_into_remainder");
            const FacetItem* work = findItem(withFolder[2], L"工作盘");
            Check(work != nullptr && work->count == 2u,
                L"workspace.facet_folder_is_still_counted_by_source");
        }

        // The key table is bounded, and the rows it cannot name still have to be counted.
        std::vector<SearchResult> flood;
        for (std::uint32_t index = 0u; index < 70u; ++index) {
            flood.push_back(facetHit(index, (L"k" + std::to_wstring(index)).c_str(), L"f", L"",
                std::nullopt));
        }
        std::vector<FacetGroup> const flooded = BuildFacets(flood, {}, now, FacetSelection{}, {});
        if (flooded.size() == MaxFacetGroups) {
            CheckCount(flooded[0].items.size(), MaxFacetItems + 1u, L"workspace.facet_flood_cap");
            std::uint64_t accounted{};
            for (FacetItem const& item : flooded[0].items) {
                accounted += item.count;
            }
            Check(accounted == 70ull, L"workspace.facet_flood_counts_every_row",
                L"actual=" + std::to_wstring(accounted));
            const FacetItem* other = findItem(flooded[0], L"\u5176\u4ed6\u7c7b\u578b");
            Check(other != nullptr && other->count == 58u, L"workspace.facet_flood_remainder_count",
                other == nullptr ? L"missing" : L"actual=" + std::to_wstring(other->count));
        }

        std::vector<SearchResult> oversizedKind;
        oversizedKind.push_back(facetHit(1, std::wstring(100u, L'k').c_str(), L"f", L"", std::nullopt));
        std::vector<FacetGroup> const clampedFacet = BuildFacets(
            oversizedKind, {}, now, FacetSelection{}, {});
        if (clampedFacet.size() == MaxFacetGroups) {
            CheckCount(clampedFacet[0].items.size(), 1u, L"workspace.facet_long_kind_one_item");
            const FacetItem* item = clampedFacet[0].items.empty() ? nullptr : &clampedFacet[0].items[0];
            Check(item != nullptr && item->label.size() == MaxFacetLabelChars,
                L"workspace.facet_long_kind_label_clamped");
            Check(item != nullptr && item->value == item->label, L"workspace.facet_long_kind_value_clamped");
        }

        std::vector<SearchResult> offlineOnly;
        offlineOnly.push_back(facetHit(1, L"pdf", L"x.txt", L"E:\\off\\x.txt", std::nullopt));
        std::vector<FacetGroup> const offline = BuildFacets(
            offlineOnly, roots, now, FacetSelection{}, {});
        Check(offline.size() == MaxFacetGroups && offline[2].items.empty()
            && !offline[2].emptyReason.empty(), L"workspace.facet_offline_root_not_offered");

        // The saved-search group (doc 56): one button per persisted definition, and unlike
        // the other three groups its rows do not come from the page on screen.
        std::vector<omni::ipc::SavedSearch> savedRows;
        for (std::uint32_t index = 0u; index < 2u; ++index) {
            omni::ipc::SavedSearch usable;
            usable.id = static_cast<std::int64_t>(index) + 1;
            usable.title = L"saved" + std::to_wstring(index);
            usable.query = usable.title;
            savedRows.push_back(usable);
        }
        omni::ipc::SavedSearch untitled;
        untitled.id = 3;
        untitled.query = L"no title";
        savedRows.push_back(untitled);
        omni::ipc::SavedSearch headless;
        headless.id = 4;
        headless.title = L"no query";
        savedRows.push_back(headless);
        std::vector<FacetGroup> const withSaved = BuildFacets(
            hits, roots, now, FacetSelection{}, savedRows);
        Check(withSaved.size() == MaxFacetGroups && withSaved[3].items.size() == 2u,
            L"workspace.facet_saved_skips_unusable_rows");
        Check(withSaved.size() == MaxFacetGroups && !withSaved[3].items.empty()
            && withSaved[3].items[0].label == L"saved0"
            && withSaved[3].items[0].value == L"saved0",
            L"workspace.facet_saved_button_names_the_definition");
        Check(withSaved.size() == MaxFacetGroups && selectedCount(withSaved[3]) == 0u,
            L"workspace.facet_saved_none_selected_by_default");
        Check(withSaved.size() == MaxFacetGroups
            && std::all_of(withSaved[3].items.begin(), withSaved[3].items.end(),
                [](FacetItem const& item) { return item.count == 0u; }),
            L"workspace.facet_saved_rows_carry_no_page_count");

        FacetSelection savedPick;
        savedPick.savedTitle = L"saved1";
        std::vector<FacetGroup> const replayed = BuildFacets(hits, roots, now, savedPick, savedRows);
        Check(replayed.size() == MaxFacetGroups && selectedCount(replayed[3]) == 1u,
            L"workspace.facet_saved_selection_marks_exactly_one_row");

        std::vector<omni::ipc::SavedSearch> crowded;
        for (std::uint32_t index = 0u; index < 20u; ++index) {
            omni::ipc::SavedSearch crowdedRow;
            crowdedRow.id = static_cast<std::int64_t>(index) + 1;
            crowdedRow.title = L"s" + std::to_wstring(index);
            crowdedRow.query = crowdedRow.title;
            crowded.push_back(std::move(crowdedRow));
        }
        std::vector<FacetGroup> const crowdedSaved = BuildFacets(
            {}, {}, now, FacetSelection{}, crowded);
        Check(crowdedSaved.size() == MaxFacetGroups
            && crowdedSaved[3].items.size() == MaxFacetItems,
            L"workspace.facet_saved_group_capped");

        omni::ipc::SavedSearch verbose;
        verbose.id = 1;
        verbose.title = std::wstring(200u, L't');
        verbose.query = verbose.title;
        std::vector<FacetGroup> const longSaved = BuildFacets(
            {}, {}, now, FacetSelection{}, { verbose });
        Check(longSaved.size() == MaxFacetGroups && !longSaved[3].items.empty()
            && longSaved[3].items[0].label.size() == MaxFacetLabelChars,
            L"workspace.facet_saved_long_title_clamped");
    }

    void RunFormat()
    {
        CheckEq(FormatByteSize(std::nullopt), L"\x2014", L"format.size_absent_is_dash");
        CheckEq(FormatByteSize(0ull), L"0 B", L"format.size_zero");
        CheckEq(FormatByteSize(1ull), L"1 B", L"format.size_one_byte");
        CheckEq(FormatByteSize(1023ull), L"1023 B", L"format.size_below_kib_boundary");
        CheckEq(FormatByteSize(1024ull), L"1.0 KB", L"format.size_at_kib_boundary");
        CheckEq(FormatByteSize(1025ull), L"1.0 KB", L"format.size_above_kib_boundary");
        CheckEq(FormatByteSize(1024ull * 1024ull), L"1.0 MB", L"format.size_mebib");
        CheckEq(FormatByteSize(1024ull * 1024ull * 1024ull), L"1.0 GB", L"format.size_gibibyte");
        CheckEq(FormatByteSize(1024ull * 1024ull * 1024ull * 1024ull), L"1.0 TB",
            L"format.size_tebibyte");
        CheckEq(FormatByteSize(std::numeric_limits<std::uint64_t>::max()), L"16777216.0 TB",
            L"format.size_u64_max_does_not_overflow");

        CheckEq(FormatEpochMs(std::nullopt), L"", L"format.time_absent_is_empty");
        Check(FormatEpochMs(0ull).find(L"1970-01-01") != std::wstring::npos,
            L"format.time_zero_renders_the_unix_epoch");
        Check(FormatEpochMs(1700000000000ull).find(L"2023") != std::wstring::npos,
            L"format.time_known_epoch");
        Check(FormatEpochMs(1700000000000ull).size() == 16u, L"format.time_layout_length");
        CheckEq(FormatEpochMs(253402300799001ull), L"\x65f6\x95f4\x8d85\x51fa\x8303\x56f4",
            L"format.time_past_ceiling_marker");
        CheckEq(FormatEpochMs(std::numeric_limits<std::uint64_t>::max()),
            L"\x65f6\x95f4\x8d85\x51fa\x8303\x56f4", L"format.time_u64_max_marker");
        Check(FormatEpochMs(1ull).size() == 16u, L"format.time_one_millisecond_renders");
    }

    void RunRoots()
    {
        RootInfo work{ 1, L"C:\\Work", L"Work", true };
        RootInfo notes{ 2, L"C:\\Work\\Notes", L"Notes", true };
        RootInfo disabled{ 3, L"C:\\Other", L"Other", false };
        RootInfo trailing{ 4, L"C:\\Trailing\\", L"Trailing", true };
        RootInfo zero{ 0, L"C:\\Zero", L"Zero", true };
        std::vector<RootInfo> roots{ work, notes, disabled, trailing, zero };

        Check(ResolveRootId(L"C:\\Work\\Notes\\a.md", roots) == 2, L"roots.longest_prefix_wins");
        Check(ResolveRootId(L"C:\\Work\\a.md", roots) == 1, L"roots.shallower_root_when_not_nested");
        Check(ResolveRootId(L"C:\\Work", roots) == 1, L"roots.exact_root_match");
        Check(ResolveRootId(L"c:\\work\\a.md", roots) == 1, L"roots.match_is_case_insensitive");
        Check(ResolveRootId(L"C:\\Other\\a.md", roots) == 0, L"roots.disabled_root_never_matches");
        Check(ResolveRootId(L"C:\\Zero\\a.md", roots) == 0, L"roots.non_positive_id_never_matches");
        Check(ResolveRootId(L"C:\\Trailing\\a.md", roots) == 4, L"roots.trailing_separator_root");
        Check(ResolveRootId(L"C:\\Workplace\\a.md", roots) == 0,
            L"roots.textual_prefix_without_separator_rejected");
        Check(ResolveRootId(L"D:\\a.md", roots) == 0, L"roots.unrelated_volume_resolves_zero");
        Check(ResolveRootId(L"", roots) == 0, L"roots.empty_path_resolves_zero");
        Check(ResolveRootId(L"C:\\Work\\a.md", {}) == 0, L"roots.no_roots_resolves_zero");

        std::vector<RootInfo> crowded;
        for (std::int64_t id = 1; id <= 100; ++id) {
            crowded.push_back(RootInfo{ id, L"C:\\R" + std::to_wstring(id), L"", true });
        }
        crowded.push_back(RootInfo{ 101, L"C:\\Deep", L"", true });
        Check(ResolveRootId(L"C:\\Deep\\a.md", crowded) == 0,
            L"roots.scan_is_bounded_to_the_first_64_roots");
    }

    void RunBuffer()
    {
        FileBuffer buffer;
        Check(buffer.Size() == 0u, L"buffer.starts_empty");
        Check(!buffer.Contains(1u), L"buffer.empty_does_not_contain");
        Check(buffer.Add(1u), L"buffer.first_add_accepted");
        Check(!buffer.Add(1u), L"buffer.duplicate_add_rejected");
        CheckCount(buffer.Size(), 1u, L"buffer.duplicate_does_not_grow");
        Check(buffer.Contains(1u), L"buffer.contains_after_add");
        Check(buffer.Remove(1u), L"buffer.remove_reports_removal");
        Check(!buffer.Remove(1u), L"buffer.remove_missing_reports_false");
        Check(buffer.Toggle(1u), L"buffer.toggle_of_absent_id_adds");
        buffer.Toggle(1u);
        CheckCount(buffer.Size(), 0u, L"buffer.toggle_of_present_id_removes");

        for (std::uint64_t id = 1; id <= 63u; ++id) {
            Check(buffer.Add(id) || id == 1u, L"buffer.fill_until_one_below_cap");
        }
        CheckCount(buffer.Size(), 63u, L"buffer.size_one_below_cap");
        Check(!buffer.Full(), L"buffer.not_full_one_below_cap");
        Check(buffer.Add(64u), L"buffer.add_at_cap");
        CheckCount(buffer.Size(), MaxBufferItems, L"buffer.size_at_cap");
        Check(buffer.Full(), L"buffer.full_at_cap");
        Check(!buffer.Add(65u), L"buffer.add_above_cap_rejected");
        CheckCount(buffer.Size(), MaxBufferItems, L"buffer.rejection_does_not_grow");
        auto const snapshot = buffer.Snapshot();
        CheckCount(snapshot.size(), MaxBufferItems, L"buffer.snapshot_matches_size");
        bool ordered = snapshot.size() == MaxBufferItems;
        for (std::size_t index = 0; index < snapshot.size(); ++index) {
            if (snapshot[index] != index + 1u) {
                ordered = false;
            }
        }
        Check(ordered, L"buffer.snapshot_is_insertion_ordered");
        Check(buffer.Remove(32u), L"buffer.remove_middle");
        Check(!buffer.Full(), L"buffer.not_full_after_removal");
        Check(buffer.Add(65u), L"buffer.add_after_removal");
        buffer.Clear();
        CheckCount(buffer.Size(), 0u, L"buffer.clear_empties");
        Check(!buffer.Full(), L"buffer.clear_releases_full");
        Check(buffer.Snapshot().empty(), L"buffer.snapshot_empty_after_clear");

        FileBuffer zero;
        Check(!zero.Add(0u) || zero.Contains(0u), L"buffer.zero_id_is_not_special_cased");

        // P1-01: the settings FIFO is bounded, per-kind coalescing, order preserving.
        struct QueueAction
        {
            int kind = 0;
            int value = 0;
        };
        BoundedActionQueue<QueueAction, int> actionQueue{ 3u };
        Check(actionQueue.Empty(), L"buffer.action_queue_starts_empty");
        QueueAction popped;
        Check(!actionQueue.Pop(popped), L"buffer.action_queue_empty_pop_rejected");
        Check(actionQueue.Push(1, QueueAction{ 1, 10 }), L"buffer.action_queue_first_push_accepted");
        Check(actionQueue.Push(2, QueueAction{ 2, 20 }), L"buffer.action_queue_second_push_accepted");
        CheckCount(actionQueue.Size(), 2u, L"buffer.action_queue_size_two");
        Check(actionQueue.Push(1, QueueAction{ 1, 11 }), L"buffer.action_queue_same_kind_coalesced");
        CheckCount(actionQueue.Size(), 2u, L"buffer.action_queue_coalesce_keeps_size");
        Check(actionQueue.Push(3, QueueAction{ 3, 30 }), L"buffer.action_queue_fill_to_cap");
        Check(!actionQueue.Push(4, QueueAction{ 4, 40 }), L"buffer.action_queue_above_cap_rejected");
        CheckCount(actionQueue.Size(), 3u, L"buffer.action_queue_rejection_keeps_size");
        Check(actionQueue.Push(2, QueueAction{ 2, 21 }), L"buffer.action_queue_middle_kind_coalesced");
        bool queueOrderOk = actionQueue.Pop(popped) && popped.kind == 1 && popped.value == 11;
        queueOrderOk = queueOrderOk && actionQueue.Pop(popped) && popped.kind == 2 && popped.value == 21;
        queueOrderOk = queueOrderOk && actionQueue.Pop(popped) && popped.kind == 3 && popped.value == 30;
        Check(queueOrderOk, L"buffer.action_queue_fifo_order_preserved");
        Check(actionQueue.Empty(), L"buffer.action_queue_drained");
    }

    void RunNeighbourScopes()
    {
        Check(NeighborWindowMs(0u) == 0, L"scope.off_is_zero_window");
        Check(NeighborWindowMs(1u) == 3600000, L"scope.hour_window");
        Check(NeighborWindowMs(2u) == 86400000, L"scope.day_window");
        Check(NeighborWindowMs(3u) == 604800000, L"scope.week_window");
        Check(NeighborWindowMs(4u) == 0, L"scope.above_max_degrades_to_off");
        Check(NeighborWindowMs(std::numeric_limits<std::uint32_t>::max()) == 0,
            L"scope.max_u32_degrades_to_off");
        bool labelsOk = true;
        for (std::uint32_t index = 0; index < 8u; ++index) {
            wchar_t const* label = NeighborScopeLabel(index);
            if (label == nullptr || *label == 0) {
                labelsOk = false;
            }
        }
        Check(labelsOk, L"scope.every_index_has_a_label");
    }

    // ---------------------------------------------------------------- wire (ADR-IPC-WIRE-002)

    template <typename Action>
    bool Throws(Action action)
    {
        try {
            action();
        }
        catch (std::exception const&) {
            return true;
        }
        return false;
    }

    std::vector<std::uint8_t> DoubleBytes(double value)
    {
        std::vector<std::uint8_t> bytes(sizeof(value), 0u);
        std::memcpy(bytes.data(), &value, sizeof(value));
        return bytes;
    }

    // Mirrors DecodeHit exactly; the point is that a hand-built frame and a daemon
    // frame are indistinguishable to the decoder.
    void WriteSyntheticHit(ByteWriter& writer, std::uint64_t objectId, std::wstring const& name,
        std::wstring const& path, std::uint64_t similar = omni::ipc::wire::ProtocolMinor)
    {
        writer.Varint(objectId);
        const std::vector<std::uint8_t> score = DoubleBytes(1.5);
        writer.Raw(score.data(), score.size());
        writer.String(L"file");
        writer.String(name);
        writer.String(path);
        writer.Varint(0u);              // duplicates
        writer.Varint(0u);              // group token: None
        writer.Varint(0u);              // duplicate samples
        writer.Varint(0u);              // indexedSize: None
        writer.Varint(0u);              // indexedMtimeMs: None
        if (similar >= omni::ipc::wire::TextSpanEvidenceMinor) {
            writer.Varint(0u);          // v40 similar: none
        }
    }

    std::vector<std::uint8_t> SyntheticHitList(std::uint64_t variant, std::size_t hits)
    {
        ByteWriter writer;
        writer.Varint(variant);
        writer.Varint(7u);              // generation
        writer.Varint(hits);
        for (std::size_t index = 0; index < hits; ++index) {
            WriteSyntheticHit(writer, index + 1u, L"report-" + std::to_wstring(index) + L".md",
                L"C:\\notes\\report-" + std::to_wstring(index) + L".md");
        }
        return writer.Bytes();
    }

    void RunWireCodec()
    {
        // Varint round trip, including the two encode-length boundaries.
        std::size_t varintOk = 0;
        for (std::uint64_t value : { 0ull, 1ull, 127ull, 128ull, 300ull, 16383ull, 16384ull,
                0xFFFFFFFFull, 1ull << 32, std::numeric_limits<std::uint64_t>::max() }) {
            ByteWriter writer;
            writer.Varint(value);
            ByteReader reader{ writer.Bytes() };
            if (reader.Varint() == value && reader.Offset() == writer.Bytes().size()) {
                ++varintOk;
            }
        }
        Check(varintOk == 10u, L"wire.varint_round_trip", std::to_wstring(varintOk));

        std::size_t signedOk = 0;
        for (std::int64_t value : { 0LL, 1LL, -1LL, 2LL, -2LL, 123456789LL,
                std::numeric_limits<std::int64_t>::min(),
                std::numeric_limits<std::int64_t>::max() }) {
            ByteWriter writer;
            writer.SignedVarint(value);
            ByteReader reader{ writer.Bytes() };
            if (reader.SignedVarint() == value) {
                ++signedOk;
            }
        }
        Check(signedOk == 8u, L"wire.zigzag_round_trip_including_i64_extremes",
            std::to_wstring(signedOk));

        ByteWriter strings;
        strings.String(L"");
        strings.String(L"report notes");
        strings.String(L"季度 报告");
        strings.String(L"\U0001F4C1 报告");
        ByteReader stringReader{ strings.Bytes() };
        Check(stringReader.String().empty(), L"wire.empty_string_round_trip");
        Check(stringReader.String() == L"report notes", L"wire.ascii_string_round_trip");
        Check(stringReader.String() == L"季度 报告", L"wire.cjk_string_round_trip");
        Check(stringReader.String() == L"\U0001F4C1 报告", L"wire.astral_string_round_trip");
        Check(stringReader.Offset() == strings.Bytes().size(), L"wire.strings_consume_payload");

        Check(Throws([&strings]() {
            ByteWriter oversized;
            oversized.Varint(static_cast<std::uint64_t>(MaxWireStringBytes) + 1ull);
            ByteReader reader{ oversized.Bytes() };
            reader.String();
        }), L"wire.string_length_above_cap_is_rejected");

        // A varint whose final byte still carries the continuation bit is truncated.
        // The reader must ask for the byte that is not there rather than return 5,
        // which is what a naive "write a value and read it back" test hides.
        Check(Throws([]() {
            const std::vector<std::uint8_t> truncated{ 0x80u };
            ByteReader reader{ truncated };
            reader.Varint();
        }), L"wire.truncated_varint_throws");

        Check(Throws([]() {
            const std::vector<std::uint8_t> truncated{ 0x80u, 0x80u };
            ByteReader reader{ truncated };
            reader.String();
        }), L"wire.truncated_string_length_throws");

        Check(Throws([]() {
            std::vector<std::uint8_t> bytes(10u, 0xFFu);
            ByteReader reader{ bytes };
            reader.Varint();
        }), L"wire.varint_continuation_overrun_throws");

        // The payload is one varint byte, so a raw request larger than it has to be
        // refused before the pointer is handed out (Bytes(1) is legitimately served).
        Check(Throws([]() {
            ByteWriter writer;
            writer.Varint(3u);
            ByteReader reader{ writer.Bytes() };
            reader.Bytes(2);
        }), L"wire.raw_request_beyond_payload_throws");

        Check(Throws([]() {
            ByteWriter writer;
            writer.Varint(3u);
            ByteReader reader{ writer.Bytes() };
            reader.Float();
        }), L"wire.float_beyond_payload_throws");

        const std::vector<std::uint8_t> single = SyntheticHitList(21u, 1u);
        const std::vector<SearchResult> hits = DecodeHitListPayload(single, 21u, 64u, L"duplicate",
            omni::ipc::wire::ProtocolMinor);
        CheckCount(hits.size(), 1u, L"wire.single_hit_decodes");
        if (!hits.empty()) {
            Check(hits[0].objectId == 1u, L"wire.hit_object_id");
            Check(hits[0].score == 1.5, L"wire.hit_score");
            Check(hits[0].kind == L"file", L"wire.hit_kind");
            Check(hits[0].name == L"report-0.md", L"wire.hit_name");
            Check(hits[0].path == L"C:\\notes\\report-0.md", L"wire.hit_path");
            Check(!hits[0].groupToken.has_value(), L"wire.hit_without_group_token");
            Check(hits[0].duplicateSamples.empty(), L"wire.hit_without_samples");
            Check(!hits[0].indexedSize.has_value(), L"wire.hit_without_size");
            Check(hits[0].scenes.empty(), L"wire.hit_has_no_invented_scenes");
        }

        Check(Throws([single]() {
            DecodeHitListPayload(single, 22u, 64u, L"duplicate",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.wrong_variant_index_throws");

        Check(Throws([single]() {
            DecodeHitListPayload(single, 21u, 0u, L"duplicate",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.zero_max_hits_rejects_one_row");

        const std::vector<std::uint8_t> pair = SyntheticHitList(22u, 2u);
        CheckCount(DecodeHitListPayload(pair, 22u, 2u, L"similar",
            omni::ipc::wire::ProtocolMinor).size(), 2u,
            L"wire.hit_count_at_max_is_accepted");
        Check(Throws([pair]() {
            DecodeHitListPayload(pair, 22u, 1u, L"similar",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.hit_count_above_max_is_rejected");

        std::vector<std::uint8_t> trailing = pair;
        trailing.push_back(0u);
        Check(Throws([trailing]() {
            DecodeHitListPayload(trailing, 22u, 64u, L"similar",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.trailing_bytes_are_rejected");

        std::vector<std::uint8_t> truncated(pair.begin(), pair.end() - 3);
        Check(Throws([truncated]() {
            DecodeHitListPayload(truncated, 22u, 64u, L"similar",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.truncated_hit_is_rejected");

        Check(Throws([]() {
            const std::vector<std::uint8_t> empty;
            DecodeHitListPayload(empty, 21u, 64u, L"duplicate",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.empty_payload_is_rejected");

        Check(Throws([single]() {
            std::vector<std::uint8_t> lying = single;
            lying[2] = 200u;       // hit count varint rewritten to exceed maxHits
            DecodeHitListPayload(lying, 21u, 64u, L"duplicate",
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.lying_row_count_is_rejected_before_allocation");

        auto const sampleProbe = [](std::uint64_t sampleCount, bool includeSamples)
        {
            ByteWriter writer;
            writer.Varint(29u);
            writer.Varint(7u);
            writer.Varint(1u);
            writer.Varint(1u);
            const std::vector<std::uint8_t> score = DoubleBytes(1.5);
            writer.Raw(score.data(), score.size());
            writer.String(L"file");
            writer.String(L"a.txt");
            writer.String(L"C:\\a.txt");
            writer.Varint(0u);
            writer.Varint(0u);
            writer.Varint(sampleCount);
            if (includeSamples) {
                for (std::uint64_t index = 0; index < sampleCount; ++index) {
                    writer.Varint(index + 1u);
                    writer.String(L"s-" + std::to_wstring(index));
                    writer.String(L"C:\\s-" + std::to_wstring(index));
                }
            }
            writer.Varint(0u);
            writer.Varint(0u);
            return writer.Bytes();
        };
        const std::vector<SearchResult> samplesAtMax =
            DecodeHitListPayload(sampleProbe(3u, true), 29u, 64u, L"content group", 29u);
        CheckCount(samplesAtMax[0].duplicateSamples.size(), 3u,
            L"wire.duplicate_sample_count_at_max_is_accepted");
        // The wire order is object_id, name, path.  A decoder that drops the id and reads
        // the leaf into the slot callers use as a location still yields three entries and
        // three lengths, so only the field-by-field read-out catches the misalignment.
        if (samplesAtMax[0].duplicateSamples.size() == 3u) {
            Check(samplesAtMax[0].duplicateSamples[0].objectId == 1u
                && samplesAtMax[0].duplicateSamples[2].objectId == 3u,
                L"wire.duplicate_sample_object_ids");
            Check(samplesAtMax[0].duplicateSamples[2].name == L"s-2",
                L"wire.duplicate_sample_name_is_the_leaf");
            Check(samplesAtMax[0].duplicateSamples[2].path == L"C:\\s-2",
                L"wire.duplicate_sample_path_is_the_location");
        }
        Check(Throws([sampleProbe]() {
            DecodeHitListPayload(sampleProbe(4u, false), 29u, 64u, L"content group", 29u);
        }), L"wire.duplicate_sample_count_above_max_is_rejected");

        auto const sceneProbe = [](std::uint64_t sceneCount)
        {
            ByteWriter writer;
            writer.Byte(1u);
            writer.String(L"body");
            writer.String(L"matched text");
            writer.Varint(0u);
            writer.Byte(0u);
            writer.Varint(sceneCount);
            for (std::uint64_t index = 0; index < sceneCount; ++index) {
                writer.Varint(index + 1u);
                writer.String(L"scene-" + std::to_wstring(index));
                writer.String(L"text");
            }
            writer.Byte(0u);
            writer.Byte(0u);
            return writer.Bytes();
        };
        // Named locals, not temporaries: ByteReader borrows the buffer, so a payload that dies at
        // the end of the statement would leave the reader over freed memory.
        const std::vector<std::uint8_t> tooManyScenes = sceneProbe(17u);
        const std::vector<std::uint8_t> maxScenes = sceneProbe(16u);
        Check(Throws([sceneProbe, &tooManyScenes]() {
            ByteReader reader{ tooManyScenes };
            SearchResult result;
            DecodeEvidence(reader, result, 29u);
        }), L"wire.scene_count_above_max_is_rejected");
        Check(!Throws([sceneProbe, &maxScenes]() {
            ByteReader reader{ maxScenes };
            SearchResult result;
            DecodeEvidence(reader, result, 29u);
        }), L"wire.scene_count_at_max_is_accepted");

        auto const slideProbe = [](std::uint64_t slide)
        {
            ByteWriter writer;
            writer.Byte(1u);
            writer.String(L"body");
            writer.String(L"slide text");
            writer.Varint(0u);
            writer.Byte(0u);
            writer.Varint(0u);
            writer.Byte(0u);
            if (slide != 0u) {
                writer.Byte(1u);
                writer.Varint(slide);
            }
            else {
                writer.Byte(0u);
            }
            return writer.Bytes();
        };
        const std::vector<std::uint8_t> slidePayload = slideProbe(7u);
        ByteReader slideReader{ slidePayload };
        SearchResult slideResult;
        DecodeEvidence(slideReader, slideResult, 29u);
        Check(slideResult.slide.has_value() && *slideResult.slide == 7u,
            L"wire.slide_number_decodes");
        const std::vector<std::uint8_t> invalidSlidePayload =
            [] {
                ByteWriter writer;
                writer.Byte(1u);
                writer.String(L"body");
                writer.String(L"slide text");
                writer.Varint(0u);
                writer.Byte(0u);
                writer.Varint(0u);
                writer.Byte(0u);
                writer.Byte(1u);
                writer.Varint(0u);
                return writer.Bytes();
            }();
        Check(Throws([&invalidSlidePayload]() {
            ByteReader reader{ invalidSlidePayload };
            SearchResult result;
            DecodeEvidence(reader, result, 29u);
        }), L"wire.zero_slide_number_is_rejected");

        // v30 appends Option<String> section after the slide field.  postcard is
        // not self-describing, so the decoder may only ask for it when the frame's
        // own header declared v30; these cases pin both sides of that gate.
        auto const sectionProbe = [](std::optional<std::wstring> const& section,
                                     std::uint64_t minor) {
            ByteWriter writer;
            writer.Byte(1u);
            writer.String(L"section");
            writer.String(L"chapter text");
            writer.Varint(0u);
            writer.Byte(0u);
            writer.Varint(0u);
            writer.Byte(0u);
            writer.Byte(0u);
            if (minor >= 30u) {
                if (section.has_value()) {
                    writer.Byte(1u);
                    writer.String(*section);
                } else {
                    writer.Byte(0u);
                }
            }
            return writer.Bytes();
        };
        // Built from a universal character name so the label survives any
        // compiler/source-code-page combination and still exercises the
        // multi-byte UTF-8 length path.
        const std::wstring chineseLabel =
            std::wstring{ L"chapter-2:" } + std::wstring(2u, L'\u521D');
        const std::vector<std::uint8_t> sectionPayload = sectionProbe(chineseLabel, 30u);
        ByteReader sectionReader{ sectionPayload };
        SearchResult sectionResult;
        DecodeEvidence(sectionReader, sectionResult, 30u);
        Check(sectionResult.section.has_value() && *sectionResult.section == chineseLabel,
            L"wire.section_label_decodes");
        Check(sectionReader.AtEnd(), L"wire.section_label_consumes_whole_row");
        // The same v30 row read as v29 must not consume the trailing bytes: the
        // payload is complete on its own and the decoder stops after `slide`.
        const std::vector<std::uint8_t> legacyRow = sectionProbe(std::nullopt, 29u);
        ByteReader legacyReader{ legacyRow };
        SearchResult legacyResult;
        DecodeEvidence(legacyReader, legacyResult, 29u);
        Check(!legacyResult.section.has_value() && legacyReader.AtEnd(),
            L"wire.v29_row_has_no_section");
        // A v29 payload handed to a v30 decoder is truncated, not silently
        // accepted: that is exactly why the gate exists.
        Check(Throws([&legacyRow]() {
            ByteReader reader{ legacyRow };
            SearchResult result;
            DecodeEvidence(reader, result, 30u);
        }), L"wire.v30_requires_section_tail");
        const std::vector<std::uint8_t> emptySection = sectionProbe(std::wstring{}, 30u);
        Check(Throws([&emptySection]() {
            ByteReader reader{ emptySection };
            SearchResult result;
            DecodeEvidence(reader, result, 30u);
        }), L"wire.empty_section_label_is_rejected");
        const std::vector<std::uint8_t> oversizedSection =
            sectionProbe(std::wstring(257u, L'a'), 30u);
        Check(Throws([&oversizedSection]() {
            ByteReader reader{ oversizedSection };
            SearchResult result;
            DecodeEvidence(reader, result, 30u);
        }), L"wire.oversized_section_label_is_rejected");
        const std::vector<std::uint8_t> maxSection =
            sectionProbe(std::wstring(256u, L'a'), 30u);
        ByteReader maxSectionReader{ maxSection };
        SearchResult maxSectionResult;
        DecodeEvidence(maxSectionReader, maxSectionResult, 30u);
        Check(maxSectionResult.section.has_value() && maxSectionResult.section->size() == 256u,
            L"wire.section_label_at_max_is_accepted");

        // v40 appends SearchHit.similar after indexedMtimeMs and
        // MatchEvidence.highlight_spans after the section field.  Both are
        // trailing postcard fields, so the decoder must gate them on the
        // frame's own minor: a v39 row leaves them at their defaults.
        auto const similarHitProbe = [](std::uint64_t minor, std::uint64_t similar) {
            ByteWriter writer;
            writer.Varint(29u);          // variant
            writer.Varint(7u);           // generation
            writer.Varint(1u);           // one hit
            writer.Varint(1u);           // object id
            const std::vector<std::uint8_t> score = DoubleBytes(1.5);
            writer.Raw(score.data(), score.size());
            writer.String(L"file");
            writer.String(L"a.txt");
            writer.String(L"C:\\a.txt");
            writer.Varint(0u);           // duplicates
            writer.Varint(0u);           // group token: None
            writer.Varint(0u);           // duplicate samples
            writer.Varint(0u);           // indexedSize: None
            writer.Varint(0u);           // indexedMtimeMs: None
            if (minor >= omni::ipc::wire::TextSpanEvidenceMinor) {
                writer.Varint(similar);
            }
            return writer.Bytes();
        };
        const std::vector<std::uint8_t> v40Hit = similarHitProbe(
            omni::ipc::wire::ProtocolMinor, 3u);
        const std::vector<SearchResult> v40Hits = DecodeHitListPayload(v40Hit, 29u, 64u,
            L"similar", omni::ipc::wire::ProtocolMinor);
        Check(v40Hits.size() == 1u && v40Hits[0].similar == 3u,
            L"wire.v40_hit_similar_decodes");
        const std::vector<std::uint8_t> v39Hit = similarHitProbe(39u, 0u);
        const std::vector<SearchResult> v39Hits = DecodeHitListPayload(v39Hit, 29u, 64u,
            L"similar", 39u);
        Check(v39Hits.size() == 1u && v39Hits[0].similar == 0u,
            L"wire.v39_hit_has_zero_similar");

        auto const spanProbe = [](std::uint64_t minor,
                                  std::vector<std::pair<std::uint64_t, std::uint64_t>> const& spans) {
            ByteWriter writer;
            writer.Byte(1u);             // Some(evidence)
            writer.String(L"body");
            writer.String(L"hello world");
            writer.Varint(0u);           // extra matches
            writer.Byte(0u);             // no timestamp
            writer.Varint(0u);           // no scenes
            writer.Byte(0u);             // no page
            writer.Byte(0u);             // no slide
            if (minor >= omni::ipc::wire::SectionEvidenceMinor) {
                writer.Byte(0u);         // no section
            }
            if (minor >= omni::ipc::wire::TextSpanEvidenceMinor) {
                writer.Varint(spans.size());
                for (auto const& span : spans) {
                    writer.Varint(span.first);
                    writer.Varint(span.second);
                }
            }
            return writer.Bytes();
        };
        const std::vector<std::uint8_t> spanRow = spanProbe(
            omni::ipc::wire::ProtocolMinor, { { 0u, 5u }, { 6u, 11u } });
        ByteReader spanReader{ spanRow };
        SearchResult spanResult;
        DecodeEvidence(spanReader, spanResult, omni::ipc::wire::ProtocolMinor);
        Check(spanResult.highlightSpans.size() == 2u
            && spanResult.highlightSpans[0].first == 0u
            && spanResult.highlightSpans[0].second == 5u
            && spanResult.highlightSpans[1].second == 11u,
            L"wire.v40_highlight_spans_decode");
        Check(spanReader.AtEnd(), L"wire.v40_highlight_spans_consume_row");

        const std::vector<std::uint8_t> v39SpanRow = spanProbe(39u, {});
        ByteReader v39SpanReader{ v39SpanRow };
        SearchResult v39SpanResult;
        DecodeEvidence(v39SpanReader, v39SpanResult, 39u);
        Check(v39SpanResult.highlightSpans.empty() && v39SpanReader.AtEnd(),
            L"wire.v39_evidence_has_no_spans");

        std::vector<std::pair<std::uint64_t, std::uint64_t>> tooManySpans;
        for (std::uint64_t index = 0; index < 33u; ++index) {
            tooManySpans.emplace_back(index * 2u, index * 2u + 1u);
        }
        const std::vector<std::uint8_t> overCapSpans = spanProbe(
            omni::ipc::wire::ProtocolMinor, tooManySpans);
        Check(Throws([&overCapSpans]() {
            ByteReader reader{ overCapSpans };
            SearchResult result;
            DecodeEvidence(reader, result, omni::ipc::wire::ProtocolMinor);
        }), L"wire.highlight_span_count_above_max_is_rejected");

        const std::vector<std::uint8_t> reversedSpan = spanProbe(
            omni::ipc::wire::ProtocolMinor, { { 8u, 8u } });
        Check(Throws([&reversedSpan]() {
            ByteReader reader{ reversedSpan };
            SearchResult result;
            DecodeEvidence(reader, result, omni::ipc::wire::ProtocolMinor);
        }), L"wire.empty_highlight_span_is_rejected");

        ByteWriter grouped;
        grouped.Varint(29u);
        grouped.Varint(3u);
        grouped.Varint(1u);
        grouped.Varint(9u);
        const std::vector<std::uint8_t> score = DoubleBytes(2.0);
        grouped.Raw(score.data(), score.size());
        grouped.String(L"file");
        grouped.String(L"a.txt");
        grouped.String(L"C:\\a.txt");
        grouped.Varint(2u);
        grouped.Varint(1u);
        std::vector<std::uint8_t> token(32u, 0u);
        token.front() = 0xABu;
        token.back() = 0xCDu;
        grouped.Raw(token.data(), token.size());
        grouped.Varint(1u);
        grouped.Varint(11u);
        grouped.String(L"sibling.txt");
        grouped.String(L"C:\\sibling.txt");
        grouped.Varint(1u);
        grouped.Varint(4096u);
        grouped.Varint(1u);
        grouped.Varint(1700000000000ull);
        const std::vector<SearchResult> groupedHits =
            DecodeHitListPayload(grouped.Bytes(), 29u, 64u, L"content group", 29u);
        CheckCount(groupedHits.size(), 1u, L"wire.grouped_hit_decodes");
        if (!groupedHits.empty()) {
            Check(groupedHits[0].duplicates == 2u, L"wire.grouped_hit_duplicate_count");
            Check(groupedHits[0].groupToken.has_value()
                && groupedHits[0].groupToken->front() == 0xABu
                && groupedHits[0].groupToken->back() == 0xCDu, L"wire.group_token_survives");
            CheckCount(groupedHits[0].duplicateSamples.size(), 1u, L"wire.sample_list_decodes");
            if (groupedHits[0].duplicateSamples.size() == 1u) {
                const GroupSample& sibling = groupedHits[0].duplicateSamples[0];
                Check(sibling.objectId == 11u, L"wire.sample_object_id_decodes");
                Check(sibling.name == L"sibling.txt", L"wire.sample_name_decodes");
                Check(sibling.path == L"C:\\sibling.txt", L"wire.sample_path_decodes");
            }
            Check(groupedHits[0].indexedSize.value_or(0u) == 4096u, L"wire.indexed_size_decodes");
            Check(groupedHits[0].indexedMtimeMs.value_or(0u) == 1700000000000ull,
                L"wire.indexed_mtime_decodes");
        }

        // Response::ContentGroupList inserts the echoed 32-byte token between the generation and
        // the hit vector.  The defect that left "add files" and batch delete inert was decoding
        // the frame as if the token were absent: the second generation read became the hit count
        // and every later byte shifted.  These cases pin the real layout by choosing a generation
        // that cannot be mistaken for a row count.
        std::array<std::uint8_t, 32> groupToken{};
        groupToken.front() = 0x5Au;
        groupToken.back() = 0xA5u;
        auto const contentGroupProbe = [&groupToken](std::uint64_t generation,
                                                     std::uint64_t hitCount) {
            ByteWriter writer;
            writer.Varint(omni::ipc::wire::ResponseContentGroupList);
            writer.Varint(generation);
            writer.Raw(groupToken.data(), groupToken.size());
            writer.Varint(hitCount);
            for (std::uint64_t index = 0; index < hitCount; ++index) {
                WriteSyntheticHit(writer, index + 1u,
                    L"copy-" + std::to_wstring(index) + L".jpg",
                    L"C:\\pics\\copy-" + std::to_wstring(index) + L".jpg");
            }
            return writer.Bytes();
        };
        // generation 45311 with one hit: reading the token as part of a hit would consume the
        // token bytes and land in garbage, so a correct decode is the regression signal.
        const std::vector<std::uint8_t> oneGroupHit = contentGroupProbe(45311u, 1u);
        const std::vector<SearchResult> groupHits =
            DecodeContentGroupPayload(oneGroupHit, groupToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        CheckCount(groupHits.size(), 1u, L"wire.content_group_one_hit_decodes");
        if (!groupHits.empty()) {
            Check(groupHits[0].objectId == 1u, L"wire.content_group_hit_object_id");
            Check(groupHits[0].name == L"copy-0.jpg", L"wire.content_group_hit_name");
        }

        const std::vector<std::uint8_t> emptyGroup = contentGroupProbe(45311u, 0u);
        CheckCount(DecodeContentGroupPayload(emptyGroup, groupToken, 64u,
            omni::ipc::wire::ProtocolMinor).size(), 0u,
            L"wire.content_group_empty_answer_decodes");

        const std::vector<std::uint8_t> twoGroupHits = contentGroupProbe(45311u, 2u);
        CheckCount(DecodeContentGroupPayload(twoGroupHits, groupToken, 2u,
            omni::ipc::wire::ProtocolMinor).size(), 2u,
            L"wire.content_group_hit_count_at_max_is_accepted");
        Check(Throws([&twoGroupHits, &groupToken]() {
            DecodeContentGroupPayload(twoGroupHits, groupToken, 1u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_hit_count_above_max_is_rejected");

        // A token echoed for a different group is an answer to a question nobody asked.
        std::array<std::uint8_t, 32> otherToken = groupToken;
        otherToken.front() = 0x5Bu;
        const std::vector<std::uint8_t> oneHitFrame = contentGroupProbe(45311u, 1u);
        Check(Throws([&oneHitFrame, &otherToken]() {
            DecodeContentGroupPayload(oneHitFrame, otherToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_token_mismatch_is_rejected");
        std::array<std::uint8_t, 32> shortToken = groupToken;
        shortToken.back() = 0xA4u;
        Check(Throws([&oneHitFrame, &shortToken]() {
            DecodeContentGroupPayload(oneHitFrame, shortToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_token_tail_mismatch_is_rejected");

        // The variant tag belongs to the frame; a hit-list tag is not silently accepted.
        Check(Throws([&oneHitFrame, &groupToken]() {
            std::vector<std::uint8_t> wrongVariant = oneHitFrame;
            wrongVariant[0] = 21u;
            DecodeContentGroupPayload(wrongVariant, groupToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_wrong_variant_is_rejected");

        std::vector<std::uint8_t> trailingGroup = oneHitFrame;
        trailingGroup.push_back(0u);
        Check(Throws([&trailingGroup, &groupToken]() {
            DecodeContentGroupPayload(trailingGroup, groupToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_trailing_bytes_are_rejected");

        std::vector<std::uint8_t> truncatedGroup(oneHitFrame.begin(), oneHitFrame.end() - 3);
        Check(Throws([&truncatedGroup, &groupToken]() {
            DecodeContentGroupPayload(truncatedGroup, groupToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_truncated_hit_is_rejected");

        // Truncated inside the token: the reader must fail rather than read past the payload.
        std::vector<std::uint8_t> truncatedToken;
        {
            ByteWriter writer;
            writer.Varint(omni::ipc::wire::ResponseContentGroupList);
            writer.Varint(45311u);
            writer.Raw(groupToken.data(), groupToken.size() - 1u);
            truncatedToken = writer.Bytes();
        }
        Check(Throws([&truncatedToken, &groupToken]() {
            DecodeContentGroupPayload(truncatedToken, groupToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_truncated_token_is_rejected");

        Check(Throws([&groupToken]() {
            const std::vector<std::uint8_t> empty;
            DecodeContentGroupPayload(empty, groupToken, 64u,
                omni::ipc::wire::ProtocolMinor);
        }), L"wire.content_group_empty_payload_is_rejected");
    }

    // ---------------------------------------------------------------- query policy

    void RunQueryPolicy()
    {
        Check(IsBlankQuery(L""), L"query.empty_is_blank");
        Check(IsBlankQuery(L" "), L"query.single_space_is_blank");
        Check(IsBlankQuery(L"   "), L"query.spaces_only_is_blank");
        Check(IsBlankQuery(L" \t\r\n\v\f "), L"query.control_whitespace_is_blank");
        Check(IsBlankQuery(L"\u00A0"), L"query.nbsp_is_blank");
        Check(IsBlankQuery(L"\u3000"), L"query.ideographic_space_is_blank");
        Check(IsBlankQuery(L"\u2000\u205F\u2028"), L"query.separator_run_is_blank");
        Check(!IsBlankQuery(L"a"), L"query.one_ascii_char_is_not_blank");
        Check(!IsBlankQuery(L" a "), L"query.padded_char_is_not_blank");
        Check(!IsBlankQuery(L"报告"), L"query.cjk_is_not_blank");
        Check(!IsBlankQuery(L"\U0001F4C1"), L"query.astral_char_is_not_blank");
        Check(!IsBlankQuery(L"\u200B"), L"query.zero_width_space_is_not_whitespace");
        // The documented default query shape is space-separated terms, so neither
        // gate may mistake a multi-term query for the zero-query state, and the byte
        // budget has to count every separator because the tokenizer splits on them
        // rather than receiving a pre-collapsed string.
        Check(!IsBlankQuery(L"report notes"), L"query.two_ascii_terms_are_not_blank");
        Check(!IsBlankQuery(L"报告 项目"), L"query.two_cjk_terms_are_not_blank");
        Check(!IsBlankQuery(L"report   notes"), L"query.repeated_separator_is_not_blank");

        CheckCount(Utf8Length(L"").value_or(999u), 0u, L"query.empty_is_zero_bytes");
        CheckCount(Utf8Length(L"report notes").value_or(0u), 12u, L"query.ascii_byte_length");
        CheckCount(Utf8Length(L"\u007F").value_or(0u), 1u, L"query.one_byte_boundary");
        CheckCount(Utf8Length(L"\u0080").value_or(0u), 2u, L"query.two_byte_floor");
        CheckCount(Utf8Length(L"\u07FF").value_or(0u), 2u, L"query.two_byte_ceiling");
        CheckCount(Utf8Length(L"\u0800").value_or(0u), 3u, L"query.three_byte_floor");
        CheckCount(Utf8Length(L"\uFFFF").value_or(0u), 3u, L"query.three_byte_ceiling");
        CheckCount(Utf8Length(L"季度 报告").value_or(0u), 13u, L"query.cjk_space_byte_length");
        CheckCount(Utf8Length(L"\U0001F4C1").value_or(0u), 4u, L"query.astral_is_four_bytes");
        CheckCount(Utf8Length(L"季度 报告 项目").value_or(0u), 20u,
            L"query.multi_term_length_counts_separators");
        CheckCount(Utf8Length(L"report   notes").value_or(0u), 14u,
            L"query.repeated_separators_are_not_collapsed");

        const std::wstring loneHigh{ static_cast<wchar_t>(0xD83D) };
        Check(!Utf8Length(loneHigh).has_value(), L"query.lone_high_surrogate_is_unencodable");
        const std::wstring loneLow{ static_cast<wchar_t>(0xDE00) };
        Check(!Utf8Length(loneLow).has_value(), L"query.lone_low_surrogate_is_unencodable");
        const std::wstring brokenPair{ static_cast<wchar_t>(0xD83D), L'A' };
        Check(!Utf8Length(brokenPair).has_value(), L"query.surrogate_pair_must_be_valid");

        // The defect this gate exists for: 1366 CJK characters are 4098 UTF-8 bytes,
        // so counting UTF-16 units let an over-long query through to the daemon.
        const std::wstring cjk(1366u, L'\u62A5');
        Check(cjk.size() <= 4096u, L"query.utf16_units_understate_the_query");
        CheckCount(Utf8Length(cjk).value_or(0u), 4098u, L"query.cjk_byte_length_is_measured");
        Check(Utf8Length(cjk).value_or(0u) > 4096u, L"query.over_long_cjk_is_over_budget");
        CheckCount(Utf8Length(std::wstring(4096u, L'a')).value_or(0u), 4096u,
            L"query.budget_boundary");
        CheckCount(Utf8Length(std::wstring(4097u, L'a')).value_or(0u), 4097u,
            L"query.just_over_budget");
    }

    void RunSavedSearch()
    {
        // The saved-search plane (doc 56): the persisted list off the wire, the filter
        // snapshot that travels with a definition, the generated title, the view token.
        auto eq = [](wchar_t const* actual, wchar_t const* expected, wchar_t const* name)
        {
            CheckEq(std::wstring{ actual }, expected, name);
        };
        // Response::SmartCollectionList, byte for byte: variant, count, then one row per
        // definition.  Building the frame by hand is the point -- the probe has no daemon.
        auto const listPayload = [](std::uint64_t const variant, std::uint64_t const declared,
            std::size_t const rows, std::int64_t const firstId, std::wstring const& view)
        {
            ByteWriter writer;
            writer.Varint(variant);
            writer.Varint(declared);
            for (std::size_t index = 0; index < rows; ++index) {
                writer.SignedVarint(index == 0u ? firstId : static_cast<std::int64_t>(index + 1u));
                writer.String(L"saved" + std::to_wstring(index));
                writer.String(L"quarterly report " + std::to_wstring(index));
                // postcard Option<String>: presence byte, then the value.  Row zero carries
                // Some, every later row None, so both arms are read on a happy-path decode.
                writer.Varint(index == 0u ? 1u : 0u);
                if (index == 0u) {
                    writer.String(L"{\"root\":7}");
                }
                writer.Varint(index == 0u ? 1u : 0u);
                if (index == 0u) {
                    writer.String(view);
                }
                writer.Varint(0u);   // type_filter: the GUI has no saved type expression
                writer.Varint(0u);   // builder
                writer.Varint(0u);   // builder_expr
                writer.SignedVarint(1700000000000ll);
                writer.SignedVarint(1700000001000ll);
            }
            return writer.Bytes();
        };
        auto const refused = [](std::vector<std::uint8_t> const& payload)
        {
            try {
                omni::ipc::wire::DecodeSavedSearches(payload);
            }
            catch (std::exception const&) {
                return true;
            }
            return false;
        };
        auto const refusedText = [](std::wstring const& text)
        {
            omni::ipc::SearchFilters kept;
            kept.kinds.push_back(L"document");
            kept.rootId = 9ull;
            kept.modifiedAfterMs = 11ull;
            kept.modifiedBeforeMs = 12ull;
            omni::ipc::SearchFilters candidate = kept;
            if (DecodeSavedFilters(text, candidate)) {
                return false;
            }
            // A refused snapshot must leave the running scope exactly as it was: a decoder
            // that half-applied a corrupt definition would answer a different question.
            return candidate.kinds == kept.kinds && candidate.rootId == kept.rootId
                && candidate.modifiedAfterMs == kept.modifiedAfterMs
                && candidate.modifiedBeforeMs == kept.modifiedBeforeMs;
        };

        // --- the persisted list ---------------------------------------------------------
        const std::vector<std::uint8_t> single = listPayload(14ull, 1ull, 1u, 7ll, L"gallery");
        const std::vector<omni::ipc::SavedSearch> saved =
            omni::ipc::wire::DecodeSavedSearches(single);
        CheckCount(saved.size(), 1u, L"saved.list_decodes_one_row");
        Check(!saved.empty() && saved[0].id == 7ll, L"saved.row_keeps_the_delete_key");
        Check(!saved.empty() && saved[0].title == L"saved0", L"saved.row_title");
        Check(!saved.empty() && saved[0].query == L"quarterly report 0", L"saved.row_query");
        Check(!saved.empty() && saved[0].filter == L"{\"root\":7}", L"saved.some_option_decodes");
        Check(!saved.empty() && saved[0].view == L"gallery", L"saved.some_view_decodes");

        const std::vector<omni::ipc::SavedSearch> pair =
            omni::ipc::wire::DecodeSavedSearches(listPayload(14ull, 2ull, 2u, 1ll, L"list"));
        CheckCount(pair.size(), 2u, L"saved.list_decodes_every_row");
        Check(pair.size() == 2u && pair[1].filter.empty() && pair[1].view.empty(),
            L"saved.none_option_decodes_empty");
        Check(pair.size() == 2u && pair[1].id == 2ll, L"saved.rows_keep_their_own_identity");

        CheckCount(omni::ipc::wire::DecodeSavedSearches(
            listPayload(14ull, 0ull, 0u, 1ll, L"list")).size(), 0u, L"saved.empty_list_is_legal");
        CheckCount(omni::ipc::wire::DecodeSavedSearches(
            listPayload(14ull, 63ull, 63u, 1ll, L"list")).size(), 63u, L"saved.count_below_cap");
        CheckCount(omni::ipc::wire::DecodeSavedSearches(
            listPayload(14ull, 64ull, 64u, 1ll, L"list")).size(), 64u, L"saved.count_at_cap");
        Check(refused(listPayload(14ull, 65ull, 0u, 1ll, L"list")),
            L"saved.count_above_cap_refused_before_allocating");
        Check(refused(listPayload(14ull, 65ull, 65u, 1ll, L"list")),
            L"saved.count_above_cap_refused_with_rows");
        Check(refused(listPayload(13ull, 1ull, 1u, 1ll, L"list")), L"saved.wrong_variant_refused");
        Check(refused(listPayload(14ull, 64ull, 63u, 1ll, L"list")), L"saved.missing_rows_refused");
        Check(refused(listPayload(14ull, 1ull, 1u, 1ll, std::wstring(40u, L'v'))),
            L"saved.over_long_view_refused");
        CheckCount(omni::ipc::wire::DecodeSavedSearches(
            listPayload(14ull, 1ull, 1u, 1ll, std::wstring(32u, L'v'))).size(), 1u,
            L"saved.view_at_bound_decodes");
        const std::vector<omni::ipc::SavedSearch> wideId = omni::ipc::wire::DecodeSavedSearches(
            listPayload(14ull, 1ull, 1u, 4294967296ll, L"list"));
        Check(wideId.size() == 1u && wideId[0].id == 4294967296ll,
            L"saved.id_keeps_its_width");

        std::vector<std::uint8_t> trailing = single;
        trailing.push_back(0);
        Check(refused(trailing), L"saved.trailing_byte_refused");
        std::vector<std::uint8_t> clipped = single;
        clipped.pop_back();
        Check(refused(clipped), L"saved.truncated_frame_refused");
        Check(refused(std::vector<std::uint8_t>{}), L"saved.empty_payload_refused");

        // --- the filter snapshot --------------------------------------------------------
        omni::ipc::SearchFilters const nothing;
        Check(EncodeSavedFilters(nothing).empty(), L"saved.nothing_to_persist_is_empty");

        omni::ipc::SearchFilters kinded;
        kinded.kinds.push_back(L"document");
        CheckEq(EncodeSavedFilters(kinded), L"{\"kind\":[\"document\"]}", L"saved.snapshot_one_kind");

        omni::ipc::SearchFilters scoped;
        scoped.kinds.push_back(L"document");
        scoped.kinds.push_back(L"image");
        scoped.rootId = 7ull;
        scoped.modifiedAfterMs = 5ull;
        scoped.modifiedBeforeMs = 9ull;
        CheckEq(EncodeSavedFilters(scoped),
            L"{\"kind\":[\"document\",\"image\"],\"root\":7,\"after\":5,\"before\":9}",
            L"saved.snapshot_writes_every_field");
        omni::ipc::SearchFilters scopedBack;
        Check(DecodeSavedFilters(EncodeSavedFilters(scoped), scopedBack),
            L"saved.snapshot_round_trips");
        Check(scopedBack.kinds.size() == 2u && scopedBack.kinds[1] == L"image"
            && scopedBack.rootId.value_or(0ull) == 7ull && scopedBack.modifiedAfterMs == 5ull
            && scopedBack.modifiedBeforeMs.value_or(1ull) == 9ull,
            L"saved.snapshot_round_trip_restores_every_field");

        omni::ipc::SearchFilters zeroRoot;
        zeroRoot.rootId = 0ull;
        Check(EncodeSavedFilters(zeroRoot).empty(), L"saved.root_zero_is_not_persisted");
        omni::ipc::SearchFilters zeroBefore;
        zeroBefore.modifiedBeforeMs = 0ull;
        CheckEq(EncodeSavedFilters(zeroBefore), L"{\"before\":0}", L"saved.before_zero_is_a_value");
        omni::ipc::SearchFilters zeroBack;
        Check(DecodeSavedFilters(L"{\"before\":0}", zeroBack)
            && zeroBack.modifiedBeforeMs.has_value() && zeroBack.modifiedBeforeMs.value() == 0ull,
            L"saved.before_zero_round_trips");
        omni::ipc::SearchFilters afterBack;
        Check(DecodeSavedFilters(L"{\"after\":5}", afterBack)
            && afterBack.modifiedAfterMs == 5ull && !afterBack.modifiedBeforeMs.has_value(),
            L"saved.after_is_not_a_before");
        omni::ipc::SearchFilters dupKindBack;
        Check(DecodeSavedFilters(L"{\"kind\":[\"a\",\"a\"]}", dupKindBack)
            && dupKindBack.kinds.size() == 2u,
            L"saved.repeated_kind_values_are_data_not_keys");

        omni::ipc::SearchFilters junkKinded;
        junkKinded.kinds.push_back(L"not a token");
        junkKinded.kinds.push_back(std::wstring(33u, L'k'));
        junkKinded.kinds.push_back(std::wstring(1u, L'\u62A5'));
        junkKinded.kinds.push_back(L"");
        Check(EncodeSavedFilters(junkKinded).empty(), L"saved.unsafe_kind_tokens_are_not_persisted");

        omni::ipc::SearchFilters eightKinds;
        for (std::uint32_t index = 0u; index < static_cast<std::uint32_t>(MaxSavedFilterKinds);
            ++index) {
            eightKinds.kinds.push_back(L"k" + std::to_wstring(index));
        }
        omni::ipc::SearchFilters eightBack;
        const std::wstring eightText = EncodeSavedFilters(eightKinds);
        Check(!eightText.empty() && DecodeSavedFilters(eightText, eightBack)
            && eightBack.kinds.size() == MaxSavedFilterKinds,
            L"saved.kind_count_at_cap_round_trips");
        omni::ipc::SearchFilters nineKinds = eightKinds;
        nineKinds.kinds.push_back(L"k8");
        Check(EncodeSavedFilters(nineKinds).empty(), L"saved.kind_count_above_cap_is_not_written");

        omni::ipc::SearchFilters wideKinds;
        for (std::uint32_t index = 0u; index < static_cast<std::uint32_t>(MaxSavedFilterKinds);
            ++index) {
            wideKinds.kinds.push_back(std::wstring(32u, L'k'));
        }
        Check(EncodeSavedFilters(wideKinds).empty(), L"saved.over_long_snapshot_is_refused");

        std::vector<std::wstring> broken;
        broken.push_back(L"");
        broken.push_back(L"{");
        broken.push_back(L"{}");
        broken.push_back(L"{\"kind\":[]}");
        broken.push_back(L"{\"root\":0}");
        broken.push_back(L"{\"after\":0}");
        broken.push_back(L"{\"bogus\":1}");
        broken.push_back(L"{\"root\":1,\"root\":2}");
        broken.push_back(L"{\"after\":5,\"after\":6}");
        broken.push_back(L"{\"before\":5,\"before\":6}");
        broken.push_back(L"{\"kind\":[\"a\"],\"kind\":[\"b\"]}");
        broken.push_back(L"{\"kind\":[\"\u62A5\"]}");
        broken.push_back(L"{\"kind\":[\"\"]}");
        broken.push_back(L"{\"kind\":[\"k\"3]}");
        broken.push_back(L"{\"kind\":[\"k\"]");
        broken.push_back(L"{\"kind\":[\"" + std::wstring(33u, L'k') + L"\"]}");
        broken.push_back(L"{\"root\":}");
        broken.push_back(L"{\"root\"}");
        broken.push_back(L"{root:1}");
        broken.push_back(L"{\"root\":1]}");
        broken.push_back(L"{\"root\":1}}");
        broken.push_back(L"{\"root\":1,");
        broken.push_back(L"{\"root\":18446744073709551616}");
        std::wstring nineInline{ L"{\"kind\":[" };
        for (std::uint32_t index = 0u; index <= static_cast<std::uint32_t>(MaxSavedFilterKinds);
            ++index) {
            if (index != 0u) {
                nineInline += L",";
            }
            nineInline += L"\"k" + std::to_wstring(index) + L"\"";
        }
        nineInline += L"]}";
        broken.push_back(nineInline);
        broken.push_back(L"{" + std::wstring(300u, L'a'));
        bool allBrokenRefused = true;
        for (std::wstring const& text : broken) {
            if (!refusedText(text)) {
                allBrokenRefused = false;
                break;
            }
        }
        Check(allBrokenRefused, L"saved.malformed_snapshots_refused_without_side_effects",
            L"variants=" + std::to_wstring(broken.size()));

        omni::ipc::SearchFilters replacing;
        replacing.kinds.push_back(L"document");
        replacing.rootId = 9ull;
        replacing.modifiedAfterMs = 11ull;
        replacing.modifiedBeforeMs = 12ull;
        Check(DecodeSavedFilters(L"{\"kind\":[\"image\"]}", replacing),
            L"saved.narrow_snapshot_decodes");
        Check(replacing.kinds.size() == 1u && replacing.kinds[0] == L"image"
            && !replacing.rootId.has_value() && replacing.modifiedAfterMs == 0ull
            && !replacing.modifiedBeforeMs.has_value(),
            L"saved.snapshot_replaces_the_scope_instead_of_merging");

        // Whatever the writer accepts, the reader must hand back unchanged (repo rules 7).
        bool propertyHolds = true;
        std::uint32_t state = 12345u;
        for (std::uint32_t iteration = 0u; iteration < 300u && propertyHolds; ++iteration) {
            // Wrapping multiply is the generator, not a quantity (repo rules 4/Integer).
            state = state * 1664525u + 1013904223u;
            omni::ipc::SearchFilters source;
            const std::uint32_t kindCount = state % 10u;
            for (std::uint32_t index = 0u; index < kindCount; ++index) {
                source.kinds.push_back(L"k" + std::to_wstring((state >> (index % 8u)) % 64u) + L"x");
            }
            if ((state & 0x80000000u) != 0u) {
                source.rootId = 1ull + (state % 4096ull);
            }
            if ((state & 0x40000000u) != 0u) {
                source.modifiedAfterMs = 1ull + (state % 1000000ull);
            }
            if ((state & 0x20000000u) != 0u) {
                source.modifiedBeforeMs = state % 1000000ull;
            }
            const std::wstring text = EncodeSavedFilters(source);
            if (text.empty()) {
                const bool nothingToPersist = kindCount == 0u && !source.rootId.has_value()
                    && source.modifiedAfterMs == 0ull && !source.modifiedBeforeMs.has_value();
                if (!nothingToPersist
                    && kindCount <= static_cast<std::uint32_t>(MaxSavedFilterKinds)) {
                    propertyHolds = false;
                }
                continue;
            }
            omni::ipc::SearchFilters restored;
            propertyHolds = DecodeSavedFilters(text, restored)
                && restored.kinds == source.kinds && restored.rootId == source.rootId
                && restored.modifiedAfterMs == source.modifiedAfterMs
                && restored.modifiedBeforeMs == source.modifiedBeforeMs;
        }
        Check(propertyHolds, L"saved.snapshot_round_trips_on_random_scopes");

        // --- the generated title --------------------------------------------------------
        CheckEq(SavedSearchTitle(L"quarterly report"), L"quarterly report",
            L"saved.title_short_definition_is_verbatim");
        Check(SavedSearchTitle(L"").empty(), L"saved.title_empty_query_has_no_title");
        Check(SavedSearchTitle(L"", L"{\"root\":7}").empty(),
            L"saved.title_empty_query_stays_nameless_with_a_scope");
        const std::wstring atBound(MaxFacetLabelChars, L'n');
        CheckEq(SavedSearchTitle(atBound), atBound.c_str(), L"saved.title_at_label_bound_is_verbatim");
        const std::wstring over = SavedSearchTitle(std::wstring(MaxFacetLabelChars + 1u, L'n'));
        CheckCount(over.size(), MaxFacetLabelChars + 7u, L"saved.title_over_long_gets_a_checksum");
        // ClampText spends one unit of the budget on its ellipsis, so the verbatim head is
        // one character shorter than the cap.
        Check(over.rfind(atBound.substr(0, MaxFacetLabelChars - 1u), 0) == 0u,
            L"saved.title_over_long_keeps_the_prefix");
        Check(over.find(L"\u2026") == MaxFacetLabelChars - 1u,
            L"saved.title_over_long_marks_the_cut");
        CheckEq(SavedSearchTitle(std::wstring(MaxFacetLabelChars + 1u, L'n')), over.c_str(),
            L"saved.title_is_deterministic");
        const std::wstring twinA(70u, L'a');
        std::wstring twinB(69u, L'a');
        twinB += L'b';
        Check(SavedSearchTitle(twinA) != SavedSearchTitle(twinB),
            L"saved.title_separates_definitions_with_a_common_prefix");
        Check(SavedSearchTitle(L"abc", L"{\"root\":7}") != SavedSearchTitle(L"abc", L"{\"root\":8}"),
            L"saved.title_is_scope_sensitive");
        Check(SavedSearchTitle(L"abc", L"{\"root\":7}") != L"abc",
            L"saved.title_scoped_definition_is_marked");
        Check(SavedSearchTitle(L"abc", L"{\"root\":7}") == SavedSearchTitle(L"abc", L"{\"root\":7}"),
            L"saved.title_same_definition_same_name");
        const std::wstring cjkTitle = SavedSearchTitle(std::wstring(70u, L'\u62A5'));
        CheckCount(cjkTitle.size(), MaxFacetLabelChars + 7u, L"saved.title_cjk_length_in_units");
        // 64 CJK characters are 192 UTF-8 bytes; the checksum marker adds 8.  The daemon
        // refuses a title over MAX_LABEL_LEN (256 bytes), so the bound is measured in bytes.
        CheckCount(Utf8Length(cjkTitle).value_or(0u), 200u, L"saved.title_cjk_fits_the_label_bound");
        std::wstring astral = L"a";
        for (std::uint32_t index = 0u; index < 40u; ++index) {
            astral += static_cast<wchar_t>(0xD83D);
            astral += static_cast<wchar_t>(0xDE00);
        }
        const std::wstring pairTitle = SavedSearchTitle(astral);
        Check(Utf8Length(pairTitle).has_value(), L"saved.title_never_splits_a_surrogate_pair");
        CheckCount(pairTitle.size(), MaxFacetLabelChars + 7u,
            L"saved.title_astral_definition_stays_encodable");

        // --- the view token a definition carries ----------------------------------------
        eq(ViewModeToken(ViewMode::List), L"list", L"saved.view_token_list");
        eq(ViewModeToken(ViewMode::Details), L"details", L"saved.view_token_details");
        eq(ViewModeToken(ViewMode::Gallery), L"gallery", L"saved.view_token_gallery");
        eq(ViewModeToken(ViewMode::Timeline), L"timeline", L"saved.view_token_timeline");
        Check(ViewModeFromToken(L"list") == ViewMode::List
            && ViewModeFromToken(L"details") == ViewMode::Details
            && ViewModeFromToken(L"gallery") == ViewMode::Gallery
            && ViewModeFromToken(L"timeline") == ViewMode::Timeline,
            L"saved.view_token_round_trips");
        Check(ViewModeFromToken(L"") == ViewMode::List, L"saved.view_token_empty_degrades");
        Check(ViewModeFromToken(L"bogus") == ViewMode::List, L"saved.view_token_unknown_degrades");
        Check(ViewModeFromToken(L"LIST") == ViewMode::List, L"saved.view_token_is_case_sensitive");
        CheckCount(ViewModeIndex(ViewMode::List), 0u, L"saved.view_index_list");
        CheckCount(ViewModeIndex(ViewMode::Details), 1u, L"saved.view_index_details");
        CheckCount(ViewModeIndex(ViewMode::Gallery), 2u, L"saved.view_index_gallery");
        CheckCount(ViewModeIndex(ViewMode::Timeline), 3u, L"saved.view_index_timeline");
        bool indexRoundTrip = true;
        bool tokensFit = true;
        ViewMode const modes[] = { ViewMode::List, ViewMode::Details, ViewMode::Gallery,
            ViewMode::Timeline };
        for (std::uint32_t index = 0u; index < 4u; ++index) {
            if (ViewModeFromIndex(ViewModeIndex(modes[index])) != ViewModeFromIndex(index)) {
                indexRoundTrip = false;
            }
            // The token is written into a field the daemon caps at 32 bytes.
            const std::size_t bytes = Utf8Length(ViewModeToken(modes[index])).value_or(0u);
            if (bytes == 0u || bytes > 32u) {
                tokensFit = false;
            }
        }
        Check(indexRoundTrip, L"saved.view_index_round_trips");
        Check(tokensFit, L"saved.view_tokens_fit_the_wire_bound");
        // --- giving a definition back ---------------------------------------------------
        //
        // DeleteSmartCollection is the one destructive write the REFINE column can make,
        // so its frame is pinned byte for byte against the Rust contract: postcard variant
        // 23 first, then the row id as a zigzag varint, and nothing else
        // (crates/ps-ipc/src/messages.rs:124,1883; server.rs:311 refuses a frame whose
        // message type disagrees with that variant).  None of this reaches a pipe, which is
        // what lets it run with no daemon and no window (repo rules 6.6, 11).
        auto const encode = [](std::int64_t id)
        {
            return omni::ipc::wire::EncodeDeleteSmartCollection(id);
        };
        auto const bytesOf = [](std::initializer_list<std::uint8_t> values)
        {
            return std::vector<std::uint8_t>{ values };
        };
        Check(encode(1) == bytesOf({ 23u, 0x02u }), L"saved.delete_id_one_is_variant_then_zigzag_two");
        Check(encode(2) == bytesOf({ 23u, 0x04u }), L"saved.delete_id_two_doubles_on_the_wire");
        Check(encode(63) == bytesOf({ 23u, 0x7Eu }), L"saved.delete_id_63_is_the_last_one_byte_zigzag");
        Check(encode(64) == bytesOf({ 23u, 0x80u, 0x01u }),
            L"saved.delete_id_64_crosses_the_varint_boundary");
        Check(encode(-1) == bytesOf({ 23u, 0x01u }), L"saved.delete_negative_id_uses_the_odd_zigzag");
        Check(encode(0) == bytesOf({ 23u, 0x00u }),
            L"saved.delete_encoder_frames_rather_than_policing_the_id");
        CheckCount(encode(1).size(), 2u, L"saved.delete_small_id_frame_has_no_padding");

        // The whole id domain rather than a sample: a variant byte that drifted would be
        // refused by the daemon instead of deleting the wrong row, so "first byte is 23 and
        // the reader lands exactly on the end" has to hold for 1 and for i64::MAX alike.
        bool variantFirst = true;
        bool roundTrip = true;
        std::size_t framed = 0;
        for (std::int64_t id : { 1LL, 2LL, 63LL, 64LL, 4096LL, 1LL << 31, 1LL << 32,
                std::numeric_limits<std::int64_t>::min(),
                std::numeric_limits<std::int64_t>::max() }) {
            std::vector<std::uint8_t> frame = encode(id);
            ++framed;
            if (frame.empty() || frame.front() != 23u) {
                variantFirst = false;
                continue;
            }
            ByteReader frameReader{ frame };
            if (frameReader.Varint() != 23u || frameReader.SignedVarint() != id
                || frameReader.Offset() != frame.size()) {
                roundTrip = false;
            }
        }
        CheckCount(framed, 9u, L"saved.delete_every_probe_id_was_framed");
        Check(variantFirst, L"saved.delete_variant_leads_the_frame_over_the_id_domain");
        Check(roundTrip, L"saved.delete_frame_round_trips_over_the_id_domain");

        // Corruption has to be refused, never read as a smaller id.
        std::vector<std::uint8_t> const idlessFrame{ 23u };
        Check(Throws([&idlessFrame]() {
            ByteReader reader{ idlessFrame };
            reader.Varint();
            reader.SignedVarint();
        }), L"saved.delete_frame_without_the_id_throws");
        std::vector<std::uint8_t> const emptyFrame;
        Check(Throws([&emptyFrame]() {
            ByteReader reader{ emptyFrame };
            reader.Varint();
        }), L"saved.delete_empty_frame_throws");
        std::vector<std::uint8_t> const runaway(10u, 0x80u);
        Check(Throws([&runaway]() {
            ByteReader reader{ runaway };
            reader.Varint();
        }), L"saved.delete_runaway_varint_throws");

        // The encoder is why the round trip above may insist on an exact offset: append one
        // junk byte and the reader stops short of the end, which is how a decoder calls a
        // peer malformed instead of guessing.
        std::vector<std::uint8_t> padded{ encode(2) };
        padded.push_back(0x2Au);
        ByteReader paddedReader{ padded };
        paddedReader.Varint();
        paddedReader.SignedVarint();
        Check(paddedReader.Offset() + 1u == padded.size(),
            L"saved.delete_trailing_byte_survives_as_an_unconsumed_tail");

        // Which row a title names.  The column keys on the title, the daemon keys on the id,
        // and this helper is the only bridge between the two -- so the invariant that matters
        // is the boring one: every "no" also leaves id at zero, because a caller that forgot
        // to read the answer would otherwise delete a row it never saw.
        auto const savedRow = [](std::int64_t rowId, std::wstring const& title)
        {
            omni::ipc::SavedSearch entry;
            entry.id = rowId;
            entry.title = title;
            entry.query = L"report notes";
            return entry;
        };
        auto const resolve = [](std::vector<omni::ipc::SavedSearch> const& savedList,
            std::wstring const& title, std::int64_t seed, std::int64_t& out)
        {
            out = seed;
            return SavedSearchDeleteTarget(savedList, title, out);
        };
        std::vector<omni::ipc::SavedSearch> const twoRows{
            savedRow(7, L"quarterly report"), savedRow(9, L"notes report") };
        std::vector<omni::ipc::SavedSearch> const noRows;
        std::int64_t id = 0;
        Check(!resolve(noRows, L"quarterly report", 99, id) && id == 0,
            L"saved.delete_target_empty_list_is_absent_and_zeroed");
        Check(!resolve(twoRows, L"", 99, id) && id == 0,
            L"saved.delete_target_empty_title_is_absent_and_zeroed");
        Check(!resolve(twoRows, L"gone report", 99, id) && id == 0,
            L"saved.delete_target_unknown_title_is_absent_and_zeroed");
        Check(resolve(twoRows, L"quarterly report", 0, id) && id == 7,
            L"saved.delete_target_resolves_the_named_row");
        Check(resolve(twoRows, L"notes report", 0, id) && id == 9,
            L"saved.delete_target_resolves_the_second_row");
        std::vector<omni::ipc::SavedSearch> const zeroIdRows{ savedRow(0, L"stale row") };
        Check(!resolve(zeroIdRows, L"stale row", 99, id) && id == 0,
            L"saved.delete_target_row_without_an_id_is_absent");
        std::vector<omni::ipc::SavedSearch> const negativeIdRows{ savedRow(-4, L"negative row") };
        Check(!resolve(negativeIdRows, L"negative row", 99, id) && id == 0,
            L"saved.delete_target_row_with_a_negative_id_is_absent");
        std::vector<omni::ipc::SavedSearch> const duplicateRows{
            savedRow(5, L"same name"), savedRow(9, L"same name") };
        Check(resolve(duplicateRows, L"same name", 0, id) && id == 5,
            L"saved.delete_target_duplicate_title_takes_the_first_row");
        std::vector<omni::ipc::SavedSearch> fullList;
        for (std::size_t index = 0; index < 64u; ++index) {
            fullList.push_back(savedRow(static_cast<std::int64_t>(index) + 1,
                L"saved " + std::to_wstring(index)));
        }
        Check(resolve(fullList, L"saved 63", 0, id) && id == 64,
            L"saved.delete_target_finds_the_last_row_of_a_full_list");
        Check(!resolve(fullList, L"saved 64", 99, id) && id == 0,
            L"saved.delete_target_one_past_the_full_list_is_absent");
        std::vector<omni::ipc::SavedSearch> const extremeRows{
            savedRow(std::numeric_limits<std::int64_t>::max(), L"largest id") };
        Check(resolve(extremeRows, L"largest id", 0, id)
            && id == std::numeric_limits<std::int64_t>::max(),
            L"saved.delete_target_carries_the_largest_legal_id");
        // A space-separated definition is matched verbatim.  The column shows the title as
        // the daemon stored it, so neither a padded copy of it nor one of its terms alone
        // may address a delete -- that is the difference between removing the two-word
        // search the person made and removing something they never asked about.
        std::vector<omni::ipc::SavedSearch> const cjkRows{ savedRow(11, L"\u5B63\u5EA6 \u62A5\u544A") };
        Check(resolve(cjkRows, L"\u5B63\u5EA6 \u62A5\u544A", 0, id) && id == 11,
            L"saved.delete_target_space_separated_title_is_matched_verbatim");
        Check(!resolve(cjkRows, L" \u5B63\u5EA6 \u62A5\u544A ", 99, id) && id == 0,
            L"saved.delete_target_title_match_does_not_trim");
        Check(!resolve(cjkRows, L"\u5B63\u5EA6", 99, id) && id == 0,
            L"saved.delete_target_one_term_is_not_the_two_term_definition");

        // The client refuses what the daemon would refuse, before anything is written.  A
        // positive id is deliberately never sent from here: without a daemon it would fail
        // for the wrong reason, and with one it would delete a definition the person owns.
        omni::ipc::SearchClient client;
        std::wstring failure;
        Check(!client.DeleteSmartCollection(0, failure)
            && failure == L"saved search id is invalid",
            L"saved.delete_client_refuses_zero_before_touching_the_pipe");
        failure.clear();
        Check(!client.DeleteSmartCollection(-1, failure)
            && failure == L"saved search id is invalid",
            L"saved.delete_client_refuses_a_negative_id_before_touching_the_pipe");
    }

    void RunPersonalPlane()
    {
        // The Inspector write surface: favourite (doc 25.1) and note (doc 25.3).  Nothing here
        // sends a writable payload down a pipe -- a live daemon owns real user data, so every
        // client case below is a refusal that happens before the pipe is opened, and the wire
        // itself is checked by framing a request here and reading it back here.
        auto const frame = [](std::vector<std::uint8_t> const& bytes, std::size_t index)
        {
            return index < bytes.size() ? static_cast<std::size_t>(bytes[index]) : 0u;
        };
        const std::wstring path = L"C:\\notes\\report.md";
        const std::vector<std::uint8_t> pinned
            = omni::ipc::wire::EncodePutFileFavorite(path, true);
        const std::vector<std::uint8_t> unpinned
            = omni::ipc::wire::EncodePutFileFavorite(path, false);
        const std::vector<std::uint8_t> stored
            = omni::ipc::wire::EncodePutFileNote(path, L"report", L"read me first");
        const std::vector<std::uint8_t> dropped
            = omni::ipc::wire::EncodeDeleteFileNote(path);

        // --- the favourite frame --------------------------------------------------------
        CheckCount(frame(pinned, 0u), 11u, L"personal.favorite_variant_is_the_request_tag");
        {
            ByteReader reader{ pinned };
            Check(reader.Varint() == 11u, L"personal.favorite_reader_follows_the_variant");
            Check(reader.String() == path, L"personal.favorite_path_round_trips");
            Check(reader.Varint() == 1u, L"personal.favorite_true_is_one_byte_one");
            Check(reader.Offset() == pinned.size(), L"personal.favorite_frame_has_no_tail");
        }
        {
            ByteReader reader{ unpinned };
            reader.Varint();
            reader.String();
            Check(reader.Varint() == 0u, L"personal.favorite_false_is_one_byte_zero");
        }
        // postcard writes a bool as one byte, so the two frames may differ in exactly one place.
        Check(pinned.size() == unpinned.size() && !pinned.empty()
            && pinned.back() != unpinned.back()
            && std::equal(pinned.begin(), pinned.end() - 1, unpinned.begin()),
            L"personal.favorite_frames_differ_only_in_the_flag_byte");
        Check(frame(pinned, 0u) == 11u && frame(stored, 0u) == 8u
            && frame(dropped, 0u) == 10u,
            L"personal.three_writes_use_three_distinct_request_tags");

        // --- the note frame -------------------------------------------------------------
        CheckCount(frame(stored, 0u), 8u, L"personal.note_variant_is_the_request_tag");
        {
            ByteReader reader{ stored };
            Check(reader.Varint() == 8u, L"personal.note_reader_follows_the_variant");
            Check(reader.String() == path, L"personal.note_path_round_trips");
            Check(reader.String() == L"report", L"personal.note_title_round_trips");
            Check(reader.String() == L"read me first", L"personal.note_body_round_trips");
            Check(reader.Offset() == stored.size(), L"personal.note_frame_has_no_tail");
        }
        {
            // The GUI has no description field, so the create_collection golden frames an
            // empty one and cannot pin where that field sits.  Encoding a non-empty pair
            // here keeps Request::CreateCollection's field order -- variant, title,
            // description -- under test on this side of the wire.
            const std::vector<std::uint8_t> collection =
                omni::ipc::wire::EncodeCreateCollection(L"\u6536\u85CF", L"kept for the audit");
            ByteReader collectionReader{ collection };
            Check(collectionReader.Varint() == omni::ipc::wire::RequestCreateCollection,
                L"personal.collection_frame_variant_is_pinned");
            Check(collectionReader.String() == L"\u6536\u85CF",
                L"personal.collection_title_round_trips");
            Check(collectionReader.String() == L"kept for the audit",
                L"personal.collection_description_round_trips");
            Check(collectionReader.Offset() == collection.size(),
                L"personal.collection_frame_has_no_tail");
        }
        {
            // CJK and astral text are the ordinary case for this user, and the daemon decodes
            // UTF-8: a surrogate pair split by the encoder would corrupt a note body silently.
            const std::wstring widePath = L"D:\\\u6587\u4EF6\\\u62A5\u544A.txt";
            const std::vector<std::uint8_t> wide = omni::ipc::wire::EncodePutFileNote(
                widePath, L"\u5B63\u5EA6\u8BFB\u4E66", L"\u4E00\u672C\u4E66 \U0001F4DA");
            ByteReader reader{ wide };
            reader.Varint();
            Check(reader.String() == widePath, L"personal.note_cjk_path_round_trips");
            Check(reader.String() == L"\u5B63\u5EA6\u8BFB\u4E66",
                L"personal.note_cjk_title_round_trips");
            Check(reader.String() == L"\u4E00\u672C\u4E66 \U0001F4DA",
                L"personal.note_astral_body_round_trips");
            Check(reader.Offset() == wide.size(), L"personal.note_wide_frame_has_no_tail");
        }
        {
            // An empty body is what "note with a title and no text yet" looks like on the wire.
            const std::vector<std::uint8_t> emptyBody
                = omni::ipc::wire::EncodePutFileNote(path, L"report", std::wstring{});
            ByteReader reader{ emptyBody };
            reader.Varint();
            reader.String();
            reader.String();
            Check(reader.String().empty() && reader.Offset() == emptyBody.size(),
                L"personal.note_empty_body_is_a_legal_frame");
        }
        std::vector<std::uint8_t> clipped{ stored };
        clipped.pop_back();
        Check(Throws([&clipped]() {
            ByteReader reader{ clipped };
            reader.Varint();
            reader.String();
            reader.String();
            reader.String();
        }), L"personal.note_truncated_frame_throws_instead_of_guessing");
        std::vector<std::uint8_t> padded{ stored };
        padded.push_back(0x2Au);
        {
            ByteReader reader{ padded };
            reader.Varint();
            reader.String();
            reader.String();
            reader.String();
            Check(reader.Offset() + 1u == padded.size(),
                L"personal.note_trailing_byte_stays_an_unconsumed_tail");
        }

        // --- the delete frame -----------------------------------------------------------
        CheckCount(frame(dropped, 0u), 10u, L"personal.delete_variant_is_the_request_tag");
        {
            ByteReader reader{ dropped };
            reader.Varint();
            Check(reader.String() == path, L"personal.delete_path_round_trips");
            Check(reader.Offset() == dropped.size(), L"personal.delete_frame_has_no_tail");
        }

        // --- the title a note save has to send ------------------------------------------
        CheckEq(NoteTitleFor(L"stored title", L"name.txt", path), L"stored title",
            L"personal.title_an_existing_note_keeps_its_title");
        CheckEq(NoteTitleFor(std::wstring{}, L"name.txt", path), L"name.txt",
            L"personal.title_a_first_note_is_titled_by_the_result");
        CheckEq(NoteTitleFor(std::wstring{}, std::wstring{}, L"D:\\dir\\leaf.md"), L"leaf.md",
            L"personal.title_falls_back_to_the_path_leaf");
        CheckEq(NoteTitleFor(std::wstring{}, std::wstring{}, L"D:\\dir\\leaf.md\\"), L"leaf.md",
            L"personal.title_trailing_separators_are_trimmed");
        CheckEq(NoteTitleFor(std::wstring{}, std::wstring{}, L"D:/dir/leaf.md"), L"leaf.md",
            L"personal.title_forward_slashes_are_leaves_too");
        Check(NoteTitleFor(std::wstring{}, std::wstring{}, L"\\\\\\").empty(),
            L"personal.title_a_separator_only_path_has_no_title");
        Check(NoteTitleFor(std::wstring{}, std::wstring{}, std::wstring{}).empty(),
            L"personal.title_nothing_to_name_yields_no_title");

        // --- the editor bound -----------------------------------------------------------
        Check(NoteFitsEditor(std::wstring(MaxNoteEditorChars - 1u, L'a')),
            L"personal.editor_one_below_the_bound_fits");
        Check(NoteFitsEditor(std::wstring(MaxNoteEditorChars, L'a')),
            L"personal.editor_at_the_bound_fits");
        Check(!NoteFitsEditor(std::wstring(MaxNoteEditorChars + 1u, L'a')),
            L"personal.editor_one_above_the_bound_does_not_fit");
        Check(NoteFitsEditor(std::wstring{}), L"personal.editor_an_empty_note_fits");

        // --- an empty draft is not a delete ---------------------------------------------
        Check(NoteDraftIsBlank(std::wstring{}), L"personal.blank_an_empty_draft_is_blank");
        Check(NoteDraftIsBlank(L" \t\r\n  "), L"personal.blank_a_whitespace_draft_is_blank");
        Check(!NoteDraftIsBlank(L"a"), L"personal.blank_one_letter_is_not_blank");
        // U+3000 is content, not filler: treating it as blank would delete data the person typed.
        Check(!NoteDraftIsBlank(L"\u3000"),
            L"personal.blank_an_ideographic_space_is_content_not_blank");
        Check(!NoteDraftIsBlank(std::wstring(1u, L'\u62A5')),
            L"personal.blank_one_cjk_character_is_not_blank");

        // --- the button says which way it goes ------------------------------------------
        Check(FavoriteActionLabel(true) != FavoriteActionLabel(false),
            L"personal.label_fixing_and_unfixing_read_differently");
        Check(FavoriteActionLabel(true)[0] != L'\0' && FavoriteActionLabel(false)[0] != L'\0',
            L"personal.label_is_never_blank");

        // --- what the client refuses before the pipe ------------------------------------
        // A valid path with a valid payload is deliberately never sent from here: without a
        // daemon it would fail for the wrong reason, and with one it would write into a note the
        // person owns.  The at-limit positive halves of these bounds are exercised against a
        // daemon, not by this probe.
        omni::ipc::SearchClient client;
        std::wstring failure;
        const std::wstring longPath(32768u, L'a');
        const std::wstring fatBody(256u * 1024u + 1u, L'x');
        Check(!client.PutFileFavorite(std::wstring{}, true, failure)
            && failure == L"file path is empty",
            L"personal.favorite_client_refuses_an_empty_path");
        failure.clear();
        Check(!client.PutFileFavorite(longPath, false, failure)
            && failure == L"file path is too long",
            L"personal.favorite_client_refuses_an_over_long_path");
        failure.clear();
        Check(!client.PutFileNote(std::wstring{}, L"t", L"b", failure)
            && failure == L"file path is empty",
            L"personal.note_client_refuses_an_empty_path");
        failure.clear();
        Check(!client.PutFileNote(path, std::wstring{}, L"b", failure)
            && failure == L"note title is invalid",
            L"personal.note_client_refuses_an_empty_title");
        failure.clear();
        Check(!client.PutFileNote(path, std::wstring(32768u, L't'), L"b", failure)
            && failure == L"note title is invalid",
            L"personal.note_client_refuses_an_over_long_title");
        failure.clear();
        Check(!client.PutFileNote(path, L"t", fatBody, failure)
            && failure == L"note body is too large",
            L"personal.note_client_refuses_an_over_long_body");
        failure.clear();
        Check(!client.PutFileNote(longPath, L"t", L"b", failure)
            && failure == L"file path is too long",
            L"personal.note_client_refuses_an_over_long_path");
        failure.clear();
        Check(!client.DeleteFileNote(std::wstring{}, failure)
            && failure == L"file path is empty",
            L"personal.delete_client_refuses_an_empty_path");
        failure.clear();
        Check(!client.DeleteFileNote(longPath, failure)
            && failure == L"file path is too long",
            L"personal.delete_client_refuses_an_over_long_path");
    }

    omni::ipc::CollectionInfo MakeCollection(std::int64_t id, wchar_t const* title,
        std::int64_t members)
    {
        omni::ipc::CollectionInfo info;
        info.id = id;
        info.title = title == nullptr ? std::wstring{} : std::wstring{ title };
        info.memberCount = members;
        return info;
    }

    ActionSubject MakeActionSubject()
    {
        ActionSubject subject;
        subject.kind = L"document";
        subject.name = L"报告.docx";
        subject.path = L"C:\\notes\\报告.docx";
        subject.canOpen = true;
        subject.canOpenWith = true;
        subject.canProperties = true;
        subject.canReveal = true;
        subject.canSystemMenu = true;
        return subject;
    }

    std::size_t CountAction(std::vector<ActionRow> const& rows, PanelAction action)
    {
        std::size_t found = 0;
        for (ActionRow const& row : rows) {
            if (row.action == action) {
                ++found;
            }
        }
        return found;
    }

    const ActionRow* FindActionRow(std::vector<ActionRow> const& rows, PanelAction action)
    {
        for (ActionRow const& row : rows) {
            if (row.action == action) {
                return &row;
            }
        }
        return nullptr;
    }

    std::size_t CountChoiceId(std::vector<CollectionChoice> const& choices, std::int64_t id)
    {
        std::size_t found = 0;
        for (CollectionChoice const& choice : choices) {
            if (choice.id == id) {
                ++found;
            }
        }
        return found;
    }

    // Doc 76 draws four bands separated by a rule, so the list has to come back monotonic in band
    // order, otherwise the view draws the same separator twice inside one panel.
    bool BandsAreOrdered(std::vector<ActionRow> const& rows)
    {
        std::uint8_t previous = 0;
        bool first = true;
        for (ActionRow const& row : rows) {
            const std::uint8_t current = static_cast<std::uint8_t>(row.group);
            if (!first && current < previous) {
                return false;
            }
            previous = current;
            first = false;
        }
        return true;
    }

    void RunActionPanel()
    {
        // Doc 65 / 76: one panel for every object action, derived from the object plus the
        // capabilities the platform reports, bounded, and narrowed by space-separated words the
        // same way the query box is.
        ActionSubject const full = MakeActionSubject();
        std::vector<ActionRow> const rows = BuildActionRows(full);
        CheckCount(rows.size(), 13u, L"actions.a_rich_file_offers_every_available_row");
        Check(BandsAreOrdered(rows), L"actions.rows_come_back_in_band_order");
        Check(FindActionRow(rows, PanelAction::Open) != nullptr
            && FindActionRow(rows, PanelAction::Open)->group == ActionGroup::Open,
            L"actions.the_open_band_comes_first");
        Check(FindActionRow(rows, PanelAction::SystemMenu) != nullptr
            && FindActionRow(rows, PanelAction::SystemMenu)->group == ActionGroup::System,
            L"actions.the_system_band_comes_last");
        Check(FindActionRow(rows, PanelAction::PlayFromHit) == nullptr,
            L"actions.a_document_gets_no_play_from_hit_row");
        Check(CountAction(rows, PanelAction::ShowDuplicates) == 0u,
            L"actions.zero_duplicates_gets_no_duplicate_row");
        Check(FindActionRow(rows, PanelAction::SearchSameDate) == nullptr,
            L"actions.a_hit_without_a_date_gets_no_same_date_row");
        Check(FindActionRow(rows, PanelAction::CopyMatch) == nullptr,
            L"actions.copy_match_needs_match_evidence");

        ActionSubject const emptySubject;
        Check(BuildActionRows(emptySubject).empty(),
            L"actions.a_subject_without_a_path_or_capability_has_no_rows");

        // A capability the platform did not confirm removes the row instead of faking it (76).
        ActionSubject noOpen = MakeActionSubject();
        noOpen.canOpen = false;
        std::vector<ActionRow> const withoutOpen = BuildActionRows(noOpen);
        Check(FindActionRow(withoutOpen, PanelAction::Open) == nullptr,
            L"actions.a_missing_open_capability_hides_the_open_row");
        Check(FindActionRow(withoutOpen, PanelAction::QuickLook) != nullptr,
            L"actions.quick_look_does_not_need_the_open_capability");
        noOpen.kind = L"video";
        noOpen.timestampSeconds = static_cast<std::uint32_t>(45u);
        std::vector<ActionRow> const unopenedMedia = BuildActionRows(noOpen);
        Check(FindActionRow(unopenedMedia, PanelAction::PlayFromHit) == nullptr,
            L"actions.play_from_hit_needs_the_open_capability");

        ActionSubject noOpenWith = MakeActionSubject();
        noOpenWith.canOpenWith = false;
        std::vector<ActionRow> const openWithRows = BuildActionRows(noOpenWith);
        Check(FindActionRow(openWithRows, PanelAction::OpenWith) == nullptr,
            L"actions.a_missing_open_with_capability_hides_that_row");
        ActionSubject noProperties = MakeActionSubject();
        noProperties.canProperties = false;
        std::vector<ActionRow> const propertiesRows = BuildActionRows(noProperties);
        Check(FindActionRow(propertiesRows, PanelAction::Properties) == nullptr,
            L"actions.a_missing_properties_capability_hides_that_row");
        ActionSubject noReveal = MakeActionSubject();
        noReveal.canReveal = false;
        std::vector<ActionRow> const revealRows = BuildActionRows(noReveal);
        Check(FindActionRow(revealRows, PanelAction::Reveal) == nullptr,
            L"actions.a_missing_reveal_capability_hides_that_row");
        ActionSubject noMenu = MakeActionSubject();
        noMenu.canSystemMenu = false;
        std::vector<ActionRow> const menuRows = BuildActionRows(noMenu);
        Check(FindActionRow(menuRows, PanelAction::SystemMenu) == nullptr,
            L"actions.a_missing_shell_menu_capability_hides_that_row");

        // Doc 35 / 66: an offline source keeps locating, copying and the personal plane, and loses
        // every action that would have to read the file.
        ActionSubject offline = MakeActionSubject();
        offline.offline = true;
        offline.kind = L"video";
        offline.timestampSeconds = static_cast<std::uint32_t>(45u);
        std::vector<ActionRow> const offscreen = BuildActionRows(offline);
        CheckCount(offscreen.size(), 9u, L"actions.an_offline_source_keeps_the_safe_rows");
        Check(FindActionRow(offscreen, PanelAction::Open) == nullptr,
            L"actions.an_offline_source_hides_the_open_row");
        Check(FindActionRow(offscreen, PanelAction::QuickLook) == nullptr,
            L"actions.an_offline_source_hides_quick_look");
        Check(FindActionRow(offscreen, PanelAction::PlayFromHit) == nullptr,
            L"actions.an_offline_source_cannot_play_from_the_hit");
        Check(FindActionRow(offscreen, PanelAction::OpenWith) == nullptr,
            L"actions.an_offline_source_hides_open_with");
        Check(FindActionRow(offscreen, PanelAction::Properties) == nullptr,
            L"actions.an_offline_source_hides_properties");
        Check(FindActionRow(offscreen, PanelAction::Reveal) != nullptr,
            L"actions.an_offline_source_still_reveals_the_file");
        Check(FindActionRow(offscreen, PanelAction::SystemMenu) != nullptr,
            L"actions.an_offline_source_still_offers_the_shell_menu");
        Check(FindActionRow(offscreen, PanelAction::Favorite) != nullptr,
            L"actions.an_offline_source_still_edits_the_personal_plane");
        Check(CountAction(offscreen, PanelAction::CopyPath) == 1u
            && CountAction(offscreen, PanelAction::CopyName) == 1u,
            L"actions.an_offline_source_still_copies_path_and_name");
        Check(ActionOfflineHint()[0] != L'\0',
            L"actions.the_offline_hint_explains_the_missing_rows");
        // 40.3: a media hit with a matched position offers to resume there, and the row says when.
        ActionSubject media = MakeActionSubject();
        media.kind = L"video";
        media.timestampSeconds = static_cast<std::uint32_t>(125u);
        std::vector<ActionRow> const mediaRows = BuildActionRows(media);
        const ActionRow* play = FindActionRow(mediaRows, PanelAction::PlayFromHit);
        Check(play != nullptr, L"actions.a_video_hit_with_a_time_can_start_at_the_hit");
        Check(play != nullptr && play->detail == FormatSeconds(static_cast<std::uint32_t>(125u)),
            L"actions.the_play_row_shows_the_matched_time");
        media.kind = L"audio";
        std::vector<ActionRow> const audioRows = BuildActionRows(media);
        Check(FindActionRow(audioRows, PanelAction::PlayFromHit) != nullptr,
            L"actions.an_audio_hit_can_start_at_the_hit");
        media.timestampSeconds.reset();
        std::vector<ActionRow> const timelessRows = BuildActionRows(media);
        Check(FindActionRow(timelessRows, PanelAction::PlayFromHit) == nullptr,
            L"actions.a_media_hit_without_a_time_cannot_start_at_the_hit");

        // Doc 17 / 62: the folder row is a scoped search, so the target is the payload.
        const ActionRow* folder = FindActionRow(rows, PanelAction::SearchFolder);
        CheckEq(folder == nullptr ? std::wstring{} : folder->label, L"搜索这个文件夹",
            L"actions.a_file_offers_to_search_the_folder_holding_it");
        CheckEq(folder == nullptr ? std::wstring{} : folder->argument, L"C:\\notes",
            L"actions.a_file_row_scopes_the_search_to_its_parent");
        ActionSubject directory = MakeActionSubject();
        directory.directory = true;
        std::vector<ActionRow> const insideRows = BuildActionRows(directory);
        const ActionRow* within = FindActionRow(insideRows, PanelAction::SearchFolder);
        CheckEq(within == nullptr ? std::wstring{} : within->label, L"在这个文件夹内搜索",
            L"actions.a_directory_offers_to_search_inside_itself");
        CheckEq(within == nullptr ? std::wstring{} : within->argument, directory.path.c_str(),
            L"actions.a_directory_row_scopes_the_search_to_itself");
        ActionSubject nameless = MakeActionSubject();
        nameless.path = L"报告.docx";
        std::vector<ActionRow> const bareRows = BuildActionRows(nameless);
        Check(FindActionRow(bareRows, PanelAction::SearchFolder) == nullptr,
            L"actions.a_name_without_a_folder_gets_no_folder_row");

        ActionSubject noName = MakeActionSubject();
        noName.name.clear();
        std::vector<ActionRow> const headless = BuildActionRows(noName);
        Check(FindActionRow(headless, PanelAction::CopyName) == nullptr
            && CountAction(headless, PanelAction::CopyPath) == 1u,
            L"actions.an_empty_name_loses_only_the_copy_name_row");
        ActionSubject evidence = MakeActionSubject();
        evidence.hasMatchEvidence = true;
        evidence.hasDate = true;
        std::vector<ActionRow> const evidenced = BuildActionRows(evidence);
        Check(FindActionRow(evidenced, PanelAction::CopyMatch) != nullptr,
            L"actions.match_evidence_adds_the_copy_snippet_row");
        Check(FindActionRow(evidenced, PanelAction::SearchSameDate) != nullptr,
            L"actions.an_indexed_date_adds_the_same_date_row");
        ActionSubject duplicates = MakeActionSubject();
        duplicates.duplicates = 3;
        std::vector<ActionRow> const dupeRows = BuildActionRows(duplicates);
        const ActionRow* dupe = FindActionRow(dupeRows, PanelAction::ShowDuplicates);
        CheckEq(dupe == nullptr ? std::wstring{} : dupe->label, L"查看重复项 (3)",
            L"actions.the_duplicate_row_shows_the_count");

        Check(FindActionRow(rows, PanelAction::Favorite) != nullptr
            && FindActionRow(rows, PanelAction::Favorite)->label == FavoriteActionLabel(false),
            L"actions.an_unpinned_file_offers_to_pin");
        ActionSubject pinned = MakeActionSubject();
        pinned.favorite = true;
        std::vector<ActionRow> const pinnedRows = BuildActionRows(pinned);
        Check(FindActionRow(pinnedRows, PanelAction::Favorite) != nullptr
            && FindActionRow(pinnedRows, PanelAction::Favorite)->label
                == FavoriteActionLabel(true),
            L"actions.a_pinned_file_offers_to_unpin");

        // 25 / 68: one row per existing tag, and the cap is what bounds a heavily tagged file.
        ActionSubject tagged = MakeActionSubject();
        tagged.tags = { L"alpha", L"beta", L"gamma" };
        std::vector<ActionRow> const taggedRows = BuildActionRows(tagged);
        CheckCount(CountAction(taggedRows, PanelAction::RemoveTag), 3u,
            L"actions.each_existing_tag_gets_a_removal_row");
        const ActionRow* untag = FindActionRow(taggedRows, PanelAction::RemoveTag);
        CheckEq(untag == nullptr ? std::wstring{} : untag->label, L"取消标签「alpha」",
            L"actions.the_removal_row_names_the_tag");
        CheckEq(untag == nullptr ? std::wstring{} : untag->argument, L"alpha",
            L"actions.the_removal_row_carries_the_tag_as_payload");
        ActionSubject blankTag = MakeActionSubject();
        blankTag.tags = { L"alpha", L"", L"beta" };
        std::vector<ActionRow> const blankRows = BuildActionRows(blankTag);
        CheckCount(CountAction(blankRows, PanelAction::RemoveTag), 1u,
            L"actions.an_empty_tag_ends_the_tag_rows");
        ActionSubject flooded = MakeActionSubject();
        for (unsigned int index = 0; index < 100u; ++index) {
            flooded.tags.push_back(L"t" + std::to_wstring(index));
        }
        std::vector<ActionRow> const floodedRows = BuildActionRows(flooded);
        CheckCount(floodedRows.size(), MaxActionRows, L"actions.a_tag_flood_stops_at_the_row_cap");
        Check(FindActionRow(floodedRows, PanelAction::SystemMenu) == nullptr,
            L"actions.a_full_panel_drops_the_rows_that_do_not_fit");
        ActionSubject longTag = MakeActionSubject();
        longTag.tags = { std::wstring(300u, L't') };
        std::vector<ActionRow> const stretchedRows = BuildActionRows(longTag);
        const ActionRow* stretched = FindActionRow(stretchedRows, PanelAction::RemoveTag);
        Check(stretched != nullptr && stretched->argument.size() == 300u
            && stretched->label.size() <= MaxActionLabelChars,
            L"actions.an_over_long_tag_is_clamped_in_display_only");
        // Doc 65: the filter is whitespace separated and every token has to match, so "copy path"
        // narrows the panel instead of widening it like an OR search would.
        CheckCount(FilterActionRows(rows, std::wstring{}).size(), rows.size(),
            L"actions.a_blank_filter_keeps_every_row");
        CheckCount(FilterActionRows(rows, L" 　 ").size(), rows.size(),
            L"actions.a_whitespace_only_filter_keeps_every_row");
        std::vector<ActionRow> const narrowed = FilterActionRows(rows, L"copy path");
        CheckCount(narrowed.size(), 1u, L"actions.space_separated_words_narrow_the_list");
        Check(!narrowed.empty() && narrowed[0].action == PanelAction::CopyPath,
            L"actions.every_word_has_to_match_the_same_row");
        CheckCount(FilterActionRows(rows, L"COPY PATH").size(), 1u,
            L"actions.the_filter_ignores_case");
        CheckCount(FilterActionRows(rows, L"复制路径").size(), 1u,
            L"actions.a_chinese_word_matches_the_chinese_label");
        Check(FilterActionRows(rows, L"copy nothing").empty(),
            L"actions.a_filter_that_matches_nothing_returns_nothing");
        Check(FilterActionRows(rows, L"copy").size() <= rows.size(),
            L"actions.filtering_never_grows_the_list");
        std::vector<ActionRow> many;
        for (unsigned int index = 0; index < 40u; ++index) {
            many.push_back(rows[0]);
        }
        CheckCount(FilterActionRows(many, L"open").size(), MaxActionRows,
            L"actions.the_filtered_list_stays_inside_the_cap");
        std::wstring const overLong = L"open" + std::wstring(60u, L' ') + std::wstring(40u, L'z');
        CheckCount(FilterActionRows(rows, overLong).size(),
            FilterActionRows(rows, L"open").size(),
            L"actions.an_over_long_filter_is_truncated_not_refused");

        // Doc 76 header: the panel always says which object it belongs to, inside the crumb budget.
        CheckEq(ActionPanelHeader(L"报告.docx"), L"“报告.docx” 的可用动作",
            L"actions.the_header_names_the_object");
        Check(ActionPanelHeader(std::wstring(400u, L'n')).size() <= MaxCrumbChars,
            L"actions.the_header_stays_inside_the_crumb_budget");
        CheckEq(ActionPanelHeader(std::wstring{}), L"\u201c\u201d \u7684\u53ef\u7528\u52a8\u4f5c",
            L"actions.an_empty_name_still_renders_a_header");

        // 66 / wire: the daemon stores what it is sent, so a draft is trimmed and byte-bounded
        // before it becomes a request (messages.rs MAX_FILE_TAG_LEN).
        std::wstring normalized;
        Check(NormalizeTagDraft(L"  报告  ", normalized) == TagDraftState::Ok
            && normalized == L"报告", L"actions.a_tag_draft_is_trimmed_before_it_is_sent");
        Check(NormalizeTagDraft(L"　", normalized) == TagDraftState::Blank,
            L"actions.a_full_width_space_is_not_a_tag");
        Check(NormalizeTagDraft(std::wstring{}, normalized) == TagDraftState::Blank,
            L"actions.an_empty_tag_draft_is_refused");
        Check(NormalizeTagDraft(std::wstring(128u, L'a'), normalized) == TagDraftState::Ok,
            L"actions.a_tag_at_the_byte_limit_is_accepted");
        Check(NormalizeTagDraft(std::wstring(129u, L'a'), normalized) == TagDraftState::TooLong,
            L"actions.a_tag_one_byte_over_the_limit_is_refused");
        Check(NormalizeTagDraft(std::wstring(42u, L'报'), normalized) == TagDraftState::Ok,
            L"actions.a_wide_tag_at_the_byte_limit_is_accepted");
        Check(NormalizeTagDraft(std::wstring(43u, L'报'), normalized) == TagDraftState::TooLong,
            L"actions.a_wide_tag_counts_bytes_not_characters");
        std::wstring pair;
        pair += static_cast<wchar_t>(0xD83D);
        pair += static_cast<wchar_t>(0xDE00);
        std::wstring emoji32;
        for (unsigned int index = 0; index < 32u; ++index) {
            emoji32 += pair;
        }
        Check(NormalizeTagDraft(emoji32, normalized) == TagDraftState::Ok,
            L"actions.an_emoji_counts_as_four_bytes");
        Check(NormalizeTagDraft(emoji32 + pair, normalized) == TagDraftState::TooLong,
            L"actions.a_tag_over_the_limit_because_of_an_emoji_is_refused");
        std::wstring highSurrogate;
        highSurrogate += static_cast<wchar_t>(0xD800);
        Check(NormalizeTagDraft(L"ab" + highSurrogate, normalized)
            == TagDraftState::InvalidUnicode, L"actions.an_unpaired_high_surrogate_is_refused");
        std::wstring lowSurrogate;
        lowSurrogate += static_cast<wchar_t>(0xDC00);
        Check(NormalizeTagDraft(lowSurrogate, normalized) == TagDraftState::InvalidUnicode,
            L"actions.an_unpaired_low_surrogate_is_refused");
        // 25.2 / 68: a Collection title is keyed by the daemon, so the same trim-and-bound rule
        // applies, against MAX_LABEL_LEN bytes.
        Check(NormalizeCollectionTitle(std::wstring(256u, L'a'), normalized),
            L"actions.a_title_at_the_byte_limit_is_usable");
        Check(!NormalizeCollectionTitle(std::wstring(257u, L'a'), normalized),
            L"actions.a_title_one_byte_over_the_limit_is_refused");
        Check(!NormalizeCollectionTitle(L"   ", normalized),
            L"actions.an_empty_title_is_refused");
        Check(NormalizeCollectionTitle(L"  项目 ", normalized) && normalized == L"项目",
            L"actions.a_title_draft_is_trimmed_before_it_is_sent");
        Check(CollectionTitleIsUsable(L"项目") && !CollectionTitleIsUsable(L"　"),
            L"actions.usability_agrees_with_the_normaliser");

        // The choice row says what pressing Enter would do: add, or remove.
        CheckEq(CollectionChoiceLabel(std::wstring{}, 0, false), L"未命名集合",
            L"actions.an_untitled_collection_still_gets_a_label");
        CheckEq(CollectionChoiceLabel(L"项目", 0, true), L"项目 · 已加入",
            L"actions.a_joined_collection_says_so");
        CheckEq(CollectionChoiceLabel(L"项目", 3, false), L"项目 · 3 项",
            L"actions.a_collection_with_members_shows_the_count");
        CheckEq(CollectionChoiceLabel(L"项目", 3, true), L"项目 · 已加入",
            L"actions.membership_wins_over_the_count");
        std::wstring const stretchedLabel = CollectionChoiceLabel(std::wstring(100u, L'n'), 0,
            false);
        CheckCount(stretchedLabel.size(), MaxActionLabelChars,
            L"actions.a_long_title_is_clamped_to_the_label_budget");
        Check(!stretchedLabel.empty() && stretchedLabel.back() == L'…',
            L"actions.a_clamped_collection_label_keeps_the_ellipsis");

        // The two daemon answers come from separate queries, so the union is what makes a
        // Collection reachable -- and what keeps the user able to leave one.
        std::vector<omni::ipc::CollectionInfo> every;
        every.push_back(MakeCollection(1, L"项目", 3));
        every.push_back(MakeCollection(2, L"报告", 0));
        every.push_back(MakeCollection(3, L"", 5));
        std::vector<omni::ipc::CollectionInfo> joined;
        joined.push_back(MakeCollection(1, L"项目", 0));
        joined.push_back(MakeCollection(9, L"私有", 0));
        joined.push_back(MakeCollection(0, L"幽灵", 0));
        std::vector<CollectionChoice> const choices = BuildCollectionChoices(every, joined,
            std::wstring{});
        CheckCount(choices.size(), 3u, L"actions.choices_are_the_union_of_both_answers");
        Check(!choices.empty() && choices[0].id == 1 && choices[0].member,
            L"actions.a_collection_the_file_is_in_is_marked");
        Check(choices.size() < 2 ? false : (!choices[1].member && choices[1].id == 2),
            L"actions.a_collection_the_file_is_not_in_is_offered_plain");
        Check(!choices.empty() && choices.back().id == 9 && choices.back().member,
            L"actions.a_member_the_view_does_not_list_is_still_offered");
        CheckEq(choices.size() == 3 ? choices[2].label : std::wstring{}, L"私有 · 已加入",
            L"actions.the_extra_member_says_it_is_already_joined");
        Check(CountChoiceId(choices, 3) == 0u, L"actions.an_untitled_collection_is_dropped");
        Check(CountChoiceId(choices, 0) == 0u, L"actions.a_zero_id_is_never_offered");
        Check(CountChoiceId(choices, 1) == 1u, L"actions.a_collection_is_never_listed_twice");
        std::vector<omni::ipc::CollectionInfo> hundreds;
        for (std::int64_t id = 1; id <= 100; ++id) {
            hundreds.push_back(MakeCollection(id, L"c", 0));
        }
        CheckCount(BuildCollectionChoices(hundreds, std::vector<omni::ipc::CollectionInfo>{},
            std::wstring{}).size(), MaxActionChoices - 1u,
            L"actions.the_choice_list_leaves_room_for_the_new_row");
        CheckCount(BuildCollectionChoices(every, joined, L"项目").size(), 1u,
            L"actions.the_choice_list_honours_the_filter");

        CheckEq(CreateCollectionLabel(std::wstring{}), L"新建集合并加入…",
            L"actions.an_empty_draft_still_explains_the_row");
        CheckEq(CreateCollectionLabel(L" 项目 "), L"新建集合「项目」并加入",
            L"actions.a_typed_draft_becomes_the_row_label");
    }
}

namespace omni::diagnostics
{
    namespace
    {
        struct ProbeArguments
        {
            std::wstring caseName{ L"all" };
            std::wstring outPath;
            std::wstring path;
        };

        ProbeArguments ParseArguments()
        {
            ProbeArguments arguments;
            int count = 0;
            LPWSTR* raw = CommandLineToArgvW(GetCommandLineW(), &count);
            if (raw == nullptr) {
                return arguments;
            }
            for (int index = 1; index < count; ++index) {
                if (index + 1 >= count) {
                    break;
                }
                const std::wstring argument{ raw[index] };
                if (argument == L"--case") { arguments.caseName = raw[++index]; }
                else if (argument == L"--out") { arguments.outPath = raw[++index]; }
                else if (argument == L"--path") { arguments.path = raw[++index]; }
            }
            LocalFree(raw);
            return arguments;
        }
    }

    bool LogicProbeRequested()
    {
        int count = 0;
        LPWSTR* raw = CommandLineToArgvW(GetCommandLineW(), &count);
        if (raw == nullptr) {
            return false;
        }
        bool requested = false;
        for (int index = 1; index < count; ++index) {
            if (std::wstring{ raw[index] } == L"--logic-probe") {
                requested = true;
                break;
            }
        }
        LocalFree(raw);
        return requested;
    }

    void RunSessionPanel()
    {
        // The Session bar (doc 54): the tab label, the status readout, the ceiling on how many
        // threads of thought the window keeps, and the codec behind the one session that survives
        // a restart.  None of it needs a desktop, which is what makes it testable here.
        auto const lone = [](std::wstring const& text)
        {
            for (std::size_t index = 0; index < text.size(); ++index) {
                const unsigned code = static_cast<unsigned>(text[index]);
                if (code >= 0xD800u && code <= 0xDBFFu) {
                    if (index + 1u >= text.size()) {
                        return true;
                    }
                    const unsigned trail = static_cast<unsigned>(text[index + 1u]);
                    if (trail < 0xDC00u || trail > 0xDFFFu) {
                        return true;
                    }
                    ++index;
                }
                else if (code >= 0xDC00u && code <= 0xDFFFu) {
                    return true;
                }
            }
            return false;
        };
        auto const list = [](std::size_t const count)
        {
            std::vector<SessionState> sessions;
            for (std::size_t index = 0; index < count; ++index) {
                SessionState session;
                session.query = L"q" + std::to_wstring(index);
                sessions.push_back(std::move(session));
            }
            return sessions;
        };
        auto const named = [](std::wstring const& query)
        {
            SessionState session;
            session.query = query;
            return session;
        };
        // A pinned value is only worth writing if the reader takes it back unchanged, so the happy
        // path is Encode -> Decode -> Encode compared byte for byte, plus every field the tab has
        // to put back on screen.  ASCII-only is part of the contract: the value rides a text
        // setting and nothing downstream may have to guess an encoding.
        auto const roundTrip = [](SessionState const& source, SessionState& back)
        {
            back = SessionState{};
            std::wstring const encoded = EncodeSession(source);
            if (encoded.empty() || encoded.size() > MaxSessionEncodedChars) {
                return false;
            }
            for (wchar_t const symbol : encoded) {
                const unsigned code = static_cast<unsigned>(symbol);
                if (code <= 0x1Fu || code >= 0x7Fu) {
                    return false;
                }
            }
            return DecodeSession(encoded, back) && back.query == source.query
                && back.sort == source.sort && back.view == source.view
                && back.selectedId == source.selectedId && back.pinned == source.pinned
                && back.selection.savedTitle == source.selection.savedTitle
                && EncodeSession(back) == encoded;
        };
        // Every refusal also has to leave the caller's session alone: half a restored tab is the
        // failure this codec exists to prevent, so a rejected value must not even partially apply.
        auto const refused = [](wchar_t const* text)
        {
            SessionState keep;
            keep.query = L"keep me";
            keep.selectedId = 42;
            keep.view = ViewMode::Gallery;
            keep.sort = SortMode::Size;
            keep.pinned = true;
            keep.selection.savedTitle = L"keep title";
            std::wstring const value{ text };
            if (DecodeSession(value, keep)) {
                return false;
            }
            return keep.query == L"keep me" && keep.selectedId == 42
                && keep.view == ViewMode::Gallery && keep.sort == SortMode::Size
                && keep.pinned && keep.selection.savedTitle == L"keep title"
                && keep.steps.empty();
        };

        // The two numbers doc 54 puts a bound on, stated where a change has to be noticed.
        CheckCount(MaxSearchSessions, 12u, L"sessions.bound.count");
        CheckCount(MaxSessionSteps, MaxLensDepth + 1u, L"sessions.bound.steps");
        CheckCount(MaxSessionQueryChars, 2048u, L"sessions.bound.query");
        CheckCount(MaxSessionEncodedChars, 4096u, L"sessions.bound.encoded");
        CheckCount(MaxSessionLabelChars, 48u, L"sessions.bound.label");

        // The tab label.  A tab is named by its query, blanks collapse because the bar is one line
        // tall, and a query that is only blanks is an untitled session rather than a blank tab.
        CheckEq(SessionLabel(named(L"")), L"未命名搜索", L"sessions.label.blank");
        CheckEq(SessionLabel(named(L"   \t  \n ")), L"未命名搜索", L"sessions.label.blankish");
        CheckEq(SessionLabel(named(L"摩托车  飙车   电影")), L"摩托车 飙车 电影",
            L"sessions.label.split");
        CheckEq(SessionLabel(named(L"  合同   ")), L"合同", L"sessions.label.trim");
        CheckEq(SessionLabel(named(L"a\tb\nc")), L"a b c", L"sessions.label.control");
        std::wstring const exact(48u, L'a');
        Check(SessionLabel(named(exact)) == exact, L"sessions.label.exact48");
        std::wstring const over(49u, L'a');
        std::wstring const overLabel = SessionLabel(named(over));
        CheckCount(overLabel.size(), 48u, L"sessions.label.over48");
        Check(overLabel.back() == L'…', L"sessions.label.ellipsis");
        // A clamp that split a surrogate pair would put a character the query does not have on the
        // tab, so the boundary is placed in the middle of a pair on purpose.
        std::wstring pair;
        pair.append(46u, L'a');
        pair += L"\U0001F600";
        pair += L"b";
        std::wstring const pairLabel = SessionLabel(named(pair));
        Check(!lone(pairLabel), L"sessions.label.pairkept");
        CheckCount(pairLabel.size(), 47u, L"sessions.label.pairclamp");

        // The readout beside the bar.
        CheckEq(SessionBarLabel(0u, 0u, false), L"没有搜索会话", L"sessions.bar.none");
        CheckEq(SessionBarLabel(3u, 1u, false), L"Session 2 / 3", L"sessions.bar.count");
        CheckEq(SessionBarLabel(3u, 7u, false), L"Session 3 / 3", L"sessions.bar.stale");
        CheckEq(SessionBarLabel(1u, 0u, true), L"Session 1 / 1 · 已固定", L"sessions.bar.pinned");
        // Ctrl+T.  A new tab goes next to the one on screen, and the ceiling is reported rather
        // than paid for by dropping an older session the person never closed.
        {
            std::vector<SessionState> sessions = list(3u);
            std::size_t active = 1u;
            Check(NewSession(sessions, active), L"sessions.new.insert");
            CheckCount(sessions.size(), 4u, L"sessions.new.size");
            CheckCount(active, 2u, L"sessions.new.active");
            Check(sessions[1u].query == L"q1" && sessions[3u].query == L"q2",
                L"sessions.new.position");
            CheckEq(SessionLabel(sessions[2u]), L"未命名搜索", L"sessions.new.blank");
        }
        {
            std::vector<SessionState> sessions = list(MaxSearchSessions);
            std::size_t active = 5u;
            Check(!NewSession(sessions, active), L"sessions.new.refuse");
            CheckCount(sessions.size(), MaxSearchSessions, L"sessions.new.refusesize");
            CheckCount(active, 5u, L"sessions.new.refuseactive");
        }
        {
            std::vector<SessionState> sessions;
            std::size_t active = 0u;
            Check(NewSession(sessions, active), L"sessions.new.empty");
            CheckCount(sessions.size(), 1u, L"sessions.new.emptysize");
            CheckCount(active, 0u, L"sessions.new.emptyactive");
        }
        {
            // An index the bar no longer has is treated as the last slot rather than used: it is
            // what a tab that closed during a write leaves behind.
            std::vector<SessionState> sessions = list(3u);
            std::size_t active = 9u;
            Check(NewSession(sessions, active), L"sessions.new.staleinsert");
            CheckCount(active, 3u, L"sessions.new.stale");
        }

        // Ctrl+W.  Closing shifts every later tab one slot left, so the bar has to land on the
        // session the person was actually reading.
        {
            std::vector<SessionState> sessions = list(2u);
            std::size_t active = 0u;
            bool closes = false;
            Check(!CloseSession(sessions, 5u, active, closes), L"sessions.close.range");
            CheckCount(sessions.size(), 2u, L"sessions.close.rangesize");
            Check(!closes, L"sessions.close.rangewindow");
        }
        {
            std::vector<SessionState> sessions = list(3u);
            std::size_t active = 2u;
            bool closes = false;
            Check(CloseSession(sessions, 0u, active, closes), L"sessions.close.left");
            CheckCount(sessions.size(), 2u, L"sessions.close.leftsize");
            CheckCount(active, 1u, L"sessions.close.leftactive");
            Check(sessions[active].query == L"q2", L"sessions.close.leftnames");
            Check(!closes, L"sessions.close.leftwindow");
        }
        {
            std::vector<SessionState> sessions = list(3u);
            std::size_t active = 1u;
            bool closes = false;
            Check(CloseSession(sessions, 1u, active, closes), L"sessions.close.self");
            Check(sessions[active].query == L"q2", L"sessions.close.selfnames");
        }
        {
            std::vector<SessionState> sessions = list(3u);
            std::size_t active = 2u;
            bool closes = false;
            Check(CloseSession(sessions, 2u, active, closes), L"sessions.close.last");
            CheckCount(active, 1u, L"sessions.close.lastactive");
            Check(sessions[active].query == L"q1", L"sessions.close.lastnames");
        }
        {
            // The last tab is the window: with no session left there is nothing to show, and the
            // caller is the only one who can close it.
            std::vector<SessionState> sessions = list(1u);
            std::size_t active = 0u;
            bool closes = false;
            Check(CloseSession(sessions, 0u, active, closes), L"sessions.close.only");
            Check(closes, L"sessions.close.onlywindow");
            CheckCount(active, 0u, L"sessions.close.onlyactive");
            Check(sessions.empty(), L"sessions.close.onlyempty");
        }

        // The pinned session: the one piece of session state that outlives the window.
        {
            SessionState back;
            SessionState const blank;
            Check(roundTrip(blank, back), L"sessions.codec.blank");
            Check(back.steps.empty(), L"sessions.codec.nosteps");
            Check(back.view == ViewMode::List && back.sort == SortMode::Relevance,
                L"sessions.codec.defaults");

            SessionState split = named(L"摩托车 飙车 电影");
            split.view = ViewMode::Gallery;
            split.sort = SortMode::Modified;
            split.selectedId = 777;
            Check(roundTrip(split, back), L"sessions.codec.splitwords");
            CheckEq(back.query, L"摩托车 飙车 电影", L"sessions.codec.splitwordstext");

            SessionState marks = named(L"a|b^c|d");
            Check(roundTrip(marks, back), L"sessions.codec.separators");
            CheckEq(back.query, L"a|b^c|d", L"sessions.codec.separatorstext");

            std::wstring odd{ L"a\tb\nc|" };
            odd.push_back(L'\0');
            odd += L"^z";
            SessionState control = named(odd);
            Check(roundTrip(control, back), L"sessions.codec.control");
            CheckCount(back.query.size(), odd.size(), L"sessions.codec.controllen");

            SessionState emoji = named(L"海报 \U0001F3DE");
            Check(roundTrip(emoji, back), L"sessions.codec.emoji");
            Check(!lone(back.query), L"sessions.codec.emojiwellformed");

            SessionState negative;
            negative.selectedId = -1;
            Check(roundTrip(negative, back), L"sessions.codec.negativeid");
            Check(back.selectedId == -1, L"sessions.codec.negativekept");

            SessionState smallest;
            smallest.selectedId = (std::numeric_limits<std::int64_t>::min)();
            Check(roundTrip(smallest, back), L"sessions.codec.minid");
            SessionState largest;
            largest.selectedId = (std::numeric_limits<std::int64_t>::max)();
            Check(roundTrip(largest, back), L"sessions.codec.maxid");

            bool enums = true;
            for (std::uint32_t view = 0u; view < 4u; ++view) {
                for (std::uint32_t sort = 0u; sort < 4u; ++sort) {
                    SessionState candidate;
                    candidate.query = L"合同";
                    candidate.view = ViewModeFromIndex(view);
                    candidate.sort = SortModeFromIndex(sort);
                    enums = roundTrip(candidate, back) && enums;
                }
            }
            Check(enums, L"sessions.codec.enums");

            SessionState pinned = named(L"合同");
            pinned.pinned = true;
            pinned.selection.savedTitle = L"合同 · 最近 30 天";
            Check(roundTrip(pinned, back), L"sessions.codec.pinned");
            Check(back.pinned, L"sessions.codec.pinnedflag");
            CheckEq(back.selection.savedTitle, L"合同 · 最近 30 天", L"sessions.codec.title");

            omni::ipc::SearchFilters scope;
            scope.kinds.push_back(L"document");
            scope.kinds.push_back(L"image");
            scope.rootId = 7ull;
            scope.modifiedAfterMs = 111ull;
            scope.modifiedBeforeMs = 222ull;
            SessionState scoped = named(L"摩托车 飙车 电影");
            scoped.steps.push_back(SessionStep{});
            SessionStep applied;
            applied.filters = scope;
            scoped.steps.push_back(applied);
            SessionState scopedBack;
            Check(roundTrip(scoped, scopedBack), L"sessions.codec.scoped");
            CheckCount(scopedBack.steps.size(), 1u, L"sessions.codec.scopedsteps");
            Check(scopedBack.steps[0].filters.kinds == scope.kinds
                && scopedBack.steps[0].filters.rootId == scope.rootId
                && scopedBack.steps[0].filters.modifiedAfterMs == scope.modifiedAfterMs
                && scopedBack.steps[0].filters.modifiedBeforeMs == scope.modifiedBeforeMs,
                L"sessions.codec.scopekept");
        }

        // Encode is total: what it will not fit it refuses outright instead of truncating, so no
        // value this window wrote can ever be one the reader fails to open.
        {
            SessionState maxFit;
            maxFit.query = std::wstring(MaxSessionQueryChars, L'a');
            std::wstring const text = EncodeSession(maxFit);
            Check(!text.empty(), L"sessions.encode.querymax");
            SessionState back;
            Check(DecodeSession(text, back) && back.query == maxFit.query,
                L"sessions.encode.querymaxread");
            SessionState longer;
            longer.query = std::wstring(MaxSessionQueryChars + 1u, L'a');
            Check(EncodeSession(longer).empty(), L"sessions.encode.queryover");
            SessionState titled;
            titled.selection.savedTitle = std::wstring(MaxSessionSavedTitleChars + 1u, L't');
            Check(EncodeSession(titled).empty(), L"sessions.encode.titleover");
            SessionState wide;
            wide.query = std::wstring(1000u, L'图');
            Check(EncodeSession(wide).empty(), L"sessions.encode.toobig");
        }

        // The reader accepts only what the writer produces.  Each line below is a value another
        // writer, a hand edit, or a truncated setting could plausibly have produced, and each one
        // has to be refused whole with the caller's session left exactly as it was.
        Check(refused(L""), L"sessions.decode.empty");
        Check(refused(std::wstring(MaxSessionEncodedChars + 1u, L'a').c_str()),
            L"sessions.decode.over");
        Check(refused(L"v2|a||0|0|0|0|"), L"sessions.decode.magic");
        Check(refused(L"v1|a||0|0|0|0"), L"sessions.decode.shortfields");
        Check(refused(L"v1|a||0|0|0|0||"), L"sessions.decode.longfields");
        Check(refused((L"v1|a||0|0|0|0|" + std::wstring(200u, L'|')).c_str()),
            L"sessions.decode.manysplits");
        Check(refused(L"v1|^41||0|0|0|0|"), L"sessions.decode.shorthex");
        Check(refused(L"v1|^ZZZZ||0|0|0|0|"), L"sessions.decode.badhex");
        Check(refused(L"v1|^4||0|0|0|0|"), L"sessions.decode.truncescape");
        Check(refused(L"v1|a||4|0|0|0|"), L"sessions.decode.viewenum");
        Check(refused(L"v1|a||x|0|0|0|"), L"sessions.decode.viewtext");
        Check(refused(L"v1|a||0|4|0|0|"), L"sessions.decode.sortenum");
        Check(refused(L"v1|a||0|0|0|2|"), L"sessions.decode.pin");
        Check(refused(L"v1|a||0|0|abc|0|"), L"sessions.decode.idtext");
        Check(refused(L"v1|a||0|0|-|0|"), L"sessions.decode.iddash");
        Check(refused(L"v1|a||0|0|+5|0|"), L"sessions.decode.idplus");
        Check(refused(L"v1|a||0|0|99999999999999999999|0|"), L"sessions.decode.idhuge");
        Check(refused(L"v1|a||0|0|9223372036854775808|0|"), L"sessions.decode.idabove");
        Check(refused(L"v1|a|nonsense|0|0|0|0|"), L"sessions.decode.filterstext");
        Check(refused(
            (std::wstring(L"v1|") + std::wstring(2100u, L'a') + L"||0|0|0|0|").c_str()),
            L"sessions.decode.queryover");
        Check(refused((std::wstring(L"v1|a||0|0|0|0|") + std::wstring(70u, L't')).c_str()),
            L"sessions.decode.titleover");
        // A lone surrogate would survive the settings round trip and only fail at the UTF-8 gate,
        // which is a tab with a keyword it cannot search for.  Pairs are ordinary text.
        Check(refused(L"v1|^D800||0|0|0|0|"), L"sessions.decode.surrogate");
        Check(refused(L"v1|^DC00||0|0|0|0|"), L"sessions.decode.lowlone");
        Check(refused(L"v1|a^D800b||0|0|0|0|"), L"sessions.decode.midlone");

        {
            SessionState back;
            Check(DecodeSession(L"v1|^D83D^DE00||0|0|0|0|", back), L"sessions.decode.pair");
            CheckEq(back.query, L"\U0001F600", L"sessions.decode.pairtext");
            Check(DecodeSession(L"v1|^00e6||0|0|0|0|", back) && back.query == L"\u00e6",
                L"sessions.decode.lowerhex");
            Check(DecodeSession(L"v1|a||0|0|-9223372036854775808|0|", back)
                && back.selectedId == (std::numeric_limits<std::int64_t>::min)(),
                L"sessions.decode.minid");
            Check(DecodeSession(L"v1|q||0|0|0|0|", back) && back.steps.empty()
                && back.query == L"q", L"sessions.decode.blankfilter");
            Check(DecodeSession(L"v1|||0|0|0|0|", back) && back.query.empty()
                && !back.pinned, L"sessions.decode.minimal");
        }
    }

    // doc 57.2: the details table model.  Seven bounded columns, a remembered layout codec, the
    // three edits the columns menu makes, and the packed Tag every menu row carries.  All of it is
    // pure presentation-side logic, so every bound the doc states gets an assertion here instead of
    // being inferred from a window (AGENTS.md 6, 25, 43).
    void RunDetails()
    {
        auto slotOf = [](std::vector<DetailsColumnView> const& layout, DetailsColumn const column)
            -> std::size_t
        {
            const auto slot = DetailsColumnSlot(layout, column);
            return slot ? static_cast<std::size_t>(*slot) : static_cast<std::size_t>(-1);
        };
        auto widthOf = [](std::vector<DetailsColumnView> const& layout, DetailsColumn const column)
            -> std::size_t
        {
            for (DetailsColumnView const& entry : layout) {
                if (entry.column == column) {
                    return static_cast<std::size_t>(entry.width);
                }
            }
            return static_cast<std::size_t>(-1);
        };
        auto visibleCount = [](std::vector<DetailsColumnView> const& layout) -> std::size_t
        {
            std::size_t count = 0;
            for (DetailsColumnView const& entry : layout) {
                if (entry.visible) {
                    ++count;
                }
            }
            return count;
        };
        // A whole layout as one line, so a round trip reports the first difference in the log rather
        // than passing on one label out of a seven-entry loop.
        auto signature = [](std::vector<DetailsColumnView> const& layout) -> std::wstring
        {
            std::wstring text;
            for (DetailsColumnView const& entry : layout) {
                text += std::to_wstring(static_cast<std::uint32_t>(entry.column));
                text += L":";
                text += std::to_wstring(entry.width);
                text += entry.visible ? L"1" : L"0";
                text += L";";
            }
            return text;
        };
        auto setWidth = [](std::vector<DetailsColumnView>& layout, DetailsColumn const column,
            std::uint32_t const width)
        {
            for (DetailsColumnView& entry : layout) {
                if (entry.column == column) {
                    // Assignment rather than ResizeDetailsColumn: these cases need a width the menu
                    // cannot produce, which is how a value from another build arrives.
                    entry.width = width;
                }
            }
        };
        // Enum order, which is deliberately not the order the table starts in.
        const DetailsColumn every[MaxDetailsColumns] = {
            DetailsColumn::Name, DetailsColumn::Kind, DetailsColumn::Path, DetailsColumn::Modified,
            DetailsColumn::Size, DetailsColumn::Source, DetailsColumn::Duplicates };
        const std::uint32_t defaultWidths[MaxDetailsColumns] = {
            260u, 88u, 360u, 140u, 96u, 148u, 72u };
        wchar_t const* const columnLabels[MaxDetailsColumns] = {
            L"\u540d\u79f0", L"\u7c7b\u578b", L"\u8def\u5f84", L"\u4fee\u6539\u65f6\u95f4", L"\u5927\u5c0f", L"\u6765\u6e90", L"\u91cd\u590d" };
        // Only Name, Modified and Size have an order the GUI computes over a batch.
        const bool sortable[MaxDetailsColumns] = { true, false, false, true, true, false, false };
        const std::uint32_t sortTargets[MaxDetailsColumns] = {
            static_cast<std::uint32_t>(SortMode::Name), 0u, 0u,
            static_cast<std::uint32_t>(SortMode::Modified),
            static_cast<std::uint32_t>(SortMode::Size), 0u, 0u };
        const auto fresh = [] { return DefaultDetailsLayout(); };
        // A layout with one column, for the edits that must refuse a column they do not contain.
        std::vector<DetailsColumnView> lonely{ DetailsColumnView{ DetailsColumn::Kind, 88u, true } };

        // ---- the bounds themselves ---------------------------------------------------
        CheckCount(MaxDetailsColumns, 7u, L"details.columns");
        CheckCount(MaxDetailsColumnCommands, 7u, L"details.commands");
        CheckCount(MinDetailsColumnWidth, 48u, L"details.minwidth");
        CheckCount(MaxDetailsColumnWidth, 640u, L"details.maxwidth");
        CheckCount(MaxDetailsLayoutChars, 256u, L"details.layoutchars");
        // One click is five pixels, which is also exactly what holding a menu row repeats: the step
        // belongs to the model, the repeat belongs to whoever holds the mouse.
        CheckCount(DetailsColumnWidthStep, 5u, L"details.step");
        // Narrowing subtracts a step only after proving the width is above the floor, which is safe
        // for exactly as long as the floor is larger than one step.
        Check(MinDetailsColumnWidth > DetailsColumnWidthStep, L"details.stepfitsfloor");

        // ---- one pass over the seven columns -----------------------------------------
        for (std::size_t index = 0; index < MaxDetailsColumns; ++index) {
            const std::wstring tag = std::to_wstring(index);
            const DetailsColumn column = every[index];
            DetailsColumn mapped = DetailsColumn::Source;
            Check(DetailsColumnFromIndex(static_cast<std::uint32_t>(index), mapped)
                && mapped == column, (L"details.index" + tag).c_str());
            Check(DetailsColumnIsIdentity(column) == (index == 0u),
                (L"details.identity" + tag).c_str());
            CheckEq(DetailsColumnLabel(column), columnLabels[index],
                (L"details.label" + tag).c_str());
            CheckCount(DetailsColumnDefaultWidth(column), defaultWidths[index],
                (L"details.defaultwidth" + tag).c_str());
            const auto sort = DetailsColumnSort(column);
            Check(sort.has_value() == sortable[index], (L"details.sortable" + tag).c_str());
            Check(!sort.has_value() || static_cast<std::uint32_t>(*sort) == sortTargets[index],
                (L"details.sortmode" + tag).c_str());
        }
        { // the index a menu Tag or a saved layout carries stops at the seventh column
            DetailsColumn column = DetailsColumn::Name;
            Check(!DetailsColumnFromIndex(7u, column), L"details.index.firstabove");
            Check(!DetailsColumnFromIndex(8u, column), L"details.index.secondabove");
            Check(!DetailsColumnFromIndex(0xFFFFFFFFu, column), L"details.index.worst");
        }

        // ---- the layout the table starts in ------------------------------------------
        const std::vector<DetailsColumnView> start = fresh();
        const DetailsColumn order[MaxDetailsColumns] = { DetailsColumn::Name, DetailsColumn::Kind,
            DetailsColumn::Size, DetailsColumn::Modified, DetailsColumn::Source, DetailsColumn::Path,
            DetailsColumn::Duplicates };
        const bool orderVisible[MaxDetailsColumns] = { true, true, true, true, true, false, false };
        CheckCount(start.size(), 7u, L"details.default.size");
        for (std::size_t index = 0; index < MaxDetailsColumns; ++index) {
            const std::wstring tag = std::to_wstring(index);
            CheckCount(static_cast<std::uint32_t>(start[index].column),
                static_cast<std::uint32_t>(order[index]),
                (L"details.default.order" + tag).c_str());
            Check(start[index].visible == orderVisible[index],
                (L"details.default.visible" + tag).c_str());
            CheckCount(slotOf(start, order[index]), index, (L"details.default.slot" + tag).c_str());
            CheckCount(widthOf(start, order[index]),
                defaultWidths[static_cast<std::size_t>(order[index])],
                (L"details.default.width" + tag).c_str());
        }
        // The path is already under the title and a duplicate count of zero says nothing, so the
        // table opens at five columns and the other two wait to be turned on.
        CheckCount(visibleCount(start), 5u, L"details.default.visiblecount");
        Check(!DetailsColumnSlot(lonely, DetailsColumn::Name).has_value(), L"details.slot.absent");
        CheckCount(slotOf(lonely, DetailsColumn::Kind), 0u, L"details.slot.present");

        // ---- resize: one five pixel step per call, refused at both bounds ------------
        {
            std::vector<DetailsColumnView> layout = fresh();
            Check(ResizeDetailsColumn(layout, DetailsColumn::Name, true), L"details.widen");
            CheckCount(widthOf(layout, DetailsColumn::Name), 265u, L"details.widen.width");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Name, false), L"details.narrow");
            CheckCount(widthOf(layout, DetailsColumn::Name), 260u, L"details.narrow.width");
        }
        { // the identity column resizes like any other, even though it never moves or hides
            std::vector<DetailsColumnView> layout = fresh();
            Check(ResizeDetailsColumn(layout, DetailsColumn::Name, false), L"details.narrow.identity");
            CheckCount(widthOf(layout, DetailsColumn::Name), 255u, L"details.narrow.identitywidth");
        }
        { // the floor
            std::vector<DetailsColumnView> layout = fresh();
            setWidth(layout, DetailsColumn::Kind, 48u);
            Check(!ResizeDetailsColumn(layout, DetailsColumn::Kind, false), L"details.narrow.floor");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 48u, L"details.narrow.floorwidth");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Kind, true), L"details.widen.fromfloor");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 53u, L"details.widen.fromfloorwidth");
        }
        { // the ceiling, and the last step that clamps exactly onto it instead of past it
            std::vector<DetailsColumnView> layout = fresh();
            setWidth(layout, DetailsColumn::Kind, 640u);
            Check(!ResizeDetailsColumn(layout, DetailsColumn::Kind, true), L"details.widen.ceiling");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 640u, L"details.widen.ceilingwidth");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Kind, false),
                L"details.narrow.fromceiling");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 635u, L"details.narrow.fromceilingw");
            setWidth(layout, DetailsColumn::Kind, 638u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Kind, true), L"details.widen.clip");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 640u, L"details.widen.clipwidth");
        }
        { // a step that would undershoot the floor lands on it instead of below it
            std::vector<DetailsColumnView> layout = fresh();
            setWidth(layout, DetailsColumn::Kind, 49u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Kind, false), L"details.narrow.belowone");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 48u, L"details.narrow.belowonewidth");
            setWidth(layout, DetailsColumn::Size, 52u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Size, false), L"details.narrow.undershoot");
            CheckCount(widthOf(layout, DetailsColumn::Size), 48u, L"details.narrow.undershootwidth");
            setWidth(layout, DetailsColumn::Source, 53u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Source, false), L"details.narrow.exact");
            CheckCount(widthOf(layout, DetailsColumn::Source), 48u, L"details.narrow.exactwidth");
        }
        { // a width under the floor came from somewhere else, and the first nudge in either
          // direction repairs it rather than leaving a column nobody can read
            std::vector<DetailsColumnView> layout = fresh();
            setWidth(layout, DetailsColumn::Kind, 47u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Kind, false), L"details.repair.below");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 48u, L"details.repair.belowwidth");
            setWidth(layout, DetailsColumn::Size, 1u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Size, true), L"details.repair.one");
            CheckCount(widthOf(layout, DetailsColumn::Size), 48u, L"details.repair.onewidth");
            setWidth(layout, DetailsColumn::Source, 0u);
            Check(ResizeDetailsColumn(layout, DetailsColumn::Source, true), L"details.repair.zero");
            CheckCount(widthOf(layout, DetailsColumn::Source), 48u, L"details.repair.zerowidth");
        }
        { // a hidden column has no width a person can see, so nudging it changes nothing
            std::vector<DetailsColumnView> layout = fresh();
            Check(!ResizeDetailsColumn(layout, DetailsColumn::Path, true), L"details.resize.hidden");
            Check(!ResizeDetailsColumn(layout, DetailsColumn::Path, false),
                L"details.resize.hiddennarrow");
            CheckCount(widthOf(layout, DetailsColumn::Path), 360u, L"details.resize.hiddenwidth");
            Check(SetDetailsColumnVisible(layout, DetailsColumn::Path, true),
                L"details.show.forresize");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Path, true), L"details.resize.shown");
            CheckCount(widthOf(layout, DetailsColumn::Path), 365u, L"details.resize.shownwidth");
        }
        { Check(!ResizeDetailsColumn(lonely, DetailsColumn::Name, true), L"details.resize.absent"); }
        { // widening from the default to the ceiling takes exactly (640-260)/5 calls, which is what
          // makes a hold feel linear; the loop is capped so a regression cannot spin here
            std::vector<DetailsColumnView> layout = fresh();
            std::uint32_t calls = 0u;
            while (calls < 200u && ResizeDetailsColumn(layout, DetailsColumn::Name, true)) {
                ++calls;
            }
            CheckCount(calls, 76u, L"details.widen.calls");
            CheckCount(widthOf(layout, DetailsColumn::Name), 640u, L"details.widen.saturation");
        }
        { // narrowing counts down onto the floor too, including the final step that clamps
            std::vector<DetailsColumnView> layout = fresh();
            std::uint32_t calls = 0u;
            while (calls < 200u && ResizeDetailsColumn(layout, DetailsColumn::Name, false)) {
                ++calls;
            }
            CheckCount(calls, 43u, L"details.narrow.calls");
            CheckCount(widthOf(layout, DetailsColumn::Name), 48u, L"details.narrow.saturation");
        }

        // ---- move: the identity slot is a wall at both ends --------------------------
        {
            std::vector<DetailsColumnView> layout = fresh();
            Check(!MoveDetailsColumn(layout, DetailsColumn::Name, true), L"details.move.identityright");
            Check(!MoveDetailsColumn(layout, DetailsColumn::Name, false), L"details.move.identityleft");
            CheckCount(slotOf(layout, DetailsColumn::Name), 0u, L"details.move.identityslot");
        }
        { // a neighbour cannot take slot 0: the identity column would end up unfirst, and the next
          // start would quietly repair it, so the edit is refused where it happens
            std::vector<DetailsColumnView> layout = fresh();
            Check(!MoveDetailsColumn(layout, DetailsColumn::Kind, false), L"details.move.intoidentity");
            CheckCount(slotOf(layout, DetailsColumn::Kind), 1u, L"details.move.intoidentitykind");
            CheckCount(slotOf(layout, DetailsColumn::Size), 2u, L"details.move.intoidentitysize");
        }
        { // the same wall seen from the other side: one step left, then the floor
            std::vector<DetailsColumnView> layout = fresh();
            Check(MoveDetailsColumn(layout, DetailsColumn::Size, false), L"details.move.left");
            CheckCount(slotOf(layout, DetailsColumn::Size), 1u, L"details.move.leftslot");
            CheckCount(slotOf(layout, DetailsColumn::Kind), 2u, L"details.move.leftswap");
            Check(!MoveDetailsColumn(layout, DetailsColumn::Size, false), L"details.move.leftfloor");
            CheckCount(slotOf(layout, DetailsColumn::Size), 1u, L"details.move.leftfloorslot");
        }
        { // right, and back again
            std::vector<DetailsColumnView> layout = fresh();
            Check(MoveDetailsColumn(layout, DetailsColumn::Size, true), L"details.move.right");
            CheckCount(slotOf(layout, DetailsColumn::Size), 3u, L"details.move.rightslot");
            CheckCount(slotOf(layout, DetailsColumn::Modified), 2u, L"details.move.rightswap");
            Check(MoveDetailsColumn(layout, DetailsColumn::Size, false), L"details.move.back");
            CheckCount(slotOf(layout, DetailsColumn::Size), 2u, L"details.move.backslot");
        }
        { // the last slot has nothing after it
            std::vector<DetailsColumnView> layout = fresh();
            Check(!MoveDetailsColumn(layout, DetailsColumn::Duplicates, true),
                L"details.move.rightedge");
            Check(MoveDetailsColumn(layout, DetailsColumn::Path, true), L"details.move.toplast");
            CheckCount(slotOf(layout, DetailsColumn::Path), 6u, L"details.move.toplastslot");
            CheckCount(slotOf(layout, DetailsColumn::Duplicates), 5u, L"details.move.toplastswap");
        }
        { // hiding changes what renders, not what the person ordered, so a hidden column still moves
            std::vector<DetailsColumnView> layout = fresh();
            Check(SetDetailsColumnVisible(layout, DetailsColumn::Kind, false), L"details.move.hidefirst");
            Check(MoveDetailsColumn(layout, DetailsColumn::Kind, true), L"details.move.hidden");
            CheckCount(slotOf(layout, DetailsColumn::Kind), 2u, L"details.move.hiddenslot");
        }
        { Check(!MoveDetailsColumn(lonely, DetailsColumn::Name, true), L"details.move.absent"); }

        // ---- show and hide -----------------------------------------------------------
        { // the identity column stays on screen in both directions
            std::vector<DetailsColumnView> layout = fresh();
            Check(!SetDetailsColumnVisible(layout, DetailsColumn::Name, false),
                L"details.hide.identity");
            Check(!SetDetailsColumnVisible(layout, DetailsColumn::Name, true),
                L"details.show.identity");
            Check(slotOf(layout, DetailsColumn::Name) == 0u && layout[0].visible,
                L"details.hide.identitystill");
        }
        { // asking for the state a column already has is not an edit, so the window persists nothing
            std::vector<DetailsColumnView> layout = fresh();
            Check(!SetDetailsColumnVisible(layout, DetailsColumn::Path, false),
                L"details.hide.unchanged");
            Check(SetDetailsColumnVisible(layout, DetailsColumn::Path, true), L"details.show.path");
            Check(slotOf(layout, DetailsColumn::Path) == 5u && layout[5].visible,
                L"details.show.pathflag");
            Check(SetDetailsColumnVisible(layout, DetailsColumn::Path, false), L"details.hide.path");
            // Hiding keeps the slot the person ordered, so showing it again returns it to place.
            CheckCount(slotOf(layout, DetailsColumn::Path), 5u, L"details.hide.keepsslot");
            // Back to the five columns the table opens with: hiding returns the layout to the state
            // it had, so the count says as much.
            CheckCount(visibleCount(layout), 5u, L"details.hide.visiblecount");
        }
        {
            Check(!SetDetailsColumnVisible(lonely, DetailsColumn::Modified, true),
                L"details.show.absent");
        }

        // ---- the remembered layout: what Encode writes, Decode reads back unchanged ---
        const std::wstring defaultText = EncodeDetailsLayout(start);
        Check(!defaultText.empty(), L"details.encode.default");
        Check(defaultText.rfind(L"d1:", 0u) == 0u, L"details.encode.magic");
        // Seven columns of "id:width:flag" never come near the settings bound, so a longer value
        // came from somewhere else and is refused rather than stored.
        Check(defaultText.size() <= MaxDetailsLayoutChars, L"details.encode.bound");
        {
            std::vector<DetailsColumnView> back;
            Check(DecodeDetailsLayout(defaultText, back), L"details.decode.default");
            CheckCount(back.size(), 7u, L"details.decode.defaultsize");
            CheckEq(signature(back), signature(start).c_str(), L"details.roundtrip.default");
        }
        { // every edit the columns menu makes survives a save and a restart
            std::vector<DetailsColumnView> layout = fresh();
            Check(SetDetailsColumnVisible(layout, DetailsColumn::Path, true), L"details.edit.show");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Path, true), L"details.edit.widen");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Path, true), L"details.edit.widen2");
            Check(MoveDetailsColumn(layout, DetailsColumn::Size, false), L"details.edit.move");
            std::wstring const text = EncodeDetailsLayout(layout);
            Check(!text.empty(), L"details.encode.edited");
            Check(text != defaultText, L"details.encode.changed");
            std::vector<DetailsColumnView> back;
            Check(DecodeDetailsLayout(text, back), L"details.decode.edited");
            CheckEq(signature(back), signature(layout).c_str(), L"details.roundtrip.edited");
            CheckCount(widthOf(back, DetailsColumn::Path), 370u, L"details.roundtrip.pathwidth");
            CheckCount(slotOf(back, DetailsColumn::Size), 1u, L"details.roundtrip.movedslot");
        }
        { // Encode writes nothing at all for a layout the model cannot hand back, so a settings value
          // can never describe a table its own reader would refuse
            std::vector<DetailsColumnView> six = fresh();
            six.pop_back();
            Check(EncodeDetailsLayout(six).empty(), L"details.encode.sixcolumns");
            std::vector<DetailsColumnView> eight = fresh();
            eight.push_back(eight[0]);
            Check(EncodeDetailsLayout(eight).empty(), L"details.encode.eightcolumns");
            std::vector<DetailsColumnView> duplicate = fresh();
            duplicate[1].column = DetailsColumn::Name;
            Check(EncodeDetailsLayout(duplicate).empty(), L"details.encode.duplicate");
            std::vector<DetailsColumnView> unknown = fresh();
            unknown[1].column = static_cast<DetailsColumn>(7);
            Check(EncodeDetailsLayout(unknown).empty(), L"details.encode.unknownid");
            std::vector<DetailsColumnView> low = fresh();
            setWidth(low, DetailsColumn::Name, MinDetailsColumnWidth - 1u);
            Check(EncodeDetailsLayout(low).empty(), L"details.encode.belowfloor");
            std::vector<DetailsColumnView> high = fresh();
            setWidth(high, DetailsColumn::Name, MaxDetailsColumnWidth + 1u);
            Check(EncodeDetailsLayout(high).empty(), L"details.encode.aboveceiling");
        }
        // Decode refuses what Encode could not have written, and leaves the caller's layout exactly
        // as it found it when it does (repo rules 6.6, 20).
        auto refused = [&signature](wchar_t const* const text)
        {
            std::vector<DetailsColumnView> const before = DefaultDetailsLayout();
            std::vector<DetailsColumnView> layout = before;
            return !DecodeDetailsLayout(text, layout) && signature(layout) == signature(before);
        };
        Check(refused(L""), L"details.reject.empty");
        Check(refused(L"d1:"), L"details.reject.noentries");
        Check(refused(L"d2:0:260:1"), L"details.reject.magic");
        Check(refused(L"D1:0:260:1"), L"details.reject.casemagic");
        Check(refused(L"0:260:1"), L"details.reject.nomagic");
        Check(refused(L"d1:7:260:1"), L"details.reject.idabove");
        Check(refused(L"d1:255:260:1"), L"details.reject.idworst");
        Check(refused(L"d1::260:1"), L"details.reject.idempty");
        Check(refused(L"d1:-1:260:1"), L"details.reject.idnegative");
        Check(refused(L"d1:x:260:1"), L"details.reject.idtext");
        Check(refused(L"d1:00:260:1"), L"details.reject.idleadingzero");
        Check(refused(L"d1:0:0260:1"), L"details.reject.widthleadingzero");
        Check(refused(L"d1:0: 260:1"), L"details.reject.widthspace");
        Check(refused(L"d1:0:641:1"), L"details.reject.widthabove");
        Check(refused(L"d1:0:99999999999:1"), L"details.reject.widthlong");
        Check(refused(L"d1:0:260:2"), L"details.reject.flag");
        Check(refused(L"d1:0:260"), L"details.reject.flagmissing");
        Check(refused(L"d1:0:260:1;"), L"details.reject.trailing");
        Check(refused(L"d1:0:260:1,1:88:1"), L"details.reject.wrongseparator");
        Check(refused(L"d1:0:260:1;0:88:1"), L"details.reject.duplicate");
        Check(refused(L"d1:0:260:1;1:88:1;2:360:1;3:140:1;4:96:1;5:148:1;6:72:1;0:100:1"),
            L"details.reject.eighth");
        { // a value naming one column gets the other six back hidden, in canonical order
            std::vector<DetailsColumnView> layout;
            Check(DecodeDetailsLayout(L"d1:0:300:1", layout), L"details.accept.short");
            CheckCount(layout.size(), 7u, L"details.accept.shortsize");
            CheckCount(widthOf(layout, DetailsColumn::Name), 300u, L"details.accept.shortwidth");
            CheckCount(slotOf(layout, DetailsColumn::Duplicates), 6u, L"details.accept.shorttail");
            CheckCount(visibleCount(layout), 1u, L"details.accept.shortvisible");
        }
        { // a value that hid the identity column carries an order the person set, so the reader
          // repairs what renders instead of throwing that order away
            std::vector<DetailsColumnView> layout;
            Check(DecodeDetailsLayout(L"d1:0:260:0", layout), L"details.accept.hiddenidentity");
            Check(slotOf(layout, DetailsColumn::Name) == 0u && layout[0].visible,
                L"details.accept.hiddenidentityshown");
            CheckCount(visibleCount(layout), 1u, L"details.accept.hiddenidentitycount");
        }
        { // a value with the identity column out of slot 0 moves it back and leaves the neighbour
          // holding the slot it was given
            std::vector<DetailsColumnView> layout;
            Check(DecodeDetailsLayout(L"d1:1:88:1;0:260:1", layout), L"details.accept.swap");
            CheckCount(slotOf(layout, DetailsColumn::Name), 0u, L"details.accept.swapslot");
            CheckCount(slotOf(layout, DetailsColumn::Kind), 1u, L"details.accept.swapkind");
            CheckCount(widthOf(layout, DetailsColumn::Kind), 88u, L"details.accept.swapkindwidth");
            CheckCount(visibleCount(layout), 2u, L"details.accept.swapvisible");
        }
        { // a width under the floor still decodes: the intent is readable and the first resize mends
          // it, while Encode refuses the same width -- so a repaired column is only written back once
          // it is inside the bounds again
            std::vector<DetailsColumnView> layout;
            Check(DecodeDetailsLayout(L"d1:0:20:1", layout), L"details.accept.lowwidth");
            CheckCount(widthOf(layout, DetailsColumn::Name), 20u, L"details.accept.lowwidthvalue");
            Check(EncodeDetailsLayout(layout).empty(), L"details.accept.lowwidthencode");
            Check(ResizeDetailsColumn(layout, DetailsColumn::Name, true),
                L"details.accept.lowwidthrepair");
            CheckCount(widthOf(layout, DetailsColumn::Name), 48u, L"details.accept.lowwidthrepaired");
            Check(!EncodeDetailsLayout(layout).empty(), L"details.accept.lowwidthencodable");
            std::vector<DetailsColumnView> zero;
            Check(DecodeDetailsLayout(L"d1:0:0:1", zero), L"details.accept.zerowidth");
            CheckCount(widthOf(zero, DetailsColumn::Name), 0u, L"details.accept.zerowidthvalue");
        }
        { // the ceiling itself is legal on both sides of the codec
            std::vector<DetailsColumnView> layout;
            Check(DecodeDetailsLayout(L"d1:0:640:1;1:88:1", layout), L"details.accept.ceiling");
            CheckCount(widthOf(layout, DetailsColumn::Name), 640u, L"details.accept.ceilingwidth");
            std::wstring const text = EncodeDetailsLayout(layout);
            Check(!text.empty(), L"details.accept.ceilingencode");
            std::vector<DetailsColumnView> back;
            Check(DecodeDetailsLayout(text, back), L"details.accept.ceilingroundtrip");
            CheckEq(signature(back), signature(layout).c_str(), L"details.accept.ceilingsame");
        }

        // ---- the packed Tag one menu row carries -------------------------------------
        const DetailsColumnCommand ops[MaxDetailsColumnCommands] = {
            DetailsColumnCommand::Sort, DetailsColumnCommand::MoveLeft,
            DetailsColumnCommand::MoveRight, DetailsColumnCommand::Widen,
            DetailsColumnCommand::Narrow, DetailsColumnCommand::Show, DetailsColumnCommand::Hide };
        CheckCount(PackDetailsColumnCommand(DetailsColumn::Name, DetailsColumnCommand::Sort), 0u,
            L"details.pack.first");
        CheckCount(PackDetailsColumnCommand(DetailsColumn::Kind, DetailsColumnCommand::Hide),
            1u | (6u << 8), L"details.pack.formula");
        for (std::size_t columnIndex = 0; columnIndex < MaxDetailsColumns; ++columnIndex) {
            for (std::size_t opIndex = 0; opIndex < MaxDetailsColumnCommands; ++opIndex) {
                const std::wstring tag = std::to_wstring(columnIndex) + L"-" + std::to_wstring(opIndex);
                const DetailsColumn fromColumn = every[columnIndex];
                const DetailsColumnCommand fromOp = ops[opIndex];
                DetailsColumn column = DetailsColumn::Source;
                DetailsColumnCommand command = DetailsColumnCommand::Sort;
                Check(UnpackDetailsColumnCommand(
                        PackDetailsColumnCommand(fromColumn, fromOp), column, command)
                    && column == fromColumn && command == fromOp,
                    (L"details.roundtriptag" + tag).c_str());
            }
        }
        { // everything Pack could not have written is refused, so a Tag left over from another build
          // cannot reach the menu handler as a column or an edit that does not exist
            DetailsColumn column = DetailsColumn::Name;
            DetailsColumnCommand command = DetailsColumnCommand::Sort;
            Check(!UnpackDetailsColumnCommand(7u | (7u << 8), column, command), L"details.reject.tagid");
            Check(!UnpackDetailsColumnCommand(0u | (7u << 8), column, command), L"details.reject.tagop");
            Check(!UnpackDetailsColumnCommand(0xFFu, column, command), L"details.reject.tagidworst");
            Check(!UnpackDetailsColumnCommand(0xFFu << 8, column, command), L"details.reject.tagopworst");
            Check(!UnpackDetailsColumnCommand(0x00010000u, column, command), L"details.reject.taghigh");
            Check(!UnpackDetailsColumnCommand(0xFFFFFFFFu, column, command), L"details.reject.tagworst");
            DetailsColumn edge = DetailsColumn::Source;
            DetailsColumnCommand edgeOp = DetailsColumnCommand::Sort;
            Check(UnpackDetailsColumnCommand(
                    PackDetailsColumnCommand(DetailsColumn::Duplicates, DetailsColumnCommand::Hide),
                    edge, edgeOp)
                && edge == DetailsColumn::Duplicates && edgeOp == DetailsColumnCommand::Hide,
                L"details.pack.last");
        }

        // ---- the Source cell: the same root reading the REFINE facet uses ------------
        std::vector<RootInfo> roots;
        roots.push_back(RootInfo{ 1, L"C:\\Work", L"Work", true });
        roots.push_back(RootInfo{ 2, L"C:\\Work\\Repo", L"Repo", true });
        roots.push_back(RootInfo{ 3, L"C:\\Other", L"Other", false });
        roots.push_back(RootInfo{ 0, L"C:\\Zero", L"Zero", true });
        roots.push_back(RootInfo{ 4, L"C:\\Plain", L"", true });
        roots.push_back(RootInfo{ 5, L"C:\\Trim\\", L"Trim", true });
        CheckEq(DetailsSourceLabel(L"C:\\Work\\a.txt", roots), L"Work", L"details.source.work");
        CheckEq(DetailsSourceLabel(L"C:\\Work", roots), L"Work", L"details.source.exact");
        CheckEq(DetailsSourceLabel(L"C:\\Work\\Repo\\a.txt", roots), L"Repo",
            L"details.source.longest");
        CheckEq(DetailsSourceLabel(L"c:\\work\\A.TXT", roots), L"Work", L"details.source.case");
        CheckEq(DetailsSourceLabel(L"C:\\WorkX\\a.txt", roots), L"", L"details.source.prefix");
        CheckEq(DetailsSourceLabel(L"C:\\Other\\a.txt", roots), L"", L"details.source.disabled");
        CheckEq(DetailsSourceLabel(L"C:\\Zero\\a.txt", roots), L"", L"details.source.zeroid");
        CheckEq(DetailsSourceLabel(L"", roots), L"", L"details.source.emptypath");
        CheckEq(DetailsSourceLabel(L"C:\\Elsewhere\\a.txt", roots), L"", L"details.source.outside");
        CheckEq(DetailsSourceLabel(L"C:\\Plain\\a.txt", roots), L"C:\\Plain",
            L"details.source.nolabel");
        CheckEq(DetailsSourceLabel(L"C:\\Trim\\a.txt", roots), L"Trim", L"details.source.trailing");
        { // a row outside every root answers empty rather than failing, and so does no roots at all
            std::vector<RootInfo> const none;
            CheckEq(DetailsSourceLabel(L"C:\\Work\\a.txt", none), L"", L"details.source.noroots");
        }
        { // the scan is capped at 64 roots and the first longest match wins, so a deeper root sitting
          // past the cap cannot change what the column says
            std::vector<RootInfo> many;
            for (std::uint32_t index = 0u; index < 65u; ++index) {
                many.push_back(RootInfo{ static_cast<std::int64_t>(index) + 1, L"C:\\Work",
                    L"W" + std::to_wstring(index), true });
            }
            many.push_back(RootInfo{ 200, L"C:\\Work\\Repo", L"Repo", true });
            CheckEq(DetailsSourceLabel(L"C:\\Work\\Repo\\a.txt", many), L"W0",
                L"details.source.rootcap");
        }
        { // a label longer than the facet budget is clamped inside it, ellipsis included, so the
          // column can never outgrow the facet it is supposed to agree with
            std::vector<RootInfo> longRoot;
            longRoot.push_back(RootInfo{ 9, L"C:\\Long", std::wstring(120u, L'R'), true });
            std::wstring const label = DetailsSourceLabel(L"C:\\Long\\a.txt", longRoot);
            CheckCount(label.size(), MaxFacetLabelChars, L"details.source.clamplength");
            Check(!label.empty() && label[label.size() - 1u] == L'\u2026', L"details.source.ellipsis");
            CheckEq(label, (std::wstring(63u, L'R') + L'\u2026').c_str(),
                L"details.source.clamptext");
        }
    }

    void RunNoMatch()
    {
        // Doc 34: an empty answer has to say why.  The panel has exactly one trigger -- a final,
        // successful batch that carried no row for a query with something to search -- so every
        // other field of the rule gets its own hiding case, and a hidden view must switch both
        // affordances off so no button survives from the search before it.
        using omni::ipc::SearchFilters;

        // The one input shape that shows the panel: answered, idle, nothing matched, real query.
        auto const emptyAnswer = []()
        {
            NoMatchInput input;
            input.answered = true;
            input.queryHasToken = true;
            return input;
        };
        {
            NoMatchView const idle = EvaluateNoMatch(NoMatchInput{});
            Check(!idle.visible, L"nomatch.idle_is_hidden");
            Check(idle.hint == NoMatchHint::None, L"nomatch.idle_hint_is_none");
            Check(!idle.clearFiltersEnabled && !idle.relaxTimeEnabled,
                L"nomatch.idle_affordances_are_off");
        }
        {
            NoMatchView const view = EvaluateNoMatch(emptyAnswer());
            Check(view.visible, L"nomatch.empty_answer_shows_panel");
            Check(view.hint == NoMatchHint::NoMatch, L"nomatch.ready_index_says_no_match");
            Check(!view.clearFiltersEnabled && !view.relaxTimeEnabled,
                L"nomatch.no_active_filter_offers_nothing");
        }
        { // one hide reason at a time, then every reason at once
            NoMatchInput input{ emptyAnswer() };
            input.answered = false;
            Check(!EvaluateNoMatch(input).visible, L"nomatch.unanswered_is_hidden");
            input = emptyAnswer();
            input.busy = true;
            Check(!EvaluateNoMatch(input).visible, L"nomatch.busy_is_hidden");
            input = emptyAnswer();
            input.matchedCount = 1u;
            Check(!EvaluateNoMatch(input).visible, L"nomatch.single_match_is_hidden");
            input = emptyAnswer();
            input.matchedCount = (std::numeric_limits<std::size_t>::max)();
            Check(!EvaluateNoMatch(input).visible, L"nomatch.largest_count_is_hidden");
            input = emptyAnswer();
            input.queryHasToken = false;
            Check(!EvaluateNoMatch(input).visible, L"nomatch.blank_query_is_hidden");
            NoMatchInput every;
            every.matchedCount = 1u;
            every.queryHasToken = false;
            every.filtersActive = true;
            every.timeFilterActive = true;
            every.indexReady = false;
            NoMatchView const view = EvaluateNoMatch(every);
            Check(!view.visible, L"nomatch.every_hide_reason_together");
            Check(view.hint == NoMatchHint::None, L"nomatch.hidden_hint_is_none");
            Check(!view.clearFiltersEnabled && !view.relaxTimeEnabled,
                L"nomatch.hidden_never_keeps_enabled_affordances");
        }
        { // the hint splits on the one fact the user cannot see from the outside -- whether the
          // index has finished answering -- and the affordances ride along with either sentence
            NoMatchInput input{ emptyAnswer() };
            input.indexReady = false;
            NoMatchView const partial = EvaluateNoMatch(input);
            Check(partial.visible, L"nomatch.partial_index_shows_panel");
            Check(partial.hint == NoMatchHint::IndexIncomplete,
                L"nomatch.partial_index_explains_the_gap");

            input = emptyAnswer();
            input.filtersActive = true;
            NoMatchView const filtersOnly = EvaluateNoMatch(input);
            Check(filtersOnly.clearFiltersEnabled, L"nomatch.filters_enable_clearing");
            Check(!filtersOnly.relaxTimeEnabled, L"nomatch.filters_alone_leave_time_disabled");

            input = emptyAnswer();
            input.timeFilterActive = true;
            NoMatchView const timeOnly = EvaluateNoMatch(input);
            Check(!timeOnly.clearFiltersEnabled, L"nomatch.time_alone_leaves_clearing_disabled");
            Check(timeOnly.relaxTimeEnabled, L"nomatch.time_enables_relaxing");

            input = emptyAnswer();
            input.filtersActive = true;
            input.timeFilterActive = true;
            input.indexReady = false;
            NoMatchView const both = EvaluateNoMatch(input);
            Check(both.visible && both.clearFiltersEnabled && both.relaxTimeEnabled,
                L"nomatch.both_affordances_are_offered_together");
            Check(both.hint == NoMatchHint::IndexIncomplete,
                L"nomatch.affordances_do_not_change_the_hint");
        }
        { // the documented strings; a hint the model does not name renders no second line
            CheckEq(std::wstring{ NoMatchTitle() }, L"\u6ca1\u6709\u627e\u5230\u5339\u914d\u5185\u5bb9", L"nomatch.title_text");
            CheckEq(std::wstring{ NoMatchHintLabel(NoMatchHint::NoMatch) }, L"\u53ef\u4ee5\u5c1d\u8bd5\u6e05\u9664\u7b5b\u9009\u6216\u653e\u5bbd\u65f6\u95f4\u8303\u56f4",
                L"nomatch.hint_no_match_text");
            CheckEq(std::wstring{ NoMatchHintLabel(NoMatchHint::IndexIncomplete) }, L"\u5f53\u524d\u7d22\u5f15\u4ecd\u5728\u5b8c\u5584\uff0c\u6587\u6863\u5185\u5bb9/\u56fe\u7247\u7406\u89e3\u5c1a\u672a\u5168\u90e8\u5b8c\u6210",
                L"nomatch.hint_index_text");
            CheckEq(std::wstring{ NoMatchHintLabel(NoMatchHint::None) }, L"",
                L"nomatch.hint_none_is_empty");
            CheckEq(std::wstring{ NoMatchHintLabel(static_cast<NoMatchHint>(7u)) }, L"",
                L"nomatch.hint_unknown_value_is_empty");
        }
        { // TimeFilterIsActive: 0 on the lower end means "no bound", while an engaged upper end is
          // a bound even at 0 and at the largest timestamp the wire carries
            SearchFilters const open;
            Check(!TimeFilterIsActive(open), L"nomatch.time.open_range_is_inactive");
            SearchFilters zeroAfter{ open };
            zeroAfter.modifiedAfterMs = 0ull;
            Check(!TimeFilterIsActive(zeroAfter), L"nomatch.time.zero_after_is_inactive");
            SearchFilters oneAfter{ open };
            oneAfter.modifiedAfterMs = 1ull;
            Check(TimeFilterIsActive(oneAfter), L"nomatch.time.one_after_is_active");
            SearchFilters maxAfter{ open };
            maxAfter.modifiedAfterMs = (std::numeric_limits<std::uint64_t>::max)();
            Check(TimeFilterIsActive(maxAfter), L"nomatch.time.max_after_is_active");
            SearchFilters noBefore{ open };
            noBefore.modifiedBeforeMs = std::nullopt;
            Check(!TimeFilterIsActive(noBefore), L"nomatch.time.disengaged_before_is_inactive");
            SearchFilters zeroBefore{ open };
            zeroBefore.modifiedBeforeMs = 0ull;
            Check(TimeFilterIsActive(zeroBefore), L"nomatch.time.zero_before_is_active");
            SearchFilters maxBefore{ open };
            maxBefore.modifiedBeforeMs = (std::numeric_limits<std::uint64_t>::max)();
            Check(TimeFilterIsActive(maxBefore), L"nomatch.time.max_before_is_active");
            SearchFilters closed{ open };
            closed.modifiedAfterMs = 1ull;
            closed.modifiedBeforeMs = 2ull;
            Check(TimeFilterIsActive(closed), L"nomatch.time.closed_window_is_active");
        }
        { // FiltersAreActive: root id 0 is "any root" and narrows nothing; every other field
          // narrows the answer on its own, including one end of a time window
            SearchFilters const unused;
            Check(!FiltersAreActive(unused), L"nomatch.filters.no_field_is_inactive");
            SearchFilters extension{ unused };
            extension.extensions.push_back(L"md");
            Check(FiltersAreActive(extension), L"nomatch.filters.extension_is_active");
            Check(!TimeFilterIsActive(extension), L"nomatch.filters.extension_is_not_time");
            SearchFilters kind{ unused };
            kind.kinds.push_back(L"document");
            Check(FiltersAreActive(kind), L"nomatch.filters.kind_is_active");
            SearchFilters noRoot{ unused };
            noRoot.rootId = std::nullopt;
            Check(!FiltersAreActive(noRoot), L"nomatch.filters.disengaged_root_is_inactive");
            SearchFilters anyRoot{ unused };
            anyRoot.rootId = 0ull;
            Check(!FiltersAreActive(anyRoot), L"nomatch.filters.zero_root_is_inactive");
            SearchFilters oneRoot{ unused };
            oneRoot.rootId = 1ull;
            Check(FiltersAreActive(oneRoot), L"nomatch.filters.first_root_is_active");
            SearchFilters emptyPrefix{ unused };
            emptyPrefix.pathPrefix = L"";
            Check(!FiltersAreActive(emptyPrefix), L"nomatch.filters.empty_prefix_is_inactive");
            SearchFilters prefix{ unused };
            prefix.pathPrefix = L"C:\\Work";
            Check(FiltersAreActive(prefix), L"nomatch.filters.prefix_is_active");
            SearchFilters timeOnlyFilter{ unused };
            timeOnlyFilter.modifiedAfterMs = 1ull;
            Check(FiltersAreActive(timeOnlyFilter), L"nomatch.filters.time_makes_the_set_active");
            SearchFilters everything;
            everything.extensions.push_back(L"md");
            everything.kinds.push_back(L"image");
            everything.rootId = 7ull;
            everything.pathPrefix = L"C:\\Work";
            everything.modifiedAfterMs = 1ull;
            everything.modifiedBeforeMs = 2ull;
            Check(FiltersAreActive(everything), L"nomatch.filters.every_field_is_active");
            Check(TimeFilterIsActive(everything), L"nomatch.filters.every_field_is_time_too");
        }
        { // what the window actually hands the rule: a kind filter can be cleared and has no time
          // window to relax, while a time window is a filter too -- clearing everything clears it
            SearchFilters kindOnly;
            kindOnly.kinds.push_back(L"document");
            NoMatchInput input{ emptyAnswer() };
            input.filtersActive = FiltersAreActive(kindOnly);
            input.timeFilterActive = TimeFilterIsActive(kindOnly);
            NoMatchView const kindView = EvaluateNoMatch(input);
            Check(kindView.clearFiltersEnabled && !kindView.relaxTimeEnabled,
                L"nomatch.kind_filter_clears_only");

            SearchFilters windowOnly;
            windowOnly.modifiedBeforeMs = 1ull;
            input = emptyAnswer();
            input.filtersActive = FiltersAreActive(windowOnly);
            input.timeFilterActive = TimeFilterIsActive(windowOnly);
            NoMatchView const windowView = EvaluateNoMatch(input);
            Check(windowView.clearFiltersEnabled && windowView.relaxTimeEnabled,
                L"nomatch.time_window_relaxes_and_counts_as_a_filter");
        }
        { // queryHasToken is `!IsBlankQuery(query)`, and the documented query shape is
          // space-separated terms: a multi-word query is never the zero-query state, and input
          // that is only whitespace never gets told it found nothing
            wchar_t const* const multiword[] = { L"report notes", L"report   notes",
                L"  report notes  ", L"\u5b63\u5ea6 \u62a5\u544a", L"\U0001f4c1 \u62a5\u544a" };
            for (wchar_t const* query : multiword) {
                Check(!IsBlankQuery(query), L"nomatch.multiword_query_has_a_token");
                NoMatchInput input{ emptyAnswer() };
                input.queryHasToken = !IsBlankQuery(query);
                Check(EvaluateNoMatch(input).visible, L"nomatch.multiword_empty_answer_shows_panel");
            }
            Check(IsBlankQuery(L"   "), L"nomatch.spaces_only_has_no_token");
            NoMatchInput blank{ emptyAnswer() };
            blank.queryHasToken = !IsBlankQuery(L"   ");
            Check(!EvaluateNoMatch(blank).visible, L"nomatch.spaces_only_stays_silent");
        }
    }

    void RunGrouping()
    {
        // Doc 58: grouping is a presentation of the rows the query already returned.  The model has
        // to be exact about four things: which bucket a row belongs to, what a header is allowed to
        // claim (the count it can see, never a total it refused to ask for), how a collapsed group
        // hides rows without dropping them, and that the slot index the list shows translates back
        // to the row it renders.
        const std::int32_t shanghai = 480;

        // Local noon of a local calendar day: the day starts offset minutes west of UTC.
        auto const localNoon = [](std::int64_t const localDay, std::int32_t const offset)
        {
            return static_cast<std::uint64_t>(
                (localDay * 86400ll - offset * 60ll) * 1000ll + 43200000ll);
        };

        // Wednesday 2026-10-14 at 12:00 in Asia/Shanghai is local day 20740, and the Monday that
        // starts its week is local day 20738.  Every calendar expectation below is arithmetic on
        // those two numbers, so a wrong day-to-date conversion cannot pass.
        GroupContext clock;
        clock.nowMs = localNoon(20740, shanghai);
        clock.offsetMinutes = shanghai;
        auto const bucketOn = [&clock, &localNoon](std::int64_t const localDay)
        {
            return DateGroupBucket(localNoon(localDay, clock.offsetMinutes), clock);
        };

        {
            CheckEq(std::wstring(GroupModeLabel(GroupMode::None)),
                L"\u4e0d\u5206\u7ec4", L"grouping.none_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(GroupMode::Kind)),
                L"\u7c7b\u578b", L"grouping.kind_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(GroupMode::Date)),
                L"\u65f6\u95f4", L"grouping.date_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(GroupMode::Source)),
                L"\u6765\u6e90", L"grouping.source_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(GroupMode::ParentFolder)),
                L"\u4e0a\u7ea7\u6587\u4ef6\u5939", L"grouping.folder_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(GroupMode::ContentIdentity)),
                L"\u7248\u672c\u5bb6\u65cf", L"grouping.identity_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(GroupMode::Tag)),
                L"\u6807\u7b7e", L"grouping.tag_mode_is_labelled");
            CheckEq(std::wstring(GroupModeLabel(static_cast<GroupMode>(200u))),
                L"\u4e0d\u5206\u7ec4", L"grouping.undefined_mode_does_not_group");
        }
        {
            bool roundTrips = true;
            bool slotsMatch = true;
            bool tokensDiffer = true;
            for (std::uint32_t index = 0; index < GroupModeCount; ++index) {
                GroupMode const mode = GroupModeFromIndex(index);
                if (GroupModeIndex(mode) != index) {
                    slotsMatch = false;
                }
                if (GroupModeFromToken(GroupModeToken(mode)) != mode) {
                    roundTrips = false;
                }
                for (std::uint32_t other = 0; other < index; ++other) {
                    if (std::wstring(GroupModeToken(mode))
                        == GroupModeToken(GroupModeFromIndex(other))) {
                        tokensDiffer = false;
                    }
                }
            }
            Check(roundTrips, L"grouping.persisted_tokens_round_trip");
            Check(slotsMatch, L"grouping.combo_box_slots_round_trip");
            Check(tokensDiffer, L"grouping.tokens_are_distinct");
            Check(GroupModeCount == 7u, L"grouping.one_mode_per_documented_dimension_plus_none");
            Check(GroupModeFromToken(L"") == GroupMode::None,
                L"grouping.empty_token_does_not_group");
            Check(GroupModeFromToken(L"kindly") == GroupMode::None,
                L"grouping.unknown_token_does_not_group");
            Check(GroupModeFromIndex(GroupModeCount) == GroupMode::None,
                L"grouping.index_past_the_end_does_not_group");
            Check(GroupModeFromIndex(std::numeric_limits<std::uint32_t>::max())
                == GroupMode::None, L"grouping.largest_index_does_not_group");
        }
        {
            CheckEq(std::wstring(GroupDateBucketLabel(GroupDateToday)),
                L"\u4eca\u5929", L"grouping.today_bucket_is_labelled");
            CheckEq(std::wstring(GroupDateBucketLabel(GroupDateWeek)),
                L"\u672c\u5468", L"grouping.week_bucket_is_labelled");
            CheckEq(std::wstring(GroupDateBucketLabel(GroupDateMonth)),
                L"\u672c\u6708", L"grouping.month_bucket_is_labelled");
            CheckEq(std::wstring(GroupDateBucketLabel(GroupDateYear)),
                L"\u672c\u5e74", L"grouping.year_bucket_is_labelled");
            CheckEq(std::wstring(GroupDateBucketLabel(GroupDateEarlier)),
                L"\u66f4\u65e9", L"grouping.earlier_bucket_is_labelled");
            CheckEq(std::wstring(GroupDateBucketLabel(GroupDateUnknown)),
                L"\u65f6\u95f4\u672a\u77e5", L"grouping.unknown_bucket_is_labelled");
            Check(std::wstring(GroupDateBucketLabel(GroupDateCount)).empty(),
                L"grouping.undefined_bucket_has_no_label");
        }
        {
            Check(bucketOn(20740) == GroupDateToday, L"grouping.same_calendar_day_is_today");
            Check(bucketOn(20741) == GroupDateToday, L"grouping.skewed_clock_joins_today");
            Check(bucketOn(20739) == GroupDateWeek, L"grouping.yesterday_is_in_the_week");
            Check(bucketOn(20738) == GroupDateWeek, L"grouping.monday_starts_the_week");
            Check(bucketOn(20737) == GroupDateMonth, L"grouping.sunday_has_left_the_week");
            Check(bucketOn(20731) == GroupDateMonth, L"grouping.earlier_this_month_is_this_month");
            Check(bucketOn(20726) == GroupDateYear, L"grouping.last_month_falls_to_this_year");
            Check(bucketOn(20454) == GroupDateYear, L"grouping.january_is_in_this_year");
            Check(bucketOn(20453) == GroupDateEarlier, L"grouping.new_years_eve_is_earlier");
            // A leap day a week before a March clock only lands in the right bucket if the
            // day-to-date arithmetic counts February 29 at all.
            GroupContext leap;
            leap.nowMs = localNoon(19783, shanghai);
            leap.offsetMinutes = shanghai;
            Check(DateGroupBucket(localNoon(19778, shanghai), leap) == GroupDateYear,
                L"grouping.leap_day_is_in_this_year");
            Check(DateGroupBucket(localNoon(19782, shanghai), leap) == GroupDateWeek,
                L"grouping.leap_february_sits_in_the_week");
        }
        {
            Check(DateGroupBucket(std::nullopt, clock) == GroupDateUnknown,
                L"grouping.missing_timestamp_is_unknown");
            Check(DateGroupBucket(4107456000001ull, clock) == GroupDateUnknown,
                L"grouping.timestamp_past_the_ceiling_is_unknown");
            GroupContext brokenClock;
            brokenClock.nowMs = 4107456000001ull;
            brokenClock.offsetMinutes = shanghai;
            Check(DateGroupBucket(clock.nowMs, brokenClock) == GroupDateUnknown,
                L"grouping.an_unusable_clock_claims_no_calendar");
            // Both endpoints of a zone shift move together, so a bogus offset can only matter at a
            // day boundary: these two instants are 310 minutes apart and cross the boundary only if
            // the offset is clamped to a real zone instead of moving the calendar by 69 days.
            GroupContext bogus;
            bogus.nowMs = 1791906000000ull;
            bogus.offsetMinutes = 100000;
            Check(DateGroupBucket(1791887400000ull, bogus) == GroupDateToday,
                L"grouping.a_bogus_offset_is_clamped_to_a_real_zone");
            GroupContext clamped;
            clamped.nowMs = bogus.nowMs;
            clamped.offsetMinutes = 840;
            Check(DateGroupBucket(1791887400000ull, clamped) == GroupDateToday,
                L"grouping.the_clamped_zone_itself_is_consistent");
            GroupContext west;
            west.nowMs = 0ull;
            west.offsetMinutes = -100000;
            Check(DateGroupBucket(0ull, west) == GroupDateToday,
                L"grouping.a_bogus_west_offset_never_invents_a_bucket");
        }
        {
            GroupContext context;
            context.nowMs = clock.nowMs;
            context.offsetMinutes = clock.offsetMinutes;
            Check(!GroupKeyFor(MakeHit(L"file", L"a", L"C:\\a"), GroupMode::None, context).has_value(),
                L"grouping.no_mode_names_no_group");
            Check(!GroupKeyFor(MakeHit(L"file", L"a", L"C:\\a"),
                static_cast<GroupMode>(200u), context).has_value(),
                L"grouping.an_undefined_mode_names_no_group");

            auto dated = MakeHit(L"file", L"a.md", L"C:\\Work\\a.md");
            dated.indexedMtimeMs = clock.nowMs;
            auto const datedKey = GroupKeyFor(dated, GroupMode::Date, clock);
            Check(datedKey.has_value(), L"grouping.date_key_exists");
            CheckEq(datedKey->label, L"\u4eca\u5929", L"grouping.date_key_uses_the_calendar_bucket");
            CheckEq(datedKey->token, L"date:0", L"grouping.date_token_is_the_bucket_number");
            auto const undatedKey = GroupKeyFor(
                MakeHit(L"file", L"b.md", L"C:\\Work\\b.md"), GroupMode::Date, clock);
            CheckEq(undatedKey->label, L"\u65f6\u95f4\u672a\u77e5",
                L"grouping.date_key_without_a_timestamp_says_so");
            Check(undatedKey->token != datedKey->token,
                L"grouping.an_unknown_date_is_its_own_group");

            auto report = MakeHit(L"document", L"a.pdf", L"C:\\Work\\a.pdf");
            auto const sameKind = GroupKeyFor(
                MakeHit(L"document", L"b.pdf", L"C:\\Work\\b.pdf"), GroupMode::Kind, context);
            auto const imageKind = GroupKeyFor(
                MakeHit(L"image", L"c.png", L"C:\\c.png"), GroupMode::Kind, context);
            auto const blankKind = GroupKeyFor(MakeHit(L"", L"d", L"D:\\d"), GroupMode::Kind, context);
            Check(sameKind->token == GroupKeyFor(report, GroupMode::Kind, context)->token,
                L"grouping.the_same_kind_is_one_group");
            Check(imageKind->token != sameKind->token,
                L"grouping.a_different_kind_is_another_group");
            CheckEq(blankKind->label, L"\u672a\u77e5\u7c7b\u578b",
                L"grouping.a_row_without_a_kind_is_named");
            Check(blankKind->token != sameKind->token,
                L"grouping.an_unknown_kind_is_not_merged_with_a_real_one");
            auto const longA = GroupKeyFor(
                MakeHit(std::wstring(90u, L'a') + L"x", L"a", L"D:\\a"), GroupMode::Kind, context);
            auto const longB = GroupKeyFor(
                MakeHit(std::wstring(90u, L'a') + L"y", L"b", L"D:\\b"), GroupMode::Kind, context);
            Check(longA->label == longB->label,
                L"grouping.two_long_kinds_render_the_same_header");
            Check(longA->token != longB->token,
                L"grouping.two_long_kinds_are_not_merged_by_their_prefix");
            Check(longA->label.size() <= MaxFacetLabelChars,
                L"grouping.a_kind_header_respects_the_display_cap");
        }
        {
            std::vector<RootInfo> roots;
            roots.push_back(RootInfo{ 1, L"C:\\Work", L"Work", true });
            roots.push_back(RootInfo{ 2, L"C:\\Work\\Notes", L"Notes", true });
            roots.push_back(RootInfo{ 7, L"\\\\nas\\share", L"Work", true });
            GroupContext context;
            context.roots = roots;
            auto const notesKey = GroupKeyFor(
                MakeHit(L"file", L"a.md", L"C:\\Work\\Notes\\a.md"), GroupMode::Source, context);
            auto const workKey = GroupKeyFor(
                MakeHit(L"file", L"b.md", L"C:\\Work\\b.md"), GroupMode::Source, context);
            auto const outsideKey = GroupKeyFor(
                MakeHit(L"file", L"c.md", L"D:\\Else\\c.md"), GroupMode::Source, context);
            auto const nasKey = GroupKeyFor(
                MakeHit(L"file", L"d.md", L"\\\\nas\\share\\d.md"), GroupMode::Source, context);
            CheckEq(notesKey->label, L"Notes", L"grouping.source_header_is_the_root_label");
            CheckEq(notesKey->token, L"source:2", L"grouping.source_token_is_the_root_id");
            Check(notesKey->token != workKey->token,
                L"grouping.a_nested_root_is_its_own_group");
            CheckEq(outsideKey->label, L"\u672a\u77e5\u6765\u6e90",
                L"grouping.a_row_outside_every_root_is_named");
            CheckEq(outsideKey->token, L"source:0", L"grouping.an_unknown_root_has_one_token");
            Check(nasKey->label == workKey->label, L"grouping.two_roots_can_share_a_label");
            Check(nasKey->token != workKey->token,
                L"grouping.two_roots_with_one_label_stay_two_groups");
        }
        {
            GroupContext context;
            auto const parentOf = [&context](std::wstring const& path)
            {
                auto const key = GroupKeyFor(
                    MakeHit(L"file", L"x", path), GroupMode::ParentFolder, context);
                return key ? key->label : std::wstring{};
            };
            CheckEq(parentOf(L"C:\\Work\\Notes\\a.md"), L"C:\\Work\\Notes",
                L"grouping.parent_is_the_containing_directory");
            CheckEq(parentOf(L"C:\\b.md"), L"C:\\",
                L"grouping.a_drive_root_keeps_its_separator");
            CheckEq(parentOf(L"/c.md"), L"/", L"grouping.a_posix_root_keeps_its_separator");
            CheckEq(parentOf(L"d.md"), L"\u672a\u77e5\u4f4d\u7f6e",
                L"grouping.a_relative_name_has_no_parent");
            CheckEq(parentOf(L"C:\\Work\\\\e.md"), L"C:\\Work",
                L"grouping.repeated_separators_fold_into_one_boundary");
            CheckEq(parentOf(L"\\\\nas\\share\\f.md"), L"\\\\nas\\share",
                L"grouping.an_unc_parent_is_the_share");
            CheckEq(parentOf(L"\\\\g.md"), L"\\\\",
                L"grouping.a_leading_separator_run_is_a_parent");
            CheckEq(parentOf(L"\\\\"), L"\u672a\u77e5\u4f4d\u7f6e",
                L"grouping.a_path_of_nothing_but_separators_is_not_a_parent");
            auto const deepKey = GroupKeyFor(MakeHit(L"file", L"h.md",
                L"C:\\" + std::wstring(200u, L'd') + L"\\h.md"), GroupMode::ParentFolder, context);
            Check(deepKey->label.size() <= MaxFacetLabelChars,
                L"grouping.a_long_folder_header_is_clamped");
            Check(deepKey->token.size() > MaxFacetLabelChars,
                L"grouping.a_long_folder_token_keeps_the_whole_path");
        }
        {
            auto family = MakeHit(L"document", L"a.pdf", L"C:\\Work\\a.pdf");
            std::array<std::uint8_t, 32> token{};
            token[0] = 0xde;
            token[31] = 0x07;
            family.groupToken = token;
            auto twin = family;
            twin.name = L"b.pdf";
            twin.objectId = 9u;
            auto loneA = MakeHit(L"document", L"c.pdf", L"C:\\Work\\c.pdf");
            loneA.objectId = 11u;
            auto loneB = MakeHit(L"document", L"d.pdf", L"C:\\Work\\d.pdf");
            loneB.objectId = 12u;
            GroupContext context;
            auto const familyKey = GroupKeyFor(family, GroupMode::ContentIdentity, context);
            auto const twinKey = GroupKeyFor(twin, GroupMode::ContentIdentity, context);
            auto const loneAKey = GroupKeyFor(loneA, GroupMode::ContentIdentity, context);
            auto const loneBKey = GroupKeyFor(loneB, GroupMode::ContentIdentity, context);
            Check(familyKey->token == twinKey->token,
                L"grouping.a_version_family_shares_one_token");
            CheckEq(familyKey->label, L"\u7248\u672c\u5bb6\u65cf",
                L"grouping.a_version_family_is_labelled");
            Check(familyKey->token.size() == 73u,
                L"grouping.a_family_token_carries_the_whole_digest");
            Check(familyKey->token.rfind(L"identity:de00", 0) == 0u,
                L"grouping.a_family_token_is_hex");
            CheckEq(loneAKey->label, L"\u72ec\u7acb\u6587\u4ef6",
                L"grouping.a_row_without_a_family_is_its_own");
            Check(loneAKey->token != loneBKey->token,
                L"grouping.unrelated_rows_are_not_merged_into_one_family");
        }
        {
            GroupContext context;
            auto hit = MakeHit(L"file", L"a.md", L"C:\\Work\\a.md");
            auto const unreadKey = GroupKeyFor(hit, GroupMode::Tag, context);
            CheckEq(unreadKey->label, L"\u6807\u7b7e\u672a\u8bfb\u53d6",
                L"grouping.a_tag_that_was_never_read_says_so");
            CheckEq(unreadKey->token, L"tag:unread", L"grouping.an_unread_tag_has_one_token");
            Check(!RecordGroupTag(context, L"", L"x"), L"grouping.an_empty_path_is_refused");
            Check(RecordGroupTag(context, hit.path, L""), L"grouping.a_tag_reading_is_recorded");
            auto const bareKey = GroupKeyFor(hit, GroupMode::Tag, context);
            CheckEq(bareKey->label, L"\u672a\u6807\u8bb0",
                L"grouping.asked_and_untagged_is_not_the_same_as_never_asked");
            CheckEq(bareKey->token, L"tag:none", L"grouping.an_untagged_row_has_one_token");
            Check(bareKey->token != unreadKey->token,
                L"grouping.untagged_and_unread_are_two_groups");
            Check(RecordGroupTag(context, hit.path, L"\u5de5\u4f5c"),
                L"grouping.a_later_reading_replaces_the_earlier_one");
            CheckCount(context.tags.size(), 1u,
                L"grouping.a_repeated_path_replaces_rather_than_duplicates");
            auto const taggedKey = GroupKeyFor(hit, GroupMode::Tag, context);
            CheckEq(taggedKey->label, L"\u5de5\u4f5c", L"grouping.the_tag_itself_is_the_header");
            Check(taggedKey->token != bareKey->token,
                L"grouping.a_tagged_row_leaves_the_untagged_group");
            for (std::uint32_t index = 0; index < MaxGroupTagEntries; ++index) {
                RecordGroupTag(context,
                    L"C:\\Work\\extra" + std::to_wstring(index) + L".md", L"x");
            }
            CheckCount(context.tags.size(), MaxGroupTagEntries,
                L"grouping.the_tag_table_is_bounded");
            Check(!RecordGroupTag(context, L"C:\\Work\\one_more.md", L"y"),
                L"grouping.a_full_tag_table_refuses_another_entry");
        }
        {
            CheckEq(GroupCountLabel(0u, false), L"0", L"grouping.an_empty_group_counts_zero");
            CheckEq(GroupCountLabel(1u, false), L"1", L"grouping.one_row_counts_exactly");
            CheckEq(GroupCountLabel(19u, false), L"19",
                L"grouping.the_last_exact_count_is_exact");
            CheckEq(GroupCountLabel(19u, true), L"19+",
                L"grouping.a_cut_page_marks_an_exact_count_open");
            CheckEq(GroupCountLabel(20u, false), L"20+",
                L"grouping.twenty_rows_is_an_open_count");
            CheckEq(GroupCountLabel(99u, false), L"20+",
                L"grouping.a_page_before_the_next_step_is_still_open");
            CheckEq(GroupCountLabel(100u, false), L"100+",
                L"grouping.a_hundred_rows_is_the_larger_open_count");
            CheckEq(GroupCountLabel(std::numeric_limits<std::size_t>::max(), false), L"100+",
                L"grouping.the_largest_count_never_overflows_the_label");
        }
        {
            std::vector<std::wstring> collapsed;
            Check(!ToggleGroupCollapsed(collapsed, L""),
                L"grouping.an_empty_token_cannot_be_collapsed");
            Check(collapsed.empty(), L"grouping.a_refused_collapse_changes_nothing");
            Check(!GroupIsCollapsed(collapsed, L""), L"grouping.an_empty_token_is_never_collapsed");
            Check(ToggleGroupCollapsed(collapsed, L"kind:a"), L"grouping.a_header_can_be_collapsed");
            Check(GroupIsCollapsed(collapsed, L"kind:a"), L"grouping.the_collapse_is_read_back");
            Check(!GroupIsCollapsed(collapsed, L"kind:b"), L"grouping.another_group_stays_open");
            Check(ToggleGroupCollapsed(collapsed, L"kind:a"),
                L"grouping.the_same_header_opens_again");
            Check(collapsed.empty(), L"grouping.opening_a_group_forgets_the_token");
            for (std::uint32_t index = 0; index <= MaxCollapsedGroups; ++index) {
                ToggleGroupCollapsed(collapsed, L"t" + std::to_wstring(index));
            }
            CheckCount(collapsed.size(), MaxCollapsedGroups,
                L"grouping.the_collapse_state_is_bounded");
            Check(!GroupIsCollapsed(collapsed, L"t0"),
                L"grouping.a_full_collapse_state_forgets_the_oldest");
            Check(GroupIsCollapsed(collapsed, L"t" + std::to_wstring(MaxCollapsedGroups)),
                L"grouping.a_full_collapse_state_keeps_the_newest");
        }
        {
            GroupContext context;
            std::vector<std::wstring> empty;
            std::vector<SearchResult> none;
            auto const offEmpty = BuildGroupPlan(none, GroupMode::None, empty, context, false);
            CheckCount(offEmpty.slots.size(), 0u, L"grouping.no_grouping_and_no_rows_is_empty");
            std::vector<SearchResult> three{
                MakeHit(L"a", L"1", L"C:\\1"),
                MakeHit(L"b", L"2", L"C:\\2"),
                MakeHit(L"a", L"3", L"C:\\3"),
            };
            auto const flat = BuildGroupPlan(three, GroupMode::None, empty, context, false);
            CheckCount(flat.slots.size(), 3u, L"grouping.no_grouping_gives_one_slot_per_row");
            CheckCount(flat.hiddenRows.size(), 0u, L"grouping.no_grouping_hides_nothing");
            bool straight = true;
            for (std::size_t index = 0; index < flat.slots.size(); ++index) {
                if (flat.slots[index].header || flat.slots[index].row != index) {
                    straight = false;
                }
            }
            Check(straight, L"grouping.the_default_list_maps_slots_straight_to_rows");

            auto const plan = BuildGroupPlan(three, GroupMode::Kind, empty, context, false);
            CheckCount(plan.slots.size(), 5u, L"grouping.grouping_adds_one_header_per_group");
            Check(plan.slots[0].header && plan.slots[0].row == GroupHeaderSlotRow,
                L"grouping.a_header_names_no_row");
            CheckEq(plan.slots[0].label, L"a",
                L"grouping.the_first_header_is_the_first_rows_group");
            CheckEq(plan.slots[0].count, L"2", L"grouping.a_header_counts_the_rows_on_screen");
            Check(plan.slots[1].row == 0u && plan.slots[2].row == 2u,
                L"grouping.a_groups_rows_are_adjacent");
            CheckEq(plan.slots[3].label, L"b", L"grouping.the_second_header_follows_its_rows");
            Check(plan.slots[4].row == 1u, L"grouping.the_second_group_holds_its_own_row");
            CheckCount(plan.hiddenRows.size(), 0u, L"grouping.nothing_is_hidden_without_a_collapse");

            std::vector<SearchResult> interleaved{
                MakeHit(L"b", L"1", L"C:\\1"),
                MakeHit(L"a", L"2", L"C:\\2"),
                MakeHit(L"b", L"3", L"C:\\3"),
                MakeHit(L"a", L"4", L"C:\\4"),
            };
            auto const mixed = BuildGroupPlan(interleaved, GroupMode::Kind, empty, context, false);
            CheckEq(mixed.slots[0].label, L"b",
                L"grouping.groups_follow_the_answer_not_the_alphabet");
            CheckCount(mixed.slots.size(), 6u, L"grouping.every_row_keeps_a_slot");

            std::vector<std::wstring> folded;
            ToggleGroupCollapsed(folded, plan.slots[3].token);
            auto const hidden = BuildGroupPlan(three, GroupMode::Kind, folded, context, false);
            CheckCount(hidden.slots.size(), 4u,
                L"grouping.a_collapsed_group_gives_its_rows_no_slot");
            Check(hidden.slots[3].collapsed && hidden.slots[3].token == plan.slots[3].token,
                L"grouping.a_header_reports_its_own_collapse");
            CheckCount(hidden.hiddenRows.size(), 1u,
                L"grouping.a_collapsed_row_is_recorded_not_dropped");
            Check(hidden.hiddenRows[0] == 1u, L"grouping.the_hidden_row_is_the_right_row");

            auto const paged = BuildGroupPlan(three, GroupMode::Kind, empty, context, true);
            CheckEq(paged.slots[3].count, L"1+",
                L"grouping.a_cut_page_says_so_on_a_one_row_group");

            std::vector<SearchResult> many;
            for (std::uint32_t index = 0; index <= MaxGroupHeaders; ++index) {
                many.push_back(MakeHit(L"k" + std::to_wstring(index), L"n",
                    L"C:\\n" + std::to_wstring(index)));
            }
            auto const spilled = BuildGroupPlan(many, GroupMode::Kind, empty, context, false);
            CheckCount(spilled.slots.size(), MaxGroupHeaders * 2u + 2u,
                L"grouping.groups_past_the_cap_fold_instead_of_growing");
            Check(!spilled.slots.back().header
                && spilled.slots.back().row == many.size() - 1u,
                L"grouping.the_fold_still_gives_its_rows_a_slot");
            CheckEq(spilled.slots[spilled.slots.size() - 2u].label,
                L"\u5176\u4ed6\u5206\u7ec4", L"grouping.the_fold_is_named");
            CheckEq(spilled.slots[spilled.slots.size() - 2u].count, L"1",
                L"grouping.the_fold_counts_its_rows");

            auto const lost = BuildGroupPlan(
                three, static_cast<GroupMode>(200u), empty, context, false);
            CheckCount(lost.slots.size(), 4u, L"grouping.an_undefined_mode_keeps_every_row");
            CheckEq(lost.slots[0].label, L"\u5176\u4ed6\u5206\u7ec4",
                L"grouping.an_undefined_mode_folds_once");

            std::vector<SearchResult> twenty;
            for (std::uint32_t index = 0; index < 20u; ++index) {
                twenty.push_back(MakeHit(L"same", L"n", L"C:\\n" + std::to_wstring(index)));
            }
            auto const crowded = BuildGroupPlan(twenty, GroupMode::Kind, empty, context, false);
            CheckEq(crowded.slots[0].count, L"20+",
                L"grouping.a_full_group_reports_an_open_count");
            std::size_t bodies = 0;
            bool everyBodyIsARow = true;
            for (GroupSlot const& slot : crowded.slots) {
                if (!slot.header) {
                    ++bodies;
                    if (slot.row >= twenty.size()) {
                        everyBodyIsARow = false;
                    }
                }
            }
            Check(everyBodyIsARow, L"grouping.every_body_slot_points_at_a_real_row");
            CheckCount(bodies + crowded.hiddenRows.size(), twenty.size(),
                L"grouping.slots_and_hidden_rows_are_the_whole_page");
        }
        {
            // The list indexes slots and the rest of the window indexes rows, so these four
            // lookups are the only translation between the two.  A header has to answer "no row"
            // and a collapsed row has to answer "no slot", or the Inspector would follow whichever
            // row happened to slide into the place the user last looked at.
            GroupContext context;
            context.nowMs = localNoon(20740, shanghai);
            context.offsetMinutes = shanghai;
            std::vector<std::wstring> empty;
            std::vector<SearchResult> pages;
            pages.push_back(MakeHit(L"report", L"one", L"C:\\one.txt"));
            pages.push_back(MakeHit(L"picture", L"two", L"C:\\two.png"));
            pages.push_back(MakeHit(L"report", L"three", L"C:\\three.txt"));
            auto const flat = BuildGroupPlan(pages, GroupMode::None, empty, context, false);
            auto const rowOf = [](std::optional<std::size_t> const& value)
            {
                return value.has_value() ? *value : static_cast<std::size_t>(-1);
            };
            Check(rowOf(GroupSlotRow(flat, 2u)) == 2u,
                L"grouping.grouping_off_reads_a_slot_as_its_own_row");
            Check(!GroupSlotRow(flat, 3u).has_value(),
                L"grouping.a_slot_past_the_page_names_no_row");
            Check(rowOf(FirstGroupBodySlot(flat)) == 0u,
                L"grouping.an_ungrouped_page_starts_at_its_first_slot");
            Check(rowOf(GroupSlotForRow(flat, 1u)) == 1u,
                L"grouping.an_ungrouped_page_finds_its_row_where_it_stands");

            // Group order is first appearance, so the slots read: header report, row 0, row 2,
            // header picture, row 1.
            auto const grouped = BuildGroupPlan(pages, GroupMode::Kind, empty, context, false);
            Check(!GroupSlotRow(grouped, 0u).has_value(), L"grouping.a_header_names_no_row");
            Check(rowOf(GroupSlotRow(grouped, 1u)) == 0u,
                L"grouping.the_first_slot_below_a_header_is_the_first_row");
            Check(rowOf(GroupSlotRow(grouped, 4u)) == 1u,
                L"grouping.a_body_slot_answers_the_row_it_renders");
            Check(!GroupSlotRow(grouped, 5u).has_value(),
                L"grouping.a_slot_past_the_grouped_page_names_no_row");
            Check(rowOf(FirstGroupBodySlot(grouped)) == 1u,
                L"grouping.a_grouped_page_starts_below_its_first_header");
            Check(rowOf(GroupSlotForRow(grouped, 1u)) == 4u,
                L"grouping.a_row_is_found_where_the_groups_put_it");
            Check(!GroupSlotForRow(grouped, 9u).has_value(),
                L"grouping.a_row_that_is_not_on_the_page_has_no_slot");

            std::vector<std::wstring> folded;
            folded.push_back(grouped.slots[0].token);
            auto const hiddenPlan = BuildGroupPlan(pages, GroupMode::Kind, folded, context, false);
            Check(!GroupSlotForRow(hiddenPlan, 0u).has_value(),
                L"grouping.a_collapsed_row_has_no_slot_to_jump_to");
            Check(rowOf(FirstGroupBodySlot(hiddenPlan)) == 2u,
                L"grouping.a_collapsed_header_does_not_open_the_page");

            Check(rowOf(GroupStepOffHeader(grouped, 0u, GroupHeaderSlotRow)) == 1u,
                L"grouping.a_header_with_no_history_steps_down");
            Check(rowOf(GroupStepOffHeader(grouped, 3u, 2u)) == 4u,
                L"grouping.a_header_walked_into_from_above_steps_on_down");
            Check(rowOf(GroupStepOffHeader(grouped, 3u, 4u)) == 2u,
                L"grouping.a_header_walked_into_from_below_steps_back_up");
            Check(!GroupStepOffHeader(grouped, 0u, 1u).has_value(),
                L"grouping.walking_up_past_the_first_header_leaves_the_selection_alone");

            std::vector<std::wstring> allFolded;
            allFolded.push_back(grouped.slots[0].token);
            allFolded.push_back(grouped.slots[3].token);
            auto const sealed = BuildGroupPlan(pages, GroupMode::Kind, allFolded, context, false);
            Check(!FirstGroupBodySlot(sealed).has_value(),
                L"grouping.a_fully_collapsed_page_offers_no_row");
            Check(!GroupStepOffHeader(sealed, 0u, GroupHeaderSlotRow).has_value(),
                L"grouping.a_header_with_no_row_nearby_leaves_the_selection_alone");
            Check(!GroupStepOffHeader(sealed, 9u, 0u).has_value(),
                L"grouping.a_slot_past_a_collapsed_page_steps_nowhere");
        }
    }

    // Doc 66: the file-operation safety model.  Nothing but this probe executes those rules until
    // a person does the same thing in a window, so every refusal the model can produce appears
    // here, and the destructive paths are checked line by line: what the dialog would say, how
    // many objects it would name, and what still has to be typed before anything runs.
    void RunFileOperations()
    {
        auto const makeTarget = [](std::wstring name, std::wstring path, bool directory)
        {
            FileOperationTarget value;
            value.name = std::move(name);
            value.path = std::move(path);
            value.directory = directory;
            return value;
        };
        // 季度报告
        wchar_t const* const reportCjk = L"\x5b63\x5ea6\x62a5\x544a";

        // ---- what a name may be ------------------------------------------------------
        CheckCount(FileNameStemLength(L"notes.txt", false), 5u, L"fileops.stem_drops_the_extension");
        CheckCount(FileNameStemLength(L"report.final.docx", false), 12u,
            L"fileops.stem_keeps_an_inner_dot");
        CheckCount(FileNameStemLength(L"notes", false), 5u, L"fileops.stem_without_a_dot_is_whole");
        CheckCount(FileNameStemLength(L".gitignore", false), 10u,
            L"fileops.stem_keeps_a_leading_dot");
        CheckCount(FileNameStemLength(L"Work.v2", true), 7u, L"fileops.stem_keeps_a_directory_whole");

        std::vector<std::wstring> const siblings{ L"report.md", L"Notes.md",
            std::wstring{ reportCjk } + L".docx" };
        auto const reject = [&](std::wstring const& candidate, NameRejection expected,
            wchar_t const* label)
        {
            NameCheck const check = CheckFileName(candidate, L"report.md", siblings,
                L"report.md", NameRuleSet::Windows);
            Check(check.rejection == expected, label,
                L"rejection=" + std::to_wstring(static_cast<unsigned int>(check.rejection)));
            Check(!check.name.empty() == (expected == NameRejection::None),
                L"fileops.a_rejected_name_is_not_handed_back");
            Check(check.message.empty() == (expected == NameRejection::None),
                L"fileops.a_rejection_carries_a_sentence");
        };
        reject(L"  ", NameRejection::Empty, L"fileops.a_blank_name_is_empty");
        reject(std::wstring(300u, L'a'), NameRejection::TooLong, L"fileops.a_name_over_the_cap");
        reject(L"a/b.txt", NameRejection::PathSeparator, L"fileops.a_name_rejects_a_slash");
        reject(L"a\\b.txt", NameRejection::PathSeparator, L"fileops.a_name_rejects_a_back_slash");
        reject(L"a*b.txt", NameRejection::IllegalCharacter, L"fileops.a_name_rejects_a_wildcard");
        reject(std::wstring{ L"a" } + static_cast<wchar_t>(1) + L"b.txt",
            NameRejection::IllegalCharacter, L"fileops.a_name_rejects_a_control_character");
        reject(L"report.", NameRejection::TrailingDot, L"fileops.a_name_rejects_a_trailing_dot");
        reject(L"con", NameRejection::ReservedDevice, L"fileops.a_name_rejects_a_device_name");
        reject(L"CON.txt", NameRejection::ReservedDevice,
            L"fileops.a_name_rejects_a_device_with_an_extension");
        reject(L"report.md", NameRejection::Unchanged, L"fileops.a_name_that_changes_nothing");
        reject(L"notes.md", NameRejection::Collides, L"fileops.a_collision_ignores_case");
        reject(L"cone.txt", NameRejection::None, L"fileops.a_device_prefix_is_an_ordinary_name");

        {
            NameCheck const caseFix = CheckFileName(L"Report.md", L"report.md", siblings,
                L"report.md", NameRuleSet::Windows);
            Check(caseFix.Accepted(), L"fileops.a_case_fix_is_not_a_collision");
            CheckEq(caseFix.name, L"Report.md", L"fileops.a_typed_case_is_kept");
        }
        {
            NameCheck const cjk = CheckFileName(std::wstring{ L"  " } + reportCjk + L" v2  ",
                L"report.md", siblings, L"report.md", NameRuleSet::Windows);
            Check(cjk.Accepted(), L"fileops.a_chinese_name_survives_the_check");
            Check(cjk.name == std::wstring{ reportCjk } + L" v2",
                L"fileops.a_name_is_trimmed_not_folded");
        }
        {
            // POSIX: the two characters that never appear, and nothing else of the Windows list.
            Check(CheckFileName(L"nul", L"report.md", {}, L"", NameRuleSet::Posix).Accepted(),
                L"fileops.posix_allows_a_windows_device_name");
            Check(CheckFileName(L"back\\slash.txt", L"report.md", {}, L"",
                NameRuleSet::Posix).Accepted(), L"fileops.posix_allows_a_back_slash");
            Check(CheckFileName(L"trailing.", L"report.md", {}, L"",
                NameRuleSet::Posix).Accepted(), L"fileops.posix_allows_a_trailing_dot");
            Check(CheckFileName(L"a/b", L"report.md", {}, L"", NameRuleSet::Posix).rejection
                == NameRejection::PathSeparator, L"fileops.posix_still_rejects_a_slash");
            Check(CheckFileName(L"notes.md", L"report.md", { L"Notes.md" }, L"",
                NameRuleSet::Posix).Accepted(), L"fileops.posix_names_are_case_sensitive");
        }
        {
            std::vector<std::wstring> many;
            many.reserve(MaxSiblingNames + 1u);
            for (std::size_t index = 0; index < MaxSiblingNames; ++index) {
                many.push_back(L"file-" + std::to_wstring(index));
            }
            many.push_back(L"Taken.md");
            Check(CheckFileName(L"taken.md", L"report.md", many, L"", NameRuleSet::Windows)
                .Accepted(), L"fileops.a_collision_past_the_sibling_cap_goes_unnoticed");
            many.erase(many.begin());
            Check(CheckFileName(L"taken.md", L"report.md", many, L"", NameRuleSet::Windows)
                .rejection == NameRejection::Collides,
                L"fileops.a_collision_inside_the_sibling_cap_is_caught");
        }

        // ---- an operation with nothing to act on -------------------------------------
        {
            FileOperationRequest const nothing;
            FileOperationPlan const plan = PlanFileOperation(nothing);
            Check(!plan.allowed && !plan.refusal.empty(),
                L"fileops.an_empty_selection_is_refused_with_a_sentence");
            CheckCount(plan.targetCount, 0u, L"fileops.a_refusal_counts_no_objects");
            Check(!PlanIsExecutable(plan), L"fileops.a_refusal_is_never_executable");
        }
        {
            FileOperationRequest flood;
            flood.operation = FileOperation::Recycle;
            for (std::size_t index = 0; index < MaxOperationTargets + 1u; ++index) {
                flood.targets.push_back(makeTarget(L"f.txt",
                    L"C:\\f" + std::to_wstring(index) + L".txt", false));
            }
            Check(!PlanFileOperation(flood).allowed, L"fileops.a_batch_over_the_cap_is_refused");
        }
        {
            FileOperationRequest nameless;
            nameless.targets.push_back(makeTarget(L"f.txt", L"", false));
            FileOperationPlan const plan = PlanFileOperation(nameless);
            Check(!plan.allowed && !plan.refusal.empty(),
                L"fileops.a_target_without_a_path_cannot_be_confirmed");
        }

        // ---- rename ------------------------------------------------------------------
        FileOperationRequest rename;
        rename.operation = FileOperation::Rename;
        rename.targets.push_back(makeTarget(L"report.md", L"C:\\notes\\report.md", false));
        rename.siblingNames = siblings;
        rename.siblingToKeep = L"report.md";
        rename.newName = std::wstring{ reportCjk } + L".md";
        {
            FileOperationPlan const plan = PlanFileOperation(rename);
            Check(plan.allowed && PlanIsExecutable(plan), L"fileops.a_rename_is_executable");
            Check(!plan.destructive && !plan.needsConfirmation,
                L"fileops.a_rename_does_not_need_a_dialog");
            CheckCount(plan.lines.size(), 2u, L"fileops.a_rename_shows_the_path_and_the_new_name");
            Check(plan.lines[0].find(L"C:\\notes\\report.md") != std::wstring::npos,
                L"fileops.a_rename_names_the_physical_path");
            Check(plan.lines[1].find(reportCjk) != std::wstring::npos,
                L"fileops.a_rename_shows_the_name_it_will_write");
            Check(plan.primaryLabel == plan.title, L"fileops.a_rename_label_carries_no_count");
        }
        {
            FileOperationRequest pair = rename;
            pair.targets.push_back(makeTarget(L"other.md", L"C:\\notes\\other.md", false));
            Check(!PlanFileOperation(pair).allowed, L"fileops.a_rename_touches_one_object");
            FileOperationRequest offline = rename;
            offline.sourceOffline = true;
            Check(!PlanFileOperation(offline).allowed, L"fileops.an_offline_source_cannot_rename");
            FileOperationRequest readOnly = rename;
            readOnly.sourceReadOnly = true;
            Check(!PlanFileOperation(readOnly).allowed, L"fileops.a_read_only_source_cannot_rename");
            FileOperationRequest illegal = rename;
            illegal.newName = L"a*b.md";
            FileOperationPlan const plan = PlanFileOperation(illegal);
            Check(!plan.allowed && !plan.refusal.empty(), L"fileops.a_bad_name_refuses_the_rename");
            Check(plan.refusal == CheckFileName(illegal.newName, L"report.md", siblings,
                L"report.md", NameRuleSet::Windows).message,
                L"fileops.a_rename_repeats_the_name_rule_it_refused");
        }

        // ---- copy --------------------------------------------------------------------
        FileOperationRequest copy;
        copy.operation = FileOperation::Copy;
        copy.targets.push_back(makeTarget(L"a.txt", L"C:\\src\\a.txt", false));
        {
            FileOperationPlan const plan = PlanFileOperation(copy);
            Check(plan.needsDestination && !plan.allowed && plan.refusal.empty(),
                L"fileops.a_copy_asks_for_a_folder_instead_of_refusing");
        }
        copy.destination = L"C:\\dst";
        {
            FileOperationPlan const plan = PlanFileOperation(copy);
            Check(plan.allowed && PlanIsExecutable(plan), L"fileops.a_copy_is_executable");
            Check(!plan.destructive && !plan.needsConfirmation,
                L"fileops.a_copy_destroys_nothing_so_it_does_not_confirm");
            CheckCount(plan.lines.size(), 2u, L"fileops.a_copy_lists_objects_and_folder");
            Check(plan.lines[1].find(L"C:\\dst") != std::wstring::npos,
                L"fileops.a_copy_names_the_destination");
            Check(plan.lines[0].find(L"a.txt") != std::wstring::npos,
                L"fileops.a_copy_names_the_object");
        }
        {
            FileOperationRequest offline = copy;
            offline.sourceOffline = true;
            Check(!PlanFileOperation(offline).allowed, L"fileops.an_offline_source_cannot_be_read");
            FileOperationRequest readOnlyTarget = copy;
            readOnlyTarget.destinationReadOnly = true;
            Check(!PlanFileOperation(readOnlyTarget).allowed,
                L"fileops.a_read_only_folder_cannot_be_copied_into");
            FileOperationRequest readOnlySource = copy;
            readOnlySource.sourceReadOnly = true;
            Check(PlanFileOperation(readOnlySource).allowed,
                L"fileops.a_read_only_source_still_copies");
        }
        {
            FileOperationRequest inside = copy;
            inside.targets.push_back(makeTarget(L"sub", L"C:\\src\\sub", true));
            inside.destination = L"C:\\src\\sub\\deep";
            Check(!PlanFileOperation(inside).allowed, L"fileops.a_folder_cannot_hold_itself");
        }

        // ---- move --------------------------------------------------------------------
        FileOperationRequest moveTo = copy;
        moveTo.operation = FileOperation::Move;
        {
            FileOperationPlan const plan = PlanFileOperation(moveTo);
            Check(plan.allowed && plan.needsConfirmation && !plan.destructive,
                L"fileops.a_move_is_confirmed_without_being_a_delete");
        }
        {
            FileOperationRequest sameFolder = moveTo;
            sameFolder.destination = L"C:\\src";
            Check(!PlanFileOperation(sameFolder).allowed,
                L"fileops.a_move_that_would_change_nothing_is_refused");
        }
        {
            FileOperationRequest mixed = moveTo;
            mixed.targets.push_back(makeTarget(L"b.txt", L"C:\\elsewhere\\b.txt", false));
            Check(PlanFileOperation(mixed).allowed,
                L"fileops.a_move_is_allowed_when_something_changes_folder");
            FileOperationRequest readOnlySource = mixed;
            readOnlySource.sourceReadOnly = true;
            Check(!PlanFileOperation(readOnlySource).allowed,
                L"fileops.a_read_only_source_cannot_be_moved_away");
        }
        {
            FileOperationRequest offline = moveTo;
            offline.sourceOffline = true;
            Check(!PlanFileOperation(offline).allowed, L"fileops.an_offline_source_cannot_move");
        }

        // ---- shortcut ----------------------------------------------------------------
        FileOperationRequest shortcut;
        shortcut.operation = FileOperation::Shortcut;
        shortcut.targets.push_back(makeTarget(L"a.txt", L"\\\\nas\\share\\a.txt", false));
        {
            Check(PlanFileOperation(shortcut).needsDestination,
                L"fileops.a_shortcut_asks_for_a_folder");
            shortcut.destination = L"C:\\Desktop";
            FileOperationRequest offline = shortcut;
            offline.sourceOffline = true;
            Check(PlanFileOperation(offline).allowed,
                L"fileops.an_offline_source_still_gets_a_shortcut");
            FileOperationPlan const plan = PlanFileOperation(shortcut);
            Check(plan.allowed && !plan.needsConfirmation,
                L"fileops.a_shortcut_needs_no_confirmation");
            FileOperationRequest readOnlyTarget = shortcut;
            readOnlyTarget.destinationReadOnly = true;
            Check(!PlanFileOperation(readOnlyTarget).allowed,
                L"fileops.a_read_only_folder_cannot_hold_a_shortcut");
        }
        {
            FileOperationRequest pair = shortcut;
            pair.targets.push_back(makeTarget(L"b.txt", L"C:\\b.txt", false));
            FileOperationPlan const plan = PlanFileOperation(pair);
            CheckCount(plan.targetCount, 2u, L"fileops.a_shortcut_batch_counts_its_objects");
            Check(plan.primaryLabel != plan.title, L"fileops.a_batch_label_carries_the_count");
        }

        // ---- delete ------------------------------------------------------------------
        {
            // A POSIX backslash belongs to the name, so two paths that differ only there are two
            // objects; on Windows the same two spellings are one object reaching the delete twice.
            FileOperationRequest pair;
            pair.operation = FileOperation::Recycle;
            pair.nameRules = NameRuleSet::Posix;
            pair.targets.push_back(makeTarget(L"c", L"/a/b\\c", false));
            pair.targets.push_back(makeTarget(L"c", L"/a/b/c", false));
            CheckCount(PlanFileOperation(pair).targetCount, 2u,
                L"fileops.posix_keeps_a_back_slash_out_of_the_path_folding");
            FileOperationRequest doubled = pair;
            doubled.nameRules = NameRuleSet::Windows;
            CheckCount(PlanFileOperation(doubled).targetCount, 1u,
                L"fileops.windows_folds_both_separators_onto_one_object");
        }
        {
            FileOperationRequest group;
            group.operation = FileOperation::Recycle;
            group.targets.push_back(makeTarget(L"a.pdf", L"C:\\one\\a.pdf", false));
            group.targets.push_back(makeTarget(L"a.pdf", L"C:\\two\\a.pdf", false));
            group.targets.push_back(makeTarget(L"a.pdf", L"C:\\ONE\\a.pdf", false));
            FileOperationPlan const plan = PlanFileOperation(group);
            CheckCount(plan.targetCount, 2u,
                L"fileops.a_duplicate_group_counts_a_physical_object_once");
            Check(plan.destructive && plan.needsConfirmation,
                L"fileops.a_delete_always_asks_first");
            CheckCount(plan.lines.size(), 3u,
                L"fileops.a_delete_names_every_object_then_says_what_happens");
            Check(plan.lines[0].find(L"C:\\one\\a.pdf") != std::wstring::npos
                && plan.lines[1].find(L"C:\\two\\a.pdf") != std::wstring::npos,
                L"fileops.a_delete_names_physical_paths");
            Check(PlanIsExecutable(plan), L"fileops.a_recycle_needs_nothing_typed");
            FileOperationRequest offline = group;
            offline.sourceOffline = true;
            Check(!PlanFileOperation(offline).allowed, L"fileops.an_offline_object_cannot_be_deleted");
            FileOperationRequest readOnly = group;
            readOnly.sourceReadOnly = true;
            Check(!PlanFileOperation(readOnly).allowed, L"fileops.a_read_only_object_cannot_be_deleted");
        }
        {
            FileOperationRequest flood;
            flood.operation = FileOperation::Recycle;
            for (std::size_t index = 0; index < MaxOperationLines + 1u; ++index) {
                flood.targets.push_back(makeTarget(L"f.txt",
                    L"C:\\f" + std::to_wstring(index) + L".txt", false));
            }
            FileOperationPlan const plan = PlanFileOperation(flood);
            Check(plan.truncated, L"fileops.an_over_long_list_is_cut_short");
            CheckCount(plan.lines.size(), MaxOperationLines + 2u,
                L"fileops.the_cut_says_how_many_are_missing");
            // 其余
            Check(plan.lines[MaxOperationLines].find(L"\x5176\x4f59") != std::wstring::npos
                && plan.lines[MaxOperationLines].find(L" 1 ") != std::wstring::npos,
                L"fileops.the_missing_line_is_the_count_sentence");
            // 回收站
            Check(plan.lines.back().find(L"\x56de\x6536\x7ad9") != std::wstring::npos,
                L"fileops.the_footer_says_where_the_objects_go");
        }
        {
            FileOperationRequest permanent;
            permanent.operation = FileOperation::Recycle;
            permanent.targets.push_back(makeTarget(L"a.pdf", L"C:\\one\\a.pdf", false));
            permanent.permanent = true;
            FileOperationPlan const blocked = PlanFileOperation(permanent);
            Check(blocked.allowed && blocked.requiresTypedPhrase,
                L"fileops.a_permanent_delete_demands_a_phrase");
            Check(!blocked.phraseSatisfied && !PlanIsExecutable(blocked),
                L"fileops.a_permanent_delete_is_never_the_default");
            permanent.typedPhrase = L"delete";
            Check(!PlanIsExecutable(PlanFileOperation(permanent)),
                L"fileops.the_wrong_phrase_keeps_the_delete_blocked");
            permanent.typedPhrase = std::wstring{ L"  " } + PermanentDeletePhrase() + L"  ";
            FileOperationPlan const opened = PlanFileOperation(permanent);
            Check(PlanIsExecutable(opened), L"fileops.the_right_phrase_opens_the_permanent_delete");
            CheckCount(opened.lines.size(), 2u,
                L"fileops.a_permanent_delete_still_names_the_object");
        }

        // ---- labels ------------------------------------------------------------------
        Check(!FileOperationTitle(FileOperation::Rename).empty(), L"fileops.rename_has_a_title");
        Check(!FileOperationTitle(FileOperation::Copy).empty(), L"fileops.copy_has_a_title");
        Check(!FileOperationTitle(FileOperation::Move).empty(), L"fileops.move_has_a_title");
        Check(!FileOperationTitle(FileOperation::Recycle).empty(), L"fileops.recycle_has_a_title");
        Check(!FileOperationTitle(FileOperation::Shortcut).empty(), L"fileops.shortcut_has_a_title");
        Check(FileOperationKeywords(FileOperation::Rename).find(L"rename") != std::wstring::npos,
            L"fileops.rename_is_findable_by_an_english_word");
        Check(FileOperationKeywords(FileOperation::Copy).find(L"copy") != std::wstring::npos,
            L"fileops.copy_is_findable_by_an_english_word");
        Check(FileOperationKeywords(FileOperation::Move).find(L"move") != std::wstring::npos,
            L"fileops.move_is_findable_by_an_english_word");
        Check(FileOperationKeywords(FileOperation::Recycle).find(L"trash") != std::wstring::npos,
            L"fileops.delete_is_findable_by_an_english_word");
        Check(FileOperationKeywords(FileOperation::Shortcut).find(L"link") != std::wstring::npos,
            L"fileops.shortcut_is_findable_by_an_english_word");
        Check(FileOperationLabel(FileOperation::Recycle, 1u)
            == FileOperationTitle(FileOperation::Recycle),
            L"fileops.a_single_delete_label_carries_no_count");
        Check(FileOperationLabel(FileOperation::Recycle, 3u).find(L'3') != std::wstring::npos,
            L"fileops.a_batch_delete_label_says_how_many");
        Check(FileOperationLabel(FileOperation::Copy, 3u)
            == FileOperationTitle(FileOperation::Copy),
            L"fileops.a_copy_label_defers_to_its_folder");
        // 永久删除
        CheckEq(std::wstring{ PermanentDeletePhrase() }, L"\x6c38\x4e45\x5220\x9664",
            L"fileops.the_permanent_phrase_is_named");
    }

    void RunHistory()
    {
        // The shapes real data takes: space-separated multi-word keywords and a Chinese path.
        wchar_t const* const twoTerms = L"\u5b63\u5ea6 \u62a5\u544a";
        wchar_t const* const reportLeaf = L"\u5b63\u5ea6\u62a5\u544a.docx";
        std::wstring const reportPath = L"C:\\work\\docs\\";
        std::wstring const reportFull = reportPath + reportLeaf;
        std::wstring const notesFull = L"C:\\work\\notes.md";
        std::uint64_t const now = 1760000000000ull;

        // ---- event kinds ---------------------------------------------------------------
        HistoryKind parsed = HistoryKind::Open;
        Check(HistoryKindFromCode(L'q', parsed) && parsed == HistoryKind::Query,
            L"history.a_query_code_round_trips");
        Check(HistoryKindFromCode(L'o', parsed) && parsed == HistoryKind::Open,
            L"history.an_open_code_round_trips");
        Check(HistoryKindFromCode(L'f', parsed) && parsed == HistoryKind::Favorite,
            L"history.a_favorite_code_round_trips");
        Check(HistoryKindFromCode(L'c', parsed) && parsed == HistoryKind::ResultChosen,
            L"history.a_chosen_code_round_trips");
        Check(HistoryKindFromCode(L'r', parsed) && parsed == HistoryKind::ReQuery,
            L"history.a_requery_code_round_trips");
        Check(!HistoryKindFromCode(L'z', parsed), L"history.an_unknown_code_is_refused");
        Check(HistoryKindCode(HistoryKind::ReQuery) == L'r' && !HistoryKindIsStorable(HistoryKind::ReQuery),
            L"history.a_requery_event_is_never_a_stored_record");
        Check(HistoryKindIsStorable(HistoryKind::Favorite), L"history.a_favorite_is_stored");

        // ---- what a record may hold ----------------------------------------------------
        Check(HistoryTextIsUsable(twoTerms), L"history.space_separated_keywords_are_usable");
        Check(HistoryTextIsUsable(reportFull), L"history.a_path_is_usable");
        Check(!HistoryTextIsUsable(std::wstring{}), L"history.empty_text_is_not_a_record");
        Check(!HistoryTextIsUsable(L"   "), L"history.spaces_are_the_zero_query_state");
        Check(!HistoryTextIsUsable(L"\u00a0\u3000"), L"history.unicode_blanks_are_no_record");
        Check(!HistoryTextIsUsable(L"report\u0009notes"), L"history.a_tab_is_refused");
        Check(!HistoryTextIsUsable(L"report\nnotes"), L"history.a_newline_is_refused");
        Check(!HistoryTextIsUsable(L"report\u007f"), L"history.a_delete_character_is_refused");
        Check(HistoryTextIsUsable(std::wstring(MaxHistoryTextChars, L'a')),
            L"history.the_maximum_text_is_usable");
        Check(!HistoryTextIsUsable(std::wstring(MaxHistoryTextChars + 1u, L'a')),
            L"history.one_character_more_than_the_maximum_is_refused");
        Check(!HistoryTextIsUsable(std::wstring(1, static_cast<wchar_t>(0xd83d))),
            L"history.an_unpaired_surrogate_is_refused");
        Check(HistoryTextIsUsable(std::wstring(L"a|b")), L"history.a_pipe_survives_in_keywords");

        auto const makeOne = [&](HistoryKind kind, std::wstring const& text,
            std::optional<std::uint64_t> modified = std::nullopt)
        {
            return MakeHistoryEntry(kind, text, now, modified);
        };
        std::optional<HistoryEntry> kept = makeOne(HistoryKind::Query, L"  report   notes  ");
        Check(static_cast<bool>(kept), L"history.a_padded_query_is_kept");
        Check(kept && kept->text == L"report   notes", L"history.padding_leaves_and_the_middle_stays");
        Check(kept && kept->uses == 1u && !kept->pinned, L"history.a_first_record_is_used_once");
        Check(!makeOne(HistoryKind::Query, L"   "), L"history.a_blank_query_is_dropped");
        std::optional<HistoryEntry> favorite = makeOne(HistoryKind::Favorite, reportFull);
        Check(favorite && favorite->pinned, L"history.a_favorite_starts_pinned");
        Check(!makeOne(HistoryKind::ReQuery, twoTerms), L"history.a_requery_is_not_constructed_directly");

        // ---- the two settings the feature owns ------------------------------------------
        Check(HistoryEnabledFromSetting(L""), L"history.an_unset_history_switch_is_on");
        Check(HistoryEnabledFromSetting(L"1"), L"history.an_explicit_switch_keeps_history_on");
        Check(!HistoryEnabledFromSetting(L"0"), L"history.the_switch_can_turn_history_off");
        Check(ParseHistoryRetentionDays(L"") == DefaultHistoryRetentionDays,
            L"history.an_unset_retention_uses_the_default");
        Check(ParseHistoryRetentionDays(L"ninety") == DefaultHistoryRetentionDays,
            L"history.a_words_retention_uses_the_default");
        Check(ParseHistoryRetentionDays(L"-5") == DefaultHistoryRetentionDays,
            L"history.a_negative_retention_falls_back_to_the_default");
        Check(ParseHistoryRetentionDays(L"0") == MinHistoryRetentionDays,
            L"history.a_zero_retention_clamps_to_the_floor");
        Check(ParseHistoryRetentionDays(L"1") == MinHistoryRetentionDays,
            L"history.the_smallest_retention_is_legal");
        Check(ParseHistoryRetentionDays(L"3650") == MaxHistoryRetentionDays,
            L"history.the_largest_retention_is_legal");
        Check(ParseHistoryRetentionDays(L"3651") == MaxHistoryRetentionDays,
            L"history.a_longer_retention_clamps_to_the_ceiling");
        Check(ParseHistoryRetentionDays(L"99999999999999999999999") == DefaultHistoryRetentionDays,
            L"history.an_unparseable_length_falls_back_instead_of_wrapping");

        // ---- how long ago that was ------------------------------------------------------
        // \u521a\u521a
        CheckEq(FormatHistoryAge(std::nullopt, now), L"\u65f6\u95f4\u672a\u77e5",
            L"history.no_timestamp_says_so");
        // \u521a\u521a
        CheckEq(FormatHistoryAge(now + HistoryDayMs, now), L"\u521a\u521a",
            L"history.a_future_timestamp_is_not_a_negative_age");
        CheckEq(FormatHistoryAge(now - 59000ull, now), L"\u521a\u521a",
            L"history.just_under_a_minute_is_just_now");
        // 1 \u5206\u949f\u524d
        CheckEq(FormatHistoryAge(now - HistoryMinuteMs, now), L"1 \u5206\u949f\u524d",
            L"history.one_minute_is_the_first_step");
        CheckEq(FormatHistoryAge(now - HistoryHourMs, now), L"1 \u5c0f\u65f6\u524d",
            L"history.one_hour_is_the_next_step");
        CheckEq(FormatHistoryAge(now - HistoryDayMs, now), L"1 \u5929\u524d",
            L"history.one_day_is_the_next_step");
        CheckEq(FormatHistoryAge(now - 30ull * HistoryDayMs, now), L"1 \u4e2a\u6708\u524d",
            L"history.thirty_days_become_a_month");
        CheckEq(FormatHistoryAge(now - 359ull * HistoryDayMs, now), L"11 \u4e2a\u6708\u524d",
            L"history.eleven_months_is_named");
        // 1 \u5e74\u4ee5\u4e0a
        CheckEq(FormatHistoryAge(now - 400ull * HistoryDayMs, now), L"1 \u5e74\u4ee5\u4e0a",
            L"history.anything_older_is_one_year_plus");
        CheckEq(FormatHistoryAge(0ull, std::numeric_limits<std::uint64_t>::max()),
            L"1 \u5e74\u4ee5\u4e0a", L"history.the_widest_interval_still_renders");

        // ---- what a row is called -------------------------------------------------------
        CheckEq(HistoryLabelFor(HistoryKind::Query, twoTerms), std::wstring{ twoTerms },
            L"history.a_query_row_shows_the_keywords");
        CheckEq(HistoryLabelFor(HistoryKind::Open, reportFull), std::wstring{ reportLeaf },
            L"history.a_path_row_shows_the_leaf");
        // \u62a5\u544a
        wchar_t const* const reportName = L"\u5b63\u5ea6\u62a5\u544a";
        CheckEq(HistoryLabelFor(HistoryKind::Open, std::wstring{ reportName }),
            std::wstring{ reportName }, L"history.a_directory_without_extension_keeps_its_name");
        CheckEq(HistoryLabelFor(HistoryKind::Open, std::wstring{ reportName } + L"\\"),
            std::wstring{ reportName }, L"history.a_trailing_separator_is_stripped_first");
        Check(HistoryLabelFor(HistoryKind::Open, L"\\").size() == 1u,
            L"history.a_root_renders_as_itself_not_as_nothing");
        std::wstring const deepLeaf = L"C:\\x\\" + std::wstring(300u, L'n');
        CheckCount(HistoryLabelFor(HistoryKind::Open, deepLeaf).size(), MaxHistoryLabelChars,
            L"history.an_over_long_leaf_is_clamped");
        Check(HistoryLabelFor(HistoryKind::Query, std::wstring{}).empty(),
            L"history.no_text_renders_as_no_label");

        // ---- the store ------------------------------------------------------------------
        {
            HistoryStore store;
            Check(store.Enabled() && store.Size() == 0u, L"history.a_fresh_store_is_on_and_empty");
            Check(store.Record(HistoryKind::Open, reportFull, now, now - HistoryDayMs),
                L"history.an_open_is_recorded");
            Check(store.Record(HistoryKind::Open, reportFull, now + 1000ull),
                L"history.seeing_it_again_is_accepted");
            CheckCount(store.Size(), 1u, L"history.the_same_object_is_remembered_once");
            CheckCount(store.Entries()[0].uses, 2u, L"history.seeing_it_again_counts_twice");
            Check(store.Entries()[0].lastUsedMs == now + 1000ull,
                L"history.the_freshest_use_wins");
            Check(static_cast<bool>(store.Entries()[0].modifiedMs),
                L"history.a_known_mtime_is_kept");
            Check(store.Record(HistoryKind::Open, reportFull, now + 2000ull),
                L"history.an_open_without_a_mtime_is_still_an_event");
            Check(store.Entries()[0].modifiedMs && *store.Entries()[0].modifiedMs == now - HistoryDayMs,
                L"history.a_missing_mtime_does_not_erase_the_known_one");
            Check(store.Record(HistoryKind::Open, reportFull, now + 3000ull, now - HistoryMinuteMs)
                && *store.Entries()[0].modifiedMs == now - HistoryMinuteMs,
                L"history.a_fresher_mtime_replaces_the_old_one");
            Check(store.Record(HistoryKind::ResultChosen, reportFull, now + 4000ull)
                && store.Size() == 2u,
                L"history.a_chosen_result_is_a_separate_observation");
            Check(store.Record(HistoryKind::Query, twoTerms, now + 5000ull),
                L"history.a_query_is_recorded");
            CheckCount(store.Size(), 3u, L"history.three_observations_are_three_records");
            Check(store.Record(HistoryKind::ReQuery, twoTerms, now + 6000ull)
                && store.Size() == 3u,
                L"history.a_requery_adds_no_record");
            bool querySeen{};
            for (HistoryEntry const& entry : store.Entries()) {
                if (entry.kind == HistoryKind::Query && entry.text == twoTerms) {
                    querySeen = entry.uses == 2u && entry.lastUsedMs == now + 6000ull;
                }
            }
            Check(querySeen, L"history.a_requery_counts_on_the_query_it_re_ran");
            Check(store.Record(HistoryKind::ReQuery, L"\u6570\u636e", now + 7000ull)
                && store.Size() == 4u,
                L"history.a_requery_of_an_unknown_query_becomes_one");
            Check(!store.Record(HistoryKind::Query, L"   ", now),
                L"history.a_blank_query_records_nothing");
            Check(!store.Record(HistoryKind::Query, std::wstring(MaxHistoryTextChars + 1u, L'q'), now),
                L"history.an_over_long_query_records_nothing");
            Check(store.Size() == 4u, L"history.refused_events_leave_the_store_alone");
        }
        {
            HistoryStore store;
            store.Record(HistoryKind::Query, twoTerms, now);
            store.SetEnabled(false);
            CheckCount(store.Size(), 0u, L"history.turning_history_off_forgets_everything");
            Check(!store.Record(HistoryKind::Query, twoTerms, now + 1000ull),
                L"history.a_disabled_store_records_nothing");
            Check(store.Encode() == std::wstring{ L"OREH1\nd90\n" },
                L"history.a_disabled_store_encodes_as_empty");
            store.SetEnabled(true);
            CheckCount(store.Size(), 0u, L"history.turning_history_back_on_does_not_resurrect_it");
        }
        {
            HistoryStore store;
            bool pinned = true;
            Check(!store.TogglePin(reportFull, pinned), L"history.an_unknown_object_cannot_be_pinned");
            Check(pinned, L"history.a_refused_pin_does_not_claim_a_state");
            Check(!store.TogglePin(L"  ", pinned), L"history.a_blank_object_cannot_be_pinned");
            store.Record(HistoryKind::Open, reportFull, now);
            store.Record(HistoryKind::ResultChosen, reportFull, now);
            Check(store.TogglePin(reportFull, pinned) && pinned, L"history.an_object_can_be_pinned");
            Check(pinned && store.IsPinned(reportFull), L"history.a_pinned_object_reports_pinned");
            std::size_t flagged{};
            for (HistoryEntry const& entry : store.Entries()) {
                if (entry.text == reportFull && entry.pinned) {
                    ++flagged;
                }
            }
            CheckCount(flagged, 2u, L"history.every_record_of_an_object_pins_together");
            Check(store.TogglePin(reportFull, pinned) && !pinned && !store.IsPinned(reportFull),
                L"history.a_pin_can_be_taken_back");
            store.Record(HistoryKind::Favorite, notesFull, now);
            Check(store.IsPinned(notesFull), L"history.a_favorite_is_pinned_from_the_start");
        }

        // ---- the record ceiling ---------------------------------------------------------
        {
            HistoryStore store;
            for (std::size_t index = 0; index < MaxHistoryRecords; ++index) {
                store.Record(HistoryKind::Open, L"C:\\p\\" + std::to_wstring(index) + L".txt",
                    now + static_cast<std::uint64_t>(index));
            }
            CheckCount(store.Size(), MaxHistoryRecords, L"history.the_record_cap_holds");
            std::wstring const oldest = store.Entries().back().text;
            bool flag = false;
            Check(store.TogglePin(oldest, flag) && flag, L"history.the_oldest_record_can_be_pinned");
            for (std::size_t index = 0; index < MaxHistoryRecords; ++index) {
                store.Record(HistoryKind::Open, L"C:\\q\\" + std::to_wstring(index) + L".txt",
                    now + 1000000ull + static_cast<std::uint64_t>(index));
            }
            CheckCount(store.Size(), MaxHistoryRecords, L"history.the_cap_holds_under_pressure");
            Check(store.IsPinned(oldest), L"history.a_pinned_record_survives_the_cap");
            Check(store.Entries().front().text.find(L"127") != std::wstring::npos,
                L"history.the_newest_record_is_the_one_kept");
        }

        // ---- the retention window -------------------------------------------------------
        {
            HistoryStore store;
            store.SetRetentionDays(0u);
            CheckCount(store.RetentionDays(), MinHistoryRetentionDays,
                L"history.a_zero_window_clamps_to_the_floor");
            store.SetRetentionDays(MaxHistoryRetentionDays + 1u);
            CheckCount(store.RetentionDays(), MaxHistoryRetentionDays,
                L"history.a_long_window_clamps_to_the_ceiling");
            store.SetRetentionDays(1u);
            store.Record(HistoryKind::Query, L"fresh", now);
            store.Record(HistoryKind::Query, L"boundary", now - HistoryDayMs);
            store.Record(HistoryKind::Query, L"stale", now - HistoryDayMs - 1ull);
            store.Record(HistoryKind::Query, L"future", now + HistoryDayMs);
            store.Record(HistoryKind::Query, L"keptpinned", now - 100ull * HistoryDayMs);
            bool flag = false;
            store.TogglePin(L"keptpinned", flag);
            store.Prune(now);
            CheckCount(store.Size(), 4u, L"history.retention_sweeps_exactly_the_stale_record");
            Check(store.IsPinned(L"keptpinned"), L"history.a_pinned_record_outlives_the_sweep");
            store.SetRetentionDays(MaxHistoryRetentionDays);
            store.Prune(now + 4000ull * HistoryDayMs);
            CheckCount(store.Size(), 1u, L"history.a_long_sweep_leaves_only_what_was_pinned");
            store.Clear();
            CheckCount(store.Size(), 0u, L"history.clearing_forgets_everything");
        }

        // ---- what goes to the settings plane and back ------------------------------------
        {
            HistoryStore store;
            Check(!store.Decode(std::wstring{}), L"history.no_payload_is_no_history");
            store.SetRetentionDays(7u);
            store.Record(HistoryKind::Query, twoTerms, now);
            store.Record(HistoryKind::Open, reportFull, now - HistoryDayMs, now - 2ull * HistoryDayMs);
            store.Record(HistoryKind::Favorite, notesFull, now - 3ull * HistoryDayMs);
            store.Record(HistoryKind::Query, twoTerms, now + HistoryMinuteMs);
            std::wstring const payload = store.Encode();
            HistoryStore restored;
            Check(restored.Decode(payload), L"history.a_written_store_reads_back");
            CheckCount(restored.Size(), store.Size(), L"history.the_record_count_survives");
            CheckCount(restored.RetentionDays(), 7u, L"history.the_window_survives_the_round_trip");
            Check(restored.Encode() == payload, L"history.the_round_trip_is_stable",
                L"before=[" + payload + L"] after=[" + restored.Encode() + L"]");
            bool countsKept = store.Size() == restored.Size();
            for (std::size_t index = 0; index < store.Size() && index < restored.Size(); ++index) {
                countsKept = countsKept
                    && restored.Entries()[index].uses == store.Entries()[index].uses
                    && restored.Entries()[index].lastUsedMs == store.Entries()[index].lastUsedMs
                    && restored.Entries()[index].modifiedMs == store.Entries()[index].modifiedMs;
            }
            Check(countsKept, L"history.the_counts_and_the_stamps_survive_the_round_trip");
            Check(restored.IsPinned(notesFull), L"history.a_pin_survives_the_round_trip");
            Check(restored.Record(HistoryKind::Query, twoTerms, now + 1ull),
                L"history.a_restored_store_keeps_recording");
            CheckCount(restored.Size(), store.Size(), L"history.a_restored_store_does_not_duplicate");
            {
                HistoryStore pipes;
                pipes.Record(HistoryKind::Query, L"a|b|c", now);
                std::wstring const pipePayload = pipes.Encode();
                HistoryStore back;
                Check(back.Decode(pipePayload) && back.Entries().front().text == L"a|b|c",
                    L"history.a_pipe_in_the_keywords_survives");
            }
            HistoryStore broken;
            Check(!broken.Decode(std::wstring{ L"NOTMINE\nd90\n" }), L"history.a_foreign_payload_is_refused");
            Check(!broken.Decode(payload.substr(0, payload.size() - 1ull)),
                L"history.a_truncated_payload_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|z|1|0|1|0|x\n" }),
                L"history.an_unknown_kind_code_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|r|1|0|1|0|x\n" }),
                L"history.a_stored_requery_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|0|0|1|0|x\n" }),
                L"history.a_use_count_of_zero_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|4294967296|0|1|0|x\n" }),
                L"history.a_use_count_beyond_the_field_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|2|1|0|x\n" }),
                L"history.an_ambiguous_pin_flag_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|1|0|   \n" }),
                L"history.a_blank_keyword_in_a_payload_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|1|0|x\nr|q|1|0|1|0|x\n" }),
                L"history.a_duplicated_record_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|1|0|x" }),
                L"history.a_record_without_a_terminator_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0\n" }),
                L"history.a_short_record_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\n" }), L"history.a_header_without_a_window_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|1|0|" }
                + std::wstring(MaxHistoryPayloadBytes, L'a')),
                L"history.an_over_budget_payload_is_refused");
            CheckCount(broken.Size(), 0u, L"history.a_refused_payload_leaves_nothing_behind");
            HistoryStore lenient;
            Check(lenient.Decode(std::wstring{ L"OREH1\ndninety\nr|q|1|0|1|0|x\n" }),
                L"history.an_unreadable_window_does_not_lose_the_records");
            CheckCount(lenient.RetentionDays(), DefaultHistoryRetentionDays,
                L"history.an_unreadable_window_falls_back_to_the_default");
            Check(lenient.Decode(std::wstring{ L"OREH1\nd0\nr|q|1|0|1|0|x\n" })
                && lenient.RetentionDays() == MinHistoryRetentionDays,
                L"history.a_tiny_window_is_clamped_not_trusted");
            Check(lenient.Decode(std::wstring{ L"OREH1\nd99999\nr|q|1|0|1|0|x\n" })
                && lenient.RetentionDays() == MaxHistoryRetentionDays,
                L"history.a_huge_window_is_clamped_not_trusted");
        }
        {
            // A store full of maximum-length paths cannot fit the budget; what has to hold is the
            // budget itself and the rule that the oldest records are the ones that drop off.
            HistoryStore store;
            std::wstring const longLeaf(MaxHistoryTextChars - 16u, L'p');
            for (std::size_t index = 0; index < MaxHistoryRecords; ++index) {
                store.Record(HistoryKind::Open,
                    L"C:\\" + std::to_wstring(index) + L"\\" + longLeaf, now + static_cast<std::uint64_t>(index));
            }
            CheckCount(store.Size(), MaxHistoryRecords, L"history.a_full_store_of_long_paths_is_held");
            std::wstring const payload = store.Encode();
            std::optional<std::size_t> const bytes = Utf8Length(payload);
            Check(bytes && *bytes <= MaxHistoryPayloadBytes, L"history.the_payload_respects_its_budget");
            HistoryStore restored;
            Check(restored.Decode(payload), L"history.a_tight_budget_still_reads_back");
            Check(restored.Size() < store.Size(), L"history.a_tight_budget_drops_the_oldest");
            Check(!restored.Entries().empty()
                && restored.Entries().front().text == store.Entries().front().text,
                L"history.a_tight_budget_keeps_the_newest");
        }

        // ---- the revisit projection --------------------------------------------------------
        {
            std::wstring const openTitle = L"\u6700\u8fd1\u6253\u5f00";
            std::wstring const modifiedTitle = L"\u6700\u8fd1\u4fee\u6539";
            std::wstring const hotTitle = L"\u5e38\u7528";
            std::wstring const pinnedTitle = L"\u5df2\u56fa\u5b9a";
            std::wstring const queryTitle = L"\u6700\u8fd1\u641c\u7d22";
            std::wstring const usedOnce = L"\u7528\u8fc7 4 \u6b21";
            std::vector<ContinueCandidate> const noResume;
            std::vector<HistoryEntry> const noEntries;
            auto const sectionAt = [](RevisitModel const& model,
                std::wstring const& title) -> RevisitSection const*
            {
                for (RevisitSection const& section : model.sections) {
                    if (section.title == title) {
                        return &section;
                    }
                }
                return nullptr;
            };
            auto const rowAt = [](RevisitSection const* section, std::size_t index) -> std::wstring
            {
                if (!section || index >= section->items.size()) {
                    return std::wstring{ L"<missing>" };
                }
                return section->items[index].text;
            };

            std::wstring const firstPath = L"C:\\work\\docs\\first.docx";
            std::wstring const secondPath = L"C:\\work\\second.xlsx";
            std::wstring const thirdPath = L"C:\\third.pdf";
            HistoryStore store;
            bool pinnedOut = false;
            store.Record(HistoryKind::Open, firstPath, now - 30ull * HistoryMinuteMs);
            store.Record(HistoryKind::Open, firstPath, now - 20ull * HistoryMinuteMs);
            store.Record(HistoryKind::Open, firstPath, now - 10ull * HistoryMinuteMs,
                now - 5ull * HistoryDayMs);
            store.Record(HistoryKind::ResultChosen, firstPath, now - 9ull * HistoryMinuteMs);
            store.Record(HistoryKind::Open, secondPath, now - HistoryHourMs,
                now - 3ull * HistoryDayMs);
            store.TogglePin(secondPath, pinnedOut);
            store.Record(HistoryKind::Favorite, thirdPath, now - 2ull * HistoryHourMs);
            store.Record(HistoryKind::Query, twoTerms, now - 5ull * HistoryMinuteMs);
            store.Record(HistoryKind::ReQuery, twoTerms, now - HistoryMinuteMs);
            store.Record(HistoryKind::Query, L"report notes", now - 3ull * HistoryMinuteMs);

            RevisitModel const model = BuildRevisit(store.Entries(), noResume, now, true);
            Check(!model.disabled, L"history.an_enabled_history_builds_a_revisit_surface");
            CheckCount(model.sections.size(), 5u, L"history.the_revisit_sections_are_five");
            bool ordered = model.sections.size() == 5u
                && model.sections[0].title == openTitle
                && model.sections[1].title == modifiedTitle
                && model.sections[2].title == hotTitle
                && model.sections[3].title == pinnedTitle
                && model.sections[4].title == queryTitle;
            Check(ordered, L"history.the_sections_arrive_in_the_documented_order");

            RevisitSection const* opened = sectionAt(model, openTitle);
            CheckCount(opened ? opened->items.size() : 0u, 3u, L"history.one_row_per_document");
            Check(rowAt(opened, 0) == firstPath && rowAt(opened, 1) == secondPath
                && rowAt(opened, 2) == thirdPath,
                L"history.the_recent_rows_follow_the_last_use");
            Check(opened && opened->items[0].label == std::wstring{ L"first.docx" }
                && opened->items[0].action == RevisitAction::Open,
                L"history.a_file_row_offers_to_open_the_file");
            Check(opened && opened->items[0].uses == 4u
                && opened->items[0].detail.find(usedOnce) != std::wstring::npos,
                L"history.an_open_and_a_chosen_result_add_up");
            Check(opened && opened->items[2].kind == HistoryKind::Favorite,
                L"history.a_favorite_keeps_its_own_kind");
            Check(opened && opened->items[1].pinned,
                L"history.a_pinned_document_is_pinned_wherever_it_shows_up");

            RevisitSection const* modified = sectionAt(model, modifiedTitle);
            CheckCount(modified ? modified->items.size() : 0u, 2u,
                L"history.only_a_known_mtime_makes_a_recently_modified_row");
            Check(rowAt(modified, 0) == secondPath && rowAt(modified, 1) == firstPath,
                L"history.the_modified_rows_follow_the_files_own_clock");

            RevisitSection const* hot = sectionAt(model, hotTitle);
            CheckCount(hot ? hot->items.size() : 0u, 1u, L"history.frequent_holds_the_repeated_document");
            Check(rowAt(hot, 0) == firstPath, L"history.frequent_holds_the_one_used_most");

            RevisitSection const* pinned = sectionAt(model, pinnedTitle);
            CheckCount(pinned ? pinned->items.size() : 0u, 2u, L"history.pinned_holds_the_pinned_rows");
            Check(rowAt(pinned, 0) == secondPath && rowAt(pinned, 1) == thirdPath,
                L"history.the_pinned_rows_follow_recency");
            Check(pinned && pinned->items[0].detail.find(pinnedTitle) != std::wstring::npos,
                L"history.a_pinned_row_says_so");

            RevisitSection const* queries = sectionAt(model, queryTitle);
            CheckCount(queries ? queries->items.size() : 0u, 2u,
                L"history.the_keywords_keep_their_own_section");
            Check(rowAt(queries, 0) == twoTerms && rowAt(queries, 1) == L"report notes",
                L"history.the_keywords_follow_recency");
            Check(queries && queries->items[0].action == RevisitAction::Query
                && queries->items[0].uses == 2u,
                L"history.a_keyword_row_offers_to_run_the_search_again");
            CheckCount(model.totalItems, 10u, L"history.the_total_is_the_uncapped_row_count");

            bool queryPinOut = false;
            Check(store.TogglePin(twoTerms, queryPinOut) && queryPinOut,
                L"history.a_keyword_search_can_be_pinned");
            RevisitModel const afterPin = BuildRevisit(store.Entries(), noResume, now, true);
            RevisitSection const* pinnedAgain = sectionAt(afterPin, pinnedTitle);
            RevisitSection const* queriesAgain = sectionAt(afterPin, queryTitle);
            CheckCount(pinnedAgain ? pinnedAgain->items.size() : 0u, 3u,
                L"history.a_pinned_search_joins_the_pinned_rows");
            Check(rowAt(pinnedAgain, 2) == twoTerms
                && pinnedAgain->items[2].action == RevisitAction::Query,
                L"history.a_pinned_search_offers_to_run_it_again");
            CheckCount(queriesAgain ? queriesAgain->items.size() : 0u, 1u,
                L"history.a_pinned_search_leaves_the_keyword_list");
            bool listedOnce = true;
            for (RevisitSection const& section : afterPin.sections) {
                for (RevisitItem const& item : section.items) {
                    if (item.text == twoTerms && section.title == queryTitle) {
                        listedOnce = false;
                    }
                }
            }
            Check(listedOnce, L"history.a_pinned_search_is_not_listed_twice");

            RevisitModel const off = BuildRevisit(store.Entries(), noResume, now, false);
            Check(off.disabled && off.sections.empty() && off.totalItems == 0u,
                L"history.a_disabled_history_shows_no_revisit_sections");
            RevisitModel const blank = BuildRevisit(noEntries, noResume, now, true);
            Check(!blank.disabled && blank.sections.empty() && blank.totalItems == 0u,
                L"history.an_empty_history_shows_no_headings");
            RevisitModel const noResumeButResumeOnly = BuildRevisit(noEntries, noResume, now, false);
            Check(noResumeButResumeOnly.disabled && noResumeButResumeOnly.sections.empty(),
                L"history.a_disabled_history_does_not_even_offer_to_continue");
        }

        // ---- continuing and the ceilings ---------------------------------------------------
        {
            std::wstring const continueTitle = L"\u7ee7\u7eed";
            std::wstring const openTitle = L"\u6700\u8fd1\u6253\u5f00";
            std::wstring const twoMinutesAgo = L"2 \u5206\u949f\u524d";
            std::vector<HistoryEntry> const noEntries;
            std::vector<ContinueCandidate> const noResume;
            auto const pickSection = [](RevisitModel const& model) -> RevisitSection const*
            {
                return model.sections.empty() ? nullptr : &model.sections[0];
            };
            auto const pickRow = [](RevisitSection const* section, std::size_t index) -> std::wstring
            {
                if (!section || index >= section->items.size()) {
                    return std::wstring{ L"<missing>" };
                }
                return section->items[index].text;
            };

            std::vector<ContinueCandidate> resume;
            ContinueCandidate older;
            older.handle = L"saved:12";
            older.title = L"\u6d77\u62a5 \u7167\u7247";
            older.lastUsedMs = now - 4ull * HistoryMinuteMs;
            ContinueCandidate newer;
            newer.handle = L"session:3";
            newer.title = std::wstring{ twoTerms };
            newer.detail = std::wstring(400u, L'd');
            newer.lastUsedMs = now - 2ull * HistoryMinuteMs;
            ContinueCandidate blankHandle;
            blankHandle.handle = L"   ";
            blankHandle.title = L"ignored";
            blankHandle.lastUsedMs = now;
            ContinueCandidate noTitle;
            noTitle.handle = L"session:9";
            noTitle.lastUsedMs = now;
            resume.push_back(older);
            resume.push_back(newer);
            resume.push_back(blankHandle);
            resume.push_back(noTitle);
            RevisitModel const continued = BuildRevisit(noEntries, resume, now, true);
            CheckCount(continued.sections.size(), 1u, L"history.an_unfinished_search_offers_to_continue");
            RevisitSection const* first = pickSection(continued);
            Check(first && first->title == continueTitle, L"history.the_section_is_called_continue");
            CheckCount(first ? first->items.size() : 0u, 2u,
                L"history.a_row_without_a_handle_or_title_is_dropped");
            Check(pickRow(first, 0) == L"session:3",
                L"history.the_newest_unfinished_search_comes_first");
            Check(first && first->items[0].action == RevisitAction::Resume
                && first->items[0].label == std::wstring{ twoTerms },
                L"history.a_continue_row_hands_the_handle_back_untouched");
            Check(first && first->items[0].detail.size() == MaxHistoryDetailChars
                && first->items[0].detail.rfind(twoMinutesAgo, 0) == 0,
                L"history.a_long_continue_description_is_clamped");
            CheckCount(continued.totalItems, 2u, L"history.the_continue_count_counts_the_real_rows");

            std::vector<ContinueCandidate> crowd;
            for (std::uint32_t index = 0; index < 12u; ++index) {
                ContinueCandidate candidate;
                const std::uint32_t ordinal = 11u - index;
                candidate.handle = L"session:" + std::to_wstring(ordinal);
                candidate.title = L"keyword " + std::to_wstring(ordinal);
                candidate.lastUsedMs = now - static_cast<std::uint64_t>(ordinal) * HistoryMinuteMs;
                crowd.push_back(std::move(candidate));
            }
            RevisitModel const packed = BuildRevisit(noEntries, crowd, now, true);
            RevisitSection const* packedSection = pickSection(packed);
            CheckCount(packedSection ? packedSection->items.size() : 0u, MaxContinueCandidates,
                L"history.the_continue_list_stops_at_its_ceiling");
            Check(pickRow(packedSection, 0) == L"session:0",
                L"history.the_newest_survive_whatever_the_input_order",
                L"first=" + pickRow(packedSection, 0));
            Check(pickRow(packedSection, MaxContinueCandidates - 1u) == L"session:7",
                L"history.the_oldest_are_the_ones_that_drop_off",
                L"last=" + pickRow(packedSection, MaxContinueCandidates - 1u));

            std::vector<HistoryEntry> many;
            for (std::uint32_t index = 0; index < 40u; ++index) {
                HistoryEntry entry;
                entry.kind = HistoryKind::Open;
                entry.text = L"C:\\bulk\\" + std::to_wstring(index) + L".docx";
                entry.lastUsedMs = now - static_cast<std::uint64_t>(index) * HistoryMinuteMs;
                entry.uses = 1u;
                entry.modifiedMs = now - static_cast<std::uint64_t>(index) * HistoryHourMs;
                many.push_back(std::move(entry));
            }
            RevisitModel const bulk = BuildRevisit(many, noResume, now, true);
            CheckCount(bulk.sections.size(), 2u, L"history.a_bulk_history_fills_two_sections");
            CheckCount(bulk.sections[0].items.size(), MaxRevisitItems, L"history.a_long_list_is_cut_at_the_cap");
            Check(pickRow(&bulk.sections[0], 0) == L"C:\\bulk\\0.docx",
                L"history.a_capped_list_keeps_the_newest_rows");
            CheckCount(bulk.totalItems, 80u, L"history.the_total_admits_what_the_cap_hid");

            std::vector<HistoryEntry> hostile;
            for (std::uint32_t index = 0; index < 3000u; ++index) {
                HistoryEntry entry;
                if (index % 2u == 0u) {
                    entry.kind = HistoryKind::Query;
                    entry.text = L"term " + std::to_wstring(index);
                } else {
                    entry.kind = HistoryKind::Open;
                    entry.text = L"C:\\hostile\\" + std::to_wstring(index) + L".docx";
                    entry.modifiedMs = now - static_cast<std::uint64_t>(index) * HistoryMinuteMs;
                }
                entry.lastUsedMs = now - static_cast<std::uint64_t>(index);
                entry.uses = index % 7u + 1u;
                entry.pinned = index % 3u == 0u;
                hostile.push_back(std::move(entry));
            }
            hostile.push_back(HistoryEntry{});
            std::vector<ContinueCandidate> crowded;
            for (std::uint32_t index = 0; index < 500u; ++index) {
                ContinueCandidate candidate;
                candidate.handle = L"session:" + std::to_wstring(index);
                candidate.title = L"keyword " + std::to_wstring(index);
                candidate.detail = std::wstring(2000u, L'x');
                candidate.lastUsedMs = now - static_cast<std::uint64_t>(index);
                crowded.push_back(std::move(candidate));
            }
            RevisitModel const flooded = BuildRevisit(hostile, crowded, now, true);
            bool bounded = flooded.sections.size() <= MaxRevisitSections;
            for (RevisitSection const& section : flooded.sections) {
                bounded = bounded && !section.items.empty() && section.items.size() <= MaxRevisitItems;
                for (RevisitItem const& item : section.items) {
                    bounded = bounded && !item.text.empty()
                        && item.label.size() <= MaxHistoryLabelChars
                        && item.detail.size() <= MaxHistoryDetailChars;
                }
            }
            Check(bounded, L"history.a_flooded_entry_list_stays_inside_every_cap");
            RevisitSection const* floodedOpen = nullptr;
            for (RevisitSection const& section : flooded.sections) {
                if (section.title == L"\u6700\u8fd1\u6253\u5f00") {
                    floodedOpen = &section;
                }
            }
            Check(floodedOpen && floodedOpen->items.size() == MaxRevisitItems,
                L"history.a_flooded_file_list_is_cut_at_the_cap");

            std::vector<HistoryEntry> deep;
            HistoryEntry entry;
            entry.kind = HistoryKind::Open;
            entry.text = L"C:\\deep\\" + std::wstring(400u, L'l');
            entry.lastUsedMs = now - HistoryDayMs;
            entry.uses = 9u;
            entry.pinned = true;
            entry.modifiedMs = now - 2ull * HistoryDayMs;
            deep.push_back(std::move(entry));
            RevisitModel const narrow = BuildRevisit(deep, noResume, now, true);
            CheckCount(narrow.sections.size(), 4u, L"history.an_active_pinned_document_qualifies_four_times");
            bool rendered = true;
            for (RevisitSection const& section : narrow.sections) {
                for (RevisitItem const& item : section.items) {
                    rendered = rendered && item.label.size() == MaxHistoryLabelChars
                        && item.detail.size() <= MaxHistoryDetailChars;
                }
            }
            Check(rendered, L"history.an_over_long_leaf_is_clamped_in_every_section");
        }

        // ---- the handle a revisit row hands back ------------------------------------------
        // An argument that is not a number, a plane that is not the one asked for, and a title that
        // smuggles a control character all have to name nothing rather than the wrong thing, because
        // "that row is gone" and "continue row seven" must never be confusable.
        {
            std::size_t position = 0;
            Check(MakeSessionContinueHandle(0u) == std::wstring{ L"session:0" },
                L"history.the_first_position_has_a_plain_handle");
            Check(SessionContinuePosition(MakeSessionContinueHandle(0u), position)
                && position == 0u, L"history.the_first_position_reads_back");
            const std::size_t widestPosition = std::numeric_limits<std::size_t>::max();
            position = 7u;
            Check(SessionContinuePosition(MakeSessionContinueHandle(widestPosition), position)
                && position == widestPosition, L"history.the_widest_position_reads_back");
            position = 7u;
            Check(!SessionContinuePosition(L"session:1x", position),
                L"history.a_position_with_a_letter_is_refused");
            CheckCount(position, 7u, L"history.a_refused_position_leaves_the_answer_alone");
            Check(!SessionContinuePosition(L"session:", position),
                L"history.a_position_without_a_number_is_refused");
            Check(!SessionContinuePosition(L"session", position),
                L"history.a_plane_without_a_colon_is_refused");
            Check(!SessionContinuePosition(L"session: 1", position),
                L"history.a_padded_position_is_refused");
            Check(!SessionContinuePosition(L"saved:1", position),
                L"history.the_other_plane_is_not_a_position");
            Check(!SessionContinuePosition(L"Session:1", position),
                L"history.a_plane_is_matched_exactly");
            Check(!SessionContinuePosition(L"session:" + std::wstring(40u, L'9'), position),
                L"history.a_position_that_would_wrap_is_refused");
            Check(!SessionContinuePosition(
                L"session:" + std::wstring(MaxContinueHandleChars, L'1'), position),
                L"history.an_over_long_handle_is_refused");
            Check(SessionContinuePosition(L"session:007", position) && position == 7u,
                L"history.a_padded_number_still_reads_as_its_number");
        }
        {
            std::wstring title;
            CheckEq(MakeSavedContinueHandle(twoTerms), std::wstring{ L"saved:" } + twoTerms,
                L"history.a_saved_row_is_named_by_its_title");
            Check(SavedContinueTitle(MakeSavedContinueHandle(twoTerms), title) && title == twoTerms,
                L"history.a_saved_title_reads_back");
            const std::wstring colonTitle = L"a:b";
            Check(SavedContinueTitle(MakeSavedContinueHandle(colonTitle), title)
                && title == colonTitle, L"history.a_title_keeps_its_own_colon");
            const std::wstring pipeTitle = L"a|b";
            Check(SavedContinueTitle(MakeSavedContinueHandle(pipeTitle), title)
                && title == pipeTitle, L"history.a_title_keeps_its_own_separator");
            Check(MakeSavedContinueHandle(std::wstring{}).empty(),
                L"history.no_title_makes_no_handle");
            Check(MakeSavedContinueHandle(L"   ").empty(),
                L"history.a_blank_title_makes_no_handle");
            const std::wstring longest = std::wstring(MaxContinueHandleChars - 6u, L't');
            CheckCount(MakeSavedContinueHandle(longest).size(), MaxContinueHandleChars,
                L"history.the_longest_title_that_still_fits");
            Check(SavedContinueTitle(MakeSavedContinueHandle(longest), title) && title == longest,
                L"history.the_longest_title_reads_back");
            Check(MakeSavedContinueHandle(std::wstring(MaxContinueHandleChars - 5u, L't')).empty(),
                L"history.a_title_one_character_too_long_makes_no_handle");
            Check(MakeSavedContinueHandle(std::wstring(MaxHistoryTextChars, L't')).empty(),
                L"history.a_title_at_the_text_cap_makes_no_handle");
            Check(MakeSavedContinueHandle(L"report\nnotes").empty(),
                L"history.a_title_with_a_newline_makes_no_handle");
            Check(MakeSavedContinueHandle(std::wstring(1, static_cast<wchar_t>(0xd83d))).empty(),
                L"history.a_title_with_a_lone_surrogate_makes_no_handle");
            Check(!SavedContinueTitle(L"session:3", title),
                L"history.a_position_handle_is_not_a_saved_title");
            Check(!SavedContinueTitle(L"saved:", title),
                L"history.a_saved_row_without_a_title_is_refused");
            Check(!SavedContinueTitle(std::wstring{ L"saved:" } + L"\t", title),
                L"history.a_smuggled_control_character_is_refused");
            Check(!SavedContinueTitle(
                std::wstring{ L"saved:" } + std::wstring(1, static_cast<wchar_t>(0xd83d)), title),
                L"history.a_smuggled_lone_surrogate_is_refused");
            Check(!SavedContinueTitle(L"   ", title),
                L"history.a_string_that_is_not_a_handle_is_refused");
        }

        // ---- how a hand-edited settings value reads ---------------------------------------
        // The panel writes exactly "0" and exactly a bare number, so anything looser is corruption
        // and has to take the documented default rather than be interpreted generously.
        Check(!HistoryEnabledFromSetting(L"0"), L"history.only_an_exact_zero_turns_history_off");
        Check(HistoryEnabledFromSetting(L" 0"),
            L"history.a_padded_zero_does_not_turn_history_off");
        Check(ParseHistoryRetentionDays(L"090") == 90u,
            L"history.a_padded_retention_still_reads_as_its_number");
        Check(ParseHistoryRetentionDays(L" 90") == DefaultHistoryRetentionDays,
            L"history.a_retention_with_a_leading_space_uses_the_default");
        Check(ParseHistoryRetentionDays(std::wstring{ L"90 " }) == DefaultHistoryRetentionDays,
            L"history.a_retention_with_a_trailing_space_uses_the_default");

        // ---- the last grammar corners of a payload ----------------------------------------
        {
            HistoryStore broken;
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\n\n" }),
                L"history.an_empty_line_in_a_payload_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|1|00|x\n" }),
                L"history_a_zero_mtime_written_as_two_digits_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|99999999999999999999999|0|x\n" }),
                L"history.a_timestamp_that_cannot_fit_is_refused");
            Check(!broken.Decode(std::wstring{ L"OREH1\nd90\nr|q|18446744073709551616|0|1|0|x\n" }),
                L"history.a_use_count_that_cannot_fit_is_refused");
            CheckCount(broken.Size(), 0u, L"history.a_refused_grammar_leaves_nothing_behind");
            HistoryStore handEdited;
            Check(handEdited.Decode(std::wstring{ L"OREH1\nd\nr|q|1|0|1|0|x\n" }),
                L"history.a_window_with_no_digits_still_reads_the_records");
            CheckCount(handEdited.RetentionDays(), DefaultHistoryRetentionDays,
                L"history.a_window_with_no_digits_falls_back_to_the_default");
            HistoryStore widest;
            const std::wstring longText(MaxHistoryTextChars, L'w');
            Check(widest.Decode(std::wstring{ L"OREH1\nd90\nr|q|1|0|1|0|" } + longText + L"\n"),
                L"history.the_longest_record_text_reads_back");
            CheckCount(widest.Size(), 1u, L"history.the_longest_record_text_is_kept");
            Check(!widest.Entries().empty() && widest.Entries()[0].text == longText,
                L"history.the_longest_record_text_is_untouched");
        }
        {
            // More records than the store may hold was not written by Encode, and one blank line in
            // the middle of an otherwise valid payload is the same kind of lie.
            std::wstring flood{ L"OREH1\nd90\n" };
            for (std::uint32_t index = 0; index <= MaxHistoryRecords; ++index) {
                flood += L"r|q|1|0|1|0|C:\\f\\" + std::to_wstring(index) + L".txt\n";
            }
            HistoryStore broken;
            Check(!broken.Decode(flood), L"history.more_records_than_the_cap_are_refused");
            CheckCount(broken.Size(), 0u, L"history.a_refused_flood_leaves_nothing_behind");
            HistoryStore punctured;
            Check(!punctured.Decode(flood.substr(0, 10u) + L"\n" + flood.substr(10u)),
                L"history.a_blank_line_after_the_header_is_refused");
            CheckCount(punctured.Size(), 0u, L"history.a_punctured_payload_leaves_nothing_behind");
        }
    }

    void TestHotkeyLogic()
    {
        HotkeyChord chord{};
        Check(ParseHotkeyChord(DefaultHotkey, chord) && chord.alt
            && chord.virtualKey == static_cast<std::uint32_t>(L'2'),
            L"hotkey.default_alt_plus_two_parses");
        Check(FormatHotkeyChord(chord) == DefaultHotkey,
            L"hotkey.default_chord_formats_without_modifiers_reordering");

        chord = HotkeyChord{};
        Check(ParseHotkeyChord(L"Ctrl + Shift + A", chord) && chord.control && chord.shift
            && chord.virtualKey == static_cast<std::uint32_t>(L'A'),
            L"hotkey.spaces_and_case_are_normalized");
        Check(FormatHotkeyChord(chord) == L"ctrl+shift+a",
            L"hotkey.canonical_modifier_order_is_stable");

        chord = HotkeyChord{};
        Check(!ParseHotkeyChord(L"space", chord) && chord.virtualKey == 0,
            L"hotkey.unmodified_key_is_refused");
        Check(ParseHotkeyChord(L"win+f24", chord) && chord.windows
            && chord.virtualKey == VK_F24,
            L"hotkey.maximum_function_key_is_allowed");
        Check(ParseHotkeyChord(L"win+f1", chord) && chord.windows
            && chord.virtualKey == VK_F1,
            L"hotkey.minimum_function_key_is_allowed");

        chord = HotkeyChord{};
        Check(!ParseHotkeyChord(L"", chord) && chord.virtualKey == 0,
            L"hotkey.empty_text_is_refused");
        Check(!ParseHotkeyChord(L"alt+", chord), L"hotkey.trailing_separator_is_refused");
        Check(!ParseHotkeyChord(L"alt++2", chord), L"hotkey.empty_part_is_refused");
        Check(!ParseHotkeyChord(L"alt+ctrl+alt+2", chord),
            L"hotkey.duplicate_modifier_is_refused");
        Check(!ParseHotkeyChord(L"alt+f1x", chord),
            L"hotkey.function_key_trailing_garbage_is_refused");
        Check(!ParseHotkeyChord(L"alt+f0", chord),
            L"hotkey.function_key_below_minimum_is_refused");
        Check(!ParseHotkeyChord(L"alt+f25", chord),
            L"hotkey.function_key_above_maximum_is_refused");
        Check(!ParseHotkeyChord(L"alt+f001", chord),
            L"hotkey.function_key_leading_zero_is_refused");
        Check(!ParseHotkeyChord(L"alt+ctrl", chord),
            L"hotkey.modifier_as_final_key_is_refused");

        std::wstring oversized(MaxHotkeyTextLength + 1, L'a');
        Check(!ParseHotkeyChord(oversized, chord),
            L"hotkey.text_above_hard_cap_is_refused");
        std::wstring bounded(MaxHotkeyTextLength, L'a');
        Check(!ParseHotkeyChord(bounded, chord),
            L"hotkey.text_at_hard_cap_is_parsed_then_refused_by_key");
        Check(FormatHotkeyText(L" ALT + 2 ") == DefaultHotkey,
            L"hotkey.text_formatter_returns_canonical_chord");
        Check(FormatHotkeyText(L"not-a-key").empty(),
            L"hotkey.text_formatter_refuses_invalid_chord");
    }
    // ==================== P1-09: the two-sided protocol contract ====================
    //
    // crates/ps-ipc/tests/wire_golden.rs turns the backend source itself into two
    // goldens: constants.txt (every protocol constant, including the declaration-order
    // postcard discriminants of Request/Response/IndexAction/SearchFilter) and
    // requests.txt (one byte-exact request frame per request this GUI sends, produced by
    // the real write_frame and the real postcard serializer, with the request id column
    // zeroed because that field belongs to the client).
    //
    // Case `protocol` reads both files and checks the GUI twice:
    //
    //   1. every number in ipc/ProtocolContract.h against the backend table, so a
    //      message type or variant index that drifts on one side fails a test instead of
    //      a live query (audit P1-09: the constants used to be unverifiable here);
    //   2. the bytes the production SearchClient methods actually put on a named pipe
    //      against the golden frames. Comparing the whole frame, not just the payload,
    //      is what proves the wiring method -> routing type -> variant -> field order;
    //      a payload-only comparison would still pass when a method picked the wrong
    //      MSG_* constant.
    //
    // Each row drives one public method against an in-process pipe peer that answers with
    // Response::Error, so the same pass proves the failure path too: every method has to
    // surface the daemon's own message through its documented error channel (return
    // string, out parameter, SearchReply.error, or a throw the caller can catch).
    namespace protocol
    {
        namespace wire = omni::ipc::wire;

        constexpr wchar_t const* ConstantsName = L"constants.txt";
        constexpr wchar_t const* RequestsName = L"requests.txt";
        constexpr wchar_t const* ResponsesName = L"responses.txt";
        constexpr wchar_t const* EndpointPrefix = L"\\\\.\\pipe\\omnirepere-contract-";
        constexpr wchar_t const* EndpointVariable = L"PS_GUI_ENDPOINT";
        constexpr wchar_t const* FixtureDirectoryVariable = L"PS_GUI_FIXTURE_DIR";
        constexpr wchar_t const* DaemonMessage = L"contract probe refuses the request";
        constexpr wchar_t const* RelativeRoot = L"\\crates\\ps-ipc\\tests\\fixtures\\wire";
        constexpr std::size_t MaxFixtureBytes = 4u * 1024u * 1024u;
        constexpr std::uint32_t MaxProbePayloadBytes = 1024u * 1024u;
        constexpr DWORD ConnectWaitMs = 8000;
        // The client side of a row gets its own bound. A legitimate call answers in milliseconds
        // and the worst honest failure is one Pipe::Read deadline, so this still leaves headroom
        // while making sure a call that never comes back costs one failed row, not the probe.
        constexpr DWORD ClientWaitMs = 12000;
        constexpr DWORD IoWaitMs = 5000;
        constexpr unsigned MaxDirectoryHops = 8;
        constexpr std::size_t MaxDetailHexBytes = 48;

        std::wstring Wide(std::string const& text)
        {
            if (text.empty()) {
                return std::wstring{};
            }
            const int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                static_cast<int>(text.size()), nullptr, 0);
            if (count <= 0) {
                throw std::invalid_argument{ "fixture text is not valid UTF-8" };
            }
            std::wstring wide(static_cast<std::size_t>(count), L'\0');
            if (MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, text.data(),
                static_cast<int>(text.size()), wide.data(), count) != count) {
                throw std::invalid_argument{ "fixture text could not be converted" };
            }
            return wide;
        }

        bool PathExists(std::wstring const& path)
        {
            return GetFileAttributesW(path.c_str()) != INVALID_FILE_ATTRIBUTES;
        }

        // Bounded by MaxFixtureBytes: a fixture that grew past the cap is refused rather
        // than read, so a runaway generator cannot drive the probe's allocation.
        std::optional<std::wstring> ReadTextFile(std::wstring const& path)
        {
            std::ifstream stream{ path, std::ios::binary | std::ios::ate };
            if (!stream) {
                return std::nullopt;
            }
            const std::streamoff declared = stream.tellg();
            if (declared < 0 || static_cast<std::uint64_t>(declared) > MaxFixtureBytes) {
                return std::nullopt;
            }
            stream.seekg(0);
            std::string bytes(static_cast<std::size_t>(declared), '\0');
            stream.read(bytes.data(), static_cast<std::streamsize>(declared));
            if (!stream) {
                return std::nullopt;
            }
            if (bytes.size() >= 3u && static_cast<std::uint8_t>(bytes[0]) == 0xEF
                && static_cast<std::uint8_t>(bytes[1]) == 0xBB
                && static_cast<std::uint8_t>(bytes[2]) == 0xBF) {
                bytes.erase(0, 3);
            }
            try {
                return Wide(bytes);
            }
            catch (std::exception const&) {
                return std::nullopt;
            }
        }

        // The probe runs out of apps/ps-gui-native/x64/<config>, so the repository root is
        // a handful of directories up.  PS_GUI_FIXTURE_DIR overrides that for a harness.
        std::wstring FixturesRoot()
        {
            wchar_t buffer[4096] = {};
            const DWORD declared = GetEnvironmentVariableW(FixtureDirectoryVariable, buffer,
                static_cast<DWORD>(std::size(buffer) - 1u));
            if (declared > 0 && declared < std::size(buffer) - 1u) {
                std::wstring const override{ buffer, declared };
                if (PathExists(override + L"\\" + ConstantsName)) {
                    return override;
                }
            }
            std::wstring module(4096, L'\0');
            const DWORD written = GetModuleFileNameW(nullptr, module.data(),
                static_cast<DWORD>(module.size()));
            if (written == 0 || written >= module.size()) {
                return std::wstring{};
            }
            module.resize(written);
            const std::size_t separator = module.find_last_of(L"\\/");
            if (separator == std::wstring::npos) {
                return std::wstring{};
            }
            std::wstring directory = module.substr(0, separator);
            for (unsigned hop = 0; hop < MaxDirectoryHops && !directory.empty(); ++hop) {
                std::wstring const candidate = directory + RelativeRoot;
                if (PathExists(candidate + L"\\" + ConstantsName)) {
                    return candidate;
                }
                const std::size_t parent = directory.find_last_of(L"\\/");
                if (parent == std::wstring::npos) {
                    break;
                }
                directory = directory.substr(0, parent);
            }
            return std::wstring{};
        }

        std::wstring Trim(std::wstring const& text)
        {
            std::size_t begin = 0;
            std::size_t end = text.size();
            while (begin < end && (text[begin] == L' ' || text[begin] == L'\t'
                || text[begin] == L'\r')) {
                ++begin;
            }
            while (end > begin && (text[end - 1] == L' ' || text[end - 1] == L'\t'
                || text[end - 1] == L'\r')) {
                --end;
            }
            return text.substr(begin, end - begin);
        }

        std::vector<std::wstring> SplitLines(std::wstring const& text)
        {
            std::vector<std::wstring> lines;
            std::size_t start = 0;
            while (true) {
                const std::size_t next = text.find(L'\n', start);
                const std::size_t stop = next == std::wstring::npos ? text.size() : next;
                lines.push_back(text.substr(start, stop - start));
                if (next == std::wstring::npos) {
                    break;
                }
                start = next + 1;
            }
            return lines;
        }

        std::vector<std::wstring> Split(std::wstring const& text, wchar_t separator)
        {
            std::vector<std::wstring> parts;
            std::size_t start = 0;
            while (true) {
                const std::size_t next = text.find(separator, start);
                const std::size_t stop = next == std::wstring::npos ? text.size() : next;
                parts.push_back(text.substr(start, stop - start));
                if (next == std::wstring::npos) {
                    break;
                }
                start = next + 1;
            }
            return parts;
        }

        // Decimal only, and it refuses instead of wrapping: a fixture constant the probe
        // cannot represent is a broken contract, not a number to guess at.
        std::optional<std::uint64_t> Decimal(std::wstring const& text)
        {
            if (text.empty() || text.size() > 20u) {
                return std::nullopt;
            }
            std::uint64_t value = 0;
            for (wchar_t const character : text) {
                if (character < L'0' || character > L'9') {
                    return std::nullopt;
                }
                const std::uint64_t digit = static_cast<std::uint64_t>(character - L'0');
                if (value > (std::numeric_limits<std::uint64_t>::max() - digit) / 10ull) {
                    return std::nullopt;
                }
                value = value * 10ull + digit;
            }
            return value;
        }

        int HexDigit(wchar_t character)
        {
            if (character >= L'0' && character <= L'9') {
                return static_cast<int>(character - L'0');
            }
            if (character >= L'a' && character <= L'f') {
                return static_cast<int>(character - L'a') + 10;
            }
            if (character >= L'A' && character <= L'F') {
                return static_cast<int>(character - L'A') + 10;
            }
            return -1;
        }

        std::optional<std::vector<std::uint8_t>> HexBytes(std::wstring const& text)
        {
            if (text.empty() || text.size() % 2u != 0u || text.size() > MaxFixtureBytes) {
                return std::nullopt;
            }
            std::vector<std::uint8_t> bytes;
            bytes.reserve(text.size() / 2u);
            for (std::size_t index = 0; index < text.size(); index += 2u) {
                const int high = HexDigit(text[index]);
                const int low = HexDigit(text[index + 1]);
                if (high < 0 || low < 0) {
                    return std::nullopt;
                }
                bytes.push_back(static_cast<std::uint8_t>((high << 4) | low));
            }
            return bytes;
        }

        std::wstring ToHex(std::vector<std::uint8_t> const& bytes)
        {
            static wchar_t const digits[] = L"0123456789abcdef";
            std::wstring hex;
            hex.reserve(bytes.size() * 2u);
            for (std::uint8_t const byte : bytes) {
                hex.push_back(digits[(byte >> 4) & 0x0Fu]);
                hex.push_back(digits[byte & 0x0Fu]);
            }
            return hex;
        }

        std::wstring LimitedHex(std::vector<std::uint8_t> const& bytes)
        {
            if (bytes.size() <= MaxDetailHexBytes) {
                return ToHex(bytes);
            }
            std::vector<std::uint8_t> const head{ bytes.begin(),
                bytes.begin() + static_cast<std::ptrdiff_t>(MaxDetailHexBytes) };
            return ToHex(head) + L"...(" + std::to_wstring(bytes.size()) + L" bytes)";
        }

        struct Arg
        {
            std::wstring key;
            std::wstring value;
        };

        struct Row
        {
            std::wstring name;
            std::uint64_t messageType{};
            std::vector<Arg> args;
            std::wstring rawArgs;
            std::vector<std::uint8_t> payload;
            std::vector<std::uint8_t> frame;
            bool valid{};
        };
        struct Fixture
        {
            std::wstring root;
            std::map<std::wstring, std::uint64_t> numbers;
            std::map<std::wstring, std::wstring> text;
            std::vector<Row> rows;
            unsigned malformed{};
        };

        std::vector<Arg> ParseArgs(std::wstring const& text)
        {
            std::vector<Arg> args;
            if (text.empty()) {
                return args;
            }
            for (std::wstring const& item : Split(text, L',')) {
                const std::size_t equals = item.find(L'=');
                if (equals == std::wstring::npos) {
                    continue;
                }
                args.push_back(Arg{ item.substr(0, equals), item.substr(equals + 1) });
            }
            return args;
        }

        // Re-serialising the arguments is what turns "a value contained a comma" from a
        // silent mis-parse into a failed check: the fixture grammar is key=value comma
        // separated, so a round trip that does not reproduce the column means the row is
        // not expressible in that grammar and must not be driven by a guessed split.
        std::wstring JoinArgs(std::vector<Arg> const& args)
        {
            std::wstring text;
            for (std::size_t index = 0; index < args.size(); ++index) {
                if (index != 0u) {
                    text.push_back(L',');
                }
                text += args[index].key + L"=" + args[index].value;
            }
            return text;
        }

        void ParseConstants(std::wstring const& body, Fixture& fixture)
        {
            for (std::wstring const& raw : SplitLines(body)) {
                std::wstring const line = Trim(raw);
                if (line.empty() || line[0] == L'#') {
                    continue;
                }
                const std::size_t equals = line.find(L'=');
                const std::wstring key = equals == std::wstring::npos
                    ? std::wstring{} : Trim(line.substr(0, equals));
                const std::wstring value = equals == std::wstring::npos
                    ? std::wstring{} : Trim(line.substr(equals + 1));
                if (key.empty() || value.empty()) {
                    ++fixture.malformed;
                    continue;
                }
                if (auto const number = Decimal(value)) {
                    fixture.numbers[key] = *number;
                }
                else {
                    fixture.text[key] = value;
                }
            }
        }

        void ParseRows(std::wstring const& body, Fixture& fixture)
        {
            for (std::wstring const& raw : SplitLines(body)) {
                std::wstring const line = Trim(raw);
                if (line.empty() || line[0] == L'#') {
                    continue;
                }
                Row row;
                std::vector<std::wstring> const columns = Split(line, L'|');
                if (columns.size() == 5u) {
                    row.name = Trim(columns[0]);
                    row.rawArgs = Trim(columns[2]);
                    row.args = ParseArgs(row.rawArgs);
                    auto const messageType = Decimal(Trim(columns[1]));
                    std::wstring const payloadHex = Trim(columns[3]);
                    std::wstring const frameHex = Trim(columns[4]);
                    auto payload = payloadHex.empty()
                        ? std::optional<std::vector<std::uint8_t>>{ std::vector<std::uint8_t>{} }
                        : HexBytes(payloadHex);
                    auto frame = frameHex.empty()
                        ? std::optional<std::vector<std::uint8_t>>{ std::vector<std::uint8_t>{} }
                        : HexBytes(frameHex);
                    if (messageType && payload && frame && !row.name.empty()) {
                        row.messageType = *messageType;
                        row.payload = std::move(*payload);
                        row.frame = std::move(*frame);
                        row.valid = true;
                    }
                }
                if (!row.valid) {
                    ++fixture.malformed;
                }
                fixture.rows.push_back(std::move(row));
            }
        }

        std::wstring ArgValue(std::vector<Arg> const& args, wchar_t const* key)
        {
            for (Arg const& arg : args) {
                if (arg.key == key) {
                    return arg.value;
                }
            }
            return std::wstring{};
        }

        std::vector<std::wstring> ArgValues(std::vector<Arg> const& args, wchar_t const* key)
        {
            std::vector<std::wstring> values;
            for (Arg const& arg : args) {
                if (arg.key == key) {
                    values.push_back(arg.value);
                }
            }
            return values;
        }

        std::uint64_t ArgNumber(std::vector<Arg> const& args, wchar_t const* key)
        {
            if (auto const value = Decimal(ArgValue(args, key))) {
                return *value;
            }
            return 0;
        }

        std::int64_t ArgSigned(std::vector<Arg> const& args, wchar_t const* key)
        {
            std::wstring const text = ArgValue(args, key);
            if (text.empty()) {
                return 0;
            }
            try {
                return std::stoll(ToUtf8(text));
            }
            catch (std::exception const&) {
                return 0;
            }
        }

        std::size_t ArgSize(std::vector<Arg> const& args, wchar_t const* key)
        {
            return static_cast<std::size_t>(ArgNumber(args, key));
        }

        bool ArgFlag(std::vector<Arg> const& args, wchar_t const* key)
        {
            return ArgNumber(args, key) != 0;
        }

        // Key presence, not value truthiness: `key=` is still a present key.
        bool ArgHas(std::vector<Arg> const& args, wchar_t const* key)
        {
            for (Arg const& arg : args) {
                if (arg.key == key) {
                    return true;
                }
            }
            return false;
        }

        // Probe-side locator parser.  The backend fixture spells the value
        // inline as `locator=page:17`; the older `locator=page` +
        // `locator_value=17` pair is still accepted.  An unknown kind stays
        // None, the honest "no verified position" answer rather than a guess.
        omni::ipc::DocumentPreviewLocator ParsePreviewLocator(std::vector<Arg> const& args)
        {
            omni::ipc::DocumentPreviewLocator locator;
            std::wstring kind = ArgValue(args, L"locator");
            std::wstring value = ArgValue(args, L"locator_value");
            const std::size_t colon = kind.find(L':');
            if (colon != std::wstring::npos) {
                if (value.empty()) {
                    value = kind.substr(colon + 1);
                }
                kind = kind.substr(0, colon);
            }
            if (kind == L"page") {
                locator.kind = omni::ipc::DocumentPreviewLocatorKind::Page;
                if (auto const number = Decimal(value)) {
                    locator.page = static_cast<std::uint32_t>(
                        std::min<std::uint64_t>(*number, 0xFFFFFFFFull));
                }
            } else if (kind == L"slide") {
                locator.kind = omni::ipc::DocumentPreviewLocatorKind::Slide;
                if (auto const number = Decimal(value)) {
                    locator.slide = static_cast<std::uint32_t>(
                        std::min<std::uint64_t>(*number, 0xFFFFFFFFull));
                }
            } else if (kind == L"section") {
                locator.kind = omni::ipc::DocumentPreviewLocatorKind::Section;
                locator.section = value;
            }
            return locator;
        }

        void CheckConstant(Fixture const& fixture, wchar_t const* key, std::uint64_t actual,
            std::set<std::wstring>& consumed, std::set<std::uint64_t>& messageTypes)
        {
            auto const found = fixture.numbers.find(key);
            std::wstring const detail = std::wstring{ L"key=" } + key
                + L" gui=" + std::to_wstring(actual)
                + (found == fixture.numbers.end() ? L" backend=<absent>"
                    : L" backend=" + std::to_wstring(found->second));
            if (found == fixture.numbers.end()) {
                Check(false, L"protocol.constant_is_absent_from_the_backend", detail);
                return;
            }
            consumed.insert(key);
            if (std::wstring{ key }.rfind(L"MSG_", 0) == 0) {
                messageTypes.insert(found->second);
            }
            Check(found->second == actual, L"protocol.constant_matches_the_backend", detail);
        }

        // The probe writes the reply frame itself, with its own copy of the header layout.
        // That duplication is deliberate: reusing the code under test to answer it would
        // hide a broken encoder behind a broken decoder.
        std::vector<std::uint8_t> BuildProbeFrame(std::uint16_t messageType,
            std::uint64_t requestId, std::vector<std::uint8_t> const& payload)
        {
            std::vector<std::uint8_t> frame{ { 'P', 'S', 'I', 'P' } };
            frame.push_back(static_cast<std::uint8_t>(wire::ProtocolMajor & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>((wire::ProtocolMajor >> 8) & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>(wire::ProtocolMinor & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>((wire::ProtocolMinor >> 8) & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>(messageType & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>((messageType >> 8) & 0xFFu));
            for (unsigned index = 0; index < 8u; ++index) {
                frame.push_back(static_cast<std::uint8_t>((requestId >> (8u * index)) & 0xFFu));
            }
            const std::uint32_t length = static_cast<std::uint32_t>(payload.size());
            frame.push_back(static_cast<std::uint8_t>(length & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>((length >> 8) & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>((length >> 16) & 0xFFu));
            frame.push_back(static_cast<std::uint8_t>((length >> 24) & 0xFFu));
            frame.insert(frame.end(), payload.begin(), payload.end());
            return frame;
        }

        // One connection, one request frame, one Response::Error.  Its own pipe name per
        // row keeps a stuck peer from poisoning the next row, and every wait is bounded so
        // a method that never reaches the pipe fails the check instead of hanging the probe.
        class ErrorPeer
        {
        public:
            explicit ErrorPeer(std::wstring const& endpoint)
                : pipe_{ CreateNamedPipeW(endpoint.c_str(),
                    PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT, 1, 65536, 65536, 0,
                    nullptr) }
            {
            }

            ErrorPeer(ErrorPeer const&) = delete;
            ErrorPeer& operator=(ErrorPeer const&) = delete;

            ~ErrorPeer()
            {
                if (worker_.joinable()) {
                    // Every wait in Serve() is bounded only for an overlapped handle.  A
                    // cancel makes the outstanding operation complete even if the client
                    // never reached this peer, so a failed row cannot wedge the join.
                    if (pipe_ != INVALID_HANDLE_VALUE) {
                        CancelIoEx(pipe_, nullptr);
                    }
                    worker_.join();
                }
                if (pipe_ != INVALID_HANDLE_VALUE) {
                    CloseHandle(pipe_);
                }
            }

            bool Available() const noexcept
            {
                return pipe_ != INVALID_HANDLE_VALUE;
            }

            void Start()
            {
                worker_ = std::thread{ [this] { Serve(); } };
            }

            bool Wait(DWORD timeoutMs)
            {
                std::unique_lock<std::mutex> guard{ mutex_ };
                return ready_.wait_for(guard, std::chrono::milliseconds{ timeoutMs },
                    [this] { return done_; });
            }

            std::vector<std::uint8_t> const& Frame() const noexcept
            {
                return frame_;
            }

            bool Replied() const noexcept
            {
                return replied_;
            }

        private:
            bool Transfer(bool reading, std::uint8_t* data, std::size_t count)
            {
                std::size_t offset = 0;
                while (offset < count) {
                    OVERLAPPED overlapped{};
                    overlapped.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
                    if (overlapped.hEvent == nullptr) {
                        return false;
                    }
                    DWORD moved = 0;
                    const DWORD chunk = static_cast<DWORD>(
                        std::min<std::size_t>(count - offset, 64u * 1024u));
                    const BOOL started = reading
                        ? ReadFile(pipe_, data + offset, chunk, nullptr, &overlapped)
                        : WriteFile(pipe_, data + offset, chunk, nullptr, &overlapped);
                    bool succeeded = false;
                    if (started || GetLastError() == ERROR_IO_PENDING) {
                        if (WaitForSingleObject(overlapped.hEvent, IoWaitMs) == WAIT_OBJECT_0
                            && GetOverlappedResult(pipe_, &overlapped, &moved, FALSE)
                            && moved > 0) {
                            offset += moved;
                            succeeded = true;
                        }
                        if (!succeeded) {
                            CancelIoEx(pipe_, &overlapped);
                            // Cancellation is asynchronous: retire the OVERLAPPED before its
                            // event goes away, or the kernel writes into freed memory.
                            GetOverlappedResult(pipe_, &overlapped, &moved, TRUE);
                        }
                    }
                    CloseHandle(overlapped.hEvent);
                    if (!succeeded) {
                        return false;
                    }
                }
                return true;
            }

            void Serve()
            {
                OVERLAPPED connect{};
                connect.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
                if (connect.hEvent == nullptr) {
                    Finish();
                    return;
                }
                bool connected = false;
                if (ConnectNamedPipe(pipe_, &connect)) {
                    connected = true;
                }
                else {
                    const DWORD error = GetLastError();
                    if (error == ERROR_PIPE_CONNECTED) {
                        connected = true;
                    }
                    else if (error == ERROR_IO_PENDING) {
                        if (WaitForSingleObject(connect.hEvent, ConnectWaitMs) == WAIT_OBJECT_0) {
                            DWORD ignored = 0;
                            connected = GetOverlappedResult(pipe_, &connect, &ignored, FALSE)
                                != FALSE;
                        }
                        if (!connected) {
                            CancelIoEx(pipe_, &connect);
                            DWORD ignored = 0;
                            GetOverlappedResult(pipe_, &connect, &ignored, TRUE);
                        }
                    }
                }
                CloseHandle(connect.hEvent);
                if (!connected) {
                    Finish();
                    return;
                }

                std::array<std::uint8_t, wire::HeaderLength> header{};
                if (!Transfer(true, header.data(), header.size())) {
                    Finish();
                    return;
                }
                const std::uint32_t payloadLength = static_cast<std::uint32_t>(header[18])
                    | static_cast<std::uint32_t>(header[19]) << 8
                    | static_cast<std::uint32_t>(header[20]) << 16
                    | static_cast<std::uint32_t>(header[21]) << 24;
                if (payloadLength > MaxProbePayloadBytes) {
                    Finish();
                    return;
                }
                frame_.assign(header.begin(), header.end());
                frame_.resize(header.size() + payloadLength);
                if (payloadLength > 0u
                    && !Transfer(true, frame_.data() + header.size(), payloadLength)) {
                    frame_.clear();
                    Finish();
                    return;
                }

                std::uint64_t requestId = 0;
                for (unsigned index = 0; index < 8u; ++index) {
                    requestId |= static_cast<std::uint64_t>(header[10u + index])
                        << (8u * index);
                }
                ByteWriter payload;
                payload.Varint(wire::ResponseError);
                payload.String(DaemonMessage);
                std::vector<std::uint8_t> reply = BuildProbeFrame(wire::ErrorMessageType, requestId,
                    payload.Bytes());
                replied_ = Transfer(false, reply.data(), reply.size());
                Finish();
            }

            void Finish()
            {
                std::lock_guard<std::mutex> guard{ mutex_ };
                done_ = true;
                ready_.notify_all();
            }

            HANDLE pipe_ = INVALID_HANDLE_VALUE;
            std::thread worker_;
            std::mutex mutex_;
            std::condition_variable ready_;
            bool done_ = false;
            bool replied_ = false;
            std::vector<std::uint8_t> frame_;
        };
        struct Outcome
        {
            std::vector<std::uint8_t> frame;
            std::wstring reported;
            bool pipeBuilt{};
            bool answered{};
            bool replied{};
            bool callReturned{};
        };

        using RowCall = std::function<void(std::vector<Arg> const&, std::wstring&)>;

        unsigned g_endpointSequence = 0;

        // Runs one production call against the peer and reports both the frame the GUI
        // actually wrote and the message the method handed back to its caller.
        Outcome Drive(RowCall const& call, std::vector<Arg> const& args)
        {
            Outcome outcome;
            std::wstring const endpoint = std::wstring{ EndpointPrefix }
                + std::to_wstring(GetCurrentProcessId()) + L"-"
                + std::to_wstring(++g_endpointSequence);
            ErrorPeer peer{ endpoint };
            outcome.pipeBuilt = peer.Available();
            if (!outcome.pipeBuilt) {
                return outcome;
            }
            peer.Start();
            SetEnvironmentVariableW(EndpointVariable, endpoint.c_str());
            // The production call runs on a thread of its own, for two reasons.
            //
            // PooledPipe caches one connection per calling thread, so running every row on
            // the probe thread makes row two and beyond talk down the endpoint that row one
            // opened - a peer that was destroyed when that row finished. Each row gets its
            // own thread, therefore its own connection, therefore the endpoint named for it.
            //
            // The join is bounded as well, which is what keeps a method that never returns a
            // failed row instead of a hung probe. The worker only ever touches state owned by
            // the shared context, never by this frame, so abandoning it on a timeout cannot
            // leave it pointing at memory that has gone away.
            struct Attempt
            {
                std::wstring reported;
                std::atomic<bool> done{ false };
            };
            auto const attempt = std::make_shared<Attempt>();
            std::thread worker{ [attempt, call, args] {
                try {
                    call(args, attempt->reported);
                }
                catch (std::exception const& error) {
                    if (attempt->reported.empty()) {
                        try {
                            attempt->reported = Wide(error.what());
                        }
                        catch (std::exception const&) {
                            attempt->reported = L"unreadable IPC failure";
                        }
                    }
                }
                catch (...) {
                    if (attempt->reported.empty()) {
                        attempt->reported = L"unknown IPC failure";
                    }
                }
                attempt->done.store(true, std::memory_order_release);
            } };
            for (DWORD waited = 0; waited < ClientWaitMs
                && !attempt->done.load(std::memory_order_acquire); waited += 25u) {
                Sleep(25u);
            }
            const bool returned = attempt->done.load(std::memory_order_acquire);
            outcome.callReturned = returned;
            if (returned) {
                worker.join();
                outcome.reported = attempt->reported;
            }
            else {
                outcome.reported = L"the client call did not return";
            }
            // A call that never came back cannot answer, and waiting the full peer window
            // for it would only slow the probe down without changing the verdict.
            outcome.answered = returned && peer.Wait(ConnectWaitMs + 2u * IoWaitMs + 2000u);
            if (outcome.answered) {
                outcome.replied = peer.Replied();
                outcome.frame = peer.Frame();
            }
            return outcome;
        }

        omni::ipc::SearchRequest BuildSearchRequest(std::vector<Arg> const& args)
        {
            omni::ipc::SearchRequest request;
            request.query = ArgValue(args, L"query");
            request.topK = ArgSize(args, L"top_k");
            for (std::wstring const& filter : ArgValues(args, L"filter")) {
                const std::size_t colon = filter.find(L':');
                if (colon == std::wstring::npos) {
                    continue;
                }
                std::wstring const kind = filter.substr(0, colon);
                std::wstring const value = filter.substr(colon + 1);
                if (kind == L"Extension") {
                    request.filters.extensions.push_back(value);
                }
                else if (kind == L"Kind") {
                    request.filters.kinds.push_back(value);
                }
                else if (kind == L"RootId") {
                    if (auto const number = Decimal(value)) {
                        request.filters.rootId = *number;
                    }
                }
                else if (kind == L"MTimeStart") {
                    if (auto const number = Decimal(value)) {
                        request.filters.modifiedAfterMs = *number;
                    }
                }
                else if (kind == L"MTimeEnd") {
                    if (auto const number = Decimal(value)) {
                        request.filters.modifiedBeforeMs = *number;
                    }
                }
                else if (kind == L"PathPrefix") {
                    request.filters.pathPrefix = value;
                }
            }
            if (auto const fuzzy = Decimal(ArgValue(args, L"fuzzy"))) {
                request.options.fuzzy = *fuzzy != 0u;
            }
            if (auto const semantic = Decimal(ArgValue(args, L"semantic"))) {
                request.options.semantic = *semantic != 0u;
            }
            return request;
        }

        std::array<std::uint8_t, 32> ContentToken(std::vector<Arg> const& args)
        {
            std::array<std::uint8_t, 32> token{};
            if (auto const bytes = HexBytes(ArgValue(args, L"token"))) {
                if (bytes->size() == token.size()) {
                    std::copy(bytes->begin(), bytes->end(), token.begin());
                }
            }
            return token;
        }

        // One entry per fixture row.  The handler calls the public method the GUI uses for
        // that request and, where the method has an error channel, passes `reported`
        // straight into it, so the check that follows is about the real reporting path.
        std::map<std::wstring, RowCall> RowHandlers()
        {
            using omni::ipc::SearchClient;
            return std::map<std::wstring, RowCall>{
            { L"list_roots", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.ListRoots();
            } },
            { L"index_status", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.GetIndexStatus();
            } },
            { L"get_setting", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.GetSetting(ArgValue(args, L"key"));
            } },
            { L"put_setting", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.PutSetting(ArgValue(args, L"key"),
                    ArgValue(args, L"value"));
            } },
            { L"delete_setting", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.DeleteSetting(ArgValue(args, L"key"));
            } },
            { L"add_root", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.AddRoot(ArgValue(args, L"root"),
                    ArgValue(args, L"label"));
            } },
            { L"remove_root", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.RemoveRoot(static_cast<std::int64_t>(
                    ArgNumber(args, L"id")));
            } },
            { L"set_root_enabled", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetRoot(static_cast<std::int64_t>(
                    ArgNumber(args, L"id")), true);
            } },
            { L"set_root_disabled", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetRoot(static_cast<std::int64_t>(
                    ArgNumber(args, L"id")), false);
            } },
            { L"index_pause", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.PauseIndexing();
            } },
            { L"index_resume", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.ResumeIndexing();
            } },
            { L"index_rescan_root", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.RescanRoot(static_cast<std::int64_t>(
                    ArgNumber(args, L"root_id")));
            } },
            { L"index_reconcile_root", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.ReconcileRoot(static_cast<std::int64_t>(
                    ArgNumber(args, L"root_id")));
            } },
            { L"index_include_hidden", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetIncludeHidden(ArgFlag(args, L"value"));
            } },
            { L"index_analysis_lanes", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetAnalysisLanes(
                    ArgFlag(args, L"l2"),
                    ArgFlag(args, L"l2_clip"),
                    ArgFlag(args, L"video_frames"),
                    ArgNumber(args, L"video_asr_seconds"),
                    ArgFlag(args, L"concepts"));
            } },
            { L"index_exclude_dirs", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetExcludeDirs(Split(ArgValue(args, L"dirs"),
                    L';'));
            } },
            { L"index_mode_quiet", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetIndexMode(ArgValue(args, L"mode"));
            } },
            { L"index_mode_auto", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.SetIndexMode(ArgValue(args, L"mode"));
            } },
            { L"cancel_search", [](std::vector<Arg> const& args, std::wstring&) {
                SearchClient client; client.CancelSearch(ArgNumber(args, L"request_id"));
            } },
            { L"capabilities", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.Capabilities();
            } },
            { L"clear_preview_cache", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.ClearPreviewCache();
            } },
            // The two lifecycle drivers take no arguments on purpose.  Ping's client_version
            // is a compiled-in literal on both sides, and the byte-exact frame comparison
            // below already pins those bytes, so replaying the arg column here would only
            // re-check a value the row is already checking harder.
            { L"ping", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.Ping();
            } },
            { L"shutdown", [](std::vector<Arg> const&, std::wstring&) {
                SearchClient client; client.ShutdownDaemon();
            } },
            { L"put_file_note", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.PutFileNote(ArgValue(args, L"path"),
                    ArgValue(args, L"title"), ArgValue(args, L"body"), reported);
            } },
            { L"get_file_note", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.GetFileNote(ArgValue(args, L"path"), reported);
            } },
            { L"delete_file_note", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.DeleteFileNote(ArgValue(args, L"path"), reported);
            } },
            { L"put_file_favorite", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.PutFileFavorite(ArgValue(args, L"path"),
                    ArgFlag(args, L"favorite"), reported);
            } },
            { L"clear_file_favorite", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.PutFileFavorite(ArgValue(args, L"path"),
                    ArgFlag(args, L"favorite"), reported);
            } },
            { L"get_file_favorite", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.GetFileFavorite(ArgValue(args, L"path"), reported);
            } },
            { L"put_file_tag", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.PutFileTag(ArgValue(args, L"path"),
                    ArgValue(args, L"tag"), reported);
            } },
            { L"delete_file_tag", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.DeleteFileTag(ArgValue(args, L"path"),
                    ArgValue(args, L"tag"), reported);
            } },
            { L"get_file_tags", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.GetFileTags(ArgValue(args, L"path"), reported);
            } },
            { L"list_collections", [](std::vector<Arg> const&, std::wstring& reported) {
                SearchClient client; client.ListCollections(reported);
            } },
            { L"get_file_collections", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.GetFileCollections(ArgValue(args, L"path"),
                    reported);
            } },
            { L"add_file_to_collection", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                SearchClient client; client.AddFileToCollection(static_cast<std::int64_t>(
                    ArgNumber(args, L"collection_id")), ArgValue(args, L"path"), reported);
            } },
            { L"remove_file_from_collection", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                SearchClient client; client.RemoveFileFromCollection(static_cast<std::int64_t>(
                    ArgNumber(args, L"collection_id")), ArgValue(args, L"path"), reported);
            } },
            { L"create_collection", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.CreateCollection(ArgValue(args, L"title"),
                    reported);
            } },
            { L"list_smart_collections", [](std::vector<Arg> const&, std::wstring& reported) {
                SearchClient client; client.ListSmartCollections(reported);
            } },
            { L"put_smart_collection", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                omni::ipc::SavedSearch search;
                search.title = ArgValue(args, L"title");
                search.query = ArgValue(args, L"query");
                search.filter = ArgValue(args, L"filter");
                search.view = ArgValue(args, L"view");
                SearchClient client; client.PutSmartCollection(search, reported);
            } },
            { L"put_smart_collection_bare", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                omni::ipc::SavedSearch search;
                search.title = ArgValue(args, L"title");
                search.query = ArgValue(args, L"query");
                SearchClient client; client.PutSmartCollection(search, reported);
            } },
            { L"delete_smart_collection", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                SearchClient client; client.DeleteSmartCollection(static_cast<std::int64_t>(
                    ArgNumber(args, L"id")), reported);
            } },
            { L"duplicates", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.FindDuplicates(ArgNumber(args, L"root_id"),
                    ArgNumber(args, L"object_id"), ArgSize(args, L"top_k"), reported);
            } },
            { L"similar_to", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.FindSimilar(ArgNumber(args, L"root_id"),
                    ArgNumber(args, L"object_id"), ArgSize(args, L"top_k"), reported);
            } },
            { L"photo_similar", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.FindPhotoSimilar(ArgNumber(args, L"root_id"),
                    ArgNumber(args, L"object_id"), ArgSize(args, L"top_k"), reported);
            } },
            { L"video_similar", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.FindVideoSimilar(ArgNumber(args, L"root_id"),
                    ArgNumber(args, L"object_id"), ArgSize(args, L"top_k"), reported);
            } },
            { L"time_neighbors", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.FindTimeNeighbors(ArgNumber(args, L"root_id"),
                    ArgNumber(args, L"object_id"), ArgSigned(args, L"window_ms"),
                    ArgSize(args, L"top_k"), reported);
            } },
            { L"content_group", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.ExpandContentGroup(ContentToken(args),
                    ArgSize(args, L"top_k"), reported);
            } },
            { L"reanalyze_object", [](std::vector<Arg> const& args, std::wstring& reported) {
                omni::ipc::ReanalyzeJobStatus status;
                SearchClient client;
                client.ReanalyzeObject(ArgNumber(args, L"root_id"),
                    ArgNumber(args, L"object_id"), status, reported);
            } },
            { L"hierarchy_dirs", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.HierarchyDirs(ArgValue(args, L"query"),
                    ArgSize(args, L"top_k"), reported);
            } },
            { L"photo_preview", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; client.RequestPhotoPreview(ArgValue(args, L"path"),
                    reported);
            } },
            { L"document_preview", [](std::vector<Arg> const& args, std::wstring& reported) {
                omni::ipc::DocumentPreviewRequest request;
                request.rootId = ArgNumber(args, L"root_id");
                request.objectId = ArgNumber(args, L"object_id");
                request.path = ArgValue(args, L"path");
                // Optional identity guards follow key presence: the fixture
                // omits a key to mean `None`, so a present key is `Some` --
                // that is exactly what postcard writes (1 + varint vs 0).
                if (ArgHas(args, L"expected_size")) {
                    request.expectedSize = ArgNumber(args, L"expected_size");
                }
                if (ArgHas(args, L"expected_mtime_ms")) {
                    request.expectedMtimeMs = ArgSigned(args, L"expected_mtime_ms");
                }
                if (!ArgValue(args, L"segment_id").empty()) {
                    request.segmentId = ArgNumber(args, L"segment_id");
                }
                request.locator = ParsePreviewLocator(args);
                request.mode = ArgValue(args, L"mode") == L"render"
                    ? omni::ipc::DocumentPreviewMode::RenderPage
                    : omni::ipc::DocumentPreviewMode::TextContext;
                request.maxChars = static_cast<std::uint32_t>(ArgNumber(args, L"max_chars"));
                omni::ipc::DocumentPreviewContent content;
                SearchClient client;
                client.RequestDocumentPreview(request, content, reported);
            } },
            { L"model_status", [](std::vector<Arg> const&, std::wstring& reported) {
                SearchClient client; client.QueryModelStatus(reported);
            } },
            { L"model_download_start", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                SearchClient client; client.StartModelDownload(
                    Split(ArgValue(args, L"ids"), L';'), ArgValue(args, L"source"),
                    ArgValue(args, L"mirror"), reported);
            } },
            { L"model_download_cancel", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                SearchClient client; client.CancelModelDownload(
                    Split(ArgValue(args, L"ids"), L';'), reported);
            } },
            { L"model_download_status", [](std::vector<Arg> const&, std::wstring& reported) {
                SearchClient client; client.QueryModelDownloadStatus(reported);
            } },
            { L"search_filtered", [](std::vector<Arg> const& args, std::wstring& reported) {
                SearchClient client; reported = client.SearchFiltered(
                    BuildSearchRequest(args)).error;
            } },
            { L"stream_search_filtered", [](std::vector<Arg> const& args,
                    std::wstring& reported) {
                SearchClient client;
                reported = client.StreamSearchFiltered(BuildSearchRequest(args),
                    [](omni::ipc::SearchReply const&) {}).error;
            } },
            };
        }
        void ZeroRequestId(std::vector<std::uint8_t>& frame)
        {
            if (frame.size() < wire::HeaderLength) {
                return;
            }
            for (unsigned index = 0; index < 8u; ++index) {
                frame[10u + index] = 0u;
            }
        }

        // The golden keeps the request-id column zero because that field belongs to the
        // client, so the comparison masks it -- and separately insists the GUI filled it in,
        // otherwise masking would be hiding a client that never assigns an id.
        bool RequestIdIsOwned(std::vector<std::uint8_t> const& frame)
        {
            if (frame.size() < wire::HeaderLength) {
                return false;
            }
            for (unsigned index = 0; index < 8u; ++index) {
                if (frame[10u + index] != 0u) {
                    return true;
                }
            }
            return false;
        }

        std::size_t FirstDifference(std::vector<std::uint8_t> const& actual,
            std::vector<std::uint8_t> const& expected)
        {
            const std::size_t shared = std::min(actual.size(), expected.size());
            for (std::size_t index = 0; index < shared; ++index) {
                if (actual[index] != expected[index]) {
                    return index;
                }
            }
            return actual.size() == expected.size() ? std::numeric_limits<std::size_t>::max()
                : shared;
        }

        std::uint64_t LittleEndian16(std::vector<std::uint8_t> const& frame, std::size_t offset)
        {
            if (frame.size() < offset + 2u) {
                return 0;
            }
            return static_cast<std::uint64_t>(frame[offset])
                | (static_cast<std::uint64_t>(frame[offset + 1u]) << 8);
        }

        bool IsAscii(std::wstring const& text)
        {
            for (wchar_t const character : text) {
                if (character < 32 || character > 126) {
                    return false;
                }
            }
            return true;
        }

        void CheckRow(bool condition, wchar_t const* what, std::wstring const& row,
            std::wstring const& detail = std::wstring{})
        {
            Check(condition, (std::wstring{ what } + L"_" + row).c_str(), detail);
        }

        void PairVariant(Fixture const& fixture, wchar_t const* prefix,
            std::wstring const& name, std::uint64_t actual, std::set<std::wstring>& consumed,
            std::set<std::uint64_t>& messageTypes)
        {
            CheckConstant(fixture, (std::wstring{ prefix } + name).c_str(), actual, consumed,
                messageTypes);
        }

        void CheckConstants(Fixture const& fixture, std::set<std::wstring>& consumed,
            std::set<std::uint64_t>& messageTypes)
        {
            auto const& c = fixture;
            CheckConstant(c, L"HEADER_LEN", wire::HeaderLength, consumed, messageTypes);
            CheckConstant(c, L"MAX_PAYLOAD_LEN", wire::MaxPayloadLength, consumed, messageTypes);
            CheckConstant(c, L"SEARCH_HIT_DUPLICATE_SAMPLE_MAX",
                wire::MaxDuplicateSamplesPerHit, consumed, messageTypes);
            CheckConstant(c, L"PROTOCOL_MAJOR", wire::ProtocolMajor, consumed, messageTypes);
            CheckConstant(c, L"PROTOCOL_MINOR", wire::ProtocolMinor, consumed, messageTypes);
            CheckConstant(c, L"MAX_STREAM_FRAMES", wire::MaxStreamFrames, consumed, messageTypes);

            // Query-path bounds the GUI enforces before it builds a frame.  Two GUI names
            // can share one daemon bound (the saved-search query and the live query are the
            // same MAX_QUERY_LEN), which is exactly why the pairing is spelled out.
            CheckConstant(c, L"MAX_QUERY_LEN", wire::MaxQueryLength, consumed, messageTypes);
            CheckConstant(c, L"MAX_QUERY_LEN", wire::MaxSavedQueryBytes, consumed, messageTypes);
            CheckConstant(c, L"MAX_TOP_K", wire::MaxTopK, consumed, messageTypes);
            CheckConstant(c, L"MAX_PREVIEW_CHARS", wire::MaxPreviewChars, consumed, messageTypes);
            // The client header keeps its own copy because it cannot include
            // ProtocolContract.h; pairing both against the backend value is what
            // keeps that copy honest.
            CheckConstant(c, L"MAX_PREVIEW_CHARS", omni::ipc::MaxDocumentPreviewChars, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_PREVIEW_SEGMENTS", wire::MaxPreviewSegments, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_PREVIEW_SECTION_LEN", wire::MaxPreviewSectionLength, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_ROOTS", wire::MaxRoots, consumed, messageTypes);
            CheckConstant(c, L"MAX_EXCLUDE_RULES", wire::MaxExcludeRules, consumed, messageTypes);
            CheckConstant(c, L"MAX_PATH_LEN", wire::MaxRequestPathBytes, consumed, messageTypes);
            CheckConstant(c, L"MAX_PATH_LEN", wire::MaxRequestTitleBytes, consumed, messageTypes);
            CheckConstant(c, L"MAX_NOTE_BODY", wire::MaxNoteWriteBytes, consumed, messageTypes);
            CheckConstant(c, L"MAX_LABEL_LEN", wire::MaxSavedTitleBytes, consumed, messageTypes);
            CheckConstant(c, L"MAX_LABEL_LEN", wire::MaxCollectionTitleBytes, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_FILE_TAG_LEN", wire::MaxRequestTagBytes, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_SMART_VIEW_LEN", wire::MaxSavedViewBytes, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_SEARCH_FILTERS", omni::ipc::MaxSearchFilters, consumed,
                messageTypes);
            CheckConstant(c, L"MAX_EXTENSION_LEN", omni::ipc::MaxExtensionFilterLen, consumed,
                messageTypes);
            // The decoder bound on a collection list is the GUI's own, so the honest check
            // is that it stays bounded rather than that it equals something upstream.
            Check(wire::MaxCollections > 0u && wire::MaxCollections <= wire::MaxTopK,
                L"protocol.gui_only_collection_bound_is_still_bounded",
                L"gui=" + std::to_wstring(wire::MaxCollections));

            CheckConstant(c, L"MSG_ACK", wire::AckMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_ADD_FILE_TO_COLLECTION",
                wire::AddFileToCollectionRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_ADD_ROOT", wire::AddRootRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_BYE", wire::ByeMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_CANCEL_SEARCH", wire::CancelSearchRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_CAPABILITIES", wire::CapabilitiesRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_CAPABILITIES_LIST", wire::CapabilitiesListMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_CLEAR_PREVIEW_CACHE",
                wire::ClearPreviewCacheRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_COLLECTION_LIST", wire::CollectionListMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_COLLECTION_STORED", wire::CollectionStoredMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_CONTENT_GROUP", wire::ContentGroupRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_CONTENT_GROUP_LIST", wire::ContentGroupListMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_CREATE_COLLECTION", wire::CreateCollectionRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_DELETE_FILE_NOTE", wire::DeleteFileNoteRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_DELETE_FILE_TAG", wire::DeleteFileTagRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_DELETE_SETTING", wire::DeleteSettingRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_DELETE_SMART_COLLECTION",
                wire::DeleteSmartCollectionRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_DUPLICATES", wire::DuplicatesRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_DUPLICATE_LIST", wire::DuplicateListMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_ERROR", wire::ErrorMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_FILE_COLLECTIONS_LIST",
                wire::FileCollectionsListMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_FILE_FAVORITE_REPLY", wire::FileFavoriteReplyMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_FILE_NOTE_REPLY", wire::FileNoteReplyMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_FILE_TAGS_REPLY", wire::FileTagsReplyMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_GET_FILE_COLLECTIONS",
                wire::GetFileCollectionsRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_GET_FILE_FAVORITE", wire::GetFileFavoriteRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_GET_FILE_NOTE", wire::GetFileNoteRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_GET_FILE_TAGS", wire::GetFileTagsRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_GET_SETTING", wire::GetSettingRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_HIERARCHY_DIRS", wire::HierarchyDirsRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_HIERARCHY_DIR_LIST", wire::HierarchyDirListMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_INDEX_CONTROL", wire::IndexControlRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_INDEX_STATUS", wire::IndexStatusRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_INDEX_STATUS", wire::IndexInfoMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_DOCUMENT_PREVIEW", wire::DocumentPreviewRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_DOCUMENT_PREVIEW_REPLY",
                wire::DocumentPreviewReplyMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_CANCEL_DOCUMENT_PREVIEW",
                wire::CancelDocumentPreviewRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_LIST_COLLECTIONS", wire::ListCollectionsRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_LIST_ROOTS", wire::ListRootsRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_LIST_SMART_COLLECTIONS",
                wire::ListSmartCollectionsRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_MODEL_DOWNLOAD_CANCEL",
                wire::ModelDownloadCancelMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_MODEL_DOWNLOAD_START",
                wire::ModelDownloadStartMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_MODEL_DOWNLOAD_STATUS",
                wire::ModelDownloadStatusMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_MODEL_DOWNLOAD_STATUS_REPLY",
                wire::ModelDownloadStatusReplyMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_MODEL_STATUS", wire::ModelStatusRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_MODEL_STATUS_REPLY", wire::ModelStatusReplyMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_NOTE_REPLY", wire::NoteReplyMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_OBJECT_STATUS", wire::ObjectStatusRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_OBJECT_STATUS_REPLY", wire::ObjectStatusReplyMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_REANALYZE_OBJECT",
                wire::ReanalyzeObjectRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_REANALYZE_OBJECT_REPLY",
                wire::ReanalyzeObjectReplyMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_PHOTO_PREVIEW", wire::PhotoPreviewRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_PHOTO_PREVIEW_PATH", wire::PreviewPathMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_PHOTO_SIMILAR", wire::PhotoSimilarRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_PHOTO_SIMILAR_LIST", wire::PhotoSimilarListMessageType,
                consumed, messageTypes);
            // Lifecycle pair: the settings-window lamp sends Ping and accepts Pong, so both
            // numbers belong to the contract even though neither carries user data.
            CheckConstant(c, L"MSG_PING", wire::PingRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_PONG", wire::PongMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_PUT_FILE_FAVORITE", wire::PutFileFavoriteRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_PUT_FILE_NOTE", wire::PutFileNoteRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_PUT_FILE_TAG", wire::PutFileTagRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_PUT_SETTING", wire::PutSettingRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_PUT_SMART_COLLECTION",
                wire::PutSmartCollectionRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_REMOVE_FILE_FROM_COLLECTION",
                wire::RemoveFileFromCollectionRequestMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_REMOVE_ROOT", wire::RemoveRootRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_ROOT_LIST", wire::RootListMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_SEARCH_FILTERED", wire::SearchFilteredMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_SEARCH_REPLY", wire::SearchReplyMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_SET_ROOT", wire::SetRootRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_SETTING", wire::SettingMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_SHUTDOWN", wire::ShutdownRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_SIMILAR_LIST", wire::SimilarListMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_SIMILAR_TO", wire::SimilarToRequestMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_SMART_COLLECTION_LIST", wire::SmartCollectionListMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_STREAM_BATCH", wire::StreamBatchMessageType, consumed,
                messageTypes);
            CheckConstant(c, L"MSG_STREAM_SEARCH_FILTERED_OPTIONS",
                wire::StreamSearchFilteredMessageType, consumed, messageTypes);
            CheckConstant(c, L"MSG_TIME_NEIGHBORS", wire::TimeNeighborsRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_VIDEO_SIMILAR", wire::VideoSimilarRequestMessageType,
                consumed, messageTypes);
            CheckConstant(c, L"MSG_VIDEO_SIMILAR_LIST", wire::VideoSimilarListMessageType,
                consumed, messageTypes);
        }
        // The variant index is the first varint of every payload, and postcard assigns it
        // from declaration order -- so adding or reordering a Request/Response arm in Rust
        // silently renumbers everything after it.  Pairing each index the GUI encodes with
        // the backend's own table is the only way to notice that from this side.
        void CheckVariants(Fixture const& fixture, std::set<std::wstring>& consumed,
            std::set<std::uint64_t>& messageTypes)
        {
            PairVariant(fixture, L"REQUEST_VARIANT_", L"AddFileToCollection",
                wire::RequestAddFileToCollection, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"AddRoot",
                wire::RequestAddRoot, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"CancelSearch",
                wire::RequestCancelSearch, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"Capabilities",
                wire::RequestCapabilities, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ClearPreviewCache",
                wire::RequestClearPreviewCache, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ContentGroup",
                wire::RequestContentGroup, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"CreateCollection",
                wire::RequestCreateCollection, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"DeleteFileNote",
                wire::RequestDeleteFileNote, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"DeleteFileTag",
                wire::RequestDeleteFileTag, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"DeleteSetting",
                wire::RequestDeleteSetting, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"DeleteSmartCollection",
                wire::RequestDeleteSmartCollection, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"Duplicates",
                wire::RequestDuplicates, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"GetFileCollections",
                wire::RequestGetFileCollections, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"GetFileFavorite",
                wire::RequestGetFileFavorite, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"GetFileNote",
                wire::RequestGetFileNote, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"GetFileTags",
                wire::RequestGetFileTags, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"GetSetting",
                wire::RequestGetSetting, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ObjectStatus",
                wire::RequestObjectStatus, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"DocumentPreview",
                wire::RequestDocumentPreview, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ReanalyzeObject",
                wire::RequestReanalyzeObject, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"CancelDocumentPreview",
                wire::RequestCancelDocumentPreview, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"HierarchyDirs",
                wire::RequestHierarchyDirs, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"IndexControl",
                wire::RequestIndexControl, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"IndexStatus",
                wire::RequestIndexStatus, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ListCollections",
                wire::RequestListCollections, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ListRoots",
                wire::RequestListRoots, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ListSmartCollections",
                wire::RequestListSmartCollections, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"ModelStatus",
                wire::RequestModelStatus, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PhotoPreview",
                wire::RequestPhotoPreview, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PhotoSimilar",
                wire::RequestPhotoSimilar, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"Ping",
                wire::RequestPing, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PutFileFavorite",
                wire::RequestPutFileFavorite, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PutFileNote",
                wire::RequestPutFileNote, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PutFileTag",
                wire::RequestPutFileTag, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PutSetting",
                wire::RequestPutSetting, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"PutSmartCollection",
                wire::RequestPutSmartCollection, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"RemoveFileFromCollection",
                wire::RequestRemoveFileFromCollection, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"RemoveRoot",
                wire::RequestRemoveRoot, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"SearchFiltered",
                wire::RequestSearchFiltered, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"Shutdown",
                wire::RequestShutdown, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"SetRoot",
                wire::RequestSetRoot, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"SimilarTo",
                wire::RequestSimilarTo, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"StreamSearchFilteredOptions",
                wire::RequestStreamSearchFilteredOptions, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"TimeNeighbors",
                wire::RequestTimeNeighbors, consumed, messageTypes);
            PairVariant(fixture, L"REQUEST_VARIANT_", L"VideoSimilar",
                wire::RequestVideoSimilar, consumed, messageTypes);

            PairVariant(fixture, L"RESPONSE_VARIANT_", L"Ack",
                wire::ResponseAck, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"Bye",
                wire::ResponseBye, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"CapabilitiesList",
                wire::ResponseCapabilitiesList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"CollectionList",
                wire::ResponseCollectionList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"CollectionStored",
                wire::ResponseCollectionStored, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"ContentGroupList",
                wire::ResponseContentGroupList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"DuplicateList",
                wire::ResponseDuplicateList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"Error",
                wire::ResponseError, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"FileCollections",
                wire::ResponseFileCollections, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"FileFavorite",
                wire::ResponseFileFavorite, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"FileNote",
                wire::ResponseFileNote, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"FileTags",
                wire::ResponseFileTags, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"HierarchyDirList",
                wire::ResponseHierarchyDirList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"IndexInfo",
                wire::ResponseIndexInfo, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"ModelStatus",
                wire::ResponseModelStatus, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"NoteStored",
                wire::ResponseNoteStored, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"PhotoSimilarList",
                wire::ResponsePhotoSimilarList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"Pong",
                wire::ResponsePong, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"PreviewPath",
                wire::ResponsePreviewPath, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"RootList",
                wire::ResponseRootList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"SearchFound",
                wire::ResponseSearchFound, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"Setting",
                wire::ResponseSetting, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"ObjectStatus",
                wire::ResponseObjectStatus, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"DocumentPreviewContent",
                wire::ResponseDocumentPreviewContent, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"ReanalyzeStatus",
                wire::ResponseReanalyzeStatus, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"SimilarList",
                wire::ResponseSimilarList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"SmartCollectionList",
                wire::ResponseSmartCollectionList, consumed, messageTypes);
            PairVariant(fixture, L"RESPONSE_VARIANT_", L"VideoSimilarList",
                wire::ResponseVideoSimilarList, consumed, messageTypes);
            // IndexControl carries a discriminant of its own inside the payload, and the
            // filter kinds are written as SearchFilter discriminants.  Both are enums the
            // GUI mirrors by hand.  INDEX_ACTION_RescanAll stays unpaired on purpose: the
            // GUI has no call for it, so asserting a number for an unused action would be a
            // constant nobody exercises.
            CheckConstant(fixture, L"INDEX_ACTION_Pause", wire::IndexActionPause, consumed,
                messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_Resume", wire::IndexActionResume, consumed,
                messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_RescanRoot", wire::IndexActionRescanRoot,
                consumed, messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_ReconcileRoot", wire::IndexActionReconcileRoot,
                consumed, messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_SetIncludeHidden",
                wire::IndexActionSetIncludeHidden, consumed, messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_SetAnalysisLanes",
                wire::IndexActionSetAnalysisLanes, consumed, messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_SetExcludeDirs", wire::IndexActionSetExcludeDirs,
                consumed, messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_SetIndexMode", wire::IndexActionSetIndexMode,
                consumed, messageTypes);
            CheckConstant(fixture, L"INDEX_ACTION_SetIdlePolicy",
                wire::IndexActionSetIdlePolicy, consumed, messageTypes);

            CheckConstant(fixture, L"SEARCH_FILTER_Extension", wire::SearchFilterExtension,
                consumed, messageTypes);
            CheckConstant(fixture, L"SEARCH_FILTER_RootId", wire::SearchFilterRootId, consumed,
                messageTypes);
            CheckConstant(fixture, L"SEARCH_FILTER_Kind", wire::SearchFilterKind, consumed,
                messageTypes);
            CheckConstant(fixture, L"SEARCH_FILTER_MTimeStart", wire::SearchFilterMTimeStart,
                consumed, messageTypes);
            CheckConstant(fixture, L"SEARCH_FILTER_MTimeEnd", wire::SearchFilterMTimeEnd,
                consumed, messageTypes);
            CheckConstant(fixture, L"SEARCH_FILTER_PathPrefix", wire::SearchFilterPathPrefix,
                consumed, messageTypes);
        }
    }

    // The IndexStatus *response* payloads are produced by the backend's own
    // postcard serializer (responses.txt), so this drives the production
    // decoder with bytes no one transcribed by hand.  Every row in
    // requests.txt answers with Response::Error, which is exactly why RC8's
    // added RootStatus tail escaped: a per-record field change cannot be
    // caught by a probe that never decodes a real record.  The multi-root
    // payload is the regression -- root two only lands correctly if root
    // one's trailing hash pair was consumed.
    void CheckIndexStatusResponses(std::wstring const& root)
    {
        auto const body = protocol::ReadTextFile(root + L"\\" + protocol::ResponsesName);
        Check(body.has_value(), L"protocol.responses_fixture_is_readable",
            L"path=" + root + L"\\" + protocol::ResponsesName);
        if (!body) {
            return;
        }

        std::map<std::wstring, std::vector<std::uint8_t>> payloads;
        unsigned malformed = 0;
        for (std::wstring const& raw : protocol::SplitLines(*body)) {
            std::wstring const line = protocol::Trim(raw);
            if (line.empty() || line[0] == L'#') {
                continue;
            }
            std::vector<std::wstring> const columns = protocol::Split(line, L'|');
            if (columns.size() != 2u) {
                ++malformed;
                continue;
            }
            std::wstring const name = protocol::Trim(columns[0]);
            auto const bytes = protocol::HexBytes(protocol::Trim(columns[1]));
            if (name.empty() || !bytes || bytes->empty()) {
                ++malformed;
                continue;
            }
            payloads[name] = *bytes;
        }
        Check(malformed == 0u, L"protocol.responses_fixture_is_well_formed",
            L"malformed=" + std::to_wstring(malformed));
        Check(payloads.count(L"index_status_empty") != 0u
            && payloads.count(L"index_status_single_root") != 0u
            && payloads.count(L"index_status_multi_root") != 0u
            && payloads.count(L"index_status_v43_multi_root") != 0u,
            L"protocol.responses_fixture_covers_the_index_status_shapes",
            L"rows=" + std::to_wstring(payloads.size()));
        if (payloads.count(L"index_status_empty") == 0u
            || payloads.count(L"index_status_single_root") == 0u
            || payloads.count(L"index_status_multi_root") == 0u
            || payloads.count(L"index_status_v43_multi_root") == 0u) {
            return;
        }

        std::wstring decodeError;
        auto const decode = [&payloads, &decodeError](wchar_t const* name, std::uint16_t minor)
            -> std::optional<omni::ipc::IndexStatus>
        {
            decodeError.clear();
            try {
                return omni::ipc::SearchClient::DecodeIndexStatusPayload(
                    payloads.at(name), minor);
            }
            catch (std::exception const& error) {
                decodeError = protocol::Wide(error.what());
                return std::nullopt;
            }
        };

        auto const empty = decode(L"index_status_empty", protocol::wire::ProtocolMinor);
        Check(empty.has_value() && empty->roots.empty(),
            L"protocol.index_status_empty_has_no_roots",
            empty ? std::wstring{ L"decoded" } : std::wstring{ L"refused: " } + decodeError);
        Check(empty.has_value() && !empty->mediaToolsKnown
                && !empty->ffmpegAvailable && !empty->ffprobeAvailable,
            L"protocol.index_status_empty_reports_absent_media_tools",
            empty ? std::wstring{ L"known=" } + std::to_wstring(empty->mediaToolsKnown)
                    + L" ffmpeg=" + std::to_wstring(empty->ffmpegAvailable)
                    + L" ffprobe=" + std::to_wstring(empty->ffprobeAvailable)
                : std::wstring{ L"refused" });
        auto const single = decode(L"index_status_single_root",
            protocol::wire::ProtocolMinor);
        Check(single.has_value() && single->roots.size() == 1u,
            L"protocol.index_status_single_root_decodes",
            single ? L"roots=" + std::to_wstring(single->roots.size())
                : std::wstring{ L"refused" });
        if (single && single->roots.size() == 1u) {
            omni::ipc::IndexRootStatus const& first = single->roots[0];
            Check(first.id == 1 && first.path == L"z:\\",
                L"protocol.index_status_single_root_identity_is_intact",
                L"id=" + std::to_wstring(first.id) + L" path=" + first.path);
            Check(first.indexedFiles == 1200u && first.expectedFiles == 2000u
                && first.skippedFiles == 13u,
                L"protocol.index_status_single_root_census_is_intact",
                L"indexed=" + std::to_wstring(first.indexedFiles) + L" expected="
                + std::to_wstring(first.expectedFiles) + L" skipped="
                + std::to_wstring(first.skippedFiles));
            Check(first.hashSamples == 7u && first.hashFailures == 2u,
                L"protocol.index_status_single_root_hash_pair_is_read",
                L"samples=" + std::to_wstring(first.hashSamples) + L" failures="
                + std::to_wstring(first.hashFailures));
            Check(first.excludedFiles == 5u,
                L"protocol.index_status_single_root_excluded_subset_is_read",
                L"excluded=" + std::to_wstring(first.excludedFiles));
        }

        // RC8 regression: two roots with distinct trailing pairs.  If root
        // one's pair is skipped, the second root's id is read as its sample
        // count and every field after it is garbage, so the second root's
        // identity and both pairs have to be checked -- "did not throw" is
        // not enough.
        auto const multi = decode(L"index_status_multi_root",
            protocol::wire::ProtocolMinor);
        Check(multi.has_value() && multi->roots.size() == 2u,
            L"protocol.index_status_multi_root_decodes",
            multi ? L"roots=" + std::to_wstring(multi->roots.size())
                : std::wstring{ L"refused" });
        if (multi && multi->roots.size() == 2u) {
            omni::ipc::IndexRootStatus const& second = multi->roots[1];
            Check(second.id == 2 && second.path == L"w:\\downloads\\complete\\",
                L"protocol.index_status_multi_root_second_root_is_intact",
                L"id=" + std::to_wstring(second.id) + L" path=" + second.path);
            Check(multi->roots[0].hashSamples == 7u
                && multi->roots[0].hashFailures == 2u
                && second.hashSamples == 13u && second.hashFailures == 0u,
                L"protocol.index_status_multi_root_hash_pairs_do_not_desynchronise",
                L"first=" + std::to_wstring(multi->roots[0].hashSamples) + L"/"
                + std::to_wstring(multi->roots[0].hashFailures) + L" second="
                + std::to_wstring(second.hashSamples) + L"/"
                + std::to_wstring(second.hashFailures));
            Check(multi->roots[0].excludedFiles == 5u
                && second.excludedFiles == 3u,
                L"protocol.index_status_multi_root_excluded_subsets_are_read",
                L"first=" + std::to_wstring(multi->roots[0].excludedFiles)
                + L" second=" + std::to_wstring(second.excludedFiles));
        }

        // v44 media-tool tail: availability pair plus two optional paths.
        auto const media = decode(L"index_status_media_tools",
            protocol::wire::ProtocolMinor);
        Check(media.has_value() && media->mediaToolsKnown,
            L"protocol.index_status_media_tools_decodes",
            media ? std::wstring{ L"decoded" } : std::wstring{ L"refused" });
        if (media) {
            Check(media->ffmpegAvailable && media->ffprobeAvailable,
                L"protocol.index_status_media_tools_availability_is_read",
                L"ffmpeg=" + std::to_wstring(media->ffmpegAvailable)
                + L" ffprobe=" + std::to_wstring(media->ffprobeAvailable));
            Check(media->ffmpegPath
                    && *media->ffmpegPath == L"C:\\OmniRepere\\tpa\\ffmpeg.exe"
                    && media->ffprobePath
                    && *media->ffprobePath == L"C:\\OmniRepere\\tpa\\ffprobe.exe",
                L"protocol.index_status_media_tool_paths_are_read",
                media->ffmpegPath.value_or(L"<none>") + L" / "
                + media->ffprobePath.value_or(L"<none>"));
        }
        // A v43 daemon ends the frame before the media tail.  The decoder must
        // leave `mediaToolsKnown` false rather than reporting "not found".
        auto const media_absent = decode(L"index_status_v43_multi_root", 43u);
        Check(media_absent.has_value() && media_absent->roots.size() == 2u
                && !media_absent->mediaToolsKnown,
            L"protocol.index_status_v43_daemon_reports_unknown_media_tools",
            media_absent ? std::wstring{ L"decoded" } : std::wstring{ L"refused: " } + decodeError);

        // The gate is worth pinning both ways: the released RC8 daemon already
        // wrote the pair at v41, so v41 must decode; a pre-RC8 v40 frame,
        // which never wrote it, must not be fed the new per-root field order.
        // A real v42 daemon payload (without the v43 root tail) must still
        // decode; the v43 fixture above must not be used to pretend otherwise.
        auto const at42 = decode(L"index_status_v42_multi_root", 42u);
        Check(at42.has_value() && at42->roots.size() == 2u,
            L"protocol.index_status_v42_daemon_still_decodes",
            at42 ? L"roots=" + std::to_wstring(at42->roots.size())
                : std::wstring{ L"refused" });
        auto const at41 = decode(L"index_status_v42_multi_root", 41u);
        Check(at41.has_value() && at41->roots.size() == 2u,
            L"protocol.index_status_v41_daemon_still_decodes",
            at41 ? L"roots=" + std::to_wstring(at41->roots.size())
                : std::wstring{ L"refused" });
        auto const at40 = decode(L"index_status_v42_multi_root", 40u);
        Check(!at40.has_value(), L"protocol.index_status_v40_daemon_is_not_misread",
            at40 ? L"roots=" + std::to_wstring(at40->roots.size())
                : std::wstring{ L"refused" });
    }

    // Case `protocol`: the GUI's view of the wire, checked against the backend's own truth.
    void RunProtocolContract() {
        std::wstring const root = protocol::FixturesRoot();
        Check(!root.empty(), L"protocol.fixture_directory_was_found", L"hops=8");
        if (root.empty()) {
            return;
        }
        auto const constants = protocol::ReadTextFile(root + L"\\" + protocol::ConstantsName);
        auto const requests = protocol::ReadTextFile(root + L"\\" + protocol::RequestsName);
        Check(constants.has_value(), L"protocol.constants_fixture_is_readable",
            L"path=" + root + L"\\" + protocol::ConstantsName);
        Check(requests.has_value(), L"protocol.requests_fixture_is_readable",
            L"path=" + root + L"\\" + protocol::RequestsName);
        if (!constants || !requests) {
            return;
        }

        protocol::Fixture fixture;
        fixture.root = root;
        bool parsed = true;
        try {
            protocol::ParseConstants(*constants, fixture);
            protocol::ParseRows(*requests, fixture);
        }
        catch (std::exception const&) {
            parsed = false;
        }
        Check(parsed, L"protocol.fixtures_parse_without_throwing");
        if (!parsed) {
            return;
        }
        Check(fixture.malformed == 0u, L"protocol.requests_fixture_is_well_formed",
            L"malformed=" + std::to_wstring(fixture.malformed));
        Check(fixture.numbers.size() >= 100u, L"protocol.constants_fixture_is_substantial",
            L"keys=" + std::to_wstring(fixture.numbers.size()));
        Check(fixture.text.count(L"MAGIC") != 0u
            && fixture.text.at(L"MAGIC") == L"PSIP", L"protocol.magic_matches_the_backend",
            L"backend=" + (fixture.text.count(L"MAGIC") == 0u
                ? std::wstring{ L"<absent>" } : fixture.text.at(L"MAGIC")));

        std::set<std::wstring> consumed;
        std::set<std::uint64_t> messageTypes;
        protocol::CheckConstants(fixture, consumed, messageTypes);
        protocol::CheckVariants(fixture, consumed, messageTypes);
        Check(consumed.size() >= 140u, L"protocol.constant_table_is_comprehensive",
            L"checked=" + std::to_wstring(consumed.size()) + L" of="
            + std::to_wstring(fixture.numbers.size()));
        Check(messageTypes.size() >= 60u, L"protocol.message_types_are_pinned",
            L"types=" + std::to_wstring(messageTypes.size()));

        auto const handlers = protocol::RowHandlers();
        std::set<std::wstring> driven;
        std::size_t validRows = 0;
        for (protocol::Row const& row : fixture.rows) {
            if (!row.valid) {
                continue;
            }
            ++validRows;
            protocol::CheckRow(protocol::IsAscii(row.name), L"row_name_is_ascii", row.name,
                L"name=" + row.name);
            protocol::CheckRow(protocol::JoinArgs(row.args) == row.rawArgs, L"args_round_trip",
                row.name, L"args=" + row.rawArgs);
            std::wstring const shape = L"payload=" + std::to_wstring(row.payload.size())
                + L" frame=" + std::to_wstring(row.frame.size());
            protocol::CheckRow(row.frame.size() == protocol::wire::HeaderLength + row.payload.size()
                && std::equal(row.payload.begin(), row.payload.end(),
                    row.frame.begin() + static_cast<std::ptrdiff_t>(protocol::wire::HeaderLength)),
                L"fixture_is_self_consistent", row.name, shape);
            protocol::CheckRow(row.frame.size() >= 4u && row.frame[0] == 'P' && row.frame[1] == 'S'
                && row.frame[2] == 'I' && row.frame[3] == 'P', L"fixture_frame_has_the_magic",
                row.name, protocol::LimitedHex(row.frame));
            protocol::CheckRow(protocol::LittleEndian16(row.frame, 4u) == protocol::wire::ProtocolMajor
                && row.frame.size() >= 8u
                && row.frame[6u] == static_cast<std::uint8_t>(protocol::wire::ProtocolMinor)
                && row.frame[7u] == 0u, L"fixture_frame_has_the_protocol_version", row.name,
                protocol::LimitedHex(row.frame));
            protocol::CheckRow(protocol::LittleEndian16(row.frame, 8u) == row.messageType,
                L"fixture_frame_carries_the_message_type", row.name,
                L"type=" + std::to_wstring(row.messageType));

            auto const handler = handlers.find(row.name);
            protocol::CheckRow(handler != handlers.end(), L"row_has_a_driver", row.name);
            if (handler == handlers.end()) {
                continue;
            }
            driven.insert(row.name);
            auto const outcome = protocol::Drive(handler->second, row.args);
            protocol::CheckRow(outcome.callReturned, L"client_call_returned", row.name,
                L"within=" + std::to_wstring(protocol::ClientWaitMs) + L"ms");
            protocol::CheckRow(outcome.pipeBuilt && outcome.answered && !outcome.frame.empty(),
                L"pipe_received_the_request", row.name,
                L"built=" + std::to_wstring(outcome.pipeBuilt)
                + L" answered=" + std::to_wstring(outcome.answered)
                + L" replied=" + std::to_wstring(outcome.replied)
                + L" bytes=" + std::to_wstring(outcome.frame.size()));
            protocol::CheckRow(messageTypes.count(row.messageType) != 0u,
                L"message_type_is_pinned_by_a_constant", row.name,
                L"type=" + std::to_wstring(row.messageType));
            protocol::CheckRow(protocol::RequestIdIsOwned(outcome.frame),
                L"request_id_is_owned_by_the_client", row.name,
                L"frame=" + protocol::LimitedHex(outcome.frame));

            std::vector<std::uint8_t> actual = outcome.frame;
            std::vector<std::uint8_t> expected = row.frame;
            protocol::ZeroRequestId(actual);
            protocol::ZeroRequestId(expected);
            const std::size_t difference = protocol::FirstDifference(actual, expected);
            protocol::CheckRow(difference == std::numeric_limits<std::size_t>::max(),
                L"frame_matches_the_backend_golden", row.name,
                L"expected=" + protocol::LimitedHex(expected)
                + L" actual=" + protocol::LimitedHex(actual)
                + L" first_diff=" + (difference == std::numeric_limits<std::size_t>::max()
                    ? std::wstring{ L"none" } : std::to_wstring(difference)));
            protocol::CheckRow(outcome.reported == protocol::DaemonMessage,
                L"daemon_error_reaches_the_caller", row.name, L"reported=" + outcome.reported);
        }

        // Negative control: without this, a comparison that always returned "equal" (a
        // masked byte range, a truncated read) would look like a passing contract.
        for (protocol::Row const& row : fixture.rows) {
            if (!row.valid || row.payload.empty()) {
                continue;
            }
            std::vector<std::uint8_t> tampered = row.frame;
            tampered[protocol::wire::HeaderLength] = static_cast<std::uint8_t>(
                tampered[protocol::wire::HeaderLength] ^ 0xFFu);
            Check(protocol::FirstDifference(tampered, row.frame)
                == protocol::wire::HeaderLength, L"protocol.mismatch_is_detected",
                L"row=" + row.name);
            break;
        }

        Check(validRows == handlers.size(), L"protocol.every_row_has_a_driver",
            L"rows=" + std::to_wstring(validRows) + L" drivers="
            + std::to_wstring(handlers.size()));
        Check(driven.size() == handlers.size(), L"protocol.every_driver_has_a_row",
            L"driven=" + std::to_wstring(driven.size()) + L" drivers="
            + std::to_wstring(handlers.size()));
        CheckIndexStatusResponses(root);
        SetEnvironmentVariableW(protocol::EndpointVariable, nullptr);
    }

    // Preview fast path: the surface copy and the cache ledger, the two halves that can be proven
    // without a window, a file or WIC.
    //
    // The copy is the only place the UI thread touches decoded pixels, so "refuse rather than clip"
    // has to hold one byte either side of every bound -- a backbuffer one byte short would otherwise
    // be an overrun inside someone else's allocation.  The size arithmetic is pinned because what gets
    // allocated is derived from it: a decoder that reports an absurd geometry must be declined rather
    // than believed.
    void RunPreviewSurface()
    {
        auto const make = [](std::uint32_t width, std::uint32_t height, std::size_t pixels)
        {
            insights::PreviewSurface surface;
            surface.width = width;
            surface.height = height;
            surface.pixels.assign(pixels, 0u);
            return surface;
        };
        auto const filled = [&make](std::uint32_t width, std::uint32_t height)
        {
            insights::PreviewSurface surface = make(width, height,
                static_cast<std::size_t>(width) * static_cast<std::size_t>(height) * 4ull);
            for (std::size_t index = 0; index < surface.pixels.size(); ++index) {
                surface.pixels[index] = static_cast<std::uint8_t>(0x10u + index);
            }
            return surface;
        };

        {
            insights::PreviewSurface const surface = filled(2, 2);
            std::vector<std::uint8_t> destination(16, 0);
            Check(insights::CopyPreviewSurfaceTo(surface, destination.data(), destination.size()),
                L"preview_surface.exact_fit_is_copied");
            bool inRowOrder = true;
            for (std::size_t index = 0; index < destination.size(); ++index) {
                inRowOrder = inRowOrder
                    && destination[index] == static_cast<std::uint8_t>(0x10u + index);
            }
            Check(inRowOrder, L"preview_surface.bytes_land_in_row_order");
        }
        {
            insights::PreviewSurface const surface = filled(2, 2);
            std::vector<std::uint8_t> shortBuffer(15, 0);
            Check(!insights::CopyPreviewSurfaceTo(surface, shortBuffer.data(), shortBuffer.size()),
                L"preview_surface.one_byte_short_is_refused");
            Check(shortBuffer.front() == 0 && shortBuffer.back() == 0,
                L"preview_surface.refusal_writes_nothing");
            std::vector<std::uint8_t> longBuffer(17, 0);
            Check(!insights::CopyPreviewSurfaceTo(surface, longBuffer.data(), longBuffer.size()),
                L"preview_surface.oversized_destination_is_refused");
            Check(!insights::CopyPreviewSurfaceTo(surface, nullptr, 16),
                L"preview_surface.null_destination_is_refused");
        }
        {
            insights::PreviewSurface const shortPixels = make(2, 2, 15);
            std::vector<std::uint8_t> destination(16, 0);
            Check(!insights::CopyPreviewSurfaceTo(shortPixels, destination.data(),
                destination.size()), L"preview_surface.stride_below_width_is_refused");
            Check(destination.front() == 0, L"preview_surface.short_pixel_refusal_writes_nothing");
            insights::PreviewSurface const declared = make(8192, 8192, 0);
            std::vector<std::uint8_t> tiny(4, 0);
            Check(!insights::CopyPreviewSurfaceTo(declared, tiny.data(), tiny.size()),
                L"preview_surface.absurd_geometry_is_refused");
            Check(!insights::CopyPreviewSurfaceTo(make(0, 2, 8), tiny.data(), tiny.size()),
                L"preview_surface.zero_width_is_refused");
            Check(!insights::CopyPreviewSurfaceTo(make(2, 0, 8), tiny.data(), tiny.size()),
                L"preview_surface.zero_height_is_refused");
            Check(!insights::CopyPreviewSurfaceTo(make(2, 2, 0), tiny.data(), tiny.size()),
                L"preview_surface.empty_pixels_are_refused");
        }

        auto const scaled = [](std::uint32_t sourceWidth, std::uint32_t sourceHeight,
            std::uint32_t maxEdge, std::uint32_t expectedWidth, std::uint32_t expectedHeight,
            wchar_t const* label)
        {
            std::uint32_t width = 1;
            std::uint32_t height = 1;
            insights::PreviewScaledSize(sourceWidth, sourceHeight, maxEdge, width, height);
            Check(width == expectedWidth && height == expectedHeight, label,
                L"actual=" + std::to_wstring(width) + L"x" + std::to_wstring(height)
                + L" expected=" + std::to_wstring(expectedWidth) + L"x"
                + std::to_wstring(expectedHeight));
        };

        scaled(0, 100, 256, 0, 0, L"preview_surface.zero_source_width_declines");
        scaled(100, 0, 256, 0, 0, L"preview_surface.zero_source_height_declines");
        scaled(100, 100, 0, 0, 0, L"preview_surface.zero_max_edge_declines");
        scaled(120, 90, 256, 120, 90, L"preview_surface.small_source_is_not_upscaled");
        scaled(256, 256, 256, 256, 256, L"preview_surface.source_at_cap_is_exact");
        scaled(256, 257, 256, 256, 256, L"preview_surface.source_one_over_cap_maps_to_cap");
        scaled(1000, 3, 256, 256, 1, L"preview_surface.thin_source_rounds_up_not_to_zero");
        scaled(4000, 3000, 256, 256, 192, L"preview_surface.landscape_long_edge_is_capped");
        scaled(3000, 4000, 256, 192, 256, L"preview_surface.portrait_long_edge_is_capped");
        scaled(100000, 1, 256, 256, 1, L"preview_surface.panorama_keeps_one_row");
        scaled(1, 100000, 256, 1, 256, L"preview_surface.tall_strip_keeps_one_column");
        scaled(100000, 99999, 256, 256, 256, L"preview_surface.near_square_rounds_up_to_cap");
    }

    // Preview cache ledger: the reason a reopened row does not pay for a decode a second time.  A
    // budget is only a budget if the arithmetic behind it is exact, so every acceptance, charge,
    // refund, re-charge and eviction is pinned here -- including the one deliberate asymmetry: the
    // entry the person is looking at is never the entry that gets dropped.
    void RunPreviewCache()
    {
        using Ledger = insights::PreviewCache<int>;
        using Entry = Ledger::Entry;
        auto const key = [](wchar_t const* path, std::uint64_t stamp, std::uint32_t width)
        {
            insights::PreviewCacheKey result;
            result.path = path;
            result.stamp = stamp;
            result.decodeWidth = width;
            return result;
        };

        // Charge arithmetic, checked before any allocation decision could be made from it.
        CheckCount(insights::PreviewDecodedBytes(0, 0), 0u,
            L"preview_cache.zero_dimension_charges_nothing");
        CheckCount(insights::PreviewDecodedBytes(1, 1), 4u,
            L"preview_cache.one_pixel_charges_four_bytes");
        CheckCount(insights::PreviewDecodedBytes(256, 256), 262144u,
            L"preview_cache.charge_is_four_bytes_a_pixel");
        CheckCount(insights::PreviewDecodedBytes(insights::MaxPreviewSurfaceEdge,
            insights::MaxPreviewSurfaceEdge), insights::MaxPreviewSurfaceBytes,
            L"preview_cache.max_edge_charges_exactly_the_ceiling");
        Check(insights::PreviewDecodedBytes(8192, 8192) > insights::MaxPreviewSurfaceBytes,
            L"preview_cache.edge_above_the_ceiling_exceeds_the_budget");
        CheckCount(insights::PreviewDecodedBytes(
            (std::numeric_limits<std::uint32_t>::max)(),
            (std::numeric_limits<std::uint32_t>::max)()), 0u,
            L"preview_cache.overflowing_charge_is_reported_as_zero");

        // The key is an identity, not a display string.
        Check(insights::PreviewCachePathKey(L"\\\\?\\E:\\Pictures\\Bird.JPG")
            == L"e:\\pictures\\bird.jpg",
            L"preview_cache.extended_prefix_and_ascii_case_are_folded");
        Check(insights::PreviewCachePathKey(L"\\??\\E:\\A.JPG") == L"e:\\a.jpg",
            L"preview_cache.nt_prefix_is_folded");
        Check(insights::PreviewCachePathKey(L"E:\\Pictures\\Bird") == L"e:\\pictures\\bird",
            L"preview_cache.plain_path_keeps_its_shape");
        Check(insights::PreviewCachePathKey(std::wstring(L"\\\\?\\E:\\")
            + std::wstring(1, 0x56fe) + L"\\A.JPG") == std::wstring(L"e:\\")
            + std::wstring(1, 0x56fe) + L"\\a.jpg",
            L"preview_cache.non_ascii_segments_are_left_alone");
        {
            const std::uint64_t base = insights::PreviewCacheStamp(10, 20, 30);
            Check(base == insights::PreviewCacheStamp(10, 20, 30),
                L"preview_cache.stamp_is_deterministic");
            Check(base != insights::PreviewCacheStamp(11, 20, 30),
                L"preview_cache.size_change_changes_the_stamp");
            Check(base != insights::PreviewCacheStamp(10, 21, 30),
                L"preview_cache.modified_low_change_changes_the_stamp");
            Check(base != insights::PreviewCacheStamp(10, 20, 31),
                L"preview_cache.modified_high_change_changes_the_stamp");
        }
        // Acceptance: an entry that cannot fit the declared budget is declined, not squeezed in.  The
        // caller still shows the bitmap -- it just cannot promise to remember it.
        {
            Ledger cache(1000, 8);
            std::vector<Entry> evicted;
            Check(!cache.Insert(key(L"a", 1, 256), 0, 1, evicted),
                L"preview_cache.zero_charge_is_declined");
            Check(!cache.Insert(key(L"a", 1, 256), 1001, 1, evicted),
                L"preview_cache.entry_above_budget_is_declined");
            Check(cache.Count() == 0 && cache.Bytes() == 0 && evicted.empty(),
                L"preview_cache.declines_leave_the_ledger_empty");
            Check(cache.Insert(key(L"a", 1, 256), 1000, 7, evicted),
                L"preview_cache.entry_at_budget_is_accepted");
            CheckCount(cache.Bytes(), 1000u, L"preview_cache.accepted_entry_is_charged");
            CheckCount(cache.MaxBytes(), 1000u, L"preview_cache.max_bytes_is_reported");
            CheckCount(cache.MaxEntries(), 8u, L"preview_cache.max_entries_is_reported");
        }
        {
            Ledger cache(1000, 0);
            std::vector<Entry> evicted;
            Check(!cache.Insert(key(L"a", 1, 256), 10, 1, evicted),
                L"preview_cache.zero_entry_cap_declines_every_insert");
            CheckCount(cache.Count(), 0u, L"preview_cache.zero_entry_cap_leaves_the_cache_empty");
        }

        // Lookup identity: the stamp and the decode width are part of the key, so a rewritten file or a
        // different decode width can never be answered from the old surface.
        {
            Ledger cache(10000, 8);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), 100, 11, evicted);
            cache.Insert(key(L"b", 1, 256), 100, 22, evicted);
            Entry* const hit = cache.Find(key(L"a", 1, 256));
            Check(hit != nullptr && hit->value == 11, L"preview_cache.find_returns_the_stored_value");
            Check(cache.Entries().front().key.path == L"a", L"preview_cache.find_promotes_to_the_front");
            Check(cache.Find(key(L"a", 2, 256)) == nullptr, L"preview_cache.stamp_change_is_a_miss");
            Check(cache.Find(key(L"a", 1, 128)) == nullptr, L"preview_cache.decode_width_change_is_a_miss");
            Check(!cache.Contains(key(L"a", 2, 256)), L"preview_cache.contains_follows_the_stamp");
            Check(cache.Contains(key(L"b", 1, 256)), L"preview_cache.contains_sees_the_other_entry");
        }

        // Object identity: a rebuild can hand one path to a new object while size and mtime stay
        // put, so the key carries the objectId and a changed one is a miss rather than a stale
        // picture.  The page and renderer fields keep their own distinctions alongside it.
        {
            Ledger cache(10000, 8);
            std::vector<Entry> evicted;
            insights::PreviewCacheKey old{};
            old.objectId = 7;
            old.path = L"a";
            old.stamp = 1;
            old.decodeWidth = 256;
            insights::PreviewCacheKey fresh = old;
            fresh.objectId = 8;
            cache.Insert(old, 100, 11, evicted);
            Check(cache.Find(fresh) == nullptr, L"preview_cache.object_id_change_is_a_miss");
            Check(cache.Contains(old), L"preview_cache.object_id_keeps_the_old_entry");
            insights::PreviewCacheKey pageTwo = old;
            pageTwo.page = 2;
            insights::PreviewCacheKey renderer = old;
            renderer.rendererVersion = 9;
            Check(cache.Find(pageTwo) == nullptr, L"preview_cache.page_change_is_a_miss");
            Check(cache.Find(renderer) == nullptr, L"preview_cache.renderer_change_is_a_miss");
            Check(cache.Find(old) != nullptr, L"preview_cache.unchanged_identity_still_hits");
        }
        // Eviction: over budget drops the back, and a single slot keeps the newest rather than the
        // oldest -- the row that just arrived is the row the person is looking at.
        {
            Ledger cache(150, 8);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), 100, 1, evicted);
            cache.Insert(key(L"b", 1, 256), 100, 2, evicted);
            CheckCount(evicted.size(), 1u, L"preview_cache.over_budget_insert_evicts_one");
            Check(!evicted.empty() && evicted.front().key.path == L"a",
                L"preview_cache.eviction_takes_the_back");
            Check(cache.Entries().front().key.path == L"b",
                L"preview_cache.visible_front_is_never_evicted");
            CheckCount(cache.Bytes(), 100u, L"preview_cache.eviction_refunds_the_charge");
        }
        {
            Ledger cache(1000, 1);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), 600, 1, evicted);
            cache.Insert(key(L"b", 1, 256), 600, 2, evicted);
            CheckCount(cache.Count(), 1u, L"preview_cache.single_slot_holds_one_entry");
            Check(cache.Entries().front().key.path == L"b",
                L"preview_cache.single_slot_keeps_the_newest");
        }
        {
            Ledger cache(100000, 2);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), 10, 1, evicted);
            cache.Insert(key(L"b", 1, 256), 10, 2, evicted);
            cache.Insert(key(L"c", 1, 256), 10, 3, evicted);
            CheckCount(cache.Count(), 2u, L"preview_cache.entry_cap_is_enforced");
            Check(!cache.Contains(key(L"a", 1, 256)) && cache.Contains(key(L"c", 1, 256)),
                L"preview_cache.entry_cap_drops_the_oldest");
        }
        {
            Ledger cache(10000, 8);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), 100, 1, evicted);
            cache.Insert(key(L"a", 1, 256), 300, 2, evicted);
            CheckCount(cache.Count(), 1u, L"preview_cache.reinsert_replaces_instead_of_duplicating");
            CheckCount(cache.Bytes(), 300u, L"preview_cache.reinsert_replaces_the_charge");
            Entry* const hit = cache.Find(key(L"a", 1, 256));
            Check(hit != nullptr && hit->value == 2, L"preview_cache.reinsert_replaces_the_value");
        }
        // Reconcile: a decode in flight is charged a reservation because its real dimensions are not
        // known yet.  The ledger has to follow the truth in both directions, ignore a value that cannot
        // answer yet, and still refuse to blank the visible row when the truth arrives.
        {
            constexpr std::size_t budget = 10ull * 1024ull * 1024ull;
            Ledger cache(budget, 8);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), insights::PreviewCacheReservationBytes, 1, evicted);
            cache.Insert(key(L"b", 1, 256), insights::PreviewCacheReservationBytes, 2, evicted);
            CheckCount(cache.Bytes(), 2ull * insights::PreviewCacheReservationBytes,
                L"preview_cache.reservations_are_charged");
            cache.Reconcile([](Entry& entry)
            {
                return entry.key.path == L"a" ? static_cast<std::size_t>(100) : entry.bytes;
            }, evicted);
            CheckCount(cache.Bytes(), insights::PreviewCacheReservationBytes + 100u,
                L"preview_cache.reconcile_refunds_the_difference");
            CheckCount(cache.Count(), 2u, L"preview_cache.reconcile_within_budget_keeps_both");
            std::vector<Entry> ignored;
            cache.Reconcile([](Entry&) { return static_cast<std::size_t>(0); }, ignored);
            CheckCount(cache.Bytes(), insights::PreviewCacheReservationBytes + 100u,
                L"preview_cache.reconcile_ignores_an_unanswerable_size");
            std::vector<Entry> overBudget;
            cache.Reconcile([](Entry&) { return 10ull * 1024ull * 1024ull; }, overBudget);
            CheckCount(cache.Bytes(), budget, L"preview_cache.reconcile_over_budget_evicts_the_back");
            Check(cache.Count() == 1 && cache.Entries().front().key.path == L"b",
                L"preview_cache.reconcile_keeps_the_visible_front");
            CheckCount(overBudget.size(), 1u, L"preview_cache.reconcile_hands_back_what_it_evicted");
        }

        // Erase and Clear: an entry cached under an identity that no longer describes the file is
        // dropped and its charge refunded, so the ledger never drifts upward over a long session.
        {
            Ledger cache(10000, 8);
            std::vector<Entry> evicted;
            cache.Insert(key(L"a", 1, 256), 100, 1, evicted);
            Check(!cache.Erase(key(L"a", 2, 256)), L"preview_cache.erase_with_the_wrong_stamp_misses");
            CheckCount(cache.Bytes(), 100u, L"preview_cache.a_missed_erase_refunds_nothing");
            Check(cache.Erase(key(L"a", 1, 256)), L"preview_cache.erase_removes_the_entry");
            CheckCount(cache.Bytes(), 0u, L"preview_cache.erase_refunds_the_charge");
            Check(!cache.Erase(key(L"a", 1, 256)), L"preview_cache.erase_twice_reports_nothing");
            cache.Insert(key(L"a", 1, 256), 100, 1, evicted);
            cache.Insert(key(L"b", 1, 256), 200, 2, evicted);
            cache.Clear();
            CheckCount(cache.Count(), 0u, L"preview_cache.clear_empties_the_ledger");
            CheckCount(cache.Bytes(), 0u, L"preview_cache.clear_refunds_every_charge");
            Check(cache.Find(key(L"a", 1, 256)) == nullptr,
                L"preview_cache.clear_invalidates_every_lookup");
        }
    }
    // The PDF lane is the one probe that needs a real document.  It is located the same way the
    // wire fixtures are -- an explicit override first, then a bounded walk up from the module --
    // so a harness can point the probe at its own page without touching the repository.
    std::wstring PdfFixturePath()
    {
        constexpr wchar_t const* FixtureName = L"one-page.pdf";
        constexpr wchar_t const* FixtureFileVariable = L"PS_GUI_PDF_FIXTURE";
        constexpr wchar_t const* FixtureDirectoryVariable = L"PS_GUI_PDF_FIXTURE_DIR";
        constexpr wchar_t const* RelativeRoot = L"\\apps\\ps-gui-native\\tests\\fixtures\\pdf";
        constexpr unsigned MaxDirectoryHops = 8;

        wchar_t buffer[4096] = {};
        const DWORD declaredFile = GetEnvironmentVariableW(FixtureFileVariable, buffer,
            static_cast<DWORD>(std::size(buffer) - 1u));
        if (declaredFile > 0 && declaredFile < std::size(buffer) - 1u) {
            std::wstring const override{ buffer, declaredFile };
            if (protocol::PathExists(override)) {
                return override;
            }
        }
        const DWORD declaredDirectory = GetEnvironmentVariableW(FixtureDirectoryVariable, buffer,
            static_cast<DWORD>(std::size(buffer) - 1u));
        if (declaredDirectory > 0 && declaredDirectory < std::size(buffer) - 1u) {
            std::wstring const override{ buffer, declaredDirectory };
            std::wstring const candidate = override + L"\\" + FixtureName;
            if (protocol::PathExists(candidate)) {
                return candidate;
            }
        }
        std::wstring module(4096, L'\0');
        const DWORD written = GetModuleFileNameW(nullptr, module.data(),
            static_cast<DWORD>(module.size()));
        if (written == 0 || written >= module.size()) {
            return std::wstring{};
        }
        module.resize(written);
        const std::size_t separator = module.find_last_of(L"\\/");
        if (separator == std::wstring::npos) {
            return std::wstring{};
        }
        std::wstring directory = module.substr(0, separator);
        for (unsigned hop = 0; hop < MaxDirectoryHops && !directory.empty(); ++hop) {
            std::wstring const candidate = directory + RelativeRoot + L"\\" + FixtureName;
            if (protocol::PathExists(candidate)) {
                return candidate;
            }
            const std::size_t parent = directory.find_last_of(L"\\/");
            if (parent == std::wstring::npos) {
                break;
            }
            directory = directory.substr(0, parent);
        }
        return std::wstring{};
    }

    // PR-3: the pure half of the PDF page lane.  The renderer itself needs a file, WIC and the PDF
    // runtime, but the three decisions that bound it -- which page number is legal, how large the
    // raster may become, and when a render has spent its time -- are pure and pinned here.
    void RunPdfPageRender()
    {
        // The renderer is also driven against a real file, because the arithmetic above cannot see
        // the runtime choices inside it: the unit used to ask PdfPageRenderOptions for a PNG
        // encoder id, and this Windows build answers E_FAIL for every encoder id it is given,
        // which made every page render fail while every pure check still passed.
        const std::wstring fixture = PdfFixturePath();
        Check(!fixture.empty(), L"pdfpage.fixture_is_reachable");
        if (!fixture.empty()) {
            std::atomic<bool> cancel{ false };
            PdfPageOutcome rendered = RenderPdfPage(fixture, 1, PdfRenderMaxWidth, &cancel);
            Check(rendered.ok, L"pdfpage.fixture_page_renders");
            Check(rendered.step == 0, L"pdfpage.fixture_renders_without_a_failed_step");
            CheckCount(rendered.surface.width, PdfRenderMaxWidth,
                L"pdfpage.fixture_keeps_the_requested_width");
            Check(rendered.surface.height > 0 && rendered.surface.height <= MaxPreviewSurfaceEdge,
                L"pdfpage.fixture_height_is_inside_the_ceiling");
            Check(rendered.surface.Stride() == static_cast<std::size_t>(PdfRenderMaxWidth) * 4u,
                L"pdfpage.fixture_stride_is_four_bytes_a_pixel");
            Check(rendered.surface.pixels.size()
                == rendered.surface.Stride() * rendered.surface.height,
                L"pdfpage.fixture_surface_is_one_bounded_buffer");
            // A white page would prove only that a raster exists; the fixture has text and a box,
            // so at least one pixel must differ from white or the decode dropped the content.
            bool inked = false;
            const auto& pixels = rendered.surface.pixels;
            for (std::size_t index = 0; index + 3 < pixels.size(); index += 4) {
                if (pixels[index] != 255 || pixels[index + 1] != 255 || pixels[index + 2] != 255) {
                    inked = true;
                    break;
                }
            }
            Check(inked, L"pdfpage.fixture_surface_keeps_its_content");
            // The fixture is one page: the second page is refused by the document's own count.
            PdfPageOutcome past = RenderPdfPage(fixture, 2, PdfRenderMaxWidth, &cancel);
            Check(!past.ok && past.step == 3,
                L"pdfpage.fixture_page_past_the_end_is_refused");
            // A token that was flipped before the call must abandon the render, not wait it out.
            std::atomic<bool> dead{ true };
            PdfPageOutcome stopped = RenderPdfPage(fixture, 1, PdfRenderMaxWidth, &dead);
            Check(!stopped.ok && stopped.cancelled, L"pdfpage.fixture_precancel_is_cancelled");
            // A missing source has to fail at the open step rather than throw out of the call.
            PdfPageOutcome absent = RenderPdfPage(L"Z:\\__omni_absent__.pdf", 1,
                PdfRenderMaxWidth, &cancel);
            Check(!absent.ok && absent.step == 1, L"pdfpage.absent_source_fails_at_open");
        }
        // A hit's page is 1-based and page count zero means the document was never parsed.
        Check(!PdfPageNumberValid(0, 1), L"pdfpage.page_zero_is_invalid");
        Check(PdfPageNumberValid(1, 1), L"pdfpage.first_page_is_valid");
        Check(PdfPageNumberValid(1, 7), L"pdfpage.page_inside_the_document_is_valid");
        Check(PdfPageNumberValid(7, 7), L"pdfpage.last_page_is_valid");
        Check(!PdfPageNumberValid(8, 7), L"pdfpage.page_past_the_document_is_invalid");
        Check(!PdfPageNumberValid(1, 0), L"pdfpage.unparsed_document_has_no_pages");
        Check(!PdfPageNumberValid(0, 0), L"pdfpage.zero_page_of_an_unparsed_document_is_invalid");

        auto const size = [](double pageWidth, double pageHeight,
            std::uint32_t requestedWidth, std::uint32_t& width, std::uint32_t& height)
        {
            width = 0;
            height = 0;
            return PdfRenderTargetSize(pageWidth, pageHeight, requestedWidth, width, height);
        };
        {
            // Letter aspect at the floor: 640 wide, height follows 792/612 and truncates down.
            std::uint32_t width = 0;
            std::uint32_t height = 0;
            Check(size(612.0, 792.0, 1, width, height), L"pdfpage.narrow_request_is_accepted");
            CheckCount(width, PdfRenderMinWidth, L"pdfpage.narrow_request_is_raised_to_the_floor");
            CheckCount(height, 828u, L"pdfpage.height_follows_the_page_aspect");
        }
        {
            std::uint32_t width = 0;
            std::uint32_t height = 0;
            Check(size(612.0, 792.0, PdfRenderMinWidth, width, height),
                L"pdfpage.request_at_the_floor_is_accepted");
            CheckCount(width, PdfRenderMinWidth, L"pdfpage.request_at_the_floor_is_kept");
            Check(size(612.0, 792.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.request_at_the_ceiling_is_accepted");
            CheckCount(width, PdfRenderMaxWidth, L"pdfpage.request_at_the_ceiling_is_kept");
            Check(size(612.0, 792.0, 10000, width, height),
                L"pdfpage.oversized_request_is_accepted");
            CheckCount(width, PdfRenderMaxWidth, L"pdfpage.oversized_request_is_clamped_down");
        }
        {
            // A long page cannot keep the requested width: both edges scale together until the
            // raster fits the declared pixel ceiling.
            std::uint32_t width = 0;
            std::uint32_t height = 0;
            Check(size(100.0, 200.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.tall_page_is_accepted");
            Check(width > 0 && height > 0, L"pdfpage.tall_page_has_both_edges");
            Check(static_cast<std::uint64_t>(width) * static_cast<std::uint64_t>(height)
                <= PdfRenderMaxPixels, L"pdfpage.raster_stays_inside_the_pixel_ceiling");
            Check(width < PdfRenderMaxWidth, L"pdfpage.pixel_ceiling_scales_the_width");
        }
        {
            // A sliver of a page still gets one row rather than a zero-height bitmap.
            std::uint32_t width = 0;
            std::uint32_t height = 0;
            Check(size(1000000.0, 1.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.very_wide_page_is_accepted");
            CheckCount(height, 1u, L"pdfpage.very_wide_page_keeps_one_row");
            CheckCount(width, PdfRenderMaxWidth, L"pdfpage.very_wide_page_keeps_the_width");
        }
        {
            std::uint32_t width = 0;
            std::uint32_t height = 0;
            Check(!size(0.0, 792.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.zero_width_page_is_refused");
            Check(!size(612.0, 0.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.zero_height_page_is_refused");
            Check(!size(-1.0, 792.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.negative_width_page_is_refused");
            Check(!size(612.0, -1.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.negative_height_page_is_refused");
            const double nan = std::numeric_limits<double>::quiet_NaN();
            Check(!size(nan, 792.0, PdfRenderMaxWidth, width, height),
                L"pdfpage.nan_width_page_is_refused");
            Check(!size(612.0, nan, PdfRenderMaxWidth, width, height),
                L"pdfpage.nan_height_page_is_refused");
            Check(!size(std::numeric_limits<double>::infinity(), 792.0,
                PdfRenderMaxWidth, width, height), L"pdfpage.infinite_page_is_refused");
            CheckCount(width, 0u, L"pdfpage.refusal_clears_the_width");
            CheckCount(height, 0u, L"pdfpage.refusal_clears_the_height");
        }
        {
            const auto started = std::chrono::steady_clock::time_point{
                std::chrono::steady_clock::duration{1000000}};
            Check(!PdfRenderTimedOut(started, started, PdfRenderTimeoutMs),
                L"pdfpage.deadline_is_not_expired_at_start");
            Check(!PdfRenderTimedOut(started,
                started + std::chrono::milliseconds(PdfRenderTimeoutMs - 1), PdfRenderTimeoutMs),
                L"pdfpage.deadline_is_not_expired_one_millisecond_early");
            Check(PdfRenderTimedOut(started,
                started + std::chrono::milliseconds(PdfRenderTimeoutMs), PdfRenderTimeoutMs),
                L"pdfpage.deadline_expires_at_the_boundary");
            Check(PdfRenderTimedOut(started,
                started + std::chrono::milliseconds(PdfRenderTimeoutMs + 1), PdfRenderTimeoutMs),
                L"pdfpage.deadline_expires_past_the_boundary");
            Check(!PdfRenderTimedOut(started, started - std::chrono::milliseconds(1),
                PdfRenderTimeoutMs), L"pdfpage.clock_rollback_is_not_a_deadline");
            Check(PdfRenderTimedOut(started, started, 0), L"pdfpage.zero_timeout_is_immediately_due");
        }
    }

    // Manual performance probe: render one real PDF page repeatedly and print p50/p95. This is not
    // a CI check; it exists so the acceptance report can name a measured `pdf_page_ready_p95`
    // instead of inferring it from a fixture render.
    void RunPdfPageTiming(std::wstring const& path)
    {
        if (path.empty()) {
            Check(false, L"pdfpagepath.path_is_required");
            return;
        }
        std::atomic<bool> cancel{ false };
        constexpr int Warmup = 2;
        constexpr int Rounds = 10;
        for (int index = 0; index < Warmup; ++index) {
            PdfPageOutcome warm = RenderPdfPage(path, 1, PdfRenderMaxWidth, &cancel);
            Check(warm.ok, L"pdfpagepath.warmup_renders",
                L"round=" + std::to_wstring(index));
        }
        std::vector<double> samples;
        samples.reserve(Rounds);
        int failures = 0;
        for (int index = 0; index < Rounds; ++index) {
            auto const started = std::chrono::steady_clock::now();
            PdfPageOutcome rendered = RenderPdfPage(path, 1, PdfRenderMaxWidth, &cancel);
            auto const elapsed = std::chrono::duration<double, std::milli>(
                std::chrono::steady_clock::now() - started).count();
            if (rendered.ok) {
                samples.push_back(elapsed);
            }
            else {
                ++failures;
            }
        }
        Check(!samples.empty(), L"pdfpagepath.at_least_one_round_renders");
        if (samples.empty()) {
            return;
        }
        std::sort(samples.begin(), samples.end());
        auto const percentile = [&samples](double fraction)
        {
            std::size_t index = static_cast<std::size_t>(
                std::ceil(fraction * static_cast<double>(samples.size())));
            if (index == 0) {
                index = 1;
            }
            if (index > samples.size()) {
                index = samples.size();
            }
            return samples[index - 1];
        };
        Line(L"PDFPAGE_TIMING path=\"" + path + L"\" rounds="
            + std::to_wstring(samples.size()) + L" failures=" + std::to_wstring(failures)
            + L" p50_ms=" + std::to_wstring(percentile(0.50))
            + L" p95_ms=" + std::to_wstring(percentile(0.95)));
    }
    // The display boundary must never paint one physical file twice. The daemon folds content
    // groups, but a nested configured root records the same object once per root; this probe pins
    // the fold that keeps such an answer from showing a file as its own duplicate.
    void RunResultDedupe()
    {
        auto const hit = [](std::uint64_t id, double score, std::wstring path)
        {
            SearchResult result;
            result.objectId = id;
            result.score = score;
            result.path = std::move(path);
            return result;
        };
        auto const fold = [](std::vector<SearchResult> hits)
        {
            return DedupeHits(std::move(hits),
                [](SearchResult const& row) { return row.objectId; },
                [](SearchResult const& row)
                {
                    return row.path.empty() ? std::wstring{}
                        : insights::PreviewCachePathKey(row.path);
                },
                [](SearchResult const& candidate, SearchResult const& current)
                {
                    return candidate.score > current.score;
                });
        };

        {
            const auto out = fold({ hit(7, 1.0, L"E:\\Pictures\\A.JPG"),
                hit(7, 5.0, L"E:\\Pictures\\A.JPG") });
            CheckCount(out.size(), 1u, L"resultdedupe.same_object_is_one_row");
            Check(out.front().score == 5.0, L"resultdedupe.higher_score_wins");
        }
        {
            // The same file reached through an extended-length prefix and a differently cased
            // root is still one row, even when the ids disagree.
            const auto out = fold({ hit(1, 2.0, L"\\\\?\\E:\\Pictures\\A.JPG"),
                hit(2, 4.0, L"e:\\pictures\\a.jpg") });
            CheckCount(out.size(), 1u, L"resultdedupe.path_alias_is_one_row");
            Check(out.front().score == 4.0, L"resultdedupe.path_alias_keeps_the_better_score");
        }
        {
            const auto out = fold({ hit(1, 1.0, L"E:\\a\\report.txt"),
                hit(2, 1.0, L"E:\\b\\report.txt") });
            CheckCount(out.size(), 2u, L"resultdedupe.same_leaf_name_is_not_a_duplicate");
        }
        {
            const auto out = fold({ hit(0, 1.0, L""), hit(0, 2.0, L"") });
            CheckCount(out.size(), 2u, L"resultdedupe.identityless_hits_are_kept");
        }
        {
            // A better path duplicate replaces in place: the row it displaced is gone and the
            // surviving row keeps its earlier rank position.
            const auto out = fold({ hit(1, 1.0, L"E:\\p\\a.jpg"),
                hit(2, 2.0, L"E:\\q\\b.jpg"), hit(3, 5.0, L"E:\\p\\a.jpg") });
            CheckCount(out.size(), 2u, L"resultdedupe.path_replacement_drops_the_loser");
            Check(out[0].objectId == 3u && out[0].score == 5.0,
                L"resultdedupe.path_replacement_keeps_the_row_position");
            Check(out[1].objectId == 2u, L"resultdedupe.unrelated_row_survives");
        }
        {
            // Conflict shape: the id matches slot A while the path matches slot B. Two passes
            // collapse both aliases; a single pass could leave one duplicate behind.
            const auto out = fold({ hit(1, 1.0, L"E:\\a\\x.jpg"),
                hit(2, 2.0, L"E:\\b\\y.jpg"), hit(1, 5.0, L"E:\\b\\y.jpg") });
            CheckCount(out.size(), 1u, L"resultdedupe.id_and_path_conflict_collapses_once");
            Check(out.front().objectId == 1u && out.front().score == 5.0,
                L"resultdedupe.conflict_keeps_the_better_identity");
        }
        Check(fold({}).empty(), L"resultdedupe.empty_batch_stays_empty");
    }

    // Render pacing: how long a paint waits when a streamed answer sends more than one frame.
    //
    // The launcher buys coalescing with keyboard latency, and it has already paid for the wrong side
    // of that trade once -- a parked frame re-armed the whole spacing window from the moment it was
    // parked, so the last frame of a keystroke waited up to two windows.  What is pinned here is the
    // arithmetic that replaced it, at every bound and off-by-one, plus the two properties the fix
    // exists for: a re-armed timer always lands past the window that is already open, and the wait
    // runs out that window rather than opening a new one.
    void RunRenderPacing()
    {
        auto const expect = [](long long since, int window, int expected, wchar_t const* label)
        {
            const int actual = insights::RemainingPacingDelayMs(since, window);
            Check(actual == expected, label, L"since=" + std::to_wstring(since)
                + L" window=" + std::to_wstring(window) + L" actual="
                + std::to_wstring(actual) + L" expected=" + std::to_wstring(expected));
        };

        const int window = 33;
        // The whole window is still ahead at the moment the previous render ran, and the extra
        // millisecond is the rounding guard: arming a timer for exactly when a window closes gets it
        // told to wait again instead of painted.
        expect(0, window, 34, L"renderpacing.window_start_waits_the_window_plus_one");
        expect(1, window, 33, L"renderpacing.one_millisecond_in");
        expect(32, window, 2, L"renderpacing.just_before_the_window_closes");
        // Boundary: the instant the window closes there is nothing left to wait for.
        expect(33, window, 0, L"renderpacing.at_the_window_boundary_paints");
        expect(34, window, 0, L"renderpacing.past_the_window_paints");
        // A clock that reads backwards is answered like a window that already closed, because the
        // only safe reaction to a jumped clock is to paint.
        expect(-1, window, 0, L"renderpacing.clock_backwards_paints");
        expect(std::numeric_limits<long long>::min(), window, 0, L"renderpacing.clock_minimum_paints");
        expect(std::numeric_limits<long long>::max(), window, 0, L"renderpacing.clock_maximum_paints");
        // A disabled pacer never holds a frame, whatever the clock says.
        expect(0, 0, 0, L"renderpacing.zero_window_paints");
        expect(5, 0, 0, L"renderpacing.zero_window_past_paints");
        expect(0, -5, 0, L"renderpacing.negative_window_paints");
        // The narrowest window that still exists parks, and only because of the rounding guard.
        expect(0, 1, 2, L"renderpacing.one_millisecond_window_parks");
        expect(1, 1, 0, L"renderpacing.one_millisecond_window_boundary_paints");
        // Saturation: a wide window must not wrap into a negative interval, which a dispatcher timer
        // would take for a scheduling error rather than a wait.
        expect(0, std::numeric_limits<int>::max(), std::numeric_limits<int>::max(),
            L"renderpacing.widest_window_saturates");
        expect(std::numeric_limits<int>::max() - 1, std::numeric_limits<int>::max(), 2,
            L"renderpacing.widest_window_just_before_close");

        // Swept, because a fixed delay that happens to be right at 33 is not the property: across
        // every window and every elapsed reading the wait is never negative, never longer than a
        // window, zero exactly when the window has closed, and always long enough that arming it
        // lands past the close -- which is the second window this replaced.
        unsigned int negative = 0;
        unsigned int overlong = 0;
        unsigned int premature = 0;
        unsigned int landedInside = 0;
        for (int size = 1; size <= 64; ++size) {
            for (long long since = 0; since <= size * 2; ++since) {
                const int delay = insights::RemainingPacingDelayMs(since, size);
                if (delay < 0) { ++negative; }
                if (delay > size + 1) { ++overlong; }
                if ((delay == 0) != (since >= size)) { ++premature; }
                if (delay > 0 && since + delay <= size) { ++landedInside; }
            }
        }
        Check(negative == 0u, L"renderpacing.sweep_never_negative",
            L"violations=" + std::to_wstring(negative));
        Check(overlong == 0u, L"renderpacing.sweep_never_longer_than_a_window",
            L"violations=" + std::to_wstring(overlong));
        Check(premature == 0u, L"renderpacing.sweep_paints_only_once_the_window_closes",
            L"violations=" + std::to_wstring(premature));
        Check(landedInside == 0u, L"renderpacing.sweep_armed_timer_lands_past_the_window",
            L"violations=" + std::to_wstring(landedInside));
        // The total from the last render to the parked one is one window, not one plus however long
        // the frame was late: parking later must not push the paint any further out.
        unsigned int drifting = 0;
        for (long long since = 0; since <= window; ++since) {
            const int delay = insights::RemainingPacingDelayMs(since, window);
            if (delay > 0 && since + delay != static_cast<long long>(window) + 1) { ++drifting; }
        }
        Check(drifting == 0u, L"renderpacing.parking_never_extends_the_window",
            L"violations=" + std::to_wstring(drifting));
    }

    void RunOnboarding()
    {
        Check(insights::ShouldOfferOnboarding(L"", 0u),
            L"onboarding.empty_state_without_roots_is_offered");
        Check(insights::ShouldOfferOnboarding(L"later", 0u),
            L"onboarding.later_is_still_offered_on_the_next_launch");
        Check(insights::ShouldOfferOnboarding(L"unexpected", 0u),
            L"onboarding.unknown_state_is_treated_as_not_done");
        Check(!insights::ShouldOfferOnboarding(L"done", 0u),
            L"onboarding.done_is_never_offered");
        Check(!insights::ShouldOfferOnboarding(L"", 1u),
            L"onboarding.one_root_hides_the_card");
        Check(!insights::ShouldOfferOnboarding(L"done", 1u),
            L"onboarding.done_and_one_root_both_suppress");
        Check(!insights::ShouldOfferOnboarding(
            L"", std::numeric_limits<std::size_t>::max()),
            L"onboarding.max_root_count_never_offers");
        Check(insights::IsOnboardingDone(L"done"),
            L"onboarding.done_marker_is_recognised");
        Check(!insights::IsOnboardingDone(L"later"),
            L"onboarding.later_is_not_done");
        CheckEq(std::wstring{ insights::OnboardingSettingKey }, L"gui.onboarding",
            L"onboarding.setting_key_is_stable");
        CheckEq(std::wstring{ insights::OnboardingDoneValue }, L"done",
            L"onboarding.done_value_is_stable");
    }

    void RunLaunchStatus()
    {
        auto const caughtUp = []
        {
            insights::LaunchStatusInput input;
            input.objectDocs = 12;
            input.contentDocs = 12;
            return input;
        };

        // A healthy index is silent: the row above the results belongs to the search, not to a
        // state board.  This is the case the rule exists for and the regression it was written
        // after -- the ready sentence used to sit there on every refresh.
        CheckEq(insights::LaunchStatusLine(caughtUp()), std::wstring{},
            L"launchstatus.healthy_index_is_silent");

        // Every state that changes the meaning of the rows on screen still says so, in the wording
        // and with the counters the launcher has always used.
        insights::LaunchStatusInput paused = caughtUp();
        paused.paused = true;
        paused.contentDocs = 9;
        CheckEq(insights::LaunchStatusLine(paused), L"索引已暂停 \xB7 文件 12 \xB7 内容段 9",
            L"launchstatus.paused_keeps_counters");

        insights::LaunchStatusInput pending = caughtUp();
        pending.pendingWork = true;
        pending.contentDocs = 9;
        CheckEq(insights::LaunchStatusLine(pending), L"正在后台索引 \xB7 文件 12 \xB7 内容段 9",
            L"launchstatus.pending_work_reports_progress");

        // A content plane that lags the object plane is ordinary, not a state the person can act
        // on: content segments are not files, so a smaller number never means "still indexing".
        insights::LaunchStatusInput caughtUpPartially = caughtUp();
        caughtUpPartially.contentDocs = 9;
        CheckEq(insights::LaunchStatusLine(caughtUpPartially), std::wstring{},
            L"launchstatus.content_tail_is_not_a_message");

        // A daemon that never answered is not a healthy index either: the row says what is being
        // done about it instead of guessing at counts that were never received.
        insights::LaunchStatusInput dark = caughtUp();
        dark.daemonUnavailable = true;
        CheckEq(insights::LaunchStatusLine(dark), L"正在重新连接索引服务\x2026",
            L"launchstatus.daemon_loss_carries_no_counters");

        insights::LaunchStatusInput unconfigured = caughtUp();
        unconfigured.noRoots = true;
        CheckEq(insights::LaunchStatusLine(unconfigured), L"尚未配置扫描位置，请在设置中添加",
            L"launchstatus.no_roots_points_at_settings");

        // Precedence, because one row tells one story: a pause outranks queued work, while a lost
        // daemon or an unconfigured machine outranks both -- neither of them can honestly report
        // progress.
        insights::LaunchStatusInput stacked = caughtUp();
        stacked.paused = true;
        stacked.pendingWork = true;
        CheckEq(insights::LaunchStatusLine(stacked), L"索引已暂停 \xB7 文件 12 \xB7 内容段 12",
            L"launchstatus.paused_outranks_the_rest");

        insights::LaunchStatusInput queued = caughtUp();
        queued.pendingWork = true;
        CheckEq(insights::LaunchStatusLine(queued), L"正在后台索引 \xB7 文件 12 \xB7 内容段 12",
            L"launchstatus.pending_reports_the_counters");

        insights::LaunchStatusInput darkPaused = paused;
        darkPaused.daemonUnavailable = true;
        CheckEq(insights::LaunchStatusLine(darkPaused), L"正在重新连接索引服务\x2026",
            L"launchstatus.daemon_loss_outranks_paused");

        insights::LaunchStatusInput unconfiguredPaused = paused;
        unconfiguredPaused.noRoots = true;
        CheckEq(insights::LaunchStatusLine(unconfiguredPaused), L"尚未配置扫描位置，请在设置中添加",
            L"launchstatus.no_roots_outranks_paused");

        // Notices survive a silent index, and a line that opens on a notice does not open on the
        // separator -- the shape the old code could never produce, because it always had a leading
        // sentence.
        insights::LaunchStatusInput leaf = caughtUp();
        leaf.offlineCount = 1;
        leaf.offlineLeaf = L"photos";
        CheckEq(insights::LaunchStatusLine(leaf),
            L"\x201C" L"photos" L"\x201D 当前离线，已有结果仍可用",
            L"launchstatus.offline_leaf_alone_leads_the_line");

        insights::LaunchStatusInput several = caughtUp();
        several.offlineCount = 3;
        CheckEq(insights::LaunchStatusLine(several), L"3 个源当前离线，已有结果仍可用",
            L"launchstatus.offline_count_without_a_leaf");

        insights::LaunchStatusInput hotkey = caughtUp();
        hotkey.hotkeyNotice = L"全局热键配置无效";
        CheckEq(insights::LaunchStatusLine(hotkey), L"全局热键配置无效",
            L"launchstatus.hotkey_notice_survives_a_healthy_index");

        insights::LaunchStatusInput joined = paused;
        joined.offlineCount = 2;
        joined.hotkeyNotice = L"全局热键配置无效";
        CheckEq(insights::LaunchStatusLine(joined),
            L"索引已暂停 \xB7 文件 12 \xB7 内容段 9 \xB7 2 个源当前离线，已有结果仍可用 \xB7 全局热键配置无效",
            L"launchstatus.state_and_notices_join_in_order");

        // The joiner itself: an empty segment is a no-op, the first segment never pays for a
        // separator, and both rules hold together.
        std::wstring line;
        insights::AppendStatusSegment(line, L"");
        CheckEq(line, std::wstring{}, L"launchstatus.empty_segment_is_a_no_op");
        insights::AppendStatusSegment(line, L"a");
        insights::AppendStatusSegment(line, L"");
        insights::AppendStatusSegment(line, L"b");
        CheckEq(line, L"a \xB7 b", L"launchstatus.segments_join_around_empties");

        // Counter formatting is bounded only by what the daemon can report, so both ends of the
        // range are pinned: zero is a real count, and the widest value must not wrap shorter.
        CheckEq(insights::WithIndexCounters(L"s", 0, 0), L"s \xB7 文件 0 \xB7 内容段 0",
            L"launchstatus.counters_at_zero");
        const std::wstring widest = insights::WithIndexCounters(L"s",
            std::numeric_limits<std::uint64_t>::max(), std::numeric_limits<std::uint64_t>::max());
        Check(widest.find(L"18446744073709551615") != std::wstring::npos,
            L"launchstatus.counters_cover_the_whole_u64_range", widest);

        // Swept: whatever combination of signals arrives, the row speaks exactly when there is a
        // reason to, and it never opens, closes or doubles a separator.
        unsigned int badSilence = 0;
        unsigned int badShape = 0;
        for (unsigned int mask = 0; mask < 16u; ++mask) {
            insights::LaunchStatusInput input;
            input.daemonUnavailable = (mask & 1u) != 0;
            input.noRoots = (mask & 2u) != 0;
            input.paused = (mask & 4u) != 0;
            input.pendingWork = (mask & 8u) != 0;
            const std::wstring spoken = insights::LaunchStatusLine(input);
            const bool reason = input.daemonUnavailable || input.noRoots || input.paused
                || input.pendingWork;
            if (spoken.empty() == reason) { ++badSilence; }
            if (!spoken.empty() && (spoken.front() == 32 || spoken.back() == 32
                || spoken.rfind(L"\xB7 ", 0) == 0
                || spoken.find(L"  \xB7 ") != std::wstring::npos)) { ++badShape; }
        }
        Check(badSilence == 0u, L"launchstatus.speaks_exactly_when_there_is_a_reason",
            L"violations=" + std::to_wstring(badSilence));
        Check(badShape == 0u, L"launchstatus.never_leads_or_doubles_a_separator",
            L"violations=" + std::to_wstring(badShape));
    }

    void RunIndexStats()
    {
        // Wording: the counter is content segments, never files, because one file can produce many
        // segments and the two numbers are not a progress pair.
        insights::IndexTotalsInput ready;
        ready.rootCount = 3;
        ready.indexedFiles = 15522;
        ready.objectDocs = 15525;
        ready.contentDocs = 171420;
        CheckEq(insights::IndexTotalsLine(ready),
            L"索引已就绪 \xB7 全部 3 个位置 \xB7 文件 15,522 \xB7 内容段 171,420",
            L"indexstats.ready_counts_segments");

        // The regression: contentDocs < objectDocs used to print a permanent "still finishing"
        // notice even though the two numbers count different things.
        insights::IndexTotalsInput lagging = ready;
        lagging.contentDocs = 9;
        CheckEq(insights::IndexTotalsLine(lagging),
            L"索引已就绪 \xB7 全部 3 个位置 \xB7 文件 15,522 \xB7 内容段 9",
            L"indexstats.lagging_segments_are_not_a_warning");

        insights::IndexTotalsInput unavailable = ready;
        unavailable.daemonUnavailable = true;
        CheckEq(insights::IndexTotalsLine(unavailable), L"后台未响应，索引状态未知",
            L"indexstats.daemon_loss_owns_the_line");

        insights::IndexTotalsInput noRoots;
        CheckEq(insights::IndexTotalsLine(noRoots),
            L"尚未配置扫描位置 \xB7 全部 0 个位置 \xB7 文件 0 \xB7 内容段 0",
            L"indexstats.no_roots");

        insights::IndexTotalsInput paused = ready;
        paused.paused = true;
        paused.pendingChanges = 5;
        CheckEq(insights::IndexTotalsLine(paused),
            L"索引已暂停 \xB7 全部 3 个位置 \xB7 文件 15,522 \xB7 内容段 171,420 \xB7 待处理 5",
            L"indexstats.pause_outranks_pending");

        insights::IndexTotalsInput working = ready;
        working.pendingChanges = 1;
        working.heavyPending = 2;
        CheckEq(insights::IndexTotalsLine(working),
            L"正在后台索引 \xB7 全部 3 个位置 \xB7 文件 15,522 \xB7 内容段 171,420 \xB7 待处理 1 \xB7 深度待处理 2",
            L"indexstats.pending_and_heavy_are_named");

        // GroupCount boundaries: no separator below four digits, one at four, and the u64 maximum
        // must neither wrap nor lose a digit.
        CheckEq(insights::GroupCount(0), L"0", L"indexstats.group_zero");
        CheckEq(insights::GroupCount(999), L"999", L"indexstats.group_three_digits");
        CheckEq(insights::GroupCount(1000), L"1,000", L"indexstats.group_four_digits");
        CheckEq(insights::GroupCount(std::numeric_limits<std::uint64_t>::max()),
            L"18,446,744,073,709,551,615", L"indexstats.group_u64_max");

        // Root-set identity.  The rows and the probe arrive as separate requests, so the
        // signature must not depend on enumeration order, and it must stay bounded even when
        // a peer reports the whole wire root budget.
        const std::wstring rootA = L"D:\\Pictures";
        const std::wstring rootB = L"E:\\Videos";
        const std::wstring emptySignature = insights::RootSetSignature({}, {});
        CheckEq(emptySignature.substr(0, 2), L"0#", L"indexstats.root_signature_empty_prefix");
        Check(insights::RootSetSignature({ rootA }, { true }) != emptySignature,
            L"indexstats.root_signature_empty_differs");

        CheckEq(insights::RootSetSignature({ rootA, rootB }, { true, true }),
            insights::RootSetSignature({ rootB, rootA }, { true, true }),
            L"indexstats.root_signature_is_order_independent");

        Check(insights::RootSetSignature({ rootA }, { true })
                != insights::RootSetSignature({ rootA }, { false }),
            L"indexstats.root_signature_tracks_enabled_flag");

        // Length-prefixed parts: a path containing the separator or the flag glyph must not
        // collide with the set built from the two smaller paths.
        Check(insights::RootSetSignature({ L"a;b" }, { true })
                != insights::RootSetSignature({ L"a", L"b" }, { true, true }),
            L"indexstats.root_signature_separator_is_unambiguous");
        Check(insights::RootSetSignature({ L"a+b" }, { true })
                != insights::RootSetSignature({ L"a", L"b" }, { true, true }),
            L"indexstats.root_signature_flag_glyph_is_unambiguous");

        // The same path twice is a different set, and the count in the prefix says so.
        Check(insights::RootSetSignature({ rootA }, { true })
                != insights::RootSetSignature({ rootA, rootA }, { true, true }),
            L"indexstats.root_signature_counts_duplicates");

        // Truncation is deterministic: paths differing only past the cap compare equal,
        // because those two rows would render identically in the list.
        const std::wstring longPath = rootA + std::wstring(300, L'x');
        const std::wstring clippedPath = rootA
            + std::wstring(insights::MaxRootSignaturePathChars - rootA.size(), L'x');
        CheckEq(insights::RootSetSignature({ longPath }, { true }),
            insights::RootSetSignature({ clippedPath }, { true }),
            L"indexstats.root_signature_truncates_deterministically");

        // A missing enabled flag reads as disabled, never past the end of the vector.
        CheckEq(insights::RootSetSignature({ rootA }, {}),
            insights::RootSetSignature({ rootA }, { false }),
            L"indexstats.root_signature_missing_flag_is_disabled");

        // Fixed width, so one probe never allocates a path-sized string.
        Check(insights::RootSetSignature({}, {}).size() <= 32,
            L"indexstats.root_signature_is_bounded");
    }

    // Marquee: the timing arithmetic behind the horizontal reveal on the selected row.
    //
    // The window owns the ScrollViewer and the dispatcher; this owns every decision that can be
    // wrong without a running UI: what counts as an overflow, how long each phase lasts, and what a
    // delayed or backwards clock does.  The bounds matter because the same number arrives from a
    // layout measurement and from a steady_clock read.
    // A launcher is a summon, not a document: the text in the box names the question this summon
    // asked, so a hide ends it.  The predicate is the whole contract -- "was there anything to
    // withdraw" -- so it is tested at both ends: the empty box has nothing to clear, and every
    // non-empty shape, including the whitespace-only box the blank-query path treats as zero, does.
    void RunLauncherSession()
    {
        Check(!omni::insights::ClearQueryOnHide(std::wstring{}),
            L"launchersession.empty_box_has_nothing_to_clear");
        Check(omni::insights::ClearQueryOnHide(std::wstring{ L" " }),
            L"launchersession.single_space_is_cleared");
        Check(omni::insights::ClearQueryOnHide(std::wstring{ L"   " }),
            L"launchersession.all_space_box_is_cleared");
        Check(omni::insights::ClearQueryOnHide(std::wstring{ L"e" }),
            L"launchersession.one_character_is_cleared");
        Check(omni::insights::ClearQueryOnHide(std::wstring{ L"report final" }),
            L"launchersession.ascii_query_is_cleared");
        Check(omni::insights::ClearQueryOnHide(std::wstring{ L"\u62d2\u7edd" }),
            L"launchersession.cjk_query_is_cleared");
        Check(omni::insights::ClearQueryOnHide(std::wstring(4096, L'x')),
            L"launchersession.long_query_is_cleared");
    }

    void RunMarquee()
    {
        auto const almost = [](double actual, double expected)
        {
            return std::abs(actual - expected) <= 1.0e-9;
        };
        auto const timing = []
        {
            MarqueeTiming value{};
            value.tickMs = 33;
            value.startHoldMs = 100;
            value.tailHoldMs = 2000;
            value.minimumPixelsPerSecond = 0.0;
            value.maximumPixelsPerSecond = 10000.0;
            value.preferredTraverseMs = 1000;
            value.minimumDistancePx = 1.0;
            return value;
        };

        {
            Marquee marquee{ timing() };
            Check(!marquee.Start(std::numeric_limits<double>::quiet_NaN()),
                L"marquee.nan_distance_does_not_start");
            Check(!marquee.Start(std::numeric_limits<double>::infinity()),
                L"marquee.infinity_distance_does_not_start");
            Check(!marquee.Start(-std::numeric_limits<double>::infinity()),
                L"marquee.negative_infinity_distance_does_not_start");
            Check(!marquee.Start(-1.0), L"marquee.negative_distance_does_not_start");
            Check(!marquee.Start(0.0), L"marquee.zero_distance_does_not_start");
            Check(!marquee.Start(0.999), L"marquee.below_minimum_distance_does_not_start");
            Check(!marquee.Running(), L"marquee.rejected_start_stays_idle");
            Check(marquee.Start(1.0), L"marquee.minimum_distance_starts");
            Check(almost(marquee.DistancePx(), 1.0), L"marquee.minimum_distance_is_kept");
            Check(marquee.Phase() == MarqueePhase::StartHold,
                L"marquee.start_enters_the_start_hold");
        }
        {
            Marquee marquee{ timing() };
            Check(marquee.Start(1000000.0), L"marquee.huge_distance_starts");
            Check(almost(marquee.DistancePx(), MaxMarqueeDistancePx),
                L"marquee.distance_is_clamped");
            Check(marquee.Start(MaxMarqueeDistancePx), L"marquee.maximum_distance_starts");
            Check(almost(marquee.DistancePx(), MaxMarqueeDistancePx),
                L"marquee.maximum_distance_is_kept");
        }
        {
            Marquee marquee{ timing() };
            Check(marquee.Start(100.0), L"marquee.normal_distance_starts");
            marquee.Advance(-1);
            Check(almost(marquee.OffsetPx(), 0.0), L"marquee.negative_advance_is_noop");
            marquee.Advance(0);
            Check(almost(marquee.OffsetPx(), 0.0), L"marquee.zero_advance_is_noop");
            marquee.Advance(50);
            Check(almost(marquee.OffsetPx(), 0.0) && marquee.Phase() == MarqueePhase::StartHold,
                L"marquee.start_holds_before_moving");
            marquee.Advance(50);
            Check(marquee.Phase() == MarqueePhase::Scroll,
                L"marquee.start_hold_boundary_enters_scroll");
            Check(almost(marquee.OffsetPx(), 0.0),
                L"marquee.start_hold_boundary_does_not_scroll");
            marquee.Advance(500);
            Check(almost(marquee.OffsetPx(), 50.0), L"marquee.scroll_advances_by_elapsed_time");
            marquee.Advance(500);
            Check(marquee.Phase() == MarqueePhase::TailHold, L"marquee.scroll_reaches_tail");
            Check(almost(marquee.OffsetPx(), 100.0), L"marquee.tail_is_flush_with_the_edge");
            // One Advance call never consumes more than MaxMarqueeAdvanceMs, so the 2000 ms tail
            // is observed across clamped ticks exactly as the UI timer would deliver it.
            marquee.Advance(1000);
            marquee.Advance(999);
            Check(marquee.Phase() == MarqueePhase::TailHold, L"marquee.tail_holds_2000ms");
            Check(almost(marquee.OffsetPx(), 100.0), L"marquee.tail_does_not_drift");
            marquee.Advance(1);
            Check(marquee.Phase() == MarqueePhase::StartHold,
                L"marquee.snap_back_begins_the_next_hold");
            Check(almost(marquee.OffsetPx(), 0.0), L"marquee.snap_back_returns_to_the_origin");
        }
        {
            // A UI thread that stalled must not replay the whole traverse in one tick.
            Marquee marquee{ timing() };
            Check(marquee.Start(100.0), L"marquee.clamped_advance_starts");
            marquee.Advance(100);
            marquee.Advance(std::numeric_limits<int>::max());
            Check(almost(marquee.OffsetPx(), 100.0),
                L"marquee.huge_elapsed_is_clamped_to_one_traverse");
            Check(marquee.Phase() == MarqueePhase::TailHold,
                L"marquee.huge_elapsed_lands_on_the_tail");
        }
        {
            MarqueeTiming noHold = timing();
            noHold.startHoldMs = 0;
            Marquee marquee{ noHold };
            Check(marquee.Start(100.0), L"marquee.zero_start_hold_starts");
            Check(marquee.Phase() == MarqueePhase::Scroll,
                L"marquee.start_hold_zero_enters_scroll_immediately");
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::TailHold,
                L"marquee.zero_start_hold_reaches_tail_in_one_tick");
            Check(almost(marquee.OffsetPx(), 100.0),
                L"marquee.zero_start_hold_tail_is_exact");
        }
        {
            // A stalled UI tick must not skip the tail either: the clamp applies to every phase.
            Marquee marquee{ timing() };
            Check(marquee.Start(100.0), L"marquee.tail_clamp_starts");
            marquee.Advance(100);
            marquee.Advance(1000);
            marquee.Advance(std::numeric_limits<int>::max());
            Check(marquee.Phase() == MarqueePhase::TailHold && almost(marquee.OffsetPx(), 100.0),
                L"marquee.tail_hold_survives_a_stalled_tick");
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::StartHold && almost(marquee.OffsetPx(), 0.0),
                L"marquee.tail_clamp_then_snaps_back");
        }
        {
            // A zero tail is legal: the same tick that ends the hold pays for the snap and spends
            // whatever time is left on the next swing, rather than leaving the row parked at the
            // tail until the timer fires again.
            MarqueeTiming zeroTail = timing();
            zeroTail.startHoldMs = 100;
            zeroTail.tailHoldMs = 0;
            Marquee marquee{ zeroTail };
            Check(marquee.Start(100.0), L"marquee.zero_tail_hold_starts");
            marquee.Advance(100);
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::TailHold,
                L"marquee.zero_tail_hold_reaches_tail");
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::Scroll,
                L"marquee.zero_tail_hold_snaps_back_and_reuses_the_tick");
            Check(almost(marquee.OffsetPx(), 90.0),
                L"marquee.zero_tail_hold_restarts_from_the_origin");
        }
        {
            Marquee marquee{ timing() };
            Check(marquee.Start(100.0), L"marquee.repeat_cycle_starts");
            marquee.Advance(100);
            marquee.Advance(1000);
            marquee.Advance(1000);
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::StartHold && almost(marquee.OffsetPx(), 0.0),
                L"marquee.repeated_cycles_return_to_start");
            marquee.Advance(100);
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::TailHold && almost(marquee.OffsetPx(), 100.0),
                L"marquee.repeated_cycles_reach_the_tail_again");
            marquee.Advance(1000);
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::StartHold && almost(marquee.OffsetPx(), 0.0),
                L"marquee.repeated_cycles_snap_back_again");
        }
        {
            Marquee marquee{ timing() };
            Check(marquee.Start(100.0), L"marquee.stop_starts");
            marquee.Advance(100);
            marquee.Advance(500);
            Check(almost(marquee.OffsetPx(), 50.0), L"marquee.stop_offset_is_live");
            marquee.Stop();
            Check(!marquee.Running(), L"marquee.stop_leaves_idle");
            Check(marquee.Phase() == MarqueePhase::Idle, L"marquee.stop_resets_phase");
            Check(almost(marquee.OffsetPx(), 0.0), L"marquee.stop_resets_offset");
            Check(almost(marquee.DistancePx(), 0.0), L"marquee.stop_resets_distance");
            marquee.Advance(1000);
            Check(marquee.Phase() == MarqueePhase::Idle && almost(marquee.OffsetPx(), 0.0),
                L"marquee.advance_after_stop_is_noop");
        }
        {
            MarqueeTiming noSpeed = timing();
            noSpeed.minimumPixelsPerSecond = 0.0;
            noSpeed.maximumPixelsPerSecond = 0.0;
            Marquee marquee{ noSpeed };
            Check(!marquee.Start(100.0), L"marquee.zero_speed_configuration_rejects_start");
            Check(!marquee.Running(), L"marquee.zero_speed_configuration_stays_idle");
        }
        {
            // The lower bound must win when the configured bounds are inverted; clamps are not
            // allowed to be undefined or to silently produce a zero speed.
            MarqueeTiming inverted = timing();
            inverted.minimumPixelsPerSecond = 200.0;
            inverted.maximumPixelsPerSecond = 50.0;
            Marquee marquee{ inverted };
            Check(marquee.Start(100.0), L"marquee.inverted_speed_bounds_start");
            marquee.Advance(100);
            marquee.Advance(1000);
            Check(almost(marquee.OffsetPx(), 100.0),
                L"marquee.inverted_speed_bounds_use_the_lower_bound");
        }
        {
            MarqueeTiming negativeMinimum = timing();
            negativeMinimum.minimumPixelsPerSecond = -100.0;
            Marquee marquee{ negativeMinimum };
            Check(marquee.Start(1.0), L"marquee.negative_minimum_speed_is_clamped_to_zero");
        }
        {
            // A fresh Start replaces whatever was running: a row that changes hands must never
            // inherit the old row's offset or phase.
            Marquee marquee{ timing() };
            Check(marquee.Start(100.0), L"marquee.restart_starts_first_cycle");
            marquee.Advance(100);
            marquee.Advance(500);
            Check(almost(marquee.OffsetPx(), 50.0), L"marquee.restart_offset_is_live");
            Check(marquee.Start(40.0), L"marquee.restart_with_shorter_distance");
            Check(marquee.Phase() == MarqueePhase::StartHold && almost(marquee.OffsetPx(), 0.0),
                L"marquee.restart_resets_the_cycle");
            Check(almost(marquee.DistancePx(), 40.0), L"marquee.restart_takes_the_new_distance");
        }
    }

    // Analysis prompt: the client half of `analysis.vlm_caption_prompt`.
    //
    // The daemon trims, refuses an all-blank value and refuses more than 2048 UTF-8 bytes; the
    // panel mirrors those rules so a draft never costs a round trip only to be rejected.  These
    // cases pin the shipped default, both sides of the byte budget and the encoding shapes that
    // the frame encoder's WC_ERR_INVALID_CHARS would throw on.
    void RunAnalysisPrompt()
    {
        using insights::CaptionPromptDraft;
        using insights::CaptionPromptUtf8Bytes;
        using insights::MaxCaptionPromptBytes;

        // The wchar_t literal here duplicates AnalysisPrompt.h and the Rust constant; the byte
        // count pins the UTF-8 encoding of the punctuation, which editors like to normalise.
        std::wstring const expected =
            L"为搜索索引客观描述画面：先写可辨认的主体与动作，再补充最有区分度的2–4项细节，如环境、数量、颜色、外观、服饰、物品、背景或位置关系。用描述紧凑具体，不允许空泛概括；看不清的略过，不猜测、不转写文字、不加前缀。";
        CheckEq(std::wstring{ insights::DefaultCaptionPrompt }, expected,
            L"prompt.default_matches_the_shipped_text");
        bool unpaired = false;
        CheckCount(CaptionPromptUtf8Bytes(expected, unpaired), 311u,
            L"prompt.default_is_311_utf8_bytes");
        Check(!unpaired, L"prompt.default_is_well_formed_utf16");

        // Encoding widths, including both sides of each wchar_t threshold.
        CheckCount(CaptionPromptUtf8Bytes(L"A", unpaired), 1u, L"prompt.ascii_is_one_byte");
        CheckCount(CaptionPromptUtf8Bytes(L"\x7F", unpaired), 1u, L"prompt.del_is_one_byte");
        CheckCount(CaptionPromptUtf8Bytes(L"\x80", unpaired), 2u, L"prompt.u0080_is_two_bytes");
        CheckCount(CaptionPromptUtf8Bytes(L"\x7FF", unpaired), 2u, L"prompt.u07ff_is_two_bytes");
        CheckCount(CaptionPromptUtf8Bytes(L"\x800", unpaired), 3u, L"prompt.u0800_is_three_bytes");
        CheckCount(CaptionPromptUtf8Bytes(L"\xFFFF", unpaired), 3u, L"prompt.uFFFF_is_three_bytes");
        CheckCount(CaptionPromptUtf8Bytes(L"\xD83D\xDE00", unpaired), 4u,
            L"prompt.surrogate_pair_is_four_bytes");
        Check(!unpaired, L"prompt.surrogate_pair_is_well_formed");
        CheckCount(CaptionPromptUtf8Bytes(L"\xD83D", unpaired), 3u,
            L"prompt.lone_high_surrogate_counts_three_bytes");
        Check(unpaired, L"prompt.lone_high_surrogate_is_flagged");
        CheckCount(CaptionPromptUtf8Bytes(L"\xDE00", unpaired), 3u,
            L"prompt.lone_low_surrogate_counts_three_bytes");
        Check(unpaired, L"prompt.lone_low_surrogate_is_flagged");
        CheckCount(CaptionPromptUtf8Bytes(L"\xD83D" L"A", unpaired), 4u,
            L"prompt.high_surrogate_before_ascii_counts_three_plus_one");
        Check(unpaired, L"prompt.high_surrogate_before_ascii_is_flagged");

        // Unicode White_Space, which is exactly what Rust's str::trim removes.
        wchar_t const blank[] = {
            0x0009, 0x000A, 0x000B, 0x000C, 0x000D, 0x0020, 0x0085, 0x00A0, 0x1680,
            0x2000, 0x2001, 0x2002, 0x2003, 0x2004, 0x2005, 0x2006, 0x2007, 0x2008,
            0x2009, 0x200A, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000,
        };
        for (wchar_t const code : blank) {
            Check(insights::IsCaptionPromptBlank(code), L"prompt.white_space_is_blank",
                L"code=" + std::to_wstring(static_cast<unsigned int>(code)));
        }
        Check(!insights::IsCaptionPromptBlank(0x0000), L"prompt.nul_is_not_blank");
        Check(!insights::IsCaptionPromptBlank(0x000E), L"prompt.control_above_cr_is_not_blank");
        Check(!insights::IsCaptionPromptBlank(L'a'), L"prompt.letter_is_not_blank");
        Check(!insights::IsCaptionPromptBlank(0x180E),
            L"prompt.mongolian_vowel_separator_is_not_blank");
        Check(!insights::IsCaptionPromptBlank(0x200B), L"prompt.zero_width_space_is_not_blank");
        Check(!insights::IsCaptionPromptBlank(0xFEFF), L"prompt.byte_order_mark_is_not_blank");

        std::wstring normalized;

        // A blank draft is a request to restore the default, not a value.
        Check(insights::NormalizeCaptionPrompt(L"", normalized) == CaptionPromptDraft::RestoreDefault,
            L"prompt.empty_restores_the_default");
        Check(normalized.empty(), L"prompt.empty_clears_the_result");
        Check(insights::NormalizeCaptionPrompt(L" \t\r\n\u3000", normalized)
            == CaptionPromptDraft::RestoreDefault, L"prompt.all_blank_restores_the_default");
        Check(normalized.empty(), L"prompt.all_blank_clears_the_result");

        // Trimming is what makes the read-back comparison agree with the daemon.
        Check(insights::NormalizeCaptionPrompt(L"  描述画面  ", normalized)
            == CaptionPromptDraft::Valid, L"prompt.padded_text_is_valid");
        CheckEq(normalized, L"描述画面", L"prompt.padded_text_is_trimmed");
        Check(insights::NormalizeCaptionPrompt(L"\t描述画面\n", normalized)
            == CaptionPromptDraft::Valid, L"prompt.tab_and_newline_are_trimmed");
        CheckEq(normalized, L"描述画面", L"prompt.tab_and_newline_result");
        Check(insights::NormalizeCaptionPrompt(L"  A  B  ", normalized) == CaptionPromptDraft::Valid,
            L"prompt.inner_spaces_are_kept");
        CheckEq(normalized, L"A  B", L"prompt.inner_spaces_are_not_collapsed");

        // Both sides of the byte budget.  2048 is accepted; 2049 is not; a length is never
        // silently clamped because the panel would then disagree with its own read-back.
        Check(insights::NormalizeCaptionPrompt(std::wstring(2047, L'a'), normalized)
            == CaptionPromptDraft::Valid, L"prompt.max_minus_one_byte_is_valid");
        CheckCount(normalized.size(), 2047u, L"prompt.max_minus_one_byte_result");
        Check(insights::NormalizeCaptionPrompt(std::wstring(MaxCaptionPromptBytes, L'a'), normalized)
            == CaptionPromptDraft::Valid, L"prompt.max_bytes_is_valid");
        CheckCount(normalized.size(), MaxCaptionPromptBytes, L"prompt.max_bytes_result");
        Check(insights::NormalizeCaptionPrompt(std::wstring(MaxCaptionPromptBytes + 1, L'a'),
            normalized) == CaptionPromptDraft::TooLong, L"prompt.max_plus_one_byte_is_too_long");
        Check(normalized.empty(), L"prompt.too_long_clears_the_result");

        // The budget is bytes, not characters: 1024 CJK characters are 3072 bytes.
        Check(insights::NormalizeCaptionPrompt(std::wstring(1024, L'\u4E2D'), normalized)
            == CaptionPromptDraft::TooLong, L"prompt.cjk_character_count_is_not_the_budget");
        Check(insights::NormalizeCaptionPrompt(std::wstring(682, L'\u4E2D') + L"\u00E9",
            normalized) == CaptionPromptDraft::Valid, L"prompt.mixed_width_exactly_max_is_valid");
        CheckCount(CaptionPromptUtf8Bytes(normalized, unpaired), 2048u,
            L"prompt.mixed_width_exactly_max_is_2048_bytes");
        Check(insights::NormalizeCaptionPrompt(std::wstring(682, L'\u4E2D') + L"\u00E9A",
            normalized) == CaptionPromptDraft::TooLong,
            L"prompt.mixed_width_max_plus_one_is_too_long");

        // Emoji: 512 fit in 2048 bytes, 513 do not.
        std::wstring emoji;
        for (int index = 0; index < 512; ++index) {
            emoji += L"\xD83D\xDE00";
        }
        Check(insights::NormalizeCaptionPrompt(emoji, normalized) == CaptionPromptDraft::Valid,
            L"prompt.512_emoji_is_valid");
        CheckCount(CaptionPromptUtf8Bytes(normalized, unpaired), 2048u,
            L"prompt.512_emoji_is_2048_bytes");
        emoji += L"\xD83D\xDE00";
        Check(insights::NormalizeCaptionPrompt(emoji, normalized) == CaptionPromptDraft::TooLong,
            L"prompt.513_emoji_is_too_long");

        // An unpaired surrogate would throw in the frame encoder and must never be sent.
        Check(insights::NormalizeCaptionPrompt(L"描述\xD83D", normalized)
            == CaptionPromptDraft::InvalidUnicode, L"prompt.lone_high_surrogate_is_invalid");
        Check(normalized.empty(), L"prompt.invalid_unicode_clears_the_result");
        Check(insights::NormalizeCaptionPrompt(L"\xDE00描述", normalized)
            == CaptionPromptDraft::InvalidUnicode, L"prompt.lone_low_surrogate_is_invalid");
        Check(insights::NormalizeCaptionPrompt(L"描述\xD83D" L"x", normalized)
            == CaptionPromptDraft::InvalidUnicode,
            L"prompt.high_surrogate_followed_by_ascii_is_invalid");

        // RestoreDefault is decided before the encoding check: a blank draft is the default
        // request, and blank text cannot encode invalid UTF-16.
        Check(insights::NormalizeCaptionPrompt(L"\u3000", normalized)
            == CaptionPromptDraft::RestoreDefault, L"prompt.blank_after_trim_wins_over_length");

        // Restoring the default deletes a row, and the daemon reports a delete of an absent
        // row as "not found".  The panel must therefore ask first: an empty read-back already
        // means the default is in force and no delete is sent.
        Check(!insights::CaptionPromptNeedsDelete(L""),
            L"prompt.absent_row_needs_no_delete");
        Check(insights::CaptionPromptNeedsDelete(L"x"),
            L"prompt.stored_row_needs_delete");
        Check(insights::CaptionPromptNeedsDelete(L" "),
            L"prompt.whitespace_readback_still_needs_delete");
        Check(insights::CaptionPromptNeedsDelete(insights::DefaultCaptionPrompt),
            L"prompt.default_text_as_row_needs_delete");
    }

    // The Settings page creates <exe_dir>\tpa on first paint, but must not
    // rewrite an existing drop target.  Exercise the real filesystem contract
    // under _tmp instead of relying on the UI wiring alone.
    void RunMediaToolsFolder()
    {
        std::wstring failure;
        Check(!insights::EnsureMediaToolsFolderAt(std::filesystem::path{}, failure).has_value(),
            L"mediatools.empty_install_directory_rejected");
        Check(!failure.empty(), L"mediatools.empty_install_directory_has_reason");

        std::error_code error;
        std::filesystem::path const probeRoot =
            std::filesystem::current_path(error) / L"_tmp" / L"logicprobe" / L"mediatools";
        Check(!error, L"mediatools.probe_root_resolved");
        std::filesystem::remove_all(probeRoot, error);
        Check(!error, L"mediatools.probe_root_cleanup");

        const auto first = insights::EnsureMediaToolsFolderAt(probeRoot, failure);
        Check(first.has_value(), L"mediatools.missing_tpa_created");
        Check(failure.empty(), L"mediatools.create_has_no_failure");
        Check(first && std::filesystem::is_directory(*first, error),
            L"mediatools.created_path_is_directory");

        const std::filesystem::path sentinel = first ? *first / L"keep.txt" : probeRoot / L"keep.txt";
        {
            std::ofstream stream{ sentinel, std::ios::binary | std::ios::trunc };
            stream << "keep";
        }
        const auto second = insights::EnsureMediaToolsFolderAt(probeRoot, failure);
        Check(first.has_value() && second.has_value() && second->wstring() == first->wstring(),
            L"mediatools.existing_tpa_is_returned_unchanged");
        Check(std::filesystem::exists(sentinel, error), L"mediatools.existing_tpa_content_preserved");

        std::filesystem::remove_all(probeRoot, error);
        std::filesystem::create_directories(probeRoot, error);
        Check(!error, L"mediatools.file_collision_root_created");
        const std::filesystem::path collision = probeRoot / L"tpa";
        {
            std::ofstream stream{ collision, std::ios::binary | std::ios::trunc };
            stream << "not a directory";
        }
        const auto blocked = insights::EnsureMediaToolsFolderAt(probeRoot, failure);
        Check(!blocked.has_value(), L"mediatools.file_collision_rejected");
        Check(!failure.empty(), L"mediatools.file_collision_has_reason");
        Check(std::filesystem::is_regular_file(collision, error),
            L"mediatools.file_collision_is_not_overwritten");

        std::filesystem::remove_all(probeRoot, error);
        Check(!error, L"mediatools.probe_artifacts_removed");
    }

    // llama.cpp sizing panel: the client half of the five `analysis.vlm_*` runtime keys.
    //
    // The daemon refuses an out-of-range number rather than clamping it, so the panel has to
    // make exactly the same decision; otherwise a save would come back changed and look like
    // a typo was silently rewritten.  These cases pin the shipped ranges, the Rust
    // `u32::from_str` shapes (leading '+', no sign, no float/exponent/hex/underscore), the
    // both-sides-of-the-boundary grid, and the server-path preflight.
    void RunVlmRuntimeSettings()
    {
        using insights::ParseVlmInteger;
        using insights::TrimSettingText;
        using insights::VlmServerPathDraft;

        CheckCount(insights::MinVlmThreads, 1u, L"vlmruntime.threads_minimum");
        CheckCount(insights::MaxVlmThreads, 8u, L"vlmruntime.threads_maximum");
        CheckCount(insights::DefaultVlmThreads, 4u, L"vlmruntime.threads_default");
        CheckCount(insights::MinVlmCtxTokens, 1024u, L"vlmruntime.ctx_minimum");
        CheckCount(insights::MaxVlmCtxTokens, 32768u, L"vlmruntime.ctx_maximum");
        CheckCount(insights::DefaultVlmCtxTokens, 8192u, L"vlmruntime.ctx_default");
        CheckCount(insights::MinVlmMaxNewTokens, 1u, L"vlmruntime.new_tokens_minimum");
        CheckCount(insights::MaxVlmMaxNewTokens, 128u, L"vlmruntime.new_tokens_maximum");
        CheckCount(insights::DefaultVlmMaxNewTokens, 48u, L"vlmruntime.new_tokens_default");
        CheckCount(insights::MinVlmImageSide, 128u, L"vlmruntime.image_side_minimum");
        CheckCount(insights::MaxVlmImageSide, 1024u, L"vlmruntime.image_side_maximum");
        CheckCount(insights::DefaultVlmImageSide, 384u, L"vlmruntime.image_side_default");
        CheckCount(insights::MaxVlmServerPathChars, 32767u, L"vlmruntime.server_path_capacity");

        auto const threads = [](std::wstring const& text)
        {
            return insights::ParseVlmInteger(text, insights::MinVlmThreads,
                insights::MaxVlmThreads);
        };
        auto const ctx = [](std::wstring const& text)
        {
            return insights::ParseVlmInteger(text, insights::MinVlmCtxTokens,
                insights::MaxVlmCtxTokens);
        };
        auto const newTokens = [](std::wstring const& text)
        {
            return insights::ParseVlmInteger(text, insights::MinVlmMaxNewTokens,
                insights::MaxVlmMaxNewTokens);
        };
        auto const side = [](std::wstring const& text)
        {
            return insights::ParseVlmInteger(text, insights::MinVlmImageSide,
                insights::MaxVlmImageSide);
        };

        // Leading and trailing Unicode White_Space is what Rust's str::trim removes; the
        // daemon stores the trimmed value and the worker compares the read-back exactly.
        CheckEq(TrimSettingText(L"  \t 4 \r\n\u3000"), L"4", L"vlmruntime.trim_edges");
        CheckEq(TrimSettingText(L"4 5"), L"4 5", L"vlmruntime.trim_keeps_inner_space");

        // Boundary - 1 / boundary / boundary + 1 for every lever.
        Check(!threads(L"0").has_value(), L"vlmruntime.threads_below_minimum_rejected");
        Check(threads(L"1").value_or(0u) == 1u, L"vlmruntime.threads_at_minimum");
        Check(threads(L"8").value_or(0u) == 8u, L"vlmruntime.threads_at_maximum");
        Check(!threads(L"9").has_value(), L"vlmruntime.threads_above_maximum_rejected");
        Check(!ctx(L"1023").has_value(), L"vlmruntime.ctx_below_minimum_rejected");
        Check(ctx(L"1024").value_or(0u) == 1024u, L"vlmruntime.ctx_at_minimum");
        Check(ctx(L"32768").value_or(0u) == 32768u, L"vlmruntime.ctx_at_maximum");
        Check(!ctx(L"32769").has_value(), L"vlmruntime.ctx_above_maximum_rejected");
        Check(!newTokens(L"0").has_value(), L"vlmruntime.new_tokens_below_minimum_rejected");
        Check(newTokens(L"1").value_or(0u) == 1u, L"vlmruntime.new_tokens_at_minimum");
        Check(newTokens(L"128").value_or(0u) == 128u, L"vlmruntime.new_tokens_at_maximum");
        Check(!newTokens(L"129").has_value(), L"vlmruntime.new_tokens_above_maximum_rejected");
        Check(!side(L"127").has_value(), L"vlmruntime.image_side_below_minimum_rejected");
        Check(side(L"128").value_or(0u) == 128u, L"vlmruntime.image_side_at_minimum");
        Check(side(L"1024").value_or(0u) == 1024u, L"vlmruntime.image_side_at_maximum");
        Check(!side(L"1025").has_value(), L"vlmruntime.image_side_above_maximum_rejected");

        // Rust's u32::from_str accepts a leading '+'; it rejects a sign, floats, exponents,
        // hex, digit separators, whitespace inside the number and an empty draft.
        Check(threads(L"+4").value_or(0u) == 4u, L"vlmruntime.leading_plus_is_accepted");
        Check(threads(L" +8 ").value_or(0u) == 8u, L"vlmruntime.padded_plus_is_accepted");
        Check(!threads(L"-1").has_value(), L"vlmruntime.negative_rejected");
        Check(!threads(L"+").has_value(), L"vlmruntime.bare_plus_rejected");
        Check(!threads(L"4.0").has_value(), L"vlmruntime.float_rejected");
        Check(!threads(L"1e3").has_value(), L"vlmruntime.exponent_rejected");
        Check(!threads(L"0x10").has_value(), L"vlmruntime.hex_rejected");
        Check(!threads(L"1_000").has_value(), L"vlmruntime.underscore_rejected");
        Check(!threads(L"4 5").has_value(), L"vlmruntime.inner_space_rejected");
        Check(!threads(L"").has_value(), L"vlmruntime.empty_rejected");
        Check(!threads(L"   ").has_value(), L"vlmruntime.all_blank_rejected");
        Check(!threads(L"999999999999999999999999999999").has_value(),
            L"vlmruntime.overflow_rejected");
        Check(!threads(L"4294967296").has_value(), L"vlmruntime.u32_overflow_rejected");
        Check(!threads(L"٤").has_value(), L"vlmruntime.non_ascii_digit_rejected");

        // Server path: blank means "probe the shipped location"; a non-blank value must be an
        // existing regular file, and the preflight must never throw on a malformed paste.
        std::wstring normalized;
        Check(insights::NormalizeVlmServerPath(L"", normalized)
            == VlmServerPathDraft::AutoProbe, L"vlmruntime.blank_server_path_is_auto_probe");
        Check(normalized.empty(), L"vlmruntime.blank_server_path_normalizes_empty");
        Check(insights::NormalizeVlmServerPath(L" \t\r\n\u3000", normalized)
            == VlmServerPathDraft::AutoProbe, L"vlmruntime.all_blank_server_path_is_auto_probe");
        Check(insights::NormalizeVlmServerPath(
                L"_tmp/logicprobe/definitely-missing-llama-server.exe", normalized)
            == VlmServerPathDraft::MissingFile, L"vlmruntime.missing_server_file_rejected");
        Check(insights::NormalizeVlmServerPath(L"<>\n\0bad", normalized)
            == VlmServerPathDraft::MissingFile, L"vlmruntime.malformed_server_path_rejected");

        std::wstring const tooLong(insights::MaxVlmServerPathChars + 1u, L'a');
        Check(insights::NormalizeVlmServerPath(tooLong, normalized)
            == VlmServerPathDraft::TooLong, L"vlmruntime.oversized_server_path_rejected");

        // A real file in _tmp proves the accept path and the trimming contract.  The probe
        // creates and removes only its own file and directory; it never touches the daemon
        // tree.
        std::error_code filesystemError;
        std::filesystem::path const probeDir =
            std::filesystem::current_path(filesystemError) / L"_tmp" / L"logicprobe" / L"vlmruntime";
        Check(!filesystemError, L"vlmruntime.probe_directory_base_resolved");
        std::filesystem::create_directories(probeDir, filesystemError);
        Check(!filesystemError, L"vlmruntime.probe_directory_created");
        std::filesystem::path const probeFile = probeDir / L"llama-server.exe";
        {
            std::ofstream stream{ probeFile, std::ios::binary | std::ios::trunc };
            stream << "probe";
        }
        Check(std::filesystem::is_regular_file(probeFile, filesystemError),
            L"vlmruntime.probe_file_created");
        Check(insights::NormalizeVlmServerPath(L"  " + probeFile.wstring() + L"  ", normalized)
            == VlmServerPathDraft::Valid, L"vlmruntime.existing_server_file_accepted");
        CheckEq(normalized, probeFile.wstring(), L"vlmruntime.server_path_is_trimmed");
        Check(insights::NormalizeVlmServerPath(probeDir.wstring(), normalized)
            == VlmServerPathDraft::MissingFile, L"vlmruntime.directory_is_not_a_server_file");
        std::filesystem::remove(probeFile, filesystemError);
        std::filesystem::remove(probeDir, filesystemError);
        Check(!filesystemError, L"vlmruntime.probe_artifacts_removed");
    }

    // The result list interleaves three kinds of positions: parent rows from the daemon batch,
    // synthesised copy rows inside an open duplicate group, and rows that name no file at all -
    // the duplicate overflow line plus the blank padding that keeps the preview page height.
    // Clicking or arrowing onto such a row used to strand the selection, collapse the group and
    // fall back to the main list, so every navigation helper must skip it.
    void RunResultRowNavigation()
    {
        using insights::ResultRowSlot;

        Check(insights::IsFileRowSlot(0, -1), L"rownavigation.parent_is_a_file_row");
        Check(insights::IsFileRowSlot(-1, 0), L"rownavigation.copy_is_a_file_row");
        Check(insights::IsFileRowSlot(0, 0), L"rownavigation.both_indices_is_a_file_row");
        Check(!insights::IsFileRowSlot(-1, -1), L"rownavigation.no_file_slot_is_not_a_file_row");
        Check(!insights::IsFileRowSlot(-2, -1), L"rownavigation.negative_listed_is_not_a_file_row");
        Check(!insights::IsFileRowSlot(-1, -2), L"rownavigation.negative_copy_is_not_a_file_row");
        Check(insights::IsNoFileRowSlot(-1, -1), L"rownavigation.no_file_slot_reports_no_file");
        Check(!insights::IsNoFileRowSlot(0, -1), L"rownavigation.parent_reports_a_file");

        std::vector<ResultRowSlot> const slots = {
            { 0, -1 },   // parent
            { -1, 0 },   // copy child
            { -1, -1 },  // duplicate overflow line
            { 1, -1 },   // parent
            { -1, -1 },  // blank padding
        };
        const std::size_t full = slots.size();

        {
            std::vector<ResultRowSlot> const empty;
            CheckCount(insights::ResultFileRowCount(empty, 0), 0u,
                L"rownavigation.empty_list_counts_zero");
            Check(insights::FirstResultFileRow(empty, 0) == -1,
                L"rownavigation.empty_list_has_no_first_row");
            Check(insights::LastResultFileRow(empty, 0) == -1,
                L"rownavigation.empty_list_has_no_last_row");
            Check(insights::NextResultFileRow(empty, 0, -1) == -1,
                L"rownavigation.empty_list_has_no_next_row");
            Check(insights::PreviousResultFileRow(empty, 0, 0) == -1,
                L"rownavigation.empty_list_has_no_previous_row");
            Check(insights::NearestResultFileRow(empty, 0, 0) == -1,
                L"rownavigation.empty_list_has_no_nearest_row");
        }
        {
            CheckCount(insights::ResultFileRowCount(slots, full), 3u,
                L"rownavigation.count_skips_overflow_and_blanks");
            CheckCount(insights::ResultFileRowCount(slots, 3), 2u,
                L"rownavigation.count_respects_the_limit");
            CheckCount(insights::ResultFileRowCount(slots, 100), 3u,
                L"rownavigation.count_clamps_an_oversized_limit");
            Check(insights::FirstResultFileRow(slots, full) == 0,
                L"rownavigation.first_row_is_the_first_parent");
            Check(insights::LastResultFileRow(slots, full) == 3,
                L"rownavigation.last_row_skips_trailing_padding");
            Check(insights::FirstResultFileRow(slots, 0) == -1,
                L"rownavigation.zero_limit_has_no_first_row");
            Check(insights::LastResultFileRow(slots, 0) == -1,
                L"rownavigation.zero_limit_has_no_last_row");
        }
        {
            Check(insights::NextResultFileRow(slots, full, 0) == 1,
                L"rownavigation.next_visits_a_copy_row");
            Check(insights::NextResultFileRow(slots, full, 1) == 3,
                L"rownavigation.next_skips_the_overflow_line");
            Check(insights::NextResultFileRow(slots, full, 3) == -1,
                L"rownavigation.next_stops_at_the_end");
            Check(insights::NextResultFileRow(slots, full, -1) == 0,
                L"rownavigation.next_without_selection_returns_the_first_row");
            Check(insights::NextResultFileRow(slots, full, 4) == -1,
                L"rownavigation.next_after_padding_returns_nothing");
            Check(insights::PreviousResultFileRow(slots, full, 3) == 1,
                L"rownavigation.previous_skips_the_overflow_line");
            Check(insights::PreviousResultFileRow(slots, full, 2) == 1,
                L"rownavigation.previous_from_the_overflow_line_lands_on_a_file");
            Check(insights::PreviousResultFileRow(slots, full, 1) == 0,
                L"rownavigation.previous_walks_back_to_the_parent");
            Check(insights::PreviousResultFileRow(slots, full, 0) == -1,
                L"rownavigation.previous_at_the_top_returns_nothing");
            Check(insights::PreviousResultFileRow(slots, full, -1) == -1,
                L"rownavigation.previous_without_selection_returns_nothing");
        }
        {
            Check(insights::PageResultFileRow(slots, full, -1, 1, true) == 0,
                L"rownavigation.page_forward_without_selection_lands_on_the_first_file");
            Check(insights::PageResultFileRow(slots, full, 0, 2, true) == 3,
                L"rownavigation.page_forward_counts_file_rows_only");
            Check(insights::PageResultFileRow(slots, full, 0, 1, true) == 1,
                L"rownavigation.page_forward_one_step_lands_on_the_copy_row");
            Check(insights::PageResultFileRow(slots, full, 3, 3, true) == -1,
                L"rownavigation.page_forward_past_the_end_returns_nothing");
            Check(insights::PageResultFileRow(slots, full, 3, 2, false) == 0,
                L"rownavigation.page_backward_counts_file_rows_only");
            Check(insights::PageResultFileRow(slots, full, 2, 1, false) == 1,
                L"rownavigation.page_backward_from_the_overflow_line_lands_on_a_file");
            Check(insights::PageResultFileRow(slots, full, 0, 1, false) == -1,
                L"rownavigation.page_backward_at_the_top_returns_nothing");
            Check(insights::PageResultFileRow(slots, full, -1, 1, false) == -1,
                L"rownavigation.page_backward_without_selection_returns_nothing");
            Check(insights::PageResultFileRow(slots, full, 0, 0, true) == -1,
                L"rownavigation.page_with_zero_step_returns_nothing");
            Check(insights::PageResultFileRow(slots, full, 0, -1, true) == -1,
                L"rownavigation.page_with_negative_step_returns_nothing");
            std::vector<ResultRowSlot> const noFiles = { { -1, -1 }, { -1, -1 } };
            Check(insights::PageResultFileRow(noFiles, noFiles.size(), -1, 1, true) == -1,
                L"rownavigation.page_over_padding_only_returns_nothing");
        }
        {
            Check(insights::NearestResultFileRow(slots, full, 2) == 1,
                L"rownavigation.nearest_prefers_the_file_before_the_row");
            Check(insights::NearestResultFileRow(slots, full, -1) == 0,
                L"rownavigation.nearest_without_anchor_returns_the_first_file");
            Check(insights::NearestResultFileRow(slots, full, 4) == 3,
                L"rownavigation.nearest_from_trailing_padding_walks_back");
            std::vector<ResultRowSlot> const leadingPadding = {
                { -1, -1 }, { -1, -1 }, { 5, -1 }, { -1, -1 } };
            Check(insights::NearestResultFileRow(leadingPadding, leadingPadding.size(), 1) == 2,
                L"rownavigation.nearest_falls_forward_when_nothing_precedes");
            Check(insights::NearestResultFileRow(leadingPadding, leadingPadding.size(), 3) == 2,
                L"rownavigation.nearest_walks_back_from_trailing_padding");
            Check(insights::NearestResultFileRow(leadingPadding, leadingPadding.size(), 1000) == 2,
                L"rownavigation.nearest_clamps_an_out_of_range_anchor");
        }        {
            // The count line belongs to the group directly above it: the parent plus its copies.
            // A press on that line pins the group instead of folding it back into the answer.
            Check(insights::OwningParentRowForSlot(slots, full, 2) == 0,
                L"rownavigation.overflow_owner_is_the_parent_behind_its_copies");
            std::vector<ResultRowSlot> const bareGroup = { { 7, -1 }, { -1, -1 }, { 8, -1 } };
            Check(insights::OwningParentRowForSlot(bareGroup, bareGroup.size(), 1) == 0,
                L"rownavigation.overflow_without_copies_still_finds_the_parent");
            std::vector<ResultRowSlot> const twoGroups = {
                { 1, -1 }, { -1, 0 }, { -1, -1 }, { 2, -1 }, { -1, 1 }, { -1, -1 } };
            Check(insights::OwningParentRowForSlot(twoGroups, twoGroups.size(), 5) == 3,
                L"rownavigation.second_count_line_owns_the_second_group");
            Check(insights::OwningParentRowForSlot(twoGroups, twoGroups.size(), 2) == 0,
                L"rownavigation.first_count_line_owns_the_first_group");
            std::vector<ResultRowSlot> const leadingLine = { { -1, -1 }, { -1, -1 } };
            Check(insights::OwningParentRowForSlot(leadingLine, leadingLine.size(), 1) == -1,
                L"rownavigation.count_line_without_a_group_has_no_owner");
            Check(insights::OwningParentRowForSlot(slots, full, 0) == -1,
                L"rownavigation.parent_row_owns_no_count_line");
            Check(insights::OwningParentRowForSlot(slots, full, 100) == -1,
                L"rownavigation.owner_scan_clamps_an_out_of_range_slot");
            std::vector<ResultRowSlot> const emptyRows;
            Check(insights::OwningParentRowForSlot(emptyRows, 0, 0) == -1,
                L"rownavigation.owner_scan_over_an_empty_list_returns_nothing");
        }
        {
            // The hit targets are matched by automation id: the template-scoped x:Name does not
            // survive on the runtime element, and a badge's text child stands between the pointer
            // and its capsule.  An unknown non-empty id names no affordance so it cannot be
            // mistaken for a row body, while an empty id is the plain body.
            Check(insights::ResolveHitAffordance(L"ChevronButton")
                    == insights::ResultHitAffordance::Chevron,
                L"rownavigation.arrow_id_resolves_to_the_chevron");
            Check(insights::ResolveHitAffordance(L"DuplicateToggleButton")
                    == insights::ResultHitAffordance::Capsule,
                L"rownavigation.duplicate_capsule_id_resolves_to_the_capsule");
            Check(insights::ResolveHitAffordance(L"SimilarToggleButton")
                    == insights::ResultHitAffordance::Capsule,
                L"rownavigation.similar_capsule_id_resolves_to_the_capsule");
            Check(insights::ResolveHitAffordance(insights::kOverflowAutomationId)
                    == insights::ResultHitAffordance::Overflow,
                L"rownavigation.overflow_id_resolves_to_the_overflow_line");
            Check(insights::ResolveHitAffordance(L"")
                    == insights::ResultHitAffordance::Body,
                L"rownavigation.empty_id_resolves_to_the_body");
            // Body keeps its pointer meaning but is never a Click-wired group control: the
            // connector early-return once used "!= None" here, which swallowed every page-scope
            // element and crashed the first geometry pass on a null StatusPanel.
            Check(!insights::IsGroupAffordance(insights::ResultHitAffordance::Body),
                L"rownavigation.body_is_not_a_group_affordance");
            Check(!insights::IsGroupAffordance(insights::ResultHitAffordance::None),
                L"rownavigation.none_is_not_a_group_affordance");
            Check(insights::ResolveHitAffordance(L"DuplicateBadge")
                    == insights::ResultHitAffordance::None,
                L"rownavigation.badge_text_resolves_to_nothing");
            Check(insights::ResolveHitAffordance(L"ResultList")
                    == insights::ResultHitAffordance::None,
                L"rownavigation.list_id_resolves_to_nothing");
            Check(insights::ResolveHitAffordance(L"chevronbutton")
                    == insights::ResultHitAffordance::None,
                L"rownavigation.ids_are_case_sensitive");
            Check(insights::kOverflowAutomationId == L"OverflowExpandButton",
                L"rownavigation.overflow_id_matches_the_template");
            constexpr std::size_t groupIds = sizeof(insights::kGroupAffordanceIds)
                / sizeof(insights::kGroupAffordanceIds[0]);
            Check(groupIds == 4u, L"rownavigation.four_group_affordance_ids");
            for (std::size_t i = 0; i < groupIds; ++i) {
                Check(insights::ResolveHitAffordance(insights::kGroupAffordanceIds[i])
                        != insights::ResultHitAffordance::None,
                    L"rownavigation.every_wired_id_resolves_to_an_affordance");
                Check(insights::IsGroupAffordance(
                        insights::ResolveHitAffordance(insights::kGroupAffordanceIds[i])),
                    L"rownavigation.every_wired_id_is_a_group_affordance");
                for (std::size_t j = i + 1; j < groupIds; ++j) {
                    Check(insights::kGroupAffordanceIds[i] != insights::kGroupAffordanceIds[j],
                        L"rownavigation.group_affordance_ids_are_distinct");
                }
            }
        }
        {
            // Guide 7.2: collapsed points right, expanded points down.  One helper so the
            // template default, the render pass and the expansion pass cannot disagree.
            Check(std::wstring_view(insights::ExpansionChevronGlyph(true)) == L"\uE96E",
                L"rownavigation.expanded_glyph_points_down");
            Check(std::wstring_view(insights::ExpansionChevronGlyph(false)) == L"\uE970",
                L"rownavigation.collapsed_glyph_points_right");
            Check(std::wstring_view(insights::ExpansionChevronGlyph(true))
                    != std::wstring_view(insights::ExpansionChevronGlyph(false)),
                L"rownavigation.the_two_glyphs_differ");
        }
        {
            struct TapSlot
            {
                int listed = -1;
                int copy = -1;
                bool overflow = false;
            };
            std::vector<TapSlot> const tap = {
                { 0, -1, false },   // parent that owns a group
                { -1, 0, false },   // copy child of row 0
                { -1, -1, true },   // overflow line for row 0's group
                { 1, -1, false },   // parent with no group
                { -1, -1, false },  // blank padding
            };
            const std::size_t tapFull = tap.size();

            auto const expect = [](insights::ResultTapDecision const& d,
                                   insights::ResultTapAction action, int row)
            {
                return d.action == action && d.row == row;
            };

            using insights::ResultHitAffordance;
            using insights::ResultTapAction;
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 0, tap, tapFull),
                         ResultTapAction::ToggleGroup, 0),
                L"rownavigation.tap_on_the_arrow_toggles_its_own_group");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Capsule, 0, tap, tapFull),
                         ResultTapAction::ExpandGroup, 0),
                L"rownavigation.tap_on_a_capsule_opens_and_never_folds");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 0, tap, tapFull),
                         ResultTapAction::ExpandGroup, 0),
                L"rownavigation.parent_body_click_expands_its_group");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 1, tap, tapFull),
                         ResultTapAction::ToggleGroup, 0),
                L"rownavigation.copy_arrow_folds_the_owning_group");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Capsule, 1, tap, tapFull),
                         ResultTapAction::ExpandGroup, 0),
                L"rownavigation.copy_capsule_opens_the_owning_group");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 1, tap, tapFull),
                         ResultTapAction::ExpandGroup, 0),
                L"rownavigation.copy_row_body_click_expands_the_owning_group");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 2, tap, tapFull),
                         ResultTapAction::ExpandOverflow, 2),
                L"rownavigation.overflow_line_expands_on_any_known_affordance");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Capsule, 2, tap, tapFull),
                         ResultTapAction::ExpandOverflow, 2),
                L"rownavigation.overflow_line_expands_on_a_capsule_hit");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Overflow, 2, tap, tapFull),
                         ResultTapAction::ExpandOverflow, 2),
                L"rownavigation.overflow_line_expands_on_its_own_button");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 2, tap, tapFull),
                         ResultTapAction::ExpandOverflow, 2),
                L"rownavigation.overflow_line_expands_on_a_body_click");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 3, tap, tapFull),
                         ResultTapAction::ToggleGroup, 3),
                L"rownavigation.a_plain_parent_still_toggles");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Capsule, 3, tap, tapFull),
                         ResultTapAction::ExpandGroup, 3),
                L"rownavigation.plain_parent_capsule_opens_only");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 3, tap, tapFull),
                         ResultTapAction::ExpandGroup, 3),
                L"rownavigation.plain_parent_body_click_keeps_the_row_owner");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::None, 0, tap, tapFull),
                         ResultTapAction::None, -1),
                L"rownavigation.unresolved_hit_does_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 4, tap, tapFull),
                         ResultTapAction::None, -1),
                L"rownavigation.blank_padding_does_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 4, tap, tapFull),
                         ResultTapAction::None, -1),
                L"rownavigation.blank_padding_ignores_a_plain_click");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Overflow, 4, tap, tapFull),
                         ResultTapAction::None, -1),
                L"rownavigation.blank_padding_ignores_the_overflow_button");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, -1, tap, tapFull),
                         ResultTapAction::None, -1),
                L"rownavigation.no_slot_does_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 5, tap, tapFull),
                         ResultTapAction::None, -1),
                L"rownavigation.out_of_range_slot_does_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Overflow, 2, tap, 2),
                         ResultTapAction::None, -1),
                L"rownavigation.limit_excludes_the_overflow_line");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 0, tap, 0),
                         ResultTapAction::None, -1),
                L"rownavigation.zero_limit_does_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 100, tap, 100),
                         ResultTapAction::None, -1),
                L"rownavigation.oversized_limit_clamps_to_the_rows");

            // A copy row whose parent is not above it names no group, and an owner is only
            // accepted when it sits strictly before the clicked position.
            std::vector<TapSlot> const orphan = { { -1, 3, false } };
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 0,
                             orphan, orphan.size()),
                         ResultTapAction::None, -1),
                L"rownavigation.copy_without_a_parent_toggles_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Capsule, 0,
                             orphan, orphan.size()),
                         ResultTapAction::None, -1),
                L"rownavigation.orphan_copy_capsule_expands_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 0,
                             orphan, orphan.size()),
                         ResultTapAction::None, -1),
                L"rownavigation.orphan_copy_body_click_expands_nothing");
            std::vector<TapSlot> const reversed = { { -1, 0, false }, { 0, -1, false } };
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 0,
                             reversed, reversed.size()),
                         ResultTapAction::None, -1),
                L"rownavigation.copy_above_its_parent_toggles_nothing");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 0,
                             reversed, reversed.size()),
                         ResultTapAction::None, -1),
                L"rownavigation.copy_above_its_parent_body_click_expands_nothing");

            // A row that carries both indices is a parent, not a copy.
            std::vector<TapSlot> const both = { { 0, 0, false } };
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Chevron, 0,
                             both, both.size()),
                         ResultTapAction::ToggleGroup, 0),
                L"rownavigation.row_with_both_indices_toggles_as_a_parent");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Capsule, 0,
                             both, both.size()),
                         ResultTapAction::ExpandGroup, 0),
                L"rownavigation.row_with_both_indices_capsule_opens_only");

            // The overflow line is a sentence, so every known hit on it expands the group; the
            // caller re-checks that a group actually owns the row before pinning it.
            std::vector<TapSlot> const leadingOverflow = { { -1, -1, true }, { 4, -1, false } };
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Overflow, 0,
                             leadingOverflow, 2),
                         ResultTapAction::ExpandOverflow, 0),
                L"rownavigation.leading_overflow_line_is_still_the_expand_affordance");
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 0,
                             leadingOverflow, 2),
                         ResultTapAction::ExpandOverflow, 0),
                L"rownavigation.leading_overflow_line_expands_on_a_body_click");
            std::vector<TapSlot> const emptyTap;
            Check(expect(insights::ResolveResultTap(ResultHitAffordance::Body, 0, emptyTap, 0),
                         ResultTapAction::None, -1),
                L"rownavigation.empty_rows_do_nothing");
        }
        {
            std::vector<ResultRowSlot> const noFiles = { { -1, -1 }, { -1, -1 } };
            CheckCount(insights::ResultFileRowCount(noFiles, noFiles.size()), 0u,
                L"rownavigation.padding_only_list_counts_zero");
            Check(insights::FirstResultFileRow(noFiles, noFiles.size()) == -1,
                L"rownavigation.padding_only_list_has_no_first_row");
            Check(insights::LastResultFileRow(noFiles, noFiles.size()) == -1,
                L"rownavigation.padding_only_list_has_no_last_row");
            Check(insights::NextResultFileRow(noFiles, noFiles.size(), -1) == -1,
                L"rownavigation.padding_only_list_has_no_next_row");
            Check(insights::NearestResultFileRow(noFiles, noFiles.size(), 0) == -1,
                L"rownavigation.padding_only_list_has_no_nearest_row");
        }
        {
            // The clamps guard the int conversion used by the list index, not only the scan.
            Check(insights::MaxResultRowIndex
                    == static_cast<std::size_t>(std::numeric_limits<int>::max()),
                L"rownavigation.max_index_matches_the_int_limit");
            std::vector<ResultRowSlot> const one = { { 0, -1 } };
            Check(insights::BoundedResultRowLimit(one, 0) == 0u,
                L"rownavigation.zero_limit_bounds_to_zero");
            Check(insights::BoundedResultRowLimit(one, 1) == 1u,
                L"rownavigation.exact_limit_is_kept");
            Check(insights::BoundedResultRowLimit(one, 5) == 1u,
                L"rownavigation.oversized_limit_bounds_to_the_slot_count");
            Check(insights::FirstResultFileRow(one, 1) == 0,
                L"rownavigation.single_file_row_is_found_first");
            Check(insights::LastResultFileRow(one, 1) == 0,
                L"rownavigation.single_file_row_is_found_last");
        }
    }

    // Result-row match highlighting.  Red is a term the row spells out; blue is an ASCII near-miss
    // of a plain query.  The interesting edges are the n-gram window, whole-word needles, the
    // explicit syntax that turns fuzzy off, and the surrogate boundary the spans must not cut.
    void RunSearchMatchHighlight()
    {
        auto const spans = [](std::wstring_view text, std::wstring_view query)
        {
            return FindMatchHighlights(text, query);
        };

        Check(spans(L"", L"report").empty(), L"hl.empty_text_is_empty");
        Check(spans(L"report.txt", L"").empty(), L"hl.empty_query_is_empty");
        Check(FindMatchHighlights(L"report.txt", MatchHighlightPlan{}).empty(),
            L"hl.empty_plan_is_empty");
        Check(BuildMatchHighlightPlan(L"").Empty(), L"hl.empty_plan_builds_nothing");

        {
            const auto out = spans(L"\u5e74\u5ea6\u62a5\u544a2024.pdf", L"\u62a5\u544a");
            CheckCount(out.size(), 1u, L"hl.cjk_exact_is_one_span");
            Check(out.size() == 1u && out[0].start == 2 && out[0].length == 2,
                L"hl.cjk_exact_range");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.cjk_exact_is_red");
        }
        {
            // Single-character CJK is the engine's smallest query: `ps_simple` emits one token
            // per code point, so a lone hanzi is reachable and must be painted. The ASCII floor
            // stays at two units because one letter would paint almost every word.
            const auto single = spans(L"\u732b\u72d7.jpg", L"\u732b");
            CheckCount(single.size(), 1u, L"hl.single_hanzi_is_one_span");
            Check(single.size() == 1u && single[0].start == 0 && single[0].length == 1
                && single[0].kind == MatchHighlightKind::Exact,
                L"hl.single_hanzi_range_and_kind");
            Check(spans(L"\u732b\u72d7.jpg", L"\u9c7c").empty(),
                L"hl.single_hanzi_absent_is_empty");
            Check(spans(L"cat.jpg", L"c").empty(),
                L"hl.single_ascii_stays_below_floor");
            Check(spans(L"c.txt", L"c").empty(),
                L"hl.single_ascii_whole_word_stays_below_floor");
        }
        {
            // The rule is script-wide, not a hanzi list: kana and hangul syllables are one
            // code point each and follow the same path.
            const auto kana = spans(L"\u306d\u3053.txt", L"\u306d");
            Check(kana.size() == 1u && kana[0].start == 0 && kana[0].length == 1,
                L"hl.single_kana_matches");
            const auto hangul = spans(L"\ud55c\uad6d.txt", L"\ud55c");
            Check(hangul.size() == 1u && hangul[0].start == 0 && hangul[0].length == 1,
                L"hl.single_hangul_matches");
        }
        {
            // A quoted single-character CJK term takes the phrase branch; it used the same
            // 2-unit floor and must follow the script rule too.
            const auto quoted = BuildMatchHighlightPlan(L"\"\u732b\"");
            CheckCount(FindMatchHighlights(L"\u732b\u72d7.jpg", quoted).size(), 1u,
                L"hl.quoted_single_hanzi_builds_a_needle");
            Check(BuildMatchHighlightPlan(L"\"c\"").Empty(),
                L"hl.quoted_single_ascii_stays_below_floor");
            Check(CropToFirstMatch(L"head \u732b tail", L"\u732b").matched,
                L"hl.single_hanzi_crop_matches");
        }
        {
            // The row surfaced because the folder above it contains the query.  The title itself
            // does not spell the term, so a paint pass against the title must produce nothing:
            // a non-empty span here is exactly how a recycled row's previous query used to land
            // red marks on a filename that never contained the word.
            const auto out =
                spans(L"2048.cc-\u5029\u5029_20240528-000727-775.mp4", L"\u9ad8\u8ddf\u978b");
            Check(out.empty(), L"hl.path_only_match_paints_no_title_span");
        }
        {
            // A title that does spell the term marks the term itself, not a prefix or suffix that
            // happens to sit at the same offsets in some other row's recycled text.
            const std::wstring title =
                L"\u7eaf\u6b32\u7cfb\u773c\u955c\u5c0f\u9a9a\u8d27\uff0c\u6781\u54c1\u7f8e\u817f"
                L"\u9ad8\u8ddf\u978b.mp4";
            const auto out = spans(title, L"\u9ad8\u8ddf\u978b");
            CheckCount(out.size(), 1u, L"hl.title_match_is_one_span");
            Check(out.size() == 1u && out[0].start == 13 && out[0].length == 3
                && out[0].kind == MatchHighlightKind::Exact,
                L"hl.title_match_range_is_the_term");
        }
        {
            // UTF-16 offsets, not bytes: an astral character before the term occupies two units,
            // and the span must start after both halves rather than between them.
            const std::wstring title = L"a\U0001F600\u9ad8\u8ddf\u978b.txt";
            const auto out = spans(title, L"\u9ad8\u8ddf\u978b");
            CheckCount(out.size(), 1u, L"hl.astral_prefix_is_one_span");
            Check(out.size() == 1u && out[0].start == 3 && out[0].length == 3,
                L"hl.astral_prefix_range_uses_utf16_units");
        }
        {
            // KI-2026-11-13-04: the OCR lane separates every recognised glyph, so a scanned
            // page's preview body reads "cai gou yan shou bao gao" with one space between each
            // CJK unit.  The opt-in pass must still locate the query and paint the separators as
            // part of the same run; the default (result-row) pass must not change.
            const std::wstring body =
                L"\u91c7 \u8d2d \u9a8c \u6536 \u62a5 \u544a";
            const auto out = FindMatchHighlights(body, L"\u62a5\u544a", true);
            CheckCount(out.size(), 1u, L"hl.ocr_gap_is_one_span");
            Check(out.size() == 1u && out[0].start == 8 && out[0].length == 3,
                L"hl.ocr_gap_range_covers_separator");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.ocr_gap_is_red");
            Check(FindMatchHighlights(body, L"\u62a5\u544a").empty(),
                L"hl.ocr_gap_requires_opt_in");
            const auto lineBreak =
                FindMatchHighlights(L"\u91c7\u8d2d\n\u9a8c\u6536", L"\u91c7\u8d2d\u9a8c\u6536", true);
            Check(lineBreak.size() == 1u && lineBreak[0].start == 0 && lineBreak[0].length == 5,
                L"hl.ocr_gap_spans_a_single_line_break");
            Check(FindMatchHighlights(L"\u62a5   \u544a", L"\u62a5\u544a", true).empty(),
                L"hl.ocr_gap_is_bounded");
            const std::wstring shortTail = L"x" + std::wstring(63u, L'\u62a5');
            Check(FindMatchHighlights(shortTail, std::wstring(64u, L'\u62a5'), true).empty(),
                L"hl.ocr_gap_short_tail_is_rejected");
            Check(FindMatchHighlights(L"foo bar", L"foobar", true).empty(),
                L"hl.ocr_gap_never_bridges_ascii");
            Check(FindMatchHighlights(L"\u4e2d\u5174 report", L"\u4e2d\u5174", true).size() == 1u,
                L"hl.ocr_gap_keeps_literal_match");
            const std::wstring cropBody = L"head \u62a5 \u544a tail";
            Check(CropToFirstMatch(cropBody, L"\u62a5\u544a", true).matched,
                L"hl.ocr_gap_crop_matches");
            Check(!CropToFirstMatch(cropBody, L"\u62a5\u544a").matched,
                L"hl.ocr_gap_crop_requires_opt_in");
        }
        {
            const auto out = spans(L"AnnualReport.PDF", L"report");
            CheckCount(out.size(), 1u, L"hl.ascii_case_fold_is_one_span");
            Check(out.size() == 1u && out[0].start == 6 && out[0].length == 6,
                L"hl.ascii_case_fold_range");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.ascii_case_fold_is_red");
        }
        {
            const auto out = spans(L"reprot.txt", L"report");
            CheckCount(out.size(), 1u, L"hl.fuzzy_is_one_span");
            Check(out.size() == 1u && out[0].start == 0 && out[0].length == 6,
                L"hl.fuzzy_range");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Similar,
                L"hl.fuzzy_is_blue");
        }
        {
            const auto out = spans(L"tst.txt", L"test");
            CheckCount(out.size(), 1u, L"hl.short_token_allows_one_edit");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Similar,
                L"hl.short_token_is_blue");
        }
        {
            const auto out = spans(L"tssst.txt", L"test");
            Check(out.empty(), L"hl.short_token_rejects_two_edits");
        }
        {
            // A two-letter query word never paints blue.  One edit turns most two-letter words of
            // a path into a near-miss, so blue there would say nothing about why the row surfaced.
            const auto out = spans(L"on the road.txt", L"ok");
            Check(out.empty(), L"hl.two_letter_query_is_never_blue");
            const auto exact = spans(L"ok.txt", L"ok");
            CheckCount(exact.size(), 1u, L"hl.two_letter_query_still_red");
            Check(exact.size() == 1u && exact[0].kind == MatchHighlightKind::Exact,
                L"hl.two_letter_query_exact_kind");
        }
        {
            const auto out = spans(L"abxdef.txt", L"abcdef");
            CheckCount(out.size(), 1u, L"hl.long_token_allows_two_edits");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Similar,
                L"hl.long_token_is_blue");
        }
        {
            const auto out = spans(L"\u62a5\u544a", L"\u62a5\u9ad8");
            Check(out.empty(), L"hl.cjk_is_never_fuzzy");
        }
        {
            const auto out = spans(L"report.txt", L"report");
            CheckCount(out.size(), 1u, L"hl.exact_preempts_blue");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.exact_preempts_blue_kind");
        }
        {
            const auto out = spans(L"foo bar.txt", L"foo -bar");
            CheckCount(out.size(), 1u, L"hl.negated_term_is_not_painted");
            Check(out.size() == 1u && out[0].start == 0 && out[0].kind
                == MatchHighlightKind::Exact, L"hl.negated_term_keeps_positive_one");
        }
        {
            const auto out = spans(L"foo bar.txt", L"foo | bar");
            CheckCount(out.size(), 2u, L"hl.or_paints_both_terms");
            Check(out.size() == 2u && out[0].start == 0 && out[1].start == 4,
                L"hl.or_ranges");
            Check(BuildMatchHighlightPlan(L"foo | bar").explicitSyntax,
                L"hl.or_sets_explicit_syntax");
        }
        {
            const auto out = spans(L"reprot foo.txt", L"foo -report");
            CheckCount(out.size(), 1u, L"hl.explicit_syntax_disables_blue");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.explicit_syntax_keeps_red");
        }
        {
            const auto out = spans(L"annual report 2024.txt", L"\"annual report\"");
            CheckCount(out.size(), 1u, L"hl.quoted_phrase_is_one_span");
            Check(out.size() == 1u && out[0].start == 0 && out[0].length == 13,
                L"hl.quoted_phrase_range");
        }
        {
            const auto out = spans(L"foo.txt", L"!!foo");
            CheckCount(out.size(), 1u, L"hl.double_negation_cancels");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.double_negation_is_red");
        }
        {
            const auto out = spans(L"\u62a5.txt", L"\u62a5");
            // The floor is per script: a lone CJK code point is the engine's smallest legal
            // query, so it must paint.  Only the ASCII floor stays at two units.
            CheckCount(out.size(), 1u, L"hl.single_cjk_is_within_script_floor");
            Check(out.size() == 1u && out[0].start == 0 && out[0].length == 1
                && out[0].kind == MatchHighlightKind::Exact,
                L"hl.single_cjk_range_and_kind");
        }
        {
            const std::wstring nine =
                L"\u8fd9\u662f\u4e5d\u4e2a\u6c49\u5b57\u6d4b\u8bd5\u7528\u7684";
            // Past the engine's n-gram ceiling a CJK run has no indexed substring unit, but when
            // the row literally spells the whole term out it is still a 100% hit and must be red.
            const auto out = spans(nine, nine);
            CheckCount(out.size(), 1u, L"hl.long_cjk_literal_is_one_span");
            Check(out.size() == 1u && out[0].start == 0
                    && out[0].length == static_cast<std::int32_t>(nine.size())
                    && out[0].kind == MatchHighlightKind::Exact,
                L"hl.long_cjk_literal_is_red");
            Check(spans(L"\u53e6\u4e00\u4e2a\u6587\u4ef6.txt", nine).empty(),
                L"hl.long_cjk_literal_absent_is_empty");
        }
        {
            // A mixed CJK/ASCII term past the ceiling is not one indexed unit, but both runs still
            // appear literally in the name.  Painting neither is what made a matched row look
            // unrelated to the query.
            const auto out = spans(L"\u4e2d\u5174\u4eba\u7269\u62a5\u544a4097.txt",
                L"\u4e2d\u5174\u4eba\u7269\u62a5\u544a4097");
            // The two runs are adjacent in the name, so the red pass merges them into one span.
            CheckCount(out.size(), 1u, L"hl.mixed_long_term_paints_both_runs");
            Check(out.size() == 1u && out[0].start == 0 && out[0].length == 10
                    && out[0].kind == MatchHighlightKind::Exact,
                L"hl.mixed_long_term_runs_are_red");
        }
        {
            // The literal needle cap is inclusive and bounds the per-row scan.
            const std::wstring atCap(MaxHighlightNeedleUnits, L'\u62a5');
            const std::wstring pastCap(MaxHighlightNeedleUnits + 1, L'\u62a5');
            Check(BuildMatchHighlightPlan(atCap).exact.size() == 1u,
                L"hl.needle_cap_accepts_boundary");
            Check(BuildMatchHighlightPlan(pastCap).Empty(),
                L"hl.needle_cap_rejects_boundary_plus_one");
        }
        {
            const auto out = spans(L"IMG-2024.jpg", L"IMG-2024");
            CheckCount(out.size(), 2u, L"hl.ascii_runs_split_into_two_terms");
            Check(out.size() == 2u && out[0].start == 0 && out[0].length == 3
                && out[1].start == 4 && out[1].length == 4, L"hl.ascii_run_ranges");
        }
        {
            const auto plan = BuildMatchHighlightPlan(L"verylongword");
            CheckCount(plan.exact.size(), 1u, L"hl.long_ascii_is_one_needle");
            Check(plan.exact.size() == 1u && plan.exact[0].wholeWord,
                L"hl.long_ascii_is_whole_word");
            // Isolate the red pass: a substring must not be red.  The blue pass is a separate
            // question (the engine's fuzzy fallback is ASCII-wide) and is checked below.
            MatchHighlightPlan redOnly = plan;
            redOnly.similar.clear();
            const auto inside = FindMatchHighlights(L"averylongwordb.txt", redOnly);
            Check(inside.empty(), L"hl.whole_word_rejects_substring");
            const auto exact = FindMatchHighlights(L"verylongword.txt", plan);
            CheckCount(exact.size(), 1u, L"hl.whole_word_accepts_the_word");
        }
        {
            // The quoted phrase pre-add must not undo the whole-word demand of a single token
            // past the n-gram ceiling: the engine cannot reach "averylongwordb" from this query.
            const auto plan = BuildMatchHighlightPlan(L"\"verylongword\"");
            Check(plan.exact.size() == 1u && plan.exact[0].wholeWord,
                L"hl.quoted_long_token_is_whole_word");
            Check(spans(L"averylongwordb.txt", L"\"verylongword\"").empty(),
                L"hl.quoted_whole_word_rejects_substring");
            const auto out = spans(L"verylongword.txt", L"\"verylongword\"");
            CheckCount(out.size(), 1u, L"hl.quoted_whole_word_accepts_token");
            Check(out.size() == 1u && out[0].kind == MatchHighlightKind::Exact,
                L"hl.quoted_whole_word_is_red");
        }
        {
            MatchHighlightPlan plan;
            AddExactNeedle(plan, L"abcdefghij", false);
            AddExactNeedle(plan, L"ABCDEFGHIJ", true);
            Check(plan.exact.size() == 1u, L"hl.needle_merge_dedups_folded_spelling");
            Check(plan.exact.size() == 1u && plan.exact[0].wholeWord,
                L"hl.needle_merge_keeps_stricter_reading");
        }
        {
            // A term past the ngram ceiling has no exact substring arm, so the engine can only
            // reach this row through the ASCII fuzzy fallback: blue, never red.
            const auto out = spans(L"verylongword.txt", L"verylongwordx");
            CheckCount(out.size(), 1u, L"hl.long_query_near_miss_is_one_span");
            Check(out.size() == 1u && out[0].start == 0 && out[0].length == 12
                && out[0].kind == MatchHighlightKind::Similar,
                L"hl.long_query_near_miss_is_blue");
        }
        {
            const auto out = spans(L"report-report.txt", L"report");
            CheckCount(out.size(), 2u, L"hl.repeated_term_is_two_spans");
            Check(out.size() == 2u && out[0].start == 0 && out[1].start == 7,
                L"hl.repeated_term_ranges");
        }
        {
            std::wstring text;
            for (int index = 0; index < 100; ++index) {
                text += L"ab ";
            }
            const auto out = spans(text, L"ab");
            CheckCount(out.size(), MaxHighlightOccurrencesPerNeedle,
                L"hl.occurrence_cap_is_enforced");
        }
        {
            std::wstring query;
            for (int index = 0; index < 40; ++index) {
                query += L"q" + std::to_wstring(index) + L" ";
            }
            const auto plan = BuildMatchHighlightPlan(query);
            Check(plan.exact.size() <= MaxHighlightTerms, L"hl.term_cap_is_enforced");
        }
        {
            const std::wstring huge(9000, L'a');
            const auto out = spans(huge, L"aaaa");
            Check(out.size() <= MaxHighlightSpans, L"hl.text_cap_bounds_spans");
            bool inside = true;
            for (auto const& span : out) {
                inside = inside && span.start >= 0
                    && static_cast<std::size_t>(span.start)
                        + static_cast<std::size_t>(span.length) <= MaxHighlightTextUnits;
            }
            Check(inside, L"hl.text_cap_bounds_ranges");
        }
        {
            const std::wstring huge(5000, L'a');
            Check(BuildMatchHighlightPlan(huge).Empty(), L"hl.query_cap_builds_nothing");
        }
        {
            const std::wstring text = L"a\U0001F600b";
            std::vector<MatchHighlightSpan> out;
            AppendSpan(out, text, 1, 2, MatchHighlightKind::Exact);
            CheckCount(out.size(), 1u, L"hl.surrogate_pair_is_kept_whole");
            Check(out.size() == 1u && out[0].length == 2,
                L"hl.surrogate_pair_length");
            std::vector<MatchHighlightSpan> half;
            AppendSpan(half, text, 1, 1, MatchHighlightKind::Exact);
            Check(half.empty(), L"hl.surrogate_half_is_dropped");
            AppendSpan(out, text, text.size(), 3, MatchHighlightKind::Exact);
            CheckCount(out.size(), 1u, L"hl.out_of_range_span_is_ignored");
            AppendSpan(out, text, 0, 0, MatchHighlightKind::Exact);
            CheckCount(out.size(), 1u, L"hl.zero_length_span_is_ignored");
        }
        {
            const auto plan = BuildMatchHighlightPlan(L"report 2024");
            CheckCount(FindMatchHighlights(L"2024 report.txt", plan).size(),
                FindMatchHighlights(L"2024 report.txt", L"report 2024").size(),
                L"hl.plan_and_query_overloads_agree");
        }
        // Shared bound check for the sweep below: whatever the units, every span stays inside
        // the text and no range starts or ends between the two halves of a surrogate pair.
        const auto spansStayInsideText = [](std::wstring_view text,
                                            std::vector<MatchHighlightSpan> const& out) {
            if (out.size() > MaxHighlightSpans) {
                return false;
            }
            for (auto const& span : out) {
                if (span.start < 0 || span.length <= 0) {
                    return false;
                }
                const std::size_t start = static_cast<std::size_t>(span.start);
                const std::size_t end = start + static_cast<std::size_t>(span.length);
                if (end > text.size()) {
                    return false;
                }
                if (start > 0 && text[start] >= 0xDC00 && text[start] <= 0xDFFF
                    && text[start - 1] >= 0xD800 && text[start - 1] <= 0xDBFF) {
                    return false;
                }
                if (end > 0 && end < text.size() && text[end - 1] >= 0xD800
                    && text[end - 1] <= 0xDBFF && text[end] >= 0xDC00 && text[end] <= 0xDFFF) {
                    return false;
                }
            }
            return true;
        };

        {
            // Deterministic property sweep: whatever the units, every span stays inside the text
            // and no range starts or ends between the two halves of a surrogate pair.
            // BMP only: MSVC's wchar_t is 16 bits, so an emoji cannot be a character literal.
            // The astral boundary is covered by the explicit surrogate-pair case above.
            constexpr wchar_t alphabet[] = { L'a', L'b', L'C', L'1', L'-', L' ',
                L'\u62a5', L'\u544a', L'.', L'\u4e2d' };
            std::uint32_t state = 0x5EED1234u;
            for (int iteration = 0; iteration < 400; ++iteration) {
                std::wstring text;
                std::wstring query;
                state = state * 1664525u + 1013904223u;
                const std::size_t textLength = state % 48u;
                for (std::size_t index = 0; index < textLength; ++index) {
                    state = state * 1664525u + 1013904223u;
                    text += alphabet[state % (sizeof(alphabet) / sizeof(alphabet[0]))];
                }
                const std::size_t queryLength = 1u + (state % 12u);
                for (std::size_t index = 0; index < queryLength; ++index) {
                    state = state * 1664525u + 1013904223u;
                    query += alphabet[state % (sizeof(alphabet) / sizeof(alphabet[0]))];
                }
                const auto out = FindMatchHighlights(text, query);
                bool valid = out.size() <= MaxHighlightSpans;
                for (auto const& span : out) {
                    if (span.start < 0 || span.length <= 0) {
                        valid = false;
                        continue;
                    }
                    const std::size_t start = static_cast<std::size_t>(span.start);
                    const std::size_t end = start + static_cast<std::size_t>(span.length);
                    if (end > text.size()) {
                        valid = false;
                        continue;
                    }
                    if (start > 0 && text[start] >= 0xDC00 && text[start] <= 0xDFFF
                        && text[start - 1] >= 0xD800 && text[start - 1] <= 0xDBFF) {
                        valid = false;
                    }
                    if (end > 0 && end < text.size() && text[end - 1] >= 0xD800
                        && text[end - 1] <= 0xDBFF && text[end] >= 0xDC00
                        && text[end] <= 0xDFFF) {
                        valid = false;
                    }
                }
                Check(valid, L"hl.property_spans_stay_inside_text",
                    L"iteration=" + std::to_wstring(iteration));
                Check(spansStayInsideText(text, FindMatchHighlights(text, query, true)),
                    L"hl.property_ocr_spans_stay_inside_text",
                    L"iteration=" + std::to_wstring(iteration));
            }
        }
    }

    // KI-2026-11-14-02/03: the duplicate-group menu verbs are only safe when the plan can name
    // every physical location it claims to remove.  A search reply carries samples, not a census,
    // so the completeness proof gets the same treatment as the presentation rules above.
    void RunDuplicateFileActions()
    {
        namespace dup = omni::insights::duplicates;

        const auto location = [](wchar_t const* path)
        {
            dup::DuplicateLocation item;
            item.path = path;
            item.key = path;
            return item;
        };
        const auto group = [&](std::size_t count)
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/g/0.txt";
            input.locations.reserve(count);
            for (std::size_t index = 0; index < count; ++index) {
                const std::wstring path = L"c:/g/" + std::to_wstring(index) + L".txt";
                dup::DuplicateLocation item;
                item.path = path;
                item.key = path;
                input.locations.push_back(std::move(item));
            }
            input.declaredTotal = count;
            input.expansionComplete = true;
            return input;
        };

        // An empty group cannot name a file, and an empty Recycle call would be indistinguishable
        // from a group that silently lost its members.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed && plan.targets.empty(), L"dupactions/empty_group_is_refused");
            Check(!plan.refusal.empty()
                && plan.refusal.size() <= dup::kMaxDuplicateActionRefusalChars,
                L"dupactions/refusal_is_bounded");
            Check(plan.action == dup::DuplicateAction::DeleteCurrent,
                L"dupactions/refusal_echoes_the_action");
        }
        // A single physical file has no other copy to remove, but deleting it is well defined.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            input.locations = { location(L"c:/a.txt") };
            input.declaredTotal = 1;
            input.action = dup::DuplicateAction::DeleteOtherCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed, L"dupactions/one_location_has_no_other_copy");

            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan single = dup::PlanDuplicateAction(input);
            Check(single.allowed, L"dupactions/one_location_can_be_deleted");
            CheckCount(single.targets.size(), 1u, L"dupactions/current_only_names_one_file");
            Check(single.targets.size() == 1u && single.targets[0].path == L"c:/a.txt",
                L"dupactions/current_target_is_the_row");
        }
        // The parent row and an expanded child can describe the same physical file; key dedupe
        // keeps that from becoming two Recycle entries.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            input.locations = { location(L"c:/a.txt"), location(L"c:/a.txt"),
                location(L"d:/b.txt") };
            input.declaredTotal = 2;
            input.expansionComplete = true;
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(plan.allowed && plan.knownComplete, L"dupactions/key_dedupe_completes_the_census");
            CheckCount(plan.knownLocations, 2u, L"dupactions/duplicate_key_is_one_location");
            CheckCount(plan.targets.size(), 2u, L"dupactions/all_copies_names_each_location");
        }
        // The menu was opened on one file; a group that no longer contains it must not be deleted.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/missing.txt";
            input.locations = { location(L"c:/a.txt"), location(L"d:/b.txt") };
            input.declaredTotal = 2;
            input.expansionComplete = true;
            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed, L"dupactions/current_must_be_a_member");
        }
        {
            dup::DuplicateActionInput input;
            input.locations = { location(L"c:/a.txt") };
            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed, L"dupactions/empty_current_key_is_refused");
        }
        // A sample with no path names nothing to open or delete, but it must not cost the group.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            dup::DuplicateLocation blank;
            blank.key = L"c:/ghost.txt";
            input.locations = { location(L"c:/a.txt"), blank, location(L"d:/b.txt") };
            input.declaredTotal = 2;
            input.expansionComplete = true;
            input.action = dup::DuplicateAction::DeleteOtherCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(plan.allowed, L"dupactions/pathless_sample_is_not_a_target");
            CheckCount(plan.knownLocations, 2u, L"dupactions/pathless_sample_is_dropped");
            CheckCount(plan.targets.size(), 1u, L"dupactions/other_copies_excludes_current");
            Check(plan.targets.size() == 1u && plan.targets[0].path == L"d:/b.txt",
                L"dupactions/other_copies_names_the_other_file");
        }
        // The engine stores at most 64 members, so a saturated group is a floor.  No batch verb can
        // honestly claim to remove every location, but one physical file is still actionable.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            input.locations = { location(L"c:/a.txt"), location(L"d:/b.txt") };
            input.declaredTotal = 65;
            input.groupSaturated = true;
            input.expansionComplete = true;
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed && !plan.knownComplete, L"dupactions/saturated_group_refuses_batch");
            Check(!plan.needsCensus,
                L"dupactions/saturated_group_is_not_recoverable_by_expansion");

            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan one = dup::PlanDuplicateAction(input);
            Check(one.allowed && one.targets.size() == 1u,
                L"dupactions/saturated_group_still_allows_one_file");
        }
        // A search reply carries samples.  Without an enumeration for this token the known list is
        // shorter than the wire's own count, and "delete all" would leave copies behind.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            input.locations = { location(L"c:/a.txt"), location(L"d:/b.txt"),
                location(L"e:/c.txt"), location(L"f:/d.txt") };
            input.declaredTotal = 5;
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed && !plan.knownComplete,
                L"dupactions/sample_list_cannot_prove_a_census");
            Check(plan.needsCensus,
                L"dupactions/sample_list_asks_the_caller_for_a_census");
            CheckCount(plan.knownLocations, 4u, L"dupactions/samples_are_still_counted");

            input.expansionComplete = true;
            const dup::DuplicateActionPlan short_list = dup::PlanDuplicateAction(input);
            Check(!short_list.allowed,
                L"dupactions/enumeration_shorter_than_the_census_is_refused");
            Check(!short_list.needsCensus,
                L"dupactions/a_completed_but_short_census_is_not_retried");

            input.locations.push_back(location(L"g:/e.txt"));
            const dup::DuplicateActionPlan census = dup::PlanDuplicateAction(input);
            Check(census.allowed && census.knownComplete, L"dupactions/a_full_census_allows_batch");
            CheckCount(census.targets.size(), 5u, L"dupactions/all_copies_names_the_census");

            input.action = dup::DuplicateAction::DeleteOtherCopies;
            const dup::DuplicateActionPlan others = dup::PlanDuplicateAction(input);
            Check(others.allowed, L"dupactions/other_copies_after_a_census");
            CheckCount(others.targets.size(), 4u, L"dupactions/other_copies_names_the_census_minus_one");
            Check(others.targets.size() == 4u
                && others.targets[0].path == L"d:/b.txt",
                L"dupactions/other_copies_starts_after_the_current_file");
        }
        // A list longer than the engine census means rows from another group leaked in; deleting
        // them would be worse than refusing, so equality is required.
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/a.txt";
            input.locations = { location(L"c:/a.txt"), location(L"d:/b.txt"),
                location(L"e:/c.txt") };
            input.declaredTotal = 2;
            input.expansionComplete = true;
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed, L"dupactions/a_longer_list_than_the_census_is_refused");

            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan one = dup::PlanDuplicateAction(input);
            Check(one.allowed && one.targets.size() == 1u,
                L"dupactions/the_single_file_verb_survives_an_inconsistent_census");
        }
        // Boundaries: 63/64/65 known locations, and the declared total around the storage ceiling.
        {
            dup::DuplicateActionInput input = group(63);
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan below = dup::PlanDuplicateAction(input);
            Check(below.allowed && below.knownComplete && !below.truncated,
                L"dupactions/63_locations_is_a_complete_census");
            CheckCount(below.targets.size(), 63u, L"dupactions/63_targets");

            input = group(64);
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan ceiling = dup::PlanDuplicateAction(input);
            Check(ceiling.allowed && ceiling.knownComplete && !ceiling.truncated,
                L"dupactions/64_locations_is_still_a_complete_census");
            CheckCount(ceiling.targets.size(), 64u, L"dupactions/64_targets");

            input = group(65);
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan over = dup::PlanDuplicateAction(input);
            Check(!over.allowed && over.truncated, L"dupactions/65_locations_is_truncated");
            CheckCount(over.knownLocations, 64u, L"dupactions/truncation_keeps_the_ceiling");

            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan one = dup::PlanDuplicateAction(input);
            Check(one.allowed, L"dupactions/truncated_group_still_allows_the_current_file");

            input = group(64);
            input.declaredTotal = 65;
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan mismatch = dup::PlanDuplicateAction(input);
            Check(!mismatch.allowed && !mismatch.knownComplete,
                L"dupactions/declared_total_past_the_ceiling_is_refused");
        }
        // The caller bound: 128 rows are inspected, 129 are refused before any per-row work.
        {
            dup::DuplicateActionInput input = group(dup::kMaxDuplicateActionInputs);
            input.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan atBound = dup::PlanDuplicateAction(input);
            Check(atBound.allowed && atBound.truncated,
                L"dupactions/128_inputs_is_still_inspected");

            dup::DuplicateActionInput over = group(dup::kMaxDuplicateActionInputs + 1u);
            over.action = dup::DuplicateAction::DeleteCurrent;
            const dup::DuplicateActionPlan refused = dup::PlanDuplicateAction(over);
            Check(!refused.allowed && refused.targets.empty(),
                L"dupactions/129_inputs_is_refused");
        }
        // Property: no accepted plan names more than the ceiling, and no accepted plan repeats a
        // path; no refused plan carries targets.
        {
            std::uint32_t state = 0x1D2C3B4Au;
            for (int iteration = 0; iteration < 300; ++iteration) {
                state = state * 1664525u + 1013904223u;
                const std::size_t count = 1u + state % 70u;
                dup::DuplicateActionInput input = group(count);
                state = state * 1664525u + 1013904223u;
                input.declaredTotal = state % 3u == 0u ? count : (state % 70u);
                state = state * 1664525u + 1013904223u;
                input.groupSaturated = state % 7u == 0u;
                input.expansionComplete = state % 5u != 0u;
                state = state * 1664525u + 1013904223u;
                input.action = static_cast<dup::DuplicateAction>(state % 3u);
                const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
                if (!plan.allowed) {
                    Check(plan.targets.empty(), L"dupactions/property_refusal_has_no_targets",
                        L"iteration=" + std::to_wstring(iteration));
                    continue;
                }
                Check(plan.targets.size() <= dup::kMaxDuplicateActionLocations,
                    L"dupactions/property_targets_stay_bounded",
                    L"iteration=" + std::to_wstring(iteration));
                if (input.action != dup::DuplicateAction::DeleteCurrent) {
                    Check(plan.knownComplete, L"dupactions/property_batch_is_complete",
                        L"iteration=" + std::to_wstring(iteration));
                }
                for (std::size_t left = 0; left < plan.targets.size(); ++left) {
                    for (std::size_t right = left + 1u; right < plan.targets.size(); ++right) {
                        Check(dup::DuplicateLocationKey(plan.targets[left])
                                != dup::DuplicateLocationKey(plan.targets[right]),
                            L"dupactions/property_targets_are_distinct",
                            L"iteration=" + std::to_wstring(iteration));
                    }
                }
                if (input.action == dup::DuplicateAction::DeleteCurrent) {
                    CheckCount(plan.targets.size(), 1u, L"dupactions/property_current_is_one");
                }
                if (input.action == dup::DuplicateAction::DeleteOtherCopies) {
                    Check(plan.targets.size() + 1u == plan.knownLocations,
                        L"dupactions/property_other_copies_is_the_rest",
                        L"iteration=" + std::to_wstring(iteration));
                }
            }
        }
        // A similar group shares every safety rule with a duplicate group; only the census route
        // and the wording differ.  `similar_to` is a neighbour query with no engine token, so a
        // snapshot that is not yet complete is never "recoverable by expansion" through the
        // duplicate path: the window must finish its own enumeration before re-entering.
        {
            dup::DuplicateActionInput input = group(2);
            input.kind = dup::DuplicateGroupKind::Similar;
            input.expansionComplete = false;
            input.declaredTotal = 3;
            input.action = dup::DuplicateAction::DeleteAllCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed && !plan.needsCensus,
                L"dupactions/similar_group_is_not_retried_through_the_dup_path");
            Check(plan.kind == dup::DuplicateGroupKind::Similar,
                L"dupactions/similar_plan_echoes_the_kind");
            Check(plan.refusal.find(L"相似") != std::wstring::npos,
                L"dupactions/similar_refusal_uses_similar_wording");
        }
        {
            dup::DuplicateActionInput input = group(2);
            input.kind = dup::DuplicateGroupKind::Similar;
            input.action = dup::DuplicateAction::DeleteOtherCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(plan.allowed && plan.knownComplete, L"dupactions/similar_census_allows_batch");
            CheckCount(plan.targets.size(), 1u,
                L"dupactions/similar_other_copies_excludes_current");
        }
        // The single-file verb keeps its exact wording for a similar group, and a group with one
        // member names nothing else to remove.
        {
            dup::DuplicateActionInput input = group(1);
            input.kind = dup::DuplicateGroupKind::Similar;
            input.action = dup::DuplicateAction::DeleteOtherCopies;
            const dup::DuplicateActionPlan plan = dup::PlanDuplicateAction(input);
            Check(!plan.allowed, L"dupactions/similar_single_has_no_other_version");
            Check(plan.refusal == L"没有其他相似版本可删除",
                L"dupactions/similar_single_uses_similar_wording");
        }
    }

    // KI-2026-11-14-04: the expanded answer is cached per token and generation.  Half of the
    // requirement is the obvious hit; the other half is that a stale, missing or oversized answer
    // can never come back and describe rows the person is no longer looking at.
    void RunDuplicateExpansionCache()
    {
        namespace dup = omni::insights::duplicates;

        const auto token = [](std::uint8_t seed)
        {
            dup::GroupToken value{};
            value.front() = seed;
            value.back() = static_cast<std::uint8_t>(seed + 1u);
            return value;
        };
        const auto samples = [](std::size_t count)
        {
            std::vector<dup::CopySample> list;
            list.reserve(count);
            for (std::size_t index = 0; index < count; ++index) {
                dup::CopySample sample;
                sample.objectId = index + 1u;
                sample.path = L"c:/g/" + std::to_wstring(index) + L".txt";
                sample.key = sample.path;
                list.push_back(std::move(sample));
            }
            return list;
        };

        dup::ExpansionCache cache;
        Check(cache.Size() == 0u, L"expcache/empty_size_is_zero");
        Check(cache.Find(token(1), 7) == nullptr, L"expcache/empty_find_is_null");

        // One member is the smallest non-empty answer.
        cache.Store(token(1), 7, samples(1));
        Check(cache.Size() == 1u, L"expcache/one_group_stored");
        {
            std::vector<dup::CopySample> const* found = cache.Find(token(1), 7);
            Check(found != nullptr && found->size() == 1u, L"expcache/one_member_found");
        }
        // A different generation is a different question: the token alone is not identity.
        Check(cache.Find(token(1), 8) == nullptr, L"expcache/stale_generation_is_a_miss");
        Check(cache.Find(token(2), 7) == nullptr, L"expcache/unknown_token_is_a_miss");

        // An answer that names no copies is still a legitimate answer and must be cached, so the
        // window does not ask the same question again on every render.
        cache.Store(token(2), 7, samples(0));
        {
            std::vector<dup::CopySample> const* found = cache.Find(token(2), 7);
            Check(found != nullptr && found->empty(), L"expcache/empty_answer_is_cached");
        }

        // Re-storing one token replaces its old generation instead of accumulating generations of
        // the same group; size stays at two.
        cache.Store(token(1), 8, samples(2));
        Check(cache.Size() == 2u, L"expcache/replace_does_not_grow");
        Check(cache.Find(token(1), 7) == nullptr, L"expcache/replace_drops_old_generation");
        {
            std::vector<dup::CopySample> const* found = cache.Find(token(1), 8);
            Check(found != nullptr && found->size() == 2u, L"expcache/replace_uses_new_answer");
        }

        // Four groups fit; the fifth evicts the least recent one.
        cache.Store(token(3), 8, samples(1));
        cache.Store(token(4), 8, samples(1));
        Check(cache.Size() == dup::kMaxCachedGroups, L"expcache/four_groups_fit");
        cache.Store(token(5), 8, samples(1));
        Check(cache.Size() == dup::kMaxCachedGroups, L"expcache/five_groups_are_trimmed");
        Check(cache.Find(token(5), 8) != nullptr, L"expcache/newest_group_survives");
        Check(cache.Find(token(2), 7) == nullptr, L"expcache/oldest_group_is_evicted");

        // 63 / 64 fit exactly; 65 is cut to the engine's member ceiling rather than stored whole.
        cache.Store(token(9), 8, samples(63));
        Check(cache.Find(token(9), 8)->size() == 63u, L"expcache/below_ceiling_is_kept");
        cache.Store(token(9), 8, samples(64));
        Check(cache.Find(token(9), 8)->size() == dup::kMaxCachedGroupMembers,
            L"expcache/at_ceiling_is_kept");
        cache.Store(token(9), 8, samples(65));
        Check(cache.Find(token(9), 8)->size() == dup::kMaxCachedGroupMembers,
            L"expcache/above_ceiling_is_cut");

        // Deterministic sweep: however many answers arrive, the bounds hold and a miss is always a
        // null rather than a dangling or stale pointer.
        {
            std::uint32_t state = 0x9E3779B9u;
            for (int iteration = 0; iteration < 500; ++iteration) {
                state = state * 1664525u + 1013904223u;
                const std::uint8_t seed = static_cast<std::uint8_t>(state % 9u);
                state = state * 1664525u + 1013904223u;
                const std::size_t count = state % 71u;
                state = state * 1664525u + 1013904223u;
                const std::uint64_t generation = state % 4u;
                cache.Store(token(seed), generation, samples(count));
                Check(cache.Size() <= dup::kMaxCachedGroups,
                    L"expcache/property_groups_stay_bounded",
                    L"iteration=" + std::to_wstring(iteration));
                if (std::vector<dup::CopySample> const* found =
                        cache.Find(token(seed), generation)) {
                    Check(found->size() <= dup::kMaxCachedGroupMembers,
                        L"expcache/property_members_stay_bounded",
                        L"iteration=" + std::to_wstring(iteration));
                }
            }
        }

        cache.Clear();
        Check(cache.Size() == 0u, L"expcache/clear_empties");
        Check(cache.Find(token(9), 8) == nullptr, L"expcache/clear_drops_answers");

        // Erase is generation-exact and total: a rejection must leave the cached census intact,
        // because the caller keeps using it for the rows already on screen.
        {
            dup::ExpansionCache eraseCache;
            Check(!eraseCache.Erase(token(6), 5), L"expcache/erase_empty_is_false");

            eraseCache.Store(token(6), 5, samples(2));
            Check(eraseCache.Size() == 1u, L"expcache/erase_setup_stored");
            Check(!eraseCache.Erase(token(6), 6), L"expcache/erase_future_generation_is_false");
            Check(!eraseCache.Erase(token(6), 4), L"expcache/erase_past_generation_is_false");
            Check(!eraseCache.Erase(token(7), 5), L"expcache/erase_unknown_token_is_false");
            {
                std::vector<dup::CopySample> const* stillThere = eraseCache.Find(token(6), 5);
                Check(stillThere != nullptr && stillThere->size() == 2u,
                    L"expcache/erase_miss_keeps_the_answer");
            }
            Check(eraseCache.Size() == 1u, L"expcache/erase_miss_keeps_the_group");

            Check(eraseCache.Erase(token(6), 5), L"expcache/erase_exact_match_returns_true");
            Check(eraseCache.Size() == 0u, L"expcache/erase_drops_the_group");
            Check(eraseCache.Find(token(6), 5) == nullptr, L"expcache/erase_drops_the_answer");
            Check(!eraseCache.Erase(token(6), 5), L"expcache/erase_twice_is_false");

            // Erasing cannot widen the cache: the group bound still applies afterwards.
            for (std::uint8_t seed = 1u; seed <= 6u; ++seed) {
                eraseCache.Store(token(seed), 9, samples(1));
                Check(eraseCache.Erase(token(seed), 9), L"expcache/erase_after_store_succeeds");
                eraseCache.Store(token(seed), 9, samples(1));
            }
            Check(eraseCache.Size() == dup::kMaxCachedGroups,
                L"expcache/erase_keeps_group_bound");
        }
    }

    // A similar group is named by the object id of the row that owns it, not by a content token,
    // because `similar_to` is a neighbour query.  The policy is otherwise identical to the
    // expansion cache: bounded groups, bounded members, generation-exact identity, and an empty
    // answer is a real answer that must be cached rather than re-asked on every render pass.
    void RunSimilarGroupCache()
    {
        namespace dup = omni::insights::duplicates;

        const auto members = [](std::size_t count)
        {
            std::vector<dup::CopySample> list;
            list.reserve(count);
            for (std::size_t index = 0; index < count; ++index) {
                dup::CopySample sample;
                sample.objectId = index + 1u;
                sample.path = L"c:/s/" + std::to_wstring(index) + L".png";
                sample.key = sample.path;
                list.push_back(std::move(sample));
            }
            return list;
        };

        dup::SimilarCache cache;
        Check(cache.Size() == 0u, L"simcache/empty_size_is_zero");
        Check(cache.Find(1, 7) == nullptr, L"simcache/empty_find_is_null");

        cache.Store(1, 7, members(1));
        Check(cache.Size() == 1u, L"simcache/one_group_stored");
        {
            std::vector<dup::CopySample> const* found = cache.Find(1, 7);
            Check(found != nullptr && found->size() == 1u, L"simcache/one_member_found");
        }
        // The object id alone names the row; the generation decides whether the answer still
        // describes the rows on screen.
        Check(cache.Find(1, 8) == nullptr, L"simcache/stale_generation_is_a_miss");
        Check(cache.Find(2, 7) == nullptr, L"simcache/unknown_object_is_a_miss");

        cache.Store(2, 7, members(0));
        {
            std::vector<dup::CopySample> const* found = cache.Find(2, 7);
            Check(found != nullptr && found->empty(), L"simcache/empty_answer_is_cached");
        }

        // Re-storing one object replaces its old generation instead of accumulating generations.
        cache.Store(1, 8, members(2));
        Check(cache.Size() == 2u, L"simcache/replace_does_not_grow");
        Check(cache.Find(1, 7) == nullptr, L"simcache/replace_drops_old_generation");
        {
            std::vector<dup::CopySample> const* found = cache.Find(1, 8);
            Check(found != nullptr && found->size() == 2u, L"simcache/replace_uses_new_answer");
        }

        cache.Store(3, 8, members(1));
        cache.Store(4, 8, members(1));
        Check(cache.Size() == dup::kMaxCachedGroups, L"simcache/four_groups_fit");
        cache.Store(5, 8, members(1));
        Check(cache.Size() == dup::kMaxCachedGroups, L"simcache/five_groups_are_trimmed");
        Check(cache.Find(5, 8) != nullptr, L"simcache/newest_group_survives");
        Check(cache.Find(2, 7) == nullptr, L"simcache/oldest_group_is_evicted");

        cache.Store(9, 8, members(63));
        Check(cache.Find(9, 8)->size() == 63u, L"simcache/below_ceiling_is_kept");
        cache.Store(9, 8, members(64));
        Check(cache.Find(9, 8)->size() == dup::kMaxCachedGroupMembers,
            L"simcache/at_ceiling_is_kept");
        cache.Store(9, 8, members(65));
        Check(cache.Find(9, 8)->size() == dup::kMaxCachedGroupMembers,
            L"simcache/above_ceiling_is_cut");

        // Deterministic sweep: however many answers arrive, the bounds hold and a miss is always a
        // null rather than a dangling or stale pointer.
        {
            std::uint32_t state = 0x7F4A7C15u;
            for (int iteration = 0; iteration < 500; ++iteration) {
                state = state * 1664525u + 1013904223u;
                const std::uint64_t objectId = state % 9u;
                state = state * 1664525u + 1013904223u;
                const std::size_t count = state % 71u;
                state = state * 1664525u + 1013904223u;
                const std::uint64_t generation = state % 4u;
                cache.Store(objectId, generation, members(count));
                Check(cache.Size() <= dup::kMaxCachedGroups,
                    L"simcache/property_groups_stay_bounded",
                    L"iteration=" + std::to_wstring(iteration));
                if (std::vector<dup::CopySample> const* found = cache.Find(objectId, generation)) {
                    Check(found->size() <= dup::kMaxCachedGroupMembers,
                        L"simcache/property_members_stay_bounded",
                        L"iteration=" + std::to_wstring(iteration));
                }
            }
        }

        cache.Clear();
        Check(cache.Size() == 0u, L"simcache/clear_empties");
        Check(cache.Find(9, 8) == nullptr, L"simcache/clear_drops_answers");

        // Erase names one object id and drops the whole answer; a miss is a no-op that cannot
        // disturb another group.
        {
            dup::SimilarCache eraseCache;
            eraseCache.Store(6, 5, members(2));
            Check(eraseCache.Size() == 1u, L"simcache/erase_setup_stored");
            eraseCache.Erase(7);
            Check(eraseCache.Size() == 1u, L"simcache/erase_unknown_object_is_noop");
            {
                std::vector<dup::CopySample> const* stillThere = eraseCache.Find(6, 5);
                Check(stillThere != nullptr && stillThere->size() == 2u,
                    L"simcache/erase_miss_keeps_the_answer");
            }
            eraseCache.Erase(6);
            Check(eraseCache.Size() == 0u, L"simcache/erase_drops_the_group");
            Check(eraseCache.Find(6, 5) == nullptr, L"simcache/erase_drops_the_answer");
            eraseCache.Erase(6);
            Check(eraseCache.Size() == 0u, L"simcache/erase_twice_is_noop");
        }
    }

    // KI-2026-11-17-01: a batch verb may only run on a census.  The window merges the engine's
    // answer into the snapshot the menu captured, and the merge is the last place that decides
    // whether "delete all copies" names every physical file or refuses.  These checks pin the
    // equality rule, the identity rule and the untouched-on-failure promise.
    void RunDuplicateCensus()
    {
        namespace dup = omni::insights::duplicates;

        const auto sample = [](std::wstring path, std::wstring key = std::wstring{})
        {
            dup::CopySample item;
            item.objectId = 1;
            item.path = std::move(path);
            item.key = std::move(key);
            return item;
        };
        const auto baseGroup = [](std::size_t count)
        {
            dup::DuplicateActionInput input;
            input.currentKey = L"c:/g/0.txt";
            input.locations.reserve(count);
            for (std::size_t index = 0; index < count; ++index) {
                const std::wstring path = L"c:/g/" + std::to_wstring(index) + L".txt";
                dup::DuplicateLocation item;
                item.path = path;
                item.key = path;
                input.locations.push_back(std::move(item));
            }
            input.declaredTotal = count;
            return input;
        };
        const auto members = [&](std::size_t count)
        {
            std::vector<dup::CopySample> list;
            list.reserve(count);
            for (std::size_t index = 0; index < count; ++index) {
                const std::wstring path = L"c:/g/" + std::to_wstring(index) + L".txt";
                list.push_back(sample(path, path));
            }
            return list;
        };

        // No answer is not a census, and neither is a group the engine stopped counting.
        {
            dup::DuplicateActionInput base = baseGroup(2);
            dup::DuplicateActionInput merged;
            merged.declaredTotal = 777;
            Check(!dup::MergeCachedCensus(base, {}, merged),
                L"dupcensus/empty_answer_is_not_a_census");
            CheckCount(merged.declaredTotal, 777u, L"dupcensus/failure_leaves_merged_untouched");
            Check(merged.locations.empty(), L"dupcensus/failure_leaves_locations_untouched");
            CheckCount(base.locations.size(), 2u, L"dupcensus/failure_leaves_base_untouched");

            base.currentKey.clear();
            Check(!dup::MergeCachedCensus(base, members(2), merged),
                L"dupcensus/no_current_key_is_refused");

            base = baseGroup(2);
            base.groupSaturated = true;
            Check(!dup::MergeCachedCensus(base, members(2), merged),
                L"dupcensus/saturated_group_is_refused");
        }
        // A declared total outside the engine's member ceiling cannot be completed by any answer.
        {
            dup::DuplicateActionInput merged;
            dup::DuplicateActionInput base = baseGroup(2);
            base.declaredTotal = 1;
            Check(!dup::MergeCachedCensus(base, members(2), merged),
                L"dupcensus/declared_one_is_refused");
            base.declaredTotal = 65;
            Check(!dup::MergeCachedCensus(base, members(65), merged),
                L"dupcensus/declared_past_the_ceiling_is_refused");
        }
        // Equality, both directions: a short answer is partial and a long one leaked rows from
        // another group, so neither may complete a batch verb.
        {
            // The snapshot starts with only the file the menu was opened on; the census has to
            // supply the rest.
            dup::DuplicateActionInput base = baseGroup(1);
            base.declaredTotal = 3;
            dup::DuplicateActionInput merged;
            Check(!dup::MergeCachedCensus(base, members(2), merged),
                L"dupcensus/short_answer_is_refused");
            Check(!dup::MergeCachedCensus(base, members(4), merged),
                L"dupcensus/long_answer_is_refused");

            // Three known locations, none of them the current file: the count matches, but a batch
            // verb would still act on a group the menu never pointed at.
            dup::DuplicateActionInput noCurrent = baseGroup(1);
            noCurrent.locations.clear();
            for (std::size_t index = 1; index < 4; ++index) {
                const std::wstring path = L"c:/g/" + std::to_wstring(index) + L".txt";
                dup::DuplicateLocation item;
                item.path = path;
                item.key = path;
                noCurrent.locations.push_back(std::move(item));
            }
            noCurrent.declaredTotal = 3;
            std::vector<dup::CopySample> withoutCurrent = members(3);
            withoutCurrent.erase(withoutCurrent.begin());
            Check(!dup::MergeCachedCensus(noCurrent, withoutCurrent, merged),
                L"dupcensus/current_file_must_be_present");
        }
        // A duplicate key inside the cached answer is one physical file, not two.
        {
            dup::DuplicateActionInput base = baseGroup(2);
            std::vector<dup::CopySample> cached = members(2);
            cached.push_back(sample(L"c:/g/0.txt", L"c:/g/0.txt"));
            dup::DuplicateActionInput merged;
            Check(dup::MergeCachedCensus(base, cached, merged),
                L"dupcensus/duplicate_key_collapses");
            CheckCount(merged.locations.size(), 2u, L"dupcensus/duplicate_key_is_one_location");
            Check(merged.expansionComplete, L"dupcensus/success_marks_expansion_complete");

            // The base may already carry the parent row; merging the same row again changes
            // nothing and still succeeds.
            dup::DuplicateActionInput again;
            Check(dup::MergeCachedCensus(merged, cached, again),
                L"dupcensus/second_merge_is_idempotent");
            CheckCount(again.locations.size(), 2u, L"dupcensus/second_merge_keeps_the_census");
        }
        // A sample with no path names nothing and is skipped; a sample with no key still has the
        // path as its identity.
        {
            dup::DuplicateActionInput base = baseGroup(2);
            std::vector<dup::CopySample> cached = members(2);
            cached.push_back(sample(L"", L"c:/ghost.txt"));
            cached.push_back(sample(L"c:/g/0.txt", L""));
            dup::DuplicateActionInput merged;
            Check(dup::MergeCachedCensus(base, cached, merged),
                L"dupcensus/pathless_sample_is_skipped");
            CheckCount(merged.locations.size(), 2u, L"dupcensus/pathless_sample_is_not_a_location");
            Check(merged.locations[0].key == L"c:/g/0.txt",
                L"dupcensus/empty_key_falls_back_to_path");
        }
        // 2 / 63 / 64 are complete groups; 65 locations can never be one under the engine ceiling.
        {
            const std::size_t sizes[] = { 2u, 63u, 64u };
            for (std::size_t size : sizes) {
                dup::DuplicateActionInput merged;
                Check(dup::MergeCachedCensus(baseGroup(size), members(size), merged),
                    L"dupcensus/complete_group_is_accepted",
                    L"size=" + std::to_wstring(size));
                CheckCount(merged.locations.size(), size, L"dupcensus/complete_group_keeps_size");
                Check(merged.expansionComplete, L"dupcensus/complete_group_is_marked_complete");
            }
            dup::DuplicateActionInput merged;
            dup::DuplicateActionInput base = baseGroup(64);
            base.declaredTotal = 64;
            Check(!dup::MergeCachedCensus(base, members(65), merged),
                L"dupcensus/long_answer_past_the_ceiling_is_refused");
        }
        // The action-input bound is checked before the append loop grows past it.
        {
            dup::DuplicateActionInput base = baseGroup(1);
            base.locations.resize(dup::kMaxDuplicateActionInputs + 1u);
            dup::DuplicateActionInput merged;
            Check(!dup::MergeCachedCensus(base, members(2), merged),
                L"dupcensus/base_past_the_input_bound_is_refused");

            base = baseGroup(1);
            std::vector<dup::CopySample> huge = members(dup::kMaxDuplicateActionInputs + 1u);
            Check(!dup::MergeCachedCensus(base, huge, merged),
                L"dupcensus/cached_past_the_input_bound_is_refused");
        }
        // Deterministic sweep: whenever the merge succeeds, the result is exactly the declared
        // group and names the current file; a failure never changes the base snapshot.
        {
            std::uint32_t state = 0xC0FFEE11u;
            for (int iteration = 0; iteration < 400; ++iteration) {
                state = state * 1664525u + 1013904223u;
                const std::size_t declared = state % 70u;
                state = state * 1664525u + 1013904223u;
                const std::size_t supplied = state % 70u;
                dup::DuplicateActionInput base = baseGroup(declared == 0 ? 0u : declared);
                base.declaredTotal = declared;
                dup::DuplicateActionInput merged;
                const std::size_t baseBefore = base.locations.size();
                if (dup::MergeCachedCensus(base, members(supplied), merged)) {
                    CheckCount(merged.locations.size(), declared,
                        L"dupcensus/property_success_is_a_census");
                    Check(merged.expansionComplete, L"dupcensus/property_success_is_complete");
                }
                CheckCount(base.locations.size(), baseBefore,
                    L"dupcensus/property_base_never_mutates");
            }
        }
    }
    // KI-2026-11-14-02 pending edge: the wait for a duplicate-group census has a wall-clock bound
    // and expiry deletes nothing.  These checks pin the clamped interval, the inclusive expiry
    // boundary, the never-zero re-arm interval and the pin-ownership predicate.
    void RunPendingBatchPolicy()
    {
        namespace dup = omni::insights::duplicates;
        using std::chrono::milliseconds;
        using std::chrono::steady_clock;

        Check(dup::ClampPendingBatchTimeout(-1) == milliseconds{ 0 },
            L"batchpending/clamp_negative_is_zero");
        Check(dup::ClampPendingBatchTimeout(0) == milliseconds{ 0 },
            L"batchpending/clamp_zero_is_zero");
        Check(dup::ClampPendingBatchTimeout(1) == milliseconds{ 1 },
            L"batchpending/clamp_one_is_one");
        Check(dup::ClampPendingBatchTimeout(dup::kPendingBatchExpansionTimeoutMs - 1)
                == milliseconds{ dup::kPendingBatchExpansionTimeoutMs - 1 },
            L"batchpending/clamp_timeout_minus_one");
        Check(dup::ClampPendingBatchTimeout(dup::kPendingBatchExpansionTimeoutMs)
                == milliseconds{ dup::kPendingBatchExpansionTimeoutMs },
            L"batchpending/clamp_timeout_exact");
        Check(dup::ClampPendingBatchTimeout(dup::kPendingBatchExpansionTimeoutMs + 1)
                == milliseconds{ dup::kPendingBatchExpansionTimeoutMs + 1 },
            L"batchpending/clamp_timeout_plus_one");
        Check(dup::ClampPendingBatchTimeout(dup::kPendingBatchExpansionTimeoutMaxMs)
                == milliseconds{ dup::kPendingBatchExpansionTimeoutMaxMs },
            L"batchpending/clamp_max_exact");
        Check(dup::ClampPendingBatchTimeout(dup::kPendingBatchExpansionTimeoutMaxMs + 1)
                == milliseconds{ dup::kPendingBatchExpansionTimeoutMaxMs },
            L"batchpending/clamp_above_max");
        Check(dup::ClampPendingBatchTimeout(std::numeric_limits<int>::max())
                == milliseconds{ dup::kPendingBatchExpansionTimeoutMaxMs },
            L"batchpending/clamp_int_max");
        Check(dup::ClampPendingBatchTimeout(std::numeric_limits<int>::min())
                == milliseconds{ 0 },
            L"batchpending/clamp_int_min");

        const steady_clock::time_point issued{};
        const dup::PendingBatchDeadline deadline = dup::ArmPendingBatchDeadline(issued);
        Check(deadline.timeout == milliseconds{ dup::kPendingBatchExpansionTimeoutMs },
            L"batchpending/default_arm_uses_default_timeout");
        const steady_clock::time_point expiry = dup::PendingBatchExpiry(deadline);
        Check(!dup::PendingBatchExpired(expiry - milliseconds{ 1 }, deadline),
            L"batchpending/before_deadline_waits");
        Check(dup::PendingBatchExpired(expiry, deadline),
            L"batchpending/at_deadline_expires");
        Check(dup::PendingBatchExpired(expiry + milliseconds{ 1 }, deadline),
            L"batchpending/after_deadline_expires");

        // A zero duration is legal and means "already expired"; it must not be treated as unset.
        const dup::PendingBatchDeadline immediate =
            dup::ArmPendingBatchDeadline(issued, 0);
        Check(dup::PendingBatchExpired(issued, immediate),
            L"batchpending/zero_timeout_expires_immediately");
        Check(dup::PendingBatchRemaining(issued, immediate) == milliseconds{ 1 },
            L"batchpending/expired_remaining_is_one_ms");
        Check(dup::PendingBatchRemaining(issued, deadline) == milliseconds{
                dup::kPendingBatchExpansionTimeoutMs + 1 },
            L"batchpending/fresh_remaining_rounds_up");
        Check(dup::PendingBatchRemaining(expiry - milliseconds{ 2 }, deadline)
                == milliseconds{ 3 },
            L"batchpending/early_fire_rearms_for_remainder");

        Check(!dup::ShouldRollbackPendingPin(false, 5, 5),
            L"batchpending/manual_pin_is_not_rolled_back");
        Check(dup::ShouldRollbackPendingPin(true, 5, 5),
            L"batchpending/own_pin_is_rolled_back");
        Check(!dup::ShouldRollbackPendingPin(true, 5, 9),
            L"batchpending/superseded_pin_is_kept");
        Check(!dup::ShouldRollbackPendingPin(true, 0, 0),
            L"batchpending/zero_object_id_never_rolls_back");

        // Deterministic sweep over issued instants and requested intervals: the expiry boundary is
        // exact at every scale, and a re-arm interval is never zero.
        std::uint32_t state = 0x51ED270Bu;
        for (int iteration = 0; iteration < 500; ++iteration) {
            state = state * 1664525u + 1013904223u;
            const int requested = static_cast<int>(state % 70001u) - 100;
            state = state * 1664525u + 1013904223u;
            const auto base = milliseconds{ static_cast<std::int64_t>(state % 1000000u) };
            const steady_clock::time_point at = issued + base;
            const dup::PendingBatchDeadline armed =
                dup::ArmPendingBatchDeadline(at, requested);
            const steady_clock::time_point when = dup::PendingBatchExpiry(armed);
            const int clamp = requested <= 0 ? 0
                : (requested >= dup::kPendingBatchExpansionTimeoutMaxMs
                        ? dup::kPendingBatchExpansionTimeoutMaxMs
                        : requested);
            Check(armed.timeout == milliseconds{ clamp },
                L"batchpending/property_timeout_is_clamped",
                L"iteration=" + std::to_wstring(iteration));
            Check(dup::PendingBatchExpired(when, armed),
                L"batchpending/property_expiry_is_inclusive",
                L"iteration=" + std::to_wstring(iteration));
            if (clamp > 0) {
                Check(!dup::PendingBatchExpired(when - milliseconds{ 1 }, armed),
                    L"batchpending/property_before_expiry_waits",
                    L"iteration=" + std::to_wstring(iteration));
            }
            Check(dup::PendingBatchRemaining(when, armed) >= milliseconds{ 1 },
                L"batchpending/property_rearm_is_never_zero",
                L"iteration=" + std::to_wstring(iteration));
        }

        // KI-2026-11-17-02: focus loss hides only when nothing holds the window.  Each gate alone
        // must keep it, the canonical happy case must hide it, and the exhaustive sweep proves the
        // predicate is exactly the conjunction -- no gate silently dropped, none inverted.
        Check(dup::ShouldHideLauncherOnFocusLoss(true, false, true, false, false, false, false),
            L"batchpending/focus_loss_hides_when_unheld");
        Check(!dup::ShouldHideLauncherOnFocusLoss(false, false, true, false, false, false, false),
            L"batchpending/focus_loss_respects_opt_out");
        Check(!dup::ShouldHideLauncherOnFocusLoss(true, true, true, false, false, false, false),
            L"batchpending/focus_loss_keeps_expanded_browse");
        Check(!dup::ShouldHideLauncherOnFocusLoss(true, false, false, false, false, false, false),
            L"batchpending/focus_loss_ignores_hidden_window");
        Check(!dup::ShouldHideLauncherOnFocusLoss(true, false, true, true, false, false, false),
            L"batchpending/focus_loss_keeps_own_menu");
        Check(!dup::ShouldHideLauncherOnFocusLoss(true, false, true, false, true, false, false),
            L"batchpending/focus_loss_keeps_shell_menu");
        Check(!dup::ShouldHideLauncherOnFocusLoss(true, false, true, false, false, true, false),
            L"batchpending/focus_loss_keeps_pending_batch");
        Check(!dup::ShouldHideLauncherOnFocusLoss(true, false, true, false, false, false, true),
            L"batchpending/focus_loss_keeps_confirmation");
        for (unsigned combo = 0; combo < 128u; ++combo) {
            const bool hideEnabled = (combo & 1u) != 0u;
            const bool expandedBrowse = (combo & 2u) != 0u;
            const bool windowVisible = (combo & 4u) != 0u;
            const bool ownMenu = (combo & 8u) != 0u;
            const bool shellMenu = (combo & 16u) != 0u;
            const bool pending = (combo & 32u) != 0u;
            const bool confirm = (combo & 64u) != 0u;
            const bool expected = hideEnabled && !expandedBrowse && windowVisible && !ownMenu
                && !shellMenu && !pending && !confirm;
            Check(dup::ShouldHideLauncherOnFocusLoss(hideEnabled, expandedBrowse, windowVisible,
                    ownMenu, shellMenu, pending, confirm) == expected,
                L"batchpending/focus_loss_is_exact_conjunction",
                L"combo=" + std::to_wstring(combo));
        }
    }

    // Settings > Model download plane.  Everything here is header-only arithmetic and
    // text, so the probe pins the catalog mirror (same ids, same order, same sizes as
    // ps-model/src/catalog.rs), the mirror-template grammar the daemon also enforces,
    // the wire-state mapping, and the progress arithmetic at its overflow boundary.
    void RunModelDownload()
    {
        namespace md = insights;

        wchar_t const* const expectedIds[] = {
            L"bge_model", L"bge_tokenizer", L"ocr_det", L"ocr_rec", L"ocr_cls",
            L"ocr_dict", L"picodet", L"clip_vision", L"clip_tokenizer", L"clip_text",
            L"clip_text_dense", L"vlm_q4", L"vlm_mmproj", L"silero",
            L"dolphin_model", L"dolphin_tokens",
        };
        CheckCount(sizeof(expectedIds) / sizeof(expectedIds[0]), md::ModelDownloadArtifactCount,
            L"modeldownload.catalog_count");
        std::set<std::wstring> distinctIds;
        for (std::size_t index = 0; index < md::ModelDownloadArtifactCount; ++index) {
            const auto& artifact = md::ModelDownloadArtifacts[index];
            Check(std::wstring{ artifact.id } == expectedIds[index],
                L"modeldownload.catalog_order", L"index=" + std::to_wstring(index));
            distinctIds.insert(artifact.id);
            Check(md::FindDownloadArtifact(artifact.id) == &artifact,
                L"modeldownload.catalog_find_is_unique", L"index=" + std::to_wstring(index));
            Check(artifact.display != nullptr && artifact.lane != nullptr
                    && artifact.display[0] != L'\0' && artifact.lane[0] != L'\0',
                L"modeldownload.catalog_text_present", L"index=" + std::to_wstring(index));
            Check(artifact.id[0] != L'\0' && md::DownloadArtifactName(artifact.id)
                    == std::wstring{ artifact.display },
                L"modeldownload.catalog_name_is_display", L"index=" + std::to_wstring(index));
        }
        CheckCount(distinctIds.size(), md::ModelDownloadArtifactCount,
            L"modeldownload.catalog_ids_distinct");
        Check(md::FindDownloadArtifact(L"llama_cpp") == nullptr,
            L"modeldownload.catalog_excludes_bundled_runtime");
        Check(md::FindDownloadArtifact(L"") == nullptr, L"modeldownload.find_empty_id_missing");
        Check(md::FindDownloadArtifact(L"BGE_MODEL") == nullptr,
            L"modeldownload.find_is_case_sensitive");
        // Sizes mirror catalog.rs exactly; a drift here would show a wrong total before
        // the first status frame arrives.
        Check(md::ModelDownloadArtifacts[0].expectedBytes == 118308185ULL,
            L"modeldownload.size_bge_model");
        Check(md::ModelDownloadArtifacts[9].expectedBytes == 135336307ULL,
            L"modeldownload.size_clip_text");
        Check(md::ModelDownloadArtifacts[11].expectedBytes == 532517120ULL,
            L"modeldownload.size_vlm_q4");
        Check(md::ModelDownloadArtifacts[14].expectedBytes == 103729802ULL,
            L"modeldownload.size_dolphin_model");

        // Source keys are what the panel persists and what the daemon accepts.
        Check(md::DownloadSourceFromKey(L"modelscope").value_or(md::DownloadSource::HuggingFace)
                == md::DownloadSource::ModelScope,
            L"modeldownload.source_modelscope_key");
        Check(md::DownloadSourceFromKey(L"huggingface").value_or(md::DownloadSource::ModelScope)
                == md::DownloadSource::HuggingFace,
            L"modeldownload.source_huggingface_key");
        Check(md::DownloadSourceFromKey(L"hf").value_or(md::DownloadSource::ModelScope)
                == md::DownloadSource::HuggingFace,
            L"modeldownload.source_hf_alias");
        Check(!md::DownloadSourceFromKey(L"").has_value(),
            L"modeldownload.source_empty_rejected");
        Check(!md::DownloadSourceFromKey(L"ModelScope").has_value(),
            L"modeldownload.source_key_case_sensitive");
        Check(!md::DownloadSourceFromKey(L" huggingface").has_value(),
            L"modeldownload.source_untrimmed_rejected");
        CheckCount(md::DownloadSourceCount, 2u, L"modeldownload.source_count");
        Check(md::DownloadSourceIndex(md::DownloadSource::ModelScope) == 0
                && md::DownloadSourceIndex(md::DownloadSource::HuggingFace) == 1,
            L"modeldownload.source_index");
        Check(md::DownloadSourceFromIndex(0).value_or(md::DownloadSource::HuggingFace)
                == md::DownloadSource::ModelScope,
            L"modeldownload.source_from_index_zero");
        Check(md::DownloadSourceFromIndex(1).value_or(md::DownloadSource::ModelScope)
                == md::DownloadSource::HuggingFace,
            L"modeldownload.source_from_index_one");
        Check(!md::DownloadSourceFromIndex(-1).has_value(),
            L"modeldownload.source_from_index_negative");
        Check(!md::DownloadSourceFromIndex(2).has_value(),
            L"modeldownload.source_from_index_above");
        Check(std::wstring{ md::DownloadSourceKey(md::DownloadSource::ModelScope) } == L"modelscope"
                && std::wstring{ md::DownloadSourceKey(md::DownloadSource::HuggingFace) }
                    == L"huggingface",
            L"modeldownload.source_key_roundtrip");
        Check(std::wstring{ md::DownloadSourceLabel(md::DownloadSource::ModelScope) }.size() != 0
                && std::wstring{ md::DownloadSourceLabel(md::DownloadSource::HuggingFace) }.size()
                    != 0,
            L"modeldownload.source_labels_present");

        // ASCII-space trim only: the template grammar is ASCII, so a Unicode space is
        // part of the template and must survive to the daemon.
        CheckEq(md::TrimAsciiSpace(L"  \t\r\nhttps://x  "), L"https://x",
            L"modeldownload.trim_ascii_edges");
        CheckEq(md::TrimAsciiSpace(L" \t\r\n"), L"", L"modeldownload.trim_all_space");
        CheckEq(md::TrimAsciiSpace(L"a b"), L"a b", L"modeldownload.trim_keeps_inner");
        CheckEq(md::TrimAsciiSpace(L"\u3000x"), L"\u3000x",
            L"modeldownload.trim_keeps_unicode_space");

        // validate_template compares UTF-8 bytes; a wide-string size would disagree for
        // any non-ASCII template and let the panel accept text the daemon rejects.
        CheckCount(md::Utf8ByteLength(L""), 0u, L"modeldownload.utf8_empty");
        CheckCount(md::Utf8ByteLength(L"a"), 1u, L"modeldownload.utf8_ascii");
        CheckCount(md::Utf8ByteLength(L"\u00e9"), 2u, L"modeldownload.utf8_two_byte");
        CheckCount(md::Utf8ByteLength(L"\u4e2d"), 3u, L"modeldownload.utf8_three_byte");
        CheckCount(md::Utf8ByteLength(L"\U0001F600"), 4u, L"modeldownload.utf8_surrogate_pair");
        CheckCount(md::Utf8ByteLength(L"a\u4e2d\u00e9"), 6u, L"modeldownload.utf8_mixed");
        CheckCount(md::Utf8ByteLength(L"\xD800"), 3u, L"modeldownload.utf8_lone_surrogate");
        CheckCount(md::Utf8ByteLength(L"\xD800" L"a"), 4u,
            L"modeldownload.utf8_lone_surrogate_then_ascii");

        using md::MirrorTemplateVerdict;
        Check(md::ValidateMirrorTemplate(md::DefaultHfMirrorTemplate) == MirrorTemplateVerdict::Ok,
            L"modeldownload.template_default_ok");
        Check(md::ValidateMirrorTemplate(md::ModelScopeTemplate) == MirrorTemplateVerdict::Ok,
            L"modeldownload.template_modelscope_ok");
        Check(md::ValidateMirrorTemplate(L"") == MirrorTemplateVerdict::NotHttp,
            L"modeldownload.template_empty_not_http");
        Check(md::ValidateMirrorTemplate(L"ftp://x/{repo}/{revision}/{path}")
                == MirrorTemplateVerdict::NotHttp,
            L"modeldownload.template_ftp_rejected");
        Check(md::ValidateMirrorTemplate(L"Https://x/{repo}/{revision}/{path}")
                == MirrorTemplateVerdict::NotHttp,
            L"modeldownload.template_scheme_case_sensitive");
        Check(md::ValidateMirrorTemplate(L"https://x/{repo}/{revision}")
                == MirrorTemplateVerdict::MissingPlaceholder,
            L"modeldownload.template_missing_path");
        Check(md::ValidateMirrorTemplate(L"https://x/{repo}/{revision}/{path}/{path}")
                == MirrorTemplateVerdict::DuplicatePlaceholder,
            L"modeldownload.template_duplicate_path");
        Check(md::ValidateMirrorTemplate(L"https://x/{repo}/{revision}/{path}/{oops")
                == MirrorTemplateVerdict::UnclosedPlaceholder,
            L"modeldownload.template_unclosed");
        Check(md::ValidateMirrorTemplate(L"https://x/{repo}/{revision}/{path}/{other}")
                == MirrorTemplateVerdict::UnknownPlaceholder,
            L"modeldownload.template_unknown");
        Check(md::ValidateMirrorTemplate(L"https://x/{repo}/{revision}/{path}/{}")
                == MirrorTemplateVerdict::UnknownPlaceholder,
            L"modeldownload.template_empty_name_unknown");
        // Extra closing braces are ignored by both sides; they never open a placeholder.
        Check(md::ValidateMirrorTemplate(L"https://x/{repo}/{revision}/{path}}")
                == MirrorTemplateVerdict::Ok,
            L"modeldownload.template_stray_close_ignored");

        std::wstring const templateBase = L"https://x/{repo}/{revision}/{path}";
        CheckCount(md::Utf8ByteLength(templateBase), 34u, L"modeldownload.template_base_bytes");
        std::wstring atLimit = templateBase;
        atLimit.append(md::MaxMirrorTemplateChars - templateBase.size(), L'a');
        CheckCount(atLimit.size(), md::MaxMirrorTemplateChars,
            L"modeldownload.template_at_limit_size");
        Check(md::ValidateMirrorTemplate(atLimit) == MirrorTemplateVerdict::Ok,
            L"modeldownload.template_at_limit_ok");
        atLimit.append(1, L'a');
        Check(md::ValidateMirrorTemplate(atLimit) == MirrorTemplateVerdict::TooLong,
            L"modeldownload.template_above_limit_rejected");
        std::wstring multibyte = templateBase;
        multibyte.append(159, L'\u4e2d');
        CheckCount(md::Utf8ByteLength(multibyte), 511u,
            L"modeldownload.template_multibyte_bytes_below_limit");
        Check(md::ValidateMirrorTemplate(multibyte) == MirrorTemplateVerdict::Ok,
            L"modeldownload.template_multibyte_ok");
        multibyte.append(1, L'\u4e2d');
        CheckCount(md::Utf8ByteLength(multibyte), 514u,
            L"modeldownload.template_multibyte_bytes_above_limit");
        Check(md::ValidateMirrorTemplate(multibyte) == MirrorTemplateVerdict::TooLong,
            L"modeldownload.template_multibyte_rejected_by_bytes");

        CheckEq(std::wstring{ md::MirrorTemplateMessage(MirrorTemplateVerdict::Ok) }, L"",
            L"modeldownload.message_ok_is_empty");
        Check(md::MirrorTemplateMessage(MirrorTemplateVerdict::TooLong)[0] != L'\0'
                && md::MirrorTemplateMessage(MirrorTemplateVerdict::NotHttp)[0] != L'\0'
                && md::MirrorTemplateMessage(MirrorTemplateVerdict::MissingPlaceholder)[0] != L'\0'
                && md::MirrorTemplateMessage(MirrorTemplateVerdict::DuplicatePlaceholder)[0] != L'\0'
                && md::MirrorTemplateMessage(MirrorTemplateVerdict::UnclosedPlaceholder)[0] != L'\0'
                && md::MirrorTemplateMessage(MirrorTemplateVerdict::UnknownPlaceholder)[0] != L'\0',
            L"modeldownload.message_every_verdict_present");

        // Wire ordinals are postcard order in ps-engine::model_download.
        using md::DownloadState;
        Check(md::DownloadStateFromOrdinal(0).value_or(DownloadState::Failed) == DownloadState::Queued,
            L"modeldownload.state_ordinal_queued");
        Check(md::DownloadStateFromOrdinal(1).value_or(DownloadState::Failed)
                == DownloadState::Downloading,
            L"modeldownload.state_ordinal_downloading");
        Check(md::DownloadStateFromOrdinal(2).value_or(DownloadState::Failed)
                == DownloadState::Verifying,
            L"modeldownload.state_ordinal_verifying");
        Check(md::DownloadStateFromOrdinal(3).value_or(DownloadState::Failed) == DownloadState::Done,
            L"modeldownload.state_ordinal_done");
        Check(md::DownloadStateFromOrdinal(4).value_or(DownloadState::Done) == DownloadState::Failed,
            L"modeldownload.state_ordinal_failed");
        Check(md::DownloadStateFromOrdinal(5).value_or(DownloadState::Failed)
                == DownloadState::Cancelled,
            L"modeldownload.state_ordinal_cancelled");
        Check(md::DownloadStateFromOrdinal(6).value_or(DownloadState::Failed)
                == DownloadState::Missing,
            L"modeldownload.state_ordinal_missing");
        Check(!md::DownloadStateFromOrdinal(7).has_value(),
            L"modeldownload.state_ordinal_seven_unknown");
        Check(!md::DownloadStateFromOrdinal(255).has_value(),
            L"modeldownload.state_ordinal_max_unknown");
        Check(md::IsDownloadActive(DownloadState::Queued)
                && md::IsDownloadActive(DownloadState::Downloading)
                && md::IsDownloadActive(DownloadState::Verifying),
            L"modeldownload.active_states");
        Check(!md::IsDownloadActive(DownloadState::Done)
                && !md::IsDownloadActive(DownloadState::Failed)
                && !md::IsDownloadActive(DownloadState::Cancelled)
                && !md::IsDownloadActive(DownloadState::Missing),
            L"modeldownload.inactive_states");
        std::set<std::wstring> stateTexts;
        for (std::uint8_t ordinal = 0; ordinal <= 6; ++ordinal) {
            const DownloadState state = *md::DownloadStateFromOrdinal(ordinal);
            const std::wstring text{ md::DownloadStateText(state) };
            Check(!text.empty(), L"modeldownload.state_text_present",
                L"ordinal=" + std::to_wstring(ordinal));
            stateTexts.insert(text);
        }
        CheckCount(stateTexts.size(), 7u, L"modeldownload.state_texts_distinct");

        using md::ProgressPermille;
        CheckCount(ProgressPermille(0, 0), 0u, L"modeldownload.permille_zero_total");
        CheckCount(ProgressPermille(0, 1000), 0u, L"modeldownload.permille_zero_done");
        CheckCount(ProgressPermille(1, 3), 333u, L"modeldownload.permille_one_third");
        CheckCount(ProgressPermille(2, 3), 666u, L"modeldownload.permille_two_thirds");
        CheckCount(ProgressPermille(999, 1000), 999u, L"modeldownload.permille_below_done");
        CheckCount(ProgressPermille(1000, 1000), 1000u, L"modeldownload.permille_at_done");
        CheckCount(ProgressPermille(1001, 1000), 1000u, L"modeldownload.permille_above_done");
        CheckCount(ProgressPermille(500, 1000), 500u, L"modeldownload.permille_half");
        // The product (done % total) * 1000 fits only up to u64::MAX / 1000; both sides
        // of that boundary must stay inside [0, 1000] instead of wrapping.
        const std::uint64_t safeTotal = (std::numeric_limits<std::uint64_t>::max)() / 1000u;
        CheckCount(ProgressPermille(safeTotal - 1, safeTotal), 999u,
            L"modeldownload.permille_at_safe_total_boundary");
        CheckCount(ProgressPermille(safeTotal, safeTotal * 2), 500u,
            L"modeldownload.permille_guard_branch_half");
        CheckCount(ProgressPermille(0, (std::numeric_limits<std::uint64_t>::max)()), 0u,
            L"modeldownload.permille_extreme_zero");
        CheckCount(ProgressPermille((std::numeric_limits<std::uint64_t>::max)(),
                (std::numeric_limits<std::uint64_t>::max)()), 1000u,
            L"modeldownload.permille_extreme_equal");
        CheckCount(ProgressPermille((std::numeric_limits<std::uint64_t>::max)() - 1,
                (std::numeric_limits<std::uint64_t>::max)()), 1000u,
            L"modeldownload.permille_extreme_near_equal");
        std::uint32_t previous = 0;
        bool monotonic = true;
        for (std::uint64_t done = 0; done <= 100; ++done) {
            const std::uint32_t current = ProgressPermille(done, 100);
            if (current < previous || current > 1000u) {
                monotonic = false;
            }
            previous = current;
        }
        Check(monotonic && previous == 1000u, L"modeldownload.permille_monotonic_sweep");

        CheckEq(md::FormatBytes(0), L"0 B", L"modeldownload.bytes_zero");
        CheckEq(md::FormatBytes(1023), L"1023 B", L"modeldownload.bytes_below_kib");
        CheckEq(md::FormatBytes(1024), L"1.0 KB", L"modeldownload.bytes_one_kib");
        CheckEq(md::FormatBytes(1536), L"1.5 KB", L"modeldownload.bytes_one_and_half_kib");
        CheckEq(md::FormatBytes(1048576), L"1.0 MB", L"modeldownload.bytes_one_mib");
        CheckEq(md::FormatBytes(1073741824), L"1.0 GB", L"modeldownload.bytes_one_gib");

        md::ModelDownloadRow row;
        row.id = L"bge_model";
        row.state = DownloadState::Downloading;
        row.done = 500;
        row.total = 1000;
        const std::wstring downloading = md::FormatDownloadRow(row);
        Check(downloading.find(L"50%") != std::wstring::npos,
            L"modeldownload.row_downloading_percent", downloading);
        Check(downloading.find(L"\u6587\u672c\u5411\u91cf") != std::wstring::npos,
            L"modeldownload.row_known_lane");
        row.state = DownloadState::Done;
        Check(md::FormatDownloadRow(row).find(L"%") == std::wstring::npos,
            L"modeldownload.row_done_has_no_percent");
        row.state = DownloadState::Downloading;
        row.resumeBytes = 512;
        Check(md::FormatDownloadRow(row).find(L"512 B") != std::wstring::npos,
            L"modeldownload.row_resume_visible_when_active");
        row.state = DownloadState::Done;
        Check(md::FormatDownloadRow(row).find(L"512 B") == std::wstring::npos,
            L"modeldownload.row_resume_hidden_when_done");
        row.state = DownloadState::Failed;
        row.message = L"boom";
        Check(md::FormatDownloadRow(row).find(L"boom") != std::wstring::npos,
            L"modeldownload.row_message_appended");
        md::ModelDownloadRow unknown;
        unknown.id = L"future_model";
        unknown.state = DownloadState::Queued;
        Check(md::FormatDownloadRow(unknown).find(L"future_model") != std::wstring::npos,
            L"modeldownload.row_unknown_id_verbatim");
        Check(md::FormatDownloadRow(unknown).find(L" MB") == std::wstring::npos,
            L"modeldownload.row_unknown_id_has_no_size");

        const md::DownloadSummary emptySummary = md::SummariseDownloads({});
        CheckCount(emptySummary.total, 0u, L"modeldownload.summary_empty_total");
        std::vector<md::ModelDownloadRow> mixed;
        mixed.push_back({ L"bge_model", DownloadState::Done, 0, 0, 0, L"" });
        mixed.push_back({ L"ocr_det", DownloadState::Done, 0, 0, 0, L"" });
        mixed.push_back({ L"ocr_rec", DownloadState::Downloading, 1, 2, 0, L"" });
        mixed.push_back({ L"picodet", DownloadState::Queued, 0, 0, 0, L"" });
        mixed.push_back({ L"vlm_q4", DownloadState::Failed, 0, 0, 0, L"denied" });
        mixed.push_back({ L"silero", DownloadState::Cancelled, 0, 0, 0, L"" });
        const md::DownloadSummary summary = md::SummariseDownloads(mixed);
        CheckCount(summary.total, 6u, L"modeldownload.summary_total");
        CheckCount(summary.ready, 2u, L"modeldownload.summary_ready");
        CheckCount(summary.active, 2u, L"modeldownload.summary_active");
        CheckCount(summary.failed, 1u, L"modeldownload.summary_failed");
        CheckEq(md::FormatDownloadSummary({}), L"尚未读取下载状态",
            L"modeldownload.summary_empty_text");
        CheckEq(md::FormatDownloadSummary(mixed),
            L"已就绪 2/6 · 进行中 2 · 失败 1", L"modeldownload.summary_text");
        CheckEq(md::FormatDownloadSummary({ mixed[0] }), L"已就绪 1/1",
            L"modeldownload.summary_all_ready_text");
        // --- site address input: the panel asks for a host, not a template ---
        CheckEq(std::wstring{ md::DefaultHfMirrorBaseUrl }, L"https://hf-mirror.com",
            L"modeldownload.default_site_address_is_the_public_mirror");
        // The base URL budget is the template budget minus the fixed suffix.  Pinning the
        // suffix length means a suffix edit cannot silently shrink the accepted input.
        CheckCount(md::HfTemplateSuffix.size(), 33u,
            L"modeldownload.hf_suffix_length_pinned");
        CheckCount(md::MaxMirrorBaseUrlChars, md::MaxMirrorTemplateChars - 33u,
            L"modeldownload.site_address_room_is_derived_from_the_template_cap");
        CheckEq(md::MirrorTemplateFromBaseUrl(md::DefaultHfMirrorBaseUrl),
            std::wstring{ md::DefaultHfMirrorTemplate },
            L"modeldownload.default_site_address_assembles_the_shipped_template");
        CheckEq(md::MirrorTemplateFromBaseUrl(L"https://x"),
            std::wstring{ L"https://x" } + std::wstring{ md::HfTemplateSuffix },
            L"modeldownload.site_address_gets_the_suffix");
        CheckEq(md::MirrorTemplateFromBaseUrl(L"https://x/"),
            std::wstring{ L"https://x" } + std::wstring{ md::HfTemplateSuffix },
            L"modeldownload.one_trailing_slash_is_stripped");
        CheckEq(md::MirrorTemplateFromBaseUrl(L"https://x///"),
            std::wstring{ L"https://x" } + std::wstring{ md::HfTemplateSuffix },
            L"modeldownload.every_trailing_slash_is_stripped");

        wchar_t const* const acceptedSites[] = {
            L"https://hf-mirror.com",
            L"http://x",
            // A plain-HTTP LAN mirror is legal, and it is the only shape that measures
            // the http scheme length: "http:" alone would put the authority at the slash.
            L"http://192.168.1.10:8080/mirror",
            L"https://hf-mirror.com/",
            L"https://mirror.internal:8443",
            L"https://mirror.example.cn/prefix",
            L"https://xn--fiqs8s",
            L"https://x/a/b/c",
        };
        for (std::size_t index = 0; index < sizeof(acceptedSites) / sizeof(acceptedSites[0]);
            ++index) {
            const std::wstring site{ acceptedSites[index] };
            Check(md::ValidateMirrorBaseUrl(site) == md::MirrorBaseUrlVerdict::Ok,
                L"modeldownload.site_address_accepted", site);
            // Anything the panel calls a site address must assemble into a template the
            // daemon grammar accepts, otherwise the rejection arrives one round-trip late.
            Check(md::ValidateMirrorTemplate(md::MirrorTemplateFromBaseUrl(site))
                == md::MirrorTemplateVerdict::Ok,
                L"modeldownload.accepted_site_assembles_a_valid_template", site);
        }

        struct SiteCase
        {
            wchar_t const* site;
            md::MirrorBaseUrlVerdict verdict;
        };
        constexpr SiteCase rejectedSites[] = {
            { L"", md::MirrorBaseUrlVerdict::NotHttp },
            { L"hf-mirror.com", md::MirrorBaseUrlVerdict::NotHttp },
            { L"ftp://x", md::MirrorBaseUrlVerdict::NotHttp },
            { L"https:/x", md::MirrorBaseUrlVerdict::NotHttp },
            { L" https://x", md::MirrorBaseUrlVerdict::NotHttp },
            { L"https://a b", md::MirrorBaseUrlVerdict::HasWhitespace },
            { L"https://a\tb", md::MirrorBaseUrlVerdict::HasWhitespace },
            { L"https://a\x7f" "b", md::MirrorBaseUrlVerdict::HasWhitespace },
            { L"https:// ", md::MirrorBaseUrlVerdict::HasWhitespace },
            { L"https://", md::MirrorBaseUrlVerdict::EmptyAuthority },
            { L"http://", md::MirrorBaseUrlVerdict::EmptyAuthority },
            { L"https:///path", md::MirrorBaseUrlVerdict::EmptyAuthority },
            { L"https://x?a=1", md::MirrorBaseUrlVerdict::HasQueryOrFragment },
            { L"https://x#frag", md::MirrorBaseUrlVerdict::HasQueryOrFragment },
            { L"https://x/p?y=1", md::MirrorBaseUrlVerdict::HasQueryOrFragment },
            { L"https://x/p#frag", md::MirrorBaseUrlVerdict::HasQueryOrFragment },
            { L"https://u:p@x", md::MirrorBaseUrlVerdict::HasUserInfo },
            { L"https://u@x", md::MirrorBaseUrlVerdict::HasUserInfo },
            { L"https://x/{repo}/resolve/{revision}/{path}",
                md::MirrorBaseUrlVerdict::HasPlaceholder },
        };
        std::set<std::wstring> rejectedSiteMessages;
        for (SiteCase const& entry : rejectedSites) {
            const std::wstring site{ entry.site };
            Check(md::ValidateMirrorBaseUrl(site) == entry.verdict,
                L"modeldownload.site_address_rejected_with_the_pinned_verdict", site);
            // Rejections arrive at ResolveMirrorInput too, so a verdict that mapped to an
            // empty sentence would reach the panel as a silent refusal.
            Check(!md::MirrorBaseUrlMessage(entry.verdict).empty(),
                L"modeldownload.site_rejection_has_a_message", site);
            if (entry.verdict != md::MirrorBaseUrlVerdict::Ok) {
                rejectedSiteMessages.insert(md::MirrorBaseUrlMessage(entry.verdict));
            }
        }
        // The validator is a public entry point, so its own contract is pinned even where
        // the panel routes around it: braces are refused here, while ResolveMirrorInput
        // sends them to the template grammar instead.
        Check(md::MirrorBaseUrlMessage(md::MirrorBaseUrlVerdict::Ok).empty(),
            L"modeldownload.accepted_site_has_no_message");
        CheckCount(rejectedSiteMessages.size(), 6u,
            L"modeldownload.table_rejections_have_distinct_messages");
        // Completeness comes from the enum, not from the table above: TooLong is exercised
        // separately below, so a table-derived count would silently under-report the
        // contract.  Every refusal the validator can return needs its own sentence,
        // otherwise the panel has to invent wording for it at the point of display.
        constexpr md::MirrorBaseUrlVerdict everyRejection[] = {
            md::MirrorBaseUrlVerdict::TooLong,
            md::MirrorBaseUrlVerdict::NotHttp,
            md::MirrorBaseUrlVerdict::HasWhitespace,
            md::MirrorBaseUrlVerdict::EmptyAuthority,
            md::MirrorBaseUrlVerdict::HasQueryOrFragment,
            md::MirrorBaseUrlVerdict::HasUserInfo,
            md::MirrorBaseUrlVerdict::HasPlaceholder,
        };
        std::set<std::wstring> everyRejectionMessage;
        for (std::size_t index = 0; index < sizeof(everyRejection) / sizeof(everyRejection[0]);
            ++index) {
            const std::wstring message = md::MirrorBaseUrlMessage(everyRejection[index]);
            Check(!message.empty(), L"modeldownload.every_rejection_has_a_sentence",
                std::to_wstring(index));
            everyRejectionMessage.insert(message);
        }
        CheckCount(everyRejectionMessage.size(),
            sizeof(everyRejection) / sizeof(everyRejection[0]),
            L"modeldownload.site_messages_are_one_per_verdict");
        CheckCount(static_cast<std::size_t>(md::MirrorBaseUrlVerdict::HasPlaceholder) + 1u, 8u,
            L"modeldownload.site_verdict_count_is_pinned");
        // Length is measured the way ps_model::catalog::validate_template measures it:
        // UTF-8 bytes, not UTF-16 units.  Both sides of the derived limit are tested, and
        // the accepted one must still assemble into an acceptable template.
        const std::wstring siteAtLimit = std::wstring{ L"https://" }
            + std::wstring(md::MaxMirrorBaseUrlChars - 8u, L'a');
        CheckCount(md::Utf8ByteLength(siteAtLimit), md::MaxMirrorBaseUrlChars,
            L"modeldownload.site_address_limit_is_inclusive");
        Check(md::ValidateMirrorBaseUrl(siteAtLimit) == md::MirrorBaseUrlVerdict::Ok,
            L"modeldownload.site_address_at_limit_is_accepted");
        Check(md::ValidateMirrorTemplate(md::MirrorTemplateFromBaseUrl(siteAtLimit))
            == md::MirrorTemplateVerdict::Ok,
            L"modeldownload.site_address_at_limit_assembles_inside_the_template_cap");
        const std::wstring siteOverLimit = siteAtLimit + L"a";
        Check(md::ValidateMirrorBaseUrl(siteOverLimit) == md::MirrorBaseUrlVerdict::TooLong,
            L"modeldownload.site_address_above_limit_is_refused");
        const std::wstring cjkAtLimit = std::wstring{ L"https://" }
            + std::wstring(157u, L'\u4f8b');
        CheckCount(md::Utf8ByteLength(cjkAtLimit), md::MaxMirrorBaseUrlChars,
            L"modeldownload.site_address_counts_utf8_bytes_not_units");
        Check(md::ValidateMirrorBaseUrl(cjkAtLimit) == md::MirrorBaseUrlVerdict::Ok,
            L"modeldownload.cjk_site_address_at_limit_is_accepted");
        const std::wstring cjkOverLimit = std::wstring{ L"https://" }
            + std::wstring(158u, L'\u4f8b');
        Check(md::ValidateMirrorBaseUrl(cjkOverLimit) == md::MirrorBaseUrlVerdict::TooLong,
            L"modeldownload.cjk_site_address_above_limit_is_refused");

        // --- what the typed box means ---
        const md::MirrorResolution emptyInput = md::ResolveMirrorInput(L"");
        Check(emptyInput.kind == md::MirrorInputKind::Default && emptyInput.rejection.empty(),
            L"modeldownload.empty_input_selects_the_built_in_mirror");
        CheckEq(emptyInput.mirrorTemplate, std::wstring{ md::DefaultHfMirrorTemplate },
            L"modeldownload.empty_input_uses_the_shipped_template");
        const md::MirrorResolution blankInput = md::ResolveMirrorInput(L"  \t\r\n ");
        Check(blankInput.kind == md::MirrorInputKind::Default
            && blankInput.mirrorTemplate == emptyInput.mirrorTemplate,
            L"modeldownload.whitespace_only_input_is_the_same_as_empty");
        // Trimming happens before validation, so padding is not a defect; and trimming can
        // remove the only whitespace, which changes the verdict the box would get untrimmed.
        const md::MirrorResolution paddedSite = md::ResolveMirrorInput(L"  https://x/  ");
        Check(paddedSite.kind == md::MirrorInputKind::BaseUrl && paddedSite.rejection.empty(),
            L"modeldownload.padded_site_address_is_trimmed_not_refused");
        CheckEq(paddedSite.mirrorTemplate, md::MirrorTemplateFromBaseUrl(L"https://x/"),
            L"modeldownload.trimmed_site_address_assembles_the_template");
        Check(md::ResolveMirrorInput(L"https:// ").kind == md::MirrorInputKind::BaseUrl
            && md::ValidateMirrorBaseUrl(L"https://" )
                == md::MirrorBaseUrlVerdict::EmptyAuthority,
            L"modeldownload.trim_reveals_the_missing_host");

        struct SiteResolveCase
        {
            wchar_t const* typed;
            md::MirrorBaseUrlVerdict verdict;
        };
        constexpr SiteResolveCase resolverRejections[]{
            { L"https://a b", md::MirrorBaseUrlVerdict::HasWhitespace },
            { L"https://", md::MirrorBaseUrlVerdict::EmptyAuthority },
            { L"https://x?a=1", md::MirrorBaseUrlVerdict::HasQueryOrFragment },
            { L"https://u:p@x", md::MirrorBaseUrlVerdict::HasUserInfo },
        };
        for (SiteResolveCase const& entry : resolverRejections) {
            const md::MirrorResolution resolution = md::ResolveMirrorInput(entry.typed);
            Check(resolution.kind == md::MirrorInputKind::BaseUrl
                    && resolution.mirrorTemplate.empty(),
                L"modeldownload.rejected_site_address_sends_nothing", std::wstring{ entry.typed });
            // One sentence for one defect: the panel must not paraphrase the validator.
            CheckEq(resolution.rejection, std::wstring{ md::MirrorBaseUrlMessage(entry.verdict) },
                L"modeldownload.panel_and_validator_share_one_sentence");
        }

        // Braces belong to the template grammar.  A template written by an older build of
        // this panel must keep working, so this is the one input the validator refuses and
        // the resolver accepts.
        const std::wstring legacyTemplate = L"https://x/{repo}/resolve/{revision}/{path}";
        Check(md::ValidateMirrorBaseUrl(legacyTemplate)
            == md::MirrorBaseUrlVerdict::HasPlaceholder,
            L"modeldownload.validator_refuses_braces_directly");
        const md::MirrorResolution legacy = md::ResolveMirrorInput(L"  " + legacyTemplate + L" ");
        Check(legacy.kind == md::MirrorInputKind::Template && legacy.rejection.empty(),
            L"modeldownload.legacy_template_still_downloads");
        CheckEq(legacy.mirrorTemplate, legacyTemplate,
            L"modeldownload.legacy_template_is_passed_through_verbatim");
        const md::MirrorResolution brokenTemplate = md::ResolveMirrorInput(
            L"https://x/{repo}/resolve/{revision}");
        Check(brokenTemplate.kind == md::MirrorInputKind::Template
                && brokenTemplate.mirrorTemplate.empty(),
            L"modeldownload.broken_template_sends_nothing");
        CheckEq(brokenTemplate.rejection, std::wstring{ md::MirrorTemplateMessage(
            md::MirrorTemplateVerdict::MissingPlaceholder) },
            L"modeldownload.broken_template_reports_the_missing_placeholder");

        Check(std::wstring{ md::MirrorBoxHint(md::DownloadSource::HuggingFace) }
            .find(L"hf-mirror.com") != std::wstring::npos,
            L"modeldownload.hugging_face_hint_names_the_default_mirror");
        Check(!std::wstring{ md::MirrorBoxHint(md::DownloadSource::ModelScope) }.empty(),
            L"modeldownload.model_scope_hint_explains_the_disabled_box");
        Check(std::wstring{ md::MirrorBoxHint(md::DownloadSource::HuggingFace) }
            != std::wstring{ md::MirrorBoxHint(md::DownloadSource::ModelScope) },
            L"modeldownload.hints_differ_per_site");
        // --- one row, three readouts ---
        // The ProgressBar and the status TextBlock are built from the same row, so joining
        // the two parts has to reproduce the single-line string the panel showed before.
        md::ModelDownloadRow joinedRow;
        joinedRow.id = L"bge_model";
        joinedRow.state = md::DownloadState::Downloading;
        joinedRow.done = 300;
        joinedRow.total = 1000;
        joinedRow.resumeBytes = 64;
        joinedRow.message = L"boom";
        CheckEq(md::FormatDownloadRow(joinedRow),
            md::DownloadRowTitle(joinedRow) + L" \xB7 " + md::DownloadRowStatus(joinedRow),
            L"modeldownload.row_parts_join_into_the_old_single_line");
        Check(md::DownloadRowTitle(joinedRow).find(L"1000 B") != std::wstring::npos
                && md::DownloadRowTitle(joinedRow).find(L"30%") == std::wstring::npos,
            L"modeldownload.row_title_carries_size_but_no_progress");
        Check(md::DownloadRowStatus(joinedRow).find(L"30%") != std::wstring::npos
                && md::DownloadRowStatus(joinedRow).find(L"64 B") != std::wstring::npos
                && md::DownloadRowStatus(joinedRow).find(L"boom") != std::wstring::npos,
            L"modeldownload.row_status_carries_progress_resume_and_message");
        Check(md::DownloadRowTitle(joinedRow).find(L"boom") == std::wstring::npos,
            L"modeldownload.row_title_ignores_the_failure_text");

        md::ModelDownloadRow unknownRow;
        unknownRow.id = L"future_model";
        unknownRow.state = md::DownloadState::Queued;
        CheckCount(md::DownloadRowSize(unknownRow), 0u,
            L"modeldownload.unknown_row_has_no_measurable_size");
        CheckCount(md::DownloadRowPermille(unknownRow), 0u,
            L"modeldownload.sizeless_row_progress_reads_zero");
        CheckEq(md::DownloadRowTitle(unknownRow), std::wstring{ unknownRow.id },
            L"modeldownload.unknown_row_title_is_the_id_verbatim");

        md::ModelDownloadRow halfRow;
        halfRow.id = L"picodet";
        halfRow.state = md::DownloadState::Downloading;
        halfRow.done = 500;
        halfRow.total = 1000;
        CheckCount(md::DownloadRowPermille(halfRow), 500u,
            L"modeldownload.row_permille_is_permille_not_percent");
        md::ModelDownloadRow overrunRow;
        overrunRow.id = L"picodet";
        overrunRow.state = md::DownloadState::Downloading;
        overrunRow.done = 2000;
        overrunRow.total = 1000;
        CheckCount(md::DownloadRowPermille(overrunRow), 1000u,
            L"modeldownload.row_permille_clamps_reported_overrun");
        md::ModelDownloadRow doneRow;
        doneRow.id = L"picodet";
        doneRow.state = md::DownloadState::Done;
        Check(md::DownloadRowSize(doneRow) > 0u,
            L"modeldownload.finished_row_falls_back_to_the_catalog_size");
        CheckCount(md::DownloadRowPermille(doneRow), 1000u,
            L"modeldownload.finished_row_bar_is_full");
        CheckCount(md::DownloadRowPermille(md::ModelDownloadRow{}), 0u,
            L"modeldownload.default_row_bar_is_empty");

        // Only a terminal failure offers a retry.  Re-submitting a row the daemon still
        // lists as queued is not known to be idempotent, so no button appears for it.
        CheckEq(std::wstring{ md::DownloadRowActionLabel(md::DownloadState::Failed) },
            L"\u91cd\u8bd5", L"modeldownload.failed_row_offers_retry");
        CheckEq(std::wstring{ md::DownloadRowActionLabel(md::DownloadState::Cancelled) },
            L"\u91cd\u8bd5", L"modeldownload.cancelled_row_offers_retry");
        CheckEq(std::wstring{ md::DownloadRowActionLabel(md::DownloadState::Missing) },
            L"\u4e0b\u8f7d", L"modeldownload.missing_row_offers_download");
        CheckEq(std::wstring{ md::DownloadStateText(md::DownloadState::Missing) },
            L"\u672a\u4e0b\u8f7d", L"modeldownload.missing_row_text");
        Check(md::DownloadRowActionLabel(md::DownloadState::Queued)[0] == L'\0'
                && md::DownloadRowActionLabel(md::DownloadState::Downloading)[0] == L'\0'
                && md::DownloadRowActionLabel(md::DownloadState::Verifying)[0] == L'\0'
                && md::DownloadRowActionLabel(md::DownloadState::Done)[0] == L'\0',
            L"modeldownload.non_terminal_rows_offer_nothing");

        // --- batch progress ---
        CheckCount(md::SaturatingAdd(0u, 0u), 0u, L"modeldownload.saturating_add_zero");
        CheckCount(md::SaturatingAdd(5u, 5u), 10u, L"modeldownload.saturating_add_plain");
        const std::uint64_t maxBytes = (std::numeric_limits<std::uint64_t>::max)();
        CheckCount(md::SaturatingAdd(maxBytes - 1u, 2u), maxBytes,
            L"modeldownload.saturating_add_clamps_at_the_ceiling");

        md::ModelDownloadRow bigRow;
        bigRow.id = L"vlm_q4";
        bigRow.state = md::DownloadState::Downloading;
        bigRow.done = 500;
        bigRow.total = 1000;
        md::ModelDownloadRow tinyRow;
        tinyRow.id = L"picodet";
        tinyRow.state = md::DownloadState::Done;
        tinyRow.total = 1;
        std::vector<md::ModelDownloadRow> batchRows;
        batchRows.push_back(bigRow);
        batchRows.push_back(tinyRow);
        batchRows.push_back(unknownRow);
        // Bytes, not rows: two of three rows are finished or untouched, yet the batch is
        // half done because one artifact is a thousand times the size of the other.
        CheckCount(md::TotalDownloadBytes(batchRows).total, 1001u,
            L"modeldownload.batch_total_skips_unmeasurable_rows");
        CheckCount(md::TotalDownloadBytes(batchRows).done, 501u,
            L"modeldownload.batch_done_counts_a_finished_row_in_full");
        CheckCount(md::DownloadBatchPermille(batchRows), 500u,
            L"modeldownload.batch_permille_is_byte_weighted");
        md::ModelDownloadRow lyingRow;
        lyingRow.id = L"bge_model";
        lyingRow.state = md::DownloadState::Downloading;
        lyingRow.done = 5000;
        lyingRow.total = 1000;
        std::vector<md::ModelDownloadRow> lyingRows;
        lyingRows.push_back(lyingRow);
        CheckCount(md::TotalDownloadBytes(lyingRows).done, 1000u,
            L"modeldownload.batch_done_clamps_a_reported_overrun");
        md::ModelDownloadRow hugeRow;
        hugeRow.id = L"unlisted";
        hugeRow.state = md::DownloadState::Queued;
        hugeRow.total = maxBytes;
        std::vector<md::ModelDownloadRow> hugeRows;
        hugeRows.push_back(hugeRow);
        hugeRows.push_back(hugeRow);
        CheckCount(md::TotalDownloadBytes(hugeRows).total, maxBytes,
            L"modeldownload.batch_total_saturates_instead_of_wrapping");
        CheckCount(md::DownloadBatchPermille(hugeRows), 0u,
            L"modeldownload.batch_permille_stays_in_range_at_the_ceiling");
        // --- the button states what pressing it would do right now ---
        std::vector<md::ModelDownloadRow> btnRows;
        CheckEq(md::FormatDownloadButtonLabel(btnRows), std::wstring{ md::ModelDownloadAllLabel },
            L"modeldownload.button_label_before_first_poll_is_the_action");
        md::ModelDownloadRow readyRow;
        readyRow.id = L"picodet";
        readyRow.state = md::DownloadState::Done;
        readyRow.total = 4608u;
        std::vector<md::ModelDownloadRow> readyRows;
        readyRows.push_back(readyRow);
        CheckEq(md::FormatDownloadButtonLabel(readyRows), L"\u5168\u90e8\u6a21\u578b\u5df2\u5c31\u7eea",
            L"modeldownload.button_label_says_ready_when_nothing_is_left");
        // Byte weighting decides the percentage: the half-finished 1000 B row dominates
        // the finished 1 B row, so the batch reads 50% rather than 1/2 rows done.
        md::ModelDownloadRow downRow;
        downRow.id = L"vlm_q4";
        downRow.state = md::DownloadState::Downloading;
        downRow.total = 1000u;
        downRow.done = 500u;
        md::ModelDownloadRow smallRow;
        smallRow.id = L"picodet";
        smallRow.state = md::DownloadState::Done;
        smallRow.total = 1u;
        std::vector<md::ModelDownloadRow> activeRows;
        activeRows.push_back(downRow);
        activeRows.push_back(smallRow);
        CheckCount(md::DownloadBatchPermille(activeRows), 500u,
            L"modeldownload.button_permille_weights_bytes");
        CheckEq(md::FormatDownloadButtonLabel(activeRows), L"\u4e0b\u8f7d\u4e2d 50%",
            L"modeldownload.button_label_reports_batch_percentage");
        // Queued or verifying rows are still active, so the button keeps showing progress.
        md::ModelDownloadRow stalledRow;
        stalledRow.id = L"clip_text";
        stalledRow.state = md::DownloadState::Queued;
        stalledRow.total = 0u;
        std::vector<md::ModelDownloadRow> stalledRows;
        stalledRows.push_back(stalledRow);
        stalledRows.push_back(smallRow);
        Check(md::FormatDownloadButtonLabel(stalledRows)
                != std::wstring{ md::ModelDownloadAllLabel },
            L"modeldownload.button_label_stays_busy_while_queued");
        // Nothing running and nothing complete: the button offers the action again.
        md::ModelDownloadRow failedRow;
        failedRow.id = L"ocr_det";
        failedRow.state = md::DownloadState::Failed;
        failedRow.total = 2048u;
        std::vector<md::ModelDownloadRow> failedRows;
        failedRows.push_back(failedRow);
        failedRows.push_back(readyRow);
        CheckEq(md::FormatDownloadButtonLabel(failedRows),
            std::wstring{ md::ModelDownloadAllLabel },
            L"modeldownload.button_label_offers_retry_after_a_partial_batch");
        // The percentage never leaves the 0..100 band even when the daemon lies.
        md::ModelDownloadRow pinnedRow;
        pinnedRow.id = L"clip_vision";
        pinnedRow.state = md::DownloadState::Downloading;
        pinnedRow.total = 10u;
        pinnedRow.done = 100u;
        std::vector<md::ModelDownloadRow> pinnedRows;
        pinnedRows.push_back(pinnedRow);
        CheckCount(md::DownloadBatchPermille(pinnedRows), 1000u,
            L"modeldownload.button_permille_pins_overreported_bytes");
        CheckEq(md::FormatDownloadButtonLabel(pinnedRows), L"\u4e0b\u8f7d\u4e2d 100%",
            L"modeldownload.button_label_stays_in_range_on_bad_input");

        // ---- feature packs -------------------------------------------------
        // A lane is opened by a whole set of files, so the panel must offer the set,
        // not six unrelated download buttons the user has to assemble by hand.
        CheckCount(md::ModelPackCount, 6u, L"modeldownload.pack_count");
        std::set<std::wstring> packIds;
        std::uint64_t catalogBytes = 0;
        for (std::size_t index = 0; index < md::ModelDownloadArtifactCount; ++index) {
            catalogBytes += md::ModelDownloadArtifacts[index].expectedBytes;
        }
        std::uint64_t packBytes = 0;
        for (std::size_t index = 0; index < md::ModelPackCount; ++index) {
            const md::ModelPack& pack = md::ModelDownloadPacks[index];
            Check(pack.id != nullptr && pack.id[0] != L'\0'
                    && pack.lane != nullptr && pack.lane[0] != L'\0'
                    && pack.display != nullptr && pack.display[0] != L'\0'
                    && pack.feature != nullptr && pack.feature[0] != L'\0',
                L"modeldownload.pack_text_present", L"index=" + std::to_wstring(index));
            Check(md::FindPack(pack.id) == &pack, L"modeldownload.pack_find_is_unique",
                L"id=" + std::wstring{ pack.id });
            packIds.insert(pack.id);
            packBytes += md::PackExpectedBytes(pack);
            for (std::size_t member = 0; member < pack.memberCount; ++member) {
                Check(md::PackContains(pack, pack.members[member].id),
                    L"modeldownload.pack_contains_member");
            }
        }
        CheckCount(packIds.size(), md::ModelPackCount, L"modeldownload.pack_ids_distinct");
        Check(md::FindPack(L"") == nullptr, L"modeldownload.pack_find_empty_missing");
        Check(md::FindPack(L"PACK_BGE") == nullptr,
            L"modeldownload.pack_find_is_case_sensitive");
        Check(packBytes == catalogBytes,
            L"modeldownload.pack_bytes_cover_catalog_without_overlap",
            L"packs=" + std::to_wstring(packBytes) + L" catalog="
                + std::to_wstring(catalogBytes));
        // Every artifact belongs to exactly one pack; an artifact in two packs would be
        // queued twice by a two-pack download and one in none would never be offered.
        for (std::size_t index = 0; index < md::ModelDownloadArtifactCount; ++index) {
            const std::wstring id{ md::ModelDownloadArtifacts[index].id };
            Check(md::PackForArtifact(id) != nullptr,
                L"modeldownload.pack_covers_every_artifact", L"id=" + id);
            std::size_t owners = 0;
            for (std::size_t packIndex = 0; packIndex < md::ModelPackCount; ++packIndex) {
                if (md::PackContains(md::ModelDownloadPacks[packIndex], id)) {
                    ++owners;
                }
            }
            Check(owners == 1u, L"modeldownload.pack_artifact_has_one_owner", L"id=" + id);
        }

        const md::ModelPack* bgePack = md::FindPack(L"pack_bge");
        Check(bgePack != nullptr, L"modeldownload.pack_bge_exists");
        if (bgePack != nullptr) {
            std::vector<md::ModelDownloadRow> packRows;
            CheckCount(md::PackMissingIds(*bgePack, packRows).size(), 2u,
                L"modeldownload.pack_missing_counts_absent_members");
            md::ModelDownloadRow packDoneRow;
            packDoneRow.id = L"bge_model";
            packDoneRow.state = md::DownloadState::Done;
            md::ModelDownloadRow activeRow;
            activeRow.id = L"bge_tokenizer";
            activeRow.state = md::DownloadState::Downloading;
            packRows.push_back(packDoneRow);
            packRows.push_back(activeRow);
            CheckCount(md::PackMissingIds(*bgePack, packRows).size(), 0u,
                L"modeldownload.pack_missing_skips_done_and_active");
            const md::PackStatus partial = md::SummarisePack(*bgePack, packRows);
            CheckCount(partial.ready, 1u, L"modeldownload.pack_status_ready");
            Check(partial.total == 2u && partial.active && !partial.complete,
                L"modeldownload.pack_status_active_not_complete");
            Check(md::PackProgressPermille(*bgePack, packRows) > 0u,
                L"modeldownload.pack_progress_counts_done_bytes");
            Check(md::FormatPackButtonLabel(*bgePack, packRows).find(L"\u4e0b\u8f7d\u4e2d")
                    == 0,
                L"modeldownload.pack_button_reports_progress");
            Check(md::FormatPackTitle(*bgePack, packRows).find(L"\u5df2\u5c31\u7eea 1/2")
                    != std::wstring::npos,
                L"modeldownload.pack_title_reports_ready_ratio");

            packRows[1].state = md::DownloadState::Done;
            const md::PackStatus complete = md::SummarisePack(*bgePack, packRows);
            Check(complete.complete && complete.ready == 2u,
                L"modeldownload.pack_status_complete");
            CheckEq(md::FormatPackButtonLabel(*bgePack, packRows),
                L"\u529f\u80fd\u5305\u5df2\u5c31\u7eea",
                L"modeldownload.pack_button_complete_label");
        }

        // Batch settle: exactly one daemon restart after an observed batch lands.
        md::DownloadBatchSnapshot snapshot;
        snapshot.active = false;
        snapshot.anyDone = false;
        Check(!md::ShouldRestartAfterDownloadBatch(false, snapshot),
            L"modeldownload.restart_requires_observed_batch");
        snapshot.anyDone = true;
        Check(!md::ShouldRestartAfterDownloadBatch(false, snapshot),
            L"modeldownload.restart_without_previous_active");
        Check(md::ShouldRestartAfterDownloadBatch(true, snapshot),
            L"modeldownload.restart_after_settle_with_install");
        snapshot.active = true;
        Check(!md::ShouldRestartAfterDownloadBatch(true, snapshot),
            L"modeldownload.restart_waits_for_settle");
        snapshot.active = false;
        snapshot.anyDone = false;
        Check(!md::ShouldRestartAfterDownloadBatch(true, snapshot),
            L"modeldownload.restart_needs_one_installed_file");
        std::vector<md::ModelDownloadRow> settleRows;
        md::ModelDownloadRow settleQueued;
        settleQueued.id = L"sherpa";
        settleQueued.state = md::DownloadState::Queued;
        md::ModelDownloadRow settleFailed;
        settleFailed.id = L"dolphin_model";
        settleFailed.state = md::DownloadState::Failed;
        settleRows.push_back(settleQueued);
        settleRows.push_back(settleFailed);
        const md::DownloadBatchSnapshot live = md::SnapshotDownloadBatch(settleRows);
        Check(live.active && live.anyFailed && !live.anyDone,
            L"modeldownload.batch_snapshot_reads_every_state");
    }
    void RunModelLaneSummary()
    {
        struct Lane
        {
            bool ready{};
            bool enabled{ true };
        };

        // Empty answer: the panel was never fed and must not claim a tally.
        CheckEq(insights::FormatModelLaneSummary(std::vector<Lane>{}),
            L"尚未刷新模型状态", L"modellanes.empty_is_unrefreshed");

        // Six armed and resident: the state the operator expects once heavy lanes load.
        std::vector<Lane> ready6(6, Lane{ true, true });
        const insights::ModelLaneTally tally6 = insights::TallyModelLanes(ready6);
        CheckCount(tally6.total, 6u, L"modellanes.tally_total");
        CheckCount(tally6.ready, 6u, L"modellanes.tally_ready");
        CheckCount(tally6.enabled, 6u, L"modellanes.tally_enabled");
        CheckCount(tally6.notReady, 0u, L"modellanes.tally_not_ready");
        CheckEq(insights::FormatModelLaneSummary(ready6), L"就绪 6/6",
            L"modellanes.all_ready_has_no_caveat");

        // One lane switched off by the user: grey lamp, excluded from ready, suffix shown.
        std::vector<Lane> oneOff(6, Lane{ true, true });
        oneOff[5] = Lane{ false, false };
        const insights::ModelLaneTally tallyOff = insights::TallyModelLanes(oneOff);
        CheckCount(tallyOff.ready, 5u, L"modellanes.disabled_never_counts_ready");
        CheckCount(tallyOff.enabled, 5u, L"modellanes.disabled_reduces_enabled");
        CheckCount(tallyOff.notReady, 0u, L"modellanes.disabled_is_not_red");
        CheckEq(insights::FormatModelLaneSummary(oneOff), L"就绪 5/6 · 未启用 1",
            L"modellanes.disabled_suffix");

        // A disabled lane whose stale ready byte is still true stays off the ready count:
        // the user asked for it to be absent, and the summary must not advertise it.
        std::vector<Lane> offButResident(6, Lane{ true, true });
        offButResident[0] = Lane{ true, false };
        CheckEq(insights::FormatModelLaneSummary(offButResident),
            L"就绪 5/6 · 未启用 1", L"modellanes.stale_ready_byte_is_ignored_when_disabled");

        // An enabled lane that is not resident yet is a red lamp, called out separately.
        std::vector<Lane> oneRed(6, Lane{ true, true });
        oneRed[2] = Lane{ false, true };
        CheckEq(insights::FormatModelLaneSummary(oneRed), L"就绪 5/6 · 未就绪 1",
            L"modellanes.not_ready_suffix");

        // Both caveats, each with its own count, in the fixed order not-ready then disabled.
        std::vector<Lane> mixed{ Lane{ true, true }, Lane{ false, true }, Lane{ false, false } };
        CheckEq(insights::FormatModelLaneSummary(mixed),
            L"就绪 1/3 · 未就绪 1 · 未启用 1", L"modellanes.both_suffixes_in_order");

        // The denominator is the answer length, not a hard-coded six.
        std::vector<Lane> single{ Lane{ true, true } };
        CheckEq(insights::FormatModelLaneSummary(single), L"就绪 1/1",
            L"modellanes.denominator_follows_the_answer");

        // Every lane disabled: zero ready, no red, one disabled total.
        std::vector<Lane> allOff(6, Lane{ false, false });
        CheckEq(insights::FormatModelLaneSummary(allOff), L"就绪 0/6 · 未启用 6",
            L"modellanes.all_disabled");

        // Every enabled lane failing: zero ready and no disabled suffix.
        std::vector<Lane> allRed(6, Lane{ false, true });
        CheckEq(insights::FormatModelLaneSummary(allRed), L"就绪 0/6 · 未就绪 6",
            L"modellanes.all_red");
    }
    void RunResultContextMenu()
    {
        namespace resultmenu = insights::resultmenu;
        using resultmenu::EntryKind;

        // The ids cross the Win32 popup boundary as plain integers, so the enum is checked as a
        // whole: unique, never the 0 sentinel, and pinned to the values the dispatcher expects.
        Check(static_cast<int>(resultmenu::Open) == 1001, L"resultmenu.id.open");
        Check(static_cast<int>(resultmenu::Reveal) == 1002, L"resultmenu.id.reveal");
        Check(static_cast<int>(resultmenu::Terminal) == 1003, L"resultmenu.id.terminal");
        Check(static_cast<int>(resultmenu::SystemMenu) == 1004, L"resultmenu.id.system_menu");
        Check(static_cast<int>(resultmenu::DeleteOtherCopies) == 1005,
            L"resultmenu.id.delete_other_copies");
        Check(static_cast<int>(resultmenu::DeleteAllCopies) == 1006,
            L"resultmenu.id.delete_all_copies");
        Check(static_cast<int>(resultmenu::DeleteCurrent) == 1007,
            L"resultmenu.id.delete_current");
        std::vector<int> const declared = {
            static_cast<int>(resultmenu::Open),
            static_cast<int>(resultmenu::Reveal),
            static_cast<int>(resultmenu::Terminal),
            static_cast<int>(resultmenu::SystemMenu),
            static_cast<int>(resultmenu::DeleteOtherCopies),
            static_cast<int>(resultmenu::DeleteAllCopies),
            static_cast<int>(resultmenu::DeleteCurrent),
        };
        std::set<int> const uniqueCommands(declared.begin(), declared.end());
        CheckCount(uniqueCommands.size(), declared.size(), L"resultmenu.command_ids_are_unique");
        Check(uniqueCommands.count(0) == 0,
            L"resultmenu.no_command_reuses_the_none_sentinel");

        auto const build = [](bool open, bool reveal, bool group, bool copy, bool system,
                              bool terminal)
        {
            resultmenu::Input input;
            input.openPath = open;
            input.revealAndSelect = reveal;
            input.hasDuplicateGroup = group;
            input.copyRow = copy;
            input.systemContextMenu = system;
            input.openTerminalHere = terminal;
            return resultmenu::BuildResultContextMenu(input);
        };
        auto const countKind = [](std::vector<resultmenu::Entry> const& plan, EntryKind kind)
        {
            std::size_t total = 0;
            for (resultmenu::Entry const& entry : plan) {
                if (entry.kind == kind) {
                    ++total;
                }
            }
            return total;
        };
        auto const findCommand = [](std::vector<resultmenu::Entry> const& plan,
                                    resultmenu::Command command)
        {
            for (std::size_t index = 0; index < plan.size(); ++index) {
                if (plan[index].command == command) {
                    return static_cast<int>(index);
                }
            }
            return -1;
        };
        auto const ordered = [](int first, int second)
        {
            if (first < 0 || second < 0) {
                return true;
            }
            return first < second;
        };
        auto const labelIs = [](std::vector<resultmenu::Entry> const& plan, std::size_t index,
                                wchar_t const* expected)
        {
            return index < plan.size() && plan[index].label != nullptr
                && std::wstring{ plan[index].label } == expected;
        };

        // Every invariant below is checked for all 64 capability combinations and then again for
        // random inputs: the plan is pure, so it must never depend on anything but these flags.
        auto const verify = [&](std::vector<resultmenu::Entry> const& plan,
                                resultmenu::Input const& in, std::wstring const& tag)
        {
            const bool appended = in.openPath || in.revealAndSelect || in.hasDuplicateGroup;
            const bool trailing = in.systemContextMenu || in.openTerminalHere;
            std::size_t const expected =
                (in.openPath ? 1u : 0u) + (in.revealAndSelect ? 1u : 0u)
                + (in.hasDuplicateGroup ? (in.copyRow ? 1u : 4u) : 0u)
                + ((in.hasDuplicateGroup && (in.openPath || in.revealAndSelect)) ? 1u : 0u)
                + ((appended && trailing) ? 1u : 0u)
                + (in.systemContextMenu ? 1u : 0u) + (in.openTerminalHere ? 1u : 0u);
            CheckCount(plan.size(), expected, (tag + L".size").c_str());
            Check(plan.size() <= 10u, (tag + L".bounded_size").c_str());

            bool structureOk = true;
            bool labelOk = true;
            bool depthOk = true;
            std::set<int> itemIds;
            int openSubmenus = 0;
            bool previousSeparator = false;
            for (std::size_t index = 0; index < plan.size(); ++index) {
                resultmenu::Entry const& entry = plan[index];
                if (entry.depth < 0 || entry.depth > 1) {
                    depthOk = false;
                }
                switch (entry.kind) {
                case EntryKind::Item:
                    structureOk = structureOk && openSubmenus == entry.depth;
                    labelOk = labelOk && entry.label != nullptr
                        && entry.command != resultmenu::Command::None;
                    itemIds.insert(static_cast<int>(entry.command));
                    previousSeparator = false;
                    break;
                case EntryKind::Separator:
                    // A divider is a block boundary: never first, never last, never doubled.
                    structureOk = structureOk && index != 0 && index + 1 != plan.size()
                        && !previousSeparator;
                    labelOk = labelOk && entry.label == nullptr
                        && entry.command == resultmenu::Command::None;
                    previousSeparator = true;
                    break;
                case EntryKind::Submenu:
                    structureOk = structureOk && openSubmenus == entry.depth;
                    labelOk = labelOk && entry.label != nullptr
                        && entry.command == resultmenu::Command::None;
                    ++openSubmenus;
                    previousSeparator = false;
                    break;
                case EntryKind::SubmenuClose:
                    // The close names the level it closes: a submenu opened at depth 0 is closed
                    // at depth 1.
                    structureOk = structureOk && openSubmenus > 0
                        && entry.depth == openSubmenus;
                    labelOk = labelOk && entry.label == nullptr
                        && entry.command == resultmenu::Command::None;
                    if (openSubmenus > 0) {
                        --openSubmenus;
                    }
                    previousSeparator = false;
                    break;
                default:
                    structureOk = false;
                    break;
                }
            }
            Check(structureOk && openSubmenus == 0, (tag + L".structure").c_str());
            Check(labelOk, (tag + L".labels").c_str());
            Check(depthOk, (tag + L".depth_range").c_str());
            CheckCount(itemIds.size(), countKind(plan, EntryKind::Item),
                (tag + L".item_ids_unique").c_str());

            const int openAt = findCommand(plan, resultmenu::Command::Open);
            const int revealAt = findCommand(plan, resultmenu::Command::Reveal);
            const int systemAt = findCommand(plan, resultmenu::Command::SystemMenu);
            const int terminalAt = findCommand(plan, resultmenu::Command::Terminal);
            const int deleteCurrentAt = findCommand(plan, resultmenu::Command::DeleteCurrent);
            const int deleteOtherAt = findCommand(plan, resultmenu::Command::DeleteOtherCopies);
            const int deleteAllAt = findCommand(plan, resultmenu::Command::DeleteAllCopies);
            const int submenuAt = [&]
            {
                for (std::size_t index = 0; index < plan.size(); ++index) {
                    if (plan[index].kind == EntryKind::Submenu) {
                        return static_cast<int>(index);
                    }
                }
                return -1;
            }();
            Check((openAt >= 0) == in.openPath, (tag + L".open_matches_capability").c_str());
            Check((revealAt >= 0) == in.revealAndSelect,
                (tag + L".reveal_matches_capability").c_str());
            Check((systemAt >= 0) == in.systemContextMenu,
                (tag + L".system_matches_capability").c_str());
            Check((terminalAt >= 0) == in.openTerminalHere,
                (tag + L".terminal_matches_capability").c_str());
            Check((deleteCurrentAt >= 0) == (in.hasDuplicateGroup && in.copyRow),
                (tag + L".delete_current_only_on_a_copy_row").c_str());
            Check((deleteOtherAt >= 0) == (in.hasDuplicateGroup && !in.copyRow),
                (tag + L".delete_other_copies_only_on_a_parent").c_str());
            Check((deleteAllAt >= 0) == (in.hasDuplicateGroup && !in.copyRow),
                (tag + L".delete_all_copies_only_on_a_parent").c_str());
            Check((submenuAt >= 0) == (in.hasDuplicateGroup && !in.copyRow),
                (tag + L".group_submenu_only_on_a_parent").c_str());
            CheckCount(countKind(plan, EntryKind::Submenu),
                (in.hasDuplicateGroup && !in.copyRow) ? 1u : 0u,
                (tag + L".one_submenu").c_str());
            CheckCount(countKind(plan, EntryKind::SubmenuClose),
                (in.hasDuplicateGroup && !in.copyRow) ? 1u : 0u,
                (tag + L".one_close_per_submenu").c_str());
            CheckCount(countKind(plan, EntryKind::Separator),
                ((in.hasDuplicateGroup && (in.openPath || in.revealAndSelect)) ? 1u : 0u)
                + ((appended && trailing) ? 1u : 0u),
                (tag + L".separator_count").c_str());

            int groupStart = -1;
            for (int candidate : { submenuAt, deleteCurrentAt, deleteOtherAt, deleteAllAt }) {
                if (candidate >= 0 && (groupStart < 0 || candidate < groupStart)) {
                    groupStart = candidate;
                }
            }
            const bool orderOk = ordered(openAt, revealAt) && ordered(openAt, groupStart)
                && ordered(revealAt, groupStart) && ordered(groupStart, systemAt)
                && ordered(groupStart, terminalAt) && ordered(systemAt, terminalAt);
            Check(orderOk, (tag + L".order").c_str());
        };

        for (int mask = 0; mask < 64; ++mask) {
            resultmenu::Input in;
            in.openPath = (mask & 1) != 0;
            in.revealAndSelect = (mask & 2) != 0;
            in.hasDuplicateGroup = (mask & 4) != 0;
            in.copyRow = (mask & 8) != 0;
            in.systemContextMenu = (mask & 16) != 0;
            in.openTerminalHere = (mask & 32) != 0;
            verify(resultmenu::BuildResultContextMenu(in), in,
                L"resultmenu.combo" + std::to_wstring(mask));
        }

        {
            const std::vector<resultmenu::Entry> plan = build(true, true, true, false, true, true);
            CheckCount(plan.size(), 10u, L"resultmenu.parent_full.size");
            Check(plan[0].kind == EntryKind::Item
                && plan[0].command == resultmenu::Command::Open && plan[0].depth == 0
                && labelIs(plan, 0, L"打开文件"), L"resultmenu.parent_full.open_first");
            Check(plan[1].kind == EntryKind::Item
                && plan[1].command == resultmenu::Command::Reveal && plan[1].depth == 0
                && labelIs(plan, 1, L"在文件管理器中显示"),
                L"resultmenu.parent_full.reveal_second");
            Check(plan[2].kind == EntryKind::Separator, L"resultmenu.parent_full.separator_after_reveal");
            Check(plan[3].kind == EntryKind::Submenu && plan[3].depth == 0
                && labelIs(plan, 3, L"多文件操作"), L"resultmenu.parent_full.group_submenu");
            Check(plan[4].kind == EntryKind::Item
                && plan[4].command == resultmenu::Command::DeleteOtherCopies && plan[4].depth == 1
                && labelIs(plan, 4, L"删除其他重复"),
                L"resultmenu.parent_full.delete_other_copies");
            Check(plan[5].kind == EntryKind::Item
                && plan[5].command == resultmenu::Command::DeleteAllCopies && plan[5].depth == 1
                && labelIs(plan, 5, L"删除全部（包括当前文件）"),
                L"resultmenu.parent_full.delete_all_copies");
            Check(plan[6].kind == EntryKind::SubmenuClose && plan[6].depth == 1,
                L"resultmenu.parent_full.submenu_close");
            Check(plan[7].kind == EntryKind::Separator, L"resultmenu.parent_full.separator_before_shell");
            Check(plan[8].command == resultmenu::Command::SystemMenu
                && labelIs(plan, 8, L"系统右键菜单…"),
                L"resultmenu.parent_full.system_menu");
            Check(plan[9].command == resultmenu::Command::Terminal
                && labelIs(plan, 9, L"在此处打开终端"),
                L"resultmenu.parent_full.terminal_last");
        }
        {
            const std::vector<resultmenu::Entry> plan = build(true, true, true, true, true, true);
            CheckCount(plan.size(), 7u, L"resultmenu.copy_full.size");
            Check(plan[3].command == resultmenu::Command::DeleteCurrent && plan[3].depth == 0
                && labelIs(plan, 3, L"删除当前文件"),
                L"resultmenu.copy_full.delete_current");
            Check(plan[2].kind == EntryKind::Separator && plan[4].kind == EntryKind::Separator,
                L"resultmenu.copy_full.separators");
        }
        {
            // A similar group is the same group with a different census route.  The verbs, their
            // order and their wording must be identical to the exact-copy group: a person who
            // learned the menu on one kind must not meet a second vocabulary on the other.
            resultmenu::Input input;
            input.openPath = true;
            input.revealAndSelect = true;
            input.hasDuplicateGroup = true;
            input.systemContextMenu = true;
            input.openTerminalHere = true;
            input.kind = insights::duplicates::DuplicateGroupKind::Similar;
            const std::vector<resultmenu::Entry> plan = resultmenu::BuildResultContextMenu(input);
            CheckCount(plan.size(), 10u, L"resultmenu.similar_parent.size");
            Check(labelIs(plan, 3, L"多文件操作"),
                L"resultmenu.similar_parent.group_submenu");
            Check(labelIs(plan, 4, L"删除其他重复"),
                L"resultmenu.similar_parent.delete_other_copies");
            Check(labelIs(plan, 5, L"删除全部（包括当前文件）"),
                L"resultmenu.similar_parent.delete_all_copies");
        }
        {
            const std::vector<resultmenu::Entry> plan = build(false, false, true, false, false, false);
            CheckCount(plan.size(), 4u, L"resultmenu.group_only_parent.size");
            Check(plan[0].kind == EntryKind::Submenu,
                L"resultmenu.group_only_parent.no_leading_separator");
            Check(plan[3].kind == EntryKind::SubmenuClose,
                L"resultmenu.group_only_parent.close_last");
        }
        {
            const std::vector<resultmenu::Entry> plan = build(false, false, true, true, false, false);
            CheckCount(plan.size(), 1u, L"resultmenu.group_only_copy.size");
            Check(plan[0].command == resultmenu::Command::DeleteCurrent,
                L"resultmenu.group_only_copy.single_verb");
        }
        {
            const std::vector<resultmenu::Entry> plan = build(true, false, false, false, true, false);
            CheckCount(plan.size(), 3u, L"resultmenu.open_and_system.size");
            Check(plan[1].kind == EntryKind::Separator,
                L"resultmenu.open_and_system.separator_between");
        }
        {
            const std::vector<resultmenu::Entry> plan = build(false, false, false, false, false, true);
            CheckCount(plan.size(), 1u, L"resultmenu.terminal_only.size");
            Check(plan[0].command == resultmenu::Command::Terminal,
                L"resultmenu.terminal_only.no_leading_separator");
        }
        CheckCount(build(false, false, false, false, false, false).size(), 0u,
            L"resultmenu.empty_input_is_empty");

        // Property run: fixed seed so a failure is reproducible, and every input must satisfy the
        // same invariants as the exhaustive sweep.
        std::mt19937 engine{ 0x5A17A11u };
        std::uniform_int_distribution<int> bit{ 0, 1 };
        for (int iteration = 0; iteration < 512; ++iteration) {
            resultmenu::Input in;
            in.openPath = bit(engine) != 0;
            in.revealAndSelect = bit(engine) != 0;
            in.hasDuplicateGroup = bit(engine) != 0;
            in.copyRow = bit(engine) != 0;
            in.systemContextMenu = bit(engine) != 0;
            in.openTerminalHere = bit(engine) != 0;
            verify(resultmenu::BuildResultContextMenu(in), in,
                L"resultmenu.prop" + std::to_wstring(iteration));
        }
    }
    int RunLogicProbe()
    {
        const ProbeArguments arguments = ParseArguments();
        if (arguments.outPath.empty()) {
            return 2;
        }
        g_out = arguments.outPath;
        Line(L"LOGICPROBE case=" + arguments.caseName);
        auto const run = [&](wchar_t const* name, void (*body)())
        {
            if (arguments.caseName == name) {
                body();
                return true;
            }
            return false;
        };
        bool matched = run(L"breadcrumb", RunBreadcrumb);
        matched = run(L"searchcancel", TestSearchCancellationLogic) || matched;
        matched = run(L"mediatools", RunMediaToolsFolder) || matched;
        matched = run(L"typefilter", TestTypeFilterLogic) || matched;
        matched = run(L"geometry", TestLauncherGeometryLogic) || matched;
        matched = run(L"launcherlayout", TestLauncherLayoutLogic) || matched;
        matched = run(L"spans", TestLauncherSpanLogic) || matched;
        matched = run(L"duplicate", TestDuplicatePresentationLogic) || matched;
        matched = run(L"duplicateactions", RunDuplicateFileActions) || matched;
        matched = run(L"expcache", RunDuplicateExpansionCache) || matched;
        matched = run(L"simcache", RunSimilarGroupCache) || matched;
        matched = run(L"dupcensus", RunDuplicateCensus) || matched;
        matched = run(L"batchpending", RunPendingBatchPolicy) || matched;
        matched = run(L"dpi", TestMonitorDpiLogic) || matched;
        matched = run(L"statusline", TestServiceStatusLine) || matched;
        matched = run(L"appearance", TestAppearanceLogic) || matched;
        matched = run(L"preferences", TestPreferencesLogic) || matched;
        matched = run(L"matches", RunMatches) || matched;
        matched = run(L"docevidence", RunDocumentEvidence) || matched;
        matched = run(L"docpreview", RunDocumentPreview) || matched;
        matched = run(L"info", RunInfo) || matched;
        matched = run(L"pathpresentation", RunPathPresentation) || matched;
        matched = run(L"networkpath", RunNetworkPath) || matched;
        matched = run(L"startup", RunStartupRegistration) || matched;
        matched = run(L"related", RunRelated) || matched;
        matched = run(L"quicklook", RunQuickLook) || matched;
        matched = run(L"quicklook_overlay", RunQuickLookOverlay) || matched;
        matched = run(L"format", RunFormat) || matched;
        matched = run(L"roots", RunRoots) || matched;
        matched = run(L"buffer", RunBuffer) || matched;
        matched = run(L"scope", RunNeighbourScopes) || matched;
        matched = run(L"wire", RunWireCodec) || matched;
        matched = run(L"query", RunQueryPolicy) || matched;
        matched = run(L"workspace", RunWorkspace) || matched;
        matched = run(L"saved", RunSavedSearch) || matched;
        matched = run(L"personal", RunPersonalPlane) || matched;
        matched = run(L"actions", RunActionPanel) || matched;
        matched = run(L"sessions", RunSessionPanel) || matched;
        matched = run(L"details", RunDetails) || matched;
        matched = run(L"nomatch", RunNoMatch) || matched;
        matched = run(L"grouping", RunGrouping) || matched;
        matched = run(L"fileops", RunFileOperations) || matched;
        matched = run(L"history", RunHistory) || matched;
        matched = run(L"hotkey", TestHotkeyLogic) || matched;
        matched = run(L"protocol", RunProtocolContract) || matched;
        matched = run(L"renderpacing", RunRenderPacing) || matched;
        matched = run(L"launchstatus", RunLaunchStatus) || matched;
        matched = run(L"onboarding", RunOnboarding) || matched;
        matched = run(L"indexstats", RunIndexStats) || matched;
        matched = run(L"previewsurface", RunPreviewSurface) || matched;
        matched = run(L"previewcache", RunPreviewCache) || matched;
        matched = run(L"pdfpage", RunPdfPageRender) || matched;
        if (arguments.caseName == L"pdfpagepath") {
            RunPdfPageTiming(arguments.path);
            matched = true;
        }
        matched = run(L"resultdedupe", RunResultDedupe) || matched;
        matched = run(L"searchhighlight", RunSearchMatchHighlight) || matched;
        matched = run(L"marquee", RunMarquee) || matched;
        matched = run(L"launchersession", RunLauncherSession) || matched;
        matched = run(L"prompt", RunAnalysisPrompt) || matched;
        matched = run(L"vlmruntime", RunVlmRuntimeSettings) || matched;
        matched = run(L"modeldownload", RunModelDownload) || matched;
        matched = run(L"modellanes", RunModelLaneSummary) || matched;
        matched = run(L"rownavigation", RunResultRowNavigation) || matched;
        matched = run(L"resultmenu", RunResultContextMenu) || matched;
        if (arguments.caseName == L"all") {
            RunBreadcrumb();
            TestSearchCancellationLogic();
            TestTypeFilterLogic();
            TestLauncherGeometryLogic();
            TestLauncherLayoutLogic();
            TestLauncherSpanLogic();
            TestDuplicatePresentationLogic();
            RunDuplicateFileActions();
            RunDuplicateExpansionCache();
            RunSimilarGroupCache();
            RunDuplicateCensus();
            RunPendingBatchPolicy();
            TestMonitorDpiLogic();
            TestAppearanceLogic();
            TestPreferencesLogic();
            TestServiceStatusLine();
            RunMatches();
            RunDocumentEvidence();
            RunDocumentPreview();
            RunInfo();
            RunPathPresentation();
            RunNetworkPath();
            RunStartupRegistration();
            RunRelated();
            RunQuickLook();
            RunQuickLookOverlay();
            RunFormat();
            RunRoots();
            RunBuffer();
            RunNeighbourScopes();
            RunWireCodec();
            RunQueryPolicy();
            RunWorkspace();
            RunSavedSearch();
            RunPersonalPlane();
            RunActionPanel();
            RunSessionPanel();
            RunDetails();
            RunNoMatch();
            RunGrouping();
            RunFileOperations();
            RunHistory();
            TestHotkeyLogic();
            RunProtocolContract();
            RunRenderPacing();
            RunLaunchStatus();
            RunOnboarding();
            RunIndexStats();
            RunPreviewSurface();
            RunPreviewCache();
            RunPdfPageRender();
            RunResultDedupe();
            RunSearchMatchHighlight();
            RunMarquee();
            RunLauncherSession();
            RunAnalysisPrompt();
            RunVlmRuntimeSettings();
            RunModelDownload();
            RunModelLaneSummary();
            RunResultRowNavigation();
            RunResultContextMenu();
            matched = true;
        }
        if (!matched) {
            Check(false, L"case.unknown", L"case=" + arguments.caseName);
        }
        Line(L"LOGICPROBE_RESULT case=" + arguments.caseName + L" passed="
            + std::to_wstring(g_passed) + L" failed=" + std::to_wstring(g_failed));
        return g_failed == 0u ? 0 : 1;
    }
}
