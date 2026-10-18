#pragma once
// doc 29 Appearance / doc 31.6: the theme and the density a person picks, and the numbers those two
// words turn into on screen.
//
// Same contract as the other insights modules: no XAML, no daemon, no window, everything total, and
// every input bounded.  A stored setting is untrusted text here -- it came out of the daemon's
// settings plane and anything could have written it -- so an unknown value answers with the
// documented default instead of an exception, a guess, or a copy of a hostile length.
//
// What the design document asks for, and therefore what this module does:
//   * doc 29 Appearance: System / Light / Dark, a standard and a compact density, and reduced motion.
//   * doc 31.6: the default is to follow the system.  The accent staying reserved for focus, the
//     active result, the current tab and a key match is a rendering rule, so switching a theme here
//     only ever selects one of the platform's own themes -- this module never republishes a colour,
//     and a status never becomes colour-only because a theme changed.
//   * doc 29 density: density buys vertical space, nothing else.  The row template carries explicit
//     font sizes on almost every text element, so an inherited font size would have been a setting
//     that visibly did nothing; the padding a row spends is what density actually moves.
#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>

namespace omni::insights
{
    // A setting is compared, never grown, and the comparison is bounded: longer than this is not a
    // theme name but somebody's buffer, and it answers as unknown without being copied or folded.
    inline constexpr std::size_t MaxAppearanceSettingChars = 32;

    // The wire values.  Lower-case ASCII, one word, the same shape as the other gui.* values.
    inline constexpr wchar_t const* ThemeSystemValue = L"system";
    inline constexpr wchar_t const* ThemeLightValue = L"light";
    inline constexpr wchar_t const* ThemeDarkValue = L"dark";
    inline constexpr wchar_t const* DensityStandardValue = L"standard";
    inline constexpr wchar_t const* DensityCompactValue = L"compact";

    // doc 29 标准/紧凑密度.  Standard is what the list has always measured (the row grid carried
    // 0,7,0,7 in XAML), so switching to standard is not a visible change; compact is a deliberate
    // 3.5x tightening of the same rhythm.  The group header and the Details row have their own
    // baseline because they are shorter elements with their own padding.
    inline constexpr int StandardRowPaddingVertical = 7;
    inline constexpr int CompactRowPaddingVertical = 2;
    inline constexpr int StandardGroupPaddingVertical = 5;
    inline constexpr int CompactGroupPaddingVertical = 2;
    inline constexpr int StandardDetailsPaddingVertical = 4;
    inline constexpr int CompactDetailsPaddingVertical = 1;

    enum class GuiTheme : std::uint8_t
    {
        System,
        Light,
        Dark,
    };

    enum class GuiDensity : std::uint8_t
    {
        Standard,
        Compact,
    };

    // Parse a stored setting.  Case and surrounding ASCII whitespace are ignored; an unset, empty,
    // over-long or unknown value is the documented default (follow the system, standard density).
    GuiTheme ThemeFromSetting(std::wstring const& stored);
    GuiDensity DensityFromSetting(std::wstring const& stored);
    // The third Appearance switch, next to the two it is rendered beside.  Same convention as every
    // other gui.* switch: only an explicit "1" turns motion off.
    bool ReducedMotionFromSetting(std::wstring const& stored);

    // The value to write back, and the word to show.  Display text is never parsed: the combo carries
    // its position, and a rename of a label cannot change a stored setting.
    std::wstring ThemeSettingValue(GuiTheme theme);
    std::wstring DensitySettingValue(GuiDensity density);
    std::wstring ThemeDisplayText(GuiTheme theme);
    std::wstring DensityDisplayText(GuiDensity density);

    // Combo position <-> value.  An index outside the combo is reported as absent rather than clamped,
    // so a control that has not selected anything cannot silently write a theme.
    std::optional<GuiTheme> ThemeFromIndex(int index);
    std::optional<GuiDensity> DensityFromIndex(int index);
    int ThemeIndexOf(GuiTheme theme);
    int DensityIndexOf(GuiDensity density);

    // Density -> the vertical padding of the three bodies a result row can render.  Only one body of
    // a row is visible at a time, and each keeps its own baseline.
    int RowPaddingVerticalFor(GuiDensity density);
    int GroupPaddingVerticalFor(GuiDensity density);
    int DetailsPaddingVerticalFor(GuiDensity density);
}
