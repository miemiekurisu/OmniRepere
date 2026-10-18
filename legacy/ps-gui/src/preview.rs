//! PreviewGate — selection-stable preview trigger (GUI authority doc §18.2:
//! rapid ↑/↓ scanning must not launch an expensive preview per row; only
//! load after the selection has been stable for a bounded window).
//!
//! Pure logic with an injectable clock (u64 ms) so the settle behaviour is
//! fully covered by unit tests (AGENTS.md §11 FakeClock is allowed here).

/// Bounded settle window before a preview load is fired.
pub const DEFAULT_SETTLE_MS: u64 = 90;

#[derive(Debug)]
pub struct PreviewGate {
    /// Currently selected object id being gated.
    target: Option<u64>,
    /// Wall-clock (ms) when `target` first became stable, if any.
    stable_since_ms: Option<u64>,
    /// The load already fired for the current `target` (fires exactly once).
    armed: bool,
    settle_ms: u64,
}

impl PreviewGate {
    pub fn new(settle_ms: u64) -> Self {
        Self {
            target: None,
            stable_since_ms: None,
            armed: false,
            settle_ms: settle_ms.max(1),
        }
    }

    /// Notifies the gate that the selection changed (or cleared). Any new or
    /// different id restarts the settle timer at `now_ms`; the same id
    /// re-selected after a clear restarts as well.
    pub fn on_change(&mut self, id: Option<u64>, now_ms: u64) {
        if self.target != id {
            self.target = id;
            self.stable_since_ms = Some(now_ms);
            self.armed = false;
        }
    }

    /// Advances the gate clock; returns `Some(id)` exactly once per target
    /// once it has stayed stable for `settle_ms`.
    pub fn tick(&mut self, now_ms: u64) -> Option<u64> {
        if self.armed {
            return None;
        }
        let id = self.target?;
        let start = *self.stable_since_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(start) < self.settle_ms {
            return None;
        }
        self.armed = true;
        Some(id)
    }

    /// Clears everything (e.g. query changed / results replaced).
    pub fn reset(&mut self) {
        self.target = None;
        self.stable_since_ms = None;
        self.armed = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fires_once_after_settle_window() {
        let mut g = PreviewGate::new(100);
        g.on_change(Some(7), 0);
        assert_eq!(g.tick(50), None); // not yet stable
        assert_eq!(g.tick(99), None); // boundary - 1
        assert_eq!(g.tick(100), Some(7)); // boundary: fires
        assert_eq!(g.tick(200), None); // armed: no second fire
    }

    #[test]
    fn change_restarts_the_timer() {
        let mut g = PreviewGate::new(100);
        g.on_change(Some(1), 0);
        assert_eq!(g.tick(120), Some(1));
        g.on_change(Some(2), 130);
        assert_eq!(g.tick(150), None); // restarted
        assert_eq!(g.tick(229), None);
        assert_eq!(g.tick(230), Some(2)); // 130 + 100
    }

    #[test]
    fn same_selection_during_arming_is_idempotent() {
        let mut g = PreviewGate::new(100);
        g.on_change(Some(1), 0);
        g.on_change(Some(1), 10); // same id: keep timer
        assert_eq!(g.tick(50), None);
        assert_eq!(g.tick(100), Some(1));
        g.on_change(Some(1), 500); // same id as current target: still armed
        assert_eq!(g.tick(600), None);
    }

    #[test]
    fn clear_rearms_next_selection() {
        let mut g = PreviewGate::new(50);
        g.on_change(Some(3), 0);
        assert_eq!(g.tick(50), Some(3));
        g.on_change(None, 100); // cleared
        assert_eq!(g.tick(200), None); // nothing to preview
        g.on_change(Some(9), 300);
        assert_eq!(g.tick(349), None);
        assert_eq!(g.tick(350), Some(9)); // fresh settle for the new id
    }

    #[test]
    fn settle_window_is_at_least_one_ms() {
        let g = PreviewGate::new(0);
        assert!(g.settle_ms >= 1);
    }

    #[test]
    fn reset_clears_everything() {
        let mut g = PreviewGate::new(50);
        g.on_change(Some(4), 0);
        assert_eq!(g.tick(50), Some(4));
        g.reset();
        assert_eq!(g.tick(100), None);
        g.on_change(Some(5), 120);
        assert_eq!(g.tick(169), None);
        assert_eq!(g.tick(170), Some(5));
    }
}
