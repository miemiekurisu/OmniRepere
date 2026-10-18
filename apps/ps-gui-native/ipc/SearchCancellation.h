#pragma once

#include <cstddef>
#include <cstdint>
#include <deque>

namespace omni::ipc
{
    inline bool QueueSupersededSearchCancel(std::deque<std::uint64_t>& pendingCancels,
        bool searchInFlight, std::uint64_t requestId, std::size_t maxPendingCancels)
    {
        if (!searchInFlight || requestId == 0 || pendingCancels.size() >= maxPendingCancels) {
            return false;
        }
        pendingCancels.push_back(requestId);
        return true;
    }
}
