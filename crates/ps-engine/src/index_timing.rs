//! Opt-in wall-clock probes for the ingest path.
//!
//! The heavy plane runs on one thread and the model server behind it answers one request at a
//! time, so a single total for "the index took an hour" cannot say where the hour went.  This
//! module supplies a zero-allocation RAII guard that records one phase when, and only when, the
//! operator asks with `PS_INDEX_TIMING=1`.  With the lever off a probe costs one cached boolean
//! and emits nothing, which is what makes it acceptable on the ingest hot path.
//!
//! Deliberately not a metric registry: no accumulated state to bound, no lock, no thread, and
//! the aggregation lives in the analyser that reads the log rather than in the daemon.

use std::ffi::OsStr;
use std::time::Instant;

/// The `target` written on every event, so an analyser selects these lines and nothing else
/// regardless of the surrounding log level.
pub(crate) const TARGET: &str = "ps_index_timing";

/// The variable that turns the probes on.  Read once per process: a lever that could flip
/// mid-pass would attribute a phase to whichever half of the pass happened to be counting.
pub(crate) const ENV_LEVER: &str = "PS_INDEX_TIMING";

/// Decide the lever from an environment value.  Split out of the cached reader so the rule is
/// testable: the process reads the environment once, so a test that flipped the variable
/// afterwards would otherwise pass or fail on test ordering rather than on the rule.
#[must_use]
pub(crate) fn enabled_from(value: Option<&OsStr>) -> bool {
    let Some(raw) = value else {
        return false;
    };
    let text = raw.to_string_lossy();
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "on" | "yes"
    )
}

fn enabled() -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| enabled_from(std::env::var_os(ENV_LEVER).as_deref()))
}

/// One wall-clock span on the ingest path, written when the guard leaves scope.
pub(crate) struct PhaseTiming {
    phase: &'static str,
    started: Option<Instant>,
    object_id: u64,
    root_id: u64,
    bytes: u64,
}

/// Begin one phase, or a do-nothing placeholder of the same shape when the lever is off.
/// Bind the result to a *named* binding (`let _phase = ..`): `let _ = ..` drops the guard on
/// the next line and would record a span of zero.
#[must_use]
pub(crate) fn start(phase: &'static str) -> PhaseTiming {
    PhaseTiming {
        phase,
        started: enabled().then(Instant::now),
        object_id: 0,
        root_id: 0,
        bytes: 0,
    }
}

impl PhaseTiming {
    /// Attribute the span to one object id.  Chains; the value is only ever read on the
    /// emitting path, so attributing costs nothing while the lever is off.
    #[must_use]
    pub(crate) fn object(mut self, object_id: u64) -> Self {
        self.object_id = object_id;
        self
    }

    /// Attribute the span to one source root.  Per-root passes (reconcile) would
    /// otherwise be unattributable: one slow network root and one slow local root
    /// produce the same anonymous total.
    #[must_use]
    pub(crate) fn root(mut self, root_id: u64) -> Self {
        self.root_id = root_id;
        self
    }

    /// Attribute the span to the number of bytes it was about.
    #[must_use]
    pub(crate) fn bytes(mut self, bytes: u64) -> Self {
        self.bytes = bytes;
        self
    }

    /// Attribute the span to a decoded mono-f32 audio payload.  Set after the
    /// decode so the ASR lane records what it actually read; saturates on the
    /// multiplication instead of wrapping or panicking, because a probe value
    /// must never be able to fail an ingest lane.
    pub(crate) fn set_audio_samples(&mut self, sample_count: usize) {
        self.bytes = u64::try_from(sample_count)
            .ok()
            .and_then(|count| count.checked_mul(4))
            .unwrap_or(u64::MAX);
    }

    #[cfg(test)]
    fn with_started(phase: &'static str, started: Option<Instant>) -> Self {
        Self {
            phase,
            started,
            object_id: 0,
            root_id: 0,
            bytes: 0,
        }
    }
}

/// Saturating narrowing of an elapsed microsecond count.
///
/// Split out of `Drop` because the saturating arm is otherwise unreachable: no probe span can
/// last 584 000 years, and a conversion that no test can exercise is a conversion nobody has
/// checked.
#[must_use]
fn saturating_micros(elapsed_micros: u128) -> u64 {
    u64::try_from(elapsed_micros).unwrap_or(u64::MAX)
}

impl Drop for PhaseTiming {
    fn drop(&mut self) {
        let Some(started) = self.started else {
            return;
        };
        let micros = saturating_micros(started.elapsed().as_micros());
        tracing::info!(
            target: TARGET,
            phase = self.phase,
            object_id = self.object_id,
            root_id = self.root_id,
            bytes = self.bytes,
            micros,
            "index phase timing",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_from_unset_is_false() {
        assert!(!enabled_from(None));
    }

    #[test]
    fn enabled_from_accepts_every_documented_spelling() {
        for value in ["1", "true", "TRUE", "On", "yes", " 1 "] {
            assert!(enabled_from(Some(OsStr::new(value))), "value={value:?}");
        }
    }

    #[test]
    fn enabled_from_rejects_everything_else() {
        for value in ["", "0", "false", "off", "no", "2", "truthy"] {
            assert!(!enabled_from(Some(OsStr::new(value))), "value={value:?}");
        }
    }

    #[test]
    fn start_chains_attribution_without_allocating() {
        let guard = start("test.chain").object(u64::MAX).root(9).bytes(u64::MAX);
        assert_eq!(guard.object_id, u64::MAX);
        assert_eq!(guard.root_id, 9);
        assert_eq!(guard.bytes, u64::MAX);
        assert_eq!(guard.phase, "test.chain");
    }

    #[test]
    fn a_guard_that_never_started_drops_silently() {
        let guard = PhaseTiming::with_started("test.off", None)
            .object(1)
            .root(1);
        drop(guard);
    }

    #[test]
    fn a_guard_that_started_drops_with_an_elapsed_duration() {
        let guard = PhaseTiming::with_started("test.on", Some(Instant::now())).bytes(7);
        drop(guard);
    }

    #[test]
    fn audio_sample_attribution_saturates_instead_of_wrapping() {
        let mut guard = PhaseTiming::with_started("test.bytes", None);
        guard.set_audio_samples(0);
        assert_eq!(guard.bytes, 0);
        guard.set_audio_samples(1);
        assert_eq!(guard.bytes, 4);
        guard.set_audio_samples(usize::MAX);
        assert_eq!(guard.bytes, u64::MAX);
    }

    #[test]
    fn a_microsecond_count_wider_than_u64_saturates_instead_of_wrapping() {
        assert_eq!(saturating_micros(0), 0);
        assert_eq!(saturating_micros(1_000_000), 1_000_000);
        assert_eq!(saturating_micros(u128::from(u64::MAX)), u64::MAX);
        assert_eq!(saturating_micros(u128::from(u64::MAX) + 1), u64::MAX);
    }

    #[test]
    fn the_cached_lever_agrees_with_the_pure_rule() {
        assert_eq!(
            enabled(),
            enabled_from(std::env::var_os(ENV_LEVER).as_deref())
        );
    }
}
