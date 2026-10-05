//! Launcher geometry + reveal animation (v1.2 §6.1/§7.2/§50: fixed五类 Tab
//! 只出现在 FIRST BATCH 后; 结果区 100~140 ms ease-out 卷轴式高度生长;
//! 超过最大高度后内部滚动). Pure logic with an injectable ms clock so the
//! animation and height math are fully unit-tested (AGENTS.md §5/§11).

use crate::views::row_height;

/// Vertical padding around the search box (dp). Zero because the box is the
/// launcher's only outer surface in box-only mode; a separate inset frame is
/// deliberately not painted around it.
pub const PAD_TOP: f32 = 0.0;
/// Height of the search box itself (dp; §6.1 allows 54~58 and the launcher
/// uses the upper bound so the row does not read as vertically cramped). The
/// box is the whole row: the renderer paints it edge to edge, so there is no
/// second frame padding that could disagree with the number.
pub const SEARCH_BOX_H: f32 = 58.0;
/// Type-tab strip height (dp; §31.2 Type tab height 30). The strip is exactly
/// one pill tall and the pill is drawn at exactly [`TAB_ITEM_H`], so the height
/// math and the painted tab can never disagree.
pub const TABS_H: f32 = 30.0;
/// Height of one type-tab pill (dp) -- deliberately the same number as
/// [`TABS_H`]: the strip is the pill, nothing else adds to that row.
pub const TAB_ITEM_H: f32 = TABS_H;
/// Keyboard-hint footer under the result list (dp). The launcher window is
/// borderless, so a footer that is not part of the height math does not push
/// the window taller -- it gets clipped by the viewport. Counted here so the
/// hint row is rendered in full.
pub const HINT_H: f32 = 22.0;
/// Gap between logical blocks inside the launcher (dp).
pub const BLOCK_GAP: f32 = 6.0;
/// Horizontal inner padding in whole dp (egui 0.36 [`egui::Margin`] is integer,
/// so the layout margin and the layout maths below share one source of truth).
pub const PAD_X_DP: i8 = 12;
/// Horizontal inner padding for everything that sits inside the launcher
/// (dp; §31.2 "Horizontal inner padding 10~12 dp"). The search box is the
/// launcher's outer surface and stays edge to edge; chips, result rows and the
/// footer are inset by this much on both sides.
pub const PAD_X: f32 = PAD_X_DP as f32;
/// Bottom padding under the last result row (dp). The launcher's outer
/// surface owns all edge space, so this stays zero to avoid a visible frame.
pub const PAD_BOTTOM: f32 = 0.0;
/// Launcher outer width (dp; §6.1 720~760 → 760).
pub const LAUNCHER_W: f32 = 760.0;
/// Launcher max outer height (dp; §6.1 550~620 → 620).
pub const LAUNCHER_MAX_H: f32 = 620.0;
/// Max visible result rows before the launcher scrolls internally (§6.1 7~8).
pub const MAX_VISIBLE_ROWS: usize = 7;
/// Reveal animation duration in ms (§7.2 100~140 → 120).
pub const REVEAL_MS: u64 = 120;

// Compile-time spec guards: the documented bands are part of the contract, so a
// tweak that leaves them must fail the build rather than the eye test.
const _: () = {
    // §6.1 search box 54~58 dp, §31.2 Search height 56 dp.
    assert!(SEARCH_BOX_H >= 54.0 && SEARCH_BOX_H <= 58.0);
    // §31.2 Type tab height 30 dp; strip and pill are one and the same height.
    assert!(TABS_H >= 28.0 && TABS_H <= 32.0);
    assert!(TAB_ITEM_H == TABS_H);
    // §6.1 7~8 visible rows must fit inside the capped window, footer included.
    assert!(MAX_ROWS_H >= MAX_VISIBLE_ROWS as f32 * crate::views::ROW_HEIGHT_COMPACT);
    // §31.2 Horizontal inner padding 10~12 dp.
    assert!(PAD_X >= 10.0 && PAD_X <= 12.0);
};

/// One height transition of the reveal animation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RevealAnim {
    from_h: f32,
    to_h: f32,
    t0_ms: u64,
    armed: bool,
    duration_ms: u64,
}

