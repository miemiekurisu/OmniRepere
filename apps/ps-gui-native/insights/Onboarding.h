#pragma once
#include <cstddef>
#include <string_view>

namespace omni::insights
{
    // Daemon-owned preference key.  The value is written only when the person says
    // do not show this again; the card itself is derived from the live root list.
    inline constexpr wchar_t OnboardingSettingKey[] = L"gui.onboarding";
    inline constexpr wchar_t OnboardingDoneValue[] = L"done";

    // A first-run card teaches exactly one action: add a scan root.  Once a root
    // exists the card has nothing left to teach, and the done value is the explicit
    // never-again answer.  Unknown values are treated as not-done so a future value
    // cannot silently hide the guide from a fresh install.
    inline bool IsOnboardingDone(std::wstring_view state) noexcept
    {
        return state == OnboardingDoneValue;
    }

    inline bool ShouldOfferOnboarding(std::wstring_view state, std::size_t rootCount) noexcept
    {
        return rootCount == 0 && !IsOnboardingDone(state);
    }
}
