#pragma once

#include <string>

// Staging self-containment: a staged install ships `staging.env` beside the GUI
// executable.  The file binds the GUI, supervisor, index and query planes to the
// same named-pipe endpoints and the models/runtime that live inside the staged
// tree.  Parsing is bounded and only an explicit allow-list is ever applied to
// the process environment, so a stray file cannot rewrite unrelated variables.
namespace omni::gui
{
    // Applies allow-listed entries from `<exe_dir>\staging.env`.  The staging
    // file is authoritative for the allow-list: a staged install must not
    // inherit stale model/runtime/daemon paths from the launching shell, so
    // allow-listed variables absent from the file are removed.
    // A path-valued entry must be absolute; relative paths are rejected to keep
    // the staged tree independent of the launching working directory.
    // Idempotent; never throws.  Returns the number of variables it set, or a
    // negative diagnostic code when the file was missing/invalid (-1), the
    // authoritative clear failed (-2), or a set failed (-3).
    int ApplyStagingEnvironment();

    // Reads a variable from the parsed staging file, then from the process
    // environment.  Bounded and never throws; empty when absent.
    std::wstring StagingValue(wchar_t const* name);
}
