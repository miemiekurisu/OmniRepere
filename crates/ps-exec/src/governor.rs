//! ResourceGovernor (authority doc §49): ONE policy object that decides,
//! from live system signals, whether background work may run — and never
//! touches the query pool, which always runs at top priority.
//!
//! v1 scope (this module):
//! - pure decision logic `decide(mode, signals, pool)` across the four
//!   modes Paused/Eco/Balanced/Aggressive (§49.2) and the five fixed
//!   logical pools Query/IO/Parser/Model/Maintenance (§49.3);
//! - REAL signal readers: CPU (see [`crate::cpu_load`]), AC/battery
//!   (Linux power_supply sysfs / Windows GetSystemPowerStatus), and
//!   available memory (Linux MemAvailable / Windows GlobalMemoryStatusEx);
//! - `spawn_background`: fixed per-pool worker caps + auxiliary OS
//!   priority (Linux `nice`, Windows `SetThreadPriority`) — §49.4 says
//!   these are AUXILIARY; the real limits are the caps and the caller's
//!   bounded queues.
//!
//! Aggressive is never chosen automatically — the user must opt in
//! (initial index / AC power / workstation). Automatic downgrade only
//! moves Balanced → Eco.

use std::fmt;

/// The four resource modes (§49.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GovernorMode {
    /// Watcher + query live; background parsing/indexing paused.
    Paused,
    /// Metadata incremental only; no heavy model lanes; merges postponed.
    Eco,
    /// Default: bounded parse, bounded writer, merges allowed.
    #[default]
    Balanced,
    /// User-selected (initial index / AC / workstation); hard caps still apply.
    Aggressive,
}

impl fmt::Display for GovernorMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            GovernorMode::Paused => "paused",
            GovernorMode::Eco => "eco",
            GovernorMode::Balanced => "balanced",
            GovernorMode::Aggressive => "aggressive",
        };
        f.write_str(name)
    }
}

/// Fixed logical pools (§49.3). QueryPool is never borrowed by background
/// tasks; background pools never dynamically expand to all CPUs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pool {
    Query,
    IO,
    Parser,
    Model,
    Maintenance,
}

/// What a pool may do right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Work proceeds (within the pool's hard worker cap).
    Run,
    /// Not now; the work stays queued (bounded queues absorb the hold).
    Defer,
    /// This mode never runs this pool (e.g. model lanes in Eco).
    Skip,
}

/// One evaluation snapshot of the input signals (§49.1). `None` fields
/// mean "the platform did not answer" — decisions must degrade toward
/// LESS background work, never toward more.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Signals {
    /// Busy fraction of all cores EXCLUDING this process (0.0-1.0) from
    /// the latest sample window; `None` until two samples exist or the
    /// counters are unreadable. Only the model-lane ceiling reads this raw
    /// value.
    pub cpu_busy: Option<f32>,
    /// Latched verdict over consecutive `cpu_busy` samples. This is what
    /// [`effective_mode`] reads, so one busy sample can never downgrade.
    pub cpu_pressure: CpuPressure,
    /// `Some(true)` = on battery and discharging; `None` = desktop/no gauge.
    pub on_battery: Option<bool>,
    /// Available RAM bytes; `None` = unknown.
    pub mem_available: Option<u64>,
    /// Commit headroom in bytes: how much more virtual memory the system
    /// (or this process, whichever is smaller) can still commit. This is
    /// the signal that actually predicts `bad_alloc` aborts -- physical
    /// `mem_available` can look healthy while the commit limit is
    /// exhausted by the page file. `None` = platform cannot answer.
    pub commit_available: Option<u64>,
    /// `Some(true)` when the Shell reports fullscreen/presentation/locked
    /// use; `None` = platform cannot answer.
    pub user_uninterruptible: Option<bool>,
    /// In-flight foreground queries right now (query top priority, §49).
    pub foreground_queries: usize,
}

impl Signals {
    /// Desktop defaults: nothing known, nothing in flight.
    #[must_use]
    pub const fn idle() -> Self {
        Self {
            cpu_busy: None,
            cpu_pressure: CpuPressure::Unknown,
            on_battery: None,
            mem_available: None,
            commit_available: None,
            user_uninterruptible: None,
            foreground_queries: 0,
        }
    }
}

/// CPU busy at or above which one window counts toward "machine is busy";
/// [`CpuHysteresis`] requires a sustained run before the tier moves.
pub const CPU_BUSY_ECO_FLOOR: f32 = 0.90;

/// Model lanes in Balanced run only below this busy fraction
/// ("semantic when idle", §49.2).
pub const CPU_BUSY_MODEL_CEILING: f32 = 0.80;

/// Consecutive sampled windows at or above [`CPU_BUSY_ECO_FLOOR`] before
/// the auto tier latches Eco. With the policy's 2 s sample window that is
/// ~6 s: a single busy spike must never stop the heavy lanes.
pub const CPU_HYSTERESIS_HIGH_SAMPLES: u32 = 3;

/// Consecutive sampled windows strictly below [`CPU_BUSY_MODEL_CEILING`]
/// before Eco releases back to Balanced (~6 s at the 2 s cadence).
pub const CPU_HYSTERESIS_LOW_SAMPLES: u32 = 3;

/// KI-2026-11-14-01 idle-only ceiling: when the user opts into idle-only
/// indexing every ingest lane runs strictly below this busy fraction and
/// parks at or above it. The 90 % floor from [`CPU_BUSY_ECO_FLOOR`] still
/// applies in both modes.
pub const IDLE_ONLY_CPU_CEILING: f32 = 0.30;

/// Probe cadence bounds for the idle gate. Probing faster than 5 minutes
/// would compete with the foreground and with indexing itself.
pub const MIN_IDLE_PROBE_INTERVAL_SECS: u64 = 300;
pub const MAX_IDLE_PROBE_INTERVAL_SECS: u64 = 3_600;

/// Clamps a configured idle probe cadence to the hard 5-minute floor and
/// the one-hour ceiling.
#[must_use]
pub const fn clamp_idle_probe_interval_secs(secs: u64) -> u64 {
    if secs < MIN_IDLE_PROBE_INTERVAL_SECS {
        MIN_IDLE_PROBE_INTERVAL_SECS
    } else if secs > MAX_IDLE_PROBE_INTERVAL_SECS {
        MAX_IDLE_PROBE_INTERVAL_SECS
    } else {
        secs
    }
}

/// Whether ingest work may proceed under the idle gate.
///
/// - Any mode parks at `>= CPU_BUSY_ECO_FLOOR` (0.90).
/// - `idle_only` parks at `>= IDLE_ONLY_CPU_CEILING` (0.30).
/// - Unknown CPU defers idle-only work (fail toward less background work)
///   but lets normal indexing proceed: the gate must never deadlock a
///   machine whose CPU counters are unreadable.
#[must_use]
pub fn idle_index_allowed(idle_only: bool, cpu_busy: Option<f32>) -> bool {
    let Some(cpu) = cpu_busy else {
        return !idle_only;
    };
    if cpu >= CPU_BUSY_ECO_FLOOR {
        return false;
    }
    !idle_only || cpu < IDLE_ONLY_CPU_CEILING
}

/// Cached idle-gate CPU sample with a hard probe interval.
///
/// The engine calls [`IdleProbe::due`] on every maintenance tick but only
/// [`IdleProbe::observe`]s when due, so between probes the previous value is
/// reused and the OS CPU counters are never read faster than the interval.
/// Time is caller-supplied monotonic milliseconds (testable, no clock I/O).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdleProbe {
    interval_millis: u64,
    last_probe_millis: Option<u64>,
    cached_cpu_busy: Option<f32>,
}

impl IdleProbe {
    /// Builds a probe with a clamped interval (see
    /// [`clamp_idle_probe_interval_secs`]).
    #[must_use]
    pub const fn new(interval_secs: u64) -> Self {
        Self {
            interval_millis: clamp_idle_probe_interval_secs(interval_secs) * 1_000,
            last_probe_millis: None,
            cached_cpu_busy: None,
        }
    }

    /// Effective interval in seconds after clamping.
    #[must_use]
    pub const fn interval_secs(&self) -> u64 {
        self.interval_millis / 1_000
    }

    /// Last accepted sample (reused between probes).
    #[must_use]
    pub const fn cached(&self) -> Option<f32> {
        self.cached_cpu_busy
    }

    /// True when `now_millis` is at or past the next probe boundary. The
    /// first call is always due.
    #[must_use]
    pub fn due(&self, now_millis: u64) -> bool {
        match self.last_probe_millis {
            None => true,
            Some(last) => now_millis.saturating_sub(last) >= self.interval_millis,
        }
    }

    /// Records `sample` only when the interval has elapsed. Returns true
    /// when the sample was accepted; false means the cached value stands.
    ///
    /// A `None` (or non-finite) sample does **not** consume the probe slot:
    /// the OS counter being briefly unavailable at startup must not latch
    /// "unknown" for a whole interval. The first finite sample therefore
    /// latches immediately; every later one respects the interval.
    pub fn observe(&mut self, now_millis: u64, sample: Option<f32>) -> bool {
        let Some(value) = sample.filter(|value| value.is_finite()) else {
            return false;
        };
        if !self.due(now_millis) {
            return false;
        }
        self.cached_cpu_busy = Some(value);
        self.last_probe_millis = Some(now_millis);
        true
    }

    /// Applies a new configured cadence (clamped) without discarding the
    /// cached sample. The next probe is scheduled from the new interval.
    pub fn set_interval_secs(&mut self, interval_secs: u64) {
        self.interval_millis = clamp_idle_probe_interval_secs(interval_secs) * 1_000;
    }

    /// Forces the next [`IdleProbe::due`] call to sample; used after the
    /// user flips the idle toggle so the gate reflects the new policy at
    /// once instead of after the stale interval.
    pub fn force_next(&mut self) {
        self.last_probe_millis = None;
    }
}

/// Latched CPU verdict of the auto tier.
///
/// A raw `cpu_busy` fraction is one *sample*. Feeding it straight into the
/// tier made the governor oscillate: measured 591 Balanced/Eco transitions
/// in one cold index (200 ms tick, host-wide sample that included the
/// indexer itself), which doubled the run from 15 to 31 minutes. Only a
/// sustained run may cross a band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CpuPressure {
    /// No sustained verdict yet, or the OS cannot answer: never downgrades.
    #[default]
    Unknown,
    /// Sustained host busy: the auto tier holds Eco.
    High,
    /// Sustained calm: the auto tier stays Balanced.
    Normal,
}

/// Band hysteresis over consecutive CPU samples (pure, caller-owned).
///
/// - `>= CPU_BUSY_ECO_FLOOR` counts as high; `CPU_HYSTERESIS_HIGH_SAMPLES`
///   in a row latch [`CpuPressure::High`].
/// - `< CPU_BUSY_MODEL_CEILING` counts as low; `CPU_HYSTERESIS_LOW_SAMPLES`
///   in a row latch [`CpuPressure::Normal`].
/// - The dead band (`MODEL_CEILING..ECO_FLOOR`) keeps the latch and breaks
///   both runs, so a machine hovering around one threshold cannot flap.
/// - `None` (unreadable window) keeps the latch and breaks both runs.
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuHysteresis {
    pressure: CpuPressure,
    high_run: u32,
    low_run: u32,
}

impl CpuHysteresis {
    /// The latched verdict; `Unknown` until the first sustained run.
    #[must_use]
    pub const fn pressure(&self) -> CpuPressure {
        self.pressure
    }

