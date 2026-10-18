#pragma once
// Verification seam for the Inspector / Quick Look presentation logic.  The launcher
// binary carries this code but never runs it in normal use: it executes only when the
// command line asks for it, before any XAML or window exists, so the real statically
// linked insights module is exercised without a daemon, without a mock and without the
// launcher carrying test branching of its own.
namespace omni::diagnostics
{
    bool LogicProbeRequested();
    int RunLogicProbe();
}
