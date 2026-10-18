//! Global search-window hotkey (authority doc §7.4).
//!
//! Windows uses the Win32 `RegisterHotKey` fast path: a dedicated thread
//! owns a message-only window and a `GetMessageW` pump; `WM_HOTKEY`
//! forwards to a caller-provided **bounded** channel (§36 — full queue ⇒
//! drop the redundant summon, never block the pump). Other platforms use
//! `global-hotkey`, with the parsed portable key domain mapped to physical
//! key codes (doc §7.4).
//!
//! A global hotkey deliberately requires at least one modifier
//! (`alt+2` default, overridable via `PS_GUI_HOTKEY`): a bare key
//! would shadow every keystroke process-wide.

use std::fmt;

/// Default hotkey that summons the search window.
pub const DEFAULT_HOTKEY: &str = "alt+2";
/// Environment override for the hotkey spec. Parse failures fall back to
/// the default — a bad value can never crash the GUI.
pub const ENV_HOTKEY: &str = "PS_GUI_HOTKEY";

/// A hotkey modifier understood by the parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModKey {
    Control,
    Alt,
    Shift,
    Win,
}

/// Fixed canonical modifier order for display/iteration.
const MOD_ORDER: [ModKey; 4] = [ModKey::Control, ModKey::Alt, ModKey::Shift, ModKey::Win];

/// Small modifier bitset. The bit values match the Win32 `MOD_*` constants
/// exactly (alt=0x01, control=0x02, shift=0x04, win=0x08) so a Win32
/// modifier mask is a straight cast — no mapping table at the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ModMask(u8);

impl ModMask {
    const fn empty() -> Self {
        Self(0)
    }

    fn bit(key: ModKey) -> u8 {
        match key {
            ModKey::Alt => 0x01,
            ModKey::Control => 0x02,
            ModKey::Shift => 0x04,
            ModKey::Win => 0x08,
        }
    }

    fn contains(self, key: ModKey) -> bool {
        self.0 & Self::bit(key) != 0
    }

    fn insert(&mut self, key: ModKey) {
        self.0 |= Self::bit(key);
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Canonical iteration order: Control, Alt, Shift, Win.
    fn iter(self) -> impl Iterator<Item = ModKey> {
        MOD_ORDER.into_iter().filter(move |key| self.contains(*key))
    }

    /// Win32 `HOT_KEY_MODIFIERS` value (MOD_* bits). Windows-only: the raw
    /// numeric bits are identical by construction, so no FFI types leak.
    #[cfg(windows)]
    fn win32_bits(self) -> u32 {
        self.0 as u32
    }
}

/// Parsed hotkey spec: a Win32 virtual-key code plus a modifier set. The
/// Windows representation is retained because it is also the parser's
/// portable key domain; non-Windows adapters map it to physical key codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HotkeySpec {
    pub(crate) vk: u16,
    pub(crate) mods: ModMask,
}

impl HotkeySpec {
    /// Parses `"ctrl+alt+space"`-style specs. Case-insensitive, tolerant of
    /// stray whitespace around `+`. At least one modifier is required.
    pub fn parse(s: &str) -> Result<Self, HotkeyError> {
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        if parts.is_empty() || parts.iter().any(|part| part.is_empty()) {
            return Err(HotkeyError::Parse("empty component".into()));
        }
        let (modifier_parts, key_part) = parts.split_at(parts.len() - 1);
        let mut mods = ModMask::empty();
        for part in modifier_parts {
            let key = parse_modifier(part)
                .ok_or_else(|| HotkeyError::Parse(format!("unknown modifier: {part}")))?;
            if mods.contains(key) {
                return Err(HotkeyError::Parse(format!("duplicate modifier: {part}")));
            }
            mods.insert(key);
        }
        if mods.is_empty() {
            return Err(HotkeyError::Parse(
                "at least one modifier is required".into(),
            ));
        }
        let key_part = key_part[0];
        if parse_modifier(key_part).is_some() {
            return Err(HotkeyError::Parse(format!(
                "key cannot be a modifier: {key_part}"
            )));
        }
        let vk = parse_key(key_part)
            .ok_or_else(|| HotkeyError::Parse(format!("unknown key: {key_part}")))?;
        Ok(HotkeySpec { vk, mods })
    }

    /// Canonical form, stable across builds and human-friendly:
    /// `display(parse(s)) == s` whenever `s` is already canonical.
    pub fn display(self) -> String {
        let mut out = String::new();
        for key in self.mods.iter() {
            out.push_str(modifier_name(key));
            out.push('+');
        }
        out.push_str(&key_name(self.vk));
        out
    }
}

impl fmt::Display for HotkeySpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// Parse failures and platform/runtime registration failures (doc §31:
/// structured errors, never string-parsed).
#[derive(Debug)]
pub enum HotkeyError {
    /// Malformed spec; the message is self-describing.
    Parse(String),
    /// A Win32 call failed; `code` is the raw Windows error when available.
    Register {
        api: &'static str,
        code: Option<i32>,
    },
    /// The pump thread could not be spawned or died before reporting.
    Thread(String),
}

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotkeyError::Parse(msg) => write!(f, "invalid hotkey spec: {msg}"),
            HotkeyError::Register { api, code } => match code {
                Some(code) => write!(f, "{api} failed: error {code}"),
                None => write!(f, "{api} failed"),
            },
            HotkeyError::Thread(msg) => write!(f, "hotkey worker: {msg}"),
        }
    }
}

