#pragma once
// Guide 5.1 / 7.1: what one result row is allowed to claim about a content group.
//
// The wire and the screen count the same group from two different ends.  SearchHit.duplicates is the
// number of *additional* known copies beyond the one the row itself names -- 0 therefore means "this
// content has exactly one location", which is not something a person needs a badge or an arrow for.
// What guide 5.1 asks the row to carry is `xN` where N is the number of *physical locations*, so the
// wire number and the badge differ by the row's own location, and printing the wire number produced
// the absurd "x1 = one copy, click to expand".
//
// The wire is also lossy by contract: the engine stores at most 64 members per group and sets an
// overflow flag, so 64 additional copies means "at least 64" (crates/ps-ipc/src/messages.rs).  A
// badge that printed that number bare would state an exact count the backend never claimed, so a
// saturated group reads as open-ended instead.
//
// Same contract as the other insights modules: no XAML, no window, no daemon, everything total, and
// the two strings it returns are bounded by construction.
#include <cstdint>
#include <limits>
#include <string>
#include <utility>
#include <vector>

namespace omni::insights::duplicates
{
    // The value the engine answers with when a group is bigger than it stores.  At or above it the
    // count is a floor rather than a census.
    inline constexpr std::uint32_t kSaturatedAdditionalLocations = 64;

    // The separator guide 5.1 draws between the multiplication sign and the count.
    inline constexpr wchar_t kMultiplicitySign = L'\xD7';

    // The longest badge this can produce: the sign, ten digits and a plus, for the absurd input a
    // hostile or buggy frame could carry.
    inline constexpr std::size_t kMaxBadgeChars = 24;

    // ResultItem carries the engine's unsigned 64-bit object id in an int64_t slot, so a legitimate
    // identity with the high bit set arrives negative.  Zero is the only "no object" sentinel;
    // sign-testing this field rejected every id at or above 2^63 and made their similar groups
    // silently unexpandable because the neighbour request was never sent.
    inline bool HasObjectIdentity(std::int64_t objectId) noexcept
    {
        return objectId != 0;
    }

    // A group that is open but not fully expanded shows this many member rows before the
    // "click to expand more" line.  Small enough that the list keeps its shape, large enough that
    // the first few alternatives are visible without another click.
    inline constexpr std::uint32_t kInitialExpandedMembers = 3;

    struct Presentation
    {
        // More than one physical location, which is what makes a row an aggregate.  The badge, the
        // arrow and the expansion all key off this and never off the raw wire number.
        bool aggregate = false;
        // False when the count is a floor ("at least"), true when the backend counted them all.
        bool exact = true;
        // Physical locations, the row's own included.  A single copy is 1.
        std::uint32_t locations = 1;
        // Empty for a single copy, otherwise "×2" ... "×64+" -- never wider than kMaxBadgeChars.
        std::wstring badge;
        // Empty for a single copy, otherwise "2 个位置" / "至少 65 个位置".
        std::wstring summary;
    };

    // The words for a number of physical locations.  Shared by the tooltip, the automation name and
    // the truncated expansion, so a group is described the same way wherever it appears.
    inline std::wstring SummarizeLocations(std::uint32_t locations)
    {
        if (locations <= 1) {
            return std::wstring{};
        }
        const bool floor = locations - 1 >= kSaturatedAdditionalLocations;
        return (floor ? std::wstring{ L"至少 " } : std::wstring{})
            + std::to_wstring(locations) + L" 个位置";
    }

    // The trailing row of an expanded group: guide 7.1 asks the expansion to list every physical
    // file, but the wire only ever carries kSaturatedAdditionalLocations samples, so a group larger
    // than that has copies the expansion cannot name.  Rather than silently dropping them the row
    // says how many are unnamed.  Empty when the expansion already lists them all, which is the
    // common case and why the row is opt-in rather than always drawn.
    inline std::wstring SummarizeHiddenLocations(std::uint32_t locations, std::uint32_t listed)
    {
        if (listed >= locations) {
            return std::wstring{};
        }
        const std::uint32_t hidden = locations - listed;
        // Same floor test as SummarizeLocations: a group at the storage ceiling is a count the
        // engine stopped at, not a census, so the hidden remainder inherits that hedge.
        const bool floor = locations - 1u >= kSaturatedAdditionalLocations;
        // The row is a control, not a footnote: the sentence says what a click does so a member
        // that never expands on hover or scroll is still discoverable.  The count rides inside the
        // parentheses so the action and the remainder read as one line.
        return std::wstring{ floor ? L"点击展开更多（至少另有 " : L"点击展开更多（另有 " }
            + std::to_wstring(hidden) + L" 个文件）";
    }