impl Default for RevealAnim {
    fn default() -> Self {
        Self {
            from_h: 0.0,
            to_h: 0.0,
            t0_ms: 0,
            armed: false,
            duration_ms: REVEAL_MS,
        }
    }
}

impl RevealAnim {
    /// Starts a transition toward `to_h` from the current animated height at
    /// `now_ms`. A no-op when already settled on `to_h` (keeps idle-window
    /// repaints at zero, §30.1).
    pub fn start(&mut self, cur_h: f32, to_h: f32, now_ms: u64) {
        self.start_with(cur_h, to_h, now_ms, REVEAL_MS);
    }

    /// [`RevealAnim::start`] with an explicit duration. `duration_ms == 0`
    /// jumps straight to the target (§29.6 减少动态效果: every non-essential
    /// animation is off, but the window still reaches the same final height).
    pub fn start_with(&mut self, cur_h: f32, to_h: f32, now_ms: u64, duration_ms: u64) {
        if (self.to_h - to_h).abs() < 0.5 {
            return;
        }
        if duration_ms == 0 {
            self.from_h = to_h;
            self.to_h = to_h;
            self.t0_ms = now_ms;
            self.duration_ms = 0;
            self.armed = false;
            return;
        }
        // Target unchanged: keep the in-flight transition (never restart the
        // ease each frame, which would stutter while the user types).
        self.from_h = cur_h;
        self.to_h = to_h;
        self.t0_ms = now_ms;
        // Bound the duration so a mis-configured value cannot freeze the
        // reveal in a slow crawl (AGENTS.md: every knob is bounded).
        self.duration_ms = duration_ms.clamp(1, 10 * REVEAL_MS);
        self.armed = true;
    }

    /// Duration the current transition runs for (0 when instant or unarmed).
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Ease-out (cubic) progress 0..=1 at `now_ms`; clamps at 1 when done.
    pub fn progress(&self, now_ms: u64) -> f32 {
        if !self.armed || self.duration_ms == 0 {
            return 1.0;
        }
        let t = now_ms.saturating_sub(self.t0_ms) as f32 / self.duration_ms as f32;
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
        if !self.armed {
            return true;
        }
        now_ms.saturating_sub(self.t0_ms) >= self.duration_ms
    }
}

/// Height the type-tab strip adds under the search box: gap + strip + gap.
#[must_use]
pub const fn tabs_section_h() -> f32 {
    BLOCK_GAP + TABS_H + BLOCK_GAP
}

/// Height the keyboard-hint footer adds under the result list.
#[must_use]
pub const fn footer_section_h() -> f32 {
    BLOCK_GAP + HINT_H
}

/// Target launcher outer height for the current state.
///
/// `has_tabs`: FIRST BATCH arrived (tabs + rows revealed).
/// `visible_rows`: total rows in the result list (clamped to the max visible
/// before internal scrolling kicks in).
pub fn target_height(has_tabs: bool, visible_rows: usize) -> f32 {
    let rows_h = (visible_rows.min(MAX_VISIBLE_ROWS) as f32) * row_height();
    let mut h = PAD_TOP + SEARCH_BOX_H;
    if has_tabs {
        h += tabs_section_h();
        h += rows_h;
        h += footer_section_h();
    }
    h + PAD_BOTTOM
}

/// Maximum height the result list may occupy inside the launcher before the
/// window stops growing and the list scrolls internally. Derived from the
/// outer bound so the two numbers can never disagree (§6.1: 7~8 rows).
pub const MAX_ROWS_H: f32 =
    LAUNCHER_MAX_H - (PAD_TOP + SEARCH_BOX_H + tabs_section_h() + footer_section_h() + PAD_BOTTOM);

/// Content-driven sibling of [`target_height`]: `content_h` is the measured
/// height of the laid-out result lines (row heights become variable once
/// duplicate children expand), so an opened group grows the window instead of
/// pushing rows out of sight. Still capped by [`MAX_ROWS_H`] + [`clamp_height`].
pub fn target_height_for(has_tabs: bool, content_h: f32) -> f32 {
    let safe = if content_h.is_finite() {
        content_h.max(0.0)
    } else {
        0.0
    };
    let mut h = PAD_TOP + SEARCH_BOX_H;
    if has_tabs {
        h += tabs_section_h();
        h += safe.min(MAX_ROWS_H);
        h += footer_section_h() + PAD_BOTTOM;
    }
    clamp_height(h)
}

