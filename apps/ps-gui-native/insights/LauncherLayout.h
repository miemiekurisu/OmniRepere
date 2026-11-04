#pragma once

// The launcher bounding box, its silhouette, and the two columns inside it.
//
// Guide v1.4.2 section 3.2 is the size authority and section 3.1 is the anchor authority, so this
// file is where those two become numbers.  It replaced a table that had been measured off a mockup
// that no longer exists, which is why the pill used to be 49 dp wide-cropped inside a 788 dp card:
// the window rectangle and the pill were two different rectangles, and every shape change moved
// both.  Here they are one rectangle.  Three consequences carry the whole appearance:
//
//   * width does not depend on the shape, so showing or hiding the card cannot slide the pill;
//   * the pill is flush with the bounding box, so there is no band of window left over around it,
//     which is what read as a thick white outer frame;
//   * the silhouette is one description used by both the region and the test, so the cut and the
//     paint cannot drift apart.
//
// The surface carries no per-pixel alpha on this platform (measured: an alpha-zero root still
// composites every client pixel opaquely, and neither the DWM blur region nor an extended frame
// into the client area changes that), so the silhouette is realised as a 1-bit window region and
// the wedges outside it are the desktop's, not the application's.
//
// Pure arithmetic on purpose, so LogicProbe can drive every rule, bound and off-by-one without a
// window, a dispatcher or a display.
#include <cstdint>

namespace omni::insights::launcher
{
    // Guide 3.2 "search box height 54-58 dp".  The pill is a full stadium, so the radius is half.
    inline constexpr int kPillHeightDp = 56;
    inline constexpr int kPillRadiusDp = 28;
    // Guide 3.2 "compact search width 720-760 dp".
    inline constexpr int kCompactWidthDp = 740;
    // Guide 3.2 "overall width with preview on 1050-1180 dp", capped by the work area.
    inline constexpr int kPreviewWidthDp = 1120;
    // Below this the tab row and the preview switch stop fitting; only a narrow work area forces it.
    inline constexpr int kMinWidthDp = 420;
    // 02_results_preview_off.png keeps the card a separate surface below the pill; guide 3.3 calls
    // for a minimal division rather than a container, so the gap is a slit and not a card inset.
    inline constexpr int kSlitDp = 6;
    inline constexpr int kCardRadiusDp = 12;
    inline constexpr int kCardPaddingXDp = 8;
    inline constexpr int kCardPaddingTopDp = 6;
    inline constexpr int kCardPaddingBottomDp = 8;
    // Guide 3.2 "tab row 30-40 dp".
    inline constexpr int kTabRowHeightDp = 36;
    // Guide 3.2 "result row 58-62 dp", two lines of ink plus the file-type icon.
    inline constexpr int kResultRowHeightDp = 60;
    inline constexpr int kCompactRowHeightDp = 46;
    // Guide 3.2 "about 7-8 visible results"; the rest scrolls.
    inline constexpr int kVisibleRows = 7;
    // Guide 2.6 S4: "open full search" is this same surface with more rows and a larger scroll
    // capacity -- a viewport change, explicitly not a second window, so extra rows are the only
    // difference between the two browsing modes.
    inline constexpr int kExpandedVisibleRows = 16;
    // A dp height past this can only come from arithmetic that went wrong, not from a monitor.
    inline constexpr int kMaxSurfaceHeightDp = 4096;
    // Guide 2.4.3: a confirmed-empty answer is still a panel, and its height is "one message row".
    inline constexpr int kEmptyRowHeightDp = 52;
    // Guide 3.2 "preview minimum usable width 300-340 dp".
    inline constexpr int kPreviewColumnMinDp = 320;
    // Guide 3.1 "about 20-25 percent down from the top of the work area".
    inline constexpr int kAnchorOffsetPercent = 22;
    // Guide 6.1 fixes the order of the inspector column and leaves the preview box as the only
    // region of it with slack, so the box has a floor below which it stops being worth opening and
    // a ceiling past which it stops being a preview and becomes a document viewer.  The card -- not
    // the box -- is what gives when the two disagree: 03_results_preview_on.png shows the snippet
    // and 文件信息 in one card, which is only true once the card is tall enough to hold both.
    // The ceiling is mock 03's proportion rather than 260 chosen for its own sake: there the box is
    // about 30 percent of the card width, which is close to 340 dp of a 1120 dp surface.
    inline constexpr int kPreviewBoxMinDp = 120;
    inline constexpr int kPreviewBoxMaxDp = 340;
    // Guide 7.1/7.2 and 05_exact_duplicates_expanded.png: an expanded copy is a row of its own, so
    // the indent is measured on the mock rather than invented.  At a row pitch of 71 px for a 60 dp
    // row (1.183 px/dp) the child icon starts 50 px right of the parent icon -- exactly one icon
    // column -- and the vertical connector sits 15 px left of the content box, which is left of the
    // centre of the parent icon (the icon is centred inside its 44 dp column, so it starts 6 dp in).
    // The mock is not metrically self-consistent (50 px is 42.3 dp, and the icon column is 44 dp),
    // so the dp here follows the design grid the mock was drawn on rather than the measured pixels.
    inline constexpr int kDuplicateTreeGutterDp = 44;
    inline constexpr int kDuplicateTreeStemXDp = 16;
    // The tick runs from the stem to the child icon column; the right margin is what is left of the
    // gutter, so the three numbers cannot disagree with the column the child icon actually lands in.
    inline constexpr int kDuplicateTreeTickLengthDp = kDuplicateTreeGutterDp
        - kDuplicateTreeStemXDp - 14;

