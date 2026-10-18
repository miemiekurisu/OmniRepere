//! settings - GUI-local persisted preferences (v1.2 S29/S83/S85).
//!
//! Scope discipline: the GUI owns NO business authority, so this file only
//! holds presentation/interaction preferences plus the *GUI-side* exclude
//! list. Index roots stay in the daemon (via `Request::AddRoot` & friends).
//!
//! Hard bounds (AGENTS.md 1/15/26): <= 64 exclude entries, <= 4096 chars per
//! entry, <= 512 chars for a custom terminal command, file <= 64 KiB. Loading
//! NEVER fails: a corrupt/oversize/unknown-shaped file yields defaults plus a
//! one-line warning that the Settings panel can surface.

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// File name inside `data.data_dir` (never next to the executable).
pub const SETTINGS_FILE: &str = "gui-settings.toml";
/// Temporary name used for the atomic write.
const TMP_SUFFIX: &str = ".tmp";
/// Maximum accepted settings file size in bytes (OOM guard, AGENTS.md S26).
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// Maximum number of exclude rules.
pub const MAX_EXCLUDE_DIRS: usize = 64;
/// Maximum characters per exclude rule.
pub const MAX_PATH_CHARS: usize = 4_096;
/// Maximum characters for a persisted hotkey chord.
pub const MAX_HOTKEY_CHARS: usize = 64;
/// Maximum characters for a custom terminal command line.
pub const MAX_TERMINAL_CHARS: usize = 512;
pub const MAX_RESULTS: usize = 200;
pub const MAX_COALESCE_MS: u64 = 200;
const MAX_VIDEO_ASR_SECONDS: u64 = 3_600;

/// Which terminal `Open Terminal Here` should launch (S29 Terminal / S83).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TerminalPref {
    /// OS default shell/host (S83: `%COMSPEC%` with a working directory).
    #[default]
    SystemDefault,
    /// Explicitly Windows Terminal (`wt -d <cwd>`).
    WindowsTerminal,
    /// User command; the working directory is passed structurally, never
    /// interpolated into a shell string (S83 safety rule).
    Custom(String),
}

impl TerminalPref {
    /// Stable on-disk tag for the preference kind.
    pub fn kind_tag(&self) -> &'static str {
        match self {
            Self::SystemDefault => "system",
            Self::WindowsTerminal => "windows-terminal",
            Self::Custom(_) => "custom",
        }
    }

    /// Custom command line ("" for the built-in kinds).
    pub fn command(&self) -> &str {
        match self {
            Self::Custom(cmd) => cmd,
            _ => "",
        }
    }

    /// Parses (tag, command); unknown tags fall back to SystemDefault so a
    /// future enum extension cannot brick the GUI (S29 "no crash on bad
    /// settings").
    pub fn from_parts(tag: &str, command: &str) -> Self {
        match tag {
            "windows-terminal" => Self::WindowsTerminal,
            "custom" => Self::Custom(command.to_owned()),
            _ => Self::SystemDefault,
        }
    }

    /// User-visible label for the Settings picker.
    pub fn label(&self) -> String {
        match self {
            Self::SystemDefault => "系统默认终端".to_owned(),
            Self::WindowsTerminal => "Windows Terminal".to_owned(),
            Self::Custom(cmd) => format!("自定义: {}", trim_for_label(cmd, 48)),
        }
    }
}

/// User interface language. `System` follows the OS UI language and is
/// resolved to one of the shipped display languages; explicit choices win.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UiLanguage {
    #[default]
    System,
    Zh,
    En,
}

impl UiLanguage {
    /// Every language choice, in Settings display order.
    pub const ALL: [Self; 3] = [Self::System, Self::Zh, Self::En];

    /// Stable on-disk tag; unknown values read back as `System`.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Zh => "zh",
            Self::En => "en",
        }
    }

    pub fn from_tag(raw: &str) -> Self {
        match raw {
            "zh" => Self::Zh,
            "en" => Self::En,
            _ => Self::System,
        }
    }

    /// Resolves `System` against the current OS UI language. Detection is
    /// deliberately non-blocking and falls back to the product default.
    pub fn resolve(self) -> crate::i18n::Language {
        crate::i18n::resolve(self)
    }
}

/// Which action Enter / double-click performs on a selected file (S29).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OpenAction {
    #[default]
    Open,
    Reveal,
}

impl OpenAction {
    pub const ALL: [Self; 2] = [Self::Open, Self::Reveal];

    /// Stable on-disk tag; unknown values read back as `Open`.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Reveal => "reveal",
        }
    }

    pub fn from_tag(raw: &str) -> Self {
        match raw {
            "reveal" => Self::Reveal,
            _ => Self::Open,
        }
    }
}

/// Where the floating search box opens (SS position). [`Self::FollowPointer`]
/// is the default: the monitor under the mouse, falling back to the
/// foreground window's monitor, then the primary. [`Self::Screen`] pins the
/// box to one monitor by its physical-bounds key (see `winapi::physical_key`);
/// a stale key (monitor unplugged) degrades back to [`Self::FollowPointer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherPlacement {
    FollowPointer,
    Screen(String),
}

/// Result-list visual density. `Standard` is the product default; `Compact`
/// trades breathing room for more visible rows on small screens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UiDensity {
    #[default]
    Standard,
    Compact,
}

impl UiDensity {
    /// Every density choice, in Settings display order.
    pub const ALL: [Self; 2] = [Self::Standard, Self::Compact];

    /// Stable on-disk tag; unknown values read back as `Standard`.
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Compact => "compact",
        }
    }

    pub fn from_tag(raw: &str) -> Self {
        match raw {
            "compact" => Self::Compact,
            _ => Self::Standard,
        }
    }
}

impl LauncherPlacement {
    /// Stable on-disk form: "" = follow the pointer, "screen:<key>" = pinned.
    pub fn to_storage(&self) -> String {
        match self {
            Self::FollowPointer => String::new(),
            Self::Screen(key) => format!("screen:{key}"),
        }
    }

