#include "pch.h"
#include "insights/FileOperations.h"

#include "insights/Insights.h"

#include <array>

namespace omni::insights
{
    namespace
    {
        wchar_t const* const TitleRename = L"重命名";
        wchar_t const* const TitleCopy = L"复制到…";
        wchar_t const* const TitleMove = L"移动到…";
        wchar_t const* const TitleRecycle = L"移到回收站";
        wchar_t const* const TitleShortcut = L"创建快捷方式";

        wchar_t const* const PhrasePermanent = L"永久删除";

        wchar_t const* const RefuseNoTargets = L"还没有选中要操作的文件。";
        wchar_t const* const RefuseTooManyTargets
            = L"一次最多处理这么多项，请先减少选择。";
        wchar_t const* const RefuseNoPath
            = L"选中的项目里没有可用的物理路径，不能确认要操作哪个对象。";
        wchar_t const* const RefuseOfflineRead
            = L"所在位置当前离线，这个操作需要读到你选的文件。";
        wchar_t const* const RefuseOfflineWrite
            = L"所在位置当前离线，无法在那里改名、移动或删除。";
        wchar_t const* const RefuseSourceReadOnly
            = L"所在位置是只读的，不能改名、移动或删除。";
        wchar_t const* const RefuseDestinationReadOnly
            = L"目标文件夹是只读的，写不进去。";
        wchar_t const* const RefuseRenameMany
            = L"重命名一次只对一个对象有效，先只选一个。";
        wchar_t const* const RefuseIntoItself
            = L"不能把一个文件夹放进它自己里面。";
        wchar_t const* const RefuseAlreadyThere
            = L"选中的对象已经在目标文件夹里了。";

        wchar_t const* const ReasonNameEmpty = L"名称不能是空的。";
        wchar_t const* const ReasonNameTooLong = L"名称太长了，换一个短一点的。";
        wchar_t const* const ReasonNameSeparator = L"名称里不能包含路径分隔符。";
        wchar_t const* const ReasonNameIllegal
            = L"名称里含有这个文件系统不接受的字符。";
        wchar_t const* const ReasonNameTrailingDot = L"名称不能以点号结尾。";
        wchar_t const* const ReasonNameReserved
            = L"这个名称是系统保留的设备名，换一个。";
        wchar_t const* const ReasonNameUnchanged = L"名称没有变化。";
        wchar_t const* const ReasonNameCollision
            = L"同一个文件夹里已经有同名的项目。";

        wchar_t const* const NoteRecycle
            = L"这些项目会移到回收站，之后还能从回收站还原。";
        wchar_t const* const NotePermanent
            = L"这些项目不进回收站，删除之后无法从回收站还原。";

        // ASCII-only folding, as everywhere in insights/: the comparison has to mean the same
        // thing on every machine, and a Chinese name only ever equals itself.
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

        bool Blank(wchar_t value)
        {
            return value <= L' ' || value == L'　';
        }

        std::wstring TrimBlanks(std::wstring const& text)
        {
            std::size_t begin = 0;
            while (begin < text.size() && Blank(text[begin])) {
                ++begin;
            }
            std::size_t end = text.size();
            while (end > begin && Blank(text[end - 1])) {
                --end;
            }
            return text.substr(begin, end - begin);
        }

        // Both separators count in the prefix tests below.  Each caller of those only ever refuses
        // an operation, so being stricter than the host file system is the safe direction: the
        // worst case is refusing to move a folder whose name contains a backslash on a POSIX
        // volume, never moving something the user did not ask for.
        bool IsSeparator(wchar_t value)
        {
            return value == L'/' || value == L'\\';
        }

        // Whether the volume tells "Notes" and "notes" apart.
        bool CaseSensitive(NameRuleSet rules)
        {
            return rules == NameRuleSet::Posix;
        }

        // Case folding is a property of the volume, so a folded copy of a name means "the same name
        // as far as this volume is concerned".
        std::wstring FoldName(std::wstring const& text, NameRuleSet rules)
        {
            return CaseSensitive(rules) ? text : FoldCopy(text);
        }

        // The characters a Windows file system rejects, plus the control range.  A colon is on the
        // list twice over: it separates a drive, and it opens an alternate data stream.
        bool IsIllegalInName(wchar_t value)
        {
            switch (value) {
            case L'<':
            case L'>':
            case L':':
            case L'"':
            case L'/':
            case L'\\':
            case L'|':
            case L'?':
            case L'*':
                return true;
            default:
                break;
            }
            return value < 0x20;
        }

