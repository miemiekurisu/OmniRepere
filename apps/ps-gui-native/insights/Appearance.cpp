#include "pch.h"
#include "insights/Appearance.h"

namespace omni::insights
{
    namespace
    {
        // An ASCII-only fold on purpose.  The legal values are ASCII words, and a locale-aware case
        // fold would let the same stored bytes mean a different theme on two machines -- the exact
        // cross-platform divergence the repository rules refuse to accept.
        bool AppearanceSpace(wchar_t character)
        {
            return character == L' ' || character == L'\t' || character == L'\r'
                || character == L'\n' || character == L'\v' || character == L'\f';
        }

        std::wstring NormalizeAppearance(std::wstring const& stored)
        {
            // An over-long value is not a theme name.  Returning early also keeps the reserve below
            // bounded, so no caller can make this fold allocate on their own length.
            if (stored.empty() || stored.size() > MaxAppearanceSettingChars) {
                return std::wstring{};
            }
            std::size_t begin = 0;
            std::size_t end = stored.size();
            while (begin < end && AppearanceSpace(stored[begin])) {
                begin += 1;
            }
            while (end > begin && AppearanceSpace(stored[end - 1])) {
                end -= 1;
            }
            std::wstring value;
            value.reserve(end - begin);
            for (std::size_t index = begin; index < end; ++index) {
                wchar_t const character = stored[index];
                value.push_back(character >= L'A' && character <= L'Z'
                    ? static_cast<wchar_t>(character + (L'a' - L'A'))
                    : character);
            }
            return value;
        }
    }

    GuiTheme ThemeFromSetting(std::wstring const& stored)
    {
        const std::wstring value = NormalizeAppearance(stored);
        if (value == ThemeLightValue) {
            return GuiTheme::Light;
        }
        if (value == ThemeDarkValue) {
            return GuiTheme::Dark;
        }
        // doc 31.6: following the system is the default, so an unset key, a blank value and a word
        // that is not a theme all answer here instead of guessing light or dark.
        return GuiTheme::System;
    }

    GuiDensity DensityFromSetting(std::wstring const& stored)
    {
        const std::wstring value = NormalizeAppearance(stored);
        if (value == DensityCompactValue) {
            return GuiDensity::Compact;
        }
        // doc 29: standard is the default.  A stray value has no business tightening the list.
        return GuiDensity::Standard;
    }

    bool ReducedMotionFromSetting(std::wstring const& stored)
    {
        return stored == L"1";
    }

    std::wstring ThemeSettingValue(GuiTheme theme)
    {
        switch (theme) {
            case GuiTheme::Light: {
                return std::wstring{ ThemeLightValue };
            }
            case GuiTheme::Dark: {
                return std::wstring{ ThemeDarkValue };
            }
            case GuiTheme::System:
            default: {
                return std::wstring{ ThemeSystemValue };
            }
        }
    }

    std::wstring DensitySettingValue(GuiDensity density)
    {
        switch (density) {
            case GuiDensity::Compact: {
                return std::wstring{ DensityCompactValue };
            }
            case GuiDensity::Standard:
            default: {
                return std::wstring{ DensityStandardValue };
            }
        }
    }

    std::wstring ThemeDisplayText(GuiTheme theme)
    {
        switch (theme) {
            case GuiTheme::Light: {
                return std::wstring{ L"浅色" };
            }
            case GuiTheme::Dark: {
                return std::wstring{ L"深色" };
            }
            case GuiTheme::System:
            default: {
                return std::wstring{ L"跟随系统" };
            }
        }
    }

    std::wstring DensityDisplayText(GuiDensity density)
    {
        switch (density) {
            case GuiDensity::Compact: {
                return std::wstring{ L"紧凑" };
            }
            case GuiDensity::Standard:
            default: {
                return std::wstring{ L"标准" };
            }
        }
    }

    std::optional<GuiTheme> ThemeFromIndex(int index)
    {
        switch (index) {
            case 0: {
                return GuiTheme::System;
            }
            case 1: {
                return GuiTheme::Light;
            }
            case 2: {
                return GuiTheme::Dark;
            }
            default: {
                return std::nullopt;
            }
        }
    }

    std::optional<GuiDensity> DensityFromIndex(int index)
    {
        switch (index) {
            case 0: {
                return GuiDensity::Standard;
            }
            case 1: {
                return GuiDensity::Compact;
            }
            default: {
                return std::nullopt;
            }
        }
    }

    int ThemeIndexOf(GuiTheme theme)
    {
        switch (theme) {
            case GuiTheme::Light: {
                return 1;
            }
            case GuiTheme::Dark: {
                return 2;
            }
            case GuiTheme::System:
            default: {
                return 0;
            }
        }
    }

    int DensityIndexOf(GuiDensity density)
    {
        return density == GuiDensity::Compact ? 1 : 0;
    }

    int RowPaddingVerticalFor(GuiDensity density)
    {
        return density == GuiDensity::Compact
            ? CompactRowPaddingVertical : StandardRowPaddingVertical;
    }

    int GroupPaddingVerticalFor(GuiDensity density)
    {
        return density == GuiDensity::Compact
            ? CompactGroupPaddingVertical : StandardGroupPaddingVertical;
    }

    int DetailsPaddingVerticalFor(GuiDensity density)
    {
        return density == GuiDensity::Compact
            ? CompactDetailsPaddingVertical : StandardDetailsPaddingVertical;
    }
}
