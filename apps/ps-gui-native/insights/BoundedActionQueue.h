#pragma once
// Bounded FIFO for user-intent actions (audit P1-01).
//
// A repeated edit of the same control replaces its queued predecessor in place: the
// latest value still wins without reordering other work.  Distinct kinds are never
// dropped or reordered, and once the bounded capacity is full Push refuses so the
// submitter can surface the rejection instead of silently losing a side effect.
#include <cstddef>
#include <deque>
#include <utility>

namespace omni::insights
{
    template <typename TAction, typename TKind>
    class BoundedActionQueue
    {
    public:
        explicit BoundedActionQueue(std::size_t capacity) : capacity{ capacity } {}

        bool Push(TKind kind, TAction action)
        {
            for (TAction& existing : actions) {
                if (existing.kind == kind) {
                    existing = std::move(action);
                    return true;
                }
            }
            if (actions.size() >= capacity) {
                return false;
            }
            actions.push_back(std::move(action));
            return true;
        }

        bool Pop(TAction& action)
        {
            if (actions.empty()) {
                return false;
            }
            action = std::move(actions.front());
            actions.pop_front();
            return true;
        }

        std::size_t Size() const
        {
            return actions.size();
        }

        bool Empty() const
        {
            return actions.empty();
        }

    private:
        std::size_t capacity;
        std::deque<TAction> actions;
    };
}