    // Where the copy-group stem stops inside the row box it is drawn in.  The box is the container,
    // which is exactly one committed row high, so the stem starts at its top edge -- which is also
    // the bottom edge of the row above, and therefore where mock 05 starts the line under the parent
    // -- and runs to the bottom edge whenever the next row continues the group.  The last copy has
    // no next row, so the line stops at the centre of its own box, which is where its tick is.
    // Nothing here reaches outside the box: an extent that overhangs the row paints over the
    // neighbour and enlarges the row's own automation bounding box, so the list stops reporting
    // where its rows are.
    inline double TreeStemBottomDp(int rowHeightDp, bool nextIsCopy)
    {
        const int height = rowHeightDp > 0 ? rowHeightDp : kResultRowHeightDp;
        return nextIsCopy ? 0.0 : static_cast<double>(height) / 2.0;
    }

    // The surface never gets wider than the monitor it is on, and never narrower than the point
    // where its own controls stop fitting unless the work area itself is that narrow.
    inline int ClampWidthDp(int desiredDp, int workWidthDp)
    {
        int width = desiredDp < kMinWidthDp ? kMinWidthDp : desiredDp;
        if (workWidthDp > 0 && width > workWidthDp) {
            width = workWidthDp;
        }
        return width;
    }

    // Guide 3.1 lets the surface grow towards the right precisely so the search box never jumps, so
    // a preview column that would run past the work area narrows instead of pulling the pill after
    // it.  There is nothing left to give below the compact width -- the pill does not change size --
    // so that last resort stays with the position clamp, and an unknown room leaves the design
    // width alone.
    inline int CapWidthToRightEdgeDp(int desiredDp, int availableDp)
    {
        if (availableDp <= 0 || desiredDp <= availableDp) {
            return desiredDp;
        }
        if (availableDp < kCompactWidthDp) {
            return desiredDp;
        }
        return availableDp;
    }

    // Width of the right-hand preview column for a surface of the given width.  Guide 3.2 asks for
    // 35-45 percent on the right; 40 percent is the midpoint, lifted to the minimum usable width,
    // and a surface too narrow for both splits evenly instead of squeezing the list away.
    inline int PreviewColumnDp(int widthDp)
    {
        if (widthDp <= 0) {
            return 0;
        }
        if (widthDp < kPreviewColumnMinDp * 2) {
            return widthDp / 2;
        }
        // Widening the caller's int before multiplying: the column is derived from a dp width the
        // window host took from a monitor, but a dp width is still just an int, and "multiply then
        // divide" is exactly where a signed overflow hides.
        const long long fortyPercent = static_cast<long long>(widthDp) * 2 / 5;
        return fortyPercent < kPreviewColumnMinDp ? kPreviewColumnMinDp : static_cast<int>(fortyPercent);
    }

