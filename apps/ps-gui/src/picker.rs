//! SS26 native folder picker for the Settings scan / exclude lists.
//!
//! The design mandates a *system native* picker ("add a directory uses the OS
//! native folder picker"), so on Windows this drives the common item dialog
//! (`IFileOpenDialog` + `FOS_PICKFOLDERS`) instead of drawing our own list.
//!
//! Threading and bounds (AGENTS.md SS35/SS36/SS37):
//! - the dialog is modal and human-paced, so it never runs on the UI thread and
//!   never on a query path: exactly ONE worker exists at a time (a second
//!   request gets `PickerError::Busy`) and the UI polls a result slot;
//! - the worker only ever touches an `Arc` clone of that slot, so dropping the
//!   `Picker` (or quitting the app) can never dangle a reference;
//! - the path handed back by a third-party shell extension is length-bounded at
//!   the FFI boundary before it becomes a `PathBuf`.
//!
//! SS26 wants the same picker on macOS/Linux; outside Windows this uses the
//! maintained `rfd` adapter with the XDG Desktop Portal backend.

use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Hard bound on the wide string we are willing to read back out of the dialog
/// (SS18 long paths: the Unicode ceiling is 32 767 UTF-16 units). Anything
/// longer, or missing a terminator inside the bound, is refused instead of
/// truncated - a truncated path would silently index the wrong directory.
pub const MAX_PATH_UNITS: usize = 32_767;

/// Bound on the scan-root label shown in Settings (labels only, never identity).
pub const MAX_LABEL_CHARS: usize = 256;

/// Which Settings list the picked directory belongs to (SS26).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Scan location; the caller forwards it as `Request::AddRoot`.
    ScanRoot,
    /// Exclude location; the caller stores it in `GuiSettings::exclude_dirs`.
    ExcludeDir,
}

impl Purpose {
    /// Stable short tag for thread names and diagnostics.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::ScanRoot => "scan",
            Self::ExcludeDir => "exclude",
        }
    }

    /// Dialog title in the user's own words (SS26: no Source/Root jargon).
    pub fn title(self) -> String {
        match self {
            // "\u{9009}\u{62e9}\u{626b}\u{63cf}\u{76ee}\u{5f55}" = pick a scan folder
            Self::ScanRoot => "\u{9009}\u{62e9}\u{626b}\u{63cf}\u{76ee}\u{5f55}".to_owned(),
            // "\u{9009}\u{62e9}\u{6392}\u{9664}\u{76ee}\u{5f55}" = pick an exclude folder
            Self::ExcludeDir => "\u{9009}\u{62e9}\u{6392}\u{9664}\u{76ee}\u{5f55}".to_owned(),
        }
    }

    /// Ok-button caption; the same for both purposes.
    pub const fn ok_label() -> &'static str {
        // "\u{9009}\u{62e9}" = choose
        "\u{9009}\u{62e9}"
    }
}

/// Why a pick could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerError {
    /// A dialog is already up: single-flight bound, try again after it closes.
    Busy,
    /// No native picker on the current platform; the caller keeps text entry.
    Unsupported,
    /// The dialog or its worker refused to start.
    Unavailable(String),
}

impl fmt::Display for PickerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => write!(f, "a folder picker is already open"),
            Self::Unsupported => write!(f, "no native folder picker on this platform"),
            Self::Unavailable(reason) => write!(f, "folder picker unavailable: {reason}"),
        }
    }
}

impl std::error::Error for PickerError {}

/// A finished pick: the purpose it belongs to, `Ok(Some(path))` when the user
/// chose a directory, `Ok(None)` when they cancelled, `Err` on shell failure.
pub type PickResult = (Purpose, Result<Option<PathBuf>, String>);

#[derive(Default)]
struct Slot {
    busy: bool,
    done: Option<PickResult>,
}

/// Single-flight handle onto the picker worker. The `Arc` is what lets a
/// still-open dialog outlive the window that asked for it.
#[derive(Default)]
pub struct Picker {
    slot: Arc<Mutex<Slot>>,
}

