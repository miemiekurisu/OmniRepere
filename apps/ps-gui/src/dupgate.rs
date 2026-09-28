//! dupgate - v1.2 S13 duplicate-group expand state machine (pure logic).
//!
//! Two independent states per aggregated row:
//! - `Hover` : temporary, only for Exact Duplicate rows, armed after a
//!   configurable dwell (default 1000 ms, S13.2) and collapsed ~300 ms after
//!   the pointer leaves row + sub-list (S13.3).
//! - `Pinned`: explicit user action (chevron click or Right Arrow); survives
//!   pointer-out, closed only by the same gesture (or Left Arrow / Esc).
//!
//! Anti-accident rules (S13.4): the dwell timer is cancelled immediately by
//! scroll, mouse button press, focus loss, query generation change and result
//! identity change. `any_activity`/`next_timer_ms` expose the only reasons the
//! UI may schedule a repaint, which keeps an idle launcher at 0 repaints
//! (S30.1/S47.4).

use std::collections::HashMap;

/// S13.2 default dwell.
pub const DEFAULT_HOVER_MS: u64 = 1_000;
/// S13.2 custom range lower bound (inclusive).
pub const HOVER_MS_MIN: u64 = 500;
/// S13.2 custom range upper bound (inclusive).
pub const HOVER_MS_MAX: u64 = 3_000;
/// S13.3 grace before a hover-expanded group collapses after pointer-out.
pub const COLLAPSE_GRACE_MS: u64 = 300;
/// Height of one expanded physical-location sub-row (dp).
pub const CHILD_ROW_H: f32 = 26.0;

/// Dwell setting (Settings -> Search -> Duplicate results, S13.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverExpand {
    /// "关闭": manual chevron / Right Arrow still work (S13.3).
    Off,
    /// 500..=3000 ms dwell.
    DelayMs(u64),
}

impl Default for HoverExpand {
    fn default() -> Self {
        Self::DelayMs(DEFAULT_HOVER_MS)
    }
}

impl HoverExpand {
    /// Parses a settings value: `0`/`off`/`none` disables, anything else is a
    /// dwell clamped into 500..=3000 (S13.2 custom range).
    pub fn from_millis_option(value: Option<u64>) -> Self {
        match value {
            None | Some(0) => Self::Off,
            Some(ms) => Self::DelayMs(clamp_hover_ms(ms)),
        }
    }

    /// `None` when hover expand is off; otherwise the dwell in ms.
    pub fn millis(self) -> Option<u64> {
        match self {
            Self::Off => None,
            Self::DelayMs(ms) => Some(clamp_hover_ms(ms)),
        }
    }
}

/// Clamps a dwell into the legal S13.2 custom range 500..=3000.
pub fn clamp_hover_ms(ms: u64) -> u64 {
    ms.clamp(HOVER_MS_MIN, HOVER_MS_MAX)
}

/// Per-row expand state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupState {
    Collapsed,
    Hover,
    Pinned,
}

/// One live timer event the UI must eventually repaint for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// Dwell elapsed for this row at `at_ms` (expand it).
    Expand { id: u64, at_ms: u64 },
    /// Hover grace elapsed for this row at `at_ms` (collapse it).
    Collapse { id: u64, at_ms: u64 },
}

/// Bounded by the live result set: `prune` runs every frame with the ids that
/// are actually on screen (<= top_k), so the maps cannot grow across queries.
#[derive(Debug, Default)]
pub struct DupGate {
    hover: HoverExpand,
    states: HashMap<u64, GroupState>,
    /// (row id, ms when the pointer started to dwell).
    armed: Option<(u64, u64)>,
    /// (row id, ms when the hover grace ends).
    collapse_at: Option<(u64, u64)>,
    generation: u64,
}

impl DupGate {
    /// New gate for a dwell setting.
    pub fn new(hover: HoverExpand) -> Self {
        Self {
            hover,
            states: HashMap::new(),
            armed: None,
            collapse_at: None,
            generation: 0,
        }
    }