        // The two characters no POSIX file may contain.  Everything else a Windows name has to
        // avoid is legal here, including a backslash and a control character.
        bool IllegalUnderPosix(wchar_t value)
        {
            return value == L'/' || value == L'\0';
        }

        bool Illegal(wchar_t value, NameRuleSet rules)
        {
            return rules == NameRuleSet::Posix ? IllegalUnderPosix(value) : IsIllegalInName(value);
        }

        // Only the separator the volume actually honours can turn a name into a path.  On POSIX
        // a file may legitimately be named "back\slash", so refusing it there would deny the
        // user a name they are allowed to have; on Windows both spellings open a path.  The
        // prefix tests above keep using IsSeparator, where being stricter is the safe
        // direction because those tests can only ever refuse an operation.
        bool SeparatorUnder(wchar_t value, NameRuleSet rules)
        {
            return rules == NameRuleSet::Posix ? value == L'/' : IsSeparator(value);
        }

        // Device names are reserved with or without an extension, so the caller passes the part
        // before the first dot, folded.  COM0/LPT0 are not in the published list and Windows
        // rejects them anyway: a conservative answer costs the user one retry instead of a shell
        // error dialog.
        bool IsReservedDevice(std::wstring const& foldedStem)
        {
            static constexpr std::array<wchar_t const*, 24> const names{
                L"con", L"prn", L"aux", L"nul",
                L"com0", L"com1", L"com2", L"com3", L"com4",
                L"com5", L"com6", L"com7", L"com8", L"com9",
                L"lpt0", L"lpt1", L"lpt2", L"lpt3", L"lpt4",
                L"lpt5", L"lpt6", L"lpt7", L"lpt8", L"lpt9",
            };
            for (wchar_t const* const candidate : names) {
                if (foldedStem == candidate) {
                    return true;
                }
            }
            return false;
        }

        // Folded, separator-normalised, with trailing separators removed, so "C:\Work", "C:/Work/"
        // and "c:\work" all compare equal.  A drive root keeps its colon, which still prefix-matches
        // its own children.  Only the volume's own separator folds: on a POSIX volume a backslash is
        // an ordinary character of a name, and folding it as well would make "/a/b\c" and "/a/b/c"
        // look like one object -- exactly the mistake a delete confirmation must not make.
        std::wstring FoldPath(std::wstring const& path, NameRuleSet rules)
        {
            wchar_t const separator = rules == NameRuleSet::Posix ? L'/' : L'\\';
            std::wstring folded;
            folded.reserve(path.size());
            for (wchar_t const character : path) {
                folded.push_back(character == L'/' || character == separator
                    ? separator
                    : (CaseSensitive(rules) ? character : Fold(character)));
            }
            while (folded.size() > 1u && folded.back() == separator) {
                folded.pop_back();
            }
            return folded;
        }

        // Equality counts: "move Work into Work" is the same mistake as "move Work into Work\sub".
        bool SameOrWithin(std::wstring const& outer, std::wstring const& inner,
            NameRuleSet rules)
        {
            std::wstring const a = FoldPath(outer, rules);
            std::wstring const b = FoldPath(inner, rules);
            if (a.empty() || b.size() < a.size()) {
                return false;
            }
            if (b.compare(0, a.size(), a) != 0) {
                return false;
            }
            return b.size() == a.size() || IsSeparator(b[a.size()]);
        }

        std::wstring NumberedLine(std::size_t index, std::wstring const& text)
        {
            return std::to_wstring(index) + L". " + text;
        }

        std::wstring CountSuffix(std::size_t count)
        {
            return L"（" + std::to_wstring(count) + L" 项）";
        }

        // Only Copy, Move and Shortcut reach this, so no arm is a placeholder.
        std::wstring DestinationNote(FileOperation operation, std::wstring const& destination,
            std::size_t count)
        {
            std::wstring const counted = std::to_wstring(count) + L" 项";
            if (operation == FileOperation::Copy) {
                return L"复制 " + counted + L" 到 " + destination + L"，原文件保持不变。";
            }
            if (operation == FileOperation::Move) {
                return L"移动 " + counted + L" 到 " + destination + L"，原位置不再保留它们。";
            }
            return L"在 " + destination + L" 创建 " + counted
                + L" 快捷方式，原文件保持不变。";
        }