    /// Feeds one sampled window and returns the latched verdict.
    pub fn observe(&mut self, cpu_busy: Option<f32>) -> CpuPressure {
        let Some(cpu) = cpu_busy else {
            self.high_run = 0;
            self.low_run = 0;
            return self.pressure;
        };
        if cpu >= CPU_BUSY_ECO_FLOOR {
            self.high_run = self.high_run.saturating_add(1);
            self.low_run = 0;
        } else if cpu < CPU_BUSY_MODEL_CEILING {
            self.low_run = self.low_run.saturating_add(1);
            self.high_run = 0;
        } else {
            self.high_run = 0;
            self.low_run = 0;
        }
        if self.high_run >= CPU_HYSTERESIS_HIGH_SAMPLES {
            self.pressure = CpuPressure::High;
            self.high_run = 0;
        } else if self.low_run >= CPU_HYSTERESIS_LOW_SAMPLES {
            self.pressure = CpuPressure::Normal;
            self.low_run = 0;
        }
        self.pressure
    }
}

/// Below this much available RAM the machine is under pressure → Eco.
pub const MEM_PRESSURE_MIN_BYTES: u64 = 512 * 1024 * 1024;

/// Below this much commit headroom the machine is one allocation away from
/// `bad_alloc`. Physical RAM can still look healthy while the commit limit is
/// exhausted by the page file, so this is the signal that has to stop
/// background work: measured 2026-11-23, `personal-indexd` aborted
/// (`0xC0000409`) four times with ONNX reporting `bad allocation` at 1.8 GiB
/// of commit headroom while 63.6 GiB of RAM existed.
pub const MEM_COMMIT_MIN_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Suggests the effective mode from signals. `user_override` wins over
/// everything; `Aggressive` is only ever reachable through it. The auto
/// tier starts at Balanced and downgrades to Eco on: a user who cannot be
/// interrupted (busy / presentation / fullscreen), discharging battery,
/// sustained CPU pressure (`CpuPressure::High`, latched by
/// [`CpuHysteresis`] — never a single sample), available memory under
/// `MEM_PRESSURE_MIN_BYTES`, or commit headroom under
/// `MEM_COMMIT_MIN_BYTES`. An absent user and unknown signals never
/// downgrade.
#[must_use]
pub fn effective_mode(user_override: Option<GovernorMode>, signals: &Signals) -> GovernorMode {
    if let Some(mode) = user_override {
        return mode;
    }
    let mut mode = GovernorMode::Balanced;
    if signals.user_uninterruptible == Some(true)
        || signals.on_battery == Some(true)
        || signals.cpu_pressure == CpuPressure::High
        || signals
            .mem_available
            .is_some_and(|mem| mem < MEM_PRESSURE_MIN_BYTES)
        || signals
            .commit_available
            .is_some_and(|commit| commit < MEM_COMMIT_MIN_BYTES)
    {
        mode = GovernorMode::Eco;
    }
    mode
}

/// Per-pool decision matrix (§49.2 semantics per mode). Pure.
///
/// - `Query` always runs: the query pool is never borrowed or throttled
///   by background policy.
/// - A busy foreground query defers background pools in every mode except
///   Aggressive (query top priority, §49).
/// - `Paused`: only IO continues (the watcher pump drains its bounded
///   queue); parser/model/maintenance defer.
/// - `Eco`: model lanes skip outright; merges defer; parse runs (metadata
///   incremental is still parse-bound work at small commit sizes).
/// - `Balanced`: model lanes run only under `CPU_BUSY_MODEL_CEILING`
///   ("semantic when idle") and never on battery; everything else runs.
/// - `Aggressive`: everything runs — within the FIXED caps below.
#[must_use]
pub fn decide(mode: GovernorMode, signals: &Signals, pool: Pool) -> Decision {
    if pool == Pool::Query {
        return Decision::Run;
    }
    // Hard safety gate, deliberately ahead of the mode matrix and immune to
    // the user's Aggressive override: when the machine cannot commit another
    // couple of GiB, starting an ONNX session is how the process aborts
    // instead of waiting. Background pools park (their work stays queued and
    // durable); the watcher pump keeps draining its bounded queue and the
    // query pool is untouched, so search stays live at zero commit cost.
    if pool != Pool::IO
        && signals
            .commit_available
            .is_some_and(|commit| commit < MEM_COMMIT_MIN_BYTES)
    {
        return Decision::Defer;
    }
    if mode != GovernorMode::Aggressive && signals.foreground_queries > 0 {
        return Decision::Defer;
    }
    match (mode, pool) {
        (GovernorMode::Paused, Pool::IO) => Decision::Run,
        (GovernorMode::Paused, _) => Decision::Defer,
        (GovernorMode::Eco, Pool::Model) => Decision::Skip,
        (GovernorMode::Eco, Pool::Maintenance) => Decision::Defer,
        (GovernorMode::Eco, _) => Decision::Run,
        (GovernorMode::Balanced, Pool::Model) => {
            let idle_cpu = signals
                .cpu_busy
                .is_none_or(|cpu| cpu < CPU_BUSY_MODEL_CEILING);
            let mains = signals.on_battery != Some(true);
            if idle_cpu && mains {
                Decision::Run
            } else {
                Decision::Defer
            }
        }
        (GovernorMode::Balanced, _) => Decision::Run,
        (GovernorMode::Aggressive, _) => Decision::Run,
    }
}

/// Hard per-pool worker caps (§49.3: background pools never expand to all
/// CPUs — these are app constants, identical across modes except that
/// Aggressive may widen Parser/IO by one). The Query pool's budget stays
/// owned by `ps_search::QueryGovernor` (1..=64, default 4) and is NOT
/// duplicated here.
#[must_use]
pub const fn max_workers(pool: Pool, mode: GovernorMode) -> usize {
    match (pool, mode) {
        (Pool::IO, GovernorMode::Aggressive) => 3,
        (Pool::IO, _) => 2,
        (Pool::Parser, GovernorMode::Aggressive) => 3,
        (Pool::Parser, _) => 2,
        (Pool::Model, _) => 1,
        (Pool::Maintenance, _) => 1,
        // Query is budgeted by QueryGovernor; this constant only mirrors
        // the conservative default so callers never read 0.
        (Pool::Query, _) => 4,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    /// AC/battery state from `/sys/class/power_supply/*`: `Some(true)` when
    /// ANY battery-capable supply reports Discharging; `Some(false)` when a
    /// supply exists but none discharge (AC or charging); `None` when no
    /// supply exists (desktop) or the sysfs layout is unreadable.
    pub fn read_on_battery() -> Option<bool> {
        read_on_battery_from(std::path::Path::new("/sys/class/power_supply"))
    }

    /// Pure core (testable): scan a sysfs-style power_supply directory.
    pub(crate) fn read_on_battery_from(dir: &std::path::Path) -> Option<bool> {
        let entries = std::fs::read_dir(dir).ok()?;
        let mut saw_supply = false;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = std::fs::read_to_string(path.join("type")) else {
                continue;
            };
            let kind = kind.trim();
            saw_supply = true;
            match kind {
                "Battery" => {
                    if let Ok(status) = std::fs::read_to_string(path.join("status"))
                        && status.trim() == "Discharging"
                    {
                        return Some(true);
                    }
                }
                "Mains" | "UPS" => return Some(false),
                _ => {}
            }
        }
        saw_supply.then_some(false)
    }

    /// `MemAvailable` from /proc/meminfo in bytes; `None` when absent
    /// (very old kernels) or unreadable.
    pub fn read_mem_available() -> Option<u64> {
        read_mem_available_from(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }

    /// Pure core (testable): parse a /proc/meminfo-style document.
    pub(crate) fn read_mem_available_from(text: &str) -> Option<u64> {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("MemAvailable:") {
                let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kib.saturating_mul(1024));
            }
        }
        None
    }

    /// Commit headroom in bytes from /proc/meminfo: `CommitLimit - Committed_AS`.
    pub fn read_commit_available() -> Option<u64> {
        read_commit_available_from(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }

    /// Pure core (testable): parse the two commit fields (reported in KiB).
    /// Either field absent or malformed → unknown, never a guess.
    pub(crate) fn read_commit_available_from(text: &str) -> Option<u64> {
        let mut limit_kib: Option<u64> = None;
        let mut committed_kib: Option<u64> = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("CommitLimit:") {
                limit_kib = rest.split_whitespace().next().and_then(|v| v.parse().ok());
            } else if let Some(rest) = line.strip_prefix("Committed_AS:") {
                committed_kib = rest.split_whitespace().next().and_then(|v| v.parse().ok());
            }
        }
        limit_kib?.saturating_sub(committed_kib?).checked_mul(1024)
    }

    /// Auxiliary priority (§49.4): nice +5 on the CALLING thread (Linux
    /// setpriority targets the tid). Unprivileged may only lower priority
    /// (increase nice) — that is all we ever do, so failure keeps the
    /// thread at default nice and returns false.
    pub fn lower_thread_priority() -> bool {
        // SAFETY: stateless syscall wrapper; nice only ever INCREASES our
        // own nice value, which unprivileged callers may do.
        let before = unsafe { libc::nice(5) };
        before >= 0
    }
}

#[cfg(target_os = "windows")]
mod imp {
    /// AC/battery via GetSystemPowerStatus: `ACLineStatus == 1` means AC
    /// online, anything else runs off battery (MSDN). `BatteryFlag 128`
    /// (no system battery) reports None (desktop). Field list mirrors
    /// windows-sys 0.60 SYSTEM_POWER_STATUS.
    pub fn read_on_battery() -> Option<bool> {
        use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status = SYSTEM_POWER_STATUS {
            ACLineStatus: 0,
            BatteryFlag: 0,
            BatteryLifePercent: 0,
            SystemStatusFlag: 0,
            BatteryLifeTime: 0,
            BatteryFullLifeTime: 0,
        };
        // SAFETY: plain FFI with one out-parameter; MSDN contract is a
        // valid SYSTEM_POWER_STATUS pointer.
        let ok = unsafe { GetSystemPowerStatus(&mut status) };
        battery_state_from(ok != 0, status.BatteryFlag, status.ACLineStatus)
    }

    /// Pure power-status mapping: `ok` is the Win32 success flag, the two
    /// bytes come straight out of `SYSTEM_POWER_STATUS`. A failed call and
    /// `NO_BATTERY` (a desktop with no battery at all) are both genuinely
    /// unknown; everything else answers "running on battery?".
    pub(super) const fn battery_state_from(
        ok: bool,
        battery_flag: u8,
        ac_line: u8,
    ) -> Option<bool> {
        const AC_ONLINE: u8 = 1;
        const NO_BATTERY: u8 = 128;
        if !ok {
            return None;
        }
        if battery_flag == NO_BATTERY {
            return None;
        }
        Some(ac_line != AC_ONLINE)
    }

