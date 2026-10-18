//! Single ownership boundary between logical egui UI points and OS pixels.
//!
//! Every native OS service started from the current egui frame belongs to the
//! window that painted that frame. Keeping the frame-to-HWND association here
//! prevents helpers from guessing among several top-level windows on machines
//! whose monitors use different DPI scales.

use std::sync::atomic::{AtomicIsize, Ordering};

/// Sentinel value representing "no window has painted this process yet".
pub const NO_HWND: isize = 0;

/// The HWND that painted the most recent egui frame.
static FRAME_HWND: AtomicIsize = AtomicIsize::new(NO_HWND);

/// Records the real window behind the frame currently being rendered.
pub fn set_frame_hwnd(hwnd: isize) {
    FRAME_HWND.store(hwnd, Ordering::SeqCst);
}

/// Reads the window behind the most recent frame, or `None` before startup.
pub fn frame_hwnd() -> Option<isize> {
    let hwnd = FRAME_HWND.load(Ordering::SeqCst);
    (hwnd != NO_HWND).then_some(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_hwnd_round_trips_and_clears() {
        let previous = frame_hwnd();
        set_frame_hwnd(NO_HWND);
        assert_eq!(frame_hwnd(), None);
        set_frame_hwnd(123456);
        assert_eq!(frame_hwnd(), Some(123456));
        match previous {
            Some(hwnd) => set_frame_hwnd(hwnd),
            None => set_frame_hwnd(NO_HWND),
        }
    }
}
