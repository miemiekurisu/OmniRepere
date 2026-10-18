#include "pch.h"
#include "platform/MonitorDpi.h"

#include <shellscalingapi.h>

#include <algorithm>

unsigned int omni::platform::dpi::ClampDpi(unsigned int value)
{
    if (value < MinimumDpi) {
        return FallbackDpi;
    }
    return std::min(value, MaximumDpi);
}

unsigned int omni::platform::dpi::ChooseMonitorDpi(unsigned int monitorDpi, unsigned int windowDpi)
{
    if (monitorDpi != 0) {
        return ClampDpi(monitorDpi);
    }
    return ClampDpi(windowDpi);
}

unsigned int omni::platform::dpi::QueryMonitorDpi(HMONITOR monitor)
{
    if (monitor == nullptr) {
        return 0;
    }
    UINT horizontal = 0;
    UINT vertical = 0;
    // MDT_EFFECTIVE_DPI is the scale the desktop is actually drawn at, which is the one the user
    // chose; MDT_ANGULAR would answer with the panel's physical density instead.
    if (GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &horizontal, &vertical) != S_OK) {
        return 0;
    }
    return horizontal;
}

unsigned int omni::platform::dpi::DpiForPlacement(HMONITOR monitor, HWND window)
{
    const unsigned int windowDpi = window != nullptr ? GetDpiForWindow(window) : 0;
    return ChooseMonitorDpi(QueryMonitorDpi(monitor), windowDpi);
}
