#pragma once
// The launcher is a session, not a document: a query names the summon that typed it, and a hide
// ends that summon.  Keeping the text would make the next invoke present an answer nobody asked
// for and leave the box looking mid-question, which is the behaviour this header states as a
// tested contract instead of an unstated side effect inside HideLauncher.
#include <string>

namespace omni::insights
{
    // Only the text already in the box is the input.  An empty box has nothing to withdraw; any
    // other string -- including one that is only whitespace -- is cleared, because the blank-query
    // path treats spaces as the zero query and the box should not reopen holding them either.
    inline bool ClearQueryOnHide(std::wstring const& current)
    {
        return !current.empty();
    }
}