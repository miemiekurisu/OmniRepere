#pragma once

// How tall the launcher window is allowed to get, and what it does about a requested height.
//
// Everything keeps one fixed window and replaces the list inside it, which is why it never looks
// undecided.  This launcher has two shapes instead of one -- the pill of
// documents/效果图/蓝色流韵中的极简搜索栏.png while the box is empty, and the result card once it
// carries a query -- so it has to resize somewhere, and the question this file answers is exactly
// where.  Answer: at the two shape changes, and nowhere in between.
//
// A streamed answer disagrees with itself about the row count while its batches land, and each of
// those disagreements used to resize the HWND.  On this platform a resize is a synchronous
// SetWindowPos that re-arranges the whole XAML tree, so a three-character query measured 14 height
// changes with 6 direction reversals: the window visibly pumping open and shut, which is what read
// as an unsmooth dropdown.  Growth stays immediate (a card must never hide the rows it already has)
// and folding is deferred behind a settle pause and gated on the answer being final, which makes the
// height monotone for the duration of a typing burst.
//
// The one piece of state is the height the window has already committed to.  It is deliberately not
// stored here or duplicated in the window: it is the height the last resize asked for, so there is
// no second number that can drift away from the rectangle on screen.
//
// Pure arithmetic on purpose, so LogicProbe can drive every rule, bound and off-by-one without a
// window, a dispatcher or a display.
#include <cstdint>

namespace omni::insights
{
    struct LauncherHeightPolicy
    {
        // The pill height, which is also the shape boundary: at or below it the launcher is a pill.
        int idleHeightDp{};
        // Hard ceiling for the card, independent of how many rows a batch happens to carry.
        int maxHeightDp{};
        // A fold smaller than this is the status row appearing or one dp of batch arithmetic, not a
        // change of size, so it must not move the window.
        int refitSlackDp{};
    };

    enum class LauncherHeightAction : std::uint8_t
    {
        // Leave the window exactly where it is.
        None = 0,
        // Move to heightDp now.
        Apply = 1,
        // Fold to the pill now: a change of shape rather than of size, so nothing defers it.
        ApplyIdle = 2,
        // Hold the card and re-decide heightDp once the settle pause has passed.
        Defer = 3,
    };

    struct LauncherHeightDecision
    {
        LauncherHeightAction action{ LauncherHeightAction::None };
        // The height the action refers to, already clamped into the policy range.  For None it is
        // the committed height, which is what the window is staying at.
        int heightDp{};
    };

    // Decide what the launcher does about one requested content height.
    //
    // committedHeightDp is the height the window has already asked for this session; at or below the
    // idle height it means no card is open yet.  finalBatch is whether the answer that produced this
    // request completed: while a generation is still streaming a bigger batch may be on its way, so
    // a fold would be undone by the next one.
    inline LauncherHeightDecision DecideLauncherHeight(LauncherHeightPolicy const& policy,
        int requestedHeightDp, int committedHeightDp, bool finalBatch)
    {
        LauncherHeightDecision decision;
        decision.heightDp = requestedHeightDp;
        // A ceiling at or below the pill height would make every growth a fold, and a negative slack
        // would disable the band, so a malformed policy is repaired rather than trusted.
        const int idle = policy.idleHeightDp > 0 ? policy.idleHeightDp : 1;
        const int ceiling = policy.maxHeightDp < idle ? idle : policy.maxHeightDp;
        const int slack = policy.refitSlackDp > 0 ? policy.refitSlackDp : 0;
        if (decision.heightDp < idle) {
            decision.heightDp = idle;
        }
        else if (decision.heightDp > ceiling) {
            decision.heightDp = ceiling;
        }
        if (decision.heightDp <= idle) {
            decision.action = LauncherHeightAction::ApplyIdle;
            decision.heightDp = idle;
            return decision;
        }
        if (committedHeightDp <= idle) {
            // No card open, so this request opens it; nothing has been committed yet to grow down from.
            decision.action = LauncherHeightAction::Apply;
            return decision;
        }
        if (decision.heightDp >= committedHeightDp) {
            decision.action = LauncherHeightAction::Apply;
            return decision;
        }
        if (committedHeightDp - decision.heightDp <= slack) {
            decision.action = LauncherHeightAction::None;
            decision.heightDp = committedHeightDp;
            return decision;
        }
        if (!finalBatch) {
            decision.action = LauncherHeightAction::None;
            decision.heightDp = committedHeightDp;
            return decision;
        }
        decision.action = LauncherHeightAction::Defer;
        return decision;
    }
}