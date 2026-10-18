#pragma once

// Whether a modifier is held at the moment a keystroke is handled.
//
// Two sources look obvious and both are wrong here.  CoreVirtualKeyStates, read through
// InputKeyboardSource::GetKeyStateForCurrentThread, is a two-bit mask out of the Win32 GetKeyState
// word -- bit 0 the toggle (Locked) bit, bit 1 the down bit -- and it is the keyboard state of the
// calling thread's message queue.  Windows keeps a toggle state for Shift on a Chinese-IME desktop,
// where Shift switches between 中 and 文, so an idle keyboard measures GetKeyState(VK_SHIFT) ==
// 0x0001 with GetAsyncKeyState(VK_SHIFT) == 0x0000: comparing that mask against None reads an
// unpressed Shift as pressed.  Measured in the launcher itself, the projected state still reported
// Shift as down with no key held and no owner window activation, so the thread state cannot decide
// a direction at all.
//
// GetAsyncKeyState reports the hardware state of the interactive desktop instead, has no toggle bit,
// and returns a SHORT whose bit 15 alone means held.  Callers narrow to 16 bits first because the
// SHORT sign-extends.  Shift is the flag that steps the type tabs backwards, so a wrong answer here
// reversed the whole tab cycle: 全部 -> 其他 -> 音频 instead of 全部 -> 文档 -> 图片.
//
// The mask is a plain uint16 operation so LogicProbe can drive it without a window or an apartment.
#include <cstdint>

namespace omni::insights
{
    // The held bit of a GetAsyncKeyState result.
    inline constexpr std::uint16_t AsyncKeyStateHeld = 0x8000u;

    inline bool IsAsyncKeyStateHeld(std::uint16_t asyncKeyState)
    {
        return (asyncKeyState & AsyncKeyStateHeld) != 0u;
    }
}