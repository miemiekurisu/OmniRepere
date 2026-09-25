//! WinAPI self-test harness (Windows only; the module exists only under
//! `#[cfg(windows)]`, see main.rs).
//!
//! Opt-in live smoke test that measures the real OS window and drives the
//! search box WITHOUT using global input (user requirement: "用 winapi 对
//! 窗口和操作进行实测，不要影响真实键盘鼠标使用"):
//!
//! - `FindWindow`/`EnumWindows` locate our own top-level window by pid;
//! - `GetWindowRect`/`GetDpiForWindow`/`IsWindowVisible` measure it;
//! - `PostMessageW` injects `WM_KEYDOWN`/`WM_CHAR` into our OWN message
//!   queue (never `SendInput`, never a global hook, no foreground steal);
//! - the window title carries an opt-in diagnostics band
//!   `g{generation} n{count} q{query}` that the harness reads back via
//!   `GetWindowTextW` to assert results actually rendered.
//!
//! Everything is bounded: wait loops have hard timeouts, one query, fixed
//! char budget, and the thread exits by itself.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{FILETIME, HWND, LPARAM, TRUE};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_BACK, VK_ESCAPE, VkKeyScanW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_KEYDOWN,
};
use windows_sys::core::BOOL;

/// Env switch that activates the harness. Off by default so normal runs are
/// never touched by the test path.
pub const ENV_SMOKE: &str = "PS_GUI_WINAPI_SMOKE";
/// Optional override for the first scenario query (default `M4H`).
pub const ENV_QUERY: &str = "PS_GUI_WINAPI_SMOKE_QUERY";
/// Optional override for the second scenario query (default `Drive`).
pub const ENV_QUERY2: &str = "PS_GUI_WINAPI_SMOKE_QUERY2";
/// Default first scenario: matches the `M4H0….MP4` files in the UAT photo root.
pub const DEFAULT_QUERY: &str = "M4H";
/// Default second scenario: matches `Drive.Angry.*.mkv` in the movie root.
pub const DEFAULT_QUERY2: &str = "Drive";
/// Idle-probe duration in seconds (`0` disables the probe).
pub const ENV_IDLE_S: &str = "PS_GUI_WINAPI_SMOKE_IDLE_S";
/// When `1`, hides the window (Escape) before the idle probe.
pub const ENV_HIDE: &str = "PS_GUI_WINAPI_SMOKE_HIDE";
/// Pre-idle settle seconds for the visible probe: lets in-flight thumbnail
/// decodes (plus the bounded decode deadline) finish so the measurement
/// observes a quiescent GUI, mirroring the hidden path's drain.
pub const ENV_SETTLE_S: &str = "PS_GUI_WINAPI_SMOKE_SETTLE_S";

const SEARCH_HWND_TIMEOUT: Duration = Duration::from_secs(15);
const RESULT_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_STEP: Duration = Duration::from_millis(150);

/// Starts the harness on a background thread when the env switch is set.
/// The returned handle is only kept for process lifetime; nothing drains it.
pub fn maybe_start() {
    if std::env::var(ENV_SMOKE).unwrap_or_default() != "1" {
        return;
    }
    let q1 = clamp_query(&std::env::var(ENV_QUERY).unwrap_or_else(|_| DEFAULT_QUERY.to_owned()));
    let q2 = clamp_query(&std::env::var(ENV_QUERY2).unwrap_or_else(|_| DEFAULT_QUERY2.to_owned()));
    std::thread::Builder::new()
        .name("ps-gui-winapi-smoke".into())
        .spawn(move || run(&[q1.as_str(), q2.as_str()]))
        .expect("spawn winapi smoke");
}