    /// Applies a dwell change at runtime; a shorter/none dwell drops timers.
    pub fn set_hover(&mut self, hover: HoverExpand) {
        self.hover = hover;
        self.armed = None;
        if hover.millis().is_none() {
            // Hover state can no longer be produced, but Pinned survives.
            self.states.retain(|_, state| *state != GroupState::Hover);
            self.collapse_at = None;
        }
    }

    /// Current dwell setting.
    pub fn hover(&self) -> HoverExpand {
        self.hover
    }

    /// S13.4: query generation change cancels every temporary state.
    pub fn on_generation(&mut self, generation: u64) {
        if self.generation != generation {
            self.generation = generation;
            self.armed = None;
            self.collapse_at = None;
            self.states.retain(|_, state| *state == GroupState::Pinned);
        }
    }

    /// Pointer is over the row with `id` (or over nothing relevant: `None`).
    /// `has_duplicates` gates the dwell (S13.2: Exact Duplicate only).
    pub fn note_hover(&mut self, id: Option<u64>, has_duplicates: bool, now_ms: u64) {
        match id {
            Some(id) => {
                // Re-entering during this row's grace window keeps it open,
                // but only when the pointer is not already dwelling on a
                // different row of the same cycle (S13.3).
                if self.collapse_is_for(id) && self.armed.is_none_or(|(a, _)| a != id) {
                    self.collapse_at = None;
                }
                if !has_duplicates || self.hover.millis().is_none() {
                    self.armed = None;
                    return;
                }
                if self.state(id) == GroupState::Pinned || self.state(id) == GroupState::Hover {
                    self.armed = None;
                    return;
                }
                // Arm the dwell only when this is a NEW dwell target. Staying
                // on the same collapsed row must keep the original start time,
                // otherwise the dwell can never fire (S13.2).
                if self.armed.is_none_or(|(armed, _)| armed != id) {
                    self.armed = Some((id, now_ms));
                    // Moving to another row starts the collapse grace for the
                    // previously hover-expanded row exactly once (S13.3); a
                    // per-frame re-arm would stretch that grace forever.
                    if let Some(prev) = self.hover_expanded_id()
                        && prev != id
                    {
                        self.begin_collapse(prev, now_ms);
                    }
                }
            }
            None => {
                self.armed = None;
                if let Some(prev) = self.hover_expanded_id() {
                    self.begin_collapse(prev, now_ms);
                }
            }
        }
    }

    /// S13.4 hard cancels (wheel, mouse button, blur, drag): the dwell stops
    /// and a hover expansion starts its collapse grace immediately.
    pub fn cancel_dwell(&mut self, now_ms: u64) {
        self.armed = None;
        if let Some(prev) = self.hover_expanded_id() {
            self.begin_collapse(prev, now_ms);
        }
    }

    /// Chevron click / Right+Left Arrow: manual pin toggle (always available,
    /// even with hover expand off - S13.3).
    pub fn toggle_pinned(&mut self, id: u64) -> GroupState {
        let next = if self.state(id) == GroupState::Pinned {
            GroupState::Collapsed
        } else {
            GroupState::Pinned
        };
        if self.armed.is_some_and(|(armed, _)| armed == id) {
            self.armed = None;
        }
        if self.collapse_is_for(id) {
            self.collapse_at = None;
        }
        self.states.insert(id, next);
        next
    }

    /// Collapses a group (Left Arrow / Esc) and disarms its dwell. Returns
    /// true only when a visible expansion actually went away.
    pub fn collapse(&mut self, id: u64) -> bool {
        // An explicit collapse also disarms a dwell that is still running on
        // this row: the user asked for "closed", so the pointer must not
        // re-open it a second later (S13.4 anti-accident intent).
        if self.armed.is_some_and(|(armed, _)| armed == id) {
            self.armed = None;
        }
        if self.state(id) == GroupState::Collapsed {
            return false;
        }
        self.states.insert(id, GroupState::Collapsed);
        self.collapse_at = None;
        true
    }

