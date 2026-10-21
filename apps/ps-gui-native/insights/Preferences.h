#pragma once
// Settings shared by Quick Search, Full Search and Settings.  This stays pure logic: the daemon owns
// the stored values, the windows only own presentation, and every stored string is untrusted input.
#include <array>
#include <cstdint>
#include <cstddef>
#include <cwctype>
#include <string>

namespace omni::insights
{
    // A hostile setting is bounded before it is inspected.  Values beyond this are not user choices.
    inline constexpr std::size_t MaxPreferenceSettingChars = 32;

    // gui.duplicate_hover_delay owns the effective behaviour; gui.duplicate_hover_expand is the legacy
    // switch kept as a fallback.  Values are milliseconds, and the UI may only offer bounded choices.
    inline constexpr std::uint32_t DefaultHoverDelayMs = 1000;
    inline constexpr std::uint32_t MinimumHoverDelayMs = 500;
    inline constexpr std::uint32_t MaximumHoverDelayMs = 3000;
    inline constexpr std::array<std::uint32_t, 5> HoverDelayOptions{
        500, 1000, 1500, 2000, 3000,
    };

    inline std::uint32_t HoverDelayOptionIndex(std::uint32_t delayMs)
    {
        for (std::size_t index = 0; index < HoverDelayOptions.size(); ++index) {
            if (HoverDelayOptions[index] >= delayMs) {
                return static_cast<std::uint32_t>(index);
            }
        }
        return static_cast<std::uint32_t>(HoverDelayOptions.size() - 1);
    }

    inline std::uint32_t HoverDelayOptionValue(std::uint32_t index)
    {
        if (index >= HoverDelayOptions.size()) {
            return DefaultHoverDelayMs;
        }
        return HoverDelayOptions[static_cast<std::size_t>(index)];
    }

    inline std::uint32_t HoverDelayFromSetting(
        std::wstring const& delayValue,
        std::wstring const& legacyValue)
    {
        if (delayValue.size() > MaxPreferenceSettingChars
            || legacyValue.size() > MaxPreferenceSettingChars) {
            return DefaultHoverDelayMs;
        }
        if (delayValue.empty()) {
            if (legacyValue.empty()) {
                return DefaultHoverDelayMs;
            }
            return legacyValue == L"1" ? DefaultHoverDelayMs : 0;
        }
        std::wstring normalized;
        normalized.reserve(delayValue.size());
        for (wchar_t const character : delayValue) {
            if (character != L' ') {
                normalized.push_back(static_cast<wchar_t>(std::towlower(character)));
            }
        }
        if (normalized.empty()
            || normalized == L"off" || normalized == L"none" || normalized == L"false") {
            if (normalized.empty()) {
                return legacyValue.empty() || legacyValue == L"1"
                    ? DefaultHoverDelayMs
                    : 0;
            }
            return 0;
        }

        std::uint64_t parsed = 0;
        bool sawDigit = false;
        for (wchar_t const character : normalized) {
            if (character < L'0' || character > L'9') {
                return DefaultHoverDelayMs;
            }
            sawDigit = true;
            parsed = parsed * 10ull + static_cast<std::uint64_t>(character - L'0');
            if (parsed > MaximumHoverDelayMs) {
                return MaximumHoverDelayMs;
            }
        }
        if (!sawDigit) {
            return DefaultHoverDelayMs;
        }
        if (parsed == 0) {
            return 0;
        }
        return parsed < MinimumHoverDelayMs
            ? MinimumHoverDelayMs
            : static_cast<std::uint32_t>(parsed);
    }

    // gui.preview_hover_delay (guide 10.4) owns the hover-triggered refresh of the right column.
    // Unlike the duplicate-expansion delay its "off" value is a first-class choice rather than a
    // legacy fallback: guide 12 forbids hover from starting a full media decode, so a tunable delay
    // -- or none at all -- is the guard, while the keyboard path keeps its own fixed enrich delay.
    inline constexpr std::uint32_t DefaultPreviewHoverDelayMs = 150;
    inline constexpr std::uint32_t MinimumPreviewHoverDelayMs = 100;
    inline constexpr std::uint32_t MaximumPreviewHoverDelayMs = 5000;
    // The picker offers 关闭 plus four bounded delays, so index 0 means "off" and the rest are the
    // table below.  A stored value outside the table still works; only the picker is limited.  The
    // shortest rung exists because a cached 256 px thumbnail costs one pipe round trip and one
    // decode, which is less time than a person spends deciding to hover: a longer wait only makes
    // the right column look broken, and guide 12 forbids hover from starting a full media decode
    // -- which the cache, not the delay, is what actually guarantees.
    inline constexpr std::array<std::uint32_t, 4> PreviewHoverDelayOptions{ 150, 300, 500, 1000 };

