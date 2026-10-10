use std::io::Write;
use std::path::{Path, PathBuf};

use ps_ipc::messages::MAX_PATH_LEN;
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegSetValueExW,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};

use super::shell::bounded_terminal_command;

const VK_2: u16 = 0x32;
const HOTKEY_SPEC_MAX_CHARS: usize = 64;
pub(crate) const DEFAULT_DUPLICATE_HOVER_MS: u32 = 1000;
pub(crate) const DUPLICATE_HOVER_OPTIONS_MS: [u32; 5] = [0, 500, 1000, 1500, 2000];
pub(crate) const QUERY_HISTORY_RETENTION_OPTIONS_DAYS: [u32; 4] = [7, 30, 90, 365];
pub(crate) const MIN_CUSTOM_DUPLICATE_HOVER_MS: u32 = 100;
pub(crate) const MAX_CUSTOM_DUPLICATE_HOVER_MS: u32 = 10_000;

pub(crate) fn duplicate_hover_ms_is_valid(value: u32) -> bool {
    (MIN_CUSTOM_DUPLICATE_HOVER_MS..=MAX_CUSTOM_DUPLICATE_HOVER_MS).contains(&value)
}

pub(crate) fn parse_duplicate_hover_ms(raw: &str) -> Result<u32, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("自定义悬停时长不能为空");
    }
    raw.parse::<u32>()
        .ok()
        .filter(|value| {
            DUPLICATE_HOVER_OPTIONS_MS.contains(value) || duplicate_hover_ms_is_valid(*value)
        })
        .ok_or("自定义悬停时长需为 100–10000 毫秒")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HotkeySpec {
    pub(crate) vk: u16,
    pub(crate) modifiers: u32,
}

impl HotkeySpec {
    pub(crate) fn display(self) -> String {
        let mut text = String::new();
        if self.modifiers & MOD_CONTROL != 0 {
            text.push_str("ctrl+");
        }
        if self.modifiers & MOD_ALT != 0 {
            text.push_str("alt+");
        }
        if self.modifiers & MOD_SHIFT != 0 {
            text.push_str("shift+");
        }
        if self.modifiers & MOD_WIN != 0 {
            text.push_str("win+");
        }
        text.push_str(&hotkey_display_name(self.vk));
        text
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AppearanceMode {
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }
    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}

impl GuiSettings {
    pub(crate) fn with_search_defaults(
        mut self,
        default_scope: DefaultSearchScope,
        duplicate_badge: bool,
    ) -> Self {
        self.default_scope = default_scope;
        self.duplicate_badge = duplicate_badge;
        self
    }

    pub(crate) fn with_query_history_defaults(
        mut self,
        enabled: bool,
        retention_days: u32,
    ) -> Self {
        self.query_history_enabled = enabled;
        self.query_history_retention_days = retention_days;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UiDensity {
    Standard,
    Compact,
}

impl UiDensity {
    pub(crate) const ALL: [Self; 2] = [Self::Standard, Self::Compact];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Standard => "标准",
            Self::Compact => "紧凑",
        }
    }
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Compact => "compact",
        }
    }
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }
    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalPreference {
    SystemDefault,
    WindowsTerminal,
    Custom,
}

impl TerminalPreference {
    pub(crate) const ALL: [Self; 3] = [Self::SystemDefault, Self::WindowsTerminal, Self::Custom];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::SystemDefault => "系统默认",
            Self::WindowsTerminal => "Windows Terminal",
            Self::Custom => "自定义命令",
        }
    }
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::SystemDefault => "system_default",
            Self::WindowsTerminal => "windows_terminal",
            Self::Custom => "custom",
        }
    }
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|preference| preference.key() == value)
    }
    pub(crate) fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|preference| *preference == self)
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum LauncherQueryBehavior {
    #[default]
    SelectAll,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum UiLanguage {
    #[default]
    System,
    English,
    SimplifiedChinese,
}

impl UiLanguage {
    pub(crate) const ALL: [Self; 3] = [Self::System, Self::English, Self::SimplifiedChinese];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::English => "English",
            Self::SimplifiedChinese => "简体中文",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::English => "english",
            Self::SimplifiedChinese => "simplified_chinese",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }

    pub(crate) fn resolve(self, system_language: Self) -> Self {
        match self {
            Self::System => {
                if system_language == Self::System {
                    Self::English
                } else {
                    system_language
                }
            }
            resolved => resolved,
        }
    }
}

pub(crate) fn ui_language_from_windows_id(langid: u16) -> UiLanguage {
    if langid & 0x03FF == 0x0004 {
        UiLanguage::SimplifiedChinese
    } else {
        UiLanguage::English
    }
}

pub(crate) fn system_ui_language() -> UiLanguage {
    ui_language_from_windows_id(unsafe { GetUserDefaultUILanguage() })
}

pub(crate) fn launcher_query_behavior_label(
    behavior: LauncherQueryBehavior,
    language: UiLanguage,
) -> &'static str {
    match language.resolve(system_ui_language()) {
        UiLanguage::English => match behavior {
            LauncherQueryBehavior::SelectAll => "Select previous query",
            LauncherQueryBehavior::Clear => "Clear automatically",
        },
        _ => behavior.label(),
    }
}