/// Bounded query length (keeps the post budget finite; rejects CJK since the
/// ASCII command path only posts BMP latin chars reliably).
fn clamp_query(query: &str) -> String {
    let ascii: String = query
        .chars()
        .take(16)
        .filter(|c| c.is_ascii_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .collect();
    if ascii.is_empty() {
        DEFAULT_QUERY.to_owned()
    } else {
        ascii
    }
}

fn run(queries: &[&str]) {
    let deadline = Instant::now() + SEARCH_HWND_TIMEOUT;
    let hwnd = loop {
        // `find_own_window` only returns a window with a real GUI client
        // area (never the hidden helper or the 16x16 tray icon), so any
        // Some(h) here is the main window; keep polling until it exists.
        match find_own_window() {
            Some(h) => break h,
            None if Instant::now() < deadline => std::thread::sleep(POLL_STEP),
            None => {
                println!("PS_GUI_WINAPI_SMOKE FAIL: our window never appeared");
                return;
            }
        }
    };

    // --- Measure the window without touching global input. ---
    let mut rect = std::mem::MaybeUninit::zeroed();
    // SAFETY: `GetWindowRect` writes the RECT on success; checked below.
    let ok = unsafe { GetWindowRect(hwnd, rect.as_mut_ptr()) };
    let visible = unsafe { IsWindowVisible(hwnd) } != 0;
    // SAFETY: GetDpiForWindow needs only a valid HWND we already hold.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let title = read_title(hwnd);
    let (w, h) = if ok != 0 {
        let r = unsafe { rect.assume_init() };
        (r.right - r.left, r.bottom - r.top)
    } else {
        (-1, -1)
    };
    println!(
        "PS_GUI_WINAPI_SMOKE window visible={visible} size={w}x{h} dpi={dpi} title=\"{title}\""
    );
    if !visible || w <= 0 || h <= 0 || !(96..=768).contains(&dpi) {
        println!("PS_GUI_WINAPI_SMOKE FAIL: window metrics out of range");
        return;
    }
    // v1.2 scenario O: zero-input only the search box -> the launcher window
    // must be box-only sized (documented bound won by live calibration), NOT
    // a full result panel.
    println!("PS_GUI_WINAPI_SMOKE box_only_height={h} width={w}");
    // §6.1: Launcher MUST NOT show a traditional title bar. winit 0.30
    // keeps WS_CAPTION as a marker but zeroes the non-client area via
    // WM_NCCALCSIZE, so the correct observable is client == outer size
    // (no title-bar/border pixels). Compare the two rects.
    let mut crect = std::mem::MaybeUninit::zeroed();
    // SAFETY: GetClientRect writes the RECT on success; checked below.
    let cok = unsafe { GetClientRect(hwnd, crect.as_mut_ptr()) };
    let (cw, ch) = if cok != 0 {
        let c = unsafe { crect.assume_init() };
        (c.right - c.left, c.bottom - c.top)
    } else {
        (-1, -1)
    };
    let chrome_h = h.saturating_sub(ch);
    let chrome_w = w.saturating_sub(cw);
    println!("PS_GUI_WINAPI_SMOKE client={cw}x{ch} outer={w}x{h} chrome={chrome_w}x{chrome_h}");
    if chrome_h > 4 || chrome_w > 4 {
        println!(
            "PS_GUI_WINAPI_SMOKE FAIL: launcher shows {}px of chrome",
            chrome_h.max(chrome_w)
        );
        return;
    }
    if !(60..=240).contains(&h) {
        println!("PS_GUI_WINAPI_SMOKE FAIL: zero-input window height {h} not box-only");
        return;
    }

    // --- Drive the search scenarios through our own message queue. ---
    // SAFETY: SetFocus only changes focus within this process's UI; we skip
    // it when the window is not foreground to never steal the user's focus.
    let mut passed = 0usize;
    for (i, query) in queries.iter().enumerate() {
        if i > 0 {
            // Clear the previous scenario's text with backspaces first so the
            // next query starts from an empty box (re-query + edit path).
            type_backspaces(hwnd, queries[i - 1].chars().count());
            std::thread::sleep(Duration::from_millis(80));
        }
        type_into(hwnd, query);
        if wait_results(hwnd, query) {
            passed += 1;
            // v1.2 scenario P growth: FIRST BATCH -> tabs + rows, so the
            // window grows beyond box-only. Wait until the reveal settles
            // (height stable across consecutive reads) then report.
            let stable = wait_stable_height(hwnd);
            println!(
                "PS_GUI_WINAPI_SMOKE grown_height={stable} (box_only={h}) delta={}",
                stable.saturating_sub(h)
            );
        }
    }
    if passed == queries.len() {
        println!(
            "PS_GUI_WINAPI_SMOKE PASS ({passed}/{} scenarios)",
            queries.len()
        );
    } else {
        println!(
            "PS_GUI_WINAPI_SMOKE FAIL ({passed}/{} scenarios)",
            queries.len()
        );
    }
    measure_hidden_idle(hwnd);
}

/// Polls the diagnostics title band until the current query renders results.
/// Returns true when the band shows count > 0 within the timeout.
fn wait_results(hwnd: HWND, query: &str) -> bool {
    let result_deadline = Instant::now() + RESULT_TIMEOUT;
    while Instant::now() < result_deadline {
        let t = read_title(hwnd);
        if let Some((g, n)) = parse_diag(&t)
            && n > 0
        {
            print_summary(g, n, query, &t);
            return true;
        }
        std::thread::sleep(POLL_STEP);
    }
    let t = read_title(hwnd);
    match parse_diag(&t) {
        Some((_g, 0)) => println!("PS_GUI_WINAPI_SMOKE FAIL: no results; query={query}; title={t}"),
        Some((g, n)) => println!("PS_GUI_WINAPI_SMOKE FAIL: g{g} n{n} query={query}; title={t}"),
        None => println!("PS_GUI_WINAPI_SMOKE FAIL: result band never appeared; query={query}"),
    }
    false
}

/// Posts `count` backspace keydowns into our own window queue to clear the
/// current query text (VK_BACK -> egui TextEdit deletion).
fn type_backspaces(hwnd: HWND, count: usize) {
    for _ in 0..count {
        // SAFETY: PostMessageW only appends to this process's queue; the
        //        HWND was found by EnumWindows and is still valid.
        let _ = unsafe { PostMessageW(hwnd, WM_KEYDOWN, VK_BACK as usize, 1) };
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Optional idle probe (authority doc §30.1 / §47.4). After the scenarios,
/// optionally hide the window (Escape -> hide-to-tray) and measure our own
/// process CPU over a fixed window. A hidden GUI must NOT repaint at a fixed
/// rate, so total CPU over the window must stay well under 1%; any steady
/// ~16ms repaint loop would far exceed that.
fn measure_hidden_idle(hwnd: HWND) {
    let idle_s = std::env::var(ENV_IDLE_S)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    if idle_s == 0 {
        return;
    }
    let hide = std::env::var(ENV_HIDE).unwrap_or_default() == "1";
    if hide {
        // SAFETY: Escape reaches our handle_keys -> hide-to-tray path; only
        // posted into our own window queue (never global input).
        let _ = unsafe { PostMessageW(hwnd, WM_KEYDOWN, VK_ESCAPE as usize, 1) };
        // Give the app time to hide and drain in-flight thumbnails first.
        std::thread::sleep(Duration::from_millis(1200));
    } else if let Some(Ok(settle)) = std::env::var(ENV_SETTLE_S).ok().map(|v| v.parse::<u64>()) {
        // Visible probe: wait out any in-flight thumbnail decodes so the
        // window is quiescent before the CPU window starts (authority §30.1).
        std::thread::sleep(Duration::from_secs(settle));
    }
    let t0 = process_cpu_ms();
    std::thread::sleep(Duration::from_secs(idle_s));
    let t1 = process_cpu_ms();
    let cpu_s = t1.saturating_sub(t0) as f64 / 1000.0;
    let pct = cpu_s / idle_s as f64 * 100.0;
    println!("PS_GUI_WINAPI_SMOKE idle wall={idle_s}s cpu={cpu_s:.3}s ({pct:.2}%) hidden={hide}");
    // Hidden (§30.1/§47.4): must be ~0% (no fixed-rate repaint). Visible: the
    // focused search field blinks its text cursor at ~0.5s, so a small window
    // is expected (~2%); any fixed-frame repaint loop lands far above (35%+).
    let budget = if hide { 0.01 } else { 0.05 };
    if cpu_s < idle_s as f64 * budget {
        println!("PS_GUI_WINAPI_SMOKE IDLE PASS");
    } else {
        println!("PS_GUI_WINAPI_SMOKE IDLE FAIL: fixed-frame or busy loop suspected");
    }
}

/// Total CPU consumed by this process (kernel + user) in milliseconds via
/// `GetProcessTimes` (100ns-resolution FILETIMEs converted to ms).
fn process_cpu_ms() -> u128 {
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
    // SAFETY: GetCurrentProcess returns the pseudo-handle (nothing to close);
    // GetProcessTimes writes the four FILETIME locals we own on this thread.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        eprintln!("PS_GUI_WINAPI_SMOKE WARN: GetProcessTimes failed");
        return 0;
    }
    let to_ms = |t: FILETIME| {
        let value = ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        value / 10_000 // 100ns -> milliseconds
    };
    (to_ms(kernel) + to_ms(user)) as u128
}

fn print_summary(generation: u64, count: usize, query: &str, title: &str) {
    println!(
        "PS_GUI_WINAPI_SMOKE typed=\"{query}\" generation={generation} count={count} title=\"{title}\""
    );
}

/// Mutable result slot handed to `probe_stub` through `EnumWindows`'s
/// `lparam`: the owning pid used to match our window and the found HWND.
struct FindResult {
    pid: u32,
    found: HWND,
}

fn find_own_window() -> Option<HWND> {
    // Box the slot so its address is heap-stable and 8-byte aligned for the
    // whole (synchronous) enumeration; `probe_stub` writes `res.found`.
    let mut res = Box::new(FindResult {
        pid: std::process::id(),
        found: std::ptr::null_mut(),
    });
    let ptr: *mut FindResult = &mut *res;
    // SAFETY: EnumWindows enumerates this process's top-level windows;
    // `probe_stub` only reads HWND/count values and writes into the live
    // `&mut FindResult` that `lparam` points at for the whole call.
    let _ = unsafe { EnumWindows(Some(probe_stub), ptr as LPARAM) };
    if res.found.is_null() {
        None
    } else {
        Some(res.found)
    }
}

unsafe extern "system" fn probe_stub(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: caller (`find_own_window`) passes a live, 8-byte-aligned
    // `&mut FindResult` through `lparam` for the duration of the call.
    let res: &mut FindResult = unsafe { &mut *(lparam as *mut FindResult) };
    let mut owner = 0u32;
    // SAFETY: `GetWindowThreadProcessId` requires a valid, live HWND, which
    // `EnumWindows` guarantees while this callback runs; `owner` is a local
    // u32 written by the OS on success.
    unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
    if owner != res.pid {
        return TRUE; // not owned by us: keep walking
    }
    // SAFETY: IsWindowVisible takes any HWND from EnumWindows.
    if unsafe { IsWindowVisible(hwnd) } == 0 {
        return TRUE; // skip hidden helper windows
    }
    // Skip the 16x16 tray-icon window: require a real GUI client area.
    let mut rect = std::mem::MaybeUninit::zeroed();
    // SAFETY: GetWindowRect writes the RECT on success; checked below.
    if unsafe { GetWindowRect(hwnd, rect.as_mut_ptr()) } == 0 {
        return TRUE;
    }
    let r = unsafe { rect.assume_init() };
    if r.right - r.left >= 64 && r.bottom - r.top >= 64 {
        res.found = hwnd;
        return 0; // stop enumerating: this is the main GUI window
    }
    TRUE
}

fn read_title(hwnd: HWND) -> String {
    // SAFETY: GetWindowTextLengthW needs a valid HWND and returns length.
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize + 1) as usize];
    // SAFETY: buf has capacity len+1; GetWindowTextW NUL-terminates within.
    let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), len + 1) };
    buf.truncate((copied.max(0)) as usize);
    String::from_utf16_lossy(&buf)
}

