#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_HOTKEY};

const ENV_RUN: &str = "PS_GUI_NATIVE_SMOKE";
const ENV_GUI_BIN: &str = "PS_GUI_NATIVE_BIN";
const WAIT_BUDGET: Duration = Duration::from_secs(10);

struct ChildGuard(Child);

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

fn read_smoke(path: &Path) -> Option<(u64, bool, bool, bool, bool, bool, bool, bool, bool)> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let phase = value.get("phase")?.as_u64()?;
    fn status(value: &serde_json::Value, key: &str) -> Option<bool> {
        value.get(key).and_then(serde_json::Value::as_bool)
    }
    Some((
        phase,
        status(&value, "startup")?,
        status(&value, "visible")?,
        status(&value, "hotkey_registered")?,
        status(&value, "hotkey_event")?,
        status(&value, "hidden")?,
        status(&value, "hidden_before_quit")?,
        status(&value, "exit_requested")?,
        status(&value, "failed")?,
    ))
}

#[test]
fn native_process_smoke_passes_startup_toggle_and_quit() {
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
    let mut first_hotkey_sent = false;
    let mut second_hotkey_sent = false;
    let mut observed = None;
    while started.elapsed() < WAIT_BUDGET {
        if let Ok(Some(status)) = child
            .0
            .try_wait()
            .map_err(|_| std::io::Error::other("smoke process wait failed"))
        {
            panic!("native GUI smoke exited early: {status:?}");
        }
        if let Some(value) = read_smoke(&status_path) {
            observed = Some(value);
            if value.0 >= 3 {
                first_hotkey_sent = true;
            }
            if value.0 >= 8 {
                break;
            }
        }
        if first_hotkey_sent && !second_hotkey_sent && observed.is_some_and(|value| value.0 >= 5) {
            second_hotkey_sent = true;
            let window_title: Vec<u16> = "OmniRepere Quick Search"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let hwnd = unsafe { FindWindowW(std::ptr::null(), window_title.as_ptr()) };
            if !hwnd.is_null() {
                assert_ne!(
                    unsafe { PostMessageW(hwnd, WM_HOTKEY, 1, 0) },
                    0,
                    "could not post second hotkey message"
                );
            }
        } else if !first_hotkey_sent {
            let window_title: Vec<u16> = "OmniRepere Quick Search"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let hwnd = unsafe { FindWindowW(std::ptr::null(), window_title.as_ptr()) };
            if !hwnd.is_null() {
                assert_ne!(
                    unsafe { PostMessageW(hwnd, WM_HOTKEY, 1, 0) },
                    0,
                    "could not post hotkey message"
                );
                first_hotkey_sent = true;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (
        phase,
        startup,
        visible,
        hotkey_registered,
        hotkey_event,
        hidden,
        hidden_before_quit,
        exit_requested,
        failed,
    ) = observed
        .unwrap_or_else(|| panic!("native GUI smoke did not report within {WAIT_BUDGET:?}"));
    assert_eq!(phase, 8, "smoke phases incomplete; result={observed:?}");
    assert!(startup, "startup marker missing");
    assert!(visible, "Quick Search was not made visible");
    assert!(hotkey_registered, "global hotkey was not registered");
    assert!(hotkey_event, "global hotkey message was not processed");
    assert!(hidden, "Quick Search was not hidden");
    assert!(
        hidden_before_quit,
        "hidden state was not maintained before quit"
    );
    assert!(exit_requested, "smoke shutdown was not requested");
    assert!(!failed, "native GUI smoke reported failure");
}