pub(crate) fn default_open_action_label(
    action: DefaultOpenAction,
    language: UiLanguage,
) -> &'static str {
    match language.resolve(system_ui_language()) {
        UiLanguage::English => match action {
            DefaultOpenAction::Open => "Open file",
            DefaultOpenAction::Reveal => "Reveal in File Explorer",
        },
        _ => action.label(),
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SettingsText {
    pub(crate) english: bool,
    pub(crate) title: &'static str,
    pub(crate) general: &'static str,
    pub(crate) startup: &'static str,
    pub(crate) query: &'static str,
    pub(crate) open: &'static str,
    pub(crate) language: &'static str,
    pub(crate) privacy: &'static str,
    pub(crate) query_history: &'static str,
    pub(crate) query_history_retention: &'static str,
    pub(crate) clear_query_history: &'static str,
    pub(crate) appearance: &'static str,
    pub(crate) reduced_motion: &'static str,
    pub(crate) hotkey: &'static str,
    pub(crate) duplicate_hover: &'static str,
    pub(crate) terminal: &'static str,
    pub(crate) terminal_test: &'static str,
    pub(crate) search: &'static str,
    pub(crate) scope: &'static str,
    pub(crate) fuzzy: &'static str,
    pub(crate) semantic: &'static str,
    pub(crate) hidden_files: &'static str,
    pub(crate) duplicate_badge: &'static str,
    pub(crate) native_context_menu: &'static str,
    pub(crate) performance: &'static str,
    pub(crate) index_mode_auto: &'static str,
    pub(crate) index_mode_quiet: &'static str,
    pub(crate) index_mode_fast: &'static str,
    pub(crate) performance_loading: &'static str,
    pub(crate) diagnostics: &'static str,
    pub(crate) diagnostics_log_details: &'static str,
    pub(crate) model_prefix: &'static str,
    pub(crate) label_separator: &'static str,
    pub(crate) left_paren: &'static str,
    pub(crate) right_paren: &'static str,
    pub(crate) model_ready: &'static str,
    pub(crate) model_unavailable: &'static str,
    pub(crate) platform_capabilities_missing: &'static str,
    pub(crate) platform_capabilities_prefix: &'static str,
    pub(crate) settings_loading: &'static str,
    pub(crate) roots: &'static str,
    pub(crate) excludes: &'static str,
    pub(crate) root_status_unknown: &'static str,
    pub(crate) root_files: &'static str,
    pub(crate) root_watching: &'static str,
    pub(crate) root_watch_interrupted: &'static str,
    pub(crate) root_offline: &'static str,
    pub(crate) root_acl_skipped: &'static str,
    pub(crate) root_toggle: &'static str,
    pub(crate) reconcile: &'static str,
    pub(crate) rescan: &'static str,
    pub(crate) remove: &'static str,
    pub(crate) browse: &'static str,
    pub(crate) add: &'static str,
    pub(crate) remove_selected: &'static str,
    pub(crate) recapture_hotkey: &'static str,
    pub(crate) reset_hotkey: &'static str,
    pub(crate) rebuild_index: &'static str,
    pub(crate) export_diagnostics: &'static str,
    pub(crate) open_logs: &'static str,
    pub(crate) pause: &'static str,
    pub(crate) resume: &'static str,
}

pub(crate) fn settings_text(language: UiLanguage) -> SettingsText {
    let resolved = language.resolve(system_ui_language());
    let english = resolved == UiLanguage::English;
    SettingsText {
        english,
        title: if english { "Settings" } else { "索引设置" },
        general: if english { "General" } else { "通用" },
        startup: if english {
            "Start at login"
        } else {
            "开机自动启动"
        },
        query: if english {
            "Query on launch"
        } else {
            "唤起时查询内容"
        },
        open: if english {
            "Default open action"
        } else {
            "默认打开方式"
        },
        language: if english { "Language" } else { "语言" },
        privacy: if english { "Privacy" } else { "隐私" },
        query_history: if english {
            "Save search history"
        } else {
            "保存搜索历史"
        },
        query_history_retention: if english {
            "History retention"
        } else {
            "历史保留"
        },
        clear_query_history: if english {
            "Clear search history"
        } else {
            "立即清空搜索历史"
        },
        appearance: if english { "Appearance" } else { "外观" },
        reduced_motion: if english {
            "Reduced motion"
        } else {
            "减少动画"
        },
        hotkey: if english {
            "Global hotkey"
        } else {
            "全局快捷键"
        },
        duplicate_hover: if english {
            "Duplicate hover expansion"
        } else {
            "重复文件悬停展开"
        },
        terminal: if english { "Terminal" } else { "终端" },
        terminal_test: if english {
            "Test Open Terminal Here"
        } else {
            "测试在此处打开终端"
        },
        search: if english { "Search" } else { "搜索" },
        scope: if english {
            "Default scope"
        } else {
            "默认范围"
        },
        fuzzy: if english {
            "Fuzzy matching"
        } else {
            "模糊匹配"
        },
        semantic: if english {
            "Semantic search"
        } else {
            "语义搜索"
        },
        hidden_files: if english {
            "Index hidden files"
        } else {
            "索引隐藏文件"
        },
        duplicate_badge: if english {
            "Show Exact Duplicate badge"
        } else {
            "Exact Duplicate 显示数量 badge"
        },
        native_context_menu: if english {
            "Enable system context menu"
        } else {
            "启用系统右键菜单"
        },
        performance: if english {
            "Indexing & Performance"
        } else {
            "索引与性能"
        },
        index_mode_auto: if english {
            "Adaptive (default)"
        } else {
            "自适应（默认）"
        },
        index_mode_quiet: if english { "Quiet" } else { "安静" },
        index_mode_fast: if english {
            "Fast indexing"
        } else {
            "快速索引"
        },
        performance_loading: if english {
            "Reading background resource policy…"
        } else {
            "正在读取后台资源策略…"
        },
        diagnostics: if english {
            "Advanced Diagnostics"
        } else {
            "高级诊断"
        },
        diagnostics_log_details: if english {
            "Logs: data/logs (daemon/indexd/queryd, ~2 MiB rolling cap each)"
        } else {
            "日志：data/logs（daemon/indexd/queryd，各滚动约 2 MiB 上限）"
        },
        model_prefix: if english { "Model" } else { "模型" },
        label_separator: if english { ": " } else { "：" },
        left_paren: if english { " (" } else { "（" },
        right_paren: if english { ")" } else { "）" },
        model_ready: if english { "ready" } else { "就绪" },
        model_unavailable: if english { "unavailable" } else { "不可用" },
        platform_capabilities_missing: if english {
            "Platform capabilities: not reported by backend"
        } else {
            "平台能力：后台未报告"
        },
        platform_capabilities_prefix: if english {
            "Platform capabilities"
        } else {
            "平台能力"
        },
        settings_loading: if english {
            "Loading index settings…"
        } else {
            "正在载入索引设置…"
        },
        roots: if english {
            "Scan locations"
        } else {
            "扫描位置"
        },
        excludes: if english {
            "Excluded locations"
        } else {
            "排除位置"
        },
        root_status_unknown: if english {
            "status unknown"
        } else {
            "状态未知"
        },
        root_files: if english { "files" } else { "个文件" },
        root_watching: if english { "watching" } else { "监视中" },
        root_watch_interrupted: if english {
            "watch interrupted"
        } else {
            "监视中断"
        },
        root_offline: if english { "offline" } else { "离线" },
        root_acl_skipped: if english { "ACL skipped" } else { "ACL 跳过" },
        root_toggle: if english {
            "Enable / Pause"
        } else {
            "启用 / 暂停"
        },
        reconcile: if english { "Re-sync" } else { "重新同步" },
        rescan: if english { "Re-scan" } else { "重新扫描" },
        remove: if english { "Remove" } else { "移除" },
        browse: if english { "Browse…" } else { "浏览…" },
        add: if english { "Add" } else { "添加" },
        remove_selected: if english {
            "Remove selected"
        } else {
            "移除选中"
        },
        recapture_hotkey: if english { "Change" } else { "重新设置" },
        reset_hotkey: if english { "Reset" } else { "恢复默认" },
        rebuild_index: if english {
            "Rebuild index"
        } else {
            "重建索引"
        },
        export_diagnostics: if english {
            "Export diagnostics"
        } else {
            "导出诊断"
        },
        open_logs: if english {
            "Open log folder"
        } else {
            "打开日志文件夹"
        },
        pause: if english { "Pause" } else { "暂停" },
        resume: if english { "Resume" } else { "恢复" },
    }
}

impl SettingsText {
    pub(crate) fn appearance_mode_label(&self, mode: AppearanceMode) -> &'static str {
        mode.label()
    }

    pub(crate) fn density_label(&self, density: UiDensity) -> &'static str {
        match (density, self.english) {
            (UiDensity::Standard, true) => "Standard",
            (UiDensity::Compact, true) => "Compact",
            _ => density.label(),
        }
    }

    pub(crate) fn terminal_preference_label(&self, preference: TerminalPreference) -> &'static str {
        match (preference, self.english) {
            (TerminalPreference::SystemDefault, true) => "System default",
            (TerminalPreference::WindowsTerminal, true) => "Windows Terminal",
            (TerminalPreference::Custom, true) => "Custom command",
            _ => preference.label(),
        }
    }

    pub(crate) fn scope_label(&self, scope: DefaultSearchScope) -> &'static str {
        match (scope, self.english) {
            (DefaultSearchScope::All, true) => "All",
            (DefaultSearchScope::Documents, true) => "Documents",
            (DefaultSearchScope::Images, true) => "Images",
            (DefaultSearchScope::Videos, true) => "Videos",
            (DefaultSearchScope::Audio, true) => "Audio",
            _ => scope.label(),
        }
    }

    pub(crate) fn duplicate_hover_labels(&self) -> [&'static str; 6] {
        if self.english {
            ["Off", "0.5s", "1.0s", "1.5s", "2.0s", "Custom"]
        } else {
            ["关闭", "0.5 秒", "1.0 秒", "1.5 秒", "2.0 秒", "自定义"]
        }
    }
}