    inline std::uint32_t PreviewHoverDelayOptionValue(std::uint32_t index)
    {
        if (index == 0) {
            return 0;
        }
        if (index > PreviewHoverDelayOptions.size()) {
            return DefaultPreviewHoverDelayMs;
        }
        return PreviewHoverDelayOptions[index - 1u];
    }

    // The picker index that best represents a stored delay: off stays off, and a value between two
    // offered choices rounds up, because a shorter hover delay than the user asked for is the
    // failure mode guide 12 actually cares about.
    inline std::uint32_t PreviewHoverDelayOptionIndex(std::uint32_t delayMs)
    {
        if (delayMs == 0) {
            return 0;
        }
        for (std::size_t index = 0; index < PreviewHoverDelayOptions.size(); ++index) {
            if (PreviewHoverDelayOptions[index] >= delayMs) {
                return static_cast<std::uint32_t>(index) + 1u;
            }
        }
        return static_cast<std::uint32_t>(PreviewHoverDelayOptions.size());
    }

    inline std::wstring PreviewHoverDelaySettingValue(std::uint32_t delayMs)
    {
        return delayMs == 0 ? std::wstring{ L"off" } : std::to_wstring(delayMs);
    }

    // Untrusted setting -> effective delay, where 0 means "do not refresh the preview on hover".
    // Mirrors HoverDelayFromSetting's rules (bounded length, spaces ignored, case-insensitive
    // off-words, digits only, saturating parse) with this key's own default and floor.
    inline std::uint32_t PreviewHoverDelayFromSetting(std::wstring const& stored)
    {
        if (stored.size() > MaxPreferenceSettingChars) {
            return DefaultPreviewHoverDelayMs;
        }
        if (stored.empty()) {
            return DefaultPreviewHoverDelayMs;
        }
        std::wstring normalized;
        normalized.reserve(stored.size());
        for (wchar_t const character : stored) {
            if (character != L' ') {
                normalized.push_back(static_cast<wchar_t>(std::towlower(character)));
            }
        }
        if (normalized.empty() || normalized == L"off" || normalized == L"none"
            || normalized == L"false" || normalized == L"no") {
            return normalized.empty() ? DefaultPreviewHoverDelayMs : 0;
        }
        std::uint64_t parsed = 0;
        bool sawDigit = false;
        for (wchar_t const character : normalized) {
            if (character < L'0' || character > L'9') {
                return DefaultPreviewHoverDelayMs;
            }
            sawDigit = true;
            parsed = parsed * 10ull + static_cast<std::uint64_t>(character - L'0');
            if (parsed > MaximumPreviewHoverDelayMs) {
                return MaximumPreviewHoverDelayMs;
            }
        }
        if (!sawDigit || parsed == 0) {
            return sawDigit ? 0 : DefaultPreviewHoverDelayMs;
        }
        return parsed < MinimumPreviewHoverDelayMs
            ? MinimumPreviewHoverDelayMs
            : static_cast<std::uint32_t>(parsed);
    }

    inline bool ToggleFromSetting(std::wstring const& stored, bool fallback)
    {
        if (stored.size() > MaxPreferenceSettingChars) {
            return fallback;
        }
        if (stored == L"1") {
            return true;
        }
        if (stored == L"0") {
            return false;
        }
        return fallback;
    }

    inline bool ReducedMotionFromPreference(std::wstring const& stored)
    {
        return ToggleFromSetting(stored, false);
    }

    inline bool SearchFuzzyFromPreference(std::wstring const& stored)
    {
        return ToggleFromSetting(stored, true);
    }

    inline bool SearchSemanticFromPreference(std::wstring const& stored)
    {
        return ToggleFromSetting(stored, true);
    }

    inline std::wstring ToggleSettingValue(bool enabled)
    {
        return enabled ? L"1" : L"0";
    }
}