    // Rows the viewport shows before the list scrolls.
    inline int VisibleRowCount(int rowCount)
    {
        return rowCount < 0 ? 0 : (rowCount < kVisibleRows ? rowCount : kVisibleRows);
    }

    // Rows the viewport shows in each browsing mode: guide 3.2's "about 7-8 visible results" for the
    // compact surface, and the larger scroll capacity guide 2.6 asks of the expanded one.
    inline int VisibleRowsFor(bool expanded)
    {
        return expanded ? kExpandedVisibleRows : kVisibleRows;
    }

    // Tallest legal bounding box -- pill, slit, card padding, tab strip and the rows -- for one
    // browsing mode and row height.  The slit belongs to the box here, which is exactly what
    // LauncherClientPixelSize adds to a committed content height, so a caller comparing against a
    // content height subtracts kSlitDp once and never twice.  Widened before multiplying and
    // saturated rather than wrapped: the row count is a constant today, but this is where a signed
    // overflow would hide if a density ever grew.
    inline int SurfaceHeightCeilingDp(bool expanded, int rowHeightDp)
    {
        const long long row = rowHeightDp > 0 ? rowHeightDp : kResultRowHeightDp;
        const long long height = static_cast<long long>(kPillHeightDp) + kSlitDp
            + kCardPaddingTopDp + kTabRowHeightDp
            + VisibleRowsFor(expanded) * row + kCardPaddingBottomDp;
        if (height >= kMaxSurfaceHeightDp) {
            return kMaxSurfaceHeightDp;
        }
        return static_cast<int>(height);
    }

    // How much card body the inspector column asks for so its preview box can be as tall as the
    // content it holds.  The caller passes the body the result rows already pay for: an answer that
    // fills the visible rows is already taller than the inspector needs, so the answer is zero and
    // opening the preview costs nothing.  A demand is only returned when it exceeds that, because a
    // demand the list already covers must not grow the card by a single pixel.
    //
    // previewBoxWantedDp is the height the box would need to show its content unclipped; zero or
    // less means the content stretches into whatever it is given -- an image preview -- so there is
    // nothing to ask for.  The wanted height is clamped into the design band before the panel chrome
    // is added, so neither an empty snippet nor a whole manual can drive the window size.
    inline int PreviewBodyDemandDp(int listBodyDp, int panelChromeDp, int previewBoxWantedDp)
    {
        if (previewBoxWantedDp <= 0) {
            return 0;
        }
        const long long chrome = panelChromeDp > 0 ? panelChromeDp : 0;
        long long wanted = previewBoxWantedDp;
        if (wanted < kPreviewBoxMinDp) {
            wanted = kPreviewBoxMinDp;
        }
        if (wanted > kPreviewBoxMaxDp) {
            wanted = kPreviewBoxMaxDp;
        }
        const long long body = chrome + wanted;
        if (body <= (listBodyDp > 0 ? listBodyDp : 0)) {
            return 0;
        }
        if (body >= kMaxSurfaceHeightDp) {
            return kMaxSurfaceHeightDp;
        }
        return static_cast<int>(body);
    }

    // The same bounding box SurfaceHeightCeilingDp describes, sized for an inspector demand instead
    // of for rows, so the two demands are comparable and one work-area clamp covers both.  Zero is
    // the answer for "there is no inspector demand".
    inline int PreviewSurfaceCeilingDp(int bodyDemandDp)
    {
        if (bodyDemandDp <= 0) {
            return 0;
        }
        const long long height = static_cast<long long>(kPillHeightDp) + kSlitDp
            + kCardPaddingTopDp + kTabRowHeightDp + bodyDemandDp + kCardPaddingBottomDp;
        if (height >= kMaxSurfaceHeightDp) {
            return kMaxSurfaceHeightDp;
        }
        return static_cast<int>(height);
    }

    // One page of the answer is the stretch of rows the viewport shows before it scrolls, so a page
    // and the preview box are the same height by construction -- the design never had a second word
    // for "page", which is why the number that capped the card and the number that counts the rows
    // on screen were the same constant all along.  Paging deeper is bounded twice: the row window
    // below caps the arithmetic, and the render cap caps what the card may hold at all.
    inline constexpr int kMaxRowWindow = 4096;
    // Guide 3.2 leaves the row strip free; the tray is one line of 12 dp ink with the card's own
    // breathing room, so it reads as a footer of the rows rather than a fourth band on the card.
    inline constexpr int kTrayHeightDp = 28;

