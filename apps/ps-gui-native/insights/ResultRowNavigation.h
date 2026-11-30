#pragma once

#include <cstddef>
#include <cstdint>
#include <limits>
#include <string_view>

namespace omni::insights
{
    // One position in the result list.  A parent row indexes the daemon's batch,
    // a copy row indexes the rows synthesised for an open duplicate group, and
    // listed == copy == -1 is a row that names no file at all: the duplicate
    // overflow line or the blank padding past the answer.  Navigation must never
    // stop on one of those rows, because they have no Active Result to show.
    struct ResultRowSlot
    {
        int listed = -1;
        int copy = -1;
        // True only on the "click to expand more" line: a no-file row that still belongs to the
        // group above it.  Blank padding past the answer leaves this false.
        bool overflow = false;
    };

    inline bool IsFileRowSlot(int listed, int copy) noexcept
    {
        return listed >= 0 || copy >= 0;
    }

    inline bool IsNoFileRowSlot(int listed, int copy) noexcept
    {
        return !IsFileRowSlot(listed, copy);
    }

    // Every helper scans at most this many positions.  A ListView cannot hold
    // more than int indices, so a longer range is clamped before conversion.
    inline constexpr std::size_t MaxResultRowIndex =
        static_cast<std::size_t>(std::numeric_limits<int>::max());

    // What the pointer or keyboard actually landed on.  Three hit targets belong to one group:
    // the row arrow, the two count capsules and the "click to expand more" line.  They are
    // matched by automation id because template-scoped names do not survive on the runtime
    // element, and a badge's text child stands between the pointer and the capsule.  Only the
    // arrow closes a group; the capsules open it, because a click on "N same" is a request to see
    // them, never a request to fold them away.  The hit is resolved once by automation id and
    // then turned into an action by ResolveResultTap.
    enum class ResultHitAffordance : std::uint8_t
    {
        None = 0,
        Chevron = 1,
        Capsule = 2,
        Overflow = 3,
        Body = 4,
    };

    inline constexpr std::wstring_view kOverflowAutomationId = L"OverflowExpandButton";

    // Every template Button that opens or folds a group.  The window attaches Click to exactly
    // these and resolves a hit by the same ids, so one list keeps the wiring and the hit test
    // from drifting apart.
    inline constexpr std::wstring_view kGroupAffordanceIds[] = {
        L"ChevronButton", L"DuplicateToggleButton", L"SimilarToggleButton",
        kOverflowAutomationId };

    inline ResultHitAffordance ResolveHitAffordance(std::wstring_view id) noexcept
    {
        if (id == L"ChevronButton") {
            return ResultHitAffordance::Chevron;
        }
        if (id == L"DuplicateToggleButton" || id == L"SimilarToggleButton") {
            return ResultHitAffordance::Capsule;
        }
        if (id == kOverflowAutomationId) {
            return ResultHitAffordance::Overflow;
        }
        if (id.empty()) {
            return ResultHitAffordance::Body;
        }
        return ResultHitAffordance::None;
    }

    // Body is a hit-test answer, not a group control: every element without an automation id
    // resolves to it so a click on a plain row still counts as a body click.  Only the three
    // template buttons own a Click handler, so callers that decide "is this a group affordance"
    // must ask this predicate rather than compare against None -- an empty id is Body, not None,
    // and treating Body as an affordance leaves every page-scope connector field unwired.
    inline bool IsGroupAffordance(ResultHitAffordance hit) noexcept
    {
        return hit == ResultHitAffordance::Chevron
            || hit == ResultHitAffordance::Capsule
            || hit == ResultHitAffordance::Overflow;
    }

    // Guide 7.2: a collapsed node points right, an expanded one points down.  Segoe Fluent Icons
    // spells those two as ChevronRightSmall and ChevronDownSmall.  One helper so the template
    // default, the render pass and the expansion pass cannot disagree about the direction.
    inline wchar_t const* ExpansionChevronGlyph(bool expanded) noexcept
    {
        return expanded ? L"\uE96E" : L"\uE970";
    }