        // Physical paths for a destructive confirmation, names otherwise.  Capped, with the rest
        // counted out loud rather than left out silently (repo rule 1).
        void AppendTargetLines(std::vector<FileOperationTarget> const& targets,
            FileOperationPlan& plan, bool usePaths)
        {
            std::size_t const shown = targets.size() < MaxOperationLines
                ? targets.size()
                : MaxOperationLines;
            for (std::size_t index = 0; index < shown; ++index) {
                std::wstring const& value = usePaths
                    ? targets[index].path
                    : targets[index].name;
                plan.lines.push_back(
                    Clamp(NumberedLine(index + 1u, value), MaxOperationLineChars));
            }
            plan.truncated = targets.size() > shown;
            if (plan.truncated) {
                plan.lines.push_back(Clamp(L"其余 "
                    + std::to_wstring(targets.size() - shown) + L" 项未列出。",
                    MaxOperationLineChars));
            }
        }

        void PlanRename(FileOperationRequest const& request,
            std::vector<FileOperationTarget> const& targets, FileOperationPlan& plan)
        {
            if (targets.size() != 1u) {
                plan.refusal = RefuseRenameMany;
                return;
            }
            if (request.sourceOffline) {
                plan.refusal = RefuseOfflineWrite;
                return;
            }
            if (request.sourceReadOnly) {
                plan.refusal = RefuseSourceReadOnly;
                return;
            }
            NameCheck const check = CheckFileName(request.newName, targets[0].name,
                request.siblingNames, request.siblingToKeep, request.nameRules);
            if (!check.Accepted()) {
                plan.refusal = check.message;
                return;
            }
            // A rename touches one object the row already names, is reversible, and shows both the
            // physical path and the new name on the row itself, so it does not need a modal.
            AppendTargetLines(targets, plan, true);
            plan.lines.push_back(
                Clamp(L"新名称：" + check.name, MaxOperationLineChars));
            plan.allowed = true;
        }

        void PlanTransfer(FileOperationRequest const& request,
            std::vector<FileOperationTarget> const& targets, FileOperationPlan& plan)
        {
            bool const move = request.operation == FileOperation::Move;
            if (request.sourceOffline) {
                plan.refusal = move ? RefuseOfflineWrite : RefuseOfflineRead;
                return;
            }
            if (request.destination.empty()) {
                plan.needsDestination = true;
                return;
            }
            if (request.destinationReadOnly) {
                plan.refusal = RefuseDestinationReadOnly;
                return;
            }
            if (move && request.sourceReadOnly) {
                // A copy only reads the source, so a read-only volume is fine there; a move also
                // has to remove the original.
                plan.refusal = RefuseSourceReadOnly;
                return;
            }
            for (FileOperationTarget const& target : targets) {
                if (target.directory && SameOrWithin(target.path, request.destination,
                    request.nameRules)) {
                    plan.refusal = RefuseIntoItself;
                    return;
                }
            }
            if (move) {
                bool everyOne = true;
                for (FileOperationTarget const& target : targets) {
                    if (FoldPath(ParentDirectory(target.path), request.nameRules)
                        != FoldPath(request.destination, request.nameRules)) {
                        everyOne = false;
                        break;
                    }
                }
                if (everyOne) {
                    plan.refusal = RefuseAlreadyThere;
                    return;
                }
            }
            // Doc 64: a move is not a delete, but it leaves the source folder different from how
            // the user found it, so it is still confirmed.  A copy destroys nothing.
            plan.needsConfirmation = move;
            AppendTargetLines(targets, plan, false);
            plan.lines.push_back(Clamp(
                DestinationNote(request.operation, request.destination, targets.size()),
                MaxOperationLineChars));
            plan.allowed = true;
        }

        void PlanShortcut(FileOperationRequest const& request,
            std::vector<FileOperationTarget> const& targets, FileOperationPlan& plan)
        {
            // The shortcut is written into the destination and only points at the source, so an
            // offline source is still worth pinning: the link becomes live when the share is.
            if (request.destination.empty()) {
                plan.needsDestination = true;
                return;
            }
            if (request.destinationReadOnly) {
                plan.refusal = RefuseDestinationReadOnly;
                return;
            }
            AppendTargetLines(targets, plan, false);
            plan.lines.push_back(Clamp(
                DestinationNote(request.operation, request.destination, targets.size()),
                MaxOperationLineChars));
            plan.allowed = true;
        }