    /// Available physical memory in bytes via GlobalMemoryStatusEx.
    pub fn read_mem_available() -> Option<u64> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            dwMemoryLoad: 0,
            ullTotalPhys: 0,
            ullAvailPhys: 0,
            ullTotalPageFile: 0,
            ullAvailPageFile: 0,
            ullTotalVirtual: 0,
            ullAvailVirtual: 0,
            ullAvailExtendedVirtual: 0,
        };
        // SAFETY: FFI out-parameter with dwLength preset per MSDN contract.
        let ok = unsafe { GlobalMemoryStatusEx(&mut mem) };
        (ok != 0).then_some(mem.ullAvailPhys)
    }

    /// Commit headroom in bytes via GlobalMemoryStatusEx.
    ///
    /// MSDN defines `ullAvailPageFile` as the commit limit minus the
    /// committed total, for whichever is smaller between the system and the
    /// current process — exactly the headroom whose exhaustion turns a normal
    /// allocation into `handle_alloc_error` + abort. The same struct fill is
    /// reused, so this costs one FFI call per sample window.
    pub fn read_commit_available() -> Option<u64> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut mem = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            dwMemoryLoad: 0,
            ullTotalPhys: 0,
            ullAvailPhys: 0,
            ullTotalPageFile: 0,
            ullAvailPageFile: 0,
            ullTotalVirtual: 0,
            ullAvailVirtual: 0,
            ullAvailExtendedVirtual: 0,
        };
        // SAFETY: FFI out-parameter with dwLength preset per MSDN contract.
        let ok = unsafe { GlobalMemoryStatusEx(&mut mem) };
        (ok != 0).then_some(mem.ullAvailPageFile)
    }

    /// Auxiliary priority: BELOW_NORMAL on the calling thread.
    pub fn lower_thread_priority() -> bool {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: GetCurrentThread returns a pseudo-handle valid for this
        // thread; SetThreadPriority has no invariants beyond that handle.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) != 0 }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use core::ffi::c_void;

    /// QoS class driving background/maintenance work (§49.4): below
    /// utility tiers interactive/UI threads, above background.
    const QOS_CLASS_UTILITY: i32 = 0x21;

    unsafe extern "C" {
        /// The caller's send-right on the host port (mach_init.h macro
        /// resolved to this libSystem entry point). Hand-declared because
        /// libc's alias is deprecated in favor of the mach2 crate, and a
        /// whole crate is not worth it for one call.
        fn mach_host_self() -> libc::mach_port_t;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, idx: isize) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            cStr: *const libc::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    // Raw IOPS dictionary keys (IOPSKeys.h): the kIOPS*Key CFString
    // constants carry exactly the string values used below, and CFString
    // CFEqual compares by value. The constant SYMBOLS themselves are not
    // exported by the current macOS SDK IOKit tbd stub, so the CFStrings
    // are built here instead of extern-static'd.

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        // IOKit power sources (IOPS); the containers its results live in
        // are CoreFoundation (accessed through the block above). Opaque
        // pointers only; never dereferenced as raw bytes, only passed
        // back into the CF/IOPS accessors.
        fn IOPSCopyPowerSourcesInfo() -> *const c_void;
        fn IOPSCopyPowerSourcesList(blob: *const c_void) -> *const c_void;
        fn IOPSGetPowerSourceDescription(
            blob: *const c_void,
            power_source: *const c_void,
        ) -> *const c_void;
    }

    unsafe extern "C" {
        /// pthread QoS lowering (the macos analogue of nice-on-thread;
        /// setpriority would target the WHOLE process on darwin, so it
        /// is deliberately not used here). libSystem-provided.
        fn pthread_set_qos_class_self_np(qos_class: i32, relative_priority: i32) -> i32;
    }

    /// AC/battery via IOKit power sources: `Some(true)` when any power
    /// source reports Discharging, `Some(false)` when a source exists
    /// but none discharges, `None` on desktops (empty list) or any IOKit
    /// failure — unknown signals never downgrade the auto tier.
    pub fn read_on_battery() -> Option<bool> {
        // SAFETY: every IOPS/CF entry point below is called with pointers
        // returned by the previous call, each null-checked first. The two
        // IOPS "Copy" results (blob, list) are +1 owned and released
        // exactly once on every path; the power-source description returned
        // by IOPSGetPowerSourceDescription is borrowed (+0) and not
        // released. The two locally created key/value CFStrings are +1
        // owned here and released on every path; CFString CFEqual is
        // value-based, so no pointer-identity assumption is made.
        unsafe {
            let state_key = CFStringCreateWithCString(
                core::ptr::null(),
                c"PowerSourceState".as_ptr(),
                CF_STRING_ENCODING_UTF8,
            );
            let discharging_val = CFStringCreateWithCString(
                core::ptr::null(),
                c"Discharging".as_ptr(),
                CF_STRING_ENCODING_UTF8,
            );
            if state_key.is_null() || discharging_val.is_null() {
                if !state_key.is_null() {
                    CFRelease(state_key);
                }
                if !discharging_val.is_null() {
                    CFRelease(discharging_val);
                }
                return None;
            }
            let blob = IOPSCopyPowerSourcesInfo();
            if blob.is_null() {
                CFRelease(state_key);
                CFRelease(discharging_val);
                return None;
            }
            let list = IOPSCopyPowerSourcesList(blob);
            if list.is_null() {
                CFRelease(state_key);
                CFRelease(discharging_val);
                CFRelease(blob);
                return None;
            }
            let count = CFArrayGetCount(list);
            let mut out = if count > 0 { Some(false) } else { None };
            for i in 0..count {
                let ps = CFArrayGetValueAtIndex(list, i);
                if ps.is_null() {
                    continue;
                }
                let desc = IOPSGetPowerSourceDescription(blob, ps);
                if desc.is_null() {
                    continue;
                }
                let state = CFDictionaryGetValue(desc, state_key);
                if !state.is_null() && CFEqual(state, discharging_val) != 0 {
                    out = Some(true);
                    break;
                }
            }
            CFRelease(list);
            CFRelease(blob);
            CFRelease(state_key);
            CFRelease(discharging_val);
            out
        }
    }

    /// Reclaimable physical memory in bytes: (free + inactive +
    /// speculative) pages — the pages a fresh allocation can take
    /// without paging out active work. Wired/active/compressed are not
    /// counted, so this stays conservative next to the Linux
    /// MemAvailable definition.
    pub fn read_mem_available() -> Option<u64> {
        let mut stats = core::mem::MaybeUninit::<libc::vm_statistics64_data_t>::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: mach_host_self returns the caller's host port right;
        // HOST_VM_INFO64 with HOST_VM_INFO64_COUNT fills exactly the
        // vm_statistics64 struct; KERN_SUCCESS is checked before
        // assume_init, and the zeroed init makes the error path safe.
        let kr = unsafe {
            libc::host_statistics64(
                mach_host_self(),
                libc::HOST_VM_INFO64,
                stats.as_mut_ptr() as *mut libc::integer_t,
                &mut count,
            )
        };
        if kr != libc::KERN_SUCCESS {
            return None;
        }
        // SAFETY: KERN_SUCCESS with the matching flavor/count contract
        // means the kernel wrote the full vm_statistics64 record.
        let s = unsafe { stats.assume_init() };
        // SAFETY: vm_page_size is a process-lifetime page-size constant
        // written once during libc init; reading it after any successful
        // host_statistics64 call is race-free.
        let page = u64::try_from(unsafe { libc::vm_page_size }).ok()?;
        let pages = u64::from(s.free_count)
            .checked_add(u64::from(s.inactive_count))?
            .checked_add(u64::from(s.speculative_count))?;
        pages.checked_mul(page)
    }

    /// macOS has no cheap equivalent of a commit limit (its "commitment" is
    /// swap-backed and reported per-process); unknown is the honest answer and
    /// keeps the auto tier at Balanced.
    pub fn read_commit_available() -> Option<u64> {
        None
    }

    /// Auxiliary priority: QoS UTILITY on the calling thread. The call
    /// only ever lowers this thread's own tier (unprivileged, reversible),
    /// so failure keeps the thread at its current tier and returns false.
    pub fn lower_thread_priority() -> bool {
        // SAFETY: stateless libc call; the QoS constant is in range and
        // relative priority 0 is the only accepted value for the class.
        (unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) }) == libc::KERN_SUCCESS
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod imp {
    /// No power/memory/priority signals on this platform yet: None keeps
    /// the auto tier at Balanced — unknown signals never downgrade.
    pub fn read_on_battery() -> Option<bool> {
        None
    }

    pub fn read_mem_available() -> Option<u64> {
        None
    }

    pub fn read_commit_available() -> Option<u64> {
        None
    }

    pub fn lower_thread_priority() -> bool {
        false
    }
}

pub use imp::{lower_thread_priority, read_commit_available, read_mem_available, read_on_battery};

#[cfg(target_os = "windows")]
mod fullscreen_imp {
    use windows_sys::Win32::UI::Shell::{
        QUERY_USER_NOTIFICATION_STATE, QUNS_BUSY, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN,
    };

    /// Full decision table for the foreground probe. Every branch that used
    /// to be an early `return` inside the `unsafe` block is an argument here,
    /// so the whole probe is testable without a desktop.
    #[allow(clippy::too_many_arguments)]
    pub(super) const fn geometry_answer(
        has_foreground: bool,
        is_shell: bool,
        rect_ok: bool,
        monitor_ok: bool,
        window: windows_sys::Win32::Foundation::RECT,
        monitor: windows_sys::Win32::Foundation::RECT,
        style: isize,
    ) -> Option<bool> {
        if !has_foreground {
            return None;
        }
        if is_shell {
            // The foreground window is the desktop itself: nothing is
            // covering the screen, so nobody is busy.
            return Some(false);
        }
        if !rect_ok || !monitor_ok {
            return None;
        }
        Some(borderless_fullscreen(window, monitor, style))
    }

    pub(super) const fn borderless_fullscreen(
        window: windows_sys::Win32::Foundation::RECT,
        monitor: windows_sys::Win32::Foundation::RECT,
        style: isize,
    ) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_THICKFRAME};
        let decorated = style & ((WS_CAPTION | WS_THICKFRAME) as isize) != 0;
        !decorated
            && window.left == monitor.left
            && window.top == monitor.top
            && window.right == monitor.right
            && window.bottom == monitor.bottom
    }

    /// True only when a person is demonstrably busy at the console.
    ///
    /// `QUNS_NOT_PRESENT` is deliberately absent: it means no user session is
    /// present, which is the best window for background model lanes (section
    /// 49.2 semantic when idle), not a disturbance to avoid.
    pub(super) const fn state_is_uninterruptible(state: QUERY_USER_NOTIFICATION_STATE) -> bool {
        matches!(
            state,
            QUNS_BUSY | QUNS_PRESENTATION_MODE | QUNS_RUNNING_D3D_FULL_SCREEN
        )
    }

    /// Geometry-only probe: does the foreground window cover a monitor with
    /// no caption and no resize frame? `None` means the window could not be
    /// measured. Asked only when the Shell has no answer.
    #[must_use]
    pub(super) fn borderless_fullscreen_foreground() -> Option<bool> {
        use windows_sys::Win32::Foundation::{HWND, RECT};
        use windows_sys::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GWL_STYLE, GetForegroundWindow, GetShellWindow, GetWindowLongPtrW, GetWindowRect,
        };

        // SAFETY: every call below is a synchronous User32/Gdi32 call against
        // the desktop of the calling thread; each output pointer is a live
        // stack allocation for the duration of its own call; no handle is
        // acquired, stored or released here. Each call is gated on the
        // previous answer, so an absent or already-explained window never
        // costs extra syscalls.
        unsafe {
            let hwnd: HWND = GetForegroundWindow();
            let has_foreground = !hwnd.is_null();
            let is_shell = has_foreground && hwnd == GetShellWindow();
            let mut window_rect = RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            };
            let rect_ok = has_foreground && !is_shell && GetWindowRect(hwnd, &mut window_rect) != 0;
            let mut monitor_info = MONITORINFO {
                cbSize: u32::try_from(std::mem::size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
                rcMonitor: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                rcWork: RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                dwFlags: 0,
            };
            let monitor_ok = rect_ok && {
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                GetMonitorInfoW(monitor, &mut monitor_info) != 0
            };
            let style = if monitor_ok {
                GetWindowLongPtrW(hwnd, GWL_STYLE)
            } else {
                0
            };
            geometry_answer(
                has_foreground,
                is_shell,
                rect_ok,
                monitor_ok,
                window_rect,
                monitor_info.rcMonitor,
                style,
            )
        }
    }

    /// Pure Shell mapping: a failed HRESULT leaves the console state
    /// genuinely unknown, otherwise the notification state is the answer.
    pub(super) const fn notification_from(
        hr: i32,
        state: QUERY_USER_NOTIFICATION_STATE,
    ) -> Option<bool> {
        if hr != 0 {
            return None;
        }
        Some(state_is_uninterruptible(state))
    }

    /// What the Shell itself reports about the console user. `None` means
    /// the Shell call failed and the state is genuinely unknown.
    #[must_use]
    pub(super) fn shell_uninterruptible() -> Option<bool> {
        use windows_sys::Win32::UI::Shell::{
            QUERY_USER_NOTIFICATION_STATE, QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState,
        };

        let mut state: QUERY_USER_NOTIFICATION_STATE = QUNS_ACCEPTS_NOTIFICATIONS;
        // SAFETY: `state` is a valid stack allocation that outlives the
        // synchronous call, which writes exactly one enum value into it.
        let hr = unsafe { SHQueryUserNotificationState(&mut state) };
        notification_from(hr, state)
    }

    /// Shell truth first; the geometry probe only fills in a silent Shell.
    /// `None` deliberately leaves the signal unknown.
    #[must_use]
    pub fn read_user_uninterruptible() -> Option<bool> {
        // Passing the probe as a closure keeps User32 off the common path:
        // it runs only when the Shell had no answer.
        super::uninterruptible_from_signals(
            shell_uninterruptible(),
            borderless_fullscreen_foreground,
        )
    }
}

