//! Process scheduling class for the daemon planes (AGENTS 1 bounded CPU,
//! 35 ResourceGovernor).
//!
//! The three planes have opposite jobs. `personal-indexd` drains a backlog:
//! throughput work with no deadline, and the only plane that reads whole
//! files, decodes photos and runs model lanes. `personal-queryd` and
//! `personal-searchd` answer a person who is typing: their budget is tens of
//! milliseconds and one core is enough. Running all three at the default
//! class means the backlog wins, because a backlog is always hungry -- the
//! measured symptom was the launcher's own posted work waiting 47-106 ms for
//! a core that ingest threads already held, while the host sat 75 % idle.
//!
//! Lowering the *process* class is the whole lever on Windows: a thread's
//! I/O priority is derived from its base CPU priority (below-normal lands on
//! Low, idle on Very Low), so the same call that yields the core also stops
//! an ingest burst from queueing ahead of the photo read behind a preview.
//! No per-thread plumbing, and threads the plane spawns later inherit the
//! class, including model subprocesses.

/// The classes the config vocabulary accepts, in ascending urgency.
pub const PROCESS_PRIORITY_TOKENS: [&str; 4] =
    ["background", "below_normal", "normal", "above_normal"];

/// Scheduling class for a whole daemon process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessPriority {
    /// Throughput only: yields to every interactive thread, I/O Very Low.
    Background,
    /// Ingest default: one notch under the foreground, I/O Low.
    BelowNormal,
    /// The OS default, and what the interactive query planes insist on.
    Normal,
    /// Escape hatch for a host where the query plane still loses.
    AboveNormal,
}

impl ProcessPriority {
    /// The canonical config token for this class.
    #[must_use]
    pub fn token(self) -> &'static str {
        match self {
            Self::Background => "background",
            Self::BelowNormal => "below_normal",
            Self::Normal => "normal",
            Self::AboveNormal => "above_normal",
        }
    }
}

impl std::fmt::Display for ProcessPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.token())
    }
}

/// Why the OS refused the class. A daemon never fails to start over this:
/// a plane that cannot change its own scheduling class is still a working
/// plane, so callers log the message and carry on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriorityError(String);

impl std::fmt::Display for PriorityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "set scheduling class: {}", self.0)
    }
}

impl std::error::Error for PriorityError {}

/// Parse one config token; `None` outside `PROCESS_PRIORITY_TOKENS`.
#[must_use]
pub fn parse(token: &str) -> Option<ProcessPriority> {
    match token {
        "background" => Some(ProcessPriority::Background),
        "below_normal" => Some(ProcessPriority::BelowNormal),
        "normal" => Some(ProcessPriority::Normal),
        "above_normal" => Some(ProcessPriority::AboveNormal),
        _ => None,
    }
}

/// Applies `priority` to the calling process.
pub fn apply(priority: ProcessPriority) -> Result<(), PriorityError> {
    imp::apply(priority)
}

/// Reads the class back so a plane logs what it got rather than what it
/// asked for. `None` when the OS reports something outside the four classes
/// (a realtime class, inherited from a parent or a service launcher) or
/// refuses the query.
#[must_use]
pub fn current() -> Option<ProcessPriority> {
    imp::current()
}

