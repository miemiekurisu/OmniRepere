#pragma once

#include <cstddef>
#include <limits>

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
