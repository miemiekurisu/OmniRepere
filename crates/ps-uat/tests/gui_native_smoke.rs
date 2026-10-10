#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, GetSystemMetrics, IsWindowVisible, PostMessageW, SC_CLOSE,
    SM_CXSCREEN, SM_CYSCREEN, SetCursorPos, WM_SYSCOMMAND,
};

const ENV_RUN: &str = "PS_GUI_NATIVE_SMOKE";
const ENV_GUI_BIN: &str = "PS_GUI_NATIVE_BIN";
const WAIT_BUDGET: Duration = Duration::from_secs(30);
const APP_SMOKE_AUX_OPEN: u32 = 0x8000 + 39;
const APP_SMOKE_QUIT: u32 = 0x8000 + 37;
const APP_SMOKE_HOTKEY: u32 = 0x8000 + 40;
const APP_SMOKE_AUX_CLICK: u32 = 0x8000 + 41;
const MAIN_TITLE: &str = "OmniRepere Quick Search";
const FILTER_TITLE: &str = "更多筛选";

struct ChildGuard(Child);

struct CursorGuard {
    original: POINT,
    valid: bool,
}

impl Drop for CursorGuard {
    fn drop(&mut self) {
        if self.valid {
            unsafe { SetCursorPos(self.original.x, self.original.y) };
        }
    }
}

impl CursorGuard {
    fn move_to_monitor_center(point: POINT) -> Self {
        let mut original = POINT { x: 0, y: 0 };
        let valid = unsafe { GetCursorPos(&mut original) } != 0;
        let valid = valid && unsafe { SetCursorPos(point.x, point.y) } != 0;
        Self { original, valid }
    }
}

fn set_cursor_center(point: POINT) {
    assert_ne!(
        unsafe { SetCursorPos(point.x, point.y) },
        0,
        "could not move test cursor to monitor center"
    );
}

fn monitor_center(rect: RECT) -> POINT {
    POINT {
        x: rect.left + (rect.right - rect.left) / 2,
        y: rect.top + (rect.bottom - rect.top) / 2,
    }
}

fn monitor_centers() -> Vec<POINT> {
    let mut centers = Vec::new();
    unsafe extern "system" fn collect_monitor(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        data: isize,
    ) -> i32 {
        let centers = data as *mut Vec<POINT>;
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
            ..MONITORINFO::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 && !centers.is_null() {
            unsafe {
                (*centers).push(monitor_center(info.rcMonitor));
            }
        }
        1
    }
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect_monitor),
            (&mut centers) as *mut Vec<POINT> as isize,
        );
    }
    if centers.is_empty() {
        centers.push(POINT {
            x: unsafe { GetSystemMetrics(SM_CXSCREEN) } / 2,
            y: unsafe { GetSystemMetrics(SM_CYSCREEN) } / 2,
        });
    }
    centers
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn native_exe() -> PathBuf {
    if let Some(dir) = std::env::var_os(ENV_GUI_BIN) {
        return PathBuf::from(dir).join("ps-gui-native.exe");
    }
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(dir).join("release"));
    }
    candidates.push(repo.join("target/release"));
    candidates.push(repo.join("_tmp/target/release"));
    candidates
        .into_iter()
        .map(|dir| dir.join("ps-gui-native.exe"))
        .find(|path| path.exists())
        .unwrap_or_else(|| repo.join("_tmp/target/release/ps-gui-native.exe"))
}

fn smoke_root() -> PathBuf {
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../_tmp/tests/ps-uat/gui-native-smoke")
        .join(id.to_string())
}

fn read_smoke(path: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value.get("phase")?.as_u64()?;
    Some(value)
}

fn status(value: &serde_json::Value, key: &str) -> bool {
    value.get(key).and_then(serde_json::Value::as_bool) == Some(true)
}

fn phase_at_least(value: &serde_json::Value, phase: u64) -> bool {
    value
        .get("phase")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|observed| observed >= phase)
}