    /// Whether the group is expanded right now, advancing dwell/grace timers.
    pub fn is_expanded(&mut self, id: u64, now_ms: u64) -> bool {
        self.settle(now_ms);
        matches!(
            self.states.get(&id),
            Some(GroupState::Hover) | Some(GroupState::Pinned)
        )
    }

    /// State without advancing timers.
    pub fn state(&self, id: u64) -> GroupState {
        self.states
            .get(&id)
            .copied()
            .unwrap_or(GroupState::Collapsed)
    }

    /// Number of currently expanded groups (bounded by the live row set).
    pub fn expanded_count(&self) -> usize {
        self.states
            .values()
            .filter(|state| **state != GroupState::Collapsed)
            .count()
    }

    /// Identity prune: forgets rows that are no longer displayed and drops any
    /// timer pointing at them.
    pub fn prune(&mut self, live_ids: impl Iterator<Item = u64>) {
        let live: HashMap<u64, ()> = live_ids.map(|id| (id, ())).collect();
        self.states.retain(|id, _| live.contains_key(id));
        if self.armed.is_some_and(|(id, _)| !live.contains_key(&id)) {
            self.armed = None;
        }
        if self
            .collapse_at
            .is_some_and(|(id, _)| !live.contains_key(&id))
        {
            self.collapse_at = None;
        }
    }

    /// True while a repaint is legitimately needed to advance a timer.
    pub fn any_activity(&self) -> bool {
        self.next_timer().is_some()
    }

    /// The single pending timer (earliest deadline), if any.
    pub fn next_timer(&self) -> Option<Timer> {
        let expand = self.armed.and_then(|(id, from)| {
            Some(Timer::Expand {
                id,
                at_ms: from.saturating_add(self.hover.millis()?),
            })
        });
        let collapse = self
            .collapse_at
            .map(|(id, at)| Timer::Collapse { id, at_ms: at });
        let mut candidates = [expand, collapse].into_iter().flatten().peekable();
        let mut best = candidates.next()?;
        for candidate in candidates {
            if candidate.at_ms() < best.at_ms() {
                best = candidate;
            }
        }
        Some(best)
    }

    /// Milliseconds until the next timer fires (0 when already due).
    pub fn next_delay_ms(&self, now_ms: u64) -> Option<u64> {
        self.next_timer()
            .map(|timer| timer.at_ms().saturating_sub(now_ms))
    }

    fn begin_collapse(&mut self, id: u64, now_ms: u64) {
        let deadline = now_ms.saturating_add(COLLAPSE_GRACE_MS);
        let existing = self
            .collapse_at
            .is_some_and(|(at, at_ms)| at == id && at_ms <= deadline);
        if !existing {
            self.collapse_at = Some((id, deadline));
        }
    }

    fn collapse_is_for(&self, id: u64) -> bool {
        self.collapse_at.is_some_and(|(at, _)| at == id)
    }

    fn hover_expanded_id(&self) -> Option<u64> {
        self.states
            .iter()
            .find(|(_, state)| **state == GroupState::Hover)
            .map(|(id, _)| *id)
    }

    /// Applies due timers (dwell -> Hover, grace -> Collapsed).
    fn settle(&mut self, now_ms: u64) {
        if let Some((id, from)) = self.armed
            && let Some(dwell) = self.hover.millis()
            && now_ms.saturating_sub(from) >= dwell
        {
            self.armed = None;
            self.states.insert(id, GroupState::Hover);
        }
        if let Some((id, at)) = self.collapse_at
            && now_ms >= at
        {
            self.collapse_at = None;
            if self.state(id) == GroupState::Hover {
                self.states.insert(id, GroupState::Collapsed);
            }
        }
    }
}

