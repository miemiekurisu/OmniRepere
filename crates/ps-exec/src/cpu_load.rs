//! System CPU busy sampling for the OCR thread-tier throttle
//! (ADR-MODEL-002: idle=4 threads, busy yields 2, heavy yields 1) and for
//! the ResourceGovernor (§49).
//!
//! Two contracts, both caller-owned state, no globals:
//!
//! - `cpu_busy_percent(snapshot)` returns the busy fraction of ALL cores
//!   since the *previous call of the same snapshot variable*. It INCLUDES
//!   this process: the OCR tier wants exactly that, because our own OCR
//!   work is part of the load the next photo must yield to.
//! - `cpu_busy_excluding_self_percent(snapshot)` returns the same fraction
//!   with this process's own CPU time subtracted. The ResourceGovernor
//!   wants that one: self-induced load must not make the governor throttle
//!   itself. Measured without it, a host-wide sample flipped the governor
//!   Balanced/Eco 591 times in one cold index and doubled the run
//!   (15 min -> 31 min).
//!
//! Both return `None` when there is no previous sample yet or the OS
//! counters cannot be read/parsed. Per-photo sampling naturally spaces the
//! window (~0.3-1s); a photo's OCR picks its tier at start and never
//! re-tiers mid-photo.

/// Linux /proc/stat aggregating line: returns (idle_all, total_all).
/// `idle_all = idle + iowait`; `total_all = sum of all time columns`.
pub fn parse_proc_stat_cpu(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().next()?;
    let mut fields = line.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let times: Vec<u64> = fields
        .map(|f| f.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if times.len() < 5 {
        return None;
    }
    let idle_all = times[3].checked_add(times[4])?;
    let total: u64 = times.iter().fold(0u64, |acc, t| acc.saturating_add(*t));
    Some((idle_all, total))
}

/// Linux `/proc/self/stat` fields 14 (utime) + 15 (stime), in the same
/// USER_HZ tick unit as /proc/stat. The comm field is wrapped in
/// parentheses and may itself contain spaces and parentheses, so the
/// split happens *after its last* `)`.
pub fn parse_proc_self_stat_cpu(text: &str) -> Option<u64> {
    let (_, rest) = text.rsplit_once(')')?;
    let mut fields = rest.split_whitespace();
    // Field 3 (state) is the first token after "pid (comm) ", so the
    // 1-based fields 14/15 live at offsets 11/12.
    let utime = fields.nth(11)?.parse::<u64>().ok()?;
    let stime = fields.next()?.parse::<u64>().ok()?;
    utime.checked_add(stime)
}

/// Busy fraction from consecutive counter snapshots; `None` when the
/// counters went backwards (reset/replug) or did not advance — a stuck
/// window carries no information, callers keep their previous tier.
pub fn busy_from_counters(prev: (u64, u64), now: (u64, u64)) -> Option<f32> {
    let (prev_idle, prev_total) = prev;
    let (idle, total) = now;
    let d_idle = idle.checked_sub(prev_idle)?;
    let d_total = total.checked_sub(prev_total)?;
    let prev_span = prev_total.checked_sub(prev_idle)?;
    let span = total.checked_sub(idle)?;
    let _ = (prev_span, span); // span == d_total; kept for symmetry with win32 naming
    if d_total == 0 {
        return None;
    }
    let busy = 1.0f32 - (d_idle as f32 / d_total as f32);
    Some(busy.clamp(0.0, 1.0))
}

/// One CPU counter snapshot: host-wide `(idle, total)` plus this process's
/// own accumulated CPU time in the SAME tick unit as `total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuSample {
    pub idle: u64,
    pub total: u64,
    pub self_busy: u64,
}

/// Busy fraction of the host EXCLUDING this process.
///
/// `self_busy` is subtracted from the busy side because our own work is
/// the load the governor is trying to schedule, not load it must yield to.
/// `None` for a backwards/stalled counter pair, exactly like
/// [`busy_from_counters`]. A self delta larger than the host busy delta
/// saturates to 0.0 (counters sampled slightly apart can race).
pub fn busy_excluding_self(prev: CpuSample, now: CpuSample) -> Option<f32> {
    let d_idle = now.idle.checked_sub(prev.idle)?;
    let d_total = now.total.checked_sub(prev.total)?;
    let d_self = now.self_busy.checked_sub(prev.self_busy)?;
    if d_total == 0 {
        return None;
    }
    let occupied = d_idle.saturating_add(d_self);
    Some((1.0f32 - (occupied as f32 / d_total as f32)).clamp(0.0, 1.0))
}

