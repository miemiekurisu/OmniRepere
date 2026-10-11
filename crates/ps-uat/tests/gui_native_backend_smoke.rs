#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use ps_ipc::{CollectionView, Request, Response};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, FindWindowExW, FindWindowW, GetDlgItem, GetWindowThreadProcessId, IsWindowVisible,
    LB_FINDSTRING, LB_SETCURSEL, LBN_SELCHANGE, PostMessageW, SendMessageW, WM_COMMAND,
    WM_GETTEXTLENGTH, WM_SETTEXT,
};

const ENV_RUN: &str = "PS_GUI_NATIVE_SMOKE";
const ENV_GUI_BIN: &str = "PS_GUI_NATIVE_BIN";
const APP_SMOKE_SEARCH: u32 = 0x8000 + 36;
const APP_SMOKE_QUIT: u32 = 0x8000 + 37;
const APP_SMOKE_SHELL: u32 = 0x8000 + 38;
const APP_SMOKE_BUFFER: u32 = 0x8000 + 44;
const APP_SMOKE_INSPECTOR: u32 = 0x8000 + 48;
const APP_SMOKE_CONTEXT: u32 = 0x8000 + 53;
const APP_SMOKE_AUX_OPEN: u32 = 0x8000 + 39;
const MAIN_TITLE: &str = "OmniRepere Quick Search";
const FILE_NAME: &str = "native_real_smoke_7f31c9.txt";
const AUX_LIST_ID: i32 = 101;
const AUX_COLLECTION_MEMBER_LIST_ID: i32 = 630;
const AUX_COLLECTION_TITLE_EDIT_ID: i32 = 631;
const AUX_COLLECTION_DESCRIPTION_EDIT_ID: i32 = 632;
const AUX_COLLECTION_CREATE_ID: i32 = 633;
const AUX_COLLECTION_DELETE_ID: i32 = 634;
const AUX_COLLECTION_REMOVE_FILE_ID: i32 = 635;
const GUI_WAIT_BUDGET: Duration = Duration::from_secs(15);
const INDEX_WAIT_BUDGET: Duration = Duration::from_secs(60);
const SEARCH_WAIT_BUDGET: Duration = Duration::from_secs(20);

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn monitor_centers() -> Vec<POINT> {
    let mut centers = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_monitor_center),
            &mut centers as *mut Vec<POINT> as isize,
        );
    }
    if centers.is_empty() {
        centers.push(POINT { x: 0, y: 0 });
    }
    centers
}

unsafe extern "system" fn enum_monitor_center(
    _hdc: HDC,
    _monitor: HMONITOR,
    _rect: *mut RECT,
    data: isize,
) -> i32 {
    let centers = data as *mut Vec<POINT>;
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(u32::MAX),
        ..MONITORINFO::default()
    };
    if !centers.is_null() && unsafe { GetMonitorInfoW(_monitor, &mut info) } != 0 {
        unsafe {
            (*centers).push(POINT {
                x: info.rcMonitor.left + (info.rcMonitor.right - info.rcMonitor.left) / 2,
                y: info.rcMonitor.top + (info.rcMonitor.bottom - info.rcMonitor.top) / 2,
            });
        }
    }
    1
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
    candidates.push(repo.join("_tmp/target/release"));
    candidates.push(repo.join("target/release"));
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
        .join("../../_tmp/tests/ps-uat/gui-native-backend-smoke")
        .join(id.to_string())
}

fn read_smoke(path: &std::path::Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn find_window(title: &str) -> HWND {
    let encoded: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { FindWindowW(std::ptr::null(), encoded.as_ptr()) }
}

fn find_aux_window(title: &str) -> HWND {
    let class: Vec<u16> = "OmniRepereAux"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        FindWindowExW(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            class.as_ptr(),
            title.as_ptr(),
        )
    }
}

fn wide_utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn list_collections(endpoint: &str) -> Vec<CollectionView> {
    match ps_uat::request(endpoint, Duration::from_secs(10), || {
        Request::ListCollections
    }) {
        Ok(Response::CollectionList { collections }) => collections,
        _ => Vec::new(),
    }
}

