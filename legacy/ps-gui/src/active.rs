//! active - v1.2 S21.2 "last-input-wins" Active Result arbitration.
//!
//! Keyboard selection must not be stolen by a pointer that merely happens to
//! rest on another row; only *significant* pointer movement (about 2~3
//! logical px, S21.2) hands the Active Result over to the hovered row. A
//! click always owns. Right-button targeting is separate and always uses the
//! row under the pointer (S20), so it is deliberately not modelled here.

/// Movement (logical px) that counts as "the user actually moved the mouse".
pub const HOVER_TAKEOVER_PX: f32 = 3.0;

/// Who currently owns the Active Result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// Arrow keys / Enter / explicit programmatic selection.
    Keyboard,
    /// Pointer motion past the threshold, or a click.
    Pointer,
}

/// Pure last-input-wins tracker. `Default` starts in keyboard ownership.
#[derive(Debug, Clone)]
pub struct ActiveOwner {
    owner: Owner,
    /// Where the pointer was when ownership last changed / started being
    /// measured. `None` means "no reference yet: the next motion only
    /// anchors, it does not take over".
    anchor: Option<(f32, f32)>,
    /// Squared threshold, cached to keep the hot path sqrt-free.
    threshold_sq: f32,
}

impl Default for ActiveOwner {
    fn default() -> Self {
        Self {
            owner: Owner::Keyboard,
            anchor: None,
            threshold_sq: HOVER_TAKEOVER_PX * HOVER_TAKEOVER_PX,
        }
    }
}

impl ActiveOwner {
    /// Current owner.
    pub fn owner(&self) -> Owner {
        self.owner
    }

    /// True while keyboard still owns the Active Result.
    pub fn keyboard_owns(&self) -> bool {
        self.owner() == Owner::Keyboard
    }

    /// `Up`/`Down`/`Enter` selection: keyboard takes over and the pointer
    /// reference is dropped, so a stationary cursor cannot steal the choice
    /// back on the next tiny jitter.
    pub fn note_key_select(&mut self) {
        self.owner = Owner::Keyboard;
        self.anchor = None;
    }

    /// Explicit click on a row: pointer owns (selection happens by click).
    pub fn note_click(&mut self) {
        self.owner = Owner::Pointer;
        self.anchor = None;
    }

    /// Feeds one pointer-motion sample. Returns `true` exactly on the motion
    /// that transfers ownership to the pointer (so the caller moves the Active
    /// Result once, not on every frame).
    pub fn note_pointer_motion(&mut self, x: f32, y: f32) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        let Some((ax, ay)) = self.anchor else {
            self.anchor = Some((x, y));
            return false;
        };
        let dx = x - ax;
        let dy = y - ay;
        if dx * dx + dy * dy < self.threshold_sq {
            return false;
        }
        self.anchor = Some((x, y));
        if self.owner == Owner::Pointer {
            return false;
        }
        self.owner = Owner::Pointer;
        true
    }

    /// Ownership hand-back without moving the anchor (used when a popup closes
    /// and the previous keyboard Active Result must be restored, S21.2).
    pub fn restore_keyboard(&mut self) {
        self.owner = Owner::Keyboard;
        self.anchor = None;
    }

    /// Drops the motion reference (pointer left the window / window hidden).
    pub fn reset_anchor(&mut self) {
        self.anchor = None;
    }
}

#[cfg(test)]
mod tests {
    use super::{ActiveOwner, HOVER_TAKEOVER_PX, Owner};

    #[test]
    fn default_starts_with_keyboard_ownership() {
        let active = ActiveOwner::default();
        assert_eq!(active.owner(), Owner::Keyboard);
        assert!(active.keyboard_owns());
    }

    #[test]
    fn first_pointer_sample_only_anchors() {
        let mut active = ActiveOwner::default();
        assert!(!active.note_pointer_motion(100.0, 100.0));
        assert!(active.keyboard_owns());
    }