    // The badge on a member of an open group that the neighbour plane named rather than the
    // content hash.  Exact copies and similar versions share one list and one set of verbs, so
    // this word is the only thing on screen that separates the two kinds.
    inline std::wstring const& SimilarMemberBadge()
    {
        static const std::wstring badge{ L"相似文件" };
        return badge;
    }

    // The counterpart of SimilarMemberBadge for a member that is the same bytes at another path.
    inline std::wstring const& ExactMemberBadge()
    {
        static const std::wstring badge{ L"相同文件" };
        return badge;
    }

    // The two totals one merged exact/similar list has to describe before every member is
    // materialized.  `sampledMembers` is what the current list actually holds (the batch's sample
    // page plus whatever the expansion caches answered) and `sampledSimilar` is how many of those
    // rows are near-duplicates.  `wireDuplicates` is the engine's census of additional exact
    // copies, which can exceed the sample page and therefore acts as a lower bound.
    //
    // `hit.similar` deliberately does not appear here.  A similar count is a promise that the
    // neighbour plane has members, not a set of rows this pass can draw: the similarity group is
    // enumerated lazily by a worker and arrives in SimilarCache, so before that answer the group
    // holds nothing to show.  Counting the unenumerated wire count as a hidden member drew
    // "点击展开更多，还有 1 个（含 1 个相似文件）" over an empty list, and that line could never
    // expand because no member existed behind it.  Similar members enter this census only through
    // `sampledSimilar`, i.e. once their rows are actually part of `sampledMembers`.
    struct MergedTotals
    {
        std::uint32_t members = 0;
        std::uint32_t similar = 0;
    };

    inline MergedTotals MergedMemberTotals(std::uint32_t sampledMembers,
        std::uint32_t sampledSimilar, std::uint32_t wireDuplicates) noexcept
    {
        constexpr std::uint32_t kMax = (std::numeric_limits<std::uint32_t>::max)();
        if (sampledSimilar > sampledMembers) {
            sampledSimilar = sampledMembers;
        }
        const std::uint32_t sampledExact = sampledMembers - sampledSimilar;
        const std::uint32_t exact =
            sampledExact > wireDuplicates ? sampledExact : wireDuplicates;
        // Saturation only matters if a corrupt or hostile reply names a wire census near u32::MAX
        // while the similar answer is also non-empty; a wrap into a small count would make the
        // overflow sentence claim a remainder that does not exist.
        const std::uint32_t members =
            sampledSimilar > kMax - exact ? kMax : exact + sampledSimilar;
        return MergedTotals{ members, sampledSimilar };
    }

    // How many member rows an open group draws right now.  A group opens with a bounded first page;
    // asking for the whole group (the overflow line) lifts the bound.  The parent row is not a
    // member and is not counted here.
    inline std::uint32_t VisibleMemberCount(std::uint32_t members, bool fullyExpanded) noexcept
    {
        if (fullyExpanded) {
            return members;
        }
        return members < kInitialExpandedMembers ? members : kInitialExpandedMembers;
    }

    // The trailing row of an open group whose members are not all on screen.  `hidden` counts every
    // member the group still has below the visible ones; `hiddenSimilar` counts how many of those
    // are near-duplicates rather than exact copies.  The sentence names both totals so the one list
    // never hides that it holds two kinds of member.
    inline std::wstring SummarizeHiddenMembers(std::uint32_t hidden, std::uint32_t hiddenSimilar)
    {
        if (hidden == 0) {
            return std::wstring{};
        }
        std::wstring text = L"点击展开更多，还有 " + std::to_wstring(hidden) + L" 个";
        if (hiddenSimilar != 0 && hiddenSimilar <= hidden) {
            text += L"（含 " + std::to_wstring(hiddenSimilar) + L" 个相似文件）";
        }
        return text;
    }

    // One merged exact+similar group reduced to what a single render pass may draw.  The parent row
    // names one location, so `listedExact` and `listedSimilar` are the member rows this pass can
    // actually materialize below it (the batch's sample page plus whatever expansion caches
    // answered), and `wireDuplicates` is the engine's census of additional exact copies.  Exact
    // rows are listed first, which is what lets the hidden-similar count be derived from the tail.
    //
    // This composition is the one thing the window and the regression probe must agree on: the
    // overflow sentence may name only members the expansion can produce, so a similar census never
    // enters the total before its rows exist, and the member count is a census floor rather than a
    // page size.  Keeping it here means a wire shape that used to draw a phantom line is testable
    // without a window, a daemon or a display.
    struct MergedPlan
    {
        // Member rows to draw this pass (never the parent row).
        std::uint32_t shown = 0;
        // Members left behind the overflow line.
        std::uint32_t hidden = 0;
        // How many of `hidden` are near-duplicates rather than exact copies.
        std::uint32_t hiddenSimilar = 0;
        // Empty when nothing is hidden; otherwise the exact sentence the trailing row shows.
        std::wstring overflow;
    };

