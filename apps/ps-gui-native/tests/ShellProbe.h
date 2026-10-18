#pragma once
// Verification seam for the unified platform capability layer (50 #24, 74 #9/#10/#11).
// The launcher binary carries this code but never runs it in normal use: it executes only
// when the command line asks for it and before any XAML or window exists, so an automated
// test drives the real statically linked ShellService against the real shell instead of a
// mock, and the launcher itself carries no test branching.
namespace omni::diagnostics
{
    bool ShellProbeRequested();
    int RunShellProbe();
}