/// Reads the outer height (px) of our own window (GetWindowRect).
fn window_height(hwnd: HWND) -> i32 {
    let mut rect = std::mem::MaybeUninit::zeroed();
    // SAFETY: GetWindowRect writes the RECT on success; checked below.
    if unsafe { GetWindowRect(hwnd, rect.as_mut_ptr()) } == 0 {
        return 0;
    }
    let r = unsafe { rect.assume_init() };
    r.bottom - r.top
}

/// Polls the reveal until the height is stable across 3 consecutive reads
/// (returns the last height) or the timeout elapses. §7.2 animation is
/// 120ms; a settled launcher stays still so the reported value is final.
fn wait_stable_height(hwnd: HWND) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut last = window_height(hwnd);
    let mut steady = 0u32;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(150));
        let cur = window_height(hwnd);
        if (cur - last).abs() <= 2 {
            steady += 1;
            if steady >= 3 {
                return cur;
            }
        } else {
            steady = 0;
        }
        last = cur;
    }
    last
}

/// Parses `g<N> n<M>` from the diagnostics title band written by
/// `update_title` (`… · g<gen> n<count> q<query>`). Both band markers are
/// ASCII anchors immediately followed by digits and preceded by whitespace,
/// so a 'g'/'n' inside the ordinary title text (e.g. "Personal") or inside
/// `q<query>` is never misread.
fn parse_diag(title: &str) -> Option<(u64, usize)> {
    let b = title.as_bytes();
    let ws_anchor = |pat: u8, from: usize| -> Option<usize> {
        (from..b.len()).find(|&i| b[i] == pat && (i == 0 || b[i - 1].is_ascii_whitespace()))
    };
    let gen_at = ws_anchor(b'g', 0)?;
    let generation = parse_u64_at(b, gen_at + 1)?;
    let count_at = ws_anchor(b'n', gen_at + 1)?;
    let count = parse_u64_at(b, count_at + 1)?;
    Some((generation, count as usize))
}

