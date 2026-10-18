#include "pch.h"
#include "insights/Actions.h"

#include "insights/FileOperations.h"
#include "insights/Insights.h"
#include "insights/Workspace.h"

namespace omni::insights
{
    namespace
    {
        // The filter vocabulary is small on purpose: one token per concept, whitespace separated,
        // so the panel behaves like the query box (doc 8.1) instead of like a regex prompt.
        constexpr std::size_t MaxFilterTokens = 8;

        bool IsMediaKind(std::wstring const& kind)
        {
            return kind == L"video" || kind == L"audio";
        }

        // Trims and splits on ASCII space/control plus the ideographic space an IME leaves behind.
        // A full-width space is treated as a separator here and as content in a tag, which is the
        // conservative direction for both.
        bool IsBlank(wchar_t value)
        {
            return value <= L' ' || value == L'　';
        }

        // ASCII-only case folding.  Deliberately locale-free: the keyword vocabulary is ASCII and
        // a Chinese label has to be typed as itself, so folding can never make one Chinese token
        // match a different one.
        wchar_t Fold(wchar_t value)
        {
            return value >= L'A' && value <= L'Z' ? static_cast<wchar_t>(value + 32) : value;
        }

        std::wstring FoldCopy(std::wstring const& text)
        {
            std::wstring folded = text;
            for (wchar_t& character : folded) {
                character = Fold(character);
            }
            return folded;
        }

        bool FoldContains(std::wstring const& text, std::wstring const& foldedToken)
        {
            if (foldedToken.empty()) {
                return true;
            }
            if (foldedToken.size() > text.size()) {
                return false;
            }
            for (std::size_t start = 0; start + foldedToken.size() <= text.size(); ++start) {
                std::size_t matched = 0;
                while (matched < foldedToken.size()
                    && Fold(text[start + matched]) == foldedToken[matched]) {
                    ++matched;
                }
                if (matched == foldedToken.size()) {
                    return true;
                }
            }
            return false;
        }

        // Whitespace-separated, folded, capped.  An over-long filter is truncated rather than
        // refused: the box has its own MaxLength, and a pasted wall of text should simply narrow
        // to nothing instead of clearing the panel.
        std::vector<std::wstring> FilterTokens(std::wstring const& filter)
        {
            std::wstring const bounded = filter.size() > MaxActionFilterChars
                ? filter.substr(0, MaxActionFilterChars)
                : filter;
            std::vector<std::wstring> tokens;
            std::size_t index = 0;
            while (index < bounded.size() && tokens.size() < MaxFilterTokens) {
                while (index < bounded.size() && IsBlank(bounded[index])) {
                    ++index;
                }
                const std::size_t start = index;
                while (index < bounded.size() && !IsBlank(bounded[index])) {
                    ++index;
                }
                if (index > start) {
                    tokens.push_back(FoldCopy(bounded.substr(start, index - start)));
                }
            }
            return tokens;
        }

        bool MatchesTokens(std::vector<std::wstring> const& tokens, std::wstring const& primary,
            std::wstring const& secondary)
        {
            for (std::wstring const& token : tokens) {
                if (!FoldContains(primary, token) && !FoldContains(secondary, token)) {
                    return false;
                }
            }
            return true;
        }

        // UTF-8 length without encoding it: the wire limits are byte limits (messages.rs
        // MAX_FILE_TAG_LEN / MAX_LABEL_LEN) and the frame encoder uses WC_ERR_INVALID_CHARS, so a
        // string this function refuses is exactly a string the encoder would throw on.  An
        // unpaired surrogate is counted as three bytes -- the shape Windows would encode -- and
        // flagged, because the caller has to reject it rather than send a doomed frame.
        std::size_t Utf8Length(std::wstring const& text, bool& unpaired)
        {
            std::size_t bytes = 0;
            unpaired = false;
            for (std::size_t index = 0; index < text.size(); ++index) {
                const wchar_t code = text[index];
                if (code < 0x80u) {
                    bytes += 1u;
                    continue;
                }
                if (code < 0x800u) {
                    bytes += 2u;
                    continue;
                }
                if (code >= 0xD800 && code <= 0xDBFF) {
                    if (index + 1 < text.size() && text[index + 1] >= 0xDC00
                        && text[index + 1] <= 0xDFFF) {
                        bytes += 4u;
                        ++index;
                        continue;
                    }
                    unpaired = true;
                    bytes += 3u;
                    continue;
                }
                if (code >= 0xDC00 && code <= 0xDFFF) {
                    unpaired = true;
                    bytes += 3u;
                    continue;
                }
                bytes += 3u;
            }
            return bytes;
        }