    // Rows the card may hold once the person has paged `pages` deep into one answer.  Page one is
    // exactly one viewport, which is the whole point: a batch of fifty must not become fifty live
    // rows to answer a question whose first page is seven.  Widened before multiplying and
    // saturated rather than wrapped -- `pages` grows with every scroll to the bottom, and an
    // unbounded multiply is exactly the arithmetic this file exists to make boring.
    inline int PagedRowWindow(int pages, int pageRows)
    {
        if (pages <= 0 || pageRows <= 0) {
            return 0;
        }
        const long long rows = static_cast<long long>(pages) * static_cast<long long>(pageRows);
        if (rows >= kMaxRowWindow) {
            return kMaxRowWindow;
        }
        return static_cast<int>(rows);
    }

    // Whether an answer is long enough that its own total belongs on the card.  Seven results in a
    // seven-row page need no footer: what is on screen IS the answer.  The tray appears at the point
    // where the card can no longer show everything it knows about the question.
    inline bool ShowsResultTray(long long totalCount, int pageRows)
    {
        return pageRows > 0 && totalCount > pageRows;
    }

    // Whether a scrolled list is close enough to the end of its extent that the next page has to be
    // brought in.  A list that does not scroll is not "at the end" -- there is nothing to reveal --
    // so it answers false rather than pulling pages in for a viewport that already holds them all.
    // `toleranceDp` is one row: paging on the row before the last is what makes the load invisible.
    inline bool ScrolledNearEndDp(double extent, double viewport, double offset, double toleranceDp)
    {
        if (!(extent > 0.0) || !(viewport > 0.0) || extent <= viewport + 1.0) {
            return false;
        }
        const double from = offset > 0.0 ? offset : 0.0;
        const double tolerance = toleranceDp > 0.0 ? toleranceDp : 0.0;
        return from + viewport + tolerance >= extent;
    }

    // Whether a downward wheel notch should pull the next page out of the batch in hand.  A held
    // answer is one the card has only paged part of.  When the list scrolls, the wheel only counts
    // at the end of the extent; when the page IS the whole card -- the preview shape -- there is no
    // extent to run out of and the wheel itself is the request for the rest.  One page per gesture:
    // consumed keeps a burst of notches from realizing the whole batch in one flick.
    inline bool WheelPullsNextPage(bool held, bool scrollable, bool nearEnd, bool consumed)
    {
        return held && !consumed && (!scrollable || nearEnd);
    }

    // Whether the one-page-per-gesture gate has re-opened after the page it spent.  A continuous
    // scroll never lets the settle timer fire, so that timer alone left the card on page one; this
    // cooldown is the second door.  A gate that was never spent is open, a non-positive cooldown
    // disables the gate, and a clock that went backwards keeps it closed rather than trusting a
    // negative age.
    inline bool WheelPageCooldownElapsed(bool consumed, long long elapsedMs, long long cooldownMs)
    {
        if (!consumed) {
            return true;
        }
        if (cooldownMs <= 0) {
            return true;
        }
        if (elapsedMs < 0) {
            return false;
        }
        return elapsedMs >= cooldownMs;
    }

    // Guide 3.1: when the work area under the anchor is shorter than the ceiling, the visible area
    // shortens and the surface does not move up.  An unknown work area is not a limit, and an
    // anchor at or above the work-area top cannot buy height back from above.
    inline int ClampHeightToWorkAreaDp(int ceilingDp, int workHeightDp, int anchorOffsetDp)
    {
        int ceiling = ceilingDp < kPillHeightDp ? kPillHeightDp : ceilingDp;
        if (workHeightDp <= 0) {
            return ceiling;
        }
        const long long offset = anchorOffsetDp < 0 ? 0 : anchorOffsetDp;
        long long available = static_cast<long long>(workHeightDp) - offset;
        if (available < kPillHeightDp) {
            available = kPillHeightDp;
        }
        if (available < ceiling) {
            ceiling = static_cast<int>(available);
        }
        return ceiling;
    }

}
