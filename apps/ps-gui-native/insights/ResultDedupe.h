#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

namespace omni::insights
{
    // A first screen must never show one physical object twice. The daemon folds
    // ContentIdentity groups, but a stale daemon or an answer assembled from nested
    // configured roots can still carry the same object id or the same normalized
    // path in one batch. This is a display-boundary defense only: it keeps the
    // first rank position, prefers the higher score, and never dedupes by file
    // name because distinct paths may share a leaf name.
    //
    // Both maps are bounded by the batch size and every lookup is O(1). Hits with
    // no object id and no path have no identity to compare and are kept.
    template<typename Hit, typename ObjectId, typename PathKey, typename Better>
    std::vector<Hit> DedupeHits(std::vector<Hit> hits, ObjectId objectId,
        PathKey pathKey, Better better)
    {
        // Pass one: one physical object, one row. Both maps are bounded by the
        // batch size and every lookup is O(1). A replacement keeps the earlier
        // rank position; the higher score wins when the same object arrives
        // twice. Hits with no object id have no object identity and are kept.
        std::unordered_map<std::uint64_t, std::size_t> byObject;
        byObject.reserve(hits.size());
        std::vector<Hit> distinct;
        distinct.reserve(hits.size());
        for (Hit& hit : hits) {
            const std::uint64_t id = objectId(hit);
            if (id == 0) {
                distinct.push_back(std::move(hit));
                continue;
            }
            const auto existing = byObject.find(id);
            if (existing == byObject.end()) {
                byObject.emplace(id, distinct.size());
                distinct.push_back(std::move(hit));
                continue;
            }
            if (better(hit, distinct[existing->second])) {
                distinct[existing->second] = std::move(hit);
            }
        }

        // Pass two: one normalized path, one row. This is separate from pass
        // one because a hit can carry an id already seen in one slot and a
        // path seen in another; a single pass would replace only one of them
        // and leave the other duplicate visible. Object ids are unique here,
        // so a replacement only has to retire the old path key.
        std::unordered_map<std::wstring, std::size_t> byPath;
        byPath.reserve(distinct.size());
        std::vector<Hit> unique;
        unique.reserve(distinct.size());
        for (Hit& hit : distinct) {
            const std::wstring key = pathKey(hit);
            if (key.empty()) {
                unique.push_back(std::move(hit));
                continue;
            }
            const auto existing = byPath.find(key);
            if (existing == byPath.end()) {
                byPath.emplace(key, unique.size());
                unique.push_back(std::move(hit));
                continue;
            }
            if (!better(hit, unique[existing->second])) {
                continue;
            }
            const std::wstring previousKey = pathKey(unique[existing->second]);
            if (previousKey != key) {
                byPath.erase(previousKey);
            }
            unique[existing->second] = std::move(hit);
        }
        return unique;
    }
}
