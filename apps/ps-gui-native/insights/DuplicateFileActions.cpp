#include "pch.h"
#include "DuplicateFileActions.h"

namespace omni::insights::duplicates
{
    std::wstring DuplicateLocationKey(DuplicateLocation const& location)
    {
        return location.key.empty() ? location.path : location.key;
    }

    DuplicateActionPlan PlanDuplicateAction(DuplicateActionInput const& input)
    {
        DuplicateActionPlan plan;
        plan.action = input.action;
        plan.kind = input.kind;
        const bool similar = input.kind == DuplicateGroupKind::Similar;

        // Nothing names a file, so nothing may be deleted.  This is a refusal rather than a
        // trivially-allowed empty batch: an empty Recycle call is indistinguishable to the user
        // from a group that silently lost its members.
        if (input.locations.empty()) {
            plan.refusal = similar ? L"相似组中没有可操作的物理文件"
                                   : L"重复组中没有可操作的物理文件";
            return plan;
        }
        // The window may hand in the parent row plus every expanded child, and a corrupt frame may
        // claim more rows than the engine can produce.  The bound is checked before any per-row
        // work so the dedupe below stays O(kMaxDuplicateActionInputs^2).
        if (input.locations.size() > kMaxDuplicateActionInputs) {
            plan.refusal = similar ? L"相似组位置数量超出可处理上限"
                                   : L"重复组位置数量超出可处理上限";
            return plan;
        }
        if (input.currentKey.empty()) {
            plan.refusal = L"当前文件路径无效";
            return plan;
        }

        std::vector<DuplicateLocation> known;
        known.reserve(input.locations.size());
        bool truncated = false;
        for (DuplicateLocation const& location : input.locations) {
            // A sample with no path names nothing to open or delete.
            if (location.path.empty()) {
                continue;
            }
            const std::wstring key = DuplicateLocationKey(location);
            if (key.empty()) {
                continue;
            }
            bool alreadyListed = false;
            for (DuplicateLocation const& kept : known) {
                if (DuplicateLocationKey(kept) == key) {
                    alreadyListed = true;
                    break;
                }
            }
            if (alreadyListed) {
                continue;
            }
            // Past the engine's member ceiling the remaining rows are dropped, and the plan says
            // so instead of pretending the list is complete.
            if (known.size() >= kMaxDuplicateActionLocations) {
                truncated = true;
                break;
            }
            known.push_back(location);
        }

        plan.knownLocations = known.size();
        plan.truncated = truncated;
        if (known.empty()) {
            plan.refusal = similar ? L"相似组中没有可操作的物理文件"
                                   : L"重复组中没有可操作的物理文件";
            return plan;
        }

        // The menu was opened on one physical location.  If that location is not among the known
        // members, the group the menu captured is not the group the answer now describes, and a
        // delete would act on a file the user did not point at.
        std::size_t current = known.size();
        for (std::size_t index = 0; index < known.size(); ++index) {
            if (DuplicateLocationKey(known[index]) == input.currentKey) {
                current = index;
                break;
            }
        }
        if (current == known.size()) {
            plan.refusal = similar ? L"当前文件不在该相似组中"
                                   : L"当前文件不在该重复组中";
            return plan;
        }

        // A batch verb claims to remove every location the group has, so it needs a census, not a
        // sample list.  Three independent things can make the known list smaller than the group:
        // the search reply only carried samples, the engine stopped storing members at its ceiling,
        // or the list was cut at kMaxDuplicateActionLocations.  Equality is required rather than
        // "at least" because a longer list than the engine's own count means rows from a different
        // group leaked in, and deleting those would be worse than refusing.  A one-member census is
        // still a census: the batch verb below then refuses because there is nothing else to
        // remove, which is the honest answer instead of "the list is not fully expanded yet".
        plan.knownComplete = input.expansionComplete
            && !input.groupSaturated
            && !truncated
            && input.declaredTotal <= kMaxDuplicateActionLocations
            && known.size() == input.declaredTotal;

        const bool batch = input.action != DuplicateAction::DeleteCurrent;
        if (batch && !plan.knownComplete) {
            // At the engine's ceiling the count is "at least", so no batch verb can honestly name
            // every member; the single-file command remains as the honest option.
            const bool saturated = input.groupSaturated;
            if (similar) {
                plan.refusal = saturated
                    ? L"相似组超出可枚举上限，批量删除会漏删未列出的位置；请逐项删除"
                    : L"相似组位置尚未全部列出，无法批量删除；请先展开全部相似版本";
            }
            else {
                plan.refusal = saturated
                    ? L"重复组超出可枚举上限，批量删除会漏删未列出的位置；请逐项删除"
                    : L"重复组位置尚未全部列出，无法批量删除；请先展开全部重复";
            }
            // Only the sample-only case is recoverable by asking the engine.  A saturated group or
            // a list that disagrees with the census stays refused even after an expansion answer.
            // Similar groups have no engine token census, so the caller must finish its own
            // enumeration before re-entering; it never retries through the duplicate path.
            plan.needsCensus = !similar && !saturated && !input.expansionComplete;
            return plan;
        }

        plan.targets.reserve(known.size());
        for (std::size_t index = 0; index < known.size(); ++index) {
            if (input.action == DuplicateAction::DeleteCurrent && index != current) {
                continue;
            }
            if (input.action == DuplicateAction::DeleteOtherCopies && index == current) {
                continue;
            }
            plan.targets.push_back(known[index]);
        }

        if (plan.targets.empty()) {
            plan.refusal = similar ? L"没有其他相似版本可删除"
                                   : L"没有其他重复文件可删除";
            return plan;
        }
        plan.allowed = true;
        return plan;
    }
}