        void PlanRecycle(FileOperationRequest const& request,
            std::vector<FileOperationTarget> const& targets, FileOperationPlan& plan)
        {
            if (request.sourceOffline) {
                plan.refusal = RefuseOfflineWrite;
                return;
            }
            if (request.sourceReadOnly) {
                plan.refusal = RefuseSourceReadOnly;
                return;
            }
            plan.destructive = true;
            plan.needsConfirmation = true;
            // Doc 66: one line per physical object, because "the same content" is not a thing a
            // user can be asked to delete as a single idea (doc 13.6).
            AppendTargetLines(targets, plan, true);
            if (request.permanent) {
                plan.requiresTypedPhrase = true;
                plan.typedPhrase = PhrasePermanent;
                plan.phraseSatisfied = TrimBlanks(request.typedPhrase) == plan.typedPhrase;
                plan.lines.push_back(Clamp(NotePermanent, MaxOperationLineChars));
            }
            else {
                plan.phraseSatisfied = true;
                plan.lines.push_back(Clamp(NoteRecycle, MaxOperationLineChars));
            }
            plan.allowed = true;
        }
    }

    std::size_t FileNameStemLength(std::wstring const& name, bool directory)
    {
        if (directory) {
            return name.size();
        }
        // The dot only starts an extension when something precedes it, so ".gitignore" selects
        // whole and "report.final.docx" selects "report.final".
        std::size_t const dot = name.rfind(L'.');
        if (dot == std::wstring::npos || dot == 0u) {
            return name.size();
        }
        return dot;
    }

    NameCheck CheckFileName(std::wstring const& candidate, std::wstring const& currentName,
        std::vector<std::wstring> const& siblingNames, std::wstring const& siblingToKeep,
        NameRuleSet rules)
    {
        NameCheck check;
        std::wstring const trimmed = TrimBlanks(candidate);
        if (trimmed.empty()) {
            check.rejection = NameRejection::Empty;
            check.message = ReasonNameEmpty;
            return check;
        }
        // Length first: everything below works on the whole string, and a pasted wall of text
        // should cost one comparison rather than three passes.
        if (trimmed.size() > MaxFileNameChars) {
            check.rejection = NameRejection::TooLong;
            check.message = ReasonNameTooLong;
            return check;
        }
        for (wchar_t const character : trimmed) {
            if (SeparatorUnder(character, rules)) {
                // A name is one component.  Accepting the volume's separator would turn a
                // rename into the move the user did not ask for.
                check.rejection = NameRejection::PathSeparator;
                check.message = ReasonNameSeparator;
                return check;
            }
            if (Illegal(character, rules)) {
                check.rejection = NameRejection::IllegalCharacter;
                check.message = ReasonNameIllegal;
                return check;
            }
        }
        if (rules == NameRuleSet::Windows && trimmed.back() == L'.') {
            // Trailing blanks were already trimmed, so only the dot can still hide here.  NTFS
            // drops it silently, which would make the rendered name a lie.
            check.rejection = NameRejection::TrailingDot;
            check.message = ReasonNameTrailingDot;
            return check;
        }
        // Windows reserves a device name with or without an extension; POSIX does not have the
        // concept, so "nul" and "com1.txt" are names like any other.
        std::wstring const folded = FoldName(trimmed, rules);
        if (rules == NameRuleSet::Windows) {
            std::size_t const stop = folded.find(L'.');
            std::wstring const stem = folded.substr(0,
                stop == std::wstring::npos ? folded.size() : stop);
            if (IsReservedDevice(stem)) {
                check.rejection = NameRejection::ReservedDevice;
                check.message = ReasonNameReserved;
                return check;
            }
        }
        if (trimmed == currentName) {
            check.rejection = NameRejection::Unchanged;
            check.message = ReasonNameUnchanged;
            return check;
        }
        // The object's own name is never a collision: "report.md" to "Report.md" is a legitimate
        // case fix on a case-insensitive volume.
        std::wstring const keep = FoldName(
            siblingToKeep.empty() ? currentName : siblingToKeep, rules);
        std::size_t const scanned = siblingNames.size() < MaxSiblingNames
            ? siblingNames.size()
            : MaxSiblingNames;
        for (std::size_t index = 0; index < scanned; ++index) {
            std::wstring const other = FoldName(siblingNames[index], rules);
            if (other == keep) {
                continue;
            }
            if (other == folded) {
                check.rejection = NameRejection::Collides;
                check.message = ReasonNameCollision;
                return check;
            }
        }
        check.name = trimmed;
        return check;
    }