/// Locks the slot. A panic in the worker would be the only cause of poison, and
/// the payload is plain data, so draining it keeps the UI usable (SS30/SS48:
/// never wedge on a recoverable condition).
fn lock_slot(slot: &Arc<Mutex<Slot>>) -> MutexGuard<'_, Slot> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Picker {
    /// A picker with an empty slot.
    pub fn new() -> Self {
        Self::default()
    }

    /// Capability bit for the UI (SS80).
    pub const fn supported() -> bool {
        cfg!(any(windows, target_os = "macos", target_os = "linux"))
    }

    /// True while a dialog is up.
    pub fn is_busy(&self) -> bool {
        lock_slot(&self.slot).busy
    }

    /// Takes the finished pick, if any. Never blocks.
    pub fn poll(&self) -> Option<PickResult> {
        lock_slot(&self.slot).done.take()
    }

    /// Opens the native dialog for `purpose`. `wake` runs on the worker once
    /// the dialog is gone, so the event-driven UI repaints exactly once more
    /// (SS30.1 forbids a poll loop of its own).
    pub fn pick(
        &self,
        purpose: Purpose,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<(), PickerError> {
        self.pick_with(purpose, move || run_dialog(purpose), wake)
    }

    /// The single-flight machinery, injectable so the state machine is unit
    /// tested without opening a modal dialog (AGENTS.md SS11: only the real OS
    /// boundary is faked, and `live_pick_folder_dismisses_the_real_dialog`
    /// still drives the genuine one).
    fn pick_with(
        &self,
        purpose: Purpose,
        job: impl FnOnce() -> Result<Option<PathBuf>, String> + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<(), PickerError> {
        if !Self::supported() {
            return Err(PickerError::Unsupported);
        }
        if !self.claim() {
            return Err(PickerError::Busy);
        }
        let slot = Arc::clone(&self.slot);
        let spawned = std::thread::Builder::new()
            .name(format!("ps-gui-picker-{}", purpose.tag()))
            .spawn(move || {
                let outcome = (purpose, job());
                lock_slot(&slot).done = Some(outcome);
                lock_slot(&slot).busy = false;
                wake();
            });
        match spawned {
            // Detached on purpose: the dialog is human-paced, the worker owns
            // only `Arc` clones, and process exit is the teardown.
            Ok(_handle) => Ok(()),
            Err(err) => {
                self.fail(purpose, &err.to_string());
                Err(PickerError::Unavailable(err.to_string()))
            }
        }
    }

    /// Claims the single-flight slot; false when one is already running.
    fn claim(&self) -> bool {
        let mut slot = lock_slot(&self.slot);
        if slot.busy {
            return false;
        }
        slot.busy = true;
        slot.done = None;
        true
    }

    /// Records a start-up failure and frees the slot.
    fn fail(&self, purpose: Purpose, reason: &str) {
        let mut slot = lock_slot(&self.slot);
        slot.done = Some((purpose, Err(reason.to_owned())));
        slot.busy = false;
    }
}

/// Strips the verbatim `\\?\` namespace prefix so Settings shows the path the
/// user recognises (`\\?\C:\Dir` -> `C:\Dir`, `\\?\UNC\server\share` ->
/// `\\server\share`). Any other form is returned borrowed, untouched.
pub fn strip_verbatim(text: &str) -> Cow<'_, str> {
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return Cow::Borrowed(text);
    };
    match rest.strip_prefix("UNC\\") {
        // A UNC target needs a leading `\\` put back, which needs an owner.
        Some(unc) => Cow::Owned(format!("\\\\{unc}")),
        None => Cow::Borrowed(rest),
    }
}

