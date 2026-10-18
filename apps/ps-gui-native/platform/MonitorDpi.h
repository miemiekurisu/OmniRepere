#pragma once

#include <windows.h>

namespace omni::platform
{
    //  Which display scale the launcher has to be sized for.
    //
    //  Every physical size this window owns comes out of MulDiv(dp, dpi, 96), so a single wrong dpi
    //  rescales the whole launcher.  On a 125 % panel a launcher sized for 96 arrives at four fifths
    //  of its design size while XAML re-lays the same text out at the real scale, and the clip and
    //  the halo -- both derived from the monitor's own scale -- land on a silhouette that was never
    //  scaled.  Two curvatures that disagree is exactly what reads as a rough edge instead of a soft
    //  one, which is why the edge work has to agree with the placement code about what dpi means.
    //
    //  The trap is the order of operations at show time.  "High DPI" is explicit that Windows sends
    //  WM_DPICHANGED only to windows that are visible, and ShowLauncher measures, moves and sizes the
    //  window while it is still hidden, in one SetWindowPos that also shows it.  So the hidden
    //  window never hears about the scale it arrives on, and asking the window for its dpi at that
    //  moment returns the scale of wherever it was parked when it was last hidden.  Ask the
    //  destination monitor instead, and rebuild the rectangle when a real change does arrive.
    namespace dpi
    {
        //  The scale to fall back on when nothing could be asked, and the bounds Windows will
        //  actually offer (100 % to 500 %).  Everything outside them is a failed query or a corrupt
        //  reading, and it must be repaired rather than multiplied into a window size: a zero here
        //  would ask for a zero-height window, and a huge one would ask for an unbounded allocation
        //  in the halo surface.
        constexpr unsigned int FallbackDpi = 96;
        constexpr unsigned int MinimumDpi = 96;
        constexpr unsigned int MaximumDpi = 480;

        //  Repair one reading.  A query that could not be answered reports 0, which is below the
        //  minimum, so the same branch covers it.
        unsigned int ClampDpi(unsigned int value);

        //  The monitor wins because it is the scale the window is about to be drawn at; the window's
        //  own reading is only the fallback for a monitor query that failed.
        unsigned int ChooseMonitorDpi(unsigned int monitorDpi, unsigned int windowDpi);

        //  Ask shcore for the effective scale of one monitor.  Zero when there is no answer, which
        //  ChooseMonitorDpi turns into a scale rather than a size of zero.
        unsigned int QueryMonitorDpi(HMONITOR monitor);

        //  The scale to size the launcher for, given the monitor it is about to be placed on.
        unsigned int DpiForPlacement(HMONITOR monitor, HWND window);
    }
}
