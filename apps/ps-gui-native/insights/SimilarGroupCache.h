#pragma once
// The members of a "similar versions" group, kept for the same reason ExpansionCache keeps the
// members of a content group: a search reply carries only the count (`similar`), never the rows,
// so an opened group has to ask the query service once and remember the answer for the next
// exposure of the same group without asking again.
//
// The two caches differ in identity.  A content group is named by the 32-byte token the engine
// stamps on it; a similarity group is named by the object id of the row that owns it, because
// `similar_to` is a neighbour query, not a stored group.  Everything else is the same policy:
//
//   * at most kMaxCachedGroups groups, newest wins, so a burst of expansions cannot grow the
//     window's memory with answers nobody will look at;
//   * at most kMaxCachedGroupMembers members per group, matching the engine's own ceiling, so a
//     hostile or corrupt reply cannot make the window hold an unbounded list;
//   * an answer names the search generation that asked for it.  A reply for a generation the
//     window has already left is stale even if its object id matches, so Find/Store compare it.
//   * an empty answer is stored, not dropped.  "This row has no enumerable similar versions" is a
//     real answer, and treating it as a miss would re-ask the daemon on every render pass.
//
// Like the rest of insights/: no XAML, no window, no daemon, no filesystem, every method total.
#include "DuplicateExpansionCache.h"

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <utility>
#include <vector>

namespace omni::insights::duplicates
{
    struct CachedSimilarGroup
    {
        std::uint64_t objectId{ 0 };
        // The search generation that asked for this answer.  Find only matches the same one.
        std::uint64_t generation{ 0 };
        // The neighbour rows the query service named.  Callers run ChildLocations over them
        // exactly as they do over a search reply's samples.
        std::vector<CopySample> members;
    };

    class SimilarCache
    {
    public:
        // Store one answer for (objectId, generation).  Any older answer for the same object id is
        // dropped first, the new one becomes the most recent, and the group count is trimmed to
        // the bound.  Copies past kMaxCachedGroupMembers are discarded rather than growing the
        // entry.
        void Store(std::uint64_t objectId, std::uint64_t generation,
            std::vector<CopySample> members)
        {
            for (auto it = groups_.begin(); it != groups_.end(); ++it) {
                if (it->objectId == objectId) {
                    groups_.erase(it);
                    break;
                }
            }
            CachedSimilarGroup entry;
            entry.objectId = objectId;
            entry.generation = generation;
            entry.members.reserve(std::min(members.size(), kMaxCachedGroupMembers));
            for (CopySample& member : members) {
                if (entry.members.size() >= kMaxCachedGroupMembers) {
                    break;
                }
                entry.members.push_back(std::move(member));
            }
            groups_.insert(groups_.begin(), std::move(entry));
            while (groups_.size() > kMaxCachedGroups) {
                groups_.pop_back();
            }
        }

        // The answer for exactly this object id in exactly this generation, or null.  A row found
        // in another generation is a stale answer and must not describe the rows on screen.
        std::vector<CopySample> const* Find(std::uint64_t objectId, std::uint64_t generation) const
        {
            for (CachedSimilarGroup const& group : groups_) {
                if (group.objectId == objectId && group.generation == generation) {
                    return &group.members;
                }
            }
            return nullptr;
        }

        // Drop every answer.  The window calls this when a new search generation starts or when a
        // group's members just changed, because a neighbour query against the old answer no longer
        // describes the rows on screen.
        void Clear() noexcept
        {
            groups_.clear();
        }

        // Drop the answer for one object id.  Used when a cached answer arrived but cannot be
        // reconciled with the row's own count: keeping it would make every later click reuse an
        // answer that can never complete the snapshot.
        void Erase(std::uint64_t objectId) noexcept
        {
            for (auto it = groups_.begin(); it != groups_.end(); ++it) {
                if (it->objectId == objectId) {
                    groups_.erase(it);
                    return;
                }
            }
        }

        std::size_t Size() const noexcept
        {
            return groups_.size();
        }

    private:
        // Newest first.  A vector is the whole structure: four entries of at most 64 paths is far
        // below the size where a map's indirection would pay for itself.
        std::vector<CachedSimilarGroup> groups_;
    };
}
