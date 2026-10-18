#pragma once

// How long a paint may wait when a streamed answer sends more than one frame.
//
// A keystroke answers twice -- a provisional batch and a final frame -- and painting a frame the
// next one supersedes is work nobody ever sees, so renders are spaced.  Spacing is a latency trade,
// and the launcher already paid for the wrong side of it once: a parked render re-armed the whole
// spacing window from the moment it was parked, so the final frame of a keystroke waited up to two
// windows, and the last thing worth feeling is the box lagging behind the keyboard.
//
// So a park runs out the window that is already open instead of opening a new one, which is the
// arithmetic here: given how long ago the last render ran, how much of the window is left.  Zero
// means paint now.  The one-millisecond guard exists because DispatcherQueueTimer rounds: a timer
// that fires a fraction before the window closes would be told to wait again rather than paint,
// which is exactly the second window this file exists to prevent.
//
// Pure arithmetic on purpose, so LogicProbe can drive every bound and off-by-one without a window,
// a dispatcher or a clock.
#include <algorithm>
#include <limits>

namespace omni::insights
{
    // sinceRenderMs counts whole milliseconds since the last render ran.  A negative reading means
    // the clock went backwards and is answered like a window that has already closed, because the
    // only safe reaction to a clock that jumped is to paint.
    inline int RemainingPacingDelayMs(long long sinceRenderMs, int windowMs)
    {
        if (windowMs <= 0 || sinceRenderMs < 0 || sinceRenderMs >= windowMs) {
            return 0;
        }
        const long long remaining = static_cast<long long>(windowMs) - sinceRenderMs + 1;
        return static_cast<int>(std::min<long long>(remaining,
            std::numeric_limits<int>::max()));
    }
}