impl LauncherQueryBehavior {
    pub(crate) const ALL: [Self; 2] = [Self::SelectAll, Self::Clear];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::SelectAll => "全选上次查询",
            Self::Clear => "自动清空",
        }
    }
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::SelectAll => "select_all",
            Self::Clear => "clear",
        }
    }
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }
    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum DefaultOpenAction {
    #[default]
    Open,
    Reveal,
}

impl DefaultOpenAction {
    pub(crate) const ALL: [Self; 2] = [Self::Open, Self::Reveal];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => "打开文件",
            Self::Reveal => "在文件管理器中显示",
        }
    }
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Reveal => "reveal",
        }
    }
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }
    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum DefaultSearchScope {
    #[default]
    All,
    Documents,
    Images,
    Videos,
    Audio,
}

impl DefaultSearchScope {
    pub(crate) const ALL: [Self; 5] = [
        Self::All,
        Self::Documents,
        Self::Images,
        Self::Videos,
        Self::Audio,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Documents => "文档",
            Self::Images => "图片",
            Self::Videos => "视频",
            Self::Audio => "音频",
        }
    }

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Documents => "documents",
            Self::Images => "images",
            Self::Videos => "videos",
            Self::Audio => "audio",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == value)
    }

    pub(crate) fn index(self) -> usize {
        Self::ALL.iter().position(|item| *item == self).unwrap_or(0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GuiSettings {
    pub(crate) hotkey: HotkeySpec,
    pub(crate) duplicate_hover_ms: u32,
    pub(crate) appearance: AppearanceMode,
    pub(crate) density: UiDensity,
    pub(crate) reduced_motion: bool,
    pub(crate) fuzzy: bool,
    pub(crate) semantic: bool,
    pub(crate) default_scope: DefaultSearchScope,
    pub(crate) duplicate_badge: bool,
    pub(crate) terminal: TerminalPreference,
    pub(crate) terminal_command: String,
    pub(crate) native_file_context_menu: bool,
    pub(crate) query_history_enabled: bool,
    pub(crate) query_history_retention_days: u32,
    pub(crate) startup: bool,
    pub(crate) language: UiLanguage,
    pub(crate) query_behavior: LauncherQueryBehavior,
    pub(crate) default_open: DefaultOpenAction,
    pub(crate) onboarding_completed: bool,
}

pub(crate) fn hotkey_capture_label(capturing: bool, hotkey: Option<&HotkeySpec>) -> String {
    if capturing {
        return "请按下完整组合（Esc 取消）".to_owned();
    }
    hotkey.map(|hotkey| hotkey.display()).unwrap_or_default()
}

pub(crate) fn hotkey_from_captured_key(
    vk: u16,
    modifiers: u32,
) -> Result<HotkeySpec, &'static str> {
    if modifiers == 0 {
        return Err("快捷键必须包含 Ctrl、Alt、Shift 或 Win");
    }
    let is_modifier = matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C);
    let is_supported = matches!(vk, 0x08..=0x09 | 0x0D | 0x20..=0x28 | 0x2E | 0x30..=0x39 | 0x41..=0x5A | 0x70..=0x87);
    if is_modifier || !is_supported {
        return Err("快捷键主键无效");
    }
    Ok(HotkeySpec { vk, modifiers })
}