/// Clamps a launcher outer height to the allowed bound while preserving the
/// box-only floor (never smaller than just the search box).
pub fn clamp_height(h: f32) -> f32 {
    let floor = PAD_TOP + SEARCH_BOX_H + PAD_BOTTOM;
    h.clamp(floor, LAUNCHER_MAX_H)
}

/// Extra room an anchored overlay needs on top of its own measured height.
/// The launcher window is borderless and shares its viewport with every
/// overlay, so a banner is clipped by the very window it floats in; the error
/// banner also sits 8 dp off the bottom edge (§31.2 inner padding 10~12).
pub const OVERLAY_MARGIN: f32 = 8.0;

/// Outer launcher height needed to show an overlay of `demand_h` without
/// clipping it. The content-driven height alone is not enough: there is no
/// title bar and no separate overlay surface, so a bottom- or centre-anchored
/// banner/window gets cut off by the viewport. Non-positive or non-finite
/// demand means "no overlay this frame" and asks for nothing. Capped by
/// [`LAUNCHER_MAX_H`] like every other launcher height.
#[must_use]
pub fn height_for_overlay(demand_h: f32) -> f32 {
    if !demand_h.is_finite() || demand_h <= 0.0 {
        return 0.0;
    }
    (demand_h + OVERLAY_MARGIN * 2.0).min(LAUNCHER_MAX_H)
}

/// Tolerance, in logical points, below which a reported window height already
/// counts as the requested one: DPI rounding means an applied resize is
/// rarely bit-exact, and re-asking for it would be a repaint.
pub const RESIZE_TOLERANCE_PX: f32 = 1.0;

/// How many times a settled window re-asserts its height after something else
/// resized it. Bounded on purpose: a height the OS refuses to give us must not
/// turn into a frame loop (SS4: no fixed-rate repaints).
pub const MAX_RESIZE_RETRY: u8 = 3;

/// True when the window is measurably not `want_h` tall yet. An unknown
/// reported height (first frames) is not "stale": there is nothing to correct.
#[must_use]
pub fn height_is_stale(want_h: f32, actual_h: Option<f32>) -> bool {
    actual_h.is_some_and(|actual| (actual - want_h).abs() > RESIZE_TOLERANCE_PX)
}