        // Trims both ends and validates against a byte budget.  Tags and Collection titles share
        // this because the daemon stores both verbatim and keys on them: an untrimmed draft would
        // create a second "报告 " next to "报告", which the user then has to clean up by hand.
        TagDraftState NormalizeWithin(std::wstring const& text, std::wstring& normalized,
            std::size_t limit)
        {
            normalized.clear();
            std::size_t start = 0;
            std::size_t end = text.size();
            while (start < end && IsBlank(text[start])) {
                ++start;
            }
            while (end > start && IsBlank(text[end - 1])) {
                --end;
            }
            if (start >= end) {
                return TagDraftState::Blank;
            }
            std::wstring const trimmed = text.substr(start, end - start);
            bool unpaired = false;
            const std::size_t bytes = Utf8Length(trimmed, unpaired);
            if (unpaired) {
                return TagDraftState::InvalidUnicode;
            }
            if (bytes > limit) {
                return TagDraftState::TooLong;
            }
            normalized = trimmed;
            return TagDraftState::Ok;
        }

        class RowBuilder
        {
        public:
            bool Add(PanelAction action, ActionGroup group, wchar_t const* label,
                std::wstring detail, wchar_t const* keywords, ActionInput input,
                std::wstring argument)
            {
                if (rows_.size() >= MaxActionRows || label == nullptr || keywords == nullptr) {
                    return false;
                }
                ActionRow row;
                row.action = action;
                row.group = group;
                row.label = Clamp(label, MaxActionLabelChars);
                // The argument is payload, not display: it is never clamped, or removing a tag
                // would ask the daemon for a tag that does not exist.
                row.detail = Clamp(detail, MaxActionDetailChars);
                row.keywords = Clamp(keywords, MaxActionDetailChars);
                row.input = input;
                row.argument = std::move(argument);
                rows_.push_back(std::move(row));
                return true;
            }

            bool Full() const
            {
                return rows_.size() >= MaxActionRows;
            }

            std::vector<ActionRow> Take()
            {
                return std::move(rows_);
            }

        private:
            std::vector<ActionRow> rows_;
        };
    }