    /// Parses the on-disk form; unknown values fall back to FollowPointer so
    /// a future extension cannot brick the GUI (S29 "no crash on bad settings").
    pub fn from_storage(raw: &str) -> Self {
        match raw.strip_prefix("screen:") {
            Some(key) if !key.is_empty() => Self::Screen(key.to_owned()),
            _ => Self::FollowPointer,
        }
    }
}

/// On-disk shape. `#[serde(default)]` makes every field optional so partial
/// or forward-compatible files still load.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct SettingsFile {
    hotkey: String,
    /// `0` on disk means "关闭": TOML omits absent `None` fields, so a
    /// nullable field could never persist the off state (S13.2).
    duplicate_hover_ms: u64,
    duplicate_badge: bool,
    #[serde(default = "default_enabled_search")]
    fuzzy_search: bool,
    #[serde(default = "default_enabled_search")]
    semantic_search: bool,
    clear_on_summon: bool,
    reduced_motion: bool,
    /// doc §37: explicit high-contrast appearance for low-vision users.
    high_contrast: bool,
    /// doc §24: "使用本地访问历史优化结果" — off hides history-derived
    /// zero-query groups; pins always stay.
    use_local_history: bool,
    /// doc §28: whether the first-run onboarding has been completed or
    /// skipped; `false` shows it on the next launch with no sources.
    onboarding_done: bool,
    max_results: usize,
    search_coalesce_ms: u64,
    terminal_kind: String,
    terminal_command: String,
    default_open: String,
    default_root_id: Option<u64>,
    launch_at_login: bool,
    tray_enabled: bool,
    index_hidden_files: bool,
    index_mode: String,
    index_l2: bool,
    index_l2_clip: bool,
    index_video_frames: bool,
    index_video_asr_seconds: u64,
    index_concepts: bool,
    hide_offline_roots: bool,
    ui_language: String,
    exclude_dirs: Vec<String>,
    launcher_screen: String,
    /// Appearance -> theme tag: `system` (default) | `light` | `dark`
    /// (doc v1.3 SS29 Appearance, SS31.6 follow-system Light/Dark).
    theme: String,
    ui_density: String,
}

impl Default for SettingsFile {
    fn default() -> Self {
        SettingsFile {
            hotkey: crate::hotkey::DEFAULT_HOTKEY.to_owned(),
            duplicate_hover_ms: crate::dupgate::DEFAULT_HOVER_MS,
            duplicate_badge: true,
            fuzzy_search: true,
            semantic_search: true,
            clear_on_summon: false,
            reduced_motion: false,
            high_contrast: false,
            use_local_history: true,
            onboarding_done: false,
            max_results: 50,
            search_coalesce_ms: 5,
            terminal_kind: TerminalPref::SystemDefault.kind_tag().to_owned(),
            terminal_command: String::new(),
            default_open: OpenAction::default().tag().to_owned(),
            default_root_id: None,
            launch_at_login: false,
            tray_enabled: true,
            index_hidden_files: false,
            index_mode: ps_ipc::IndexMode::Auto.tag().to_owned(),
            index_l2: false,
            index_l2_clip: false,
            index_video_frames: true,
            index_video_asr_seconds: 600,
            index_concepts: true,
            hide_offline_roots: false,
            ui_language: UiLanguage::default().tag().to_owned(),
            exclude_dirs: Vec::new(),
            launcher_screen: String::new(),
            theme: crate::theme::ThemeChoice::default().tag().to_owned(),
            ui_density: UiDensity::default().tag().to_owned(),
        }
    }
}

/// In-memory, already-validated GUI settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiSettings {
    /// Global summon chord as `alt+2` (S85).
    pub hotkey: String,
    /// `None` disables hover auto-expand (S13.2 "关闭").
    pub duplicate_hover_ms: Option<u64>,
    /// Search -> whether Exact Duplicate rows show the aggregate count badge.
    pub duplicate_badge: bool,
    /// Search -> one bounded fuzzy fallback when the exact lexical ranking
    /// is empty. Off turns the retry off at the daemon boundary.
    pub fuzzy_search: bool,
    /// Search -> terminal semantic refine. Off keeps the lexical ranking.
    pub semantic_search: bool,
    /// General -> "Launcher 每次唤起: 全选上次 query / 自动清空" (S29).
    pub clear_on_summon: bool,
    /// Appearance -> Reduced motion: skip the reveal animation (S31.5).
    pub reduced_motion: bool,
    /// Appearance -> high-contrast mode (doc §37 accessibility).
    pub high_contrast: bool,
    /// doc §24: show history-derived zero-query groups (recent opens /
    /// recent queries). Pinned items show regardless.
    pub use_local_history: bool,
    /// doc §28: first-run onboarding shown/completed marker.
    pub onboarding_done: bool,
    pub max_results: usize,
    pub search_coalesce_ms: u64,
    /// Search -> default root scope (§29). `None` searches every indexed root.
    pub default_root_id: Option<u64>,
    /// Terminal preference (S83).
    pub terminal: TerminalPref,
    /// General -> default Enter / double-click action (S29).
    pub default_open: OpenAction,
    /// General -> launch the GUI when the current user logs in (S29).
    pub launch_at_login: bool,
    /// General -> tray/menu-bar residency (S29). Applied live via
    /// `TrayIcon::set_visible` so event wiring is never rebuilt.
    pub tray_enabled: bool,
    /// Real backend indexing policy for dot-prefixed/Windows-hidden files.
    pub index_hidden_files: bool,
    /// Real backend resource-policy mode (§29 Indexing & Performance).
    pub index_mode: ps_ipc::IndexMode,
    /// Real backend bounded analysis-lane policies.
    pub index_l2: bool,
    pub index_l2_clip: bool,
    pub index_video_frames: bool,
    pub index_video_asr_seconds: u64,
    pub index_concepts: bool,
    /// Search display policy: omit results whose owning source is offline.
    pub hide_offline_roots: bool,
    /// General -> interface language (doc v1.3 SS29/SS41).
    pub ui_language: UiLanguage,
    /// GUI-side exclude rules mirrored to the backend-owned index policy.
    pub exclude_dirs: Vec<String>,
    /// Where the launcher opens: follow the pointer (default) or a pinned
    /// monitor by physical-bounds key.
    pub launcher: LauncherPlacement,
    /// Appearance -> theme (doc v1.3 SS29): follow the system, or force
    /// light/dark. Resolved against the live OS theme by [`crate::theme`].
    pub theme: crate::theme::ThemeChoice,
    /// Appearance -> result-list density (doc SS29).
    pub ui_density: UiDensity,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            hotkey: crate::hotkey::DEFAULT_HOTKEY.to_owned(),
            duplicate_hover_ms: Some(crate::dupgate::DEFAULT_HOVER_MS),
            duplicate_badge: true,
            fuzzy_search: true,
            semantic_search: true,
            clear_on_summon: false,
            reduced_motion: false,
            high_contrast: false,
            use_local_history: true,
            onboarding_done: false,
            max_results: 50,
            search_coalesce_ms: 5,
            default_root_id: None,
            terminal: TerminalPref::SystemDefault,
            default_open: OpenAction::Open,
            launch_at_login: false,
            tray_enabled: true,
            index_hidden_files: false,
            index_mode: ps_ipc::IndexMode::Auto,
            index_l2: false,
            index_l2_clip: false,
            index_video_frames: true,
            index_video_asr_seconds: 600,
            index_concepts: true,
            hide_offline_roots: false,
            ui_language: UiLanguage::default(),
            exclude_dirs: Vec::new(),
            launcher: LauncherPlacement::FollowPointer,
            theme: crate::theme::ThemeChoice::default(),
            ui_density: UiDensity::default(),
        }
    }
}