unsafe fn list_item_index(aux: HWND, list_id: i32, text: &str) -> Option<usize> {
    let list = unsafe { GetDlgItem(aux, list_id) };
    if list.is_null() {
        return None;
    }
    let encoded = wide_utf16(text);
    let index = unsafe { SendMessageW(list, LB_FINDSTRING, usize::MAX, encoded.as_ptr() as isize) };
    usize::try_from(index).ok()
}

unsafe fn select_list_item(aux: HWND, list_id: i32, index: usize) -> bool {
    let list = unsafe { GetDlgItem(aux, list_id) };
    if list.is_null() {
        return false;
    }
    if unsafe { SendMessageW(list, LB_SETCURSEL, index, 0) } < 0 {
        return false;
    }
    let wparam = ((LBN_SELCHANGE as usize) << 16) | list_id as usize;
    unsafe { PostMessageW(aux, WM_COMMAND, wparam, list as isize) != 0 }
}

unsafe fn click_child_button(parent: HWND, button_id: i32) -> bool {
    let button = unsafe { GetDlgItem(parent, button_id) };
    if button.is_null() {
        return false;
    }
    let wparam = ((BN_CLICKED as usize) << 16) | button_id as usize;
    unsafe { PostMessageW(parent, WM_COMMAND, wparam, button as isize) != 0 }
}

unsafe fn window_process_id(window: HWND) -> u32 {
    let mut process_id = 0;
    unsafe { GetWindowThreadProcessId(window, &mut process_id) };
    process_id
}

