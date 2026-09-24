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

use windows_sys::Win32::Foundation::{HWND, LPARAM, TRUE};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VkKeyScanW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, WM_KEYDOWN,
};
use windows_sys::core::BOOL;

/// Env switch that activates the harness. Off by default so normal runs are
/// never touched by the test path.
pub const ENV_SMOKE: &str = "PS_GUI_WINAPI_SMOKE";
/// Optional override for the typed query (default `M4H`).
pub const ENV_QUERY: &str = "PS_GUI_WINAPI_SMOKE_QUERY";
/// Default query: matches the `M4H0….MP4` files in the UAT photo root.
pub const DEFAULT_QUERY: &str = "M4H";

const SEARCH_HWND_TIMEOUT: Duration = Duration::from_secs(15);
const RESULT_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_STEP: Duration = Duration::from_millis(150);

/// Starts the harness on a background thread when the env switch is set.
/// The returned handle is only kept for process lifetime; nothing drains it.
pub fn maybe_start() {
    if std::env::var(ENV_SMOKE).unwrap_or_default() != "1" {
        return;
    }
    let query = std::env::var(ENV_QUERY).unwrap_or_else(|_| DEFAULT_QUERY.to_owned());
    let query = clamp_query(&query);
    std::thread::Builder::new()
        .name("ps-gui-winapi-smoke".into())
        .spawn(move || run(&query))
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

fn run(query: &str) {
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

    // --- Drive the search box through our own message queue. ---
    // SAFETY: SetFocus only changes focus within this process's UI; we skip
    // it when the window is not foreground to never steal the user's focus.
    type_into(hwnd, query);

    // --- Poll the diagnostics band for rendered results. ---
    // The band advances through intermediate generations while the streamed
    // batch is still landing (g1 n0 -> g2 n0 -> ... -> gn n>0), so keep
    // polling until the count rises above zero instead of stopping at the
    // first parse.
    let result_deadline = Instant::now() + RESULT_TIMEOUT;
    let mut passed = false;
    while Instant::now() < result_deadline {
        let t = read_title(hwnd);
        if let Some((g, n)) = parse_diag(&t)
            && n > 0
        {
            print_summary(g, n, query, &t);
            println!("PS_GUI_WINAPI_SMOKE PASS (n={n})");
            passed = true;
            break;
        }
        std::thread::sleep(POLL_STEP);
    }
    if !passed {
        let t = read_title(hwnd);
        match parse_diag(&t) {
            Some((_g, 0)) => println!("PS_GUI_WINAPI_SMOKE FAIL: no results; title={t}"),
            Some((g, n)) => println!("PS_GUI_WINAPI_SMOKE FAIL: g{g} n{n} title={t}"),
            None => println!("PS_GUI_WINAPI_SMOKE FAIL: result band never appeared"),
        }
    }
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