fn default_enabled_search() -> bool {
    true
}

/// Why a save could not happen (structured, never parsed from strings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsError {
    /// The serialized settings exceeded [`MAX_FILE_BYTES`].
    TooLarge(usize),
    /// Filesystem failure with an OS description.
    Io(String),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(size) => write!(f, "设置文件过大 ({size} 字节)"),
            Self::Io(detail) => write!(f, "无法写入设置: {detail}"),
        }
    }
}

impl std::error::Error for SettingsError {}

impl GuiSettings {
    /// `<data_dir>/gui-settings.toml`.
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(SETTINGS_FILE)
    }

    /// Loads settings, never failing. The second field is an optional
    /// one-line user-facing warning (missing file => no warning).
    pub fn load(data_dir: &Path) -> (Self, Option<String>) {
        let path = Self::path(data_dir);
        let mut file = match std::fs::File::open(&path) {
            // Missing file is the normal first-run case: defaults, no noise.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Ok(file) => file,
            Err(err) => {
                return (
                    Self::default(),
                    Some(format!("设置读取失败（{err}），已使用默认值")),
                );
            }
        };
        // Bounded read: checking the size first would still let the file grow
        // between the check and the read (AGENTS.md S4 Allocation / S26 OOM).
        let mut bytes: Vec<u8> = Vec::new();
        if let Err(err) = file
            .by_ref()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
        {
            return (
                Self::default(),
                Some(format!("设置读取失败（{err}），已使用默认值")),
            );
        }
        let raw = match String::from_utf8(bytes) {
            // Oversize (the extra byte we allowed) or not UTF-8 at all.
            Ok(raw) if raw.len() as u64 <= MAX_FILE_BYTES => raw,
            _ => {
                return (
                    Self::default(),
                    Some("设置文件无法识别，已使用默认值".to_owned()),
                );
            }
        };
        match toml::from_str::<SettingsFile>(&raw) {
            Ok(file) => (Self::from_file(file), None),
            Err(err) => (
                Self::default(),
                Some(format!("设置格式错误（{err}），已使用默认值")),
            ),
        }
    }

    /// Atomically writes `<data_dir>/gui-settings.toml` (temp + rename).
    pub fn save(&self, data_dir: &Path) -> Result<(), SettingsError> {
        let clean = self.normalized();
        let file = clean.to_file();
        let text =
            toml::to_string_pretty(&file).map_err(|err| SettingsError::Io(err.to_string()))?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(SettingsError::TooLarge(text.len()));
        }
        std::fs::create_dir_all(data_dir).map_err(|err| SettingsError::Io(err.to_string()))?;
        let path = Self::path(data_dir);
        let tmp = path.with_extension(format!("toml{TMP_SUFFIX}"));
        std::fs::write(&tmp, text).map_err(|err| SettingsError::Io(err.to_string()))?;
        // One rename replaces the target atomically on Windows (the
        // standard library passes `MOVEFILE_REPLACE_EXISTING`) and on POSIX,
        // so there is deliberately no delete-first step: that would open a
        // crash window with no settings file at all (AGENTS.md S24 atomic
        // switch). A failed rename only cleans up the temp file and reports
        // the OS error.
        if let Err(err) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(SettingsError::Io(err.to_string()));
        }
        Ok(())
    }

    /// Returns a copy with every field forced inside its legal range.
    pub fn normalized(&self) -> Self {
        Self {
            hotkey: trim_hotkey(&self.hotkey),
            duplicate_hover_ms: normalize_hover_ms(self.duplicate_hover_ms),
            duplicate_badge: self.duplicate_badge,
            fuzzy_search: self.fuzzy_search,
            semantic_search: self.semantic_search,
            clear_on_summon: self.clear_on_summon,
            reduced_motion: self.reduced_motion,
            high_contrast: self.high_contrast,
            use_local_history: self.use_local_history,
            onboarding_done: self.onboarding_done,
            max_results: self.max_results.clamp(1, MAX_RESULTS),
            search_coalesce_ms: self.search_coalesce_ms.min(MAX_COALESCE_MS),
            default_root_id: self.default_root_id,
            terminal: normalize_terminal(&self.terminal),
            default_open: self.default_open,
            launch_at_login: self.launch_at_login,
            tray_enabled: self.tray_enabled,
            index_hidden_files: self.index_hidden_files,
            index_mode: self.index_mode,
            index_l2: self.index_l2,
            index_l2_clip: self.index_l2_clip,
            index_video_frames: self.index_video_frames,
            index_video_asr_seconds: self.index_video_asr_seconds.min(MAX_VIDEO_ASR_SECONDS),
            index_concepts: self.index_concepts,
            hide_offline_roots: self.hide_offline_roots,
            ui_language: self.ui_language,
            exclude_dirs: normalize_excludes(&self.exclude_dirs),
            launcher: normalize_launcher(&self.launcher),
            theme: self.theme,
            ui_density: self.ui_density,
        }
    }

    fn from_file(file: SettingsFile) -> Self {
        Self {
            hotkey: file.hotkey,
            duplicate_hover_ms: crate::dupgate::HoverExpand::from_millis_option(Some(
                file.duplicate_hover_ms,
            ))
            .millis(),
            duplicate_badge: file.duplicate_badge,
            fuzzy_search: file.fuzzy_search,
            semantic_search: file.semantic_search,
            clear_on_summon: file.clear_on_summon,
            reduced_motion: file.reduced_motion,
            high_contrast: file.high_contrast,
            use_local_history: file.use_local_history,
            onboarding_done: file.onboarding_done,
            max_results: file.max_results,
            search_coalesce_ms: file.search_coalesce_ms,
            default_root_id: file.default_root_id,
            terminal: TerminalPref::from_parts(&file.terminal_kind, &file.terminal_command),
            default_open: OpenAction::from_tag(&file.default_open),
            launch_at_login: file.launch_at_login,
            tray_enabled: file.tray_enabled,
            index_hidden_files: file.index_hidden_files,
            index_mode: ps_ipc::IndexMode::from_tag(&file.index_mode),
            index_l2: file.index_l2,
            index_l2_clip: file.index_l2_clip,
            index_video_frames: file.index_video_frames,
            index_video_asr_seconds: file.index_video_asr_seconds,
            index_concepts: file.index_concepts,
            hide_offline_roots: file.hide_offline_roots,
            ui_language: UiLanguage::from_tag(&file.ui_language),
            exclude_dirs: file.exclude_dirs,
            launcher: LauncherPlacement::from_storage(&file.launcher_screen),

            theme: crate::theme::ThemeChoice::from_tag(&file.theme),
            ui_density: UiDensity::from_tag(&file.ui_density),
        }
        .normalized()
    }

    fn to_file(&self) -> SettingsFile {
        SettingsFile {
            hotkey: self.hotkey.clone(),
            duplicate_hover_ms: self.duplicate_hover_ms.unwrap_or(0),
            duplicate_badge: self.duplicate_badge,
            fuzzy_search: self.fuzzy_search,
            semantic_search: self.semantic_search,
            clear_on_summon: self.clear_on_summon,
            reduced_motion: self.reduced_motion,
            high_contrast: self.high_contrast,
            use_local_history: self.use_local_history,
            onboarding_done: self.onboarding_done,
            max_results: self.max_results,
            search_coalesce_ms: self.search_coalesce_ms,
            default_root_id: self.default_root_id,
            terminal_kind: self.terminal.kind_tag().to_owned(),
            terminal_command: self.terminal.command().to_owned(),
            default_open: self.default_open.tag().to_owned(),
            launch_at_login: self.launch_at_login,
            tray_enabled: self.tray_enabled,
            index_hidden_files: self.index_hidden_files,
            index_mode: self.index_mode.tag().to_owned(),
            index_l2: self.index_l2,
            index_l2_clip: self.index_l2_clip,
            index_video_frames: self.index_video_frames,
            index_video_asr_seconds: self.index_video_asr_seconds,
            index_concepts: self.index_concepts,
            hide_offline_roots: self.hide_offline_roots,
            ui_language: self.ui_language.tag().to_owned(),
            exclude_dirs: self.exclude_dirs.clone(),
            launcher_screen: self.launcher.to_storage(),

            theme: self.theme.tag().to_owned(),
            ui_density: self.ui_density.tag().to_owned(),
        }
    }
}