fn only_aux_visible(value: &serde_json::Value, visible: usize) -> bool {
    (0..5).all(|index| status(value, &format!("aux_{index}_visible")) == (index == visible))
}

fn assert_window_centered_diagnostics(
    diagnostics: &serde_json::Map<String, serde_json::Value>,
    context: &str,
) {
    let rect = diagnostics
        .get("window_rect")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| panic!("{context}: window rect missing"));
    let monitor = diagnostics
        .get("monitor_rect")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| panic!("{context}: monitor rect missing"));
    let cursor_monitor = diagnostics
        .get("cursor_monitor_rect")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| panic!("{context}: cursor monitor rect missing"));
    let rect_value = |rect: &serde_json::Map<String, serde_json::Value>, key: &str| {
        rect.get(key)
            .and_then(serde_json::Value::as_i64)
            .unwrap_or_else(|| panic!("rect {key} missing"))
    };
    let window_left = rect_value(rect, "left");
    let window_top = rect_value(rect, "top");
    let window_width = rect_value(rect, "right") - window_left;
    let window_height = rect_value(rect, "bottom") - window_top;
    let monitor_left = rect_value(monitor, "left");
    let monitor_top = rect_value(monitor, "top");
    let monitor_width = rect_value(monitor, "right") - monitor_left;
    let monitor_height = rect_value(monitor, "bottom") - monitor_top;
    assert_eq!(
        monitor_left,
        rect_value(cursor_monitor, "left"),
        "{context}: search window monitor differed from cursor monitor"
    );
    assert_eq!(
        monitor_top,
        rect_value(cursor_monitor, "top"),
        "{context}: search window monitor differed from cursor monitor"
    );
    assert_eq!(
        monitor_width,
        rect_value(cursor_monitor, "right") - rect_value(cursor_monitor, "left"),
        "{context}: search window monitor differed from cursor monitor"
    );
    assert_eq!(
        monitor_height,
        rect_value(cursor_monitor, "bottom") - rect_value(cursor_monitor, "top"),
        "{context}: search window monitor differed from cursor monitor"
    );
    assert_eq!(
        window_left,
        monitor_left + (monitor_width - window_width) / 2,
        "{context}: search window was not horizontally centered on cursor monitor"
    );
    assert_eq!(
        window_top,
        monitor_top + (monitor_height - window_height) / 2,
        "{context}: search window was not vertically centered on cursor monitor"
    );
}

fn assert_window_centered(value: &serde_json::Value, key: &str) {
    let diagnostics = value
        .get(key)
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| panic!("{key}: search window geometry diagnostics missing"));
    assert_window_centered_diagnostics(diagnostics, key);
}

fn assert_window_centered_on_every_monitor(
    value: &serde_json::Value,
    key_prefix: &str,
    expected_monitor_count: usize,
) {
    let mut seen_monitor_rects = Vec::new();
    for (key, entry) in value.as_object().expect("smoke result was not an object") {
        if !key.starts_with(key_prefix) {
            continue;
        }
        let Some(diagnostics) = entry.as_object() else {
            panic!("{key}: expected search window diagnostics");
        };
        assert_window_centered_diagnostics(diagnostics, key);
        let monitor_rect = diagnostics
            .get("monitor_rect")
            .expect("monitor rect missing");
        assert!(
            !seen_monitor_rects.contains(monitor_rect),
            "{key}: duplicate monitor diagnostics for {monitor_rect}"
        );
        seen_monitor_rects.push(monitor_rect.clone());
    }
    assert_eq!(
        seen_monitor_rects.len(),
        expected_monitor_count,
        "smoke did not prove centering on every monitor"
    );
}

fn find_window(title: &str) -> HWND {
    let encoded: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { FindWindowW(std::ptr::null(), encoded.as_ptr()) }
}

