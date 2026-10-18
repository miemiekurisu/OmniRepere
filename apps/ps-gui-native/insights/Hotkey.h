#pragma once

#include <string>
#include <cstdint>
#include <cwctype>

namespace omni::insights
{
    inline constexpr wchar_t const* DefaultHotkey = L"alt+2";
    inline constexpr std::size_t MaxHotkeyTextLength = 64;

    struct HotkeyChord
    {
        bool control{};
        bool alt{};
        bool shift{};
        bool windows{};
        std::uint32_t virtualKey{};
    };

    inline bool operator==(HotkeyChord const& left, HotkeyChord const& right) noexcept
    {
        return left.control == right.control && left.alt == right.alt
            && left.shift == right.shift && left.windows == right.windows
            && left.virtualKey == right.virtualKey;
    }

    inline std::uint32_t HotkeyModifiersToWin32(HotkeyChord const& chord) noexcept
    {
        std::uint32_t modifiers{};
        if (chord.control) {
            modifiers |= MOD_CONTROL;
        }
        if (chord.alt) {
            modifiers |= MOD_ALT;
        }
        if (chord.shift) {
            modifiers |= MOD_SHIFT;
        }
        if (chord.windows) {
            modifiers |= MOD_WIN;
        }
        return modifiers;
    }

    inline bool ParseVirtualKey(std::wstring const& key, std::uint32_t& virtualKey)
    {
        virtualKey = 0;
        if (key.size() == 1 && key[0] >= L'a' && key[0] <= L'z') {
            virtualKey = static_cast<std::uint32_t>(L'A' + key[0] - L'a');
            return true;
        }
        if (key.size() == 1 && key[0] >= L'0' && key[0] <= L'9') {
            virtualKey = static_cast<std::uint32_t>(key[0]);
            return true;
        }
        if (key == L"space") {
            virtualKey = VK_SPACE;
            return true;
        }
        if (key.size() >= 2 && key[0] == L'f') {
            std::uint32_t functionNumber = 0;
            for (std::size_t index = 1; index < key.size(); ++index) {
                if (key[index] < L'0' || key[index] > L'9' || functionNumber > 2
                    || (index > 1 && functionNumber == 0)) {
                    return false;
                }
                functionNumber = functionNumber * 10 + static_cast<std::uint32_t>(key[index] - L'0');
                if (functionNumber > 24) {
                    return false;
                }
            }
            if (functionNumber >= 1) {
                virtualKey = VK_F1 + functionNumber - 1;
                return true;
            }
        }
        return false;
    }

    inline bool ParseHotkeyChord(std::wstring const& text, HotkeyChord& chord)
    {
        chord = HotkeyChord{};
        if (text.size() > MaxHotkeyTextLength) {
            return false;
        }

        std::wstring normalized;
        normalized.reserve(text.size());
        for (wchar_t const character : text) {
            if (character != L' ') {
                normalized.push_back(static_cast<wchar_t>(std::towlower(character)));
            }
        }

        std::size_t begin = 0;
        for (;;) {
            std::size_t end = normalized.find(L'+', begin);
            std::wstring const token = normalized.substr(begin,
                end == std::wstring::npos ? normalized.size() - begin : end - begin);
            const bool isFinalToken = end == std::wstring::npos;
            if (!isFinalToken) {
                if (token == L"ctrl" && !chord.control) {
                    chord.control = true;
                }
                else if (token == L"alt" && !chord.alt) {
                    chord.alt = true;
                }
                else if (token == L"shift" && !chord.shift) {
                    chord.shift = true;
                }
                else if (token == L"win" && !chord.windows) {
                    chord.windows = true;
                }
                else {
                    return false;
                }
                begin = end + 1;
                continue;
            }
            if (!chord.control && !chord.alt && !chord.shift && !chord.windows) {
                return false;
            }
            return ParseVirtualKey(token, chord.virtualKey);
        }
    }

    inline std::wstring FormatHotkeyChord(HotkeyChord const& chord)
    {
        std::wstring display;
        auto appendToken = [&display](std::wstring const& token)
        {
            if (!display.empty()) {
                display += L"+";
            }
            display += token;
        };
        if (chord.control) {
            appendToken(L"ctrl");
        }
        if (chord.alt) {
            appendToken(L"alt");
        }
        if (chord.shift) {
            appendToken(L"shift");
        }
        if (chord.windows) {
            appendToken(L"win");
        }

        std::uint32_t const virtualKey = chord.virtualKey;
        if (virtualKey >= L'A' && virtualKey <= L'Z') {
            appendToken(std::wstring{ static_cast<wchar_t>(virtualKey - L'A' + L'a') });
        }
        else if (virtualKey >= L'0' && virtualKey <= L'9') {
            appendToken(std::wstring{ static_cast<wchar_t>(virtualKey) });
        }
        else if (virtualKey == VK_SPACE) {
            appendToken(L"space");
        }
        else if (virtualKey >= VK_F1 && virtualKey <= VK_F24) {
            appendToken(L"f" + std::to_wstring(virtualKey - VK_F1 + 1));
        }
        return display;
    }

    inline std::wstring FormatHotkeyText(std::wstring const& text)
    {
        HotkeyChord chord{};
        if (!ParseHotkeyChord(text, chord)) {
            return {};
        }
        return FormatHotkeyChord(chord);
    }
}