impl std::error::Error for HotkeyError {}

fn parse_modifier(part: &str) -> Option<ModKey> {
    match part.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(ModKey::Control),
        "alt" => Some(ModKey::Alt),
        "shift" => Some(ModKey::Shift),
        "win" | "super" | "meta" | "cmd" => Some(ModKey::Win),
        _ => None,
    }
}

fn modifier_name(key: ModKey) -> &'static str {
    match key {
        ModKey::Control => "ctrl",
        ModKey::Alt => "alt",
        ModKey::Shift => "shift",
        ModKey::Win => "win",
    }
}

/// Canonical display name for a virtual-key code. Only codes the parser can
/// produce are exercised in round-trips; `?` marks an out-of-domain code
/// (defensive, so `display` is total).
fn key_name(vk: u16) -> String {
    match vk {
        0x20 => "space".to_owned(),
        0x0D => "enter".to_owned(),
        0x09 => "tab".to_owned(),
        0x1B => "escape".to_owned(),
        0x08 => "backspace".to_owned(),
        0x2E => "delete".to_owned(),
        0x2D => "insert".to_owned(),
        0x24 => "home".to_owned(),
        0x23 => "end".to_owned(),
        0x21 => "pageup".to_owned(),
        0x22 => "pagedown".to_owned(),
        0x25 => "left".to_owned(),
        0x26 => "up".to_owned(),
        0x27 => "right".to_owned(),
        0x28 => "down".to_owned(),
        0xBD => "-".to_owned(),
        0xBB => "=".to_owned(),
        0xDB => "[".to_owned(),
        0xDD => "]".to_owned(),
        0xBA => ";".to_owned(),
        0xDE => "'".to_owned(),
        0xC0 => "`".to_owned(),
        0xBC => ",".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xDC => "\\".to_owned(),
        0x41..=0x5A => ((vk as u8 as char).to_ascii_lowercase()).to_string(),
        0x30..=0x39 => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("f{}", vk - 0x70 + 1),
        _ => "?".to_owned(),
    }
}

fn parse_key(part: &str) -> Option<u16> {
    let lower = part.to_ascii_lowercase();
    match lower.as_str() {
        "space" => return Some(0x20),
        "enter" | "return" => return Some(0x0D),
        "tab" => return Some(0x09),
        "esc" | "escape" => return Some(0x1B),
        "backspace" => return Some(0x08),
        "delete" | "del" => return Some(0x2E),
        "insert" | "ins" => return Some(0x2D),
        "home" => return Some(0x24),
        "end" => return Some(0x23),
        "pageup" | "pgup" => return Some(0x21),
        "pagedown" | "pgdn" => return Some(0x22),
        "up" => return Some(0x26),
        "down" => return Some(0x28),
        "left" => return Some(0x25),
        "right" => return Some(0x27),
        "-" => return Some(0xBD),
        "=" => return Some(0xBB),
        "[" => return Some(0xDB),
        "]" => return Some(0xDD),
        ";" => return Some(0xBA),
        "'" => return Some(0xDE),
        "`" => return Some(0xC0),
        "," => return Some(0xBC),
        "." => return Some(0xBE),
        "/" => return Some(0xBF),
        "\\" => return Some(0xDC),
        _ => {}
    }
    // ASCII alphanumerics: '0'..'9' and lowercase letters map to VK codes
    // (uppercase-letter VK == uppercase letter ASCII code, digits == ASCII).
    let bytes = lower.as_bytes();
    if bytes.len() == 1 {
        let c = bytes[0];
        if c.is_ascii_digit() {
            return Some(c as u16);
        }
        if c.is_ascii_lowercase() {
            return Some(c as u16 - 0x20);
        }
        return None;
    }
    // f1..=f24 → VK_F1(0x70)..VK_F24(0x87).
    if let Some(suffix) = lower.strip_prefix('f')
        && let Ok(n) = suffix.parse::<u16>()
        && (1..=24).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    None
}

/// Precedence for the live chord: an explicit `PS_GUI_HOTKEY` wins over
/// the value saved in `gui-settings.toml`, which wins over the documented
/// default. The environment variable is the escape hatch for a chord another
/// program already owns (and what the WinAPI harness drives), so the saved
/// setting must never silently shadow it.
pub fn effective_spec(env_raw: Option<&str>, saved: &str) -> HotkeySpec {
    if let Some(raw) = env_raw {
        match HotkeySpec::parse(raw) {
            Ok(spec) => return spec,
            Err(err) => eprintln!(
                "ps-gui: bad {ENV_HOTKEY}={raw} ({err}); ignoring the environment override"
            ),
        }
    }
    match HotkeySpec::parse(saved) {
        Ok(spec) => spec,
        Err(err) => {
            eprintln!("ps-gui: saved hotkey {saved:?} rejected ({err}); using {DEFAULT_HOTKEY}");
            default_spec_unchecked()
        }
    }
}

fn default_spec_unchecked() -> HotkeySpec {
    // The default is a compile-time constant that always parses.
    HotkeySpec::parse(DEFAULT_HOTKEY).expect("default hotkey must parse")
}