    std::vector<ActionRow> BuildActionRows(ActionSubject const& subject)
    {
        RowBuilder rows;
        // A hit without a physical path has nothing to open, reveal or attach personal state to;
        // it keeps only the index-side actions.
        const bool usable = !subject.path.empty();
        // Doc 35 / 66: an offline source still exists in the index, so browsing and personal state
        // stay available, and everything that would have to read the file does not get a row.
        const bool readable = usable && !subject.offline;

        // Band 1 (doc 76): get at this object.
        if (readable && subject.canOpen) {
            rows.Add(PanelAction::Open, ActionGroup::Open, L"打开", std::wstring{},
                L"open launch run", ActionInput::None, std::wstring{});
        }
        if (readable && subject.canOpen && IsMediaKind(subject.kind)
            && subject.timestampSeconds.has_value()) {
            // 40.3: the panel jumps to the matched scene instead of restarting playback.
            rows.Add(PanelAction::PlayFromHit, ActionGroup::Open, L"从命中位置播放",
                FormatSeconds(*subject.timestampSeconds),
                L"play from hit seek timestamp resume", ActionInput::None,
                std::wstring{});
        }
        if (readable) {
            rows.Add(PanelAction::QuickLook, ActionGroup::Open, L"快速预览", std::wstring{},
                L"quick look preview inspect space", ActionInput::None, std::wstring{});
        }
        if (usable && subject.canReveal) {
            rows.Add(PanelAction::Reveal, ActionGroup::Open, L"在资源管理器中显示", std::wstring{},
                L"reveal in explorer show containing folder", ActionInput::None, std::wstring{});
        }
        if (usable) {
            rows.Add(PanelAction::CopyPath, ActionGroup::Open, L"复制路径", subject.path,
                L"copy path full location", ActionInput::None, std::wstring{});
        }
        if (!subject.name.empty()) {
            rows.Add(PanelAction::CopyName, ActionGroup::Open, L"复制名称", subject.name,
                L"copy name filename title", ActionInput::None, std::wstring{});
        }
        if (subject.hasMatchEvidence) {
            rows.Add(PanelAction::CopyMatch, ActionGroup::Open, L"复制命中片段", std::wstring{},
                L"copy match snippet evidence excerpt", ActionInput::None, std::wstring{});
        }

        // Band 2: keep searching from here (doc 17 / 62 / 63).
        if (usable) {
            rows.Add(PanelAction::FindSimilar, ActionGroup::Discover, L"找相似", std::wstring{},
                L"find similar like this related visual", ActionInput::None, std::wstring{});
        }
        // A directory hit searches inside itself; a file hit searches the folder holding it.
        std::wstring const folder = subject.directory ? subject.path : ParentDirectory(subject.path);
        if (!folder.empty()) {
            rows.Add(PanelAction::SearchFolder, ActionGroup::Discover,
                subject.directory ? L"在这个文件夹内搜索" : L"搜索这个文件夹", folder,
                L"search this folder within directory scope location", ActionInput::None, folder);
        }
        if (subject.hasDate) {
            rows.Add(PanelAction::SearchSameDate, ActionGroup::Discover, L"搜索同一天的文件",
                std::wstring{}, L"search same date day around time timeline", ActionInput::None,
                std::wstring{});
        }
        if (subject.duplicates > 0u) {
            // 13: the count is the point of the row, so it lives in the label.
            std::wstring label = L"查看重复项 (";
            label += std::to_wstring(static_cast<unsigned int>(subject.duplicates));
            label += L")";
            rows.Add(PanelAction::ShowDuplicates, ActionGroup::Discover, label.c_str(),
                std::wstring{}, L"show duplicates versions copies group exact",
                ActionInput::None, std::wstring{});
        }

        // Band 3: the personal plane (doc 25 / 68) keys on the physical path.
        if (usable) {
            rows.Add(PanelAction::Favorite, ActionGroup::Personal, FavoriteActionLabel(subject.favorite),
                std::wstring{}, L"favorite pin star unpin", ActionInput::None, std::wstring{});
            rows.Add(PanelAction::AddToCollection, ActionGroup::Personal, L"加入集合…",
                std::wstring{}, L"add to collection group list", ActionInput::Choices,
                std::wstring{});
            rows.Add(PanelAction::AddTag, ActionGroup::Personal, L"添加标签…", std::wstring{},
                L"add tag label new", ActionInput::Tag, std::wstring{});
            // One row per existing tag, and only while the panel still has room: the cap is what
            // keeps a file tagged two hundred times from producing a two-hundred-row panel.
            for (std::wstring const& tag : subject.tags) {
                if (rows.Full() || tag.empty()) {
                    break;
                }
                std::wstring label = L"取消标签「";
                label += tag;
                label += L"」";
                rows.Add(PanelAction::RemoveTag, ActionGroup::Personal, label.c_str(),
                    std::wstring{}, L"remove tag untag delete label", ActionInput::None, tag);
            }
        }

        // Band 4: platform actions (doc 65 / 76 / 80).
        if (readable && subject.canOpenWith) {
            rows.Add(PanelAction::OpenWith, ActionGroup::System, L"打开方式…", std::wstring{},
                L"open with another app choose default program", ActionInput::None, std::wstring{});
        }
        if (usable && !subject.offline && subject.canProperties) {
            rows.Add(PanelAction::Properties, ActionGroup::System, L"属性", std::wstring{},
                L"properties details information dialog", ActionInput::None, std::wstring{});
        }
        // Doc 66 operations on the object itself.  Label, count suffix and filter vocabulary all
        // come from insights::FileOperation*, so the row, the confirmation it opens and the plan
        // the executor builds cannot drift into three different names for one action.
        std::size_t const selected = subject.selectionCount > 0u
            ? static_cast<std::size_t>(subject.selectionCount)
            : 1u;
        // A rename acts on exactly one object -- insights::PlanRename refuses a batch -- so the row
        // is not offered for a multi-selection rather than offered and refused.  The current name
        // goes on the second line because "rename this" is a question about a name.
        if (readable && !subject.readOnly && subject.canRename && selected == 1u) {
            std::wstring const label = FileOperationLabel(FileOperation::Rename, selected);
            std::wstring const keywords = FileOperationKeywords(FileOperation::Rename);
            rows.Add(PanelAction::Rename, ActionGroup::System, label.c_str(), subject.name,
                keywords.c_str(), ActionInput::Name, std::wstring{});
        }
        // A copy only reads the source, so read-only is not a reason to hide it; offline is,
        // because there is nothing here to read.
        if (readable && subject.canCopy) {
            std::wstring const label = FileOperationLabel(FileOperation::Copy, selected);
            std::wstring const keywords = FileOperationKeywords(FileOperation::Copy);
            rows.Add(PanelAction::CopyTo, ActionGroup::System, label.c_str(), std::wstring{},
                keywords.c_str(), ActionInput::None, std::wstring{});
        }
        // A move removes the original, so it needs a source volume that accepts writes.
        if (readable && !subject.readOnly && subject.canMove) {
            std::wstring const label = FileOperationLabel(FileOperation::Move, selected);
            std::wstring const keywords = FileOperationKeywords(FileOperation::Move);
            rows.Add(PanelAction::MoveTo, ActionGroup::System, label.c_str(), std::wstring{},
                keywords.c_str(), ActionInput::None, std::wstring{});
        }
        // The link is written into the folder the user picks next, so neither an offline source nor
        // a read-only source volume is a reason to hide it: insights::PlanShortcut keeps it because
        // a shortcut to a share that comes back is worth having (doc 66).
        if (usable && subject.canShortcut) {
            std::wstring const label = FileOperationLabel(FileOperation::Shortcut, selected);
            std::wstring const keywords = FileOperationKeywords(FileOperation::Shortcut);
            rows.Add(PanelAction::Shortcut, ActionGroup::System, label.c_str(), std::wstring{},
                keywords.c_str(), ActionInput::None, std::wstring{});
        }
        // Last of the band because it is the only one that destroys anything.
        if (readable && !subject.readOnly && subject.canRecycle) {
            std::wstring const label = FileOperationLabel(FileOperation::Recycle, selected);
            std::wstring const keywords = FileOperationKeywords(FileOperation::Recycle);
            rows.Add(PanelAction::Recycle, ActionGroup::System, label.c_str(), std::wstring{},
                keywords.c_str(), ActionInput::None, std::wstring{});
        }
        if (usable && subject.canSystemMenu) {
            rows.Add(PanelAction::SystemMenu, ActionGroup::System, L"系统菜单", std::wstring{},
                L"system context menu shell", ActionInput::None, std::wstring{});
        }

        return rows.Take();
    }