#[test]
fn native_process_smoke_passes_panels_hotkey_toggle_and_quit() {
    if std::env::var(ENV_RUN).as_deref() != Ok("1") {
        return;
    }
    let binary = native_exe();
    assert!(
        binary.exists(),
        "native GUI release binary missing: {}",
        binary.display()
    );
    let root = smoke_root();
    std::fs::create_dir_all(&root).expect("create native smoke root");
    let config = root.join("config.toml");
    let settings = root.join("gui-settings.toml");
    let status_path = root.join("smoke.json");
    let data_dir = root.join("data");
    std::fs::create_dir_all(&data_dir).expect("create smoke data dir");
    let monitor_centers = monitor_centers();
    let hotkey_toggle_count = monitor_centers.len().max(1) * 2;
    let mut monitor_center_index = 0_usize;
    let first_monitor_center = monitor_centers
        .first()
        .copied()
        .unwrap_or(POINT { x: 0, y: 0 });
    let _cursor_guard = CursorGuard::move_to_monitor_center(first_monitor_center);
    std::fs::write(
        &config,
        format!(
            "[data]\ndata_dir = \"{}\"\n\n[ipc]\nendpoint_name = \"personal-queryd-native-smoke\"\n",
            data_dir.display().to_string().replace('\\', "/"),
        ),
    )
    .expect("write smoke config");
    std::fs::write(
        &settings,
        "hotkey = \"ctrl+alt+9\"\nonboarding_completed = true\nstartup = false\n",
    )
    .expect("write smoke settings");

    let child = Command::new(&binary)
        .arg(&config)
        .env("PS_GUI_NATIVE_SMOKE", &status_path)
        .env("PS_GUI_NATIVE_SMOKE_SETTINGS", &settings)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn native GUI smoke process");
    let mut child = ChildGuard(child);

    let started = Instant::now();
    let mut aux_seen = [false; 5];
    let mut aux_index = 0_usize;
    let mut aux_open_sent = false;
    let mut aux_closing = false;
    let mut filter_reopened = false;
    let mut aux_close_sent = false;
    let mut aux_closed = false;
    let mut hotkey_sent = 0_usize;
    let mut quit_sent = false;
    let mut observed = None;
    while started.elapsed() < WAIT_BUDGET {
        if let Ok(Some(exit_status)) = child
            .0
            .try_wait()
            .map_err(|_| std::io::Error::other("smoke process wait failed"))
        {
            panic!("native GUI smoke exited early: {exit_status:?}");
        }
        if let Some(value) = read_smoke(&status_path) {
            if status(&value, "exit_requested") {
                observed = Some(value);
                break;
            }
            observed = Some(value);
        }
        let Some(value) = observed.as_ref() else {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        if aux_index < 5 {
            if status(value, "hotkey_registered") && !aux_open_sent {
                aux_open_sent = true;
                assert_ne!(
                    unsafe {
                        PostMessageW(find_window(MAIN_TITLE), APP_SMOKE_AUX_CLICK, aux_index, 0)
                    },
                    0,
                    "could not post aux toggle message"
                );
            } else if !aux_closing
                && status(value, &format!("aux_{aux_index}_visible"))
                && only_aux_visible(value, aux_index)
            {
                aux_seen[aux_index] = true;
                aux_closing = true;
                assert_ne!(
                    unsafe {
                        PostMessageW(find_window(MAIN_TITLE), APP_SMOKE_AUX_CLICK, aux_index, 0)
                    },
                    0,
                    "could not post aux close click"
                );
            } else if aux_closing
                && (0..5).all(|index| !status(value, &format!("aux_{index}_visible")))
            {
                aux_closing = false;
                aux_open_sent = false;
                aux_index += 1;
            }
        } else if !filter_reopened {
            filter_reopened = true;
            assert_ne!(
                unsafe { PostMessageW(find_window(MAIN_TITLE), APP_SMOKE_AUX_OPEN, 4, 0) },
                0,
                "could not post filter reopen message"
            );
        } else if !aux_close_sent && status(value, "aux_4_visible") && only_aux_visible(value, 4) {
            aux_close_sent = true;
            let hwnd = find_window(FILTER_TITLE);
            assert!(!hwnd.is_null(), "filter aux window was not found");
            assert_ne!(
                unsafe { IsWindowVisible(hwnd) },
                0,
                "filter aux window was not visible"
            );
            assert_ne!(
                unsafe { PostMessageW(hwnd, WM_SYSCOMMAND, SC_CLOSE as usize, 0) },
                0,
                "could not post aux close command"
            );
        } else if !aux_closed {
            aux_closed = status(value, "aux_lifecycle_done");
        } else if hotkey_sent < hotkey_toggle_count
            && (hotkey_sent == 0 || phase_at_least(value, 5))
        {
            if let Some(point) = monitor_centers.get(monitor_center_index).copied() {
                set_cursor_center(point);
                monitor_center_index = (monitor_center_index + 1) % monitor_centers.len();
            }
            hotkey_sent += 1;
            assert_ne!(
                unsafe { PostMessageW(find_window(MAIN_TITLE), APP_SMOKE_HOTKEY, 1, 0) },
                0,
                "could not post hotkey message"
            );
        } else if hotkey_sent == hotkey_toggle_count && phase_at_least(value, 5) && !quit_sent {
            quit_sent = true;
            assert_ne!(
                unsafe { PostMessageW(find_window(MAIN_TITLE), APP_SMOKE_QUIT, 0, 0) },
                0,
                "could not post quit message"
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let value = observed
        .unwrap_or_else(|| panic!("native GUI smoke did not report within {WAIT_BUDGET:?}"));
    assert_eq!(
        value.get("phase").and_then(serde_json::Value::as_u64),
        Some(8),
        "smoke phases incomplete; result={value}"
    );
    assert_window_centered(&value, "startup_window_diagnostics");
    assert_window_centered(&value, "hotkey_window_diagnostics");
    assert_window_centered_on_every_monitor(&value, "hotkey_diagnostics_", monitor_centers.len());
    for (index, seen) in aux_seen.iter().enumerate() {
        assert!(seen, "aux panel {index} was not shown exclusively");
    }
    for index in 0..5 {
        assert!(
            status(&value, &format!("click_aux_{index}_sent")),
            "aux panel {index} click was not sent"
        );
        assert!(
            status(&value, &format!("click_aux_{index}_accepted")),
            "aux panel {index} click was not accepted"
        );
        let diagnostics = value
            .get(format!("click_aux_{index}_point"))
            .and_then(serde_json::Value::as_object)
            .unwrap_or_else(|| panic!("aux panel {index} geometry diagnostics missing"));
        assert!(diagnostics.contains_key("dpi"));
        assert!(diagnostics.contains_key("window_rect"));
        assert!(diagnostics.contains_key("client_rect"));
        assert!(diagnostics.contains_key("monitor_work_rect"));
    }
    assert!(
        status(&value, "aux_lifecycle_done"),
        "aux panel close marker missing"
    );
    assert!(
        status(&value, "hotkey_visible_after_aux"),
        "Quick Search was not shown after aux lifecycle"
    );
    assert!(status(&value, "startup"), "startup marker missing");
    assert!(
        status(&value, "visible"),
        "Quick Search was not made visible"
    );
    assert!(
        status(&value, "hotkey_registered"),
        "global hotkey was not registered"
    );
    assert!(
        status(&value, "hotkey_event"),
        "global hotkey message was not processed"
    );
    assert!(status(&value, "hidden"), "Quick Search was not hidden");
    assert!(
        status(&value, "hidden_before_quit"),
        "hidden state was not maintained before quit"
    );
    assert!(
        status(&value, "exit_requested"),
        "smoke shutdown was not requested"
    );
    assert!(
        !status(&value, "failed"),
        "native GUI smoke reported failure"
    );
}