/// Entry point for a daemon main: resolve a config token, apply it, report
/// the class that is actually in force. An unrecognised token degrades to
/// `fallback` (ps-config rejects unknown tokens at load, so this only covers
/// a caller passing something it invented).
pub fn apply_token(
    token: &str,
    fallback: ProcessPriority,
) -> Result<ProcessPriority, PriorityError> {
    let priority = parse(token).unwrap_or(fallback);
    apply(priority)?;
    Ok(priority)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{PriorityError, ProcessPriority};
    use windows_sys::Win32::System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess,
        GetPriorityClass, IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, SetPriorityClass,
        SetProcessPriorityBoost,
    };

    #[must_use]
    pub(super) fn class_bits(priority: ProcessPriority) -> u32 {
        match priority {
            ProcessPriority::Background => IDLE_PRIORITY_CLASS,
            ProcessPriority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            ProcessPriority::Normal => NORMAL_PRIORITY_CLASS,
            ProcessPriority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        }
    }

    /// Buckets a class the OS reports back into the four rungs we own.
    /// Anything else is `None`, which covers both the documented `0` failure
    /// return of `GetPriorityClass` and a class outside the vocabulary (a
    /// realtime class inherited from a parent or a service launcher).
    #[must_use]
    pub(super) fn class_from_bits(bits: u32) -> Option<ProcessPriority> {
        match bits {
            IDLE_PRIORITY_CLASS => Some(ProcessPriority::Background),
            BELOW_NORMAL_PRIORITY_CLASS => Some(ProcessPriority::BelowNormal),
            NORMAL_PRIORITY_CLASS => Some(ProcessPriority::Normal),
            ABOVE_NORMAL_PRIORITY_CLASS => Some(ProcessPriority::AboveNormal),
            _ => None,
        }
    }

    /// The two scheduler syscalls `apply` needs, as a seam. Production uses
    /// `WinSyscalls`; the two decisions (a refusal must surface, `background`
    /// must give up the foreground boost) live in `apply_via`, so both are
    /// testable without driving the test process itself to IDLE — which would
    /// starve every other test on the machine for the duration.
    pub(super) trait Syscalls {
        fn set_class(&self, bits: u32) -> Result<(), std::io::Error>;
        fn set_foreground_boost(&self, enable: bool);
    }

    struct WinSyscalls;

    impl Syscalls for WinSyscalls {
        fn set_class(&self, bits: u32) -> Result<(), std::io::Error> {
            // SAFETY: GetCurrentProcess() is the current-process pseudohandle,
            // valid for the life of the process and never closed; `bits` is
            // one of the four documented priority-class constants.
            if unsafe { SetPriorityClass(GetCurrentProcess(), bits) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        }

        fn set_foreground_boost(&self, enable: bool) {
            // SAFETY: same pseudohandle; the second argument is the documented
            // TRUE/FALSE pair (TRUE DISABLES the boost), the call is advisory,
            // and it is reversible.
            unsafe { SetProcessPriorityBoost(GetCurrentProcess(), i32::from(!enable)) };
        }
    }

    pub(super) fn apply_via<S: Syscalls + ?Sized>(
        sys: &S,
        priority: ProcessPriority,
    ) -> Result<(), PriorityError> {
        if let Err(error) = sys.set_class(class_bits(priority)) {
            return Err(PriorityError(error.to_string()));
        }
        if priority == ProcessPriority::Background {
            // The foreground boost is granted for a quantum to the thread
            // that owns the window receiving input; a backlog must not
            // collect it second-hand. Advisory, and its failure is not
            // actionable, which is why the class above already succeeded.
            sys.set_foreground_boost(false);
        }
        Ok(())
    }

    pub fn apply(priority: ProcessPriority) -> Result<(), PriorityError> {
        apply_via(&WinSyscalls, priority)
    }

    #[must_use]
    pub fn current() -> Option<ProcessPriority> {
        // SAFETY: pseudohandle as above; 0 is the documented failure return
        // and `class_from_bits` maps it to `None`.
        class_from_bits(unsafe { GetPriorityClass(GetCurrentProcess()) })
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{PriorityError, ProcessPriority};

    /// Requested niceness per class. Positive steps only need privilege on
    /// the way *up*, which is why AboveNormal is the only negative rung and
    /// why the interactive planes stay at 0 by default.
    #[must_use]
    pub(super) fn niceness(priority: ProcessPriority) -> i32 {
        match priority {
            ProcessPriority::Background => 10,
            ProcessPriority::BelowNormal => 5,
            ProcessPriority::Normal => 0,
            ProcessPriority::AboveNormal => -5,
        }
    }

    /// Buckets an observed niceness back into a class, so `apply` and
    /// `current` agree for the four rung values and a hand-reniced process
    /// still lands on the nearest rung instead of `None`.
    #[must_use]
    pub(super) fn classify_niceness(value: i32) -> ProcessPriority {
        if value >= 8 {
            ProcessPriority::Background
        } else if value >= 3 {
            ProcessPriority::BelowNormal
        } else if value <= -3 {
            ProcessPriority::AboveNormal
        } else {
            ProcessPriority::Normal
        }
    }

    #[cfg(target_os = "macos")]
    fn errno() -> i32 {
        // SAFETY: thread-local errno cell, writable by the C runtime only.
        unsafe { *libc::__error() }
    }

    #[cfg(target_os = "macos")]
    fn set_errno(value: i32) {
        // SAFETY: thread-local errno cell, written back with a prior read.
        unsafe { *libc::__error() = value }
    }

    #[cfg(not(target_os = "macos"))]
    fn errno() -> i32 {
        // SAFETY: thread-local errno cell, writable by the C runtime only.
        unsafe { *libc::__errno_location() }
    }

    #[cfg(not(target_os = "macos"))]
    fn set_errno(value: i32) {
        // SAFETY: thread-local errno cell, written back with a prior read.
        unsafe { *libc::__errno_location() = value }
    }

    pub fn apply(priority: ProcessPriority) -> Result<(), PriorityError> {
        // SAFETY: PRIO_PROCESS with the self address touches this process
        // only; every argument is a literal or one of the four rungs inside
        // PRIO_MIN..=PRIO_MAX, and the zero literal adopts the `id_t`/`c_int`
        // type each platform's signature asks for.
        let set = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, niceness(priority)) };
        if set != 0 {
            return Err(PriorityError(std::io::Error::last_os_error().to_string()));
        }
        Ok(())
    }

    #[must_use]
    pub fn current() -> Option<ProcessPriority> {
        let previous = errno();
        // SAFETY: self-addressing query; getpriority returns -1 both as a
        // legitimate value and as the error signal, so errno decides.
        let value = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        if value == -1 && errno() != 0 {
            return None;
        }
        set_errno(previous);
        Some(classify_niceness(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_token_round_trips_to_its_class() {
        for token in PROCESS_PRIORITY_TOKENS {
            let priority = parse(token).unwrap_or_else(|| panic!("{token} parses"));
            assert_eq!(priority.token(), token);
        }
    }

    #[test]
    fn parse_rejects_everything_outside_the_vocabulary() {
        for token in [
            "",
            " ",
            "Background",
            "high",
            "idle",
            "below-normal",
            "normal ",
        ] {
            assert_eq!(parse(token), None, "{token:?} must not parse");
        }
    }

    #[test]
    fn display_is_the_config_token() {
        assert_eq!(ProcessPriority::BelowNormal.to_string(), "below_normal");
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn niceness_round_trips_through_the_classifier() {
        use super::imp::{classify_niceness, niceness};

        for priority in [
            ProcessPriority::Background,
            ProcessPriority::BelowNormal,
            ProcessPriority::Normal,
            ProcessPriority::AboveNormal,
        ] {
            assert_eq!(classify_niceness(niceness(priority)), priority);
        }
        // Nearest rung, not a rejection: a hand-reniced parent still maps.
        assert_eq!(classify_niceness(19), ProcessPriority::Background);
        assert_eq!(classify_niceness(4), ProcessPriority::BelowNormal);
        assert_eq!(classify_niceness(1), ProcessPriority::Normal);
        assert_eq!(classify_niceness(-19), ProcessPriority::AboveNormal);
    }

    #[test]
    fn apply_token_falls_back_on_an_unknown_token() {
        // The pure half: resolution happens before the syscall, so the
        // fallback must be what a successful call reports as applied.
        assert_eq!(
            parse("nonsense").unwrap_or(ProcessPriority::BelowNormal),
            ProcessPriority::BelowNormal
        );
    }

    /// The real OS boundary (AGENTS 5.3: exercised on the host, never
    /// mocked). One test owns the process-wide class on purpose; it puts the
    /// host default back before returning.
    /// The real OS boundary (AGENTS 5.3: exercised on the host, never
    /// mocked). One test owns the process-wide class on purpose; it puts the
    /// host default back before returning.
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_apply_and_read_back_the_real_class() {
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetProcessPriorityBoost, SetProcessPriorityBoost,
        };

        apply(ProcessPriority::BelowNormal).expect("below-normal is always grantable to self");
        assert_eq!(current(), Some(ProcessPriority::BelowNormal));
        apply_token("above_normal", ProcessPriority::Background)
            .expect("above-normal is grantable to self without privilege");
        assert_eq!(current(), Some(ProcessPriority::AboveNormal));

        // The rung that also has to surrender the foreground boost, asserted
        // at the real boundary rather than through the seam: the setter takes
        // "disable", so the getter must report the boost as disabled.
        apply(ProcessPriority::Background).expect("lowering my own class needs no privilege");
        assert_eq!(current(), Some(ProcessPriority::Background));
        let mut disabled = 0_i32;
        // SAFETY: current-process pseudohandle plus a writable out-parameter
        // that outlives the synchronous call.
        let readable = unsafe { GetProcessPriorityBoost(GetCurrentProcess(), &mut disabled) };
        // Restore before anything else in this binary can be scheduled at IDLE.
        apply(ProcessPriority::Normal).expect("restore");
        assert_eq!(current(), Some(ProcessPriority::Normal));
        assert_eq!(readable, 1, "the boost state must be readable");
        assert_eq!(
            disabled, 1,
            "background must leave the foreground boost disabled"
        );
        // SAFETY: same pseudohandle. The disable flag survives
        // SetPriorityClass, so hand the OS default back to the rest of the
        // test binary by hand.
        unsafe { SetProcessPriorityBoost(GetCurrentProcess(), 0) };
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn unix_apply_and_read_back_the_real_niceness() {
        apply(ProcessPriority::BelowNormal).expect("raising niceness needs no privilege");
        assert_eq!(current(), Some(ProcessPriority::BelowNormal));
        apply(ProcessPriority::Normal).expect("restore");
        assert_eq!(current(), Some(ProcessPriority::Normal));
    }

    /// ps-config owns the vocabulary it validates against; ps-exec owns the
    /// vocabulary it acts on. They must stay one list, or a config that
    /// loads would silently mean something else at the OS boundary.
    #[test]
    fn config_vocabulary_is_the_vocabulary_this_module_acts_on() {
        assert_eq!(ps_config::PROCESS_PRIORITY_TOKENS, PROCESS_PRIORITY_TOKENS);
        assert!(
            parse(ps_config::DEFAULT_INDEX_PRIORITY).is_some(),
            "the default ingest class must be a class this module knows"
        );
    }

    /// Everything the OS can report must bucket into a rung, including the
    /// documented `0` failure return and a realtime class inherited from a
    /// parent or a service launcher.
    #[cfg(target_os = "windows")]
    #[test]
    fn every_reported_class_buckets_to_a_rung_or_is_reported_as_unknown() {
        use super::imp::class_from_bits;
        use windows_sys::Win32::System::Threading::{
            ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, IDLE_PRIORITY_CLASS,
            NORMAL_PRIORITY_CLASS, REALTIME_PRIORITY_CLASS,
        };

        assert_eq!(
            class_from_bits(IDLE_PRIORITY_CLASS),
            Some(ProcessPriority::Background)
        );
        assert_eq!(
            class_from_bits(BELOW_NORMAL_PRIORITY_CLASS),
            Some(ProcessPriority::BelowNormal)
        );
        assert_eq!(
            class_from_bits(NORMAL_PRIORITY_CLASS),
            Some(ProcessPriority::Normal)
        );
        assert_eq!(
            class_from_bits(ABOVE_NORMAL_PRIORITY_CLASS),
            Some(ProcessPriority::AboveNormal)
        );
        assert_eq!(class_from_bits(0), None, "0 is the documented failure");
        assert_eq!(
            class_from_bits(REALTIME_PRIORITY_CLASS),
            None,
            "outside our four-rung vocabulary"
        );
    }

    /// The two decisions `apply` makes, asserted without driving this test
    /// process to a class that would starve every other test in the binary.
    /// The real boundary for `background` is covered by
    /// `windows_apply_and_read_back_the_real_class`.
    #[cfg(target_os = "windows")]
    #[test]
    fn background_requests_the_idle_class_and_normal_keeps_the_boost() {
        use super::imp::{Syscalls, apply_via, class_bits};
        use std::cell::RefCell;
        use windows_sys::Win32::System::Threading::IDLE_PRIORITY_CLASS;

        #[derive(Default)]
        struct Recorder {
            classes: RefCell<Vec<u32>>,
            boosts: RefCell<Vec<bool>>,
        }

        impl Syscalls for Recorder {
            fn set_class(&self, bits: u32) -> Result<(), std::io::Error> {
                self.classes.borrow_mut().push(bits);
                Ok(())
            }
            fn set_foreground_boost(&self, enable: bool) {
                self.boosts.borrow_mut().push(enable);
            }
        }

        let recorder = Recorder::default();
        assert_eq!(class_bits(ProcessPriority::Background), IDLE_PRIORITY_CLASS);
        apply_via(&recorder, ProcessPriority::Background).expect("the recorder accepts any class");
        assert_eq!(&*recorder.classes.borrow(), &[IDLE_PRIORITY_CLASS]);
        assert_eq!(
            &*recorder.boosts.borrow(),
            &[false],
            "only a backlog surrenders the boost"
        );

        apply_via(&recorder, ProcessPriority::Normal).expect("the recorder accepts any class");
        assert_eq!(
            &*recorder.boosts.borrow(),
            &[false],
            "an interactive rung must not touch the boost"
        );
    }

    /// A refused class is not fatal, but it is not silent either: the daemon
    /// logs this exact string and carries on.
    #[cfg(target_os = "windows")]
    #[test]
    fn a_refused_class_surfaces_the_os_reason() {
        use super::imp::{Syscalls, apply_via};

        struct Refusing;

        impl Syscalls for Refusing {
            fn set_class(&self, _bits: u32) -> Result<(), std::io::Error> {
                Err(std::io::Error::from_raw_os_error(5))
            }
            fn set_foreground_boost(&self, _enable: bool) {}
        }

        let error = apply_via(&Refusing, ProcessPriority::Normal).expect_err("refusal propagates");
        let text = error.to_string();
        assert!(text.starts_with("set scheduling class: "), "{text}");
        assert!(
            text.contains("os error 5"),
            "the OS reason survives: {text}"
        );
        let _boxed: Box<dyn std::error::Error> = Box::new(error);
    }
}