    std::vector<ActionRow> FilterActionRows(std::vector<ActionRow> const& rows,
        std::wstring const& filter)
    {
        const std::vector<std::wstring> tokens = FilterTokens(filter);
        std::vector<ActionRow> kept;
        if (tokens.empty()) {
            // Blank means "show everything", which is the whole point of opening the panel with a
            // keystroke instead of a menu.
            kept.assign(rows.begin(), rows.end());
            return kept;
        }
        for (ActionRow const& row : rows) {
            if (kept.size() >= MaxActionRows) {
                break;
            }
            if (MatchesTokens(tokens, row.label, row.keywords)) {
                kept.push_back(row);
            }
        }
        return kept;
    }

    std::wstring ActionPanelHeader(std::wstring const& name)
    {
        std::wstring header = L"“";
        header += Clamp(name, MaxActionLabelChars);
        header += L"” 的可用动作";
        return Clamp(header, MaxCrumbChars);
    }

    wchar_t const* ActionOfflineHint()
    {
        // A shortcut is named because it survives the offline rule on purpose: the link is written
        // where the user chooses and only points at the source, so it works again when the share does.
        return L"来源当前离线，只提供定位、复制、索引内的动作与快捷方式。";
    }

    wchar_t const* ActionReadOnlyHint()
    {
        return L"该卷只读，改名、移动与回收站不可用。";
    }

