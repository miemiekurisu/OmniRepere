//! Minimal compile-time UI localization for the first Settings slice.
//!
//! A full localization framework is intentionally deferred: the GUI has a
//! small, static display vocabulary, and AGENTS.md requires every dependency
//! to justify runtime/maintenance cost. The enum keys stay cheap to audit and
//! cannot silently fall back to missing string keys.

/// A display language currently shipped by the GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Zh,
    En,
}

/// Bounded text keys. A key can never be misspelled into an invisible runtime
/// fallback; adding a variant is a compiler error at every call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    Save,
    Cancel,
    PrivacyTitle,
    PrivacySubtitle,
    Language,
    LanguageHint,
    LanguageSystem,
    LanguageZh,
    LanguageEn,
    DefaultOpen,
    Open,
    Reveal,
    DefaultOpenHint,
    AutostartEnabled,
    AutostartDisabled,
    AutostartUnsupported,
    ClearOnSummon,
    ReducedMotion,
    UseLocalHistory,
    ClearSearchHistory,
    ClearRecentFiles,
    ClearPreviewCache,
    BusinessData,
    BusinessBackup,
    BusinessBackupPath,
    BusinessRestore,
    BusinessRestorePath,
    BusinessRestoreConfirm,
    BusinessBackupHint,
    ConfirmDeleteAll,
    ClearNotes,
    ClearBookmarks,
    NotesWarning,
    PreviewWarning,
    Appearance,
    CurrentAppearance,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    ResultDensity,
    Standard,
    Compact,
    DensityHint,
    ResetSettings,
    ConfirmResetSettings,
    ResetSettingsHint,
}

/// Parses a POSIX-style language tag. Unknown values use the product default.
#[cfg(any(not(windows), test))]
fn language_from_lang_value(raw: &str) -> Language {
    if raw.to_ascii_lowercase().starts_with("en") {
        Language::En
    } else {
        Language::Zh
    }
}

#[cfg(any(windows, test))]
fn language_from_langid(langid: u16) -> Language {
    if langid & 0x3ff == 0x009 {
        Language::En
    } else {
        Language::Zh
    }
}

#[cfg(windows)]
fn detect_system_language() -> Language {
    // SAFETY: GetUserDefaultUILanguage has no parameters, pointers, or thread
    // affinity requirement; the returned LANGID is copied.
    let langid = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    language_from_langid(langid)
}

#[cfg(not(windows))]
fn detect_system_language() -> Language {
    std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .map(|value| language_from_lang_value(&value))
        .unwrap_or(Language::Zh)
}

/// Resolves a persisted preference without caching stale OS state.
pub fn resolve(preference: crate::settings::UiLanguage) -> Language {
    match preference {
        crate::settings::UiLanguage::System => detect_system_language(),
        crate::settings::UiLanguage::Zh => Language::Zh,
        crate::settings::UiLanguage::En => Language::En,
    }
}