#[cfg(not(target_os = "windows"))]
mod fullscreen_imp {
    /// No Shell notification-state equivalent is wired yet; `None` keeps
    /// the auto tier signal-driven and never guesses.
    #[must_use]
    pub const fn read_user_uninterruptible() -> Option<bool> {
        None
    }
}

/// Combines the two sources for the question: can the user be interrupted?
///
/// The Shell answer (`SHQueryUserNotificationState`) is the documented
/// authority and wins in both directions. The window-geometry probe is a
/// fallback for a Shell that declines to answer, so it is evaluated only
/// when `shell` is `None`.
///
/// Measured reason for this order: the Windows 10 lock screen owns an
/// undecorated window that exactly covers the monitor, so geometry alone
/// reported a busy console while the Shell reported
/// `QUNS_ACCEPTS_NOTIFICATIONS`. The wrong answer parked every model lane
/// and the heavy queue indefinitely on a machine nobody was using.
///
/// Accepted trade-off: a borderless-fullscreen app that never touches the
/// Shell notification state is detected only while the Shell also stays
/// silent. A loud app is either CPU-heavy (caught by
/// `CPU_BUSY_ECO_FLOOR`) or foreground-interactive (protected by the
/// foreground-query deferral inside [`decide`]).
#[must_use]
pub fn uninterruptible_from_signals(
    shell: Option<bool>,
    geometry: impl FnOnce() -> Option<bool>,
) -> Option<bool> {
    match shell {
        Some(answer) => Some(answer),
        None => geometry(),
    }
}

pub use fullscreen_imp::read_user_uninterruptible;

use std::sync::atomic::{AtomicUsize, Ordering};

/// Live worker count per pool (all modes share one counter per pool —
/// mode switches change DECISIONS, not the cap ledger).
fn pool_slot(pool: Pool) -> &'static AtomicUsize {
    use std::sync::OnceLock;
    static SLOTS: OnceLock<[AtomicUsize; 5]> = OnceLock::new();
    let slots = SLOTS.get_or_init(|| {
        [
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        ]
    });
    match pool {
        Pool::Query => &slots[0],
        Pool::IO => &slots[1],
        Pool::Parser => &slots[2],
        Pool::Model => &slots[3],
        Pool::Maintenance => &slots[4],
    }
}

/// Live worker count for a pool (tests + diagnostics).
#[must_use]
pub fn live_workers(pool: Pool) -> usize {
    pool_slot(pool).load(Ordering::SeqCst)
}