    TagDraftState NormalizeTagDraft(std::wstring const& draft, std::wstring& normalized)
    {
        return NormalizeWithin(draft, normalized, MaxTagBytes);
    }

    bool NormalizeCollectionTitle(std::wstring const& draft, std::wstring& normalized)
    {
        return NormalizeWithin(draft, normalized, MaxCollectionTitleBytes) == TagDraftState::Ok;
    }

    bool CollectionTitleIsUsable(std::wstring const& title)
    {
        std::wstring ignored;
        return NormalizeCollectionTitle(title, ignored);
    }

    std::wstring CollectionChoiceLabel(std::wstring const& title, std::int64_t memberCount,
        bool member)
    {
        // A Collection without a title should not exist, but the row still has to say what it is.
        std::wstring label = title.empty() ? std::wstring{ L"未命名集合" } : title;
        if (member) {
            label += L" · 已加入";
        }
        else if (memberCount > 0) {
            label += L" · ";
            label += std::to_wstring(static_cast<long long>(memberCount));
            label += L" 项";
        }
        return Clamp(label, MaxActionLabelChars);
    }

    std::vector<CollectionChoice> BuildCollectionChoices(
        std::vector<omni::ipc::CollectionInfo> const& all,
        std::vector<omni::ipc::CollectionInfo> const& mine,
        std::wstring const& filter)
    {
        // One less than the cap so the caller can append the synthetic create row inside the
        // bound instead of behind it.
        const std::size_t limit = MaxActionChoices > 0u ? MaxActionChoices - 1u : 0u;
        const std::vector<std::wstring> tokens = FilterTokens(filter);
        std::vector<CollectionChoice> choices;
        for (omni::ipc::CollectionInfo const& collection : all) {
            if (choices.size() >= limit) {
                break;
            }
            if (collection.title.empty()) {
                continue;
            }
            bool member = false;
            for (omni::ipc::CollectionInfo const& current : mine) {
                if (current.id == collection.id && collection.id != 0) {
                    member = true;
                    break;
                }
            }
            std::wstring const label = CollectionChoiceLabel(collection.title,
                collection.memberCount, member);
            if (!MatchesTokens(tokens, label, collection.title)) {
                continue;
            }
            choices.push_back(CollectionChoice{ collection.id, label, member, false });
        }
        // A member the panel view does not list is still worth offering: the two daemon answers
        // come from separate queries, and dropping a Collection here would make it impossible to
        // leave.  Ids already emitted are not repeated.
        for (omni::ipc::CollectionInfo const& collection : mine) {
            if (choices.size() >= limit) {
                break;
            }
            if (collection.title.empty() || collection.id == 0) {
                continue;
            }
            bool seen = false;
            for (CollectionChoice const& choice : choices) {
                if (choice.id == collection.id) {
                    seen = true;
                    break;
                }
            }
            if (seen) {
                continue;
            }
            std::wstring const label = CollectionChoiceLabel(collection.title, 0, true);
            if (!MatchesTokens(tokens, label, collection.title)) {
                continue;
            }
            choices.push_back(CollectionChoice{ collection.id, label, true, false });
        }
        return choices;
    }

    std::wstring CreateCollectionLabel(std::wstring const& draft)
    {
        std::wstring title;
        if (NormalizeWithin(draft, title, MaxCollectionTitleBytes) != TagDraftState::Ok) {
            // Activating the row before typing anything must still be explicable, so the row says
            // what it does and the window refuses the empty title with a hint.
            return std::wstring{ L"新建集合并加入…" };
        }
        return Clamp(L"新建集合「" + title + L"」并加入", MaxActionLabelChars);
    }
}