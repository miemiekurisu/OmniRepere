#pragma once

#include "insights/ResultContextMenu.h"

#include <windows.h>

#include <vector>

namespace omni::platform
{
    // Turns a menu plan into real Win32 menus.  The caller owns the result and must pass it to
    // DestroyMenu.  Only a failure to create the top-level popup returns nullptr; a nested popup
    // that cannot be created drops its whole block, divider included, so an empty separator is
    // never left behind and no menu handle is leaked.
    HMENU BuildNativeResultMenu(std::vector<omni::insights::resultmenu::Entry> const& plan);
}