/// Seeds the baseline on the first call and answers from the second on.
/// Shared by every platform so the seeding contract has one implementation.
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
fn sample_excluding_self(
    snapshot: &mut Option<CpuSample>,
    read: impl FnOnce() -> Option<CpuSample>,
) -> Option<f32> {
    let now = read()?;
    // Record the new sample even when no window exists yet, so the FIRST
    // call seeds the baseline and the second can answer (regression: an
    // early `(*snapshot)?` used to skip the write, leaving the sampler
    // permanently None).
    let prev = snapshot.replace(now);
    busy_excluding_self(prev?, now)
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{
        CpuSample, busy_from_counters, parse_proc_self_stat_cpu, parse_proc_stat_cpu,
        sample_excluding_self,
    };
    use std::path::Path;

    /// Reads /proc/stat's aggregated cpu line; None on IO failure.
    pub fn read_counters() -> Option<(u64, u64)> {
        let text = std::fs::read_to_string("/proc/stat").ok()?;
        parse_proc_stat_cpu(&text)
    }

    /// Reads this process's utime+stime from an injected `/proc/self/stat`
    /// path (the real reader passes the live path; tests pass fixtures).
    pub fn read_self_busy_from(path: &Path) -> Option<u64> {
        parse_proc_self_stat_cpu(&std::fs::read_to_string(path).ok()?)
    }

    pub fn read_sample() -> Option<CpuSample> {
        let (idle, total) = read_counters()?;
        // If the self counter is unreadable, degrade to the host-wide
        // figure rather than dropping the sample: an absent signal would
        // disable background throttling entirely.
        let self_busy = read_self_busy_from(Path::new("/proc/self/stat")).unwrap_or(0);
        Some(CpuSample {
            idle,
            total,
            self_busy,
        })
    }

    pub fn cpu_busy_percent(snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        let now = read_counters()?;
        // Record the new sample even when no window exists yet, so the
        // FIRST call seeds the baseline and the second can answer
        // (regression: an early `(*snapshot)?` used to skip the write,
        // leaving the sampler permanently None).
        let prev = snapshot.replace(now);
        busy_from_counters(prev?, now)
    }

    pub fn cpu_busy_excluding_self_percent(snapshot: &mut Option<CpuSample>) -> Option<f32> {
        sample_excluding_self(snapshot, read_sample)
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{CpuSample, busy_from_counters, sample_excluding_self};

    fn filetime_ticks(f: windows_sys::Win32::Foundation::FILETIME) -> u64 {
        (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
    }

    /// GetSystemTimes reports host-wide, since-boot ticks. Kernel time
    /// *includes* idle on Windows, so the (idle, total) pair fed to
    /// busy_from_counters is (idle, kernel+user): busy = 1 − idle/total
    /// matches the Linux semantics (fraction of wall time all cores were
    /// busy over the sampled window).
    pub fn read_counters() -> Option<(u64, u64)> {
        use windows_sys::Win32::Foundation::FILETIME;
        let mut idle = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut kernel = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut user = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: plain FFI call with three out-parameters; no invariants
        // beyond valid FILETIME addresses. GetSystemTimes (Vista+) fills
        // all three on success (BOOL != 0). Note: windows-sys 0.60
        // exports this under System::Threading, not SystemInformation.
        let ok = unsafe {
            windows_sys::Win32::System::Threading::GetSystemTimes(&mut idle, &mut kernel, &mut user)
        };
        counters_from_ticks(
            ok != 0,
            filetime_ticks(idle),
            filetime_ticks(kernel),
            filetime_ticks(user),
        )
    }

    /// The decision half of `read_counters`, kept free of FFI so the refusal
    /// answer is testable on a healthy host: AGENTS 5.4 declares no coverage
    /// exceptions, and a host that refuses `GetSystemTimes` cannot be
    /// conjured on demand. Kernel time already includes idle, hence the
    /// `kernel + user` total; the add saturates so a corrupt pair can never
    /// wrap into a backwards window.
    #[must_use]
    pub(super) fn counters_from_ticks(
        ok: bool,
        idle: u64,
        kernel: u64,
        user: u64,
    ) -> Option<(u64, u64)> {
        if !ok {
            return None;
        }
        Some((idle, kernel.saturating_add(user)))
    }

    /// This process's kernel+user time (idle excluded by definition), in
    /// the same 100 ns ticks GetSystemTimes reports.
    fn read_self_busy() -> Option<u64> {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let mut creation = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut exit = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut kernel = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut user = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: GetCurrentProcess returns a pseudo-handle that is always
        // valid and must not be closed; the four FILETIME pointers are
        // distinct valid out-parameters. GetProcessTimes fills all of them
        // and returns BOOL.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        self_busy_from_ticks(ok != 0, filetime_ticks(kernel), filetime_ticks(user))
    }

    /// `read_self_busy` without the syscall: the refusal answer plus the
    /// checked-add overflow guard, neither of which is observable through
    /// `GetProcessTimes` on a live process.
    #[must_use]
    pub(super) fn self_busy_from_ticks(ok: bool, kernel: u64, user: u64) -> Option<u64> {
        if !ok {
            return None;
        }
        kernel.checked_add(user)
    }

    pub fn read_sample() -> Option<CpuSample> {
        let (idle, total) = read_counters()?;
        // Unreadable self counters degrade to the host-wide figure rather
        // than dropping the sample (see the linux reader).
        let self_busy = read_self_busy().unwrap_or(0);
        Some(CpuSample {
            idle,
            total,
            self_busy,
        })
    }

    pub fn cpu_busy_percent(snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        let now = read_counters()?;
        // Record the new sample even when no window exists yet, so the
        // FIRST call seeds the baseline and the second can answer
        // (regression: an early `(*snapshot)?` used to skip the write,
        // leaving the sampler permanently None).
        let prev = snapshot.replace(now);
        busy_from_counters(prev?, now)
    }

    pub fn cpu_busy_excluding_self_percent(snapshot: &mut Option<CpuSample>) -> Option<f32> {
        sample_excluding_self(snapshot, read_sample)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{CpuSample, busy_from_counters, sample_excluding_self};

    unsafe extern "C" {
        /// The caller's send-right on the host port (mach_init.h macro
        /// resolved to this libSystem entry point). Hand-declared because
        /// libc's alias is deprecated in favor of the mach2 crate, and a
        /// whole crate is not worth it for one call.
        fn mach_host_self() -> libc::mach_port_t;
    }

    /// `host_statistics(HOST_CPU_LOAD_INFO)` reports host-wide,
    /// since-boot ticks summed over all cores. Idle is CPU_STATE_IDLE
    /// only: CPU_STATE_NICE is low-priority BUSY time, matching the
    /// Linux /proc/stat semantics where nice counts toward busy.
    pub fn read_counters() -> Option<(u64, u64)> {
        let mut info = core::mem::MaybeUninit::<libc::host_cpu_load_info_data_t>::zeroed();
        let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
        // SAFETY: mach_host_self returns the caller's send-right on the
        // host port (no ownership transfer needed to read); HOST_CPU_LOAD_INFO
        // with HOST_CPU_LOAD_INFO_COUNT ticks fills exactly the
        // host_cpu_load_info struct (4 natural_t); KERN_SUCCESS is checked
        // before assume_init, and the zeroed init makes the error path safe.
        let kr = unsafe {
            libc::host_statistics(
                mach_host_self(),
                libc::HOST_CPU_LOAD_INFO,
                info.as_mut_ptr() as *mut libc::integer_t,
                &mut count,
            )
        };
        if kr != libc::KERN_SUCCESS {
            return None;
        }
        // SAFETY: KERN_SUCCESS with the matching flavor/count contract
        // means every cpu_ticks slot was written by the kernel.
        let ticks = unsafe { info.assume_init() }.cpu_ticks;
        let idle = u64::from(ticks[libc::CPU_STATE_IDLE as usize]);
        let total: u64 = ticks
            .iter()
            .fold(0u64, |acc, t| acc.saturating_add(u64::from(*t)));
        Some((idle, total))
    }

    /// macOS does not expose the process CPU time in the same `natural_t`
    /// tick unit as `host_cpu_load_info`; converting getrusage microseconds
    /// would silently mix units. `self_busy = 0` therefore degrades to the
    /// host-wide figure (safe direction: it can only throttle more, never
    /// less). The self-exclusion matters for CPU-saturating batch work,
    /// which is the Windows/Linux indexers' hot path.
    pub fn read_sample() -> Option<CpuSample> {
        let (idle, total) = read_counters()?;
        Some(CpuSample {
            idle,
            total,
            self_busy: 0,
        })
    }

    pub fn cpu_busy_percent(snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        let now = read_counters()?;
        // Record the new sample even when no window exists yet, so the
        // FIRST call seeds the baseline and the second can answer
        // (regression: an early `(*snapshot)?` used to skip the write,
        // leaving the sampler permanently None).
        let prev = snapshot.replace(now);
        busy_from_counters(prev?, now)
    }

    pub fn cpu_busy_excluding_self_percent(snapshot: &mut Option<CpuSample>) -> Option<f32> {
        sample_excluding_self(snapshot, read_sample)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod imp {
    /// No sampler on this platform yet: None keeps callers on the
    /// conservative tier; implementing it here later is additive.
    pub fn cpu_busy_percent(_snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        None
    }

    pub fn cpu_busy_excluding_self_percent(
        _snapshot: &mut Option<super::CpuSample>,
    ) -> Option<f32> {
        None
    }
}

pub use imp::cpu_busy_excluding_self_percent;
pub use imp::cpu_busy_percent;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_proc_stat_aggregates_idle_and_total() {
        let stat = "cpu  100 0 50 800 100 0 0 0 0 0\ncpu0 1 2 3 4 5 6 7 8 9 10\n";
        let (idle, total) = parse_proc_stat_cpu(stat).expect("parses");
        assert_eq!(idle, 800 + 100, "idle + iowait");
        // total = 100+0+50+800+100 (+guest columns are included in the sum)
        assert_eq!(total, 100 + 50 + 800 + 100);
    }

    #[test]
    fn parse_proc_stat_rejects_garbage() {
        assert!(parse_proc_stat_cpu("").is_none());
        assert!(
            parse_proc_stat_cpu("cpu1 1 2 3 4 5").is_none(),
            "not the agg line"
        );
        assert!(
            parse_proc_stat_cpu("cpu 1 2 3").is_none(),
            "too few columns"
        );
        assert!(
            parse_proc_stat_cpu("cpu 1 2 3 4 x").is_none(),
            "non-numeric column"
        );
    }

    #[test]
    fn busy_from_counters_spans_and_backwards() {
        // fully idle window → 0 busy
        assert_eq!(busy_from_counters((0, 100), (100, 200)).unwrap(), 0.0f32);
        // fully busy window → 1.0
        assert_eq!(busy_from_counters((100, 200), (100, 400)).unwrap(), 1.0f32);
        // half busy
        let half = busy_from_counters((100, 200), (200, 400)).unwrap();
        assert!((half - 0.5).abs() < 1e-6);
        // counters went backwards (reboot/replug) → unknown
        assert!(busy_from_counters((100, 400), (100, 200)).is_none());
        // no wall-clock advance → unknown
        assert!(busy_from_counters((100, 400), (100, 400)).is_none());
    }

    #[test]
    fn parse_proc_self_stat_survives_comm_with_spaces_and_parens() {
        // comm = "a b (c)" → the parser must split after the LAST ')'.
        // Fields 3.. with utime=120 (field 14) and stime=80 (field 15).
        let stat = "1234 (a b (c)) S 1 2 3 4 5 6 7 8 9 10 120 80 0 0";
        assert_eq!(parse_proc_self_stat_cpu(stat), Some(200));
        // 1 tick each: boundary minimum
        let minimal = "1 (x) R 0 0 0 0 0 0 0 0 0 0 1 1";
        assert_eq!(parse_proc_self_stat_cpu(minimal), Some(2));
    }

    #[test]
    fn parse_proc_self_stat_rejects_garbage() {
        assert!(parse_proc_self_stat_cpu("").is_none());
        assert!(parse_proc_self_stat_cpu("no-comm-here").is_none());
        assert!(
            parse_proc_self_stat_cpu("1 (x) R 0").is_none(),
            "too few fields"
        );
        assert!(
            parse_proc_self_stat_cpu("1 (x) R 0 0 0 0 0 0 0 0 0 0 nope 80").is_none(),
            "non-numeric utime"
        );
        // u64 overflow in the sum is rejected instead of wrapping
        assert!(
            parse_proc_self_stat_cpu("1 (x) R 0 0 0 0 0 0 0 0 0 0 18446744073709551615 1")
                .is_none()
        );
    }

    #[test]
    fn busy_excluding_self_removes_only_our_own_cpu() {
        // `busy_excluding_self` is delta-based, so the baseline is the origin
        // and the window below carries the counters: 8 cores x 100 ticks =
        // 800 total, 100 idle → 700 host busy. Our process burned 0 → 7/8.
        let base = CpuSample {
            idle: 0,
            total: 0,
            self_busy: 0,
        };
        let idle_window = CpuSample {
            idle: 100,
            total: 800,
            self_busy: 0,
        };
        let busy = busy_excluding_self(base, idle_window).expect("window");
        assert!((busy - 0.875).abs() < 1e-6, "host busy: {busy}");

        // The same window where our own process burned 700 ticks is an
        // idle machine: nothing else was running.
        let own_only = CpuSample {
            idle: 100,
            total: 800,
            self_busy: 700,
        };
        assert_eq!(busy_excluding_self(base, own_only).unwrap(), 0.0);

        // Fully idle machine also reports 0.
        let all_idle = CpuSample {
            idle: 800,
            total: 800,
            self_busy: 0,
        };
        assert_eq!(busy_excluding_self(base, all_idle).unwrap(), 0.0);

        // Fully busy machine with no self work reports 1.0.
        let all_busy = CpuSample {
            idle: 0,
            total: 800,
            self_busy: 0,
        };
        assert_eq!(busy_excluding_self(base, all_busy).unwrap(), 1.0);
    }

    #[test]
    fn busy_excluding_self_saturates_and_rejects_bad_counters() {
        // Origin baseline: the window's counters below ARE the deltas.
        let base = CpuSample {
            idle: 0,
            total: 0,
            self_busy: 0,
        };
        // Self delta exceeds the host busy delta (sampled slightly apart).
        let racy = CpuSample {
            idle: 90,
            total: 100,
            self_busy: 50,
        };
        assert_eq!(busy_excluding_self(base, racy).unwrap(), 0.0);
        // Backwards host counters → unknown.
        assert!(
            busy_excluding_self(
                CpuSample {
                    idle: 100,
                    total: 200,
                    self_busy: 0
                },
                CpuSample {
                    idle: 50,
                    total: 100,
                    self_busy: 0
                }
            )
            .is_none()
        );
        // Backwards self counter (process restart / counter reset) → unknown.
        assert!(
            busy_excluding_self(
                CpuSample {
                    idle: 0,
                    total: 100,
                    self_busy: 500
                },
                CpuSample {
                    idle: 0,
                    total: 200,
                    self_busy: 300
                }
            )
            .is_none()
        );
        // Stalled window → unknown.
        assert!(busy_excluding_self(base, base).is_none());
    }

    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
    #[test]
    fn sample_excluding_self_seeds_the_first_window() {
        let mut snapshot = None;
        assert!(
            sample_excluding_self(&mut snapshot, || Some(CpuSample {
                idle: 0,
                total: 100,
                self_busy: 0
            }))
            .is_none(),
            "first call only seeds"
        );
        assert!(snapshot.is_some());
        assert_eq!(
            sample_excluding_self(&mut snapshot, || Some(CpuSample {
                idle: 100,
                total: 200,
                self_busy: 0
            })),
            Some(0.0),
            "second call answers from the seeded baseline"
        );
        assert!(
            sample_excluding_self(&mut snapshot, || None).is_none(),
            "unreadable counters keep the old baseline and answer unknown"
        );
        assert!(
            snapshot.is_some(),
            "a failed read must not clear the baseline"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_self_stat_readers_are_robust() {
        use std::path::Path;
        // Real /proc/self/stat on this machine.
        let self_busy = super::imp::read_self_busy_from(Path::new("/proc/self/stat"));
        assert!(self_busy.is_some(), "live /proc/self/stat must parse");
        // Missing file is a structured None, never a panic.
        assert!(super::imp::read_self_busy_from(Path::new("/nonexistent-ps-self-stat")).is_none());
    }

    /// Real counters on this machine: first call seeds, second answers with
    /// a fraction inside [0, 1] (AGENTS §5.3 — never mocked).
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn real_excluding_self_counters_answer_after_a_window() {
        let mut snapshot = None;
        assert!(
            cpu_busy_excluding_self_percent(&mut snapshot).is_none(),
            "first call has no prior sample"
        );
        std::thread::sleep(std::time::Duration::from_millis(120));
        let busy = cpu_busy_excluding_self_percent(&mut snapshot)
            .expect("second call reads real counters");
        assert!((0.0..=1.0).contains(&busy), "busy fraction: {busy}");
    }

    /// macos: the real host_statistics funnel (AGENTS §5.3 — exercised on
    /// the real platform, never mocked). No prior sample → None; after a
    /// short window → Some busy fraction inside [0, 1].
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_cpu_busy_percent_real_counters_window() {
        let mut snapshot = None;
        assert!(
            cpu_busy_percent(&mut snapshot).is_none(),
            "first call has no prior sample"
        );
        std::thread::sleep(std::time::Duration::from_millis(120));
        let busy = cpu_busy_percent(&mut snapshot).expect("second call reads real counters");
        assert!((0.0..=1.0).contains(&busy), "busy fraction: {busy}");
        assert!(snapshot.is_some(), "snapshot advanced");
    }

    /// windows: the real `GetSystemTimes` funnel (AGENTS §5.3 — exercised on
    /// the real platform, never mocked). The first call has no window and
    /// must still seed the baseline (the regression the seed comment marks);
    /// the second answers with a fraction inside [0, 1].
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_cpu_busy_percent_real_counters_window() {
        let mut snapshot = None;
        assert!(
            cpu_busy_percent(&mut snapshot).is_none(),
            "first call has no prior sample"
        );
        assert!(
            snapshot.is_some(),
            "the first call must seed the baseline, not drop the sample"
        );
        std::thread::sleep(std::time::Duration::from_millis(120));
        let busy = cpu_busy_percent(&mut snapshot).expect("second call reads real counters");
        assert!((0.0..=1.0).contains(&busy), "busy fraction: {busy}");
    }

    /// windows: the two FFI decision halves, including the answers a live
    /// host cannot produce on demand (AGENTS §25: below / at / above).
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_counter_converters_answer_without_the_syscall() {
        assert_eq!(
            super::imp::counters_from_ticks(true, 800, 100, 100),
            Some((800, 200)),
            "kernel already includes idle, so the total is kernel + user"
        );
        assert_eq!(
            super::imp::counters_from_ticks(false, 800, 100, 100),
            None,
            "a refused GetSystemTimes is None, never a zero window"
        );
        assert_eq!(
            super::imp::counters_from_ticks(true, 0, u64::MAX, 1),
            Some((0, u64::MAX)),
            "a corrupt pair saturates, it never wraps"
        );
        assert_eq!(super::imp::self_busy_from_ticks(true, 60, 40), Some(100));
        assert_eq!(
            super::imp::self_busy_from_ticks(false, 60, 40),
            None,
            "a refused GetProcessTimes degrades to the host-wide figure"
        );
        assert_eq!(
            super::imp::self_busy_from_ticks(true, u64::MAX, 1),
            None,
            "an overflowing counter pair is rejected, not wrapped"
        );
    }
}