    FileOperationPlan PlanFileOperation(FileOperationRequest const& request)
    {
        FileOperationPlan plan;
        plan.title = FileOperationTitle(request.operation);
        if (request.targets.empty()) {
            plan.refusal = RefuseNoTargets;
            return plan;
        }
        if (request.targets.size() > MaxOperationTargets) {
            plan.refusal = RefuseTooManyTargets;
            return plan;
        }
        for (FileOperationTarget const& target : request.targets) {
            if (target.path.empty()) {
                plan.refusal = RefuseNoPath;
                return plan;
            }
        }
        // The same object can reach a delete twice through two ContentIdentities.  Confirming it
        // once and deleting it twice would make the count on the dialog wrong, so paths are folded
        // and duplicates dropped (doc 66).
        std::vector<FileOperationTarget> targets;
        targets.reserve(request.targets.size());
        std::vector<std::wstring> folded;
        folded.reserve(request.targets.size());
        for (FileOperationTarget const& target : request.targets) {
            std::wstring const path = FoldPath(target.path, request.nameRules);
            bool seen = false;
            for (std::wstring const& other : folded) {
                if (other == path) {
                    seen = true;
                    break;
                }
            }
            if (!seen) {
                targets.push_back(target);
                folded.push_back(path);
            }
        }
        plan.targetCount = targets.size();
        plan.primaryLabel = FileOperationLabel(request.operation, plan.targetCount);
        switch (request.operation) {
        case FileOperation::Rename:
            PlanRename(request, targets, plan);
            break;
        case FileOperation::Copy:
        case FileOperation::Move:
            PlanTransfer(request, targets, plan);
            break;
        case FileOperation::Shortcut:
            PlanShortcut(request, targets, plan);
            break;
        case FileOperation::Recycle:
        default:
            PlanRecycle(request, targets, plan);
            break;
        }
        return plan;
    }

    bool PlanIsExecutable(FileOperationPlan const& plan)
    {
        // phraseSatisfied is only ever earned by typing, so an operation that asks for no
        // phrase is executable as soon as it is allowed.  Reading the flag on its own would
        // park every rename, copy, move and shortcut behind a phrase nobody is asked to type.
        return plan.allowed && (!plan.requiresTypedPhrase || plan.phraseSatisfied);
    }

    wchar_t const* PermanentDeletePhrase()
    {
        return PhrasePermanent;
    }

    std::wstring FileOperationTitle(FileOperation operation)
    {
        switch (operation) {
        case FileOperation::Rename:
            return TitleRename;
        case FileOperation::Copy:
            return TitleCopy;
        case FileOperation::Move:
            return TitleMove;
        case FileOperation::Recycle:
            return TitleRecycle;
        case FileOperation::Shortcut:
        default:
            return TitleShortcut;
        }
    }

    std::wstring FileOperationLabel(FileOperation operation, std::size_t count)
    {
        std::wstring const title = FileOperationTitle(operation);
        // A copy or a move is already named after where it goes, and the row's second line carries
        // that folder; a count would only repeat what the picker or the Buffer bar shows (doc 76).
        bool const counted = operation == FileOperation::Recycle
            || operation == FileOperation::Shortcut;
        if (!counted || count <= 1u) {
            return title;
        }
        return Clamp(title + CountSuffix(count), MaxOperationMessageChars);
    }

    std::wstring FileOperationKeywords(FileOperation operation)
    {
        switch (operation) {
        case FileOperation::Rename:
            return L"rename name 重命名 改名";
        case FileOperation::Copy:
            return L"copy duplicate 复制 拷贝";
        case FileOperation::Move:
            return L"move 移动 搬到";
        case FileOperation::Recycle:
            return L"delete remove trash bin 删除 删 移到回收站 回收站";
        case FileOperation::Shortcut:
        default:
            return L"shortcut link alias 快捷方式 链接 别名";
        }
    }
}
