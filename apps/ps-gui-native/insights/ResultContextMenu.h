#pragma once

#include <cstdint>
#include <vector>

#include "DuplicateFileActions.h"

namespace omni::insights::resultmenu
{
    // Command ids are exactly the values TrackPopupMenuEx hands back, so they are the contract
    // between the plan and the window that dispatches it: an entry and its handler must agree on
    // the same integer, and no two entries may share one.
    enum Command : int
    {
        None = 0,
        Open = 1001,
        Reveal = 1002,
        Terminal = 1003,
        SystemMenu = 1004,
        DeleteOtherCopies = 1005,
        DeleteAllCopies = 1006,
        DeleteCurrent = 1007,
    };

    enum class EntryKind
    {
        Item,
        // A block boundary.  It is only drawn when both sides produced an entry, so a menu that
        // starts with a group verb never opens with a divider.
        Separator,
        // Opens a nested popup; the entries that follow at depth + 1 belong to it until
        // SubmenuClose.
        Submenu,
        SubmenuClose,
    };

    struct Entry
    {
        EntryKind kind = EntryKind::Item;
        Command command = Command::None;
        // A static literal, so a plan never allocates a string and cannot outlive its label.
        // Separators and SubmenuClose carry nullptr.
        wchar_t const* label = nullptr;
        // 0 is the popup the window opened; 1 is the first nested level.
        int depth = 0;
    };

    // The entry set is fixed to Open, Reveal, the group verbs, the system context menu and Open
    // Terminal Here.  An entry appears only when the capability layer says the platform really
    // provides it (50 #13/#24), so nothing here is ever faked.
    struct Input
    {
        bool openPath = false;
        bool revealAndSelect = false;
        // The window only captures a group snapshot when the platform can recycle, so this flag
        // already answers "may a delete verb be offered at all".
        bool hasDuplicateGroup = false;
        // The row is one location inside an open group rather than the group's parent row.
        bool copyRow = false;
        // Duplicate and similar groups share the same menu shape; the kind only changes the verb
        // wording so the user is never told two different files are "the same file".
        duplicates::DuplicateGroupKind kind = duplicates::DuplicateGroupKind::Duplicate;
        bool systemContextMenu = false;
        bool openTerminalHere = false;
    };

    // Pure on purpose: LogicProbe pins the exact order, the exact ids, every capability
    // combination and every structural invariant without a window or a popup pump, and
    // ShellProbe turns the same plan into real Win32 menus and reads them back.
    inline std::vector<Entry> BuildResultContextMenu(Input const& input)
    {
        std::vector<Entry> plan;
        plan.reserve(8);
        bool appended = false;
        if (input.openPath) {
            plan.push_back({ EntryKind::Item, Command::Open, L"打开文件", 0 });
            appended = true;
        }
        if (input.revealAndSelect) {
            plan.push_back({ EntryKind::Item, Command::Reveal, L"在文件管理器中显示", 0 });
            appended = true;
        }
        if (input.hasDuplicateGroup) {
            if (appended) {
                plan.push_back({ EntryKind::Separator, Command::None, nullptr, 0 });
            }
            if (input.copyRow) {
                // One location of an open group: the honest verb names exactly this physical file.
                plan.push_back({ EntryKind::Item, Command::DeleteCurrent, L"删除当前文件", 0 });
            }
            else {
                // The parent row: the group verbs live in a submenu so the primary menu keeps the
                // fixed Open / Reveal / shell / terminal shape.
                // An exact-copy group and a similar group are one list behind one arrow, so
                // they are one menu: the verbs say what happens to the files, and the member
                // badge says which kind a row is.  Two vocabularies for one action made the
                // same operation read as two different features.
                plan.push_back({ EntryKind::Submenu, Command::None, L"多文件操作", 0 });
                plan.push_back({ EntryKind::Item, Command::DeleteOtherCopies,
                    L"删除其他重复", 1 });
                plan.push_back({ EntryKind::Item, Command::DeleteAllCopies,
                    L"删除全部（包括当前文件）", 1 });
                plan.push_back({ EntryKind::SubmenuClose, Command::None, nullptr, 1 });
            }
            appended = true;
        }
        const bool trailing = input.systemContextMenu || input.openTerminalHere;
        if (appended && trailing) {
            plan.push_back({ EntryKind::Separator, Command::None, nullptr, 0 });
        }
        if (input.systemContextMenu) {
            plan.push_back({ EntryKind::Item, Command::SystemMenu, L"系统右键菜单…", 0 });
        }
        if (input.openTerminalHere) {
            plan.push_back({ EntryKind::Item, Command::Terminal, L"在此处打开终端", 0 });
        }
        return plan;
    }
}
