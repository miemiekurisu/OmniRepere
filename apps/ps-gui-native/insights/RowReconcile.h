#pragma once

#include <algorithm>
#include <cstddef>

namespace omni::insights
{
    // Callers bound both row counts before reaching the UI. No allocation, no reordering of
    // unchanged edges, and at most oldSize + newSize mutations. Replace the shared middle
    // in place: removing it first needlessly shifts every following row twice and raises
    // selection changes against a partially rebuilt list.
    //
    // same(oldIndex, newIndex) reads the live collection and the immutable target;
    // replace/insert take a target index, erase takes a live index. Observers must be
    // deferred by the caller until the collection and its row metadata agree again.
    template<typename Same, typename Replace, typename Erase, typename Insert>
    void ReconcileRows(std::size_t oldSize, std::size_t newSize,
        Same same, Replace replace, Erase erase, Insert insert)
    {
        const std::size_t shared = std::min(oldSize, newSize);
        std::size_t prefix = 0;
        while (prefix < shared && same(prefix, prefix)) {
            ++prefix;
        }
        std::size_t suffix = 0;
        while (suffix < shared - prefix && same(oldSize - 1 - suffix, newSize - 1 - suffix)) {
            ++suffix;
        }
        const std::size_t oldMiddle = oldSize - prefix - suffix;
        const std::size_t newMiddle = newSize - prefix - suffix;
        const std::size_t overlap = std::min(oldMiddle, newMiddle);
        for (std::size_t offset = 0; offset < overlap; ++offset) {
            const std::size_t index = prefix + offset;
            if (!same(index, index)) {
                replace(index);
            }
        }
        for (std::size_t offset = overlap; offset < oldMiddle; ++offset) {
            erase(prefix + overlap);
        }
        for (std::size_t offset = overlap; offset < newMiddle; ++offset) {
            insert(prefix + offset);
        }
    }

    // How many positions the row list holds for an answer of `realRows` rows shown in a page of
    // `pageRows`.  The list is kept at a stable capacity on purpose: a pass that shows fewer rows
    // than the page must not take containers away from the panel, because releasing a realized
    // container costs about what painting one does -- 1.77..2.13 ms each, measured inside the
    // collection notification on a type-tab switch (_tmp/bench-results/gui-diag/prevon).  The
    // positions past the answer are blanks the caller paints with no file behind them, which is the
    // whitespace the design chose for an answer shorter than a page (guide 2.4.3), paid for by a
    // list that stops changing shape in the middle of a switch.
    //
    // An answer with no rows pads to nothing: a confirmed zero owns the card outright -- guide 2.4.2
    // gives it a message of its own -- so there is no page left to hold open.  A long answer is
    // never clipped by the page, hence the max.  Both arguments are bounded by the caller: `pageRows`
    // by PagedRowWindow (kMaxRowWindow) and the render cap, `realRows` by that same window plus the
    // copies one open duplicate group may add.  Comparison only, so no arithmetic can overflow.
    inline std::size_t RowListCapacity(std::size_t realRows, std::size_t pageRows)
    {
        if (realRows == 0) {
            return 0;
        }
        return realRows > pageRows ? realRows : pageRows;
    }

    // How many positions the row list holds for an answer of `realRows` rows in a page of
    // `pageRows`, given whether the window is holding a query at all.  A confirmed zero under a
    // real question keeps the page: emptying the list is not free, because the panel releases
    // every realized container on the way down and realizes them one per frame on the way back
    // up -- the tab walk measured 7 releases at 9.3 ms inside one collection notification and
    // 43 ms of deferred realisation on the next switch, with a UI callback waiting 42.7 ms behind
    // it.  The padded positions are blanks that draw nothing, so the answer the person reads is
    // still the no-match message.  Only the idle shape -- a blank query, where no card exists --
    // owns no page.  Both arguments are bounded by the caller exactly as in RowListCapacity.
    inline std::size_t RowListPositionCount(std::size_t realRows, std::size_t pageRows,
        bool blankQuery)
    {
        if (realRows == 0 && blankQuery) {
            return 0;
        }
        return realRows > pageRows ? realRows : pageRows;
    }
}
