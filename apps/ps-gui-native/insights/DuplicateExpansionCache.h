#pragma once
// KI-2026-11-14-04: the answer to "somewhere else this content lives" outlives one render pass.
//
// A search reply carries at most three duplicate samples, so an expanded group that only knows the
// samples ends on a row that says "另有 N 个文件".  Pressing that row asks the engine for the group
// by token; the answer arrives on a worker thread and has to survive long enough for the next
// exposure of the same group (hover, pin, re-render, or a scroll that rebuilds the row) without
// asking the daemon again.  The cache is deliberately tiny and generation-scoped:
//
//   * at most kMaxCachedGroups groups, newest wins, so a burst of hovers cannot grow the window's
//     memory with answers nobody will look at;
//   * at most kMaxCachedGroupMembers copies per group, matching the engine's own member ceiling, so
//     a corrupt or hostile frame cannot make the window hold an unbounded list;
//   * a stored answer names the search generation that asked for it.  A reply for a generation the
//     window has already left is stale even if its token matches, so Find/Store both compare it.
//
// Like the rest of insights/: no XAML, no window, no daemon, no filesystem, every method total.
#include "DuplicatePresentation.h"

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace omni::insights::duplicates
{
    // The wire token that names one content group: the same 32 bytes SearchResult carries.
    using GroupToken = std::array<std::uint8_t, 32>;

    // Four groups is more than the two the window can display at once (one hovered, one pinned),
    // and leaves room for the pair that was open a moment ago while the pointer moves.
    inline constexpr std::size_t kMaxCachedGroups = 4;
    // The engine stores at most this many members of one group (crates/ps-ipc/src/messages.rs,
    // CONTENT_GROUP_MAX_MEMBERS).  An answer wider than this is cut, never stored unbounded.
    inline constexpr std::size_t kMaxCachedGroupMembers = 64;

    struct CachedGroup
    {
        GroupToken token{};
        // The search generation that asked for this answer.  Find only matches the same one.
        std::uint64_t generation{ 0 };
        // The copies the engine named, parent row included or not according to the wire; callers
        // run ChildLocations over them exactly as they do over a search reply's samples.
        std::vector<CopySample> locations;
    };

    class ExpansionCache
    {
    public:
        // Store one answer for (token, generation).  Any older answer for the same token is dropped
        // first, the new one becomes the most recent, and the group count is trimmed to the bound.
        // Copies past kMaxCachedGroupMembers are discarded rather than growing the entry.
        void Store(GroupToken const& token, std::uint64_t generation,
            std::vector<CopySample> locations)
        {
            for (auto it = groups_.begin(); it != groups_.end(); ++it) {
                if (it->token == token) {
                    groups_.erase(it);
                    break;
                }
            }
            CachedGroup entry;
            entry.token = token;
            entry.generation = generation;
            entry.locations.reserve(std::min(locations.size(), kMaxCachedGroupMembers));
            for (CopySample& location : locations) {
                if (entry.locations.size() >= kMaxCachedGroupMembers) {
                    break;
                }
                entry.locations.push_back(std::move(location));
            }
            groups_.insert(groups_.begin(), std::move(entry));
            while (groups_.size() > kMaxCachedGroups) {
                groups_.pop_back();
            }
        }

        // The answer for exactly this token in exactly this generation, or null.  A token found in
        // another generation is a stale answer and must not describe the rows on screen.
        std::vector<CopySample> const* Find(GroupToken const& token, std::uint64_t generation) const
        {
            for (CachedGroup const& group : groups_) {
                if (group.token == token && group.generation == generation) {
                    return &group.locations;
                }
            }
            return nullptr;
        }

        // Drop the one answer stored for this token in this generation.  A stored vector is a real
        // engine reply, but not every reply is a census: a truncated group or rows from a group the
        // engine no longer stores decode to a short list.  When the census merge rejects such rows,
        // leaving them cached would make Find short-circuit every later click on the same group and
        // the verb would wait for an answer that can never arrive.  Returns true when removed.
        bool Erase(GroupToken const& token, std::uint64_t generation) noexcept
        {
            for (auto it = groups_.begin(); it != groups_.end(); ++it) {
                if (it->token == token && it->generation == generation) {
                    groups_.erase(it);
                    return true;
                }
            }
            return false;
        }

        // Drop every answer.  The window calls this when a new search generation starts, because a
        // token from the old answer cannot name a group in the new one.
        void Clear() noexcept
        {
            groups_.clear();
        }

        std::size_t Size() const noexcept
        {
            return groups_.size();
        }

    private:
        // Newest first.  A vector is the whole structure: four entries of at most 64 paths is far
        // below the size where a map's indirection would pay for itself.
        std::vector<CachedGroup> groups_;
    };
}