/// Compares a saved canonical (or user-edited) chord with the incoming spec.
pub(crate) fn same_spec(saved: &str, next: &HotkeySpec) -> bool {
    HotkeySpec::parse(saved).is_ok_and(|saved| saved == *next)
}

/// Live global hotkey. Registration degrades gracefully on any failure (the
/// caller keeps the tray as the summon surface, never crashes).
pub struct GlobalHotkey {
    #[cfg(windows)]
    inner: windows_impl::HotkeyHandle,
    #[cfg(not(windows))]
    inner: global_impl::HotkeyHandle,
    #[cfg(windows)]
    join: Option<std::thread::JoinHandle<()>>,
}

impl GlobalHotkey {
    /// Registers `spec`; every press forwards `()` on `on_press` (bounded,
    /// coalescing — §36). On any failure returns `Err` and the GUI degrades
    /// to tray-only.
    pub fn register(
        spec: HotkeySpec,
        on_press: std::sync::mpsc::SyncSender<()>,
    ) -> Result<Self, HotkeyError> {
        register_impl(spec, on_press)
    }
}

#[cfg(windows)]
fn register_impl(
    spec: HotkeySpec,
    on_press: std::sync::mpsc::SyncSender<()>,
) -> Result<GlobalHotkey, HotkeyError> {
    let (inner, join) = windows_impl::register(spec, on_press)?;
    Ok(GlobalHotkey {
        inner,
        join: Some(join),
    })
}

#[cfg(not(windows))]
fn register_impl(
    spec: HotkeySpec,
    on_press: std::sync::mpsc::SyncSender<()>,
) -> Result<GlobalHotkey, HotkeyError> {
    let inner = global_impl::register(spec, on_press)?;
    Ok(GlobalHotkey { inner })
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            // Post WM_QUIT to the pump thread, then join it (window
            // teardown happens on the creating thread inside the pump).
            windows_impl::shutdown(&self.inner);
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

#[cfg(not(windows))]
mod global_impl {
    use std::sync::{Mutex, OnceLock};

    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

    use super::{HotkeyError, HotkeySpec};

    /// One mutable event sink. The crate has one process-wide event handler;
    /// keeping registration state here prevents an old hotkey's Drop from
    /// stealing events destined for a just-registered replacement.
    struct ActiveState {
        generation: u64,
        active: Option<ActiveRegistration>,
    }

    struct ActiveRegistration {
        id: u32,
        sender: std::sync::mpsc::SyncSender<()>,
    }

    fn active_state() -> &'static Mutex<ActiveState> {
        static ACTIVE: OnceLock<Mutex<ActiveState>> = OnceLock::new();
        ACTIVE.get_or_init(|| {
            Mutex::new(ActiveState {
                generation: 0,
                active: None,
            })
        })
    }

    pub struct HotkeyHandle {
        manager: GlobalHotKeyManager,
        hotkey: HotKey,
        generation: u64,
    }

    pub fn register(
        spec: HotkeySpec,
        on_press: std::sync::mpsc::SyncSender<()>,
    ) -> Result<HotkeyHandle, HotkeyError> {
        let hotkey = external_hotkey(spec)?;
        install_event_handler();
        let state = active_state();
        let mut guard = state
            .lock()
            .map_err(|_| HotkeyError::Thread("global hotkey state poisoned".to_owned()))?;
        guard.generation = guard
            .generation
            .checked_add(1)
            .ok_or_else(|| HotkeyError::Thread("global hotkey generation overflow".to_owned()))?;
        let generation = guard.generation;
        guard.active = Some(ActiveRegistration {
            id: hotkey.id(),
            sender: on_press,
        });

        let manager = GlobalHotKeyManager::new().map_err(|err| {
            if let Ok(mut guard) = state.lock()
                && guard.generation == generation
            {
                guard.active = None;
            }
            global_error("GlobalHotKeyManager::new")(err)
        })?;
        let registered = manager.register(hotkey);
        if let Err(err) = registered {
            if let Ok(mut guard) = state.lock()
                && guard.generation == generation
            {
                guard.active = None;
            }
            return Err(global_error("GlobalHotKeyManager::register")(err));
        }

        Ok(HotkeyHandle {
            manager,
            hotkey,
            generation,
        })
    }

    fn install_event_handler() {
        static INSTALLED: OnceLock<()> = OnceLock::new();
        INSTALLED.get_or_init(|| {
            let state = active_state();
            GlobalHotKeyEvent::set_event_handler(Some(move |event| {
                if event.state() != HotKeyState::Pressed {
                    return;
                }
                let Ok(guard) = state.lock() else {
                    return;
                };
                if let Some(active) = &guard.active
                    && active.id == event.id()
                {
                    let _ = active.sender.try_send(());
                }
            }));
        });
    }

    fn external_hotkey(spec: HotkeySpec) -> Result<HotKey, HotkeyError> {
        let mut modifiers = Modifiers::empty();
        if spec.mods.contains(ModKey::Alt) {
            modifiers |= Modifiers::ALT;
        }
        if spec.mods.contains(ModKey::Control) {
            modifiers |= Modifiers::CONTROL;
        }
        if spec.mods.contains(ModKey::Shift) {
            modifiers |= Modifiers::SHIFT;
        }
        if spec.mods.contains(ModKey::Win) {
            modifiers |= Modifiers::SUPER;
        }
        Ok(HotKey::new(Some(modifiers), key_code(spec.vk)?))
    }

    fn key_code(vk: u16) -> Result<Code, HotkeyError> {
        let name = match vk {
            0x20 => "Space",
            0x0D => "Enter",
            0x09 => "Tab",
            0x1B => "Escape",
            0x08 => "Backspace",
            0x2E => "Delete",
            0x2D => "Insert",
            0x24 => "Home",
            0x23 => "End",
            0x21 => "PageUp",
            0x22 => "PageDown",
            0x25 => "ArrowLeft",
            0x26 => "ArrowUp",
            0x27 => "ArrowRight",
            0x28 => "ArrowDown",
            0xBD => "Minus",
            0xBB => "Equal",
            0xDB => "BracketLeft",
            0xDD => "BracketRight",
            0xBA => "Semicolon",
            0xDE => "Quote",
            0xC0 => "Backquote",
            0xBC => "Comma",
            0xBE => "Period",
            0xBF => "Slash",
            0xDC => "Backslash",
            0x30..=0x39 => return code_from_name(&format!("Digit{}", vk - 0x30)),
            0x41..=0x5A => {
                return code_from_name(&format!("Key{}", (vk as u8 - b'A' + b'A') as char));
            }
            0x70..=0x87 => return code_from_name(&format!("F{}", vk - 0x70 + 1)),
            _ => return Err(HotkeyError::Thread("unmapped virtual key".into())),
        };
        code_from_name(name)
    }

    fn code_from_name(name: &str) -> Result<Code, HotkeyError> {
        name.parse::<Code>()
            .map_err(|_| HotkeyError::Thread(format!("unmapped key code: {name}")))
    }

    fn global_error(api: &'static str) -> impl Fn(global_hotkey::Error) -> HotkeyError {
        move |err| {
            let code = match &err {
                global_hotkey::Error::OsError(io) => io.raw_os_error(),
                _ => None,
            };
            HotkeyError::Register { api, code }
        }
    }

    impl Drop for HotkeyHandle {
        fn drop(&mut self) {
            if let Err(err) = self.manager.unregister(self.hotkey) {
                eprintln!(
                    "ps-gui: failed to unregister global hotkey {}: {err}",
                    self.hotkey
                );
            }
            if let Ok(mut guard) = active_state().lock()
                && guard.generation == self.generation
            {
                guard.active = None;
            }
        }
    }
}

