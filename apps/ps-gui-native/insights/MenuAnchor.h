#pragma once

#include <cmath>
#include <cstdint>
#include <limits>
#include <string>

#include "DuplicateFileActions.h"

namespace omni::insights
{
    // Everything a context menu needs to act on the row the user actually pointed at, captured
    // before the popup runs.  A menu lives in a modal pump: while it is open the daemon may install
    // another answer and the list may re-select by object identity, so a command that re-reads the
    // active row afterwards can act on a different file than the one that opened it.
    struct MenuAnchor
    {
        bool valid = false;
        // The row is one location of an open duplicate group rather than the group's parent.  A copy
        // shares the parent's objectId, so the path -- not the id -- names this physical location.
        bool copyRow = false;
        std::wstring path;
        std::int64_t objectId = 0;
        // Screen pixels.  The same point is handed to TrackPopupMenuEx and to IContextMenu's
        // CMINVOKECOMMANDINFOEX::ptInvoke; the shell must be told where the invocation happened
        // rather than sampling the cursor a second time after the user has moved on.
        long long anchorXPx = 0;
        long long anchorYPx = 0;
        // The rendered row this anchor came from.  A child row cannot locate its parent by object
        // id -- similar children are different files and duplicate children all share the parent's
        // id -- so the slot's owner is the only reliable link back to the group.  Appended last so
        // existing aggregate initialisation (if any reappears) keeps its meaning.
        int slot = -1;
        duplicates::DuplicateGroupKind kind = duplicates::DuplicateGroupKind::Duplicate;
    };

    // A RowSlot with listed == -1 and copy >= 0 is a synthesised child of an open duplicate group;
    // every other combination names no copy (a parent, or the overflow count line).
    inline bool IsCopyRowSlot(int listed, int copy)
    {
        return listed < 0 && copy >= 0;
    }

    inline bool ValidateMenuAnchor(MenuAnchor const& anchor)
    {
        if (!anchor.valid || anchor.path.empty() || anchor.objectId == 0) {
            return false;
        }
        constexpr long long kMin = std::numeric_limits<int>::min();
        constexpr long long kMax = std::numeric_limits<int>::max();
        return anchor.anchorXPx >= kMin && anchor.anchorXPx <= kMax
            && anchor.anchorYPx >= kMin && anchor.anchorYPx <= kMax;
    }

    // DIP -> physical pixels at the window's DPI.  Both inputs are bounded before the multiply so a
    // corrupt layout value cannot reach a narrowing cast; the caller treats false as "no anchor".
    inline bool ScaleDipToPixels(double dip, unsigned dpi, long long& px)
    {
        constexpr double kLimit = 1.0e9;
        if (dpi == 0 || !std::isfinite(dip) || dip < -kLimit || dip > kLimit) {
            return false;
        }
        const double scaled = dip * static_cast<double>(dpi) / 96.0;
        if (!std::isfinite(scaled)
            || scaled > static_cast<double>(std::numeric_limits<int>::max())
            || scaled < static_cast<double>(std::numeric_limits<int>::min())) {
            return false;
        }
        px = static_cast<long long>(scaled >= 0.0 ? scaled + 0.5 : scaled - 0.5);
        return true;
    }

    // A duplicate child row is the only row that must pin its group open: the menu is about that
    // single location, and collapsing the group the moment the pointer leaves would hide the row
    // the command is aimed at.
    inline bool ShouldPinForContextMenu(MenuAnchor const& anchor)
    {
        return anchor.valid && anchor.copyRow;
    }
}