/// Bounds the persisted launcher placement (a physical-bounds key is short;
/// the cap defends against a corrupted settings file).
pub fn normalize_launcher(placement: &LauncherPlacement) -> LauncherPlacement {
    match placement {
        LauncherPlacement::FollowPointer => LauncherPlacement::FollowPointer,
        LauncherPlacement::Screen(key) => {
            let bounded: String = key.chars().take(64).collect();
            if bounded.is_empty() {
                LauncherPlacement::FollowPointer
            } else {
                LauncherPlacement::Screen(bounded)
            }
        }
    }
}

/// Clamps a hover dwell into 500..=3000 ms; `Some(0)`/`None` means "关闭".
pub fn normalize_hover_ms(value: Option<u64>) -> Option<u64> {
    crate::dupgate::HoverExpand::from_millis_option(value).millis()
}

fn trim_hotkey(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return crate::hotkey::DEFAULT_HOTKEY.to_owned();
    }
    let mut out: String = trimmed.chars().flat_map(char::to_lowercase).collect();
    if out.len() > MAX_HOTKEY_CHARS {
        // `String::truncate` panics off a char boundary, so walk back to one
        // first (multibyte chords are user input and must never panic us).
        let mut cut = MAX_HOTKEY_CHARS;
        while cut > 0 && !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    out
}

fn normalize_terminal(pref: &TerminalPref) -> TerminalPref {
    match pref {
        TerminalPref::Custom(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                TerminalPref::SystemDefault
            } else {
                TerminalPref::Custom(trim_forced(trimmed, MAX_TERMINAL_CHARS))
            }
        }
        other => other.clone(),
    }
}

/// Keeps the first `max` chars of a rule list, drops blanks/dupes/over-long
/// entries, and enforces [`MAX_EXCLUDE_DIRS`].
fn normalize_excludes(entries: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(entries.len().min(MAX_EXCLUDE_DIRS));
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_PATH_CHARS {
            continue;
        }
        let already = out.iter().any(|kept| key_eq(kept, trimmed));
        if already || out.len() >= MAX_EXCLUDE_DIRS {
            continue;
        }
        out.push(trimmed.to_owned());
    }
    out
}

/// Case-insensitive ASCII key used for de-duplication only (path identity is
/// never taken from this string - AGENTS.md S34).
fn key_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .all(|(x, y)| x.eq_ignore_ascii_case(&y))
}