    #[test]
    fn motion_below_threshold_does_not_take_over() {
        let mut active = ActiveOwner::default();
        active.note_pointer_motion(100.0, 100.0);
        let just_under = HOVER_TAKEOVER_PX - 0.5;
        assert!(!active.note_pointer_motion(100.0 + just_under, 100.0));
        assert!(active.keyboard_owns());
    }

    #[test]
    fn motion_at_threshold_takes_over_once() {
        let mut active = ActiveOwner::default();
        active.note_pointer_motion(0.0, 0.0);
        // Boundary: exactly the threshold is "significant" movement.
        assert!(active.note_pointer_motion(HOVER_TAKEOVER_PX, 0.0));
        assert!(!active.keyboard_owns());
        // Already owned by the pointer: further motion never re-transfers.
        assert!(!active.note_pointer_motion(HOVER_TAKEOVER_PX * 4.0, 0.0));
    }

    #[test]
    fn click_owns_and_drops_the_anchor() {
        let mut active = ActiveOwner::default();
        active.note_pointer_motion(0.0, 0.0);
        active.note_click();
        assert_eq!(active.owner(), Owner::Pointer);
        assert!(!active.note_pointer_motion(500.0, 500.0));
    }

    #[test]
    fn key_select_hands_ownership_back_to_the_keyboard() {
        let mut active = ActiveOwner::default();
        active.note_pointer_motion(0.0, 0.0);
        active.note_pointer_motion(50.0, 0.0);
        assert!(!active.keyboard_owns());
        active.note_key_select();
        assert!(active.keyboard_owns());
        // A resting cursor must not steal the Active Result back (§21.2).
        assert!(!active.note_pointer_motion(400.0, 400.0));
        assert!(active.keyboard_owns());
    }

    #[test]
    fn restore_keyboard_hands_back_without_moving() {
        let mut active = ActiveOwner::default();
        active.note_click();
        active.restore_keyboard();
        assert!(active.keyboard_owns());
    }

    #[test]
    fn reset_anchor_makes_the_next_sample_only_anchor() {
        let mut active = ActiveOwner::default();
        active.note_pointer_motion(0.0, 0.0);
        active.reset_anchor();
        assert!(!active.note_pointer_motion(900.0, 900.0));
        assert!(active.keyboard_owns());
    }

    #[test]
    fn non_finite_samples_are_ignored_without_losing_the_anchor() {
        let mut active = ActiveOwner::default();
        assert!(!active.note_pointer_motion(f32::NAN, 0.0));
        assert!(!active.note_pointer_motion(0.0, f32::INFINITY));
        active.note_pointer_motion(10.0, 10.0);
        assert!(!active.note_pointer_motion(f32::NAN, f32::NAN));
        assert!(active.note_pointer_motion(10.0 + HOVER_TAKEOVER_PX, 10.0));
    }

    /// Doc 21.2 scenario Q at the ownership layer: arrows select, a pointer
    /// resting on another row must not steal the Active Result, and a real
    /// move past the threshold transfers it exactly once.
    #[test]
    fn scenario_q_arrows_then_resting_pointer_then_real_motion() {
        let mut active = ActiveOwner::default();
        // The pointer is already parked on row 0 before the keyboard is used.
        active.note_pointer_motion(40.0, 120.0);
        // Arrow keys own the Active Result and drop the pointer reference.
        active.note_key_select();
        active.note_key_select();
        assert!(active.keyboard_owns());
        // A resting pointer emits no motion at all: eight identical samples
        // must leave the keyboard in charge.
        for _ in 0..8 {
            assert!(!active.note_pointer_motion(40.0, 120.0));
        }
        assert!(active.keyboard_owns());
        // Real motion past the threshold takes the Active Result over once.
        assert!(active.note_pointer_motion(40.0, 120.0 + HOVER_TAKEOVER_PX + 1.0));
        assert_eq!(active.owner(), Owner::Pointer);
    }

    #[test]
    fn state_is_inspectable_for_diagnostics() {
        assert!(format!("{:?}", ActiveOwner::default()).contains("Keyboard"));
        assert!(format!("{:?}", Owner::Pointer).contains("Pointer"));
    }
}
