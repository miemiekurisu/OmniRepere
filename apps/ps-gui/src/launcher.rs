//! Launcher geometry + reveal animation (v1.2 §6.1/§7.2/§50: fixed五类 Tab
//! 只出现在 FIRST BATCH 后; 结果区 100~140 ms ease-out 卷轴式高度生长;
//! 超过最大高度后内部滚动). Pure logic with an injectable ms clock so the
//! animation and height math are fully unit-tested (AGENTS.md §5/§11).

use crate::views::ROW_HEIGHT;

/// Vertical padding around the search box (dp).
pub const PAD_TOP: f32 = 12.0;
/// Height of the search box row, outer margin included (dp; §6.1 54~58 box
/// itself, plus the frame padding that separates it from the window edge).
pub const SEARCH_BOX_H: f32 = 48.0;
/// Type-tab strip height (dp, §7.3 "约 30 dp" + padding).
pub const TABS_H: f32 = 36.0;
/// Gap between logical blocks inside the launcher (dp).
pub const BLOCK_GAP: f32 = 6.0;
/// Bottom padding under the last result row (dp).
pub const PAD_BOTTOM: f32 = 12.0;
/// Launcher outer width (dp; §6.1 720~760 → 760).
pub const LAUNCHER_W: f32 = 760.0;
/// Launcher max outer height (dp; §6.1 550~620 → 620).
pub const LAUNCHER_MAX_H: f32 = 620.0;
/// Max visible result rows before the launcher scrolls internally (§6.1 7~8).
pub const MAX_VISIBLE_ROWS: usize = 7;
/// Reveal animation duration in ms (§7.2 100~140 → 120).
pub const REVEAL_MS: u64 = 120;

/// One height transition of the reveal animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RevealAnim {
    from_h: f32,
    to_h: f32,
    t0_ms: u64,
    armed: bool,
}

impl Default for RevealAnim {
    fn default() -> Self {
        Self {
            from_h: 0.0,
            to_h: 0.0,
            t0_ms: 0,
            armed: false,
        }
    }
}

impl RevealAnim {
    /// Starts a transition toward `to_h` from the current animated height at
    /// `now_ms`. A no-op when already settled on `to_h` (keeps idle-window
    /// repaints at zero, §30.1).
    pub fn start(&mut self, cur_h: f32, to_h: f32, now_ms: u64) {
        // Target unchanged: keep the in-flight transition (never restart the
        // ease each frame, which would stutter while the user types).
        if (self.to_h - to_h).abs() < 0.5 {
            return;
        }
        self.from_h = cur_h;
        self.to_h = to_h;
        self.t0_ms = now_ms;
        self.armed = true;
    }

    /// Ease-out (cubic) progress 0..=1 at `now_ms`; clamps at 1 when done.
    pub fn progress(&self, now_ms: u64) -> f32 {
        if !self.armed {
            return 1.0;
        }
        let t = now_ms.saturating_sub(self.t0_ms) as f32 / REVEAL_MS as f32;
        if t >= 1.0 {
            1.0
        } else {
            // cubic ease-out: p = 1 - (1-t)^3
            1.0 - (1.0 - t).powi(3)
        }
    }

    /// Current animated height at `now_ms`.
    pub fn current_h(&self, now_ms: u64) -> f32 {
        if !self.armed {
            return self.to_h;
        }
        let p = self.progress(now_ms);
        self.from_h + (self.to_h - self.from_h) * p
    }

    pub fn settled(&self, now_ms: u64) -> bool {
        !self.armed || self.progress(now_ms) >= 1.0
    }
}

/// Target launcher outer height for the current state.
///
/// `has_tabs`: FIRST BATCH arrived (tabs + rows revealed).
/// `visible_rows`: total rows in the result list (clamped to the max visible
/// before internal scrolling kicks in).
pub fn target_height(has_tabs: bool, visible_rows: usize) -> f32 {
    let rows_h = (visible_rows.min(MAX_VISIBLE_ROWS) as f32) * ROW_HEIGHT;
    let mut h = PAD_TOP + SEARCH_BOX_H;
    if has_tabs {
        h += BLOCK_GAP + TABS_H + BLOCK_GAP;
        h += rows_h;
    }
    h + PAD_BOTTOM
}

/// Clamps a launcher outer height to the allowed bound while preserving the
/// box-only floor (never smaller than just the search box).
pub fn clamp_height(h: f32) -> f32 {
    let floor = PAD_TOP + SEARCH_BOX_H + PAD_BOTTOM;
    h.clamp(floor, LAUNCHER_MAX_H)
}

/// Monitor work-area (excludes OS taskbar/dock). Values in logical
/// points after DPI conversion (v1.2 §43.3: all sizes are logical dp).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