/// The live hotkey pump window address plus its message id, published so the
/// background WinAPI harness can post `WM_HOTKEY` into our own pump (场景 T)
/// with no real input and no global hook.
#[cfg(windows)]
pub(crate) use windows_impl::{HOTKEY_ID, live_hwnd_addr};

#[cfg(windows)]
mod windows_impl {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{SyncSender, sync_channel};

    use windows_sys::Win32::Foundation::{HWND, WPARAM};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    use super::{HotkeyError, HotkeySpec};

    /// Process-local hotkey id ("PS 2026" marker). Exactly one global hotkey
    /// exists per process, so a fixed id with a per-thread registration is
    /// unambiguous.
    pub(crate) const HOTKEY_ID: i32 = 0x5047_2026;

    /// Message-only window receiving `WM_HOTKEY`; owned by the pump thread.
    pub struct HotkeyHandle {
        hwnd: HWND,
    }

    impl HotkeyHandle {
        #[cfg(test)]
        pub(crate) fn hwnd(&self) -> HWND {
            self.hwnd
        }
    }

    /// Process-global address of the one live pump window. The in-process
    /// WinAPI harness posts a `WM_HOTKEY` into the pump to prove doc 场景 T
    /// ("hidden launcher still answers the hotkey") without touching the
    /// user's real keyboard, so the address is published for exactly the
    /// lifetime of one registration.
    static PUMP_HWND: AtomicUsize = AtomicUsize::new(0);

    /// Publishes `hwnd` as the live pump window (last successful registration
    /// wins, which is what 场景 85 re-binding needs).
    pub(super) fn publish(slot: &AtomicUsize, hwnd: usize) {
        slot.store(hwnd, Ordering::Release);
    }