/// Validates one dialog answer. The length bound is enforced earlier, at the
/// FFI scan; here we only require a usable absolute path.
pub fn accepted(raw: &str) -> Result<PathBuf, String> {
    let candidate = strip_verbatim(raw.trim());
    if candidate.is_empty() {
        return Err("the dialog returned an empty path".to_owned());
    }
    let path = PathBuf::from(candidate.as_ref());
    if !path.is_absolute() {
        return Err(format!("the dialog returned a relative path: {candidate}"));
    }
    Ok(path)
}

/// Byte bound for a label: the IPC validator compares `label.len()`, which
/// counts bytes, so a CJK label inside the character bound can still be too
/// long (`messages.rs::MAX_LABEL_LEN`).
pub const MAX_LABEL_BYTES: usize = MAX_LABEL_CHARS;

/// Label for a newly added scan root: the last component, lossy and bounded
/// (labels only - the identity stays the `PathBuf`, AGENTS.md SS34). A root
/// has no file name of its own, so `E:\` labels as `E:` and `/` as `/`.
pub fn leaf_label(path: &Path) -> String {
    let raw = path.as_os_str().to_string_lossy();
    let trimmed = raw.trim_end_matches(['\\', '/']);
    let leaf = trimmed.rsplit(['\\', '/']).next().unwrap_or("");
    let capped: String = if !leaf.is_empty() {
        leaf.chars().take(MAX_LABEL_CHARS).collect()
    } else if !trimmed.is_empty() {
        trimmed.chars().take(MAX_LABEL_CHARS).collect()
    } else {
        // Only a lone separator reaches here (`/`, `\`); keep that one char.
        raw.chars().next().into_iter().collect()
    };
    // Char-boundary-safe byte clamp: never split a multi-byte character.
    let mut end = capped.len().min(MAX_LABEL_BYTES);
    while end > 0 && !capped.is_char_boundary(end) {
        end -= 1;
    }
    let mut label = capped;
    label.truncate(end);
    label
}

// ---------------------------------------------------------------------------
// The dialog itself: only the FFI boundary is platform-specific.
// ---------------------------------------------------------------------------

/// Runs the native picker on the caller's (worker) thread. On macOS and Linux,
/// `rfd` adapts the system picker to the same single-flight state machine.
#[cfg(not(windows))]
fn run_dialog(purpose: Purpose) -> Result<Option<PathBuf>, String> {
    rfd::FileDialog::new()
        .set_title(purpose.title())
        .set_can_create_directories(true)
        .pick_folder()
        .map(|path| {
            if path.is_absolute() {
                Ok(Some(path))
            } else {
                Err(format!(
                    "the dialog returned a relative path: {}",
                    path.display()
                ))
            }
        })
        .unwrap_or(Ok(None))
}

#[cfg(windows)]
fn run_dialog(purpose: Purpose) -> Result<Option<PathBuf>, String> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    // The dialog needs a COM apartment; while modal the common item dialog
    // pumps its own messages, so an STA worker thread is sufficient (the same
    // thread model SS82 requires of the shell menu host).
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if init.is_err() {
        return Err(format!("CoInitializeEx failed: {:#x}", init.0));
    }
    let outcome = dialog_body(purpose);
    // SAFETY: pairs the successful CoInitializeEx above; nothing on this thread
    // holds a COM pointer once dialog_body returned.
    unsafe { CoUninitialize() };
    outcome
}