    // Not noexcept: the returned sentence owns a string, and a failed allocation must surface to
    // the caller rather than terminate the window inside a render pass.
    inline MergedPlan PlanMergedGroup(std::uint32_t listedExact, std::uint32_t listedSimilar,
        std::uint32_t wireDuplicates, bool fullyExpanded)
    {
        MergedPlan plan;
        constexpr std::uint32_t kMax = (std::numeric_limits<std::uint32_t>::max)();
        // Both inputs are bounded by the wire (samples <= 3, similar <= u16), so the only way this
        // add can saturate is a hostile frame; saturate rather than wrap into a small count.
        const std::uint32_t listedMembers =
            listedSimilar > kMax - listedExact ? kMax : listedExact + listedSimilar;
        const MergedTotals totals =
            MergedMemberTotals(listedMembers, listedSimilar, wireDuplicates);
        // The first page bounds only what is drawn; the wire census can still exceed it, which is
        // exactly what the trailing line exists for.  Fully expanded draws every row in hand.
        plan.shown = fullyExpanded
            ? listedMembers
            : (listedMembers < kInitialExpandedMembers ? listedMembers : kInitialExpandedMembers);
        plan.hidden = totals.members > plan.shown ? totals.members - plan.shown : 0u;
        // Exact rows occupy the head of the list, so a page that stops inside the exact block
        // shows no similar row at all and every similar member is still hidden.
        const std::uint32_t exactShown = listedExact < plan.shown ? listedExact : plan.shown;
        const std::uint32_t similarShown =
            listedSimilar < plan.shown - exactShown ? listedSimilar : plan.shown - exactShown;
        const std::uint32_t similarHidden =
            totals.similar > similarShown ? totals.similar - similarShown : 0u;
        // A wire disagreement must not print "含 N 个相似文件" with N above the total; clamping
        // keeps the sentence a subset claim instead of suppressing it entirely.
        plan.hiddenSimilar = similarHidden < plan.hidden ? similarHidden : plan.hidden;
        plan.overflow = SummarizeHiddenMembers(plan.hidden, plan.hiddenSimilar);
        return plan;
    }

    // One physical location the wire named.  `key` is the caller's normalized path key, so this
    // header stays free of platform path rules; `objectId` is the engine's file identity.
    struct CopySample
    {
        std::uint64_t objectId = 0;
        std::wstring path;
        std::wstring name;
        std::wstring key;
    };

    // The rows an open group may add below its parent.  Guide 7.1 counts the parent row as one of
    // the physical locations, so the parent's own path must never come back as a child: that put
    // one file on screen twice and read as a failed dedupe.  Also dropped: a sample with no path
    // (nothing to open), a sample whose object id is the parent's (a nested configured root
    // naming the same file), and any key already listed.  A missing key falls back to the path so
    // two samples that describe the same location cannot both become rows.  The wire sends at most
    // kSaturatedAdditionalLocations samples, so the duplicate scan is bounded by that constant.
    inline std::vector<CopySample> ChildLocations(std::uint64_t parentObjectId,
        std::wstring const& parentKey, std::vector<CopySample> const& samples)
    {
        std::vector<CopySample> children;
        children.reserve(samples.size());
        for (CopySample const& sample : samples) {
            if (sample.path.empty() || sample.objectId == parentObjectId) {
                continue;
            }
            const std::wstring& identity = sample.key.empty() ? sample.path : sample.key;
            if (!parentKey.empty() && identity == parentKey) {
                continue;
            }
            bool listed = false;
            for (CopySample const& kept : children) {
                const std::wstring& keptIdentity = kept.key.empty() ? kept.path : kept.key;
                if (keptIdentity == identity) {
                    listed = true;
                    break;
                }
            }
            if (!listed) {
                children.push_back(sample);
            }
        }
        return children;
    }

    // Describe a group from the wire's additional-copy count.  Total for every value the u16 wire can
    // carry; anything wider saturates into the open-ended branch instead of wrapping into a count
    // that looks exact.
    inline Presentation Describe(std::uint32_t additionalLocations)
    {
        Presentation presentation;
        if (additionalLocations == 0) {
            return presentation;
        }
        presentation.aggregate = true;
        presentation.exact = additionalLocations < kSaturatedAdditionalLocations;
        presentation.locations = additionalLocations == std::numeric_limits<std::uint32_t>::max()
            ? std::numeric_limits<std::uint32_t>::max()
            : additionalLocations + 1u;
        presentation.badge = std::wstring(1, kMultiplicitySign)
            + std::to_wstring(presentation.locations)
            + (presentation.exact ? std::wstring{} : std::wstring(1, L'+'));
        presentation.summary = SummarizeLocations(presentation.locations);
        return presentation;
    }
}