fn wait_for_list_item(aux: HWND, list_id: i32, text: &str, budget: Duration) -> usize {
    let started = Instant::now();
    let mut observed = None;
    while started.elapsed() < budget {
        let index = unsafe { list_item_index(aux, list_id, text) };
        if let Some(index) = index {
            return index;
        }
        observed = Some(index);
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("list did not contain {text:?} within {budget:?}; last={observed:?}");
}

fn wait_for_collection(endpoint: &str, title: &str, budget: Duration) -> CollectionView {
    let started = Instant::now();
    let mut observed = Vec::new();
    while started.elapsed() < budget {
        observed = list_collections(endpoint);
        if let Some(collection) = observed.iter().find(|item| item.title == title) {
            return collection.clone();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("collection {title:?} was not created within {budget:?}; last={observed:?}");
}

fn collection_membership(endpoint: &str, collection_id: i64, path: &str) -> bool {
    matches!(
        ps_uat::request(endpoint, Duration::from_secs(10), || {
            Request::GetFileCollections {
                path: path.to_owned(),
            }
        })
        .ok(),
        Some(Response::FileCollections { collections })
            if collections.iter().any(|item| item.id == collection_id)
    )
}

fn wait_for_collection_membership(
    endpoint: &str,
    collection_id: i64,
    path: &str,
    expected: bool,
    budget: Duration,
) {
    let started = Instant::now();
    let mut observed = collection_membership(endpoint, collection_id, path);
    while started.elapsed() < budget && observed != expected {
        std::thread::sleep(Duration::from_millis(100));
        observed = collection_membership(endpoint, collection_id, path);
    }
    assert_eq!(
        observed, expected,
        "collection {collection_id} membership did not become {expected} within {budget:?}"
    );
}

fn wait_status(
    path: &std::path::Path,
    budget: Duration,
    ready: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let started = Instant::now();
    let mut observed = None;
    while started.elapsed() < budget {
        if let Some(value) = read_smoke(path) {
            observed = Some(value);
            if ready(observed.as_ref().unwrap()) {
                return observed.unwrap();
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!(
        "native GUI backend smoke did not converge in {budget:?}; last={}",
        observed.map(|value| value.to_string()).unwrap_or_default()
    );
}

fn wait_for_file(path: &std::path::Path, budget: Duration) {
    let started = Instant::now();
    while started.elapsed() < budget {
        if path.is_file() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("file was not created within {budget:?}: {}", path.display());
}

#[test]
fn native_process_search_reaches_real_daemon_pair() {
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
    let corpus = root.join("corpus");
    let data_dir = root.join("data");
    let settings = root.join("gui-settings.toml");
    let status_path = root.join("smoke.json");
    std::fs::create_dir_all(&corpus).expect("create smoke corpus");
    std::fs::create_dir_all(&data_dir).expect("create smoke data dir");
    std::fs::write(
        corpus.join(FILE_NAME),
        "native real smoke 7f31c9 exact backend integration test\n",
    )
    .expect("write smoke document");
    std::fs::write(
        &settings,
        "hotkey = \"ctrl+alt+9\"\nonboarding_completed = true\nstartup = false\nterminal = \"custom\"\nterminal_command = \"cmd.exe /c \\\"type nul > shell-smoke-marker\\\"\"\n",
    )
    .expect("write smoke settings");

    let daemons = ps_uat::spawn_pair(&data_dir).expect("spawn real daemon pair");
    ps_uat::request(&daemons.indexd_endpoint, Duration::from_secs(10), || {
        Request::AddRoot {
            root: corpus.display().to_string(),
            label: "Native Smoke".to_owned(),
        }
    })
    .and_then(|response| match response {
        Response::Ack { .. } => Ok(()),
        other => Err(format!("unexpected AddRoot response: {other:?}")),
    })
    .expect("add real smoke root");
    ps_uat::wait_converged(&daemons.indexd_endpoint, INDEX_WAIT_BUDGET)
        .expect("real smoke index converged");
    ps_uat::wait_docs(&daemons.indexd_endpoint, 1, INDEX_WAIT_BUDGET)
        .expect("real smoke document indexed");
    let collection_id =
        match ps_uat::request(&daemons.query_endpoint, Duration::from_secs(10), || {
            Request::CreateCollection {
                title: "Native Smoke Buffer".to_owned(),
                description: "GUI File Buffer smoke".to_owned(),
            }
        })
        .expect("create real smoke collection")
        {
            Response::CollectionStored { id } if id > 0 => id,
            other => panic!("unexpected collection creation response: {other:?}"),
        };
    let preflight = ps_uat::request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::Search {
            query: "7f31c9".to_owned(),
            top_k: 10,
        }
    })
    .expect("direct backend search responds");
    let Response::SearchFound { hits, .. } = preflight else {
        panic!("direct backend search did not return SearchFound: {preflight:?}");
    };
    let monitor_centers = monitor_centers();
    assert!(
        !monitor_centers.is_empty(),
        "no monitors are available for native GUI smoke"
    );
    assert!(
        hits.iter().any(|hit| hit.name == FILE_NAME),
        "direct backend search missed smoke document: {hits:?}"
    );

    let child = Command::new(&binary)
        .arg(data_dir.join("uat.toml"))
        .env("PS_GUI_NATIVE_SMOKE", &status_path)
        .env("PS_GUI_NATIVE_SMOKE_SETTINGS", &settings)
        .env("PS_GUI_NATIVE_SMOKE_CURSOR_INDEX", "0")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn native GUI backend smoke process");
    let gui_process_id = child.id();
    let mut child = ChildGuard(child);
    wait_status(&status_path, GUI_WAIT_BUDGET, |value| {
        value
            .get("hotkey_registered")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    let startup = wait_status(&status_path, GUI_WAIT_BUDGET, |value| {
        value.get("startup_window_diagnostics").is_some()
    });
    let startup = startup
        .get("startup_window_diagnostics")
        .expect("startup window diagnostics");
    let monitor = startup.get("monitor_rect").expect("startup monitor rect");
    let window = startup.get("window_rect").expect("startup window rect");
    let monitor_center_x = (monitor["left"].as_i64().unwrap_or_default()
        + monitor["right"].as_i64().unwrap_or_default())
        / 2;
    let monitor_center_y = (monitor["top"].as_i64().unwrap_or_default()
        + monitor["bottom"].as_i64().unwrap_or_default())
        / 2;
    let window_center_x = (window["left"].as_i64().unwrap_or_default()
        + window["right"].as_i64().unwrap_or_default())
        / 2;
    let window_center_y = (window["top"].as_i64().unwrap_or_default()
        + window["bottom"].as_i64().unwrap_or_default())
        / 2;
    assert_eq!(
        (window_center_x, window_center_y),
        (monitor_center_x, monitor_center_y),
        "Quick Search is not centered on the cursor monitor: startup={startup}"
    );
    let hwnd = find_window(MAIN_TITLE);
    assert!(!hwnd.is_null(), "Quick Search window was not found");
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_SEARCH, 0, 0) },
        0,
        "could not post smoke search message"
    );
    let value = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("backend_search_ok")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("search_hit_count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default()
                >= 1
    });
    let hit_count = value
        .get("search_hit_count")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or_default();
    let hit_name = value
        .get("search_hit_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        hit_count >= 1,
        "real backend search returned no result; value={value}"
    );
    assert_eq!(hit_name, FILE_NAME, "unexpected first backend hit");
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_INSPECTOR, 0, 0) },
        0,
        "could not post inspector smoke message"
    );
    let inspector = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("inspector_metadata_loaded")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("inspector_parent_matches")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    });
    assert_eq!(
        inspector
            .get("inspector_parent_matches")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "Inspector must be embedded in the Full Search window: {inspector}"
    );
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_CONTEXT, 0, 0) },
        0,
        "could not post similar-context smoke message"
    );
    let context = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("context_applied")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("inspector_context_row_count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default()
                >= 1
    });
    assert_eq!(
        context
            .get("context_kind")
            .and_then(serde_json::Value::as_str),
        Some("相似内容"),
        "similar context did not reach Inspector Related: {context}"
    );
    assert_eq!(
        context
            .get("main_hit_count_after_context")
            .and_then(serde_json::Value::as_u64),
        Some(hit_count),
        "similar context preempted the main search results: {context}"
    );
    assert!(
        context
            .get("inspector_context_row_count")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default()
            >= 1,
        "Inspector Related did not receive the bounded context row: {context}"
    );
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_CONTEXT, 1, 0) },
        0,
        "could not post time-neighbor smoke message"
    );
    let context = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("context_kind")
            .and_then(serde_json::Value::as_str)
            == Some("同时间")
            && value
                .get("context_applied")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
    });
    assert_eq!(
        context
            .get("main_hit_count_after_context")
            .and_then(serde_json::Value::as_u64),
        Some(hit_count),
        "time neighbors preempted the main search results: {context}"
    );
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_INSPECTOR, 1, 0) },
        0,
        "could not post favorite smoke message"
    );
    let value = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("inspector_favorite_updated")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("inspector_metadata_favorite")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
            && value
                .get("full_search_hit_path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| !path.is_empty())
    });
    let hit_path = value
        .get("full_search_hit_path")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(!hit_path.is_empty(), "GUI did not report the real hit path");
    match ps_uat::request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::GetFileFavorite {
            path: hit_path.to_owned(),
        }
    })
    .expect("get real favorite state")
    {
        Response::FileFavorite { favorite } => assert!(favorite),
        other => panic!("unexpected favorite response: {other:?}"),
    }
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_INSPECTOR, 2, 0) },
        0,
        "could not post tag-add smoke message"
    );
    wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("inspector_tag_added")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("inspector_metadata_tag_count")
                .and_then(serde_json::Value::as_u64)
                == Some(1)
    });
    match ps_uat::request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::GetFileTags {
            path: hit_path.to_owned(),
        }
    })
    .expect("get real tags")
    {
        Response::FileTags { tags } => {
            assert_eq!(tags.tags, ["smoke-tag-7f31c9".to_owned()]);
        }
        other => panic!("unexpected tags response: {other:?}"),
    }
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_INSPECTOR, 3, 0) },
        0,
        "could not post tag-remove smoke message"
    );
    wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("inspector_tag_removed")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("inspector_metadata_tag_count")
                .and_then(serde_json::Value::as_u64)
                == Some(0)
    });
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_INSPECTOR, 4, 0) },
        0,
        "could not post favorite-restore smoke message"
    );
    wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("inspector_favorite_updated")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && value
                .get("inspector_metadata_favorite")
                .and_then(serde_json::Value::as_bool)
                == Some(false)
    });
    match ps_uat::request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::GetFileFavorite {
            path: hit_path.to_owned(),
        }
    })
    .expect("get final favorite state")
    {
        Response::FileFavorite { favorite } => assert!(!favorite),
        other => panic!("unexpected final favorite response: {other:?}"),
    }
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_BUFFER, 0, 0) },
        0,
        "could not post full search buffer smoke message"
    );
    wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("full_search_hit_count")
            .and_then(serde_json::Value::as_u64)
            == Some(1)
    });
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_BUFFER, 2, 0) },
        0,
        "could not post file buffer smoke message"
    );
    let buffer_value = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("collection_add_ok")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    assert_eq!(
        buffer_value
            .get("file_buffer_added")
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "GUI did not add the real hit to File Buffer: {buffer_value}"
    );
    assert_eq!(
        buffer_value
            .get("collections_loaded")
            .and_then(serde_json::Value::as_u64),
        Some(1),
        "GUI did not load the real collection list: {buffer_value}"
    );
    let hit_path = buffer_value
        .get("full_search_hit_path")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(!hit_path.is_empty(), "GUI did not report the real hit path");
    let member = ps_uat::request(&daemons.query_endpoint, Duration::from_secs(10), || {
        Request::GetFileCollections {
            path: hit_path.to_owned(),
        }
    })
    .expect("get real file collections");
    match member {
        Response::FileCollections { collections } => {
            assert!(
                collections
                    .iter()
                    .any(|collection| collection.id == collection_id),
                "real collection does not contain the smoke file: {collections:?}"
            );
        }
        other => panic!("unexpected file collection response: {other:?}"),
    }
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_SHELL, 0, 0) },
        0,
        "could not post smoke shell message"
    );
    let shell_value = wait_status(&status_path, SEARCH_WAIT_BUDGET, |value| {
        value
            .get("shell_terminal_ok")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    assert!(
        shell_value.get("shell_terminal_error").is_none(),
        "smoke shell action failed: {shell_value}"
    );
    wait_for_file(&corpus.join("shell-smoke-marker"), Duration::from_secs(5));
    let shell_cases = [
        (1, "shell_open_ok", "shell_open_error"),
        (2, "shell_reveal_ok", "shell_reveal_error"),
        (3, "shell_native_menu_ok", "shell_native_menu_error"),
    ];
    for (message, result_key, error_key) in shell_cases {
        assert_ne!(
            unsafe { PostMessageW(hwnd, APP_SMOKE_SHELL, message, 0) },
            0,
            "could not post shell action smoke message"
        );
        let action_value = wait_status(&status_path, GUI_WAIT_BUDGET, |value| {
            value.get(result_key).is_some()
        });
        assert_eq!(
            action_value
                .get(result_key)
                .and_then(serde_json::Value::as_bool),
            Some(false),
            "missing-path shell action unexpectedly succeeded: {action_value}"
        );
        let error = action_value
            .get(error_key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        assert!(
            error.contains("文件不存在") || error.contains("路径不存在"),
            "shell action did not reach its real Win32 validation path: {error}"
        );
    }

    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_AUX_OPEN, 1, 0) },
        0,
        "could not open the real Collections panel"
    );
    wait_status(&status_path, GUI_WAIT_BUDGET, |value| {
        value
            .get("aux_1_visible")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    wait_status(&status_path, GUI_WAIT_BUDGET, |value| {
        value
            .get("aux_1_collection_loaded")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    let aux = find_aux_window("收藏");
    assert!(
        !aux.is_null(),
        "real Collections panel window was not found"
    );
    assert_eq!(
        unsafe { window_process_id(aux) },
        gui_process_id,
        "Collections panel belongs to another process"
    );

    let ui_title = "Native Smoke UI Created";
    let ui_description = "Created through the native Collections panel";
    unsafe {
        let title_edit = GetDlgItem(aux, AUX_COLLECTION_TITLE_EDIT_ID);
        let description_edit = GetDlgItem(aux, AUX_COLLECTION_DESCRIPTION_EDIT_ID);
        assert!(!title_edit.is_null() && !description_edit.is_null());
        let title = wide_utf16(ui_title);
        let description = wide_utf16(ui_description);
        assert_ne!(
            SendMessageW(title_edit, WM_SETTEXT, 0, title.as_ptr() as isize),
            0,
            "collection title edit rejected WM_SETTEXT"
        );
        assert_ne!(
            SendMessageW(
                description_edit,
                WM_SETTEXT,
                0,
                description.as_ptr() as isize
            ),
            0,
            "collection description edit rejected WM_SETTEXT"
        );
        let title_length = SendMessageW(title_edit, WM_GETTEXTLENGTH, 0, 0) as i32;
        let description_length = SendMessageW(description_edit, WM_GETTEXTLENGTH, 0, 0) as i32;
        let button = GetDlgItem(aux, AUX_COLLECTION_CREATE_ID);
        println!(
            "UAT aux handles aux={aux:?} title_edit={title_edit:?} description_edit={description_edit:?} create_button={button:?}"
        );
        assert_eq!(
            title_length,
            ui_title.encode_utf16().count() as i32,
            "collection title edit was not populated"
        );
        assert_eq!(
            description_length,
            ui_description.encode_utf16().count() as i32,
            "collection description edit was not populated"
        );
        assert!(!button.is_null());
        assert_ne!(
            IsWindowVisible(button),
            0,
            "collection create button is not visible"
        );
        assert!(
            click_child_button(aux, AUX_COLLECTION_CREATE_ID),
            "native collection create button did not accept a BM_CLICK event"
        );
    }
    let ui_collection = wait_for_collection(&daemons.query_endpoint, ui_title, SEARCH_WAIT_BUDGET);
    assert_eq!(ui_collection.description, ui_description);

    let existing_index =
        wait_for_list_item(aux, AUX_LIST_ID, "Native Smoke Buffer", SEARCH_WAIT_BUDGET);
    assert!(
        unsafe { select_list_item(aux, AUX_LIST_ID, existing_index) },
        "could not select the real smoke collection in the UI"
    );
    let member_index = wait_for_list_item(
        aux,
        AUX_COLLECTION_MEMBER_LIST_ID,
        hit_path,
        SEARCH_WAIT_BUDGET,
    );
    assert!(
        unsafe { select_list_item(aux, AUX_COLLECTION_MEMBER_LIST_ID, member_index) },
        "could not select the collection member before removal"
    );
    assert!(
        unsafe { click_child_button(aux, AUX_COLLECTION_REMOVE_FILE_ID) },
        "could not click native remove-file button"
    );
    wait_for_collection_membership(
        &daemons.query_endpoint,
        collection_id,
        hit_path,
        false,
        SEARCH_WAIT_BUDGET,
    );

    let ui_index = wait_for_list_item(aux, AUX_LIST_ID, ui_title, SEARCH_WAIT_BUDGET);
    assert!(
        unsafe { select_list_item(aux, AUX_LIST_ID, ui_index) },
        "could not select the UI-created collection"
    );
    assert!(
        unsafe { click_child_button(aux, AUX_COLLECTION_DELETE_ID) },
        "could not click native delete collection button"
    );
    let started = Instant::now();
    while started.elapsed() < SEARCH_WAIT_BUDGET
        && list_collections(&daemons.query_endpoint)
            .iter()
            .any(|collection| collection.title == ui_title)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        !list_collections(&daemons.query_endpoint)
            .iter()
            .any(|collection| collection.title == ui_title),
        "UI-created collection was not deleted"
    );
    assert_ne!(
        unsafe { PostMessageW(hwnd, APP_SMOKE_QUIT, 0, 0) },
        0,
        "could not post smoke quit message"
    );
    wait_status(&status_path, GUI_WAIT_BUDGET, |value| {
        value
            .get("exit_requested")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    });
    let exit = child
        .0
        .wait()
        .expect("wait native GUI backend smoke process");
    assert!(exit.success(), "native GUI exited with failure: {exit:?}");
    drop(daemons);
}