/// True when `want_h` differs from the height we already asked for (`last_h`),
/// i.e. the only case in which sending another resize command is meaningful.
#[must_use]
pub fn is_new_height_target(want_h: f32, last_h: Option<f32>) -> bool {
    last_h.is_none_or(|last| (last - want_h).abs() >= 0.5)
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

/// Top-left corner of a launcher centred inside a monitor work-area (SS: the
/// floating box defaults to the middle of the screen; with several monitors the
/// caller picks the work area of the one under the cursor and this function
/// centres within it). Values are logical points, so per-monitor DPI scaling
/// never shifts the result (the caller already divided by the monitor scale).
/// Pure so it is testable on every platform. Returns None when the work area is
/// empty or the window cannot fit inside it.
pub fn center_on_work(work: WorkRect, win_w: f32, win_h: f32) -> Option<(f32, f32)> {
    if work.width <= 0 || work.height <= 0 || win_w < 0.0 || win_h < 0.0 {
        return None;
    }
    if win_w > work.width as f32 || win_h > work.height as f32 {
        return None;
    }
    let x = work.left as f32 + (work.width as f32 - win_w) * 0.5;
    let y = work.top as f32 + (work.height as f32 - win_h) * 0.5;
    Some((x.round(), y.round()))
}

/// Centres the window inside the work area when it fits; when the window is
/// LARGER than the work area on one axis (a narrow portrait monitor at high
/// DPI can be narrower than the 760 dp launcher), pins that axis to the work
/// edge instead of returning None like [`center_on_work`]. The window then
/// stays as much on-screen as its size allows instead of falling back to the
/// OS default placement (SS position on mixed portrait/landscape layouts).
/// Same logical-point coordinate space as [`center_on_work`].
#[must_use]
pub fn center_or_clamp_on_work(work: WorkRect, win_w: f32, win_h: f32) -> (f32, f32) {
    if work.width <= 0 || work.height <= 0 {
        return (0.0, 0.0);
    }
    let win_w = win_w.max(0.0);
    let win_h = win_h.max(0.0);
    let x = if win_w >= work.width as f32 {
        work.left as f32
    } else {
        (work.left as f32 + (work.width as f32 - win_w) * 0.5).clamp(
            work.left as f32,
            work.left as f32 + work.width as f32 - win_w,
        )
    };
    let y = if win_h >= work.height as f32 {
        work.top as f32
    } else {
        (work.top as f32 + (work.height as f32 - win_h) * 0.5).clamp(
            work.top as f32,
            work.top as f32 + work.height as f32 - win_h,
        )
    };
    (x.round(), y.round())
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
    fn height_tolerance_absorbs_dpi_rounding_at_the_boundary() {
        // Boundary: exactly the tolerance still counts as "already there".
        assert!(!height_is_stale(72.0, Some(73.0)));
        assert!(!height_is_stale(72.0, Some(71.0)));
        // Just past it, and the other side, must re-assert.
        assert!(height_is_stale(72.0, Some(73.01)));
        assert!(height_is_stale(72.0, Some(70.99)));
        // Nothing reported yet is not a mismatch to correct.
        assert!(!height_is_stale(72.0, None));
        assert!(!height_is_stale(72.0, Some(f32::NAN)));
    }

    #[test]
    fn only_a_half_point_target_change_rearms_the_resize() {
        // Sub-tolerance jitter (e.g. an easing step) is not a new target.
        assert!(!is_new_height_target(72.0, Some(72.4)));
        assert!(!is_new_height_target(72.0, Some(71.6)));
        // The boundary itself and beyond is.
        assert!(is_new_height_target(72.0, Some(72.5)));
        assert!(is_new_height_target(72.0, Some(568.0)));
        // First ask always goes out.
        assert!(is_new_height_target(72.0, None));
    }

    #[test]
    fn target_height_for_matches_row_math_and_caps() {
        // Same number as the row-count API for plain rows.
        for rows in 0..=7usize {
            assert_eq!(
                target_height_for(true, rows as f32 * row_height()),
                target_height(true, rows)
            );
        }
        // Box-only ignores content entirely (zero-input stays a bare box).
        assert_eq!(target_height_for(false, 5_000.0), target_height(false, 0));
        // Beyond the cap the launcher stops growing: internal scroll.
        assert_eq!(target_height_for(true, MAX_ROWS_H), LAUNCHER_MAX_H);
        assert_eq!(target_height_for(true, MAX_ROWS_H + 1.0), LAUNCHER_MAX_H);
        assert_eq!(target_height_for(true, 1.0e9), LAUNCHER_MAX_H);
        assert!(target_height_for(true, 1.0e9) <= LAUNCHER_MAX_H + 0.001);
    }

    #[test]
    fn target_height_for_empty_and_bad_content_is_the_tabs_floor() {
        let floor = PAD_TOP + SEARCH_BOX_H + tabs_section_h() + footer_section_h() + PAD_BOTTOM;
        assert_eq!(target_height_for(true, 0.0), floor);
        assert_eq!(target_height_for(true, -500.0), floor);
        assert_eq!(target_height_for(true, f32::NAN), floor);
        // Non-finite content is rejected to the floor, never propagated.
        assert_eq!(target_height_for(true, f32::INFINITY), floor);
        assert_eq!(target_height_for(false, f32::NAN), target_height(false, 0));
        // Boundary: one dp of content grows the window by exactly one dp.
        assert_eq!(target_height_for(true, 1.0), floor + 1.0);
    }

    #[test]
    fn reveal_reduced_motion_jumps_straight_to_target() {
        let mut anim = RevealAnim::default();
        anim.start_with(120.0, 400.0, 1_000, 0);
        assert_eq!(anim.current_h(1_000), 400.0);
        assert!(anim.settled(1_000));
        assert_eq!(anim.duration_ms(), 0);
    }

    #[test]
    fn reveal_custom_duration_scales_the_ease_and_stays_bounded() {
        let mut anim = RevealAnim::default();
        anim.start_with(0.0, 100.0, 0, 400);
        assert_eq!(anim.duration_ms(), 400);
        assert!(!anim.settled(399));
        let half = anim.progress(200);
        assert!(half > 0.4 && half < 1.0);
        assert!(anim.settled(400));
        assert_eq!(anim.current_h(400), 100.0);
        // Above the hard bound the duration is clamped, never infinite.
        let mut slow = RevealAnim::default();
        slow.start_with(0.0, 100.0, 0, u64::MAX);
        assert_eq!(slow.duration_ms(), 10 * REVEAL_MS);
        assert!(slow.settled(10 * REVEAL_MS));
        // A zero-padded duration below 1 is raised to 1, never a NaN divide.
        let mut fast = RevealAnim::default();
        fast.start_with(0.0, 50.0, 5, 1);
        assert_eq!(fast.duration_ms(), 1);
        assert!(fast.settled(6));
        assert!(fast.current_h(6).is_finite());
    }

    #[test]
    fn reveal_keeps_running_when_target_is_unchanged() {
        let mut anim = RevealAnim::default();
        anim.start(0.0, 300.0, 100);
        // Re-arming with the same target must not restart the ease.
        anim.start(10.0, 300.4, 110);
        assert_eq!(anim.progress(100 + REVEAL_MS), 1.0);
        assert_eq!(anim.current_h(100 + REVEAL_MS), 300.0);
    }

    #[test]
    fn target_height_tabs_add_gap() {
        let box_only = target_height(false, 0);
        let with_tabs_zero_rows = target_height(true, 0);
        assert!(with_tabs_zero_rows > box_only);
        assert_eq!(
            with_tabs_zero_rows - box_only,
            tabs_section_h() + footer_section_h()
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
    fn footer_and_strip_are_each_counted_once_in_the_target_height() {
        // One more row is exactly one more ROW_HEIGHT: neither the strip nor
        // the footer may be counted per row, nor forgotten altogether.
        assert_eq!(
            target_height(true, 2) - target_height(true, 1),
            crate::views::ROW_HEIGHT
        );
        assert_eq!(
            target_height(true, 0),
            PAD_TOP + SEARCH_BOX_H + tabs_section_h() + footer_section_h() + PAD_BOTTOM
        );
        // Boundary: a box-only launcher has neither strip nor footer.
        assert_eq!(target_height(false, 0), target_height(false, 400));
        assert_eq!(
            target_height(false, 0) + tabs_section_h() + footer_section_h(),
            target_height(true, 0)
        );
    }

    #[test]
    fn horizontal_padding_is_one_number_in_both_units() {
        // egui margins are integers; the layout maths and the painted inset may
        // never drift apart.
        assert_eq!(PAD_X, PAD_X_DP as f32);
        assert!((10.0..=12.0).contains(&PAD_X));
    }

    #[test]
    fn max_visible_rows_still_fit_once_the_footer_is_counted() {
        // The window cap is derived from the same sections the renderer draws:
        // the documented 7 rows must survive the cap, not be clipped by it.
        assert!(MAX_ROWS_H >= MAX_VISIBLE_ROWS as f32 * crate::views::ROW_HEIGHT_COMPACT);
        assert!(target_height(true, MAX_VISIBLE_ROWS) <= LAUNCHER_MAX_H + 0.001);
        // Content-driven and row-count APIs agree while the content still fits
        // the row budget; past it only the content view keeps growing, and it
        // saturates exactly at the documented outer cap.
        assert_eq!(
            target_height_for(true, MAX_VISIBLE_ROWS as f32 * crate::views::ROW_HEIGHT),
            target_height(true, MAX_VISIBLE_ROWS)
        );
        assert_eq!(target_height_for(true, MAX_ROWS_H), LAUNCHER_MAX_H);
        // The leftover slack is under one row, i.e. at most a partially visible
        // 8th row -- which is exactly the §6.1 "7~8 rows" band.
        let slack = MAX_ROWS_H - MAX_VISIBLE_ROWS as f32 * crate::views::ROW_HEIGHT;
        assert!((0.0..crate::views::ROW_HEIGHT).contains(&slack));
    }

    #[test]
    fn height_for_overlay_ignores_missing_demand() {
        assert_eq!(height_for_overlay(0.0), 0.0);
        assert_eq!(height_for_overlay(-1.0), 0.0);
        assert_eq!(height_for_overlay(f32::NAN), 0.0);
        assert_eq!(height_for_overlay(f32::INFINITY), 0.0);
    }

    #[test]
    fn height_for_overlay_adds_margin_and_respects_cap() {
        assert_eq!(height_for_overlay(100.0), 100.0 + OVERLAY_MARGIN * 2.0);
        assert!(height_for_overlay(0.5) > 0.0);
        assert_eq!(height_for_overlay(1.0e9), LAUNCHER_MAX_H);
        assert_eq!(height_for_overlay(LAUNCHER_MAX_H), LAUNCHER_MAX_H);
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
    fn center_on_work_centres_on_the_work_area() {
        let work = WorkRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1040,
        };
        let (x, y) = center_on_work(work, 760.0, 72.0).unwrap();
        assert_eq!((x, y), (580.0, 484.0));
    }

    #[test]
    fn center_on_work_handles_odd_remainder_with_rounding() {
        let work = WorkRect {
            left: 0,
            top: 0,
            width: 1281,
            height: 721,
        };
        let (x, y) = center_on_work(work, 760.0, 72.0).unwrap();
        // 260.5 and 324.5 round half away from zero to whole points: no
        // sub-pixel outer position.
        assert_eq!((x, y), (261.0, 325.0));
    }

    #[test]
    fn center_on_work_respects_negative_monitor_offsets() {
        // A monitor left of the primary has negative logical coordinates.
        let work = WorkRect {
            left: -1920,
            top: -200,
            width: 1920,
            height: 1040,
        };
        let (x, y) = center_on_work(work, 760.0, 72.0).unwrap();
        assert_eq!((x, y), (-1920.0 + 580.0, -200.0 + 484.0));
    }

    #[test]
    fn center_on_work_rejects_empty_or_too_small_work_area() {
        let empty = WorkRect {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        };
        assert!(center_on_work(empty, 760.0, 72.0).is_none());
        let tiny = WorkRect {
            left: 0,
            top: 0,
            width: 100,
            height: 50,
        };
        assert!(center_on_work(tiny, 760.0, 72.0).is_none());
        // A window taller than the work area must not get a negative origin.
        let short = WorkRect {
            left: 0,
            top: 0,
            width: 800,
            height: 40,
        };
        assert!(center_on_work(short, 760.0, 72.0).is_none());
    }

    #[test]
    fn center_or_clamp_centres_a_fitting_window() {
        let work = WorkRect {
            left: 0,
            top: 0,
            width: 1000,
            height: 800,
        };
        let (x, y) = center_or_clamp_on_work(work, 760.0, 72.0);
        assert_eq!((x, y), (120.0, 364.0));
    }

    #[test]
    fn center_or_clamp_pins_a_narrow_portrait_work_area() {
        // 720 dp portrait work area is narrower than the 760 dp launcher:
        // the x axis pins to the work edge, y still centres.
        let work = WorkRect {
            left: 100,
            top: 40,
            width: 720,
            height: 1800,
        };
        let (x, y) = center_or_clamp_on_work(work, 760.0, 72.0);
        assert_eq!((x, y), (100.0, 904.0));
    }

    #[test]
    fn center_or_clamp_pins_a_shallow_landscape_work_area() {
        // A landscape monitor too short for the expanded launcher pins y.
        let work = WorkRect {
            left: -1440,
            top: -640,
            width: 1152,
            height: 500,
        };
        let (x, y) = center_or_clamp_on_work(work, 760.0, 620.0);
        assert_eq!((x, y), (-1244.0, -640.0));
    }

    #[test]
    fn center_or_clamp_keeps_negative_monitor_offsets() {
        let work = WorkRect {
            left: -1440,
            top: -640,
            width: 1152,
            height: 2018,
        };
        let (x, y) = center_or_clamp_on_work(work, 760.0, 72.0);
        assert_eq!((x, y), (-1244.0, 333.0));
    }
}
