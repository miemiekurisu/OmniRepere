#include "pch.h"
#include "platform/NativeResultMenu.h"

namespace omni::platform
{
    namespace
    {
        using omni::insights::resultmenu::EntryKind;

        // One open popup level.  The plan is a flat stream with explicit Submenu/SubmenuClose
        // markers, so the builder keeps a frame per level instead of guessing from indentation.
        struct Frame
        {
            HMENU menu = nullptr;
            int depth = 0;
            bool hasItem = false;
            bool pendingSeparator = false;
        };

        // A divider is queued by the plan and only materialises in front of the next entry that
        // really lands in this frame.  Appending first and inserting at count - 1 means a block
        // that could not be created never leaves a trailing separator behind.
        void InsertQueuedSeparator(Frame& frame)
        {
            if (!frame.pendingSeparator || !frame.hasItem) {
                return;
            }
            frame.pendingSeparator = false;
            const int count = GetMenuItemCount(frame.menu);
            if (count < 2) {
                return;
            }
            InsertMenuW(frame.menu, static_cast<UINT>(count - 1),
                MF_BYPOSITION | MF_SEPARATOR, 0, nullptr);
        }
    }

    HMENU BuildNativeResultMenu(std::vector<omni::insights::resultmenu::Entry> const& plan)
    {
        HMENU root = CreatePopupMenu();
        if (root == nullptr) {
            return nullptr;
        }
        std::vector<Frame> stack;
        stack.push_back(Frame{ root, 0, false, false });
        // Depth of the block whose popup could not be created.  Everything nested below it is
        // dropped rather than promoted into the parent.  The first SubmenuClose ends the skip:
        // because the nested entries were never emitted, that close is exactly the failed block's.
        int skippedDepth = -1;
        for (omni::insights::resultmenu::Entry const& entry : plan) {
            if (entry.kind == EntryKind::SubmenuClose) {
                if (skippedDepth >= 0) {
                    // Only the close of the failed block ends the skip: a deeper close belongs
                    // to a nested popup that was never created either.
                    if (entry.depth == skippedDepth + 1) {
                        skippedDepth = -1;
                    }
                }
                else if (stack.size() > 1) {
                    stack.pop_back();
                }
                continue;
            }
            if (skippedDepth >= 0) {
                continue;
            }
            Frame& frame = stack.back();
            if (entry.kind == EntryKind::Separator) {
                if (entry.depth == frame.depth) {
                    frame.pendingSeparator = true;
                }
                continue;
            }
            // An entry that does not belong to the frame currently open is a plan invariant
            // violation.  Dropping it keeps a nested verb from being promoted to the top level.
            if (entry.depth != frame.depth) {
                continue;
            }
            if (entry.kind == EntryKind::Item) {
                if (AppendMenuW(frame.menu, MF_STRING,
                        static_cast<UINT_PTR>(entry.command), entry.label) == FALSE) {
                    continue;
                }
                InsertQueuedSeparator(frame);
                frame.hasItem = true;
                continue;
            }
            HMENU submenu = CreatePopupMenu();
            if (submenu == nullptr) {
                frame.pendingSeparator = false;
                skippedDepth = frame.depth;
                continue;
            }
            if (AppendMenuW(frame.menu, MF_POPUP,
                    reinterpret_cast<UINT_PTR>(submenu), entry.label) == FALSE) {
                // A popup that never became an item is ours to destroy: leaking it would leak a
                // menu handle per click.
                DestroyMenu(submenu);
                frame.pendingSeparator = false;
                skippedDepth = frame.depth;
                continue;
            }
            InsertQueuedSeparator(frame);
            frame.hasItem = true;
            stack.push_back(Frame{ submenu, frame.depth + 1, false, false });
        }
        return root;
    }
}