pub(crate) fn current_hotkey_modifiers() -> u32 {
    let mut modifiers = 0_u32;
    if unsafe { GetKeyState(VK_CONTROL as i32) } < 0 {
        modifiers |= MOD_CONTROL;
    }
    if unsafe { GetKeyState(VK_MENU as i32) } < 0 {
        modifiers |= MOD_ALT;
    }
    if unsafe { GetKeyState(VK_SHIFT as i32) } < 0 {
        modifiers |= MOD_SHIFT;
    }
    if unsafe { GetKeyState(VK_LWIN as i32) } < 0 || unsafe { GetKeyState(VK_RWIN as i32) } < 0 {
        modifiers |= MOD_WIN;
    }
    modifiers
}

pub(crate) fn parse_hotkey(raw: &str) -> Result<HotkeySpec, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("快捷键不能为空");
    }
    if raw.chars().count() > HOTKEY_SPEC_MAX_CHARS {
        return Err("快捷键过长");
    }
    let parts: Vec<&str> = raw.split('+').map(str::trim).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return Err("快捷键格式无效");
    }
    let (modifier_parts, key_part) = parts.split_at(parts.len() - 1);
    let mut modifiers = 0_u32;
    for part in modifier_parts {
        let bit = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => MOD_CONTROL,
            "alt" => MOD_ALT,
            "shift" => MOD_SHIFT,
            "win" => MOD_WIN,
            _ => return Err("快捷键修饰键无效"),
        };
        if modifiers & bit != 0 {
            return Err("快捷键修饰键重复");
        }
        modifiers |= bit;
    }
    if modifiers == 0 {
        return Err("快捷键必须包含 Ctrl、Alt、Shift 或 Win");
    }
    let vk = hotkey_virtual_key(&key_part[0].to_ascii_lowercase()).ok_or("快捷键主键无效")?;
    Ok(HotkeySpec { vk, modifiers })
}