    enum class ResultTapAction : std::uint8_t
    {
        None = 0,
        // Open a collapsed group or close a pinned one: the row names the group's parent.
        ToggleGroup = 1,
        // The "click to expand more" line: ask the engine for the whole group.
        ExpandOverflow = 2,
        // A plain click on a row body: open the group the row belongs to and never close it.
        // Closing is the arrow's and the count capsules' job, so a body click cannot fold a list
        // the person is reading, and a second click on an already open group changes nothing.
        ExpandGroup = 3,
    };

    struct ResultTapDecision
    {
        ResultTapAction action = ResultTapAction::None;
        int row = -1;
    };

    template <typename SlotRange>
    inline std::size_t BoundedResultRowLimit(SlotRange const& slots,
        std::size_t limit) noexcept
    {
        return limit < slots.size() ? limit : slots.size();
    }

    template <typename SlotRange>
    inline std::size_t ResultFileRowCount(SlotRange const& slots,
        std::size_t limit) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        std::size_t count = 0;
        for (std::size_t index = 0; index < bounded; ++index) {
            if (IsFileRowSlot(slots[index].listed, slots[index].copy)) {
                ++count;
            }
        }
        return count;
    }

    template <typename SlotRange>
    inline int FirstResultFileRow(SlotRange const& slots,
        std::size_t limit) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        for (std::size_t index = 0; index < bounded; ++index) {
            if (IsFileRowSlot(slots[index].listed, slots[index].copy)) {
                return index <= MaxResultRowIndex ? static_cast<int>(index) : -1;
            }
        }
        return -1;
    }

    template <typename SlotRange>
    inline int LastResultFileRow(SlotRange const& slots,
        std::size_t limit) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        for (std::size_t index = bounded; index > 0; --index) {
            const std::size_t position = index - 1;
            if (IsFileRowSlot(slots[position].listed, slots[position].copy)) {
                return position <= MaxResultRowIndex ? static_cast<int>(position) : -1;
            }
        }
        return -1;
    }

    template <typename SlotRange>
    inline int NextResultFileRow(SlotRange const& slots,
        std::size_t limit, int from) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        const std::size_t start = from < 0 ? 0u : static_cast<std::size_t>(from) + 1u;
        for (std::size_t index = start; index < bounded; ++index) {
            if (IsFileRowSlot(slots[index].listed, slots[index].copy)) {
                return index <= MaxResultRowIndex ? static_cast<int>(index) : -1;
            }
        }
        return -1;
    }

    template <typename SlotRange>
    inline int PreviousResultFileRow(SlotRange const& slots,
        std::size_t limit, int from) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        if (from <= 0) {
            return -1;
        }
        const std::size_t start = static_cast<std::size_t>(from) < bounded
            ? static_cast<std::size_t>(from) : bounded;
        for (std::size_t index = start; index > 0; --index) {
            const std::size_t position = index - 1;
            if (IsFileRowSlot(slots[position].listed, slots[position].copy)) {
                return position <= MaxResultRowIndex ? static_cast<int>(position) : -1;
            }
        }
        return -1;
    }

    // The duplicate count line owns the group directly above it: a parent row followed by that
    // group's copy rows.  Walking back over copies to the parent answers which group the line
    // belongs to, so a press on the line can pin that group instead of letting a hover expansion
    // expire.  Only the count line has an owner; blank padding past the answer does not, and the
    // caller gates on the row being the overflow line before asking.
    template <typename SlotRange>
    inline int OwningParentRowForSlot(SlotRange const& slots,
        std::size_t limit, int slot) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        if (slot < 0) {
            return -1;
        }
        std::size_t index = static_cast<std::size_t>(slot) < bounded
            ? static_cast<std::size_t>(slot) : bounded;
        while (index > 0) {
            --index;
            if (slots[index].listed >= 0) {
                return index <= MaxResultRowIndex ? static_cast<int>(index) : -1;
            }
            if (slots[index].copy < 0) {
                // Another no-file row sits between the count line and any group, so this line
                // names no owner and must not pin a group that is not its own.
                return -1;
            }
        }
        return -1;
    }

    // Which action a single click on a result row performs.  The arrow toggles the group that owns
    // the clicked position, so a click on a copy row's arrow folds the parent it belongs to: a
    // copy row names no group of its own, so its owner is resolved first.  A count capsule or any
    // part of a row body opens that same group without closing it, because reading a row is not a
    // reason to fold the list away.  The overflow line expands on any click, because its whole
    // sentence is the affordance.  Blank padding names no group and falls through to the list's
    // own selection handling.
    template <typename SlotRange>
    inline ResultTapDecision ResolveResultTap(ResultHitAffordance affordance, int slot,
        SlotRange const& slots, std::size_t limit) noexcept
    {
        if (affordance == ResultHitAffordance::None) {
            return {};
        }
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        if (slot < 0 || static_cast<std::size_t>(slot) >= bounded) {
            return {};
        }
        const auto& entry = slots[static_cast<std::size_t>(slot)];
        if (IsNoFileRowSlot(entry.listed, entry.copy)) {
            // The overflow line expands on any hit; blank padding never does.
            // The overflow row is a sentence, not a button, so a click anywhere on it is the
            // affordance.  Only that row carries overflow == true; blank padding past the answer
            // names no group and still falls through to the list's own selection handling.
            if (entry.overflow && affordance != ResultHitAffordance::None) {
                return ResultTapDecision{ ResultTapAction::ExpandOverflow, slot };
            }
            return {};
        }
        // Only the chevron folds a group.  The capsule and the row body open and never close,
        // so a click that lands on the N duplicate/similar capsule keeps the list readable.
        const bool closing = affordance == ResultHitAffordance::Chevron;
        int owner = slot;
        // A synthesised copy row names no group of its own: listed < 0 and copy >= 0.
        if (entry.listed < 0) {
            owner = OwningParentRowForSlot(slots, limit, slot);
            if (owner < 0 || owner >= slot) {
                return {};
            }
        }
        // Only the arrow may close a group.  The capsules, the body and the overflow line open
        // and never fold the list a person is reading.
        return ResultTapDecision{
            closing ? ResultTapAction::ToggleGroup : ResultTapAction::ExpandGroup, owner };
    }

    // Move by a screenful of file rows, not by raw list positions.  The
    // duplicate overflow line and blank padding must not consume a page step.
    template <typename SlotRange>
    inline int PageResultFileRow(SlotRange const& slots,
        std::size_t limit, int from, int step, bool forward) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        if (step <= 0 || bounded == 0) {
            return -1;
        }
        int remaining = step;
        if (forward) {
            std::size_t index = from < 0 ? 0u : static_cast<std::size_t>(from) + 1u;
            for (; index < bounded; ++index) {
                if (!IsFileRowSlot(slots[index].listed, slots[index].copy)) {
                    continue;
                }
                --remaining;
                if (remaining == 0) {
                    return index <= MaxResultRowIndex ? static_cast<int>(index) : -1;
                }
            }
            return -1;
        }
        if (from <= 0) {
            return -1;
        }
        std::size_t index = static_cast<std::size_t>(from) < bounded
            ? static_cast<std::size_t>(from) : bounded;
        while (index > 0) {
            --index;
            if (!IsFileRowSlot(slots[index].listed, slots[index].copy)) {
                continue;
            }
            --remaining;
            if (remaining == 0) {
                return index <= MaxResultRowIndex ? static_cast<int>(index) : -1;
            }
        }
        return -1;
    }

    // The fallback for a selection that landed on a row with no file: prefer
    // the nearest file row at or before it, then the first file row after it.
    template <typename SlotRange>
    inline int NearestResultFileRow(SlotRange const& slots,
        std::size_t limit, int around) noexcept
    {
        const std::size_t bounded = BoundedResultRowLimit(slots, limit);
        if (bounded == 0) {
            return -1;
        }
        if (around < 0) {
            return FirstResultFileRow(slots, bounded);
        }
        std::size_t index = static_cast<std::size_t>(around) < bounded
            ? static_cast<std::size_t>(around) : bounded;
        while (index > 0) {
            --index;
            if (IsFileRowSlot(slots[index].listed, slots[index].copy)) {
                return index <= MaxResultRowIndex ? static_cast<int>(index) : -1;
            }
        }
        const std::size_t after = static_cast<std::size_t>(around) + 1u;
        for (std::size_t position = after; position < bounded; ++position) {
            if (IsFileRowSlot(slots[position].listed, slots[position].copy)) {
                return position <= MaxResultRowIndex ? static_cast<int>(position) : -1;
            }
        }
        return -1;
    }
}
