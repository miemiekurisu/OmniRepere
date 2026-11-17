#pragma once
// KI-2026-11-14-02 pending edge: a batch duplicate verb clicked while the group census is still
// on the wire is remembered and completed when the answer lands.  If the answer never lands -- a
// daemon that stops answering, a dropped frame, a worker that exits -- the remembered click would
// leave the status line at "正在展开重复组" for the rest of the session.  The wait therefore has a
// wall-clock bound, and expiry cancels the click without touching a single file.
//
// This header owns the arithmetic so the window holds no policy: the deadline is a pure function
// of the instant the verb was armed, and the rollback is a pure predicate over the pin owner.
// Everything here is total -- no clock is read, no state is stored, no allocation is made.
#include <chrono>
#include <cstdint>

namespace omni::insights::duplicates
{
    // Long enough for one ExpandContentGroup round trip on a loaded daemon and short enough that
    // an answer that never arrives is reported while the person still remembers the click.
    inline constexpr int kPendingBatchExpansionTimeoutMs = 5000;
    // A corrupt frame or a retry loop must not be able to arm a wait that outlives the session.
    inline constexpr int kPendingBatchExpansionTimeoutMaxMs = 60000;

    // Clamps a requested wait into [0, kPendingBatchExpansionTimeoutMaxMs].  Zero is legal and
    // means "expired at the arming instant"; a negative request collapses to zero instead of
    // wrapping into a very long wait.
    inline std::chrono::milliseconds ClampPendingBatchTimeout(int requestedMs)
    {
        if (requestedMs <= 0) {
            return std::chrono::milliseconds{ 0 };
        }
        if (requestedMs >= kPendingBatchExpansionTimeoutMaxMs) {
            return std::chrono::milliseconds{ kPendingBatchExpansionTimeoutMaxMs };
        }
        return std::chrono::milliseconds{ requestedMs };
    }

    struct PendingBatchDeadline
    {
        std::chrono::steady_clock::time_point issuedAt{};
        std::chrono::milliseconds timeout{ 0 };
    };

    // Arms a deadline for a verb issued at `issuedAt`.  The timeout is clamped here, so no caller
    // can smuggle an unbounded wait through this function.
    inline PendingBatchDeadline ArmPendingBatchDeadline(
        std::chrono::steady_clock::time_point issuedAt,
        int timeoutMs = kPendingBatchExpansionTimeoutMs)
    {
        return PendingBatchDeadline{ issuedAt, ClampPendingBatchTimeout(timeoutMs) };
    }

    inline std::chrono::steady_clock::time_point PendingBatchExpiry(
        PendingBatchDeadline const& deadline)
    {
        return deadline.issuedAt + deadline.timeout;
    }

    // True at the deadline and after it: a timer that fires exactly on the deadline has waited the
    // whole interval it promised.  Strictly-before is the only "still waiting" answer.
    inline bool PendingBatchExpired(std::chrono::steady_clock::time_point now,
        PendingBatchDeadline const& deadline)
    {
        return now >= PendingBatchExpiry(deadline);
    }

    // How long a single-shot timer should wait after a fire that arrived early.  Always at least
    // one millisecond, so re-arming can never spin a zero-interval timer.
    inline std::chrono::milliseconds PendingBatchRemaining(std::chrono::steady_clock::time_point now,
        PendingBatchDeadline const& deadline)
    {
        const auto expiry = PendingBatchExpiry(deadline);
        if (now >= expiry) {
            return std::chrono::milliseconds{ 1 };
        }
        return std::chrono::duration_cast<std::chrono::milliseconds>(expiry - now)
            + std::chrono::milliseconds{ 1 };
    }

    // A pin is released on cancellation only when this verb set it and it is still the pin in
    // force.  A group the person pinned by hand, or one a newer verb now owns, keeps its state.
    inline bool ShouldRollbackPendingPin(bool pinnedByPending, std::int64_t pendingObjectId,
        std::int64_t pinnedObjectId)
    {
        return pinnedByPending && pendingObjectId != 0 && pendingObjectId == pinnedObjectId;
    }

    // Guide 10.1: focus loss hides the compact launcher.  Three things hold the window and must
    // keep it: a menu this window opened (its activation arrives after the pump returns), a
    // remembered batch verb whose census is still on the wire (hiding clears the query, which
    // advances candidateGeneration and discards the answer), and the modal confirmation this
    // window owns (hiding the owner would take the dialog with it).  A hidden window has nothing
    // left to hide.
    inline bool ShouldHideLauncherOnFocusLoss(bool hideEnabled, bool expandedBrowse,
        bool windowVisible, bool ownMenuInFlight, bool systemMenuTracking,
        bool pendingBatchVerb, bool confirmationInFlight)
    {
        return hideEnabled && !expandedBrowse && windowVisible && !ownMenuInFlight
            && !systemMenuTracking && !pendingBatchVerb && !confirmationInFlight;
    }
}
