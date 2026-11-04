#pragma once
#include <exception>
#include <utility>

namespace omni::diag
{
    // Install the process-wide last-resort net: an unhandled-exception filter that records one
    // bounded text line plus one bounded minidump, and a terminate handler that records the
    // reason.  Call exactly once, on the main thread, before any XAML exists.
    void InstallProcessGuard();

    // Record one exception that reached a boundary with no caller left to report to.  C++/WinRT
    // delegates are noexcept, so an exception escaping a XAML handler, a timer tick or a posted
    // callback is turned into an HRESULT by the projection and later fail-fasts as
    // STATUS_STOWED_EXCEPTION -- without this, the process dies with no message anywhere.
    // `site` is a static ASCII literal naming the boundary, which is what turns "the app died"
    // into "the render pump threw".  Never throws, never allocates, never calls WinRT for a
    // fatal path.
    void RecordBoundaryThrow(char const* site, std::exception_ptr error);

    // Record a failure that already arrived reduced to a code and a string, which is how XAML
    // hands one over at its Application::UnhandledException boundary.  Same file, same budget.
    void RecordBoundaryFailure(char const* site, unsigned long code, wchar_t const* message);

    // Run one callback that sits on such a boundary: normal code on the normal path, one bounded
    // log line instead of a dead process on the failure path.  The call site keeps its own
    // measurement scope; this only supplies the exception boundary the projection refuses to.
    template <typename Action>
    void GuardedBoundary(char const* site, Action&& action) noexcept
    {
        try {
            action();
        }
        catch (...) {
            RecordBoundaryThrow(site, std::current_exception());
        }
    }
}