pub const fn text(language: Language, key: Text) -> &'static str {
    match (language, key) {
        (Language::Zh, Text::Save) => "保存",
        (Language::En, Text::Save) => "Save",
        (Language::Zh, Text::Cancel) => "取消",
        (Language::En, Text::Cancel) => "Cancel",
        (Language::Zh, Text::PrivacyTitle) => "隐私与外观",
        (Language::En, Text::PrivacyTitle) => "Privacy & Appearance",
        (Language::Zh, Text::PrivacySubtitle) => "控制本地痕迹和整体主题",
        (Language::En, Text::PrivacySubtitle) => "Control local traces and the overall theme",
        (Language::Zh, Text::Language) => "界面语言",
        (Language::En, Text::Language) => "Interface language",
        (Language::Zh, Text::LanguageHint) => {
            "当前设置卡立即生效；保存后持久化。English 覆盖范围将分阶段扩展。"
        }
        (Language::En, Text::LanguageHint) => {
            "Applies to this settings card now; persists after Save. English coverage expands in phases."
        }
        (Language::Zh, Text::LanguageSystem) => "跟随系统",
        (Language::En, Text::LanguageSystem) => "Follow system",
        (Language::Zh, Text::LanguageZh) => "中文",
        (Language::En, Text::LanguageZh) => "中文",
        (Language::Zh, Text::LanguageEn) => "English (partial)",
        (Language::En, Text::LanguageEn) => "English (partial)",
        (Language::Zh, Text::DefaultOpen) => "默认打开方式",
        (Language::En, Text::DefaultOpen) => "Default open action",
        (Language::Zh, Text::Open) => "打开文件",
        (Language::En, Text::Open) => "Open file",
        (Language::Zh, Text::Reveal) => "显示位置",
        (Language::En, Text::Reveal) => "Reveal in folder",
        (Language::Zh, Text::DefaultOpenHint) => {
            "Enter / 双击使用；显示位置在文件管理器中定位结果。"
        }
        (Language::En, Text::DefaultOpenHint) => {
            "Used by Enter / double-click; Reveal locates the result in the file manager."
        }
        (Language::Zh, Text::AutostartEnabled) => "开机启动（当前系统状态: 已启用）",
        (Language::En, Text::AutostartEnabled) => "Launch at login (current system state: enabled)",
        (Language::Zh, Text::AutostartDisabled) => "开机启动（当前系统状态: 未启用）",
        (Language::En, Text::AutostartDisabled) => {
            "Launch at login (current system state: disabled)"
        }
        (Language::Zh, Text::AutostartUnsupported) => "开机启动: 当前平台暂不支持",
        (Language::En, Text::AutostartUnsupported) => {
            "Launch at login: unsupported on this platform"
        }
        (Language::Zh, Text::ClearOnSummon) => "每次唤起清空上次 query",
        (Language::En, Text::ClearOnSummon) => "Clear last query on every summon",
        (Language::Zh, Text::ReducedMotion) => "减少动画（直接展开）",
        (Language::En, Text::ReducedMotion) => "Reduce motion (expand immediately)",
        (Language::Zh, Text::UseLocalHistory) => "使用本地访问历史（最近打开 / 最近搜索）",
        (Language::En, Text::UseLocalHistory) => {
            "Use local access history (recent opens / searches)"
        }
        (Language::Zh, Text::ClearSearchHistory) => "清理搜索历史",
        (Language::En, Text::ClearSearchHistory) => "Clear search history",
        (Language::Zh, Text::ClearRecentFiles) => "清理最近打开记录",
        (Language::En, Text::ClearRecentFiles) => "Clear recent opens",
        (Language::Zh, Text::ClearPreviewCache) => "清理预览缓存",
        (Language::En, Text::ClearPreviewCache) => "Clear preview cache",
        (Language::Zh, Text::BusinessData) => "业务数据",
        (Language::En, Text::BusinessData) => "Business data",
        (Language::Zh, Text::BusinessBackup) => "备份",
        (Language::En, Text::BusinessBackup) => "Backup",
        (Language::Zh, Text::BusinessBackupPath) => "备份文件路径",
        (Language::En, Text::BusinessBackupPath) => "Backup file path",
        (Language::Zh, Text::BusinessRestore) => "恢复",
        (Language::En, Text::BusinessRestore) => "Restore",
        (Language::Zh, Text::BusinessRestorePath) => "备份源路径",
        (Language::En, Text::BusinessRestorePath) => "Restore source path",
        (Language::Zh, Text::BusinessRestoreConfirm) => "确认恢复",
        (Language::En, Text::BusinessRestoreConfirm) => "Confirm restore",
        (Language::Zh, Text::BusinessBackupHint) => {
            "路径必须是绝对路径；备份目标不能已存在，恢复会替换当前业务数据。"
        }
        (Language::En, Text::BusinessBackupHint) => {
            "Paths must be absolute; the backup target must not exist, and restore replaces current business data."
        }
        (Language::Zh, Text::ConfirmDeleteAll) => "确认全部删除",
        (Language::En, Text::ConfirmDeleteAll) => "Confirm delete all",
        (Language::Zh, Text::ClearNotes) => "清理 Notes",
        (Language::En, Text::ClearNotes) => "Clear Notes",
        (Language::Zh, Text::ClearBookmarks) => "清理 Bookmarks",
        (Language::En, Text::ClearBookmarks) => "Clear Bookmarks",
        (Language::Zh, Text::NotesWarning) => "Notes 同时删除独立笔记和文件附注；操作不可恢复。",
        (Language::En, Text::NotesWarning) => {
            "Notes removes standalone notes and file notes; this cannot be undone."
        }
        (Language::Zh, Text::PreviewWarning) => {
            "仅删除可再生成的图片预览，不删除原始文件；需要后台已连接。"
        }
        (Language::En, Text::PreviewWarning) => {
            "Deletes only regenerable image previews, never original files; requires the backend."
        }
        (Language::Zh, Text::Appearance) => "外观",
        (Language::En, Text::Appearance) => "Appearance",
        (Language::Zh, Text::CurrentAppearance) => "当前外观",
        (Language::En, Text::CurrentAppearance) => "Current appearance",
        (Language::Zh, Text::ThemeSystem) => "跟随系统",
        (Language::En, Text::ThemeSystem) => "Follow system",
        (Language::Zh, Text::ThemeLight) => "浅色",
        (Language::En, Text::ThemeLight) => "Light",
        (Language::Zh, Text::ThemeDark) => "深色",
        (Language::En, Text::ThemeDark) => "Dark",
        (Language::Zh, Text::ResultDensity) => "结果行密度",
        (Language::En, Text::ResultDensity) => "Result-row density",
        (Language::Zh, Text::Standard) => "标准",
        (Language::En, Text::Standard) => "Standard",
        (Language::Zh, Text::Compact) => "紧凑",
        (Language::En, Text::Compact) => "Compact",
        (Language::Zh, Text::DensityHint) => "紧凑模式显示更多结果行，保存后立即应用。",
        (Language::En, Text::DensityHint) => {
            "Compact mode shows more result rows and applies immediately after saving."
        }
        (Language::Zh, Text::ResetSettings) => "恢复默认设置",
        (Language::En, Text::ResetSettings) => "Reset settings",
        (Language::Zh, Text::ConfirmResetSettings) => "确认恢复默认",
        (Language::En, Text::ConfirmResetSettings) => "Confirm reset",
        (Language::Zh, Text::ResetSettingsHint) => "恢复默认偏好与索引、笔记、收藏数据无关。",
        (Language::En, Text::ResetSettingsHint) => {
            "Resetting preferences does not affect indexes, notes, or favorites."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_language_values_parse_prefixes_and_fallbacks() {
        assert_eq!(language_from_lang_value("en_US.UTF-8"), Language::En);
        assert_eq!(language_from_lang_value("zh-CN@cjk"), Language::Zh);
        assert_eq!(language_from_lang_value("C"), Language::Zh);
        assert_eq!(language_from_lang_value(""), Language::Zh);
    }

    #[test]
    fn windows_langid_maps_primary_language() {
        assert_eq!(language_from_langid(0x0409), Language::En);
        assert_eq!(language_from_langid(0x0804), Language::Zh);
        assert_eq!(language_from_langid(0), Language::Zh);
    }

    #[test]
    fn resolve_honors_explicit_choices_and_detects_system() {
        assert_eq!(resolve(crate::settings::UiLanguage::Zh), Language::Zh);
        assert_eq!(resolve(crate::settings::UiLanguage::En), Language::En);
        let system = resolve(crate::settings::UiLanguage::System);
        assert!(matches!(system, Language::Zh | Language::En));
    }

    #[test]
    fn translations_are_bounded_by_enum_keys() {
        let keys = [
            Text::Save,
            Text::Cancel,
            Text::PrivacyTitle,
            Text::PrivacySubtitle,
            Text::Language,
            Text::LanguageHint,
            Text::LanguageSystem,
            Text::LanguageZh,
            Text::LanguageEn,
            Text::DefaultOpen,
            Text::Open,
            Text::Reveal,
            Text::DefaultOpenHint,
            Text::AutostartEnabled,
            Text::AutostartDisabled,
            Text::AutostartUnsupported,
            Text::ClearOnSummon,
            Text::ReducedMotion,
            Text::UseLocalHistory,
            Text::ClearSearchHistory,
            Text::ClearRecentFiles,
            Text::ClearPreviewCache,
            Text::BusinessData,
            Text::BusinessBackup,
            Text::BusinessBackupPath,
            Text::BusinessRestore,
            Text::BusinessRestorePath,
            Text::BusinessRestoreConfirm,
            Text::BusinessBackupHint,
            Text::ConfirmDeleteAll,
            Text::ClearNotes,
            Text::ClearBookmarks,
            Text::NotesWarning,
            Text::PreviewWarning,
            Text::Appearance,
            Text::CurrentAppearance,
            Text::ThemeSystem,
            Text::ThemeLight,
            Text::ThemeDark,
            Text::ResultDensity,
            Text::Standard,
            Text::Compact,
            Text::DensityHint,
            Text::ResetSettings,
            Text::ConfirmResetSettings,
            Text::ResetSettingsHint,
        ];
        for key in keys {
            assert!(!text(Language::Zh, key).is_empty());
            assert!(!text(Language::En, key).is_empty());
        }
    }
}