    /// Clears the slot only while it still holds `hwnd`, so a retiring pump can
    /// never wipe a newer registration published after it stopped pumping.
    pub(super) fn clear_if_current(slot: &AtomicUsize, hwnd: usize) {
        let _ = slot.compare_exchange(hwnd, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    /// Reads the published address; `0` means "no live pump".
    pub(super) fn read_slot(slot: &AtomicUsize) -> Option<usize> {
        match slot.load(Ordering::Acquire) {
            0 => None,
            addr => Some(addr),
        }
    }

    /// The live pump window address, or `None` while no hotkey is registered.
    /// Reported as a plain `usize`: the value is only meaningful together with
    /// an `IsWindow` check on the reading thread, and `HWND` is not `Send`.
    pub(crate) fn live_hwnd_addr() -> Option<usize> {
        read_slot(&PUMP_HWND)
    }

    /// Spawns the pump thread and waits (bounded) for it to report either a
    /// live window or a registration failure.
    pub fn register(
        spec: HotkeySpec,
        on_press: SyncSender<()>,
    ) -> Result<(HotkeyHandle, std::thread::JoinHandle<()>), HotkeyError> {
        // HWND is `*mut c_void` (not Send); cross the thread boundary as a
        // plain per-process address value instead.
        let (startup_tx, startup_rx) = sync_channel::<Result<usize, HotkeyError>>(1);
        let join = std::thread::Builder::new()
            .name("ps-gui-hotkey".into())
            .spawn(move || pump_thread(spec, on_press, startup_tx))
            .map_err(|err| HotkeyError::Thread(format!("spawn: {err}")))?;
        let hwnd = match startup_rx.recv() {
            Ok(Ok(addr)) => addr as HWND,
            Ok(Err(err)) => {
                // The thread cleaned up after itself; just rejoin it.
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                // Sender dropped without a report: the thread died before
                // startup. Report Thread, not a fabricated Win32 error.
                let _ = join.join();
                return Err(HotkeyError::Thread("worker died before startup".into()));
            }
        };
        Ok((HotkeyHandle { hwnd }, join))
    }

    /// Runs entirely on the pump thread: create the message-only window,
    /// register the hotkey, report readiness, then pump until `WM_QUIT`.
    fn pump_thread(
        spec: HotkeySpec,
        on_press: SyncSender<()>,
        startup: SyncSender<Result<usize, HotkeyError>>,
    ) {
        // SAFETY: GetCurrentThread returns a pseudo-handle valid on this
        // thread; SetThreadPriority only adjusts its scheduling priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        // SAFETY: this dedicated thread is the one that will pump the
        // message-only window for its whole lifetime.
        let hwnd = match unsafe { create_message_window() } {
            Ok(hwnd) => hwnd,
            Err(err) => {
                let _ = startup.send(Err(err));
                return;
            }
        };
        if let Err(err) = unsafe { register_hotkey(hwnd, HOTKEY_ID, spec) } {
            // SAFETY: window created just above, discarded on this thread.
            unsafe { wm::DestroyWindow(hwnd) };
            let _ = startup.send(Err(err));
            return;
        }
        // Publish before reporting readiness: any reader that sees the window
        // also sees a registered hotkey behind it.
        publish(&PUMP_HWND, hwnd as usize);
        if startup.send(Ok(hwnd as usize)).is_err() {
            // Caller already gone (register returned early): unwind.
            clear_if_current(&PUMP_HWND, hwnd as usize);
            // SAFETY: this thread owns the window it created.
            unsafe {
                KeyboardAndMouse::UnregisterHotKey(hwnd, HOTKEY_ID);
                wm::DestroyWindow(hwnd);
            }
            return;
        }
        pump_loop(HOTKEY_ID, &on_press);
        // Retire the publication before teardown so nobody posts into a window
        // that is about to be destroyed (and a newer registration survives).
        clear_if_current(&PUMP_HWND, hwnd as usize);
        // SAFETY: pump_loop returned because a WM_QUIT landed in this
        // thread's queue; unregister + destroy run here, on the thread that
        // created the window, where teardown is legal.
        unsafe {
            KeyboardAndMouse::UnregisterHotKey(hwnd, HOTKEY_ID);
            wm::DestroyWindow(hwnd);
        }
    }

    /// Creates a message-only window on the system `STATIC` class (always
    /// registered; `hInstance` is ignored for system classes, so `null`).
    ///
    /// SAFETY: caller guarantees this thread will pump the window; the
    /// "STATIC" class is process-registered by the OS; HWND_MESSAGE makes it
    /// message-only.
    pub(crate) unsafe fn create_message_window() -> Result<HWND, HotkeyError> {
        let hwnd = unsafe {
            wm::CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                std::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                wm::HWND_MESSAGE,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(HotkeyError::Register {
                api: "CreateWindowExW",
                code: std::io::Error::last_os_error().raw_os_error(),
            });
        }
        Ok(hwnd)
    }

    /// SAFETY: `hwnd` must be a live window owned by the calling thread;
    /// `spec` must be a parser-validated spec. MOD_NOREPEAT requires
    /// Windows 7+; on older systems the call fails harmlessly and the caller
    /// degrades to tray-only.
    pub(crate) unsafe fn register_hotkey(
        hwnd: HWND,
        id: i32,
        spec: HotkeySpec,
    ) -> Result<(), HotkeyError> {
        let modifiers = spec.mods.win32_bits() | KeyboardAndMouse::MOD_NOREPEAT;
        // SAFETY: FFI call into user32; arguments validated by this module's
        // own parsing; id is a per-thread-unique constant.
        let ok = unsafe { KeyboardAndMouse::RegisterHotKey(hwnd, id, modifiers, spec.vk as u32) };
        if ok == 0 {
            return Err(HotkeyError::Register {
                api: "RegisterHotKey",
                code: std::io::Error::last_os_error().raw_os_error(),
            });
        }
        Ok(())
    }

    /// `GetMessageW` pump: forwards `WM_HOTKEY` (with our id) to the press
    /// channel; returns when `GetMessageW` yields `WM_QUIT` (0) or an error
    /// (-1). Never drains the queue beyond one message per turn. A full
    /// press queue drops the redundant summon (§36: drop stale).
    fn pump_loop(id: i32, on_press: &SyncSender<()>) {
        loop {
            let mut msg = wm::MSG::default();
            // SAFETY: `msg` outlives the call; a null hwnd filter receives
            // every message for this thread, which owns the hotkey window.
            let received = unsafe { wm::GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if received <= 0 {
                // 0 → WM_QUIT (shutdown); -1 → error (also shutdown).
                return;
            }
            if msg.message == wm::WM_HOTKEY && msg.wParam == id as WPARAM {
                // The pump thread already owns the OS event that proves the
                // summon was requested. Showing here removes one thread hop;
                // the bounded channel only synchronizes egui state afterwards.
                crate::winapi::os_summon_visible_window();
                let _ = on_press.try_send(());
            }
        }
    }

    /// Post `WM_QUIT` to the pump thread's queue (the thread tidies its own
    /// window); idempotent and non-blocking.
    pub fn shutdown(handle: &HotkeyHandle) {
        // SAFETY: PostMessageW to a live hwnd is thread-safe; if the pump
        // already exited, the call just fails harmlessly.
        unsafe { wm::PostMessageW(handle.hwnd, wm::WM_QUIT, 0, 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUND_TRIP: &[&str] = &[
        "alt+2",
        "ctrl+shift+a",
        "alt+9",
        "win+f24",
        "ctrl+alt+shift+win+enter",
        "ctrl+tab",
        "alt+escape",
        "shift+f1",
        "ctrl+[",
        "alt+;",
        "ctrl+backspace",
        "ctrl+.",
    ];

    #[test]
    fn parse_default_hotkey_is_expected() {
        let spec = HotkeySpec::parse(DEFAULT_HOTKEY).unwrap();
        assert_eq!(spec.vk, 0x32); // VK_2
        assert_eq!(spec.mods.0, 0x01); // alt
        assert_eq!(spec.display(), DEFAULT_HOTKEY);
    }

    #[test]
    fn parse_is_case_insensitive_and_trims_whitespace() {
        for raw in ["  Ctrl+Alt+Space ", "cTrL+A", "SHIFT+F12", "control+return"] {
            assert!(HotkeySpec::parse(raw).is_ok(), "should accept {raw:?}");
        }
        // Key aliases normalize to their canonical vk.
        assert_eq!(HotkeySpec::parse("ctrl+return").unwrap().vk, 0x0D);
        assert_eq!(HotkeySpec::parse("ctrl+esc").unwrap().vk, 0x1B);
        // Modifier aliases normalize to canonical names (single Win here).
        assert_eq!(
            HotkeySpec::parse("super+shift+alt+ctrl+a")
                .unwrap()
                .display(),
            "ctrl+alt+shift+win+a"
        );
    }

    #[test]
    fn parse_round_trips_canonical_specs() {
        for raw in ROUND_TRIP {
            let spec = HotkeySpec::parse(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
            let rendered = spec.display();
            let again = HotkeySpec::parse(&rendered).unwrap_or_else(|e| panic!("{rendered}: {e}"));
            assert_eq!(again, spec, "round trip of {raw:?}");
            assert_eq!(rendered, *raw, "canonical rendering of {raw:?}");
        }
    }

    #[test]
    fn parse_maps_key_tokens_to_vk() {
        let cases: &[(&str, u16)] = &[
            ("ctrl+a", 0x41),
            ("ctrl+z", 0x5A),
            ("alt+0", 0x30),
            ("alt+9", 0x39),
            ("ctrl+f1", 0x70),
            ("ctrl+f24", 0x87),
            ("ctrl+space", 0x20),
            ("ctrl+enter", 0x0D),  // "return" alias covered in the alias test
            ("ctrl+escape", 0x1B), // "esc" alias covered in the alias test
            ("ctrl+tab", 0x09),
            ("ctrl+backspace", 0x08),
            ("ctrl+delete", 0x2E),
            ("ctrl+insert", 0x2D),
            ("ctrl+home", 0x24),
            ("ctrl+end", 0x23),
            ("ctrl+pageup", 0x21),
            ("ctrl+pagedown", 0x22),
            ("ctrl+up", 0x26),
            ("ctrl+down", 0x28),
            ("ctrl+left", 0x25),
            ("ctrl+right", 0x27),
            ("ctrl+-", 0xBD),
            ("ctrl+=", 0xBB),
            ("ctrl+[", 0xDB),
            ("ctrl+]", 0xDD),
            ("ctrl+;", 0xBA),
            ("ctrl+'", 0xDE),
            ("ctrl+`", 0xC0),
            ("ctrl+,", 0xBC),
            ("ctrl+.", 0xBE),
            ("ctrl+/", 0xBF),
            ("ctrl+\\", 0xDC),
        ];
        for (raw, vk) in cases {
            let spec = HotkeySpec::parse(raw).unwrap_or_else(|e| panic!("{raw}: {e}"));
            assert_eq!(spec.vk, *vk, "vk of {raw}");
            assert_eq!(spec.display(), *raw, "canonical display of {raw}");
        }
    }

    #[test]
    fn parse_rejects_invalid_specs() {
        let bad: &[&str] = &[
            "",
            "space",              // no modifier
            "ctrl+alt",           // key is a modifier
            "ctrl+unknown",       // unknown key
            "unknown+ctrl+a",     // unknown modifier
            "ctrl++x",            // empty component
            "ctrl+ctrl+a",        // duplicate modifier
            "ctrl+alt+shift+win", // trailing modifier as key
            "ctrl+ü",             // non-ascii key
            "+ctrl+a",            // leading empty component
        ];
        for raw in bad {
            assert!(
                HotkeySpec::parse(raw).is_err(),
                "should reject {raw:?} (got {:?})",
                HotkeySpec::parse(raw)
            );
        }
    }

    #[test]
    fn modmask_bit_ops_and_order() {
        let mut mask = ModMask::empty();
        assert!(mask.is_empty());
        for key in MOD_ORDER {
            assert!(!mask.contains(key));
        }
        mask.insert(ModKey::Win);
        mask.insert(ModKey::Alt);
        assert!(!mask.is_empty());
        assert!(mask.contains(ModKey::Win) && mask.contains(ModKey::Alt));
        assert!(!mask.contains(ModKey::Shift));
        // Iteration is canonical regardless of insertion order.
        assert_eq!(
            mask.iter().collect::<Vec<_>>(),
            vec![ModKey::Alt, ModKey::Win]
        );
        #[cfg(windows)]
        assert_eq!(mask.win32_bits(), 0x01 | 0x08);
    }

    #[test]
    fn effective_spec_prefers_env_then_saved_then_default() {
        let default = HotkeySpec::parse(DEFAULT_HOTKEY).unwrap();
        let f9 = HotkeySpec::parse("ctrl+alt+f9").unwrap();
        // No override: the saved chord wins over the documented default.
        assert_eq!(effective_spec(None, "ctrl+alt+f9"), f9);
        // An explicit valid override beats the saved chord.
        assert_eq!(effective_spec(Some("ctrl+alt+F9"), "ctrl+shift+f10"), f9);
        // An unusable override falls through to the saved chord.
        assert_eq!(effective_spec(Some("not a valid spec"), "ctrl+alt+f9"), f9);
        // An unusable saved chord falls through to the default.
        assert_eq!(
            effective_spec(Some("not a valid spec"), "also invalid"),
            default
        );
        assert_eq!(effective_spec(None, "also invalid"), default);
    }

    #[test]
    fn same_spec_ignores_case_whitespace_and_rejects_invalid_saved_specs() {
        let next = HotkeySpec::parse("ctrl+alt+f2").unwrap();
        assert!(same_spec(" CTRL+alt+F2 ", &next));
        assert!(!same_spec("ctrl+alt+f3", &next));
        assert!(!same_spec("not a chord", &next));
    }

    #[test]
    fn error_display_is_explicit() {
        assert!(
            HotkeyError::Parse("boom".into())
                .to_string()
                .contains("boom")
        );
        let register = HotkeyError::Register {
            api: "TestApi",
            code: Some(5),
        };
        assert!(register.to_string().contains("TestApi"));
        assert!(register.to_string().contains("5"));
        assert!(
            HotkeyError::Thread("boom".into())
                .to_string()
                .contains("boom")
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_spec_maps_to_physical_codes() {
        let spec = HotkeySpec::parse("ctrl+alt+2").unwrap();
        let hotkey = global_impl::external_hotkey(spec).unwrap();
        assert_eq!(
            hotkey.id(),
            global_impl::external_hotkey(spec).unwrap().id()
        );

        assert!(global_impl::key_code(b'2').is_ok());
        assert!(matches!(
            global_impl::key_code(0xFFFF),
            Err(HotkeyError::Thread(message)) if message.contains("unmapped virtual key")
        ));
    }
}

#[cfg(all(test, windows))]
mod win_tests {
    use super::windows_impl::{clear_if_current, publish, read_slot};
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Win32::UI::Input::KeyboardAndMouse;
    use windows_sys::Win32::UI::WindowsAndMessaging as wm;

    /// Spec for the round-trip test (F24 — extremely unlikely to be held by
    /// another app). Each live test uses a distinct combination so two tests
    /// running in parallel never contend for the same global hotkey.
    fn round_trip_spec() -> HotkeySpec {
        HotkeySpec::parse("ctrl+alt+shift+win+f24").unwrap()
    }

    fn duplicate_spec() -> HotkeySpec {
        HotkeySpec::parse("ctrl+alt+shift+win+f23").unwrap()
    }

    #[test]
    fn pump_slot_tracks_exactly_one_live_registration() {
        // The CAS contract behind `PUMP_HWND`, exercised on a local slot so the
        // process-global one stays free for the live tests.
        let slot = AtomicUsize::new(0);
        assert_eq!(read_slot(&slot), None);
        publish(&slot, 0x1000);
        assert_eq!(read_slot(&slot), Some(0x1000));
        // A stale pump must never wipe a newer registration (settings re-bind).
        clear_if_current(&slot, 0x2000);
        assert_eq!(read_slot(&slot), Some(0x1000));
        clear_if_current(&slot, 0x1000);
        assert_eq!(read_slot(&slot), None);
    }

    #[test]
    fn live_registration_publishes_the_pump_address_and_retires_it() {
        let (tx, _rx) = mpsc::sync_channel(8);
        let hotkey = GlobalHotkey::register(publish_spec(), tx).expect("register rare hotkey");
        let mine = hotkey.inner.hwnd() as usize;
        assert_ne!(mine, 0, "a registered pump window has a real address");
        // Another live test may have published later (last writer wins), so the
        // honest assertion is "a pump is published" plus "it is our window or a
        // newer one", never strict equality under parallel test threads.
        assert!(
            live_hwnd_addr().is_some(),
            "a live registration must publish the pump address"
        );
        drop(hotkey);
        assert_ne!(
            live_hwnd_addr(),
            Some(mine),
            "teardown must retire our own address"
        );
    }

    /// Spec for the publication test; distinct from every other live hotkey so
    /// parallel tests never contend for the same global registration.
    fn publish_spec() -> HotkeySpec {
        HotkeySpec::parse("ctrl+alt+shift+win+f21").unwrap()
    }

    #[test]
    fn live_round_trip_forwards_wm_hotkey_and_cleans_up() {
        let (tx, rx) = mpsc::sync_channel(8);
        let hotkey = GlobalHotkey::register(round_trip_spec(), tx).expect("register rare hotkey");
        let hwnd = hotkey.inner.hwnd();
        // Deliver the hotkey message through the REAL Win32 queue (not a
        // mock): a posted WM_HOTKEY with our id must reach the pump thread.
        let posted =
            unsafe { wm::PostMessageW(hwnd, wm::WM_HOTKEY, windows_impl::HOTKEY_ID as usize, 0) };
        assert_ne!(posted, 0, "PostMessageW to the hotkey window must succeed");
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "pump thread must forward the hotkey press"
        );
        // Idempotent shutdown: posting WM_QUIT twice must not panic, and the
        // second post targets a window the pump thread may already have
        // destroyed (fails harmlessly).
        windows_impl::shutdown(&hotkey.inner);
        windows_impl::shutdown(&hotkey.inner);
        // Drop then joins the pump thread (bounded teardown).
    }

    /// Spec for the OS-rejection test (F22). Distinct combinations for every
    /// live test so parallel execution never contends on one global hotkey.
    fn reserved_spec() -> HotkeySpec {
        HotkeySpec::parse("ctrl+alt+shift+win+f22").unwrap()
    }

    #[test]
    fn live_register_triggers_os_rejection_and_degrades() {
        // Real rejection through the PUBLIC entry: pre-reserving the combo on
        // this thread makes the OS reject it system-wide (hotkey combinations
        // are globally unique), so GlobalHotkey on a fresh pump thread must
        // hit RegisterHotKey failure, unwind its window, join the thread and
        // return the structured error — the exact path the GUI uses to
        // degrade to tray-only.
        let hwnd = unsafe { windows_impl::create_message_window().expect("message window") };
        let spec = reserved_spec();
        // SAFETY: hwnd is a live message-only window owned by this thread.
        let reserved =
            unsafe { windows_impl::register_hotkey(hwnd, windows_impl::HOTKEY_ID, spec) };
        if reserved.is_err() {
            // Session cannot register hotkeys at all (e.g. CI before logon):
            // graceful skip, matching ps-fs live-Win32 test conventions.
            // SAFETY: same thread owns hwnd.
            unsafe { wm::DestroyWindow(hwnd) };
            eprintln!("skip: cannot pre-reserve the combo on this session");
            return;
        }
        let (tx, _rx) = mpsc::sync_channel(8);
        let result = GlobalHotkey::register(spec, tx);
        // SAFETY: release our reservation and the window on this thread.
        unsafe {
            KeyboardAndMouse::UnregisterHotKey(hwnd, windows_impl::HOTKEY_ID);
            wm::DestroyWindow(hwnd);
        }
        let err = result
            .err()
            .expect("pump-thread registration must fail while the combo is reserved");
        match err {
            HotkeyError::Register { api, code } => {
                assert_eq!(api, "RegisterHotKey");
                assert_eq!(code, Some(1409)); // ERROR_HOTKEY_ALREADY_REGISTERED
            }
            other => panic!("expected structured Register error, got {other}"),
        }
    }

    #[test]
    fn live_duplicate_registration_on_same_thread_errors() {
        // Real API error path: registering the same hotkey id twice on one
        // thread fails with ERROR_HOTKEY_ALREADY_REGISTERED. Gracefully skip
        // when the session cannot register hotkeys at all (e.g. CI before
        // logon), matching ps-fs live-Win32 test conventions.
        let hwnd = unsafe { windows_impl::create_message_window().expect("message window") };
        let spec = duplicate_spec();
        // SAFETY: hwnd is a live message-only window on this test thread.
        let first = unsafe { windows_impl::register_hotkey(hwnd, windows_impl::HOTKEY_ID, spec) };
        let second_err = if first.is_ok() {
            // SAFETY: same window/thread as the successful first call.
            Some(unsafe { windows_impl::register_hotkey(hwnd, windows_impl::HOTKEY_ID, spec) })
        } else {
            None
        };
        // SAFETY: release the registration (if any) and the window on this
        // thread before asserting.
        unsafe {
            KeyboardAndMouse::UnregisterHotKey(hwnd, windows_impl::HOTKEY_ID);
            wm::DestroyWindow(hwnd);
        }
        let Some(second) = second_err else {
            eprintln!("skip: RegisterHotKey unavailable on this session");
            return;
        };
        let err = second.expect_err("second registration on the same thread must fail");
        match err {
            HotkeyError::Register { api, code } => {
                assert_eq!(api, "RegisterHotKey");
                assert_eq!(code, Some(1409)); // ERROR_HOTKEY_ALREADY_REGISTERED
            }
            _ => panic!("expected structured Register error, got {err}"),
        }
    }
}
