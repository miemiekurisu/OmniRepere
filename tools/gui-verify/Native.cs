using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

namespace GuiVerify
{
    // All messages target the test process's HWND; no global keyboard/mouse injection.
    public static class Native
    {
        private delegate bool EnumProc(IntPtr window, IntPtr parameter);
        [DllImport("user32.dll")] private static extern bool EnumWindows(EnumProc callback, IntPtr parameter);
        [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
        [DllImport("user32.dll", CharSet = CharSet.Unicode)] private static extern int GetClassName(IntPtr window, StringBuilder name, int capacity);
        [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")] private static extern bool PostMessage(IntPtr window, uint message, IntPtr wparam, IntPtr lparam);
        [DllImport("user32.dll", SetLastError = true)] private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr wparam, IntPtr lparam, uint flags, uint timeout, out IntPtr result);

        public static IntPtr FindLauncher(int wantedPid)
        {
            IntPtr found = IntPtr.Zero;
            EnumWindows(delegate(IntPtr window, IntPtr unused)
            {
                uint pid;
                GetWindowThreadProcessId(window, out pid);
                if (pid != (uint)wantedPid) { return true; }
                var name = new StringBuilder(256);
                GetClassName(window, name, name.Capacity);
                if (name.ToString() != "WinUIDesktopWin32WindowClass") { return true; }
                found = window;
                return false;
            }, IntPtr.Zero);
            return found;
        }

        public static void Toggle(IntPtr window)
        {
            if (!PostMessage(window, 0x0312, new IntPtr(1), IntPtr.Zero)) {
                throw new InvalidOperationException("Cannot post launcher hotkey.");
            }
        }

        public static double Ping(IntPtr window)
        {
            var watch = Stopwatch.StartNew();
            IntPtr unused;
            if (SendMessageTimeout(window, 0, IntPtr.Zero, IntPtr.Zero, 2, 2000, out unused) == IntPtr.Zero) {
                throw new TimeoutException("UI thread did not respond within two seconds.");
            }
            return watch.Elapsed.TotalMilliseconds;
        }
    }
}