impl Timer {
    /// Absolute deadline in the UI clock domain.
    pub fn at_ms(self) -> u64 {
        match self {
            Self::Expand { at_ms, .. } => at_ms,
            Self::Collapse { at_ms, .. } => at_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(ms: Option<u64>) -> DupGate {
        DupGate::new(HoverExpand::from_millis_option(ms))
    }

    /// Drives the gate forward until the dwell for `id` has fired.
    fn expand(g: &mut DupGate, id: u64, armed_at: u64) -> bool {
        g.note_hover(Some(id), true, armed_at);
        let dwell = g.hover().millis().unwrap_or(0);
        g.is_expanded(id, armed_at + dwell)
    }

    #[test]
    fn hover_setting_parses_and_clamps_every_bound() {
        assert_eq!(
            HoverExpand::default(),
            HoverExpand::DelayMs(DEFAULT_HOVER_MS)
        );
        assert_eq!(HoverExpand::from_millis_option(None), HoverExpand::Off);
        assert_eq!(HoverExpand::from_millis_option(Some(0)), HoverExpand::Off);
        assert_eq!(
            HoverExpand::from_millis_option(Some(1)),
            HoverExpand::DelayMs(HOVER_MS_MIN)
        );
        assert_eq!(
            HoverExpand::from_millis_option(Some(u64::MAX)),
            HoverExpand::DelayMs(HOVER_MS_MAX)
        );
        assert_eq!(HoverExpand::Off.millis(), None);
        assert_eq!(HoverExpand::DelayMs(9_999).millis(), Some(HOVER_MS_MAX));
        assert_eq!(clamp_hover_ms(0), HOVER_MS_MIN);
        assert_eq!(clamp_hover_ms(DEFAULT_HOVER_MS), DEFAULT_HOVER_MS);
        assert_eq!(clamp_hover_ms(u64::MAX), HOVER_MS_MAX);
    }

    #[test]
    fn dwell_expands_exactly_at_the_deadline() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(7), true, 1_000);
        assert_eq!(
            g.next_timer(),
            Some(Timer::Expand {
                id: 7,
                at_ms: 2_000
            })
        );
        assert!(g.any_activity());
        assert!(!g.is_expanded(7, 1_999));
        assert!(g.is_expanded(7, 2_000));
        assert_eq!(g.state(7), GroupState::Hover);
        assert_eq!(g.expanded_count(), 1);
        // Settled: nothing left to repaint for (S30.1 idle => 0 repaints).
        assert_eq!(g.next_timer(), None);
        assert!(!g.any_activity());
    }