fn hotkey_virtual_key(name: &str) -> Option<u16> {
    let mapped = match name {
        "space" => 0x20,
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" => 0x0D,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "delete" => 0x2E,
        _ => {
            let bytes = name.as_bytes();
            if bytes.len() == 1 {
                let byte = bytes[0].to_ascii_uppercase();
                if byte.is_ascii_alphanumeric() {
                    u16::from(byte)
                } else {
                    return None;
                }
            } else if name.len() >= 2
                && name.starts_with('f')
                && name[1..]
                    .parse::<u8>()
                    .is_ok_and(|number| (1..=24).contains(&number))
            {
                0x70 + u16::from(name[1..].parse::<u8>().unwrap_or(0) - 1)
            } else {
                return None;
            }
        }
    };
    Some(mapped)
}

fn hotkey_display_name(vk: u16) -> String {
    match vk {
        0x08 => "backspace".to_owned(),
        0x09 => "tab".to_owned(),
        0x0D => "enter".to_owned(),
        0x20 => "space".to_owned(),
        0x21 => "pageup".to_owned(),
        0x22 => "pagedown".to_owned(),
        0x23 => "end".to_owned(),
        0x24 => "home".to_owned(),
        0x25..=0x28 => [
            "left", "up", "right", "down", "left", "up", "right", "down", "left", "up", "right",
            "down", "left", "up", "right", "down",
        ][(vk - 0x25) as usize]
            .to_owned(),
        0x2E => "delete".to_owned(),
        0x30..=0x39 => char::from_u32(u32::from(vk)).unwrap_or('?').to_string(),
        0x41..=0x5A => char::from_u32(u32::from(vk))
            .unwrap_or('?')
            .to_string()
            .to_lowercase(),
        0x70..=0x87 => format!("f{}", vk - 0x70 + 1),
        _ => format!("0x{vk:02X}"),
    }
}

pub(crate) fn gui_settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("gui.toml")
}

pub(crate) fn default_gui_settings() -> GuiSettings {
    GuiSettings {
        hotkey: parse_hotkey("alt+2").unwrap_or(HotkeySpec {
            vk: VK_2,
            modifiers: MOD_ALT,
        }),
        duplicate_hover_ms: DEFAULT_DUPLICATE_HOVER_MS,
        appearance: AppearanceMode::System,
        density: UiDensity::Standard,
        reduced_motion: false,
        fuzzy: true,
        semantic: true,
        default_scope: DefaultSearchScope::default(),
        duplicate_badge: true,
        terminal: TerminalPreference::SystemDefault,
        terminal_command: String::new(),
        native_file_context_menu: true,
        query_history_enabled: true,
        query_history_retention_days: 30,
        startup: false,
        language: UiLanguage::default(),
        query_behavior: LauncherQueryBehavior::default(),
        default_open: DefaultOpenAction::default(),
        onboarding_completed: false,
    }
}

pub(crate) fn load_gui_settings(path: &Path) -> GuiSettings {
    let default = default_gui_settings();
    let table = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| toml::from_str::<toml::Table>(&raw).ok())
        .unwrap_or_default();
    let hotkey = table
        .get("hotkey")
        .and_then(toml::Value::as_str)
        .and_then(|value| parse_hotkey(value).ok())
        .unwrap_or(default.hotkey);
    let duplicate_hover_ms = table
        .get("duplicate_hover_ms")
        .and_then(toml::Value::as_integer)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| {
            DUPLICATE_HOVER_OPTIONS_MS.contains(value) || duplicate_hover_ms_is_valid(*value)
        })
        .unwrap_or(default.duplicate_hover_ms);
    let appearance = table
        .get("appearance")
        .and_then(toml::Value::as_str)
        .and_then(AppearanceMode::parse)
        .unwrap_or(default.appearance);
    let density = table
        .get("density")
        .and_then(toml::Value::as_str)
        .and_then(UiDensity::parse)
        .unwrap_or(default.density);
    let reduced_motion = table
        .get("reduced_motion")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.reduced_motion);
    let fuzzy = table
        .get("fuzzy")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.fuzzy);
    let semantic = table
        .get("semantic")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.semantic);
    let default_scope = table
        .get("default_scope")
        .and_then(toml::Value::as_str)
        .and_then(DefaultSearchScope::parse)
        .unwrap_or(default.default_scope);
    let duplicate_badge = table
        .get("duplicate_badge")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.duplicate_badge);
    let terminal = table
        .get("terminal")
        .and_then(toml::Value::as_str)
        .and_then(TerminalPreference::parse)
        .unwrap_or(default.terminal);
    let terminal_command = table
        .get("terminal_command")
        .and_then(toml::Value::as_str)
        .map(bounded_terminal_command)
        .unwrap_or(default.terminal_command.clone());
    let native_file_context_menu = table
        .get("native_file_context_menu")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.native_file_context_menu);
    let query_history_enabled = table
        .get("query_history_enabled")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.query_history_enabled);
    let query_history_retention_days = table
        .get("query_history_retention_days")
        .and_then(toml::Value::as_integer)
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| QUERY_HISTORY_RETENTION_OPTIONS_DAYS.contains(value))
        .unwrap_or(default.query_history_retention_days);
    let startup = table
        .get("startup")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.startup);
    let language = table
        .get("language")
        .and_then(toml::Value::as_str)
        .and_then(UiLanguage::parse)
        .unwrap_or(default.language);
    let query_behavior = table
        .get("query_behavior")
        .and_then(toml::Value::as_str)
        .and_then(LauncherQueryBehavior::parse)
        .unwrap_or(default.query_behavior);
    let default_open = table
        .get("default_open")
        .and_then(toml::Value::as_str)
        .and_then(DefaultOpenAction::parse)
        .unwrap_or(default.default_open);
    let onboarding_completed = table
        .get("onboarding_completed")
        .and_then(toml::Value::as_bool)
        .unwrap_or(default.onboarding_completed);
    GuiSettings {
        hotkey,
        duplicate_hover_ms,
        appearance,
        density,
        reduced_motion,
        fuzzy,
        semantic,
        default_scope,
        duplicate_badge,
        terminal,
        terminal_command,
        native_file_context_menu,
        query_history_enabled,
        query_history_retention_days,
        startup,
        language,
        query_behavior,
        default_open,
        onboarding_completed,
    }
}