/// Forces a char-count limit. Iterating `chars()` means the result always
/// ends on a character boundary, so no truncation fix-up is needed.
pub fn trim_forced(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// Ellipsizes a command for a label without allocating a long string.
pub fn trim_for_label(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repo-internal tmp for tests (AGENTS.md 15): `<repo>/_tmp/tests/ps-gui/`.
    fn tmp_path(leaf: &str) -> PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(2).expect("workspace root");
        root.join("_tmp").join("tests").join("ps-gui").join(leaf)
    }

    /// A scratch dir that starts empty (tests create it themselves).
    fn fresh_dir(leaf: &str) -> PathBuf {
        let dir = tmp_path(leaf);
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn settings_file_count(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .map(|entries| entries.count())
            .unwrap_or(0)
    }

    #[test]
    fn path_appends_the_settings_file_name() {
        let path = GuiSettings::path(Path::new("some-dir"));
        assert_eq!(
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            Some(SETTINGS_FILE.to_owned())
        );
        assert_eq!(
            path.with_extension("toml.tmp")
                .extension()
                .map(|ext| ext.to_string_lossy().into_owned()),
            Some("tmp".to_owned())
        );
    }

    #[test]
    fn density_round_trips_and_unknown_tags_fall_back() {
        let dir = fresh_dir("settings-density");
        let wanted = GuiSettings {
            ui_density: UiDensity::Compact,
            ..GuiSettings::default()
        };
        wanted.save(&dir).expect("save density");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got.ui_density, UiDensity::Compact);
        assert!(warning.is_none());

        let path = GuiSettings::path(&dir);
        std::fs::write(&path, "ui_density = \"bogus\"\n").expect("write raw settings");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got.ui_density, UiDensity::Standard);
        assert!(warning.is_none());
    }

    #[test]
    fn defaults_match_the_documented_first_run_state() {
        let fresh = GuiSettings::default();
        assert_eq!(fresh.hotkey, crate::hotkey::DEFAULT_HOTKEY);
        assert_eq!(
            fresh.duplicate_hover_ms,
            Some(crate::dupgate::DEFAULT_HOVER_MS)
        );
        assert!(!fresh.clear_on_summon);
        assert!(!fresh.reduced_motion);
        assert!(!fresh.high_contrast);
        assert_eq!(fresh.max_results, 50);
        assert_eq!(fresh.search_coalesce_ms, 5);
        assert_eq!(fresh.default_root_id, None);
        assert_eq!(fresh.terminal, TerminalPref::SystemDefault);
        assert_eq!(fresh.default_open, OpenAction::Open);
        assert!(fresh.exclude_dirs.is_empty());
        assert!(!fresh.index_hidden_files);
        assert_eq!(fresh.index_mode, ps_ipc::IndexMode::Auto);
        assert!(!fresh.index_l2);
        assert!(!fresh.index_l2_clip);
        assert!(fresh.index_video_frames);
        assert_eq!(fresh.index_video_asr_seconds, 600);
        assert!(fresh.index_concepts);
        assert!(!fresh.hide_offline_roots);
        assert_eq!(fresh.ui_language, UiLanguage::System);
        assert!(fresh.tray_enabled);
        assert_eq!(fresh.launcher, LauncherPlacement::FollowPointer);
        assert_eq!(fresh.normalized(), fresh);
    }

    #[test]
    fn round_trip_preserves_every_field_and_leaves_no_temp_file() {
        let dir = fresh_dir("settings-roundtrip");
        let wanted = GuiSettings {
            hotkey: "ctrl+alt+f2".to_owned(),
            duplicate_hover_ms: Some(750),
            duplicate_badge: false,
            fuzzy_search: false,
            semantic_search: false,
            clear_on_summon: true,
            reduced_motion: true,
            high_contrast: true,
            use_local_history: true,
            onboarding_done: true,
            max_results: 123,
            search_coalesce_ms: 45,
            default_root_id: Some(2),
            terminal: TerminalPref::Custom("pwsh -NoLogo".to_owned()),
            default_open: OpenAction::Reveal,
            launch_at_login: true,
            tray_enabled: false,
            index_hidden_files: true,
            index_mode: ps_ipc::IndexMode::Fast,
            index_l2: true,
            index_l2_clip: true,
            index_video_frames: false,
            index_video_asr_seconds: 180,
            index_concepts: false,
            hide_offline_roots: true,
            ui_language: UiLanguage::En,
            exclude_dirs: vec!["D:/Work/target".to_owned(), "D:/Cache".to_owned()],
            launcher: LauncherPlacement::Screen("0,0,2560,1440".to_owned()),
            theme: crate::theme::ThemeChoice::Light,
            ui_density: UiDensity::Compact,
        };
        wanted.save(&dir).expect("save");
        assert_eq!(settings_file_count(&dir), 1);
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got, wanted);
        assert_eq!(warning, None);
        // Saving again overwrites in place; still exactly one file.
        wanted.save(&dir).expect("re-save");
        assert_eq!(settings_file_count(&dir), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn open_action_tags_round_trip_and_unknown_values_fall_back() {
        for action in OpenAction::ALL {
            assert_eq!(OpenAction::from_tag(action.tag()), action);
        }
        assert_eq!(OpenAction::from_tag("bogus"), OpenAction::Open);
    }

    #[test]
    fn open_action_persists_and_unknown_disk_tag_is_safe() {
        let dir = fresh_dir("settings-open-action");
        let wanted = GuiSettings {
            default_open: OpenAction::Reveal,
            ..GuiSettings::default()
        };
        wanted.save(&dir).expect("save");
        let raw = std::fs::read_to_string(GuiSettings::path(&dir)).expect("read");
        assert!(raw.contains("default_open = \"reveal\""), "{raw}");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.default_open, OpenAction::Reveal);
        std::fs::remove_dir_all(&dir).unwrap();

        let dir = fresh_dir("settings-open-action-bogus");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(GuiSettings::path(&dir), "default_open = \"shell\"\n").expect("write");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.default_open, OpenAction::Open);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn search_limits_are_normalized_on_every_boundary() {
        let mut settings = GuiSettings {
            max_results: 0,
            search_coalesce_ms: MAX_COALESCE_MS + 1,
            default_root_id: Some(7),
            ..GuiSettings::default()
        };
        let normalized = settings.normalized();
        assert_eq!(normalized.max_results, 1);
        assert_eq!(normalized.search_coalesce_ms, MAX_COALESCE_MS);

        settings.max_results = MAX_RESULTS;
        settings.search_coalesce_ms = 0;
        assert_eq!(settings.normalized(), settings);

        settings.max_results = MAX_RESULTS + 1;
        assert_eq!(settings.normalized().max_results, MAX_RESULTS);
    }

    #[test]
    fn theme_defaults_to_following_the_system() {
        let dir = fresh_dir("settings-theme-default");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.theme, crate::theme::ThemeChoice::System);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn theme_round_trips_through_its_disk_tag() {
        for choice in crate::theme::ThemeChoice::ALL {
            let dir = fresh_dir("settings-theme-roundtrip");
            let wanted = GuiSettings {
                theme: choice,
                ..GuiSettings::default()
            };
            wanted.save(&dir).expect("save");
            let raw = std::fs::read_to_string(GuiSettings::path(&dir)).expect("read");
            assert!(
                raw.contains(&format!("theme = \"{}\"", choice.tag())),
                "{raw}"
            );
            let (got, warning) = GuiSettings::load(&dir);
            assert_eq!(warning, None);
            assert_eq!(got.theme, choice);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn high_contrast_defaults_off_and_round_trips() {
        assert!(!GuiSettings::default().high_contrast);

        let dir = fresh_dir("settings-high-contrast");
        let wanted = GuiSettings {
            high_contrast: true,
            ..GuiSettings::default()
        };
        wanted.save(&dir).expect("save high contrast");
        let raw = std::fs::read_to_string(GuiSettings::path(&dir)).expect("read");
        assert!(raw.contains("high_contrast = true"), "{raw}");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert!(got.high_contrast);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unknown_theme_tag_follows_the_system() {
        let dir = fresh_dir("settings-theme-bogus");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(
            GuiSettings::path(&dir),
            "hotkey = \"ctrl+alt+space\"\ntheme = \"neon\"\n",
        )
        .expect("write");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.theme, crate::theme::ThemeChoice::System);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn launcher_placement_storage_round_trips_both_kinds() {
        assert_eq!(
            LauncherPlacement::FollowPointer,
            LauncherPlacement::from_storage(&LauncherPlacement::FollowPointer.to_storage())
        );
        let pinned = LauncherPlacement::Screen("0,0,2560,1440".to_owned());
        assert_eq!(
            pinned,
            LauncherPlacement::from_storage(&pinned.to_storage())
        );
        assert_eq!(pinned.to_storage(), "screen:0,0,2560,1440");
    }

    #[test]
    fn launcher_placement_rejects_stale_or_garbled_keys() {
        // Unknown tags and empty keys degrade to FollowPointer (S29).
        assert_eq!(
            LauncherPlacement::from_storage(""),
            LauncherPlacement::FollowPointer
        );
        assert_eq!(
            LauncherPlacement::from_storage("screen:"),
            LauncherPlacement::FollowPointer
        );
        assert_eq!(
            LauncherPlacement::from_storage("nonsense"),
            LauncherPlacement::FollowPointer
        );
        // Oversized keys are bounded, never grown (AGENTS.md allocation).
        let huge = format!("screen:{}", "1,".repeat(1024));
        let bounded = normalize_launcher(&LauncherPlacement::from_storage(&huge));
        let LauncherPlacement::Screen(key) = bounded else {
            panic!("long key stays a Screen after bounding");
        };
        assert!(key.chars().count() <= 64);
    }

    #[test]
    fn a_missing_file_is_the_quiet_first_run_case() {
        let dir = fresh_dir("settings-missing");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got, GuiSettings::default());
        assert_eq!(warning, None);
    }

    #[test]
    fn corrupt_toml_falls_back_to_defaults_with_a_warning() {
        let dir = fresh_dir("settings-corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(GuiSettings::path(&dir), b"hotkey = ").unwrap();
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got, GuiSettings::default());
        let note = warning.expect("corrupt file must warn");
        assert!(note.contains("格式错误"), "unexpected warning: {note}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn invalid_utf8_is_recognised_as_unreadable_not_a_crash() {
        let dir = fresh_dir("settings-utf8");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(GuiSettings::path(&dir), [0xFF_u8, 0xFE, 0x00, 0x01, b'=']).unwrap();
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got, GuiSettings::default());
        let note = warning.expect("bad encoding must warn");
        assert!(
            note.contains("无法识别") || note.contains("读取失败"),
            "got {note}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn size_limit_is_enforced_exactly_at_the_boundary() {
        // Exactly at the limit still parses (the bytes are one long comment).
        let dir = fresh_dir("settings-size-at");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(GuiSettings::path(&dir), vec![b'#'; MAX_FILE_BYTES as usize]).unwrap();
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got, GuiSettings::default());
        assert_eq!(warning, None);
        std::fs::remove_dir_all(&dir).unwrap();

        // One byte past the limit is refused without reading the rest.
        let over = fresh_dir("settings-size-over");
        std::fs::create_dir_all(&over).unwrap();
        std::fs::write(
            GuiSettings::path(&over),
            vec![b'#'; MAX_FILE_BYTES as usize + 8],
        )
        .unwrap();
        let (got, warning) = GuiSettings::load(&over);
        assert_eq!(got, GuiSettings::default());
        let note = warning.expect("oversize file must warn");
        assert!(note.contains("无法识别"), "got {note}");
        std::fs::remove_dir_all(&over).unwrap();
    }

    #[test]
    fn an_unopenable_file_warns_instead_of_failing() {
        // A directory where the settings file belongs: open() succeeds on unix
        // (and fails there on read), and is refused on Windows. Either way the
        // caller must get defaults plus a one-line warning, never a panic.
        let dir = fresh_dir("settings-isdir");
        std::fs::create_dir_all(GuiSettings::path(&dir)).unwrap();
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(got, GuiSettings::default());
        let note = warning.expect("unreadable file must warn");
        assert!(note.contains("设置"), "got {note}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn partial_files_fill_defaults_and_unknown_keys_are_ignored() {
        let dir = fresh_dir("settings-partial");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            GuiSettings::path(&dir),
            b"hotkey = \"  CTRL+ALT+F2 \"\nmystery = 7\n",
        )
        .unwrap();
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.hotkey, "ctrl+alt+f2");
        assert_eq!(
            got.duplicate_hover_ms,
            Some(crate::dupgate::DEFAULT_HOVER_MS)
        );
        assert!(got.fuzzy_search);
        assert!(got.semantic_search);
        assert_eq!(got.terminal, TerminalPref::SystemDefault);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_disabled_dwell_round_trips_as_absent_not_zero() {
        let dir = fresh_dir("settings-hover-none");
        let off = GuiSettings {
            duplicate_hover_ms: None,
            ..GuiSettings::default()
        };
        off.save(&dir).expect("save");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.duplicate_hover_ms, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hotkey_is_trimmed_folded_defaulted_and_bounded() {
        let norm = |hotkey: &str| {
            GuiSettings {
                hotkey: hotkey.to_owned(),
                ..GuiSettings::default()
            }
            .normalized()
            .hotkey
        };
        assert_eq!(norm("  Ctrl+Alt+Space "), "ctrl+alt+space");
        assert_eq!(norm(""), crate::hotkey::DEFAULT_HOTKEY);
        assert_eq!(norm("   \u{3000}  "), crate::hotkey::DEFAULT_HOTKEY);
        let long = "a".repeat(MAX_HOTKEY_CHARS + 36);
        assert_eq!(norm(&long).chars().count(), MAX_HOTKEY_CHARS);
    }

    #[test]
    fn a_multibyte_hotkey_never_truncates_off_a_char_boundary() {
        // Regression: String::truncate panics mid-character, and '\u{2603}' is
        // 3 bytes so the 64-byte limit lands inside one of them.
        let raw = "\u{2603}".repeat(30);
        let trimmed = GuiSettings {
            hotkey: raw.clone(),
            ..GuiSettings::default()
        }
        .normalized()
        .hotkey;
        assert!(trimmed.len() <= MAX_HOTKEY_CHARS);
        assert!(trimmed.is_char_boundary(trimmed.len()));
        assert_eq!(trimmed.chars().count(), 21);
        assert!(trimmed.chars().all(|ch| ch == '\u{2603}'));
    }

    #[test]
    fn hover_dwell_is_clamped_into_the_legal_range() {
        assert_eq!(normalize_hover_ms(None), None);
        assert_eq!(normalize_hover_ms(Some(0)), None);
        assert_eq!(
            normalize_hover_ms(Some(1)),
            Some(crate::dupgate::HOVER_MS_MIN)
        );
        assert_eq!(
            normalize_hover_ms(Some(u64::MAX)),
            Some(crate::dupgate::HOVER_MS_MAX)
        );
        assert_eq!(normalize_hover_ms(Some(1_500)), Some(1_500));
    }

    #[test]
    fn exclude_entries_are_trimmed_deduped_and_bounded() {
        let norm = |entries: &[&str]| {
            GuiSettings {
                exclude_dirs: entries.iter().map(|entry| (*entry).to_owned()).collect(),
                ..GuiSettings::default()
            }
            .normalized()
            .exclude_dirs
        };
        assert_eq!(norm(&["", "   "]), Vec::<String>::new());
        assert_eq!(
            norm(&[" A ", "a", "A", "B"]),
            vec!["A".to_owned(), "B".to_owned()]
        );
        let exact = "d:/".to_owned() + &"x".repeat(MAX_PATH_CHARS - 3);
        assert_eq!(exact.chars().count(), MAX_PATH_CHARS);
        let too_long = format!("{exact}y");
        assert_eq!(norm(&[exact.as_str(), too_long.as_str()]).len(), 1);
        let many: Vec<&str> = (0..MAX_EXCLUDE_DIRS + 1).map(|_| "d:/x").collect();
        assert_eq!(norm(&many).len(), 1);
        let distinct: Vec<String> = (0..MAX_EXCLUDE_DIRS + 20)
            .map(|index| format!("d:/r{index}"))
            .collect();
        let bounded = GuiSettings {
            exclude_dirs: distinct,
            ..GuiSettings::default()
        }
        .normalized()
        .exclude_dirs;
        assert_eq!(bounded.len(), MAX_EXCLUDE_DIRS);
    }

    #[test]
    fn terminal_preference_parses_every_tag_and_falls_back() {
        assert_eq!(
            TerminalPref::from_parts("windows-terminal", "ignored"),
            TerminalPref::WindowsTerminal
        );
        assert_eq!(
            TerminalPref::from_parts("custom", "  pwsh -NoLogo  "),
            TerminalPref::Custom("  pwsh -NoLogo  ".to_owned())
        );
        assert_eq!(
            TerminalPref::from_parts("custom", "   "),
            TerminalPref::Custom("   ".to_owned())
        );
        assert_eq!(
            TerminalPref::from_parts("bogus", "cmd"),
            TerminalPref::SystemDefault
        );
        assert_eq!(
            TerminalPref::from_parts("", ""),
            TerminalPref::SystemDefault
        );
        assert_eq!(TerminalPref::SystemDefault.kind_tag(), "system");
        assert_eq!(TerminalPref::WindowsTerminal.kind_tag(), "windows-terminal");
        assert_eq!(TerminalPref::Custom("x".to_owned()).kind_tag(), "custom");
        assert_eq!(TerminalPref::SystemDefault.command(), "");
        assert_eq!(TerminalPref::WindowsTerminal.command(), "");
        assert_eq!(
            TerminalPref::Custom("cmd /k".to_owned()).command(),
            "cmd /k"
        );
    }

    #[test]
    fn custom_terminal_command_is_trimmed_clamped_or_dropped() {
        let norm = |raw: &str| {
            GuiSettings {
                terminal: TerminalPref::Custom(raw.to_owned()),
                ..GuiSettings::default()
            }
            .normalized()
            .terminal
        };
        assert_eq!(norm("   "), TerminalPref::SystemDefault);
        assert_eq!(
            norm("  wt -d .  "),
            TerminalPref::Custom("wt -d .".to_owned())
        );
        let long = "p".repeat(MAX_TERMINAL_CHARS + 400);
        let clamped = norm(&long);
        let TerminalPref::Custom(command) = clamped else {
            panic!("expected a custom terminal, got {clamped:?}");
        };
        assert_eq!(command.chars().count(), MAX_TERMINAL_CHARS);
    }

    #[test]
    fn labels_are_bounded_and_mark_ellipsis() {
        assert_eq!(TerminalPref::SystemDefault.label(), "系统默认终端");
        assert_eq!(TerminalPref::WindowsTerminal.label(), "Windows Terminal");
        let short = TerminalPref::Custom("pwsh".to_owned()).label();
        assert!(short.contains("pwsh"), "got {short}");
        assert!(!short.contains('\u{2026}'), "got {short}");
        let long = TerminalPref::Custom("q".repeat(400)).label();
        assert!(long.contains('\u{2026}'), "got {long}");
        assert!(
            long.chars().count() < 80,
            "got {} chars",
            long.chars().count()
        );
        assert_eq!(trim_for_label("abc", 10), "abc");
        assert_eq!(trim_for_label("abcd", 3), "ab\u{2026}");
        assert_eq!(trim_for_label("abcd", 0), "\u{2026}");
        assert_eq!(trim_forced("abcd", 2), "ab");
        assert_eq!(trim_forced("abc", 0), "");
        assert_eq!(trim_forced("\u{2603}\u{2603}", 1), "\u{2603}");
        assert_eq!(trim_forced("short", 99), "short");
    }

    #[test]
    fn saving_a_too_large_profile_is_refused_before_touching_the_disk() {
        let dir = fresh_dir("settings-too-large");
        let huge = GuiSettings {
            exclude_dirs: (0..MAX_EXCLUDE_DIRS)
                .map(|index| format!("d:/{index:02}/{}", "x".repeat(MAX_PATH_CHARS - 8)))
                .collect(),
            ..GuiSettings::default()
        };
        let err = huge.save(&dir).expect_err("must refuse an oversized file");
        match err {
            SettingsError::TooLarge(size) => assert!(size > MAX_FILE_BYTES as usize),
            other => panic!("expected TooLarge, got {other:?}"),
        }
        assert!(!dir.exists(), "the size guard must run before mkdir");
        assert!(format!("{err}").contains("设置文件过大"));
    }

    #[test]
    fn filesystem_failures_surface_as_io_errors_and_leave_no_temp() {
        // (a) data_dir is an existing regular file -> create_dir_all fails.
        let blocker = fresh_dir("settings-blocked");
        std::fs::create_dir_all(&blocker).unwrap();
        let as_file = blocker.join("not-a-dir");
        std::fs::write(&as_file, b"x").unwrap();
        let err = GuiSettings::default()
            .save(&as_file)
            .expect_err("a file cannot hold the settings dir");
        assert!(matches!(err, SettingsError::Io(_)), "got {err:?}");
        assert!(format!("{err}").contains("无法写入设置"));

        // (b) the target slot is a directory -> rename fails, temp is cleaned.
        let dir = fresh_dir("settings-rename-conflict");
        std::fs::create_dir_all(GuiSettings::path(&dir)).unwrap();
        let err = GuiSettings::default()
            .save(&dir)
            .expect_err("rename onto a directory must fail");
        assert!(matches!(err, SettingsError::Io(_)), "got {err:?}");
        assert_eq!(settings_file_count(&dir), 1, "the .tmp file must be gone");
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::remove_dir_all(&blocker).unwrap();
    }

    #[test]
    fn error_display_carries_the_offending_size() {
        let large = SettingsError::TooLarge(70_000);
        assert_eq!(format!("{large}"), "设置文件过大 (70000 字节)");
        let io = SettingsError::Io("boom".to_owned());
        assert_eq!(format!("{io}"), "无法写入设置: boom");
        assert!(!format!("{io:?}").is_empty());
    }

    #[test]
    fn saving_normalizes_before_writing() {
        let dir = fresh_dir("settings-normalize-on-save");
        let messy = GuiSettings {
            hotkey: "  Ctrl+ALT+F7 ".to_owned(),
            duplicate_hover_ms: Some(10),
            duplicate_badge: false,
            fuzzy_search: false,
            semantic_search: false,
            clear_on_summon: false,
            reduced_motion: false,
            high_contrast: false,
            use_local_history: true,
            onboarding_done: true,
            terminal: TerminalPref::Custom("   ".to_owned()),
            max_results: 0,
            search_coalesce_ms: MAX_COALESCE_MS + 1,
            default_root_id: Some(9),
            default_open: OpenAction::Open,
            launch_at_login: false,
            tray_enabled: false,
            exclude_dirs: vec!["  ".to_owned(), "D:/A".to_owned(), "d:/a".to_owned()],
            launcher: LauncherPlacement::Screen("0,0,1,1".to_owned()),
            theme: crate::theme::ThemeChoice::default(),
            ui_density: UiDensity::Compact,
            index_hidden_files: false,
            index_mode: ps_ipc::IndexMode::Quiet,
            index_l2: true,
            index_l2_clip: true,
            index_video_frames: true,
            index_video_asr_seconds: MAX_VIDEO_ASR_SECONDS + 1,
            index_concepts: false,
            hide_offline_roots: true,
            ui_language: UiLanguage::System,
        };
        messy.save(&dir).expect("save");
        let (got, warning) = GuiSettings::load(&dir);
        assert_eq!(warning, None);
        assert_eq!(got.hotkey, "ctrl+alt+f7");
        assert_eq!(got.duplicate_hover_ms, Some(crate::dupgate::HOVER_MS_MIN));
        assert_eq!(got.terminal, TerminalPref::SystemDefault);
        assert_eq!(got.exclude_dirs, vec!["D:/A".to_owned()]);
        assert_eq!(got, messy.normalized());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn ui_language_tags_round_trip_and_default_to_system() {
        assert_eq!(UiLanguage::default(), UiLanguage::System);
        for language in UiLanguage::ALL {
            assert_eq!(UiLanguage::from_tag(language.tag()), language);
        }
        assert_eq!(UiLanguage::from_tag("unknown"), UiLanguage::System);
    }
}
