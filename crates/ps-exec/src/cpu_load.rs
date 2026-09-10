//! System CPU busy sampling for the OCR thread-tier throttle
//! (ADR-MODEL-002: idle=4 threads, busy yields 2, heavy yields 1).
//!
//! Contract: `cpu_busy_percent(snapshot)` returns the busy fraction of ALL
//! cores since the *previous call of the same snapshot variable*
//! (caller-owned state, no global), `None` when there is no previous
//! sample yet or the OS counters cannot be read/parsed. Per-photo sampling
//! naturally spaces the window (~0.3-1s); a photo's OCR picks its tier at
//! start and never re-tier mid-photo.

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

#[cfg(target_os = "linux")]
mod imp {
    use super::{busy_from_counters, parse_proc_stat_cpu};

    /// Reads /proc/stat's aggregated cpu line; None on IO failure.
    pub fn read_counters() -> Option<(u64, u64)> {
        let text = std::fs::read_to_string("/proc/stat").ok()?;
        parse_proc_stat_cpu(&text)
    }

    pub fn cpu_busy_percent(snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        let now = read_counters()?;
        let prev = (*snapshot)?;
        *snapshot = Some(now);
        busy_from_counters(prev, now)
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::busy_from_counters;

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
        if ok == 0 {
            return None;
        }
        let ticks = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        Some((ticks(idle), ticks(kernel).saturating_add(ticks(user))))
    }

    pub fn cpu_busy_percent(snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        let now = read_counters()?;
        let prev = (*snapshot)?;
        *snapshot = Some(now);
        busy_from_counters(prev, now)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod imp {
    /// No sampler on this platform yet (mac pending): None keeps callers on
    /// the conservative tier; implementing it here later is additive.
    pub fn cpu_busy_percent(_snapshot: &mut Option<(u64, u64)>) -> Option<f32> {
        None
    }
}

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
}