/// One reserved background worker slot. The release lives in `Drop`, so a job
/// that panics, a thread that fails to start and a worker that returns
/// normally all give the slot back exactly once. Releasing after `job()`
/// instead would leak the slot on unwind and shrink the pool forever.
struct SlotLease(&'static AtomicUsize);

impl Drop for SlotLease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Thread-creation seam. The ledger must be provable at the cap, on refusal
/// and on panic without depending on the OS actually refusing to create a
/// thread, so thread creation is the one thing behind a trait here.
trait Spawner {
    fn spawn(
        &self,
        name: String,
        job: Box<dyn FnOnce() + Send + 'static>,
    ) -> Result<std::thread::JoinHandle<()>, std::io::Error>;
}

struct ThreadSpawner;

impl Spawner for ThreadSpawner {
    fn spawn(
        &self,
        name: String,
        job: Box<dyn FnOnce() + Send + 'static>,
    ) -> Result<std::thread::JoinHandle<()>, std::io::Error> {
        std::thread::Builder::new().name(name).spawn(job)
    }
}

/// Reserve one worker slot on `pool`, refusing at the hard cap. `Query` has
/// no background slots by construction: query work goes through
/// `ps_search::QueryCoordinator`, never this path.
fn reserve_slot(pool: Pool) -> Option<SlotLease> {
    if pool == Pool::Query {
        return None;
    }
    let slot = pool_slot(pool);
    let cap = max_workers(pool, GovernorMode::Aggressive);
    // CAS so concurrent callers cannot overshoot the cap.
    let mut current = slot.load(Ordering::SeqCst);
    loop {
        if current >= cap {
            return None;
        }
        match slot.compare_exchange_weak(current, current + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
    Some(SlotLease(slot))
}

/// [`spawn_background`] with the thread-creation boundary injected.
fn spawn_background_on(
    spawner: &dyn Spawner,
    pool: Pool,
    name: &str,
    job: impl FnOnce() + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    let lease = reserve_slot(pool)?;
    let thread_name = format!("ps-{pool:?}-{name}").to_lowercase();
    // The lease rides inside the worker: if the OS refuses the thread the box
    // is dropped right here and `Drop` returns the reservation.
    let worker = move || {
        let _lease = lease;
        let _ = lower_thread_priority();
        job();
    };
    spawner.spawn(thread_name, Box::new(worker)).ok()
}

/// Spawns one background worker on `pool` (§49.3): refuses (`None`) when
/// the pool is at its hard cap, runs `job` on a thread named
/// `ps-{pool}-{name}`, and applies the AUXILIARY OS priority from §49.4
/// inside the new thread (Linux nice / Windows below-normal). The caps
/// are the real bound; the priority knob is best-effort.
///
/// `Query` is refused here by construction: query work goes through
/// `ps_search::QueryCoordinator`, never this path (QueryPool is never
/// borrowed by background tasks).
pub fn spawn_background<F>(pool: Pool, name: &str, job: F) -> Option<std::thread::JoinHandle<()>>
where
    F: FnOnce() + Send + 'static,
{
    spawn_background_on(&ThreadSpawner, pool, name, job)
}

// ---------------------------------------------------------------------------
// Process-wide decode budget (OOM elimination).
// ---------------------------------------------------------------------------
//
// Per-call admission alone does NOT bound the process: two lanes can read the
// same commit snapshot, each prove its own `need`, and then consume twice the
// proven headroom. The ledger charges every in-flight decode so the aggregate
// is the quantity compared against the OS reading, and the reserve is what
// stays untouched for everything outside this process.

/// Outstanding decode bytes charged to the process-wide ledger.
///
/// A mutex, not an atomic CAS loop: decodes start a few times per second, so
/// the lock is free, and every branch stays deterministically testable.
static DECODE_INFLIGHT: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// Commit headroom that must remain after *every* in-flight decode combined.
pub const DECODE_BUDGET_RESERVE: u64 = 512 * 1024 * 1024;

/// One admitted decode's charge. Dropping it returns the bytes to the ledger.
#[derive(Debug)]
pub struct DecodeBudgetGuard {
    bytes: u64,
}

impl DecodeBudgetGuard {
    /// Bytes kept charged while the decode is in flight.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for DecodeBudgetGuard {
    fn drop(&mut self) {
        let mut ledger = DECODE_INFLIGHT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *ledger = ledger.saturating_sub(self.bytes);
    }
}

/// Bytes currently charged by in-flight decodes (diagnostics + tests).
#[must_use]
pub fn decode_bytes_inflight() -> u64 {
    *DECODE_INFLIGHT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Charges `need` bytes only if the aggregate of every in-flight decode would
/// still leave [`DECODE_BUDGET_RESERVE`] untouched.
///
/// `commit_available == None` means the platform cannot answer; that must not
/// disable the lane, so the charge is taken but nothing is rejected (the
/// decode still reserves its buffer fallibly and reports a deferral on
/// allocation failure).
#[must_use]
pub fn try_charge_decode_budget(
    need: u64,
    commit_available: Option<u64>,
) -> Option<DecodeBudgetGuard> {
    let mut ledger = DECODE_INFLIGHT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(available) = commit_available {
        let aggregate = ledger
            .saturating_add(need)
            .saturating_add(DECODE_BUDGET_RESERVE);
        if aggregate > available {
            return None;
        }
    }
    *ledger = ledger.saturating_add(need);
    Some(DecodeBudgetGuard { bytes: need })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "windows")]
    #[test]
    fn borderless_fullscreen_geometry_is_exact_and_undecorated() {
        use super::fullscreen_imp::borderless_fullscreen;
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_POPUP};

        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let window = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(borderless_fullscreen(window, monitor, WS_POPUP as isize));
        let off_by_one = RECT {
            left: 0,
            top: 0,
            right: 1919,
            bottom: 1080,
        };
        assert!(!borderless_fullscreen(
            off_by_one,
            monitor,
            WS_POPUP as isize
        ));
        assert!(!borderless_fullscreen(window, monitor, WS_CAPTION as isize));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_shell_states_map_to_uninterruptible_truth() {
        use super::fullscreen_imp::state_is_uninterruptible;
        use windows_sys::Win32::UI::Shell::{
            QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, QUNS_BUSY, QUNS_NOT_PRESENT,
            QUNS_PRESENTATION_MODE, QUNS_QUIET_TIME, QUNS_RUNNING_D3D_FULL_SCREEN,
        };

        // An absent user is nothing to interrupt: absence must NOT downgrade
        // the tier, or the semantic index starves on an unattended machine.
        assert!(!state_is_uninterruptible(QUNS_NOT_PRESENT));
        assert!(state_is_uninterruptible(QUNS_BUSY));
        assert!(state_is_uninterruptible(QUNS_PRESENTATION_MODE));
        assert!(state_is_uninterruptible(QUNS_RUNNING_D3D_FULL_SCREEN));
        assert!(!state_is_uninterruptible(QUNS_ACCEPTS_NOTIFICATIONS));
        assert!(!state_is_uninterruptible(QUNS_QUIET_TIME));
        assert!(!state_is_uninterruptible(QUNS_APP));
    }

    #[test]
    fn shell_answer_is_never_vetoed_by_geometry() {
        // The Shell is the documented authority in BOTH directions; geometry
        // only fills in a Shell that declines to answer. Regression: the
        // Windows 10 lock screen is an undecorated full-monitor window, so
        // geometry said busy while the Shell said available, and the heavy
        // model queue parked forever on an unattended machine.
        assert_eq!(
            uninterruptible_from_signals(Some(false), || Some(true)),
            Some(false)
        );
        assert_eq!(
            uninterruptible_from_signals(Some(true), || Some(false)),
            Some(true)
        );
        assert_eq!(
            uninterruptible_from_signals(Some(true), || Some(true)),
            Some(true)
        );
        assert_eq!(
            uninterruptible_from_signals(Some(false), || Some(false)),
            Some(false)
        );
        // A silent Shell defers to geometry, in either direction.
        assert_eq!(
            uninterruptible_from_signals(None, || Some(true)),
            Some(true)
        );
        assert_eq!(
            uninterruptible_from_signals(None, || Some(false)),
            Some(false)
        );
        // Two silent sources stay unknown rather than guessing.
        assert_eq!(uninterruptible_from_signals(None, || None), None);
        // The fallback must not even run when the Shell answered.
        let mut asked = false;
        let answer = uninterruptible_from_signals(Some(false), || {
            asked = true;
            Some(true)
        });
        assert_eq!(answer, Some(false));
        assert!(
            !asked,
            "geometry must not be probed when the Shell answered"
        );
    }

    #[test]
    fn available_user_leaves_model_lanes_runnable_end_to_end() {
        // The combiner feeding a real snapshot, then the real tier and the
        // real pool decision.
        let signals = Signals {
            cpu_busy: Some(0.20),
            cpu_pressure: CpuPressure::Normal,
            on_battery: Some(false),
            mem_available: Some(16 * 1024 * 1024 * 1024),
            commit_available: Some(16 * 1024 * 1024 * 1024),
            user_uninterruptible: uninterruptible_from_signals(Some(false), || Some(true)),
            foreground_queries: 0,
        };
        assert_eq!(effective_mode(None, &signals), GovernorMode::Balanced);
        assert_eq!(
            decide(GovernorMode::Balanced, &signals, Pool::Model),
            Decision::Run
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn live_shell_answer_survives_the_geometry_probe() {
        // Real Shell plus the real desktop (section 11: real components).
        // Whenever the Shell answers, the combined signal must equal it,
        // whatever the foreground window looks like right now.
        let shell = fullscreen_imp::shell_uninterruptible();
        if let Some(answer) = shell {
            assert_eq!(
                read_user_uninterruptible(),
                Some(answer),
                "geometry overrode the Shell answer"
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn geometry_probe_is_deterministic_on_the_real_desktop() {
        // Fallback-path coverage against the real window manager: the answer
        // depends on whatever the interactive user has focused, so the
        // contract tested here is that it measures rather than guesses, and
        // measures the same way twice.
        let first = fullscreen_imp::borderless_fullscreen_foreground();
        let second = fullscreen_imp::borderless_fullscreen_foreground();
        assert_eq!(first, second, "the geometry probe must be deterministic");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn absent_user_keeps_model_lanes_running() {
        // Regression: QUNS_NOT_PRESENT once read as uninterruptible, dropping
        // the auto tier to Eco where Pool::Model is Skip, so the heavy queue
        // parked forever (measured: heavy=175 unchanged over 45 s while the
        // shell reported state 1, AC power, 16 pct cpu, 22 GB free).
        let unattended = Signals {
            cpu_busy: Some(0.16),
            cpu_pressure: CpuPressure::Normal,
            on_battery: Some(false),
            mem_available: Some(22 * 1024 * 1024 * 1024),
            commit_available: Some(22 * 1024 * 1024 * 1024),
            user_uninterruptible: Some(false),
            foreground_queries: 0,
        };
        assert_eq!(effective_mode(None, &unattended), GovernorMode::Balanced);
        assert_eq!(
            decide(GovernorMode::Balanced, &unattended, Pool::Model),
            Decision::Run
        );
        // A demonstrably busy person still gates the model pool end to end.
        let busy_user = Signals {
            user_uninterruptible: Some(true),
            ..unattended
        };
        assert_eq!(effective_mode(None, &busy_user), GovernorMode::Eco);
        assert_eq!(
            decide(GovernorMode::Eco, &busy_user, Pool::Model),
            Decision::Skip
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_commit_headroom_is_readable() {
        // Real platform path: the FFI struct fill must produce a byte count,
        // not a sentinel. A 63.6 GiB box with a 76.8 GiB page file can never
        // report a terabyte of headroom, so that bound catches unit mixups.
        let commit =
            super::read_commit_available().expect("GlobalMemoryStatusEx answers on live Windows");
        assert!(
            commit < 1024 * 1024 * 1024 * 1024,
            "commit headroom {commit} is not a plausible byte count"
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn unsupported_shell_states_remain_unknown() {
        assert_eq!(read_user_uninterruptible(), None);
    }

    /// Serializes tests that claim the cap-1 Maintenance ledger: parallel
    /// claims would otherwise spuriously refuse each other's spawns.
    static MAINT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn sig(cpu: Option<f32>, battery: Option<bool>, mem: Option<u64>, fg: usize) -> Signals {
        Signals {
            cpu_busy: cpu,
            cpu_pressure: CpuPressure::Unknown,
            on_battery: battery,
            mem_available: mem,
            commit_available: None,
            user_uninterruptible: None,
            foreground_queries: fg,
        }
    }

    // ---- effective_mode: override wins, Aggressive never auto -----------

    #[test]
    fn user_override_wins_and_aggressive_never_autoselects() {
        // Aggressive is ONLY the user's move — even under idle signals.
        assert_eq!(
            effective_mode(
                Some(GovernorMode::Aggressive),
                &sig(None, Some(false), Some(u64::MAX), 0)
            ),
            GovernorMode::Aggressive
        );
        // A user Paused beats a fully idle machine; a user Aggressive
        // beats a dying machine.
        assert_eq!(
            effective_mode(Some(GovernorMode::Paused), &Signals::idle()),
            GovernorMode::Paused
        );
        assert_eq!(
            effective_mode(
                Some(GovernorMode::Aggressive),
                &sig(Some(1.0), Some(true), Some(0), 8)
            ),
            GovernorMode::Aggressive
        );
    }

    #[test]
    fn auto_tier_starts_balanced_and_downgrades_on_each_signal() {
        // unknown signals → Balanced (never a blind downgrade)
        assert_eq!(
            effective_mode(None, &Signals::idle()),
            GovernorMode::Balanced
        );
        // battery discharge → Eco
        assert_eq!(
            effective_mode(None, &sig(None, Some(true), None, 0)),
            GovernorMode::Eco
        );
        // charging/AC does NOT downgrade
        assert_eq!(
            effective_mode(None, &sig(None, Some(false), None, 0)),
            GovernorMode::Balanced
        );
        // A single busy sample is no longer a downgrade: only the latched
        // verdict moves the tier (this is what killed the 591-transition
        // oscillation of a cold index).
        assert_eq!(
            effective_mode(None, &sig(Some(CPU_BUSY_ECO_FLOOR), None, None, 0)),
            GovernorMode::Balanced,
            "one sample must not downgrade"
        );
        assert_eq!(
            effective_mode(None, &sig(Some(1.0), None, None, 0)),
            GovernorMode::Balanced,
            "one saturated sample must not downgrade either"
        );
        // The latched verdict does downgrade, whatever the raw sample says.
        let pressured = Signals {
            cpu_pressure: CpuPressure::High,
            ..sig(Some(0.0), None, None, 0)
        };
        assert_eq!(effective_mode(None, &pressured), GovernorMode::Eco);
        // mem exactly at the floor is fine; 1 byte under is pressure
        assert_eq!(
            effective_mode(None, &sig(None, None, Some(MEM_PRESSURE_MIN_BYTES), 0)),
            GovernorMode::Balanced
        );
        assert_eq!(
            effective_mode(None, &sig(None, None, Some(MEM_PRESSURE_MIN_BYTES - 1), 0)),
            GovernorMode::Eco
        );
        // any single signal suffices; they combine without lifting
        assert_eq!(
            effective_mode(None, &sig(Some(1.0), Some(true), Some(0), 0)),
            GovernorMode::Eco
        );
    }

    // ---- commit headroom: the OOM abort gate -----------------------------

    fn with_commit(mut signals: Signals, commit: u64) -> Signals {
        signals.commit_available = Some(commit);
        signals
    }

    #[test]
    fn commit_floor_parks_every_background_pool_but_keeps_search_live() {
        // 2026-11-23 staging aborts: ONNX reported `bad allocation` with
        // ~1.8 GiB of commit headroom left while 63.6 GiB of RAM existed.
        // One byte under the floor must park parser/model/maintenance BEFORE
        // an allocation is attempted, in every mode -- including a user
        // Aggressive override, because this gate is safety, not preference.
        let starved = with_commit(Signals::idle(), MEM_COMMIT_MIN_BYTES - 1);
        for mode in [
            GovernorMode::Paused,
            GovernorMode::Eco,
            GovernorMode::Balanced,
            GovernorMode::Aggressive,
        ] {
            for pool in [Pool::Parser, Pool::Model, Pool::Maintenance] {
                assert_eq!(
                    decide(mode, &starved, pool),
                    Decision::Defer,
                    "{mode:?}/{pool:?}"
                );
            }
            // Search and the watcher pump cost no session allocation.
            assert_eq!(decide(mode, &starved, Pool::Query), Decision::Run);
            assert_eq!(decide(mode, &starved, Pool::IO), Decision::Run);
        }
    }

    #[test]
    fn commit_floor_exact_and_unknown_do_not_park() {
        // Exactly at the floor is not starvation (Boundary vs Boundary - 1).
        let floor = with_commit(Signals::idle(), MEM_COMMIT_MIN_BYTES);
        assert_eq!(
            decide(GovernorMode::Balanced, &floor, Pool::Parser),
            Decision::Run
        );
        assert_eq!(
            decide(GovernorMode::Balanced, &floor, Pool::Model),
            Decision::Run
        );
        // Unknown commit (macOS, old kernels) never parks: the governor only
        // stops on evidence, it never invents pressure.
        assert_eq!(
            decide(GovernorMode::Balanced, &Signals::idle(), Pool::Model),
            Decision::Run
        );
    }

    #[test]
    fn commit_starvation_reads_as_eco_tier() {
        let starved = with_commit(Signals::idle(), MEM_COMMIT_MIN_BYTES - 1);
        assert_eq!(effective_mode(None, &starved), GovernorMode::Eco);
        let floor = with_commit(Signals::idle(), MEM_COMMIT_MIN_BYTES);
        assert_eq!(effective_mode(None, &floor), GovernorMode::Balanced);
        // A user override still wins for the tier readout; the pool gate is
        // what keeps the machine safe.
        assert_eq!(
            effective_mode(Some(GovernorMode::Aggressive), &starved),
            GovernorMode::Aggressive
        );
    }

    // ---- decide: the full mode × pool matrix -----------------------------

    #[test]
    fn query_pool_always_runs_in_every_mode_and_signal() {
        for mode in [
            GovernorMode::Paused,
            GovernorMode::Eco,
            GovernorMode::Balanced,
            GovernorMode::Aggressive,
        ] {
            for fg in [0usize, 8] {
                assert_eq!(
                    decide(mode, &sig(Some(1.0), Some(true), Some(0), fg), Pool::Query),
                    Decision::Run,
                    "{mode} fg={fg}"
                );
            }
        }
    }

    #[test]
    fn foreground_queries_defer_background_pools_except_aggressive() {
        for mode in [
            GovernorMode::Paused,
            GovernorMode::Eco,
            GovernorMode::Balanced,
        ] {
            for pool in [Pool::IO, Pool::Parser, Pool::Model, Pool::Maintenance] {
                assert_eq!(
                    decide(mode, &sig(None, None, None, 1), pool),
                    Decision::Defer,
                    "{mode} fg=1 pool={pool:?}"
                );
            }
        }
        for pool in [Pool::IO, Pool::Parser, Pool::Model, Pool::Maintenance] {
            assert_eq!(
                decide(GovernorMode::Aggressive, &sig(None, None, None, 8), pool),
                Decision::Run,
                "aggressive ignores foreground pressure, pool={pool:?}"
            );
        }
        // zero foreground queries never defers by itself
        assert_eq!(
            decide(
                GovernorMode::Balanced,
                &sig(None, None, None, 0),
                Pool::Parser
            ),
            Decision::Run
        );
    }

    #[test]
    fn paused_runs_only_io() {
        let idle = Signals::idle();
        assert_eq!(decide(GovernorMode::Paused, &idle, Pool::IO), Decision::Run);
        for pool in [Pool::Parser, Pool::Model, Pool::Maintenance] {
            assert_eq!(decide(GovernorMode::Paused, &idle, pool), Decision::Defer);
        }
    }

    #[test]
    fn eco_skips_model_defers_maintenance_runs_rest() {
        let idle = Signals::idle();
        assert_eq!(
            decide(GovernorMode::Eco, &idle, Pool::Model),
            Decision::Skip
        );
        assert_eq!(
            decide(GovernorMode::Eco, &idle, Pool::Maintenance),
            Decision::Defer
        );
        assert_eq!(
            decide(GovernorMode::Eco, &idle, Pool::Parser),
            Decision::Run
        );
        assert_eq!(decide(GovernorMode::Eco, &idle, Pool::IO), Decision::Run);
    }

    #[test]
    fn balanced_model_lane_is_idle_and_mains_gated() {
        // idle machine → run
        assert_eq!(
            decide(GovernorMode::Balanced, &Signals::idle(), Pool::Model),
            Decision::Run
        );
        // busy at/over ceiling → defer (boundary: exactly at defers)
        let busy = sig(Some(CPU_BUSY_MODEL_CEILING), None, None, 0);
        assert_eq!(
            decide(GovernorMode::Balanced, &busy, Pool::Model),
            Decision::Defer
        );
        let under = sig(Some(CPU_BUSY_MODEL_CEILING - f32::EPSILON), None, None, 0);
        assert_eq!(
            decide(GovernorMode::Balanced, &under, Pool::Model),
            Decision::Run
        );
        // on battery → defer even when idle (Eco handles the harder skip)
        let batt = sig(Some(0.0), Some(true), None, 0);
        assert_eq!(
            decide(GovernorMode::Balanced, &batt, Pool::Model),
            Decision::Defer
        );
        // busy machine keeps parser/IO running in Balanced
        assert_eq!(
            decide(GovernorMode::Balanced, &busy, Pool::Parser),
            Decision::Run
        );
        assert_eq!(
            decide(GovernorMode::Balanced, &busy, Pool::Maintenance),
            Decision::Run
        );
    }

    #[test]
    fn aggressive_runs_everything_within_caps() {
        let dying = sig(Some(1.0), Some(true), Some(0), 8);
        for pool in [Pool::IO, Pool::Parser, Pool::Model, Pool::Maintenance] {
            assert_eq!(
                decide(GovernorMode::Aggressive, &dying, pool),
                Decision::Run,
                "{pool:?}"
            );
        }
    }

    // ---- caps -------------------------------------------------------------

    #[test]
    fn hard_caps_stay_small_and_aggressive_widens_only_parser_io() {
        for mode in [
            GovernorMode::Paused,
            GovernorMode::Eco,
            GovernorMode::Balanced,
        ] {
            assert_eq!(max_workers(Pool::IO, mode), 2);
            assert_eq!(max_workers(Pool::Parser, mode), 2);
            assert_eq!(max_workers(Pool::Model, mode), 1);
            assert_eq!(max_workers(Pool::Maintenance, mode), 1);
        }
        assert_eq!(max_workers(Pool::IO, GovernorMode::Aggressive), 3);
        assert_eq!(max_workers(Pool::Parser, GovernorMode::Aggressive), 3);
        // Model/Maintenance NEVER widen, even aggressive
        assert_eq!(max_workers(Pool::Model, GovernorMode::Aggressive), 1);
        assert_eq!(max_workers(Pool::Maintenance, GovernorMode::Aggressive), 1);
    }

    // ---- spawn_background --------------------------------------------------

    #[test]
    fn spawn_refuses_query_pool_and_caps_exhaustion() {
        let _serial = MAINT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // QueryPool is never borrowed by background tasks.
        assert!(spawn_background(Pool::Query, "nope", || {}).is_none());
        // Drain the Maintenance cap (1): second spawn must refuse.
        let first = spawn_background(Pool::Maintenance, "one", || {
            std::thread::sleep(std::time::Duration::from_millis(120));
        })
        .expect("first maintenance worker");
        assert_eq!(live_workers(Pool::Maintenance), 1);
        assert!(
            spawn_background(Pool::Maintenance, "two", || {}).is_none(),
            "cap is hard: no second maintenance worker"
        );
        first.join().expect("worker finishes");
        // slot released on completion
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while live_workers(Pool::Maintenance) > 0 {
            assert!(std::time::Instant::now() < deadline, "slot leak");
            std::thread::yield_now();
        }
        // released slot is spawnable again
        let again = spawn_background(Pool::Maintenance, "again", || {}).expect("re-spawn");
        again.join().expect("again finishes");
    }

    #[test]
    fn spawned_thread_carries_pool_name() {
        let _serial = MAINT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // Other tests share this pool's ledger, so a cap refusal here is a
        // legitimate outcome: retry with backoff until a slot frees up.
        let mut handle = None;
        for _ in 0..100 {
            if let Some(joined) = spawn_background(Pool::Maintenance, "probe", || {
                let name = std::thread::current().name().unwrap_or("").to_owned();
                assert!(
                    name.starts_with("ps-maintenance-probe"),
                    "thread name: {name}"
                );
            }) {
                handle = Some(joined);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        handle.expect("spawn after retries").join().expect("join");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_priority_auxiliary_actually_nices_the_worker() {
        // getpriority(PRIO_PROCESS, 0) inside a spawned background thread
        // must read HIGHER (nicer) than the test thread's own nice.
        let observed = std::sync::Arc::new(std::sync::Mutex::new(None::<i32>));
        let sink = std::sync::Arc::clone(&observed);
        let handle = spawn_background(Pool::Parser, "nice-probe", move || {
            // SAFETY: stateless syscall wrapper reading our own nice.
            let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
            *sink.lock().expect("sink") = Some(nice);
        })
        .expect("spawn");
        handle.join().expect("join");
        let worker = observed.lock().expect("sink").expect("read inside worker");
        // SAFETY: stateless syscall wrapper reading our own nice.
        let main = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert!(
            worker > main,
            "background thread must be NICER: worker={worker} main={main}"
        );
    }

    #[test]
    fn maintenance_ledger_is_visible_during_job_and_drains() {
        let _serial = MAINT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // A sleeping job keeps the ledger nonzero so the drain-wait loop
        // body executes at least once before the slot releases.
        let mut handle = None;
        for _ in 0..100 {
            if let Some(joined) = spawn_background(Pool::Maintenance, "ledger", || {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }) {
                handle = Some(joined);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let handle = handle.expect("spawn after retries");
        let mut seen = false;
        for _ in 0..200 {
            if live_workers(Pool::Maintenance) == 1 {
                seen = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(seen, "live worker must be observable during the job");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while live_workers(Pool::Maintenance) > 0 {
            assert!(std::time::Instant::now() < deadline, "slot leak");
            std::thread::yield_now();
        }
        handle.join().expect("join");
        assert_eq!(live_workers(Pool::Maintenance), 0);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_power_status_maps_every_reported_shape() {
        use super::imp::battery_state_from;

        // A failed call is unknown whatever the bytes happen to say.
        assert_eq!(battery_state_from(false, 1, 1), None);
        assert_eq!(battery_state_from(false, 128, 0), None);
        // A desktop with no battery has no battery answer to give.
        assert_eq!(battery_state_from(true, 128, 0), None);
        assert_eq!(battery_state_from(true, 128, 1), None);
        // Otherwise ACLineStatus is the whole story; the other flag bits
        // (low/critical battery) must not change the power source.
        assert_eq!(battery_state_from(true, 1, 1), Some(false));
        assert_eq!(battery_state_from(true, 1, 0), Some(true));
        assert_eq!(battery_state_from(true, 9, 0), Some(true), "low battery");
        // The live call must stay deterministic and must never panic.
        assert_eq!(
            read_on_battery(),
            read_on_battery(),
            "power status must be deterministic"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn geometry_probe_table_covers_every_window_shape() {
        use super::fullscreen_imp::{borderless_fullscreen, geometry_answer};
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{WS_CAPTION, WS_POPUP};

        let monitor = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let covering = monitor;
        let inset = RECT {
            left: 0,
            top: 1,
            right: 1920,
            bottom: 1080,
        };
        // No foreground window at all stays unknown, never "nobody is busy".
        assert_eq!(
            geometry_answer(false, false, false, false, covering, monitor, 0),
            None
        );
        // The desktop owning the screen is an explicit "not busy".
        assert_eq!(
            geometry_answer(true, true, false, false, covering, monitor, 0),
            Some(false)
        );
        // A window we cannot measure, or a monitor we cannot resolve, stays
        // unknown rather than guessing from a zeroed rect.
        assert_eq!(
            geometry_answer(
                true,
                false,
                false,
                true,
                covering,
                monitor,
                WS_POPUP as isize
            ),
            None
        );
        assert_eq!(
            geometry_answer(
                true,
                false,
                true,
                false,
                covering,
                monitor,
                WS_POPUP as isize
            ),
            None
        );
        // Measured: the answer is exactly the geometry rule.
        assert_eq!(
            geometry_answer(
                true,
                false,
                true,
                true,
                covering,
                monitor,
                WS_POPUP as isize
            ),
            Some(true)
        );
        assert_eq!(
            geometry_answer(true, false, true, true, inset, monitor, WS_POPUP as isize),
            Some(false)
        );
        // The table and the shared geometry rule must never diverge.
        for style in [WS_POPUP as isize, WS_CAPTION as isize] {
            assert_eq!(
                geometry_answer(true, false, true, true, covering, monitor, style),
                Some(borderless_fullscreen(covering, monitor, style)),
                "probe and geometry rule diverged for style {style}"
            );
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn shell_notification_answer_maps_or_stays_unknown() {
        use super::fullscreen_imp::{notification_from, shell_uninterruptible};
        use windows_sys::Win32::UI::Shell::{QUNS_BUSY, QUNS_NOT_PRESENT};

        // Any failure HRESULT is unknown, not a misleading "nothing is busy".
        assert_eq!(notification_from(1, QUNS_BUSY), None);
        assert_eq!(notification_from(-2147024809, QUNS_BUSY), None);
        assert_eq!(notification_from(i32::MIN, QUNS_NOT_PRESENT), None);
        // S_OK defers entirely to the state mapping.
        assert_eq!(notification_from(0, QUNS_BUSY), Some(true));
        assert_eq!(notification_from(0, QUNS_NOT_PRESENT), Some(false));
        // The live Shell call must stay deterministic.
        assert_eq!(
            shell_uninterruptible(),
            shell_uninterruptible(),
            "shell state must be deterministic"
        );
    }

    #[test]
    fn every_pool_has_its_own_ledger() {
        let pools = [
            Pool::Query,
            Pool::IO,
            Pool::Parser,
            Pool::Model,
            Pool::Maintenance,
        ];
        for (i, a) in pools.iter().enumerate() {
            for (j, b) in pools.iter().enumerate() {
                let same = std::ptr::eq(
                    pool_slot(*a) as *const AtomicUsize,
                    pool_slot(*b) as *const AtomicUsize,
                );
                assert_eq!(
                    same,
                    i == j,
                    "{a:?} and {b:?} must not share a worker counter"
                );
            }
        }
    }

    #[test]
    fn reservation_is_refused_at_the_cap_and_reusable_after_drop() {
        let _serial = MAINT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // Maintenance cap is 1: below, at, and after release (§25).
        assert_eq!(live_workers(Pool::Maintenance), 0, "ledger starts empty");
        let held = reserve_slot(Pool::Maintenance).expect("below cap");
        assert_eq!(live_workers(Pool::Maintenance), 1);
        assert!(
            reserve_slot(Pool::Maintenance).is_none(),
            "at the cap the reservation must be refused"
        );
        drop(held);
        assert_eq!(live_workers(Pool::Maintenance), 0, "drop returns the slot");
        let again = reserve_slot(Pool::Maintenance).expect("slot is reusable");
        assert_eq!(live_workers(Pool::Maintenance), 1);
        drop(again);
        assert_eq!(live_workers(Pool::Maintenance), 0);
    }

    #[test]
    fn a_panicking_job_still_releases_its_slot() {
        let _serial = MAINT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let handle = spawn_background(Pool::Maintenance, "fault", || {
            panic!("simulated worker fault")
        })
        .expect("first maintenance worker");
        assert!(handle.join().is_err(), "the job must really panic");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while live_workers(Pool::Maintenance) > 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "slot leaked after a panicking job"
            );
            std::thread::yield_now();
        }
        // Regression: releasing the slot after job() meant a panic kept the
        // ledger charged forever, permanently shrinking the pool until the
        // heavy queue could never start a worker again.
        let after = spawn_background(Pool::Maintenance, "after-fault", || {})
            .expect("the pool must survive a worker panic");
        after.join().expect("clean worker");
        assert_eq!(live_workers(Pool::Maintenance), 0);
    }

    #[test]
    fn an_os_refused_thread_returns_the_reservation() {
        struct Refusing;
        impl Spawner for Refusing {
            fn spawn(
                &self,
                _name: String,
                _job: Box<dyn FnOnce() + Send + 'static>,
            ) -> Result<std::thread::JoinHandle<()>, std::io::Error> {
                Err(std::io::Error::from_raw_os_error(8))
            }
        }
        let _serial = MAINT_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        assert!(
            spawn_background_on(&Refusing, Pool::Maintenance, "refused", || {}).is_none(),
            "a refused thread surfaces None"
        );
        assert_eq!(
            live_workers(Pool::Maintenance),
            0,
            "a refused spawn must return the slot"
        );
    }

    #[test]
    fn display_matches_mode_names() {
        assert_eq!(GovernorMode::Paused.to_string(), "paused");
        assert_eq!(GovernorMode::Eco.to_string(), "eco");
        assert_eq!(GovernorMode::Balanced.to_string(), "balanced");
        assert_eq!(GovernorMode::Aggressive.to_string(), "aggressive");
    }

    #[test]
    fn max_workers_covers_query_pool_default() {
        // Query is budgeted by QueryGovernor; the mirrored constant must
        // never read as 0 (decision tables rely on a sane default).
        assert_eq!(max_workers(Pool::Query, GovernorMode::Balanced), 4);
        assert_eq!(max_workers(Pool::Query, GovernorMode::Aggressive), 4);
    }

    #[cfg(target_os = "linux")]
    mod battery_scan {
        use super::imp::read_on_battery_from;
        use std::fs;
        use std::path::Path;

        fn fixture(name: &str) -> std::path::PathBuf {
            // Repo-local scratch (AGENTS §15 + owner rule: no writes outside
            // the project folder).
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../_tmp/tests/ps-exec/governor-battery")
                .join(format!("{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn supply(root: &Path, name: &str, kind: &str, status: Option<&str>) {
            let dir = root.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("type"), format!("{kind}\n")).unwrap();
            if let Some(status) = status {
                fs::write(dir.join("status"), format!("{status}\n")).unwrap();
            }
        }

        #[test]
        fn discharging_battery_reports_true() {
            let dir = fixture("discharging");
            supply(&dir, "BAT0", "Battery", Some("Discharging"));
            assert_eq!(read_on_battery_from(&dir), Some(true));
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn charging_battery_reports_false() {
            let dir = fixture("charging");
            supply(&dir, "BAT0", "Battery", Some("Charging"));
            assert_eq!(read_on_battery_from(&dir), Some(false));
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn mains_supply_reports_false() {
            let dir = fixture("mains");
            supply(&dir, "AC", "Mains", None);
            assert_eq!(read_on_battery_from(&dir), Some(false));
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn unreadable_type_entry_is_skipped_not_fatal() {
            let dir = fixture("skipped");
            supply(&dir, "BAT0", "Battery", Some("Discharging"));
            // an entry whose type file is missing must not abort the scan
            fs::create_dir_all(dir.join("broken")).unwrap();
            assert_eq!(read_on_battery_from(&dir), Some(true));
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn unknown_type_supply_still_counts_as_present() {
            let dir = fixture("unknown");
            supply(&dir, "foo", "Wireless", None);
            // a supply exists and none of the known ones discharge
            assert_eq!(read_on_battery_from(&dir), Some(false));
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn empty_directory_is_none() {
            let dir = fixture("empty");
            assert_eq!(read_on_battery_from(&dir), None);
            fs::remove_dir_all(&dir).unwrap();
        }

        #[test]
        fn missing_directory_is_none() {
            assert_eq!(read_on_battery_from(Path::new("/nonexistent-ps-gov")), None);
        }

        #[test]
        fn real_sysfs_read_smoke() {
            // The real reader must terminate with a definite answer on this
            // machine (desktop: None or Some(false); laptop on AC: Some(false)).
            let _ = super::read_on_battery();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn meminfo_parse_variants() {
        use super::imp::read_mem_available_from;
        assert_eq!(
            read_mem_available_from("MemTotal: 1 kB\nMemAvailable:  2048 kB "),
            Some(2048 * 1024)
        );
        assert_eq!(read_mem_available_from("MemTotal: 1 kB\n"), None);
        use super::imp::read_commit_available_from;
        assert_eq!(
            read_commit_available_from("CommitLimit: 4096 kB\nCommitted_AS: 1024 kB\n"),
            Some(3072 * 1024)
        );
        // Boundary: commit already over the limit saturates at zero, never wraps.
        assert_eq!(
            read_commit_available_from("CommitLimit: 1024 kB\nCommitted_AS: 2048 kB\n"),
            Some(0)
        );
        // An exact fit is zero headroom, still a definite answer.
        assert_eq!(
            read_commit_available_from("CommitLimit: 1024 kB\nCommitted_AS: 1024 kB\n"),
            Some(0)
        );
        assert_eq!(read_commit_available_from("CommitLimit: 1024 kB\n"), None);
        assert_eq!(read_commit_available_from("Committed_AS: 1024 kB\n"), None);
        assert_eq!(
            read_commit_available_from("CommitLimit: banana kB\nCommitted_AS: 1 kB\n"),
            None
        );
        assert_eq!(
            read_commit_available_from("CommitLimit: kB\nCommitted_AS: kB\n"),
            None
        );
        assert_eq!(read_mem_available_from("MemAvailable: banana"), None);
        // huge KiB value saturates instead of overflowing
        assert_eq!(
            read_mem_available_from("MemAvailable: 18446744073709551615 kB"),
            Some(u64::MAX)
        );
        // real /proc/meminfo must parse on any modern kernel
        let real = super::read_mem_available();
        assert!(real.unwrap_or(0) > 0);
    }

    #[test]
    fn model_and_query_slot_arms_are_live() {
        let handle = spawn_background(Pool::Model, "probe", || {}).expect("model spawn");
        handle.join().expect("join");
        assert_eq!(live_workers(Pool::Model), 0, "slot released after job");
        // Query slot arm via the diagnostics reader
        assert_eq!(live_workers(Pool::Query), 0);
    }

    #[test]
    fn concurrent_spawn_races_cannot_overshoot_cap() {
        // 12 racers against the Aggressive IO cap (3), barrier-synchronized
        // so ALL of them load the ledger before any CAS: the losers must
        // take the CAS-retry arm, and the successful count must never
        // exceed the cap.
        let success = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(12));
        let mut handles = Vec::new();
        for i in 0..12 {
            let success = std::sync::Arc::clone(&success);
            let barrier = std::sync::Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                if spawn_background(Pool::IO, &format!("race-{i}"), || {
                    std::thread::sleep(std::time::Duration::from_millis(30));
                })
                .is_some()
                {
                    success.fetch_add(1, Ordering::SeqCst);
                }
            }));
        }
        for handle in handles {
            handle.join().expect("racer joins");
        }
        assert!(
            success.load(Ordering::SeqCst) <= 3,
            "cap must hold under contention"
        );
        // wait for jobs to finish, then the ledger must drain to zero
        let mut drained = false;
        for _ in 0..300 {
            if live_workers(Pool::IO) == 0 {
                drained = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(drained, "io ledger must drain to zero");
    }
    /// macos real-platform signals (AGENTS §5.3 — exercised against the
    /// live IOKit/mach surfaces, never mocked).
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_mem_available_is_plausible_bytes() {
        let mem = read_mem_available().expect("host_statistics64 answers on a live mac");
        assert!(
            mem > 64 * 1024 * 1024 && mem < 4 * 1024 * 1024 * 1024 * 1024,
            "reclaimable bytes out of plausible range: {mem}"
        );
    }

    /// Desktops report None (no power source), laptops Some(_); both are
    /// legal structured outcomes — the contract is "never a panic, never
    /// a wrong tier downgrade signal", checked twice for idempotency.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_battery_signal_is_structured_and_idempotent() {
        let a = read_on_battery();
        let b = read_on_battery();
        assert_eq!(a, b, "two consecutive reads must agree");
    }

    /// QoS lowering is on the calling thread only; the test thread is
    /// disposable under libtest, and repeat calls must stay idempotent.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_lower_thread_priority_is_repeatable() {
        let first = lower_thread_priority();
        let second = lower_thread_priority();
        assert_eq!(first, second, "repeat QoS lowering agrees");
    }

    // ---- CpuHysteresis: sustained-window latch ---------------------------

    #[test]
    fn hysteresis_single_spike_never_downgrades() {
        let mut h = CpuHysteresis::default();
        assert_eq!(h.observe(Some(1.0)), CpuPressure::Unknown);
        assert_eq!(h.observe(Some(0.0)), CpuPressure::Unknown);
        assert_eq!(h.pressure(), CpuPressure::Unknown);
    }

    #[test]
    fn hysteresis_band_boundaries_are_exact() {
        // Low band requires strictly below the model ceiling.
        let mut h = CpuHysteresis::default();
        for _ in 0..CPU_HYSTERESIS_LOW_SAMPLES {
            h.observe(Some(CPU_BUSY_MODEL_CEILING - f32::EPSILON));
        }
        assert_eq!(h.pressure(), CpuPressure::Normal);

        // Exactly at the ceiling is the dead band, not low.
        let mut dead = CpuHysteresis::default();
        for _ in 0..(CPU_HYSTERESIS_LOW_SAMPLES * 4) {
            assert_eq!(
                dead.observe(Some(CPU_BUSY_MODEL_CEILING)),
                CpuPressure::Unknown
            );
        }

        // Exactly at the eco floor is high (inclusive), just under is dead.
        let mut at_floor = CpuHysteresis::default();
        for _ in 0..CPU_HYSTERESIS_HIGH_SAMPLES {
            at_floor.observe(Some(CPU_BUSY_ECO_FLOOR));
        }
        assert_eq!(at_floor.pressure(), CpuPressure::High);

        let mut under_floor = CpuHysteresis::default();
        for _ in 0..(CPU_HYSTERESIS_HIGH_SAMPLES * 4) {
            assert_eq!(
                under_floor.observe(Some(CPU_BUSY_ECO_FLOOR - f32::EPSILON)),
                CpuPressure::Unknown,
                "0.899… is the dead band, not high"
            );
        }
    }

    #[test]
    fn hysteresis_needs_the_full_run_to_enter_eco() {
        let mut h = CpuHysteresis::default();
        for i in 1..CPU_HYSTERESIS_HIGH_SAMPLES {
            assert_eq!(
                h.observe(Some(0.95)),
                CpuPressure::Unknown,
                "sample {i} is not enough"
            );
        }
        assert_eq!(h.observe(Some(0.95)), CpuPressure::High);
        // and it stays latched through a calm sample that is not yet a run
        assert_eq!(h.observe(Some(0.10)), CpuPressure::High);
    }

    #[test]
    fn hysteresis_holds_eco_through_the_dead_band() {
        let mut h = CpuHysteresis::default();
        for _ in 0..CPU_HYSTERESIS_HIGH_SAMPLES {
            h.observe(Some(0.95));
        }
        assert_eq!(h.pressure(), CpuPressure::High);
        // 0.85 sits between the bands: hold Eco instead of flapping.
        for _ in 0..(CPU_HYSTERESIS_LOW_SAMPLES * 4) {
            assert_eq!(h.observe(Some(0.85)), CpuPressure::High);
        }
    }

    #[test]
    fn hysteresis_releases_eco_only_after_a_full_calm_run() {
        let mut h = CpuHysteresis::default();
        for _ in 0..CPU_HYSTERESIS_HIGH_SAMPLES {
            h.observe(Some(0.95));
        }
        for i in 1..CPU_HYSTERESIS_LOW_SAMPLES {
            assert_eq!(
                h.observe(Some(0.10)),
                CpuPressure::High,
                "calm sample {i} is not enough to release"
            );
        }
        assert_eq!(h.observe(Some(0.10)), CpuPressure::Normal);
    }

    #[test]
    fn hysteresis_alternating_load_never_latches() {
        // The exact pathology that doubled the cold index: high/low
        // alternation must stay Unknown (no Eco, no flapping).
        let mut h = CpuHysteresis::default();
        for _ in 0..200 {
            assert_eq!(h.observe(Some(0.95)), CpuPressure::Unknown);
            assert_eq!(h.observe(Some(0.10)), CpuPressure::Unknown);
        }
    }

    #[test]
    fn hysteresis_unknown_window_keeps_the_latch() {
        let mut h = CpuHysteresis::default();
        for _ in 0..CPU_HYSTERESIS_HIGH_SAMPLES {
            h.observe(Some(0.95));
        }
        assert_eq!(h.pressure(), CpuPressure::High);
        // Unreadable windows carry no evidence either way.
        for _ in 0..10 {
            assert_eq!(h.observe(None), CpuPressure::High);
        }
        // …and they break a partial low run, so it needs a fresh full run.
        for _ in 0..(CPU_HYSTERESIS_LOW_SAMPLES - 1) {
            h.observe(Some(0.10));
        }
        assert_eq!(h.observe(None), CpuPressure::High);
        assert_eq!(h.observe(Some(0.10)), CpuPressure::High);
        assert_eq!(h.observe(Some(0.10)), CpuPressure::High);
        assert_eq!(h.observe(Some(0.10)), CpuPressure::Normal);
    }

    // ---- KI-2026-11-14-01 idle gate --------------------------------------

    #[test]
    fn idle_gate_normal_mode_boundaries() {
        assert!(idle_index_allowed(false, Some(0.89)));
        assert!(!idle_index_allowed(false, Some(0.90)));
        assert!(!idle_index_allowed(false, Some(0.91)));
        assert!(idle_index_allowed(false, Some(0.0)));
        assert!(idle_index_allowed(false, Some(0.299)));
        assert!(idle_index_allowed(false, Some(0.899)));
    }

    #[test]
    fn idle_gate_idle_only_boundaries() {
        assert!(idle_index_allowed(true, Some(0.29)));
        assert!(!idle_index_allowed(true, Some(0.30)));
        assert!(!idle_index_allowed(true, Some(0.31)));
        assert!(idle_index_allowed(true, Some(0.0)));
        assert!(!idle_index_allowed(true, Some(0.89)));
        assert!(!idle_index_allowed(true, Some(0.90)));
        assert!(!idle_index_allowed(true, Some(1.0)));
    }

    #[test]
    fn idle_gate_unknown_cpu_degrades_toward_less_work() {
        assert!(!idle_index_allowed(true, None));
        assert!(idle_index_allowed(false, None));
    }

    #[test]
    fn idle_gate_is_independent_of_mode_hysteresis() {
        // The latched tier may still say Normal for a few windows, but a
        // single >=0.90 sample must park ingest immediately in both modes.
        let mut h = CpuHysteresis::default();
        h.observe(Some(0.10));
        h.observe(Some(0.10));
        assert_eq!(h.observe(Some(0.10)), CpuPressure::Normal);
        assert!(!idle_index_allowed(false, Some(0.95)));
        assert!(!idle_index_allowed(true, Some(0.95)));
    }

    #[test]
    fn idle_probe_interval_is_clamped_to_hard_floor() {
        for (input, want) in [
            (0_u64, 300_u64),
            (299, 300),
            (300, 300),
            (301, 301),
            (3_600, 3_600),
            (3_601, 3_600),
            (u64::MAX, 3_600),
        ] {
            assert_eq!(clamp_idle_probe_interval_secs(input), want, "{input}");
            assert_eq!(IdleProbe::new(input).interval_secs(), want, "{input}");
        }
    }

    #[test]
    fn idle_probe_reuses_the_sample_within_the_interval() {
        let mut probe = IdleProbe::new(300);
        assert!(probe.due(0));
        assert!(probe.observe(0, Some(0.12)));
        assert_eq!(probe.cached(), Some(0.12));

        // 299_999 ms is still inside the window: no OS read, cached value.
        assert!(!probe.due(299_999));
        assert!(!probe.observe(299_999, Some(0.99)));
        assert_eq!(probe.cached(), Some(0.12));

        // Boundary and one past it.
        assert!(probe.due(300_000));
        assert!(probe.observe(300_000, Some(0.44)));
        assert_eq!(probe.cached(), Some(0.44));
        assert!(!probe.due(300_001));
    }

    #[test]
    fn idle_probe_unknown_sample_does_not_consume_the_interval() {
        let mut probe = IdleProbe::new(300);
        // Startup: the OS counter is briefly unavailable. This must not
        // latch "unknown" for five minutes.
        assert!(!probe.observe(0, None));
        assert_eq!(probe.cached(), None);
        assert!(probe.due(0));
        // The first finite sample latches immediately.
        assert!(probe.observe(1, Some(0.2)));
        assert_eq!(probe.cached(), Some(0.2));
        // Non-finite samples are ignored as well and keep the window open.
        assert!(!probe.observe(299_999, Some(f32::NAN)));
        assert!(!probe.observe(299_999, Some(f32::INFINITY)));
        assert_eq!(probe.cached(), Some(0.2));
        assert!(!probe.observe(299_999, Some(0.9)));
        assert_eq!(probe.cached(), Some(0.2));
        assert!(probe.observe(300_001, Some(0.4)));
        assert_eq!(probe.cached(), Some(0.4));
    }

    #[test]
    fn idle_probe_force_next_and_interval_change_keep_cache() {
        let mut probe = IdleProbe::new(300);
        assert!(probe.observe(0, Some(0.05)));
        assert!(!probe.due(1_000));
        probe.force_next();
        assert!(probe.due(1_000));
        assert_eq!(probe.cached(), Some(0.05));
        probe.set_interval_secs(10_000);
        assert_eq!(probe.interval_secs(), 3_600);
        probe.set_interval_secs(1);
        assert_eq!(probe.interval_secs(), 300);
    }

    #[test]
    fn idle_probe_handles_monotonic_time_wraparound_without_panicking() {
        let mut probe = IdleProbe::new(300);
        assert!(probe.observe(500_000, Some(0.2)));
        // A caller clock that went backwards must not underflow; saturating
        // subtraction keeps the cached sample until a full interval elapses.
        assert!(!probe.due(0));
        assert_eq!(probe.cached(), Some(0.2));
    }

    #[test]
    fn idle_bounds_match_ps_config_single_source() {
        // ps-exec does not depend on ps-config at runtime, so this dev-only
        // check keeps the two literal tables in lockstep.
        assert_eq!(
            MIN_IDLE_PROBE_INTERVAL_SECS,
            ps_config::MIN_IDLE_PROBE_INTERVAL_SECS
        );
        assert_eq!(
            MAX_IDLE_PROBE_INTERVAL_SECS,
            ps_config::MAX_IDLE_PROBE_INTERVAL_SECS
        );
        assert_eq!(IDLE_ONLY_CPU_CEILING, ps_config::IDLE_ONLY_CPU_CEILING);
    }

    /// Serializes the ledger tests: `DECODE_INFLIGHT` is process-wide, and
    /// these cases assert exact totals. No other test in the ps-exec binary
    /// touches the ledger, so an empty ledger at acquisition is the honest
    /// precondition.
    static DECODE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock_decode_ledger() -> std::sync::MutexGuard<'static, ()> {
        let guard = DECODE_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        assert_eq!(decode_bytes_inflight(), 0, "ledger must start drained");
        guard
    }

    #[test]
    fn decode_budget_reserve_boundary_is_exact() {
        let _serial = lock_decode_ledger();
        let need = 4 * 1024 * 1024;
        // Boundary - 1: one byte short of leaving the reserve intact.
        assert!(try_charge_decode_budget(need, Some(need + DECODE_BUDGET_RESERVE - 1)).is_none());
        assert_eq!(decode_bytes_inflight(), 0, "a refusal must not charge");
        // Boundary: exactly enough headroom.
        let guard = try_charge_decode_budget(need, Some(need + DECODE_BUDGET_RESERVE))
            .expect("boundary admits");
        assert_eq!(guard.bytes(), need);
        assert_eq!(decode_bytes_inflight(), need);
        // Boundary + 1 adds one more byte under the aggregate.
        let second = try_charge_decode_budget(1, Some(need + 1 + DECODE_BUDGET_RESERVE))
            .expect("boundary+1 admits");
        assert_eq!(decode_bytes_inflight(), need + 1);
        drop(second);
        drop(guard);
        assert_eq!(decode_bytes_inflight(), 0);
    }

    #[test]
    fn decode_budget_unknown_commit_charges_without_disabling_the_lane() {
        let _serial = lock_decode_ledger();
        // An unknown platform reading must never veto: it charges so the
        // aggregate stays honest, and the decode's own fallible reservation
        // is what reports starvation.
        let guard = try_charge_decode_budget(1234, None).expect("unknown commit must admit");
        assert_eq!(guard.bytes(), 1234);
        assert_eq!(decode_bytes_inflight(), 1234);
        drop(guard);
        assert_eq!(decode_bytes_inflight(), 0);
    }

    #[test]
    fn decode_budget_guard_drop_returns_every_byte() {
        let _serial = lock_decode_ledger();
        {
            let _guard =
                try_charge_decode_budget(7, Some(7 + DECODE_BUDGET_RESERVE)).expect("tiny charge");
            assert_eq!(decode_bytes_inflight(), 7);
        }
        assert_eq!(decode_bytes_inflight(), 0, "drop must discharge the guard");
    }

    #[test]
    fn decode_budget_aggregates_every_inflight_lane() {
        let _serial = lock_decode_ledger();
        let held = try_charge_decode_budget(64 * 1024 * 1024, Some(1 << 40))
            .expect("first lane fits the headroom");
        // The second lane proved the same reading on its own; adding it would
        // eat the reserve, so the aggregate is what refuses it.
        assert!(
            try_charge_decode_budget(1, Some(64 * 1024 * 1024 + DECODE_BUDGET_RESERVE)).is_none()
        );
        assert_eq!(decode_bytes_inflight(), 64 * 1024 * 1024);
        drop(held);
        let second_lane =
            try_charge_decode_budget(1, Some(64 * 1024 * 1024 + DECODE_BUDGET_RESERVE))
                .expect("drained ledger admits the queued lane");
        assert_eq!(decode_bytes_inflight(), 1);
        drop(second_lane);
        assert_eq!(decode_bytes_inflight(), 0);
    }

    #[test]
    fn decode_budget_saturates_instead_of_wrapping() {
        let _serial = lock_decode_ledger();
        // A saturated aggregate is not greater than the largest possible
        // reading, so it admits; the ledger saturates and the drop discharges.
        let guard =
            try_charge_decode_budget(u64::MAX, Some(u64::MAX)).expect("saturated sum admits");
        assert_eq!(decode_bytes_inflight(), u64::MAX);
        drop(guard);
        assert_eq!(decode_bytes_inflight(), 0);
    }

    #[test]
    fn decode_budget_recovers_from_a_poisoned_ledger() {
        let _serial = lock_decode_ledger();
        let poisoner = std::thread::spawn(|| {
            let _held = DECODE_INFLIGHT.lock().expect("first lock is clean");
            panic!("poison the process-wide ledger on purpose");
        });
        assert!(poisoner.join().is_err(), "poisoner must panic");
        assert!(DECODE_INFLIGHT.is_poisoned());
        // Every accessor recovers the inner value; a panicked decode must not
        // turn the budget into a process-wide panic.
        assert_eq!(decode_bytes_inflight(), 0);
        let guard = try_charge_decode_budget(9, Some(9 + DECODE_BUDGET_RESERVE))
            .expect("recovered ledger still admits");
        assert_eq!(decode_bytes_inflight(), 9);
        drop(guard);
        assert_eq!(decode_bytes_inflight(), 0);
    }
}