/// Builds, shows and reads the folder dialog. Split out so the COM lifetime
/// above stays obvious.
#[cfg(windows)]
fn dialog_body(purpose: Purpose) -> Result<Option<PathBuf>, String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{
        FILEOPENDIALOGOPTIONS, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
        IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    use windows::core::HSTRING;

    let dialog: IFileOpenDialog =
        match unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) } {
            Ok(dialog) => dialog,
            Err(err) => return Err(format!("CoCreateInstance(FileOpenDialog): {err}")),
        };
    // Folders only, and only items with a real filesystem path.
    let options = FILEOPENDIALOGOPTIONS(FOS_PICKFOLDERS.0 | FOS_FORCEFILESYSTEM.0);
    if let Err(err) = unsafe { dialog.SetOptions(options) } {
        return Err(format!("SetOptions: {err}"));
    }
    let title = HSTRING::from(purpose.title().as_str());
    if let Err(err) = unsafe { dialog.SetTitle(&title) } {
        return Err(format!("SetTitle: {err}"));
    }
    let ok = HSTRING::from(Purpose::ok_label());
    if let Err(err) = unsafe { dialog.SetOkButtonLabel(&ok) } {
        return Err(format!("SetOkButtonLabel: {err}"));
    }
    match unsafe { dialog.Show(None) } {
        Ok(()) => {}
        Err(err) if err.code().0 == E_CANCELLED => return Ok(None),
        Err(err) => return Err(format!("Show: {err}")),
    }
    let item = match unsafe { dialog.GetResult() } {
        Ok(item) => item,
        Err(err) => return Err(format!("GetResult: {err}")),
    };
    let raw = match unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) } {
        Ok(raw) => raw,
        Err(err) => return Err(format!("GetDisplayName: {err}")),
    };
    let text = wide_bounded(raw.0.cast_const(), MAX_PATH_UNITS);
    // SAFETY: `raw` is a string the Shell allocated with CoTaskMemAlloc and
    // documented as caller-freed; we copied it into `text` already.
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    let text = match text {
        Some(text) => text,
        None => return Err("the dialog returned an over-long or unterminated path".to_owned()),
    };
    accepted(&text).map(Some)
}

/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: the user dismissed the dialog.
#[cfg(windows)]
const E_CANCELLED: i32 = 0x8007_04C7_u32 as i32;