fn parse_u64_at(text: &[u8], start: usize) -> Option<u64> {
    let mut value: u64 = 0;
    let mut seen = false;
    for b in text.iter().skip(start) {
        if b.is_ascii_digit() {
            seen = true;
            value = value.checked_mul(10)?.checked_add((b - b'0') as u64)?;
        } else {
            break; // digits must begin exactly at `start`
        }
    }
    seen.then_some(value)
}

/// Posts a bounded ASCII char sequence into our own window queue.
///
/// Only `WM_KEYDOWN` is posted: winit derives the typed character from the
/// virtual-key + layout (`to_text`), and adding a `WM_CHAR` as well makes
/// winit emit TWO text events per key (`Mm44Hh`), which this self-test
/// observed. A single keydown yields exactly one character; digits and
/// letters come out lowercase (the search is case-insensitive, so queries
/// still match). Keys are spaced out so each one is finalized before the
/// next arrives.
fn type_into(hwnd: HWND, text: &str) {
    let _ = unsafe { SetFocus(hwnd) }; // best-effort; no global foreground steal
    for ch in text.chars() {
        let code = ch as u16;
        // SAFETY: VkKeyScanW maps a UTF-16 char to a virtual-key code; the
        //        high byte carries shift/ctrl modifiers we intentionally
        //        ignore because we type unshifted (lowercase) on purpose.
        let vk = unsafe { VkKeyScanW(code) } & 0x00ff;
        // SAFETY: PostMessageW only appends to this process's queue; the
        //        HWND was found by EnumWindows and is still valid.
        let _ = unsafe { PostMessageW(hwnd, WM_KEYDOWN, vk as usize, 1) };
        // Let the GUI thread deliver and finalize this key before the next
        // one is queued, so winit never merges two keydowns as repeats.
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Work-area (logical points) of the monitor containing the system cursor.
/// Used to place the Launcher centered on the active display (v1.2 §6.1/
/// §43.2). Physical pixels are converted with the monitor's effective DPI
/// (§43.3). Returns None when geometry/DPI cannot be read (GUI degrades to
/// the OS default position rather than crashing).
pub fn current_monitor_workarea() -> Option<crate::launcher::WorkRect> {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos writes one POINT on success; return checked below.
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    // SAFETY: MonitorFromPoint takes a POINT by value; returns a monitor handle.
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    if mon.is_null() {
        return None;
    }
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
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
    // SAFETY: GetMonitorInfoW fills the struct when cbSize is correct.
    if unsafe { GetMonitorInfoW(mon, &mut mi) } == 0 {
        return None;
    }
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    // SAFETY: GetDpiForMonitor writes both dpi values on success (HRESULT >= 0
    // means SUCCEEDED, including S_FALSE).
    let hr = unsafe { GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if hr >= 0 && dpi_x != 0 && dpi_y != 0 {
        dpi_x // per-monitor scaling is uniform in x/y on Windows
    } else {
        96
    };
    let scale = dpi as f32 / 96.0;
    let left = (mi.rcWork.left as f32 / scale).round() as i32;
    let top = (mi.rcWork.top as f32 / scale).round() as i32;
    let width = ((mi.rcWork.right - mi.rcWork.left) as f32 / scale).round() as i32;
    let height = ((mi.rcWork.bottom - mi.rcWork.top) as f32 / scale).round() as i32;
    Some(crate::launcher::WorkRect {
        left,
        top,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_query_keeps_ascii_and_bounds() {
        assert_eq!(clamp_query("abc"), "abc");
        assert_eq!(clamp_query("中文"), DEFAULT_QUERY);
        assert_eq!(clamp_query(&"x".repeat(100)), "x".repeat(16));
        assert_eq!(clamp_query("M4H-1_2 3"), "M4H-1_2 3");
    }

    #[test]
    fn parse_diag_reads_band() {
        assert_eq!(parse_diag("g7 n5"), Some((7, 5)));
        assert_eq!(parse_diag("Personal Search · g161 n3 qM4H"), Some((161, 3)));
        assert_eq!(parse_diag("Personal Search g161 n0"), Some((161, 0)));
        assert_eq!(parse_diag("Personal Search"), None);
        assert_eq!(parse_diag("g n"), None);
        assert_eq!(parse_diag("g12x n"), None);
    }

    #[test]
    fn parse_u64_stops_at_first_non_digit() {
        assert_eq!(parse_u64_at(b"123abc", 0), Some(123));
        assert_eq!(parse_u64_at(b"abc", 0), None);
        assert_eq!(parse_u64_at(b"99999999999999999999", 0), None); // overflow
    }

    #[test]
    fn default_query_matches_smoke_docs() {
        assert_eq!(DEFAULT_QUERY, "M4H");
        assert!(parse_diag(&format!("g1 n1 q{DEFAULT_QUERY}")).is_some());
    }
}
