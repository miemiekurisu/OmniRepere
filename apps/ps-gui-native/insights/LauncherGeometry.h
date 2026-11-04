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
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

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

    // Whether this frame is the settled answer a tab click started.  The click's own paint is a
    // provisional batch, so the fold it owes can only be committed by the final batch of the
    // generation the click dispatched.  A click therefore arms a generation number and this
    // predicate names the one frame allowed to spend it: a superseded click can never borrow the
    // marker because the numbers must match, and 0 is the "no click" sentinel, so a session that
    // never clicked can never match either.  A provisional frame never qualifies, whatever the
    // marker says, because folding behind a batch that is still streaming would be undone by the
    // next one.
    inline bool LauncherFoldBatchIsSettled(bool finalBatch, std::uint64_t batchGeneration,
        std::uint64_t settledGeneration)
    {
        return finalBatch && settledGeneration != 0 && batchGeneration == settledGeneration;
    }

    // Whether this frame is allowed to spend a tab click's settled marker at all.  The predicate
    // above answers "is this the generation the click started"; this one answers "is this frame the
    // whole answer for that generation".  A page turn is more of the same answer and a provisional
    // projection painted ahead of the daemon request is not the answer at all, so neither may take
    // the marker: if they did, the real final batch would lose the fold the click is owed and the
    // card would instead wait out the settle pause like an ordinary keystroke.
    inline bool LauncherFoldFrameMaySpendMarker(bool finalBatch, bool pageExtension)
    {
        return finalBatch && !pageExtension;
    }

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

    // ---------------------------------------------------------------------
    // What a zero-row batch means.
    //
    // A batch that is empty is one of two very different things, and they get opposite geometry.
    // An empty query is the pill: nothing was asked, so nothing is owed.  An empty *answer* for a
    // question that was asked is an answer with nothing in it, and it is presented as such -- one
    // message row under the tabs, settled.
    //
    // A zero-row batch that is neither is the answer still arriving.  The lexical leg streams, the
    // semantic leg refines behind it, and the first frame of either can legitimately carry no rows.
    // Treating that frame as "nothing found" folded the card onto the search box and grew it back a
    // frame later; measured on a tab walk it read 554 -> 70 -> 554 dp, and each fold is a
    // synchronous SetWindowPos plus a full-window SetWindowRgn.  The card therefore holds the body
    // it already owns until a batch actually replaces it.
    //
    // Pure predicate so LogicProbe can drive all eight combinations without a window.
    inline bool LauncherAnswerStillArriving(bool blankQuery, int realRows, bool noMatchVisible)
    {
        return !blankQuery && realRows <= 0 && !noMatchVisible;
    }

    // The body to keep while that answer is in flight: whatever the committed window can still
    // afford after the bands that are already on screen, never below one row and never above the
    // ceiling the caller just clamped to.  Windows are at most a few thousand dp, so the widening
    // only exists to keep the subtraction signed-correct for malformed input.
    inline int LauncherHeldBodyDp(int committedHeightDp, int chromeHeightDp, int minBodyDp,
        int maxBodyDp)
    {
        const long long available = static_cast<long long>(committedHeightDp)
            - static_cast<long long>(chromeHeightDp);
        long long body = available < static_cast<long long>(minBodyDp)
            ? static_cast<long long>(minBodyDp) : available;
        if (body > static_cast<long long>(maxBodyDp)) {
            body = static_cast<long long>(maxBodyDp);
        }
        if (body < 0) {
            body = 0;
        }
        return static_cast<int>(body);
    }

    // ---------------------------------------------------------------------
    // Where a fold lands: on screen now, or behind the geometry merge.
    //
    // Every commit is a synchronous SetWindowPos plus a full-window SetWindowRgn, so a fold that
    // arrives inside a burst of input waits out GeometryHoldMs instead of paying that cost per
    // frame.  The question is therefore not "is this fold big" but "is this request settled", and
    // that is a property of intent rather than of the numbers: a tab click, an animation, a shape
    // change and a withdrawn preview demand are all settled and none of them may queue.  Growth
    // that lands while the reveal ramp is running is settled for the same reason -- the window is
    // already being resized, and re-arming a merge timer would freeze it mid-open.
    //
    // Kept out of the window class so LogicProbe can drive every combination of the flags.
    enum class LauncherFoldDisposition : std::uint8_t
    {
        Park = 0,
        Commit = 1,
    };

    struct LauncherFoldInputs
    {
        // The caller is settled input (an explicit tab click) rather than a keystroke still arriving.
        bool immediate{};
        // The height change is an animation the window is already driving.
        bool animate{};
        // Entering or leaving the pill, which the design authority mandates immediately.
        bool shapeChange{};
        bool growing{};
        bool revealRunning{};
        // A preview column whose demand the user has just withdrawn.
        bool releasingPreviewBody{};
        // The parked fold itself being committed: parking it again would drop it on the floor.
        bool flushingParkedHeight{};
        // Without a timer there is nothing to park behind, so the fold has nowhere to wait.
        bool haveHoldTimer{};
    };

    inline LauncherFoldDisposition DecideLauncherFold(LauncherFoldInputs const& inputs)
    {
        const bool settled = inputs.immediate || inputs.animate || inputs.shapeChange
            || inputs.releasingPreviewBody || inputs.flushingParkedHeight
            || (inputs.growing && inputs.revealRunning) || !inputs.haveHoldTimer;
        return settled ? LauncherFoldDisposition::Commit : LauncherFoldDisposition::Park;
    }

    // ---------------------------------------------------------------------
    // The silhouette as run-length spans.
    //
    // The launcher silhouette is a 1-bit window region, so getting its curves right is the
    // difference between an edge that reads as clean and one that reads as a staircase, and the
    // number of boxes decides how long the window manager spends accepting it.
    //
    // CreateRoundRectRgn is not usable for this.  Measured on this machine its two arcs are
    // neither mirror images nor the radius they were asked for: the lower cap sat two rows below
    // the mirror of the upper one, and the arc came in about 1.5 px inside the radius a pill of
    // that height implies, which puts the cut straight through the antialiased arc XAML draws.
    //
    // So the boundary is computed from the definition instead: a rounded rectangle is a rect
    // whose four corners are quarter discs of radius r about four corner centres.  A pixel row is
    // kept where its centre lies inside that curve, evaluated from one shared expression on both
    // sides, which makes the shape mirror-symmetric top to bottom and left to right by
    // construction and provably concentric with the arc XAML draws.  A capsule is the case
    // r = height / 2, so the pill and the card are one function with different radii and cannot
    // drift apart.  Bounded work: one pass over the client rows.
    //
    // Adjacent rows with the same two edges are emitted as ONE span rather than one box per row:
    // a rounded rectangle only changes its edges inside the two caps, so a 736 px card is about a
    // hundred boxes instead of 728.  That is the shape GDI keeps internally anyway, and
    // SetWindowRgn cost is proportional to the box count.  The merge compares the RAW row edges
    // and stores the OFFSET ones, so the two numbers are never confused -- comparing the stored
    // box against the unshifted row can only ever fail, which is the bug this spelling rules out.
    //
    // The span is a plain four-int box rather than a Windows RECT so this stays free of the
    // window headers, exactly like the height policy above: LogicProbe drives it without a window,
    // a dispatcher or a display.
    struct LauncherSpan
    {
        int left{};
        int top{};
        int right{};
        int bottom{};
    };

    // Longest client edge Windows can present (WMMAXSCREEN) and the most boxes one shape may ask
    // for.  Both are refusals, not growth points: past either the caller keeps the previous
    // silhouette instead of paying for a shape the window manager would reject anyway.
    inline constexpr int MaxLauncherSpanEdgePx = 16384;
    inline constexpr std::size_t MaxLauncherSpans = 8192;

    // Append the rounded rectangle of `width` x `height` at (offsetX, offsetY), corner `radius`,
    // to `spans`.  Spans arrive in scan order and never overlap, which is what lets the caller
    // hand them to one region call without a union.  Refuses a degenerate or oversized rectangle,
    // a negative offset and a full buffer, appending nothing in each case.
    inline void AppendRoundedLauncherSpans(int width, int height, int radius, int offsetX,
        int offsetY, std::vector<LauncherSpan>& spans)
    {
        if (width <= 0 || height <= 0 || width > MaxLauncherSpanEdgePx
            || height > MaxLauncherSpanEdgePx || offsetX < 0 || offsetY < 0
            || spans.size() >= MaxLauncherSpans) {
            return;
        }
        int r = radius > 0 ? radius : 0;
        const int half = width < height ? width : height;
        if (r > half / 2) {
            r = half / 2;
        }
        if (r == 0) {
            spans.push_back(LauncherSpan{ offsetX, offsetY, offsetX + width, offsetY + height });
            return;
        }
        const double radiusD = static_cast<double>(r);
        const double radiusSquared = radiusD * radiusD;
        const double band = static_cast<double>(height) - 2.0 * radiusD;
        LauncherSpan pending{};
        // The edges as the row computed them, which is what decides whether the run continues.
        int runLeft = 0;
        int runRight = 0;
        bool holding = false;
        for (int y = 0; y < height; ++y) {
            const double centre = y + 0.5;
            // How far this row's centre sits outside the band where the two caps stop
            // overlapping.  Zero inside that band, so a straight body stays full width and
            // neither cap can shift relative to the other.
            const double outside = centre < radiusD ? radiusD - centre
                : (centre > radiusD + band ? centre - radiusD - band : 0.0);
            const double inside = radiusSquared - outside * outside;
            const double edge = inside > 0.0 ? radiusD - std::sqrt(inside) : radiusD;
            // Centre-of-pixel inclusion, from one shared expression on both sides.
            int left = static_cast<int>(std::ceil(edge - 0.5));
            int right = static_cast<int>(std::floor(static_cast<double>(width) - edge - 0.5)) + 1;
            left = left < 0 ? 0 : (left > width ? width : left);
            right = right < left ? left : (right > width ? width : right);
            if (holding && right > left && left == runLeft && right == runRight) {
                pending.bottom = offsetY + y + 1;
                continue;
            }
            if (holding) {
                spans.push_back(pending);
                holding = false;
            }
            if (right <= left || spans.size() >= MaxLauncherSpans) {
                continue;
            }
            pending = LauncherSpan{ offsetX + left, offsetY + y, offsetX + right, offsetY + y + 1 };
            runLeft = left;
            runRight = right;
            holding = true;
        }
        if (holding && spans.size() < MaxLauncherSpans) {
            spans.push_back(pending);
        }
    }
}