/// Reads at most `max` UTF-16 units, stopping at the first NUL. `None` means
/// "no terminator inside the bound" - refused, never truncated.
#[cfg(windows)]
fn wide_bounded(ptr: *const u16, max: usize) -> Option<String> {
    if ptr.is_null() || max == 0 {
        return None;
    }
    let mut units: Vec<u16> = Vec::with_capacity(max.min(520));
    for offset in 0..max {
        // SAFETY: the caller contract is that `ptr` heads a buffer the Shell
        // allocated and owns; we never read past `max` units and stop at the
        // terminator, so neither the read nor the allocation is unbounded.
        match unsafe { *ptr.add(offset) } {
            0 => return Some(String::from_utf16_lossy(&units)),
            unit => units.push(unit),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn purposes_have_distinct_tags_and_titles() {
        let all = [Purpose::ScanRoot, Purpose::ExcludeDir];
        let tags: Vec<&str> = all.iter().map(|purpose| purpose.tag()).collect();
        let titles: Vec<String> = all.iter().map(|purpose| purpose.title()).collect();
        assert_eq!(tags, vec!["scan", "exclude"]);
        assert_eq!(titles[0].chars().count(), titles[1].chars().count());
        assert_ne!(titles[0], titles[1], "each list names itself");
        assert!(!Purpose::ok_label().is_empty());
    }

    #[test]
    fn strip_verbatim_handles_drive_unc_and_pass_through() {
        assert_eq!(
            strip_verbatim(r"\\?\C:\Dir"),
            Cow::<'_, str>::Borrowed(r"C:\Dir")
        );
        assert_eq!(
            strip_verbatim(r"\\?\UNC\server\share").as_ref(),
            r"\\server\share"
        );
        assert_eq!(strip_verbatim(r"C:\Dir").as_ref(), r"C:\Dir");
        assert_eq!(
            strip_verbatim(r"\\server\share").as_ref(),
            r"\\server\share"
        );
        assert_eq!(strip_verbatim("").as_ref(), "");
    }

    #[test]
    fn accepted_rejects_empty_and_unusable_answers() {
        assert!(accepted("").is_err());
        assert!(accepted("   ").is_err());
        assert!(accepted("relative/dir").is_err());
        #[cfg(windows)]
        assert_eq!(accepted(r"\\?\C:\Dir").unwrap(), PathBuf::from(r"C:\Dir"));
        #[cfg(unix)]
        assert_eq!(accepted("/tmp/dir").unwrap(), PathBuf::from("/tmp/dir"));
    }

    #[test]
    fn leaf_label_uses_the_last_component_and_stays_bounded() {
        assert_eq!(leaf_label(Path::new(r"E:\Photos\2026")), "2026");
        assert_eq!(leaf_label(Path::new("/home/user/Music")), "Music");
        assert_eq!(leaf_label(Path::new(r"E:\Dir\")), "Dir");
        let long = format!(r"E:\{}", "x".repeat(MAX_LABEL_CHARS + 400));
        let capped = leaf_label(Path::new(&long));
        assert_eq!(capped.chars().count(), MAX_LABEL_CHARS);
        assert_eq!(capped.len(), MAX_LABEL_CHARS);
        // Roots have no file name: the shortest recognisable form wins.
        assert_eq!(leaf_label(Path::new(r"E:\")), "E:");
        assert_eq!(leaf_label(Path::new("/")), "/");
        assert_eq!(leaf_label(Path::new("")), "");
    }

    #[test]
    fn leaf_label_never_exceeds_the_ipc_byte_bound() {
        // 300 CJK characters are 900 bytes: inside the character bound but
        // over the 256-byte budget the daemon validator enforces.
        let deep = format!(r"E:\{}", "\u{4e00}".repeat(300));
        let label = leaf_label(Path::new(&deep));
        assert!(label.len() <= MAX_LABEL_BYTES, "bytes: {}", label.len());
        assert!(label.chars().count() < 300);
        assert!(
            std::str::from_utf8(label.as_bytes()).is_ok(),
            "no split char"
        );
    }

    #[test]
    fn pick_is_single_flight_and_reports_busy() {
        let picker = Picker::new();
        if !Picker::supported() {
            assert_eq!(
                picker.pick_with(Purpose::ScanRoot, || Ok(None), || {}),
                Err(PickerError::Unsupported)
            );
            return;
        }
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let first = picker.pick_with(
            Purpose::ScanRoot,
            move || {
                let _ = gate_rx.recv();
                Ok(None)
            },
            || {},
        );
        assert_eq!(first, Ok(()));
        assert!(
            picker.is_busy(),
            "the slot is claimed while the dialog runs"
        );
        assert_eq!(
            picker.pick_with(Purpose::ExcludeDir, || Ok(None), || {}),
            Err(PickerError::Busy)
        );
        drop(gate_tx);
        let settled = wait_pick(&picker);
        assert_eq!(settled, Some((Purpose::ScanRoot, Ok(None))));
        assert!(!picker.is_busy());
    }

    #[test]
    fn a_finished_pick_is_taken_once_and_the_next_pick_starts_clean() {
        let picker = Picker::new();
        if !Picker::supported() {
            return;
        }
        let path = PathBuf::from("/picked/dir");
        let expected = path.clone();
        assert!(
            picker
                .pick_with(Purpose::ExcludeDir, move || Ok(Some(path)), || {})
                .is_ok()
        );
        let settled = wait_pick(&picker).expect("the worker answers");
        assert_eq!(settled.0, Purpose::ExcludeDir);
        assert_eq!(settled.1, Ok(Some(expected)));
        assert!(picker.poll().is_none(), "the slot drains once");
        assert!(
            picker
                .pick_with(Purpose::ScanRoot, || Err("boom".to_owned()), || {})
                .is_ok()
        );
        let second = wait_pick(&picker).expect("the second worker answers");
        assert_eq!(second, (Purpose::ScanRoot, Err("boom".to_owned())));
        assert!(!picker.is_busy(), "a failed pick frees the slot too");
    }

    #[test]
    fn a_wake_runs_after_the_result_lands() {
        let picker = Picker::new();
        if !Picker::supported() {
            return;
        }
        let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
        assert!(
            picker
                .pick_with(
                    Purpose::ScanRoot,
                    || Ok(None),
                    move || {
                        let _ = wake_tx.send(());
                    }
                )
                .is_ok()
        );
        assert!(wake_rx.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(wait_pick(&picker).is_some(), "the result is there to poll");
    }

    #[cfg(windows)]
    #[test]
    fn wide_bounded_refuses_an_unterminated_buffer() {
        let buffer: Vec<u16> = "C:\\Dir".encode_utf16().chain([0]).collect();
        assert_eq!(
            wide_bounded(buffer.as_ptr(), 64).as_deref(),
            Some("C:\\Dir")
        );
        // No terminator inside the bound: refuse rather than truncate. The
        // filler keeps the bounded read inside the allocation (the previous
        // 5-unit buffer with a 64-unit bound was out-of-bounds reads).
        let mut filler: Vec<u16> = "C:\\Dir".encode_utf16().collect();
        filler.resize(64, u16::from(b'x'));
        assert_eq!(wide_bounded(filler.as_ptr(), 64), None);
        assert_eq!(wide_bounded(buffer.as_ptr(), 2), None);
        assert_eq!(wide_bounded(std::ptr::null(), 64), None);
        assert_eq!(wide_bounded(buffer.as_ptr(), 0), None);
    }

    #[test]
    fn unsupported_platform_reports_a_capability_gap_not_a_crash() {
        if Picker::supported() {
            return;
        }
        let picker = Picker::new();
        assert_eq!(
            picker.pick_with(Purpose::ScanRoot, || Ok(None), || {}),
            Err(PickerError::Unsupported)
        );
        assert!(!picker.is_busy());
    }

    #[test]
    fn error_display_names_every_variant() {
        assert!(PickerError::Busy.to_string().contains("already open"));
        assert!(
            PickerError::Unsupported
                .to_string()
                .contains("no native folder picker")
        );
        assert!(
            PickerError::Unavailable("x".to_owned())
                .to_string()
                .contains("x")
        );
    }

    /// Opt-in: drives the genuine `IFileOpenDialog` and dismisses it with a
    /// posted message only, so real keyboard and mouse input are never touched.
    #[cfg(windows)]
    #[test]
    fn live_pick_folder_dismisses_the_real_dialog() {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowW, IDCANCEL, PostMessageW, WM_COMMAND,
        };
        use windows::core::HSTRING;

        if std::env::var("PS_GUI_TEST_PICKER").unwrap_or_default() != "1" {
            eprintln!("skip: set PS_GUI_TEST_PICKER=1 to drive the real folder dialog");
            return;
        }
        let picker = Picker::new();
        assert!(picker.pick(Purpose::ScanRoot, || {}).is_ok());
        let title = Purpose::ScanRoot.title();
        let wide = HSTRING::from(title.as_str());
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut hwnd = None;
        while Instant::now() < deadline {
            // SAFETY: FindWindowW reads window tables only; both strings are
            // NUL-terminated HSTRINGs (class is None = any class).
            if let Ok(found) = unsafe { FindWindowW(None, &wide) } {
                hwnd = Some(found);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let hwnd = hwnd.expect("the native folder dialog appeared with our title");
        // SAFETY: WM_COMMAND/IDCANCEL addressed to the dialog we just found; it
        // tears itself down, which is exactly the cancel path under test.
        let posted = unsafe {
            PostMessageW(
                Some(hwnd),
                WM_COMMAND,
                WPARAM(IDCANCEL.0.max(0) as usize),
                LPARAM(0),
            )
        };
        assert!(posted.is_ok(), "post IDCANCEL: {posted:?}");
        let settled = wait_pick(&picker).expect("the dialog answered");
        assert_eq!(settled.0, Purpose::ScanRoot);
        assert_eq!(settled.1, Ok(None), "cancel is not an error");
    }

    fn wait_pick(picker: &Picker) -> Option<PickResult> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(result) = picker.poll() {
                return Some(result);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}