    #[test]
    fn repeated_frames_on_one_row_never_re_arm_the_dwell() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(3), true, 0);
        for frame in 1..40_u64 {
            g.note_hover(Some(3), true, frame * 20);
            assert_eq!(
                g.next_timer(),
                Some(Timer::Expand {
                    id: 3,
                    at_ms: 1_000
                })
            );
        }
        assert!(!g.is_expanded(3, 999));
        assert!(g.is_expanded(3, 1_000));
    }

    #[test]
    fn rows_without_duplicates_and_pinned_rows_never_arm_a_dwell() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(1), false, 0);
        assert_eq!(g.next_timer(), None);
        g.toggle_pinned(2);
        g.note_hover(Some(2), true, 10);
        assert_eq!(g.next_timer(), None);
        g.set_hover(HoverExpand::Off);
        g.note_hover(Some(4), true, 20);
        assert_eq!(g.next_timer(), None);
    }

    #[test]
    fn hover_off_still_allows_manual_pinning() {
        let mut g = gate(None);
        g.note_hover(Some(1), true, 0);
        assert_eq!(g.state(1), GroupState::Collapsed);
        assert_eq!(g.toggle_pinned(1), GroupState::Pinned);
        assert!(g.is_expanded(1, 0));
        assert_eq!(g.toggle_pinned(1), GroupState::Collapsed);
        assert!(!g.is_expanded(1, 0));
    }

    #[test]
    fn pointer_out_collapses_a_hover_group_after_the_grace() {
        let mut g = gate(Some(1_000));
        assert!(expand(&mut g, 1, 0));
        g.note_hover(None, false, 1_100);
        assert_eq!(
            g.next_timer(),
            Some(Timer::Collapse {
                id: 1,
                at_ms: 1_100 + COLLAPSE_GRACE_MS
            })
        );
        let due = 1_100 + COLLAPSE_GRACE_MS;
        assert!(g.is_expanded(1, due - 1));
        assert!(!g.is_expanded(1, due));
        assert_eq!(g.state(1), GroupState::Collapsed);
        assert_eq!(g.expanded_count(), 0);
    }

    #[test]
    fn moving_rows_keeps_the_earliest_collapse_grace() {
        let mut g = gate(Some(1_000));
        assert!(expand(&mut g, 1, 0));
        g.note_hover(Some(2), true, 1_100);
        assert_eq!(
            g.next_timer(),
            Some(Timer::Collapse {
                id: 1,
                at_ms: 1_400
            })
        );
        // Per-frame re-entry on row 2 must not stretch row 1's grace.
        for frame in 1..20_u64 {
            g.note_hover(Some(2), true, 1_100 + frame * 10);
            assert_eq!(
                g.next_timer(),
                Some(Timer::Collapse {
                    id: 1,
                    at_ms: 1_400
                })
            );
        }
        assert!(!g.is_expanded(1, 1_400));
        // Row 2 armed at 1_290 (last frame) => dwell fires 1_000 ms later.
        assert!(g.is_expanded(2, 2_290));
        assert_eq!(g.state(2), GroupState::Hover);
    }

    #[test]
    fn re_entering_during_the_grace_keeps_the_group_open() {
        let mut g = gate(Some(1_000));
        assert!(expand(&mut g, 1, 0));
        g.note_hover(None, false, 1_100);
        assert!(g.next_timer().is_some());
        g.note_hover(Some(1), true, 1_200);
        assert_eq!(g.next_timer(), None);
        assert_eq!(g.state(1), GroupState::Hover);
        assert!(g.is_expanded(1, u64::MAX));
    }

    #[test]
    fn pinned_groups_survive_hover_off_and_new_generations() {
        let mut g = gate(Some(1_000));
        g.toggle_pinned(5);
        g.set_hover(HoverExpand::Off);
        assert!(g.is_expanded(5, 0));
        g.on_generation(9);
        assert_eq!(g.state(5), GroupState::Pinned);
        assert!(g.is_expanded(5, 0));
    }

    #[test]
    fn dwell_change_drops_armed_timers_and_hover_state() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(1), true, 0);
        // A dwell change cancels the in-flight dwell instead of shortening it.
        g.set_hover(HoverExpand::DelayMs(HOVER_MS_MIN));
        assert_eq!(g.next_timer(), None);
        assert!(expand(&mut g, 2, 10_000));
        g.set_hover(HoverExpand::Off);
        assert_eq!(g.state(2), GroupState::Collapsed);
        assert_eq!(g.next_timer(), None);
        assert_eq!(g.hover(), HoverExpand::Off);
    }

    #[test]
    fn collapse_reports_whether_it_changed_anything() {
        let mut g = gate(Some(1_000));
        assert!(!g.collapse(1));
        g.toggle_pinned(1);
        assert!(g.collapse(1));
        assert_eq!(g.state(1), GroupState::Collapsed);
        assert!(!g.collapse(1));
        // Collapsing also clears a live grace for that row.
        assert!(expand(&mut g, 2, 0));
        g.note_hover(None, false, 600);
        assert!(g.next_timer().is_some());
        assert!(g.collapse(2));
        assert_eq!(g.next_timer(), None);
    }

    #[test]
    fn collapsing_a_collapsed_row_still_disarms_its_dwell() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(2), true, 0);
        assert!(g.next_timer().is_some());
        // Nothing was open, so nothing "collapsed", but the dwell must die.
        assert!(!g.collapse(2));
        assert_eq!(g.next_timer(), None);
        assert!(!g.is_expanded(2, 60_000));
    }

    #[test]
    fn pinning_a_dwelling_row_takes_over_the_dwell() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(1), true, 0);
        assert_eq!(g.toggle_pinned(1), GroupState::Pinned);
        assert_eq!(g.next_timer(), None);
        assert!(g.is_expanded(1, 0));
    }
    #[test]
    fn generation_change_clears_temporary_state_only() {
        let mut g = gate(Some(1_000));
        assert!(expand(&mut g, 1, 0));
        g.note_hover(Some(2), true, 1_000);
        g.toggle_pinned(3);
        g.on_generation(2);
        assert_eq!(g.state(1), GroupState::Collapsed);
        assert_eq!(g.state(2), GroupState::Collapsed);
        assert_eq!(g.state(3), GroupState::Pinned);
        assert_eq!(g.next_timer(), None);
        assert_eq!(g.expanded_count(), 1);
        // Same generation is a no-op (per-frame call must not drop pins).
        g.on_generation(2);
        assert_eq!(g.state(3), GroupState::Pinned);
    }

    #[test]
    fn prune_forgets_rows_that_left_the_screen() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(1), true, 0);
        g.toggle_pinned(3);
        g.prune([3_u64, 4].into_iter());
        assert_eq!(g.next_timer(), None);
        assert_eq!(g.expanded_count(), 1);
        g.prune(std::iter::empty::<u64>());
        assert_eq!(g.expanded_count(), 0);
        assert_eq!(g.state(3), GroupState::Collapsed);
    }

    #[test]
    fn a_default_gate_behaves_like_the_default_dwell_setting() {
        let mut g = DupGate::default();
        assert_eq!(g.hover(), HoverExpand::default());
        assert_eq!(g.expanded_count(), 0);
        assert!(!g.any_activity());
        assert!(expand(&mut g, 1, 0));
    }
    #[test]
    fn pinning_a_dwelling_grace_row_cancels_the_collapse() {
        let mut g = gate(Some(1_000));
        assert!(expand(&mut g, 1, 0));
        g.note_hover(None, false, 1_100);
        assert!(matches!(
            g.next_timer(),
            Some(Timer::Collapse { id: 1, .. })
        ));
        // Pinning during the grace is an explicit keep-open: no timer left.
        assert_eq!(g.toggle_pinned(1), GroupState::Pinned);
        assert_eq!(g.next_timer(), None);
        assert!(g.is_expanded(1, u64::MAX));
    }

    #[test]
    fn prune_drops_a_collapse_timer_pointing_at_a_dead_row() {
        let mut g = gate(Some(1_000));
        assert!(expand(&mut g, 1, 0));
        g.note_hover(None, false, 1_100);
        assert!(g.next_timer().is_some());
        g.prune([2_u64].into_iter());
        assert_eq!(g.next_timer(), None);
        assert_eq!(g.expanded_count(), 0);
    }
    #[test]
    fn cancel_dwell_kills_the_timer_and_starts_the_grace() {
        let mut g = gate(Some(1_000));
        g.note_hover(Some(1), true, 0);
        g.cancel_dwell(500);
        assert_eq!(g.next_timer(), None);
        assert!(!g.is_expanded(1, 5_000));
        assert!(expand(&mut g, 2, 10_000));
        g.cancel_dwell(11_000);
        assert_eq!(
            g.next_timer(),
            Some(Timer::Collapse {
                id: 2,
                at_ms: 11_000 + COLLAPSE_GRACE_MS
            })
        );
    }

    #[test]
    fn next_delay_counts_down_and_clamps_at_zero() {
        let mut g = gate(Some(1_000));
        assert_eq!(g.next_delay_ms(0), None);
        g.note_hover(Some(1), true, 1_000);
        assert_eq!(g.next_delay_ms(1_000), Some(1_000));
        assert_eq!(g.next_delay_ms(1_500), Some(500));
        assert_eq!(g.next_delay_ms(u64::MAX), Some(0));
    }

    #[test]
    fn timer_deadline_accessor_covers_both_variants() {
        assert_eq!(Timer::Expand { id: 1, at_ms: 10 }.at_ms(), 10);
        assert_eq!(Timer::Collapse { id: 1, at_ms: 20 }.at_ms(), 20);
        assert_eq!(CHILD_ROW_H, 26.0);
    }
}