pub(crate) fn save_gui_settings(path: &Path, settings: &GuiSettings) -> Result<(), &'static str> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| "无法创建设置目录")?;
    }
    let mut table = toml::Table::new();
    table.insert(
        "hotkey".to_owned(),
        toml::Value::String(settings.hotkey.display()),
    );
    table.insert(
        "duplicate_hover_ms".to_owned(),
        toml::Value::Integer(i64::from(settings.duplicate_hover_ms)),
    );
    table.insert(
        "appearance".to_owned(),
        toml::Value::String(settings.appearance.key().to_owned()),
    );
    table.insert(
        "density".to_owned(),
        toml::Value::String(settings.density.key().to_owned()),
    );
    table.insert(
        "reduced_motion".to_owned(),
        toml::Value::Boolean(settings.reduced_motion),
    );
    table.insert("fuzzy".to_owned(), toml::Value::Boolean(settings.fuzzy));
    table.insert(
        "semantic".to_owned(),
        toml::Value::Boolean(settings.semantic),
    );
    table.insert(
        "default_scope".to_owned(),
        toml::Value::String(settings.default_scope.key().to_owned()),
    );
    table.insert(
        "duplicate_badge".to_owned(),
        toml::Value::Boolean(settings.duplicate_badge),
    );
    table.insert(
        "terminal".to_owned(),
        toml::Value::String(settings.terminal.key().to_owned()),
    );
    table.insert(
        "terminal_command".to_owned(),
        toml::Value::String(settings.terminal_command.clone()),
    );
    table.insert(
        "native_file_context_menu".to_owned(),
        toml::Value::Boolean(settings.native_file_context_menu),
    );
    table.insert(
        "query_history_enabled".to_owned(),
        toml::Value::Boolean(settings.query_history_enabled),
    );
    table.insert(
        "query_history_retention_days".to_owned(),
        toml::Value::Integer(i64::from(settings.query_history_retention_days)),
    );
    table.insert("startup".to_owned(), toml::Value::Boolean(settings.startup));
    table.insert(
        "language".to_owned(),
        toml::Value::String(settings.language.key().to_owned()),
    );
    table.insert(
        "query_behavior".to_owned(),
        toml::Value::String(settings.query_behavior.key().to_owned()),
    );
    table.insert(
        "default_open".to_owned(),
        toml::Value::String(settings.default_open.key().to_owned()),
    );
    table.insert(
        "onboarding_completed".to_owned(),
        toml::Value::Boolean(settings.onboarding_completed),
    );
    let raw = toml::to_string(&table).map_err(|_| "无法序列化设置")?;
    let temporary = path.with_extension("toml.tmp");
    {
        let mut file = std::fs::File::create(&temporary).map_err(|_| "无法写入设置")?;
        file.write_all(raw.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|_| "无法写入设置")?;
    }
    std::fs::rename(&temporary, path).map_err(|_| "无法提交设置")?;
    Ok(())
}

fn wide_utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn startup_command(program: &Path) -> Result<String, &'static str> {
    if !program.is_absolute() {
        return Err("启动程序路径必须是绝对路径");
    }
    let text = program.as_os_str().to_string_lossy();
    if text.contains('\0') || text.chars().count() > MAX_PATH_LEN {
        return Err("启动程序路径无效或过长");
    }
    Ok(format!("\"{text}\""))
}

