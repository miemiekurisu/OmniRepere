#pragma once
// KI-2026-11-17-01: a content-group answer may only complete a batch verb when it is a census.
//
// The worker can hand the window three different shapes under the same token:
//   * the full group the engine stores (the parent row included), which is a census;
//   * the handful of samples a search reply carried, which is not;
//   * an empty vector for an expired token or a decoding failure, which is not an answer at all.
//
// The snapshot a menu captured already knows the declared size (wire `duplicates` + one) and the
// physical location the menu was opened on.  This module merges a cached answer into that snapshot
// and succeeds only when the merged set is exactly the declared group: every location distinct,
// the current file present, and no row past the engine's member ceiling.  On failure it leaves the
// caller's snapshot untouched, so a corrupted or partial answer cannot turn "delete all copies"
// into "delete the three the search reply happened to carry".
//
// Like the rest of insights/: no XAML, no window, no daemon, no filesystem, everything total.
#include "DuplicateFileActions.h"
#include "DuplicatePresentation.h"

#include <cstddef>
#include <string>
#include <utility>
#include <vector>

namespace omni::insights::duplicates
{
    // Merge `cached` into `base.locations`, deduplicated by DuplicateLocationKey.  Returns true
    // only when the merged snapshot is complete, and then also sets expansionComplete.  A failed
    // merge does not modify `merged` (and never modifies `base`).
    inline bool MergeCachedCensus(
        DuplicateActionInput const& base,
        std::vector<CopySample> const& cached,
        DuplicateActionInput& merged)
    {
        // No answer, no identity to anchor it, or a group the engine stopped counting: none of
        // these can become a census no matter what the cached rows say.
        if (cached.empty() || base.currentKey.empty() || base.groupSaturated) {
            return false;
        }
        if (base.declaredTotal < 2 || base.declaredTotal > kMaxDuplicateActionLocations) {
            return false;
        }
        DuplicateActionInput candidate = base;
        if (candidate.locations.size() > kMaxDuplicateActionInputs) {
            return false;
        }

        // A sample with no path is not a location and is skipped rather than refused: the census
        // equality below still decides whether the answer named the whole group.  The bound is
        // checked before every push so a hostile frame cannot grow the list without limit.
        auto append = [&candidate](std::wstring const& path, std::wstring const& key) -> bool
        {
            if (path.empty()) {
                return true;
            }
            const std::wstring identity = key.empty() ? path : key;
            if (identity.empty()) {
                return true;
            }
            for (DuplicateLocation const& kept : candidate.locations) {
                if (DuplicateLocationKey(kept) == identity) {
                    return true;
                }
            }
            if (candidate.locations.size() >= kMaxDuplicateActionInputs) {
                return false;
            }
            DuplicateLocation location;
            location.path = path;
            location.key = identity;
            candidate.locations.push_back(std::move(location));
            return true;
        };

        for (CopySample const& sample : cached) {
            if (!append(sample.path, sample.key)) {
                return false;
            }
        }

        bool currentListed = false;
        for (DuplicateLocation const& location : candidate.locations) {
            if (DuplicateLocationKey(location) == base.currentKey) {
                currentListed = true;
                break;
            }
        }
        if (!currentListed) {
            return false;
        }

        // Equality, not "at least": a longer list than the engine's own count means rows from a
        // different group leaked in, and a shorter one means the answer is partial.
        if (candidate.locations.size() != base.declaredTotal) {
            return false;
        }

        candidate.expansionComplete = true;
        merged = std::move(candidate);
        return true;
    }
}