/// Centres a launcher horizontally on the work area and places its top at
/// `vfrac` (0..=1) of the work height — v1.2 §6.1 recommends ~20-25%
/// vertical on the active-display work area. Returns None when the work
/// area reports no usable geometry.
pub fn center_position(work: WorkRect, win_w: f32, win_h: f32, vfrac: f32) -> Option<(f32, f32)> {
    if work.width <= 0 || work.height <= 0 {
        return None;
    }
    let v = vfrac.clamp(0.0, 1.0);
    let left = work.left as f32;
    let top = work.top as f32;
    let x = left + (work.width as f32 - win_w) * 0.5;
    let y = top + (work.height as f32 - win_h) * v;
    Some((x.max(left), y.max(top)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_height_box_only_equals_floor() {
        assert_eq!(target_height(false, 0), PAD_TOP + SEARCH_BOX_H + PAD_BOTTOM);
        assert_eq!(
            target_height(false, 99),
            PAD_TOP + SEARCH_BOX_H + PAD_BOTTOM
        );
    }

    #[test]
    fn target_height_grows_with_rows_then_caps() {
        let one = target_height(true, 1);
        let seven = target_height(true, 7);
        assert!(one < seven);
        // Max visible rows: 8 rows == 7 rows (internal scroll, not growth).
        assert_eq!(target_height(true, 8), seven);
        // With many rows the launcher must not exceed the absolute bound.
        let many = target_height(true, 1000);
        assert!(many <= LAUNCHER_MAX_H + 0.001);
    }

    #[test]
    fn target_height_tabs_add_gap() {
        let box_only = target_height(false, 0);
        let with_tabs_zero_rows = target_height(true, 0);
        assert!(with_tabs_zero_rows > box_only);
        assert_eq!(
            with_tabs_zero_rows - box_only,
            BLOCK_GAP + TABS_H + BLOCK_GAP
        );
    }

    #[test]
    fn clamp_height_respects_floor_and_cap() {
        assert_eq!(clamp_height(0.0), PAD_TOP + SEARCH_BOX_H + PAD_BOTTOM);
        assert_eq!(clamp_height(1e9), LAUNCHER_MAX_H);
        let mid = PAD_TOP + SEARCH_BOX_H + PAD_BOTTOM + 40.0;
        assert_eq!(clamp_height(mid), mid);
    }

    #[test]
    fn reveal_ease_out_moves_toward_target_and_settles() {
        let mut a = RevealAnim::default();
        a.start(100.0, 300.0, 0);
        assert!(!a.settled(60));
        assert_eq!(a.progress(120), 1.0);
        assert_eq!(a.current_h(120), 300.0);
        assert!(a.settled(120));
        // Cubic ease-out: slow at the edges, fast mid-way. At t=0.2 the
        // progress is 1-(0.8)^3=0.488 (< 1/2); at t=0.5 it is 0.875 (> 1/2).
        let at_early = a.current_h(24);
        assert!(
            at_early < 200.0,
            "ease-out should move slowly early: {at_early}"
        );
        assert!(at_early > 100.0);
        let at_half = a.current_h(60);
        assert!(at_half > 200.0, "ease-out is fast mid-way: {at_half}");
        assert!(at_half < 300.0);
        assert_eq!(a.progress(0), 0.0); // untouched start height
        assert_eq!(a.current_h(0), 100.0);
    }

    #[test]
    fn reveal_default_is_settled_at_target() {
        let a = RevealAnim::default();
        assert!(a.settled(0));
        assert_eq!(a.current_h(0), 0.0);
    }

    #[test]
    fn reveal_same_target_keeps_inflight_transition() {
        let mut a = RevealAnim::default();
        a.start(100.0, 300.0, 0);
        assert!(a.armed);
        // Same target: the in-flight transition continues (no restart, no stutter).
        a.start(300.0, 300.0, 100);
        assert_eq!(a.current_h(120), 300.0); // original t0=0 -> done at 120
        assert!(a.settled(120));
        // A different target does re-arm.
        a.start(300.0, 400.0, 120);
        assert!(a.armed);
        assert_eq!(a.current_h(120 + 120), 400.0);
    }

    #[test]
    fn reveal_restart_rebases_from_current() {
        let mut a = RevealAnim::default();
        a.start(100.0, 200.0, 0);
        let at_60 = a.current_h(60);
        assert!(at_60 < 200.0 && at_60 > 100.0);
        a.start(at_60, 500.0, 60); // user typed mid-animation (rows grew)
        assert!(a.current_h(60) >= at_60 - 0.001);
        assert!((a.current_h(60) - at_60).abs() < 0.5);
        assert_eq!(a.progress(60 + 120), 1.0);
        assert_eq!(a.current_h(60 + 120), 500.0);
    }

    #[test]
    fn center_position_centers_horizontally_and_places_vertically() {
        let work = WorkRect {
            left: 100,
            top: 50,
            width: 1920,
            height: 1080,
        };
        let (x, y) = center_position(work, 760.0, 72.0, 0.25).unwrap();
        assert_eq!(x, 100.0 + (1920.0 - 760.0) / 2.0);
        assert_eq!(y, 50.0 + (1080.0 - 72.0) * 0.25);
    }

    #[test]
    fn center_position_clamps_fraction_and_rejects_empty() {
        let work = WorkRect {
            left: 0,
            top: 0,
            width: 800,
            height: 600,
        };
        let (x0, y0) = center_position(work, 760.0, 100.0, 0.0).unwrap();
        assert_eq!(x0, 20.0);
        assert_eq!(y0, 0.0);
        let (_x1, y1) = center_position(work, 760.0, 100.0, 1.0).unwrap();
        assert_eq!(y1, 500.0);
        let (x2, y2) = center_position(work, 760.0, 100.0, 999.0).unwrap();
        assert_eq!(y2, 500.0);
        assert_eq!(x2, 20.0);
        assert!(
            center_position(
                WorkRect {
                    left: 0,
                    top: 0,
                    width: 0,
                    height: 0
                },
                1.0,
                1.0,
                0.5
            )
            .is_none()
        );
        assert!(
            center_position(
                WorkRect {
                    left: 0,
                    top: 0,
                    width: -1,
                    height: 5
                },
                1.0,
                1.0,
                0.5
            )
            .is_none()
        );
    }

    #[test]
    fn center_position_never_goes_negative_for_big_window() {
        let work = WorkRect {
            left: 0,
            top: 0,
            width: 400,
            height: 300,
        };
        let (x, y) = center_position(work, 760.0, 72.0, 0.22).unwrap();
        assert!(x >= 0.0);
        assert!(y >= 0.0);
    }
}