pub(crate) fn set_login_startup(enabled: bool) -> Result<(), &'static str> {
    let program = std::env::current_exe().map_err(|_| "无法获取启动程序路径")?;
    let subkey = wide_utf16("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let value_name = wide_utf16("OmniReperePersonalSearch");
    let mut key: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null_mut(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || key.is_null() {
        return Err("无法更新开机启动");
    }
    let result = if enabled {
        let command = startup_command(&program)?;
        let mut data: Vec<u8> = command
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let size = u32::try_from(data.len()).map_err(|_| "启动命令过长")?;
        unsafe { RegSetValueExW(key, value_name.as_ptr(), 0, REG_SZ, data.as_mut_ptr(), size) }
    } else {
        let status = unsafe { RegDeleteValueW(key, value_name.as_ptr()) };
        if status == ERROR_FILE_NOT_FOUND {
            0
        } else {
            status
        }
    };
    unsafe { RegCloseKey(key) };
    if result == 0 {
        Ok(())
    } else {
        Err("无法更新开机启动")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_parser_rejects_invalid_specs() {
        for raw in ["", "   ", "2", "alt+", "alt++2", "alt+menu+2", "alt+nokey"] {
            assert!(parse_hotkey(raw).is_err(), "{raw} should be invalid");
        }
        assert!(parse_hotkey(&format!("alt+{}", "a".repeat(65))).is_err());
    }

    #[test]
    fn hotkey_parser_accepts_supported_specs() {
        assert_eq!(
            parse_hotkey(" alt + 2 ").unwrap(),
            HotkeySpec {
                vk: 0x32,
                modifiers: MOD_ALT
            }
        );
        assert_eq!(
            parse_hotkey("ctrl+alt+f24").unwrap(),
            HotkeySpec {
                vk: 0x87,
                modifiers: MOD_CONTROL | MOD_ALT
            }
        );
        assert_eq!(
            parse_hotkey("win+left").unwrap(),
            HotkeySpec {
                vk: 0x25,
                modifiers: MOD_WIN
            }
        );
    }

    #[test]
    fn hotkey_display_round_trips() {
        for raw in ["alt+2", "ctrl+alt+f24", "win+left", "shift+enter"] {
            let spec = parse_hotkey(raw).unwrap();
            assert_eq!(parse_hotkey(&spec.display()).unwrap(), spec);
        }
    }

    #[test]
    fn hotkey_capture_label_shows_capture_and_current_values() {
        let hotkey = parse_hotkey("ctrl+alt+f2").unwrap();
        assert_eq!(
            hotkey_capture_label(true, Some(&hotkey)),
            "请按下完整组合（Esc 取消）"
        );
        assert_eq!(hotkey_capture_label(false, Some(&hotkey)), hotkey.display());
        assert_eq!(hotkey_capture_label(false, None), "");
    }

    #[test]
    fn hotkey_capture_accepts_only_modified_supported_keys() {
        let modifiers = MOD_CONTROL | MOD_ALT;
        assert_eq!(
            hotkey_from_captured_key(0x70, modifiers).unwrap(),
            parse_hotkey("ctrl+alt+f1").unwrap()
        );
        assert_eq!(
            hotkey_from_captured_key(0x20, MOD_WIN).unwrap(),
            parse_hotkey("win+space").unwrap()
        );
        assert!(hotkey_from_captured_key(0x20, 0).is_err());
        assert!(hotkey_from_captured_key(VK_CONTROL, modifiers).is_err());
        assert!(hotkey_from_captured_key(0x5B, MOD_WIN).is_err());
        assert!(hotkey_from_captured_key(0x88, modifiers).is_err());
    }

    #[test]
    fn default_search_scope_parse_index_and_labels_round_trip() {
        for scope in DefaultSearchScope::ALL {
            assert_eq!(DefaultSearchScope::parse(scope.key()), Some(scope));
        }
        assert!(DefaultSearchScope::parse("invalid").is_none());
        assert_eq!(DefaultSearchScope::default(), DefaultSearchScope::All);
        assert_eq!(
            DefaultSearchScope::ALL
                .iter()
                .map(|scope| scope.label())
                .collect::<Vec<_>>(),
            ["全部", "文档", "图片", "视频", "音频"]
        );
    }

    #[test]
    fn gui_settings_round_trip_to_repo_tmp() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = PathBuf::from("_tmp/tests/ps-gui-native")
            .join(format!("gui-settings-{run_id}"))
            .join("gui.toml");
        let settings = GuiSettings {
            hotkey: parse_hotkey("ctrl+alt+f2").unwrap(),
            duplicate_hover_ms: 1500,
            terminal: TerminalPreference::WindowsTerminal,
            terminal_command: String::new(),
            native_file_context_menu: false,
            fuzzy: false,
            semantic: true,
            startup: true,
            language: UiLanguage::SimplifiedChinese,
            query_behavior: LauncherQueryBehavior::Clear,
            default_open: DefaultOpenAction::Reveal,
            appearance: AppearanceMode::System,
            density: UiDensity::Standard,
            reduced_motion: false,
            default_scope: DefaultSearchScope::Videos,
            duplicate_badge: false,
            onboarding_completed: true,
            query_history_enabled: false,
            query_history_retention_days: 7,
        };
        save_gui_settings(&path, &settings).unwrap();
        assert_eq!(load_gui_settings(&path), settings);
    }

    #[test]
    fn gui_settings_reject_invalid_values() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = PathBuf::from("_tmp/tests/ps-gui-native")
            .join(format!("gui-settings-invalid-{run_id}"))
            .join("gui.toml");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, "hotkey = \"bad\"\nduplicate_hover_ms = 99999\nterminal = \"bad\"\nfuzzy = 1\nsemantic = \"bad\"\nstartup = 1\nquery_behavior = \"bad\"\ndefault_open = 2\ndefault_scope = \"invalid\"\nduplicate_badge = 3\n").unwrap();
        assert_eq!(load_gui_settings(&path), default_gui_settings());
    }

    #[test]
    fn ui_language_round_trip_and_windows_id_mapping() {
        for language in UiLanguage::ALL {
            assert_eq!(UiLanguage::parse(language.key()), Some(language));
        }
        assert_eq!(UiLanguage::parse("invalid"), None);
        assert_eq!(
            UiLanguage::ALL
                .iter()
                .map(|item| item.label())
                .collect::<Vec<_>>(),
            ["跟随系统", "English", "简体中文"]
        );
        assert_eq!(
            ui_language_from_windows_id(0x0804),
            UiLanguage::SimplifiedChinese
        );
        assert_eq!(ui_language_from_windows_id(0x0409), UiLanguage::English);
    }

    #[test]
    fn ui_language_invalid_persisted_value_falls_back_to_default() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = PathBuf::from("_tmp/tests/ps-gui-native")
            .join(format!("gui-settings-language-invalid-{run_id}"))
            .join("gui.toml");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, "language = \"invalid\"\n").unwrap();
        assert_eq!(load_gui_settings(&path), default_gui_settings());
    }

    #[test]
    fn duplicate_hover_custom_values_round_trip_and_parse_bounds() {
        let run_id = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = PathBuf::from("_tmp/tests/ps-gui-native")
            .join(format!("gui-settings-custom-hover-{run_id}"))
            .join("gui.toml");
        let mut settings = default_gui_settings();
        settings.duplicate_hover_ms = 1200;
        save_gui_settings(&path, &settings).unwrap();
        assert_eq!(load_gui_settings(&path), settings);
        assert_eq!(parse_duplicate_hover_ms("1200"), Ok(1200));
        assert_eq!(parse_duplicate_hover_ms("100"), Ok(100));
        assert_eq!(parse_duplicate_hover_ms("10000"), Ok(10000));
        assert_eq!(parse_duplicate_hover_ms("0"), Ok(0));
        assert!(parse_duplicate_hover_ms("").is_err());
        assert!(parse_duplicate_hover_ms("abc").is_err());
        assert!(parse_duplicate_hover_ms("99").is_err());
        assert!(parse_duplicate_hover_ms("10001").is_err());
        assert!(parse_duplicate_hover_ms(" 99999 ").is_err());
    }

    #[test]
    fn appearance_settings_parse_round_trip_and_fallback() {
        assert_eq!(AppearanceMode::parse("dark"), Some(AppearanceMode::Dark));
        assert_eq!(AppearanceMode::parse("bad"), None);
        assert_eq!(UiDensity::parse("compact"), Some(UiDensity::Compact));
        assert_eq!(UiDensity::parse("bad"), None);
    }

    #[test]
    fn terminal_preference_round_trip_and_fallback() {
        assert_eq!(
            TerminalPreference::parse("system_default"),
            Some(TerminalPreference::SystemDefault)
        );
        assert_eq!(
            TerminalPreference::parse("windows_terminal"),
            Some(TerminalPreference::WindowsTerminal)
        );
        assert_eq!(TerminalPreference::parse("invalid"), None);
        assert_eq!(TerminalPreference::SystemDefault.index(), 0);
        assert_eq!(TerminalPreference::WindowsTerminal.index(), 1);
        assert_eq!(TerminalPreference::Custom.index(), 2);
        assert_eq!(
            TerminalPreference::parse("custom"),
            Some(TerminalPreference::Custom)
        );
    }

    #[test]
    fn general_preferences_round_trip_and_apply() {
        for preference in LauncherQueryBehavior::ALL {
            assert_eq!(
                LauncherQueryBehavior::parse(preference.key()),
                Some(preference)
            );
        }
        for preference in DefaultOpenAction::ALL {
            assert_eq!(DefaultOpenAction::parse(preference.key()), Some(preference));
        }
        assert_eq!(LauncherQueryBehavior::parse("invalid"), None);
        assert_eq!(DefaultOpenAction::parse("invalid"), None);
        assert_eq!(LauncherQueryBehavior::SelectAll.index(), 0);
        assert_eq!(LauncherQueryBehavior::Clear.index(), 1);
        assert_eq!(DefaultOpenAction::Open.index(), 0);
        assert_eq!(DefaultOpenAction::Reveal.index(), 1);
        assert_eq!(
            startup_command(Path::new("C:\\Program Files\\ps.exe")).unwrap(),
            "\"C:\\Program Files\\ps.exe\""
        );
        assert!(startup_command(Path::new("relative/ps.exe")).is_err());
        assert!(startup_command(Path::new("ps\0.exe")).is_err());
    }
}
