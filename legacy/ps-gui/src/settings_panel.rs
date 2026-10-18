//! settings_panel — the Settings dialog as its own OS window.
//!
//! SS (2 windows): the Settings window and the floating search box are two
//! independent windows. The dialog runs in a second egui viewport, so every
//! piece of state it edits lives here and is shared with the main viewport
//! through `Arc<Mutex<Panel>>`. Business actions (persist, hotkey
//! re-registration, folder picker, verb probe) are posted as [`Cmd`] on a
//! bounded channel; the App (main viewport) performs them and writes results
//! back into the panel. The panel itself never touches the daemon or the
//! settings file, so it can never corrupt applied state on its own.
//!
//! Bounds (AGENTS.md): the command channel is bounded (`sync_channel(32)`)
//! and `try_send`-only, so a wedged settings pass can neither grow memory nor
//! block; all user-edited text is bounded by the same limits as the old
//! in-window panel (hotkey parse rejects, exclude list capped by
//! `MAX_RULES`, verb report capped by `shellmenu::MAX_VERBS`).

use crate::eframe::egui;
use ps_fs::MAX_RULES;
use ps_ipc::IndexAction;
use std::sync::LazyLock;
use std::sync::mpsc;

/// Bounded capacity of the Settings command queue (AGENTS.md: bounded queues).
pub const CMD_QUEUE: usize = 32;

use super::chord_from_key;

/// Viewport id of the Settings window (unique within the app).
pub static VIEWPORT_ID: LazyLock<egui::ViewportId> =
    LazyLock::new(|| egui::ViewportId::from_hash_of("ps-gui-settings"));

/// Bounded command queue from the Settings viewport to the main viewport.
/// Intent from the Settings viewport to the App (main viewport). The App is
/// the only owner of daemon IPC, the settings file and the hotkey handle, so
/// every business action is requested here and performed there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// Commit the draft (normalise + persist + re-project) and close.
    Save,
    /// Discard the draft and close.
    Cancel,
    /// Restore the platform default hotkey chord.
    ResetHotkey,
    /// Restore all editable settings to safe defaults after confirmation.
    ResetAll,
    /// Hotkey capture finished with a canonical chord string.
    Hotkey(String),
    /// Enumerate shell verbs of the current Active Result (S82).
    Probe,
    /// Drop a running verb probe and clear its report.
    ClearVerbs,
    /// Privacy -> 清理搜索历史 (doc §29): clears recent queries but keeps
    /// recent opens and the user's explicit pins.
    ClearSearchHistory,
    /// Privacy -> 清理最近打开记录 (doc §29): clears recent opens but keeps
    /// recent queries and the user's explicit pins.
    ClearRecentFiles,
    /// Privacy -> 清理预览缓存 (doc §29): sends the real ingest-owned cache
    /// invalidation request; derived previews are regenerated on demand.
    ClearPreviewCache,
    /// Privacy -> 清理 Notes (doc §29): forwards the destructive clear to
    /// ingest after an explicit second click.
    ClearNotes,
    /// Privacy -> 清理 Bookmarks (doc §29): forwards the destructive clear
    /// to ingest after an explicit second click.
    ClearBookmarks,
    /// Privacy -> backup the daemon-owned business database to a user path.
    BackupBusiness { path: String },
    /// Privacy -> restore business data from a user-selected backup file
    /// after an explicit second click.
    RestoreBusiness { path: String },
    /// Open the native folder picker for the given list.
    Pick(super::picker::Purpose),
    /// Add the trimmed path to the daemon's scan roots.
    AddScanRoot(String),
    /// Enable/disable one daemon scan root.
    ToggleScanRoot { id: i64, enabled: bool },
    /// Remove one daemon scan root.
    RemoveScanRoot(i64),
    /// Ask the daemon to discard per-file state and rescan every root.
    RescanAll,
    /// Pause or resume daemon indexing without closing Settings.
    IndexControl(IndexAction),
    /// Apply General tray/menu-bar residency to the live tray icon.
    SetTrayEnabled(bool),
    /// Apply the GUI-only search display policy for offline roots.
    SetHideOffline(bool),
    /// Launch the draft terminal preference for a bounded smoke test.
    TestTerminal(crate::settings::TerminalPref),
    /// Ask the App to send an immediate IPC ping to the live daemon pair.
    ProbeBackend,
    /// Export a privacy-safe read-only diagnostics snapshot.
    ExportDiagnostics,
    /// Open the bounded GUI log directory for local inspection.
    OpenLogDir,
}

/// One displayed exclude rule plus whether a configured root covers it.
#[derive(Debug, Clone)]
pub struct RuleLine {
    pub text: String,
    pub covered: bool,
}

/// Display-only state mirrored from the App on open and after IPC refreshes.
#[derive(Debug, Clone)]
pub struct PanelDisplay {
    pub hover_effective: String,
    pub rules: Vec<RuleLine>,
    pub launcher_monitors: Vec<(String, String)>,
    pub roots: Vec<ps_ipc::RootInfo>,
    pub root_statuses: Vec<ps_ipc::RootStatus>,
    pub index_summary: String,
    /// Whether the daemon connection is currently unhealthy. Root writes are
    /// disabled while this is true so the UI cannot pretend they succeeded.
    pub backend_down: bool,
    /// Latest daemon-reported pause state for the index controls.
    pub index_paused: bool,
    /// Latest daemon-reported hidden-file indexing policy.
    pub backend_include_hidden: bool,
    /// Latest daemon-reported governor mode (Auto when an older daemon does
    /// not publish this additive field).
    pub backend_index_mode: ps_ipc::IndexMode,
    /// Latest daemon-reported bounded analysis-lane policies.
    pub backend_analysis_l2: bool,
    pub backend_analysis_l2_clip: bool,
    pub backend_analysis_video_frames: bool,
    pub backend_analysis_video_asr_seconds: u64,
    pub backend_analysis_concepts: bool,
    /// Latest governor battery signal; `None` when the backend is older or
    /// the platform cannot answer.
    pub on_battery: Option<bool>,
    /// Latest governor fullscreen/presentation signal; `None` when unknown.
    pub user_uninterruptible: Option<bool>,
    /// Whether the live daemon advertises the bounded governor-mode control.
    pub governor_mode_supported: bool,
    /// Display-only data directory for the diagnostics card.
    pub data_dir: String,
    /// Display-only IPC endpoint for the diagnostics card.
    pub ipc_endpoint: String,
    /// Real daemon-reported capabilities for the diagnostics card.
    pub daemon_capabilities: Vec<String>,
    /// Latest model lane availability from the daemon.
    pub model_status: Option<ps_ipc::ModelStatus>,
    /// Whether this build has an OS login-launch adapter.
    pub autostart_supported: bool,
    /// Display-only actual OS registration state.
    pub autostart_active: bool,
    /// Whether this process successfully created a tray adapter.
    pub tray_supported: bool,
}

/// Privacy cleanup action waiting for its destructive second click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearKind {
    Notes,
    Bookmarks,
}

/// Which direction a user-provided business database path is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BusinessPathKind {
    Backup,
    Restore,
}

/// Fixed settings groups aligned with doc SS29.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum SettingsTab {
    #[default]
    General,
    Locations,
    Search,
    Performance,
    Shortcuts,
    Terminal,
    Appearance,
    Privacy,
    Advanced,
    Diagnostics,
}

impl SettingsTab {
    const ALL: [Self; 10] = [
        Self::General,
        Self::Locations,
        Self::Search,
        Self::Performance,
        Self::Shortcuts,
        Self::Terminal,
        Self::Appearance,
        Self::Privacy,
        Self::Advanced,
        Self::Diagnostics,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Locations => "位置",
            Self::Search => "搜索",
            Self::Performance => "性能",
            Self::Shortcuts => "快捷键",
            Self::Terminal => "终端",
            Self::Appearance => "外观",
            Self::Privacy => "隐私",
            Self::Advanced => "高级",
            Self::Diagnostics => "诊断",
        }
    }
}

/// Settings dialog state shared between the Settings viewport and the App.
///
/// `open` and the edit draft are owned here; the App mirrors applied state in
/// via [`Panel::sync_from_app`] and acts on [`Cmd`]s.
pub struct Panel {
    open: bool,
    tab: SettingsTab,
    draft: crate::settings::GuiSettings,
    hotkey_capture: bool,
    hotkey_note: String,
    /// Display-only: effective duplicate-hover dwell (set by the App).
    hover_effective: String,
    /// Display-only exclude rules (text + covered-by-root, set by the App).
    rules: Vec<RuleLine>,
    verb_report: Vec<String>,
    picker_note: String,
    picker_note_for: Option<super::picker::Purpose>,
    pick_busy: bool,
    /// New exclude rule currently being typed.
    exclude_input: String,
    /// Bounded validation feedback for the exclude editor.
    exclude_note: String,
    /// Live monitor list for the launcher-position picker: (physical key,
    /// display label). Empty on platforms without monitor enumeration, which
    /// hides every option except "follow the pointer".
    launcher_monitors: Vec<(String, String)>,
    /// Display-only live daemon roots for direct Settings maintenance.
    roots: Vec<ps_ipc::RootInfo>,
    /// Display-only live per-root status joined by root id.
    root_statuses: Vec<ps_ipc::RootStatus>,
    /// One-line live index summary; empty when the backend has not replied.
    index_summary: String,
    backend_down: bool,
    index_paused: bool,
    backend_include_hidden: bool,
    backend_index_mode: ps_ipc::IndexMode,
    backend_analysis_l2: bool,
    backend_analysis_l2_clip: bool,
    backend_analysis_video_frames: bool,
    backend_analysis_video_asr_seconds: u64,
    backend_analysis_concepts: bool,
    governor_mode_supported: bool,
    on_battery: Option<bool>,
    user_uninterruptible: Option<bool>,
    /// Display-only data directory for the diagnostics card.
    data_dir: String,
    /// Display-only IPC endpoint for the diagnostics card.
    ipc_endpoint: String,
    /// Real daemon-reported capabilities for the diagnostics card.
    daemon_capabilities: Vec<String>,
    /// Latest model lane availability from the daemon.
    model_status: Option<ps_ipc::ModelStatus>,
    /// Display-only adapter availability and actual OS registration.
    autostart_supported: bool,
    autostart_active: bool,
    /// Whether this process successfully created a tray adapter.
    tray_supported: bool,
    /// Latest scan-root operation feedback, set only by App IPC replies.
    scan_note: String,
    /// Path being typed for a new scan root.
    scan_root_input: String,
    /// Display-only feedback for settings-side state changes (e.g. privacy
    /// cleanup). IPC scan-root feedback continues to use `scan_note`.
    settings_note: String,
    /// Root id awaiting a second "确认移除" click; `None` otherwise.
    confirm_remove: Option<i64>,
    /// Root id awaiting a second "确认重扫" click; `None` otherwise.
    confirm_rescan: Option<i64>,
    /// Privacy cleanup awaiting a second click; `None` otherwise.
    confirm_clear: Option<ClearKind>,
    /// New business backup file path currently being typed.
    backup_input: String,
    /// Backup file path currently being typed for restore.
    restore_input: String,
    /// Destructive restore awaiting its second click.
    confirm_restore: bool,
    /// Full settings reset awaiting its destructive second click.
    confirm_reset_all: bool,
    /// Index rebuild awaiting its destructive second click.
    confirm_rebuild: bool,
    cmd_tx: mpsc::SyncSender<Cmd>,
}

impl Panel {
    fn preview_cache_clear_supported(&self) -> bool {
        !self.backend_down
            && self
                .daemon_capabilities
                .iter()
                .any(|capability| capability == "preview-cache-clear")
    }

    fn clear_supported(&self, kind: ClearKind) -> bool {
        let capability = match kind {
            ClearKind::Notes => "clear-notes",
            ClearKind::Bookmarks => "clear-bookmarks",
        };
        !self.backend_down
            && self
                .daemon_capabilities
                .iter()
                .any(|candidate| candidate == capability)
    }

    fn business_backup_supported(&self) -> bool {
        !self.backend_down
            && self
                .daemon_capabilities
                .iter()
                .any(|capability| capability == "business-backup")
    }

    fn reconcile_root_supported(&self) -> bool {
        !self.backend_down
            && self
                .daemon_capabilities
                .iter()
                .any(|capability| capability == "reconcile-root")
    }

    fn rescan_root_supported(&self) -> bool {
        !self.backend_down
            && self
                .daemon_capabilities
                .iter()
                .any(|capability| capability == "rescan-root")
    }

    pub fn new(cmd_tx: mpsc::SyncSender<Cmd>) -> Self {
        Self {
            open: false,
            tab: SettingsTab::default(),
            draft: crate::settings::GuiSettings::default(),
            hotkey_capture: false,
            hotkey_note: String::new(),
            hover_effective: "关闭".to_owned(),
            rules: Vec::new(),
            verb_report: Vec::new(),
            picker_note: String::new(),
            picker_note_for: None,
            pick_busy: false,
            exclude_input: String::new(),
            exclude_note: String::new(),
            launcher_monitors: Vec::new(),
            roots: Vec::new(),
            root_statuses: Vec::new(),
            index_summary: String::new(),
            backend_down: false,
            index_paused: false,
            backend_include_hidden: false,
            backend_index_mode: ps_ipc::IndexMode::Auto,
            backend_analysis_l2: false,
            backend_analysis_l2_clip: false,
            backend_analysis_video_frames: true,
            backend_analysis_video_asr_seconds: 600,
            backend_analysis_concepts: true,
            governor_mode_supported: false,
            on_battery: None,
            user_uninterruptible: None,
            data_dir: String::new(),
            ipc_endpoint: String::new(),
            daemon_capabilities: Vec::new(),
            model_status: None,
            autostart_supported: false,
            autostart_active: false,
            tray_supported: false,
            scan_note: String::new(),
            scan_root_input: String::new(),
            settings_note: String::new(),
            confirm_remove: None,
            confirm_rescan: None,
            confirm_clear: None,
            backup_input: String::new(),
            restore_input: String::new(),
            confirm_restore: false,
            confirm_reset_all: false,
            confirm_rebuild: false,
            cmd_tx,
        }
    }

    /// Whether the Settings window should exist this pass.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the dialog and refreshes the draft from applied settings.
    pub fn open_from_app(&mut self, applied: &crate::settings::GuiSettings, display: PanelDisplay) {
        self.open = true;
        self.hotkey_capture = false;
        self.confirm_reset_all = false;
        self.confirm_rebuild = false;
        self.sync_from_app(applied, display);
    }

    /// Refreshes the editable draft and display-only sections from applied
    /// state (open, save, cancel, and after any persist).
    pub fn sync_from_app(
        &mut self,
        applied: &crate::settings::GuiSettings,
        PanelDisplay {
            hover_effective,
            rules,
            launcher_monitors,
            roots,
            root_statuses,
            index_summary,
            backend_down,
            index_paused,
            backend_include_hidden,
            backend_index_mode,
            backend_analysis_l2,
            backend_analysis_l2_clip,
            backend_analysis_video_frames,
            backend_analysis_video_asr_seconds,
            backend_analysis_concepts,
            governor_mode_supported,
            on_battery,
            user_uninterruptible,
            data_dir,
            ipc_endpoint,
            daemon_capabilities,
            model_status,
            autostart_supported,
            autostart_active,
            tray_supported,
        }: PanelDisplay,
    ) {
        self.draft = applied.clone();
        self.hover_effective = hover_effective;
        self.rules = rules;
        self.launcher_monitors = launcher_monitors;
        self.roots = roots;
        self.root_statuses = root_statuses;
        self.index_summary = index_summary;
        self.backend_down = backend_down;
        self.index_paused = index_paused;
        self.backend_include_hidden = backend_include_hidden;
        self.backend_index_mode = backend_index_mode;
        self.backend_analysis_l2 = backend_analysis_l2;
        self.backend_analysis_l2_clip = backend_analysis_l2_clip;
        self.backend_analysis_video_frames = backend_analysis_video_frames;
        self.backend_analysis_video_asr_seconds = backend_analysis_video_asr_seconds;
        self.backend_analysis_concepts = backend_analysis_concepts;
        self.governor_mode_supported = governor_mode_supported;
        self.on_battery = on_battery;
        self.user_uninterruptible = user_uninterruptible;
        self.data_dir = data_dir;
        self.ipc_endpoint = ipc_endpoint;
        self.daemon_capabilities = daemon_capabilities;
        self.model_status = model_status;
        self.autostart_supported = autostart_supported;
        self.autostart_active = autostart_active;
        self.tray_supported = tray_supported;
        self.exclude_input.clear();
        self.exclude_note.clear();
        self.confirm_reset_all = false;
        if backend_down {
            self.confirm_remove = None;
            self.confirm_rescan = None;
            self.confirm_clear = None;
            self.confirm_restore = false;
            self.confirm_rebuild = false;
        }
    }

    /// Clone of the current edit draft (what a Save should commit).
    pub fn draft_clone(&self) -> crate::settings::GuiSettings {
        self.draft.clone()
    }

    fn queue_analysis_lanes(&self) {
        self.post_cmd(Cmd::IndexControl(IndexAction::SetAnalysisLanes {
            l2: self.draft.index_l2,
            l2_clip: self.draft.index_l2_clip,
            video_frames: self.draft.index_video_frames,
            video_asr_seconds: self.draft.index_video_asr_seconds,
            concepts: self.draft.index_concepts,
        }));
    }

    pub fn set_hotkey_note(&mut self, note: String) {
        self.hotkey_note = note;
    }

    pub fn set_verb_report(&mut self, lines: Vec<String>) {
        self.verb_report = lines;
    }

    pub fn clear_verb_report(&mut self) {
        self.verb_report.clear();
    }

    pub fn set_picker_note(&mut self, purpose: Option<super::picker::Purpose>, note: String) {
        self.picker_note_for = purpose;
        self.picker_note = note;
    }

    pub fn set_pick_busy(&mut self, busy: bool) {
        self.pick_busy = busy;
    }

    pub fn set_scan_note(&mut self, note: String) {
        self.scan_note = note;
    }

    pub fn set_settings_note(&mut self, note: String) {
        self.settings_note = note;
    }

    /// Applies an immediate hotkey commit without resetting other draft edits.
    pub fn set_hotkey_applied(&mut self, hotkey: String) {
        self.draft.hotkey = hotkey;
    }

    /// Applies an immediate exclude-rule change without resetting other draft
    /// edits. `rules` is the App's covered-rule projection for display.
    pub fn set_exclude_dirs_applied(&mut self, exclude_dirs: Vec<String>, rules: Vec<RuleLine>) {
        self.draft.exclude_dirs = exclude_dirs;
        self.rules = rules;
    }

    fn root_status_line(&self, root: &ps_ipc::RootInfo) -> String {
        let Some(status) = self
            .root_statuses
            .iter()
            .find(|candidate| candidate.id == root.id)
        else {
            return "状态读取中…".to_owned();
        };
        let mut parts = vec![format!("已索引 {}", status.indexed_files)];
        if status.offline {
            parts.push("当前离线".to_owned());
        }
        if !status.watcher_alive {
            parts.push("文件监控异常".to_owned());
        }
        if status.needs_reconcile {
            parts.push("待校准".to_owned());
        }
        if status.permission_denied_skipped > 0 {
            parts.push(format!("权限跳过 {}", status.permission_denied_skipped));
        }
        parts.join(" · ")
    }

    fn index_consistency_hint(&self) -> Option<&'static str> {
        (self
            .root_statuses
            .iter()
            .any(|root| root.enabled && !root.offline && root.needs_reconcile))
        .then_some(
            "检测到文件已变动或删除；后台正在校准索引。若长时间未完成，请在“位置”中全面重扫。",
        )
    }

    fn post_cmd(&self, cmd: Cmd) {
        // Bounded + non-blocking by design: a full queue means the main
        // viewport is already carrying the latest intent (settings UI is
        // human-paced, so this is never more than one slot in practice).
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Save: ask the App to commit the draft. The window stays open if
    /// persistence fails, so the error remains visible to the user.
    fn save(&mut self) {
        self.hotkey_capture = false;
        self.post_cmd(Cmd::Save);
    }

    /// Validates one newly typed exclude rule before allowing it into the
    /// bounded draft list.
    fn validated_exclude_rule(&mut self, raw: &str) -> Option<String> {
        let rule = raw.trim();
        if rule.is_empty() {
            self.exclude_note = "排除路径不能为空".to_owned();
            return None;
        }
        if rule.contains('\0') {
            self.exclude_note = "排除路径不能包含 NUL 字符".to_owned();
            return None;
        }
        if rule.chars().count() > crate::settings::MAX_PATH_CHARS {
            self.exclude_note = format!("排除路径最长 {} 个字符", crate::settings::MAX_PATH_CHARS);
            return None;
        }
        if !std::path::Path::new(rule).is_absolute() {
            self.exclude_note = "排除路径必须是绝对路径".to_owned();
            return None;
        }
        if self
            .draft
            .exclude_dirs
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(rule))
        {
            self.exclude_note = "该排除路径已存在".to_owned();
            return None;
        }
        if self.draft.exclude_dirs.len() >= crate::settings::MAX_EXCLUDE_DIRS {
            self.exclude_note = format!("排除规则最多 {} 条", crate::settings::MAX_EXCLUDE_DIRS);
            return None;
        }
        self.exclude_note.clear();
        Some(rule.to_owned())
    }

    fn validated_business_path(&self, raw: &str, kind: BusinessPathKind) -> Result<String, String> {
        let path = raw.trim();
        if path.is_empty() {
            return Err(match kind {
                BusinessPathKind::Backup => "备份路径不能为空".to_owned(),
                BusinessPathKind::Restore => "恢复路径不能为空".to_owned(),
            });
        }
        if path.contains('\0') {
            return Err("业务数据路径不能包含 NUL 字符".to_owned());
        }
        if path.chars().count() > crate::settings::MAX_PATH_CHARS {
            return Err(format!(
                "业务数据路径最长 {} 个字符",
                crate::settings::MAX_PATH_CHARS
            ));
        }
        if !std::path::Path::new(path).is_absolute() {
            return Err("业务数据路径必须是绝对路径".to_owned());
        }
        Ok(path.to_owned())
    }

    /// Cancel: discard the draft and close the window.
    fn cancel(&mut self) {
        self.open = false;
        self.hotkey_capture = false;
        self.post_cmd(Cmd::Cancel);
    }

    /// Closes after the App has proven that the save succeeded.
    pub fn close_from_app(&mut self) {
        self.open = false;
        self.hotkey_capture = false;
    }

    /// Renders the Settings window body for its own viewport.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        // Native close (X): treat like Cancel and let the viewport close.
        if ui.input(|i| i.viewport().close_requested()) {
            self.cancel();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        // Esc cancels an active hotkey capture first; otherwise it cancels
        // the dialog without saving.
        if !self.hotkey_capture && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.cancel();
            return;
        }
        // Hotkey capture (SS85): the next plain chord replaces the saved one.
        // The same canonical chord mapping as the old in-window panel, so a
        // broken capture can never reach the OS (commit_hotkey rejects it).
        if self.hotkey_capture {
            let pressed = ui.input(|i| {
                i.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key, pressed: true, ..
                    } => Some(*key),
                    _ => None,
                })
            });
            if let Some(key) = pressed
                && let Some(text) = chord_from_key(ui, key)
            {
                if text.is_empty() {
                    // Escape or a bare modifier: cancel the capture.
                    self.hotkey_capture = false;
                    self.hotkey_note.clear();
                } else {
                    self.hotkey_capture = false;
                    self.post_cmd(Cmd::Hotkey(text));
                }
                ui.ctx().request_repaint();
            }
        }

        let mut save = false;
        let mut cancel = false;
        let mut probe = false;
        let mut reset_hotkey = false;
        let mut clear_verbs = false;
        let mut clear_search_history = false;
        let mut clear_recent_files = false;
        let mut clear_preview_cache = false;
        let mut confirm_clear: Option<ClearKind> = None;
        let mut cancel_clear = false;
        let mut backup_action = false;
        let mut restore_action = false;
        let mut cancel_restore = false;
        let mut test_terminal = false;
        let mut probe_backend = false;
        let mut rebuild = false;
        let mut cancel_rebuild = false;
        let mut export_diagnostics = false;
        let mut open_log_dir = false;
        let mut reset_all = false;
        let mut cancel_reset_all = false;
        let mut pick_purpose: Option<super::picker::Purpose> = None;
        let mut add_exclude = false;
        let mut remove_exclude: Option<usize> = None;
        let language = crate::settings::UiLanguage::resolve(self.draft.ui_language);
        let tr = |key: crate::i18n::Text| crate::i18n::text(language, key);
        egui::Panel::left("settings-navigation")
            .resizable(false)
            .exact_size(112.0)
            .show(ui, |ui| {
                ui.add_space(8.0);
                ui.heading("设置");
                ui.add_space(4.0);
                for tab in SettingsTab::ALL {
                    ui.selectable_value(&mut self.tab, tab, tab.label());
                }
            });
        egui::Panel::bottom("settings-actions").show(ui, |ui| {
            ui.add_space(6.0);
            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(tr(crate::i18n::Text::Save))
                            .fill(crate::theme::active_fill(ui.visuals()))
                            .corner_radius(egui::CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    save = true;
                }
                if ui
                    .add(
                        egui::Button::new(tr(crate::i18n::Text::Cancel))
                            .corner_radius(egui::CornerRadius::same(8)),
                    )
                    .clicked()
                {
                    cancel = true;
                }
                if !self.settings_note.is_empty() {
                    super::views::hint_label(ui, &self.settings_note, false);
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("settings-main")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if matches!(self.tab, SettingsTab::Locations | SettingsTab::Performance) {
                        let (title, subtitle) = match self.tab {
                            SettingsTab::Performance => ("索引性能", "控制索引策略、暂停和资源保护"),
                            _ => ("扫描位置", "添加、启停、移除来源并控制索引"),
                        };
                        settings_card(
                            ui,
                            title,
                            subtitle,
                            |ui| self.scan_root_section(ui),
                        );
                    }
            ui.add_space(8.0);
            if self.tab == SettingsTab::Shortcuts {
                settings_card(ui, "全局快捷键", "捕获新的组合键后立即注册并保存", |ui| {
                ui.horizontal(|ui| {
                    let text = &mut self.draft.hotkey;
                    let edit = egui::TextEdit::singleline(text)
                        .hint_text("alt+2")
                        .desired_width(160.0);
                    let resp = ui.add(edit);
                    if self.hotkey_capture {
                        resp.request_focus();
                        if resp.lost_focus() {
                            self.hotkey_capture = false;
                        }
                    }
                    if ui.button("捕获").clicked() {
                        self.hotkey_capture = true;
                        self.hotkey_note.clear();
                    }
                    if ui.button("恢复默认").clicked() {
                        reset_hotkey = true;
                    }
                });
                if self.hotkey_capture {
                    ui.label("按下新的组合键（Esc 取消）…");
                    super::views::hint_label(ui, &self.hotkey_note, true);
                } else if !self.hotkey_note.is_empty() {
                    super::views::hint_label(ui, &self.hotkey_note, true);
                }
                });
            }
            ui.add_space(8.0);
            if matches!(
                self.tab,
                SettingsTab::Search
                    | SettingsTab::Locations
                    | SettingsTab::Terminal
                    | SettingsTab::Appearance
            ) {
                let (title, subtitle) = match self.tab {
                    SettingsTab::Locations => ("排除位置", "按路径前缀排除文件"),
                    SettingsTab::Terminal => ("终端", "选择打开目录时使用的终端"),
                    SettingsTab::Appearance => ("弹出位置", "选择搜索框显示在哪块屏幕"),
                    _ => ("搜索与过滤", "控制结果数量、范围和输入节流"),
                };
                settings_card(
                    ui,
                    title,
                    subtitle,
                    |ui| {
                ui.horizontal(|ui| {
                    ui.label("Duplicate 悬停展开延时");
                    let mut ms = self.draft.duplicate_hover_ms.unwrap_or(0);
                    let labels = [
                        ("关闭", 0u64),
                        ("0.5s", 500),
                        ("1.0s", 1_000),
                        ("1.5s", 1_500),
                        ("2.0s", 2_000),
                        ("3.0s", 3_000),
                    ];
                    let custom_is_active = self
                        .draft
                        .duplicate_hover_ms
                        .is_some_and(|current| !labels.iter().any(|&(_, value)| current == value));
                    for (label, value) in labels {
                        if ui
                            .selectable_label(self.draft.duplicate_hover_ms == Some(value), label)
                            .clicked()
                        {
                            ms = value;
                        }
                    }
                    if ui
                        .selectable_label(custom_is_active, "自定义")
                        .clicked()
                    {
                        ms = if custom_is_active {
                            self.draft.duplicate_hover_ms.unwrap_or_default()
                        } else {
                            crate::dupgate::DEFAULT_HOVER_MS
                        };
                    }
                    ui.add_enabled(
                        ms != 0,
                        egui::DragValue::new(&mut ms)
                            .range(500..=3_000)
                            .suffix(" ms"),
                    );
                    let enabled = ms != 0;
                    self.draft.duplicate_hover_ms = if enabled { Some(ms) } else { None };
                });
            super::views::hint_label(
                ui,
                &format!("当前生效: {}（保存后应用）", self.hover_effective),
                true,
            );
            ui.checkbox(
                &mut self.draft.duplicate_badge,
                "显示 Exact Duplicate 数量 badge",
            );
            ui.checkbox(&mut self.draft.fuzzy_search, "启用模糊兜底");
            ui.checkbox(&mut self.draft.semantic_search, "启用语义精排");
            super::views::hint_label(
                ui,
                "模糊兜底只在词法结果为空时执行一次；语义精排在词法结果后补强。",
                true,
            );
            if self.tab == SettingsTab::Locations {
                ui.separator();
                ui.label("排除位置");
            egui::ScrollArea::vertical()
                .id_salt("settings-exclude-dirs")
                .max_height(90.0)
                .show(ui, |ui| {
                    if self.draft.exclude_dirs.is_empty() {
                        super::views::hint_label(ui, "尚未添加排除路径。", true);
                    }
                    for (index, rule) in self.draft.exclude_dirs.clone().into_iter().enumerate() {
                        ui.horizontal_wrapped(|ui| {
                            let covered = self
                                .rules
                                .iter()
                                .any(|line| line.text == rule && line.covered);
                            super::views::hint_label(ui, &format!("· {rule}"), covered);
                            if ui.small_button("移除").clicked() {
                                remove_exclude = Some(index);
                            }
                        });
                    }
                });
            super::views::hint_label(
                ui,
                &format!(
                    "当前生效 {}/{} 条（保存后应用）",
                    self.draft.exclude_dirs.len(),
                    MAX_RULES
                ),
                true,
            );
            ui.horizontal(|ui| {
                let edit = egui::TextEdit::singleline(&mut self.exclude_input)
                    .hint_text("C:\\path\\to\\exclude")
                    .desired_width(320.0);
                let response = ui.add(edit);
                let submit = response.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let can_add = !self.pick_busy
                    && self.draft.exclude_dirs.len() < MAX_RULES
                    && !self.exclude_input.trim().is_empty();
                if ui.add_enabled(can_add, egui::Button::new("添加")).clicked() || submit {
                    add_exclude = true;
                }
                let pick = ui.add_enabled(!self.pick_busy, egui::Button::new(super::PICK_BUTTON));
                if pick.clicked() {
                    pick_purpose = Some(super::picker::Purpose::ExcludeDir);
                }
                if !super::picker::Picker::supported() {
                    // "\u{76f4}\u{63a5}\u{7c98}\u{8d34}\u{8def}\u{5f84}" = paste a path directly
                    ui.label("\u{76f4}\u{63a5}\u{7c98}\u{8d34}\u{8def}\u{5f84}");
                }
            });
            if self.picker_note_for == Some(super::picker::Purpose::ExcludeDir)
                && !self.picker_note.is_empty()
            {
                super::views::hint_label(ui, &self.picker_note, true);
            }

            if !self.exclude_note.is_empty() {
                super::views::hint_label(ui, &self.exclude_note, false);
            }
            }
            ui.separator();
            ui.label("搜索行为");
            ui.horizontal(|ui| {
                ui.label("最大结果数");
                ui.add(
                    egui::Slider::new(
                        &mut self.draft.max_results,
                        1..=crate::settings::MAX_RESULTS,
                    )
                    .suffix(" 条"),
                );
            });
            ui.horizontal(|ui| {
                ui.label("默认范围");
                if ui.selectable_label(self.draft.default_root_id.is_none(), "全部位置").clicked() {
                    self.draft.default_root_id = None;
                }
                for root in &self.roots {
                    let root_id = u64::try_from(root.id).ok();
                    let active = self.draft.default_root_id == root_id;
                    if ui.selectable_label(active, &root.label).clicked()
                        && let Some(root_id) = root_id
                    {
                        self.draft.default_root_id = Some(root_id);
                    }
                }
            });
            let default_root_exists = self
                .roots
                .iter()
                .any(|root| u64::try_from(root.id).ok() == self.draft.default_root_id);
            super::views::hint_label(
                ui,
                if self.roots.is_empty() {
                    "后台尚未返回扫描位置；当前会搜索全部可用内容。"
                } else if !default_root_exists {
                    "默认扫描位置已不存在；当前实际搜索全部位置，保存前请重新选择。"
                } else {
                    "新输入默认只在这个扫描位置内搜索，可用 / 面板临时更换范围。"
                },
                true,
            );
            ui.horizontal(|ui| {
                ui.label("输入合并延迟");
                let mut ms = self.draft.search_coalesce_ms;
                ui.add(
                    egui::Slider::new(&mut ms, 0..=crate::settings::MAX_COALESCE_MS).suffix(" ms"),
                );
                self.draft.search_coalesce_ms = ms;
            });
            super::views::hint_label(
                ui,
                "延迟越高越能合并连续输入、降低 IPC 压力；0 表示每个新输入立即查询。",
                true,
            );
            if self.tab == SettingsTab::Terminal {
                ui.separator();
                ui.label("终端");
            let pref_labels: [(&str, &str); 3] = [
                ("system", "系统默认"),
                ("windows-terminal", "Windows Terminal"),
                ("custom", "自定义命令"),
            ];
            let mut kind = self.draft.terminal.kind_tag().to_owned();
            for (tag, label) in pref_labels {
                let selected = kind == tag;
                let pref = crate::settings::TerminalPref::from_parts(
                    tag,
                    if tag == "custom" {
                        self.draft.terminal.command()
                    } else {
                        ""
                    },
                );
                let available = crate::shell::terminal_available(&pref);
                let label = if available {
                    label.to_owned()
                } else if tag == "custom" {
                    "自定义命令（当前命令不可用）".to_owned()
                } else {
                    format!("{label}（未检测到）")
                };
                let choice = ui.add_enabled(
                    tag == "custom" || available,
                    egui::Button::selectable(selected, label),
                );
                if choice.clicked() {
                    kind = tag.to_owned();
                }
            }
            if kind == "custom" {
                let mut cmd = self.draft.terminal.command().to_owned();
                if ui
                    .add(egui::TextEdit::singleline(&mut cmd).desired_width(430.0))
                    .changed()
                {
                    self.draft.terminal = crate::settings::TerminalPref::Custom(cmd);
                }
                ui.horizontal(|ui| {
                    ui.label("常用：");
                    for suggestion in crate::shell::terminal_command_suggestions() {
                        if crate::shell::terminal_available(&crate::settings::TerminalPref::Custom(
                            suggestion.clone(),
                        )) && ui.small_button(&suggestion).clicked()
                        {
                            self.draft.terminal = crate::settings::TerminalPref::Custom(suggestion);
                        }
                    }
                });
            }
            self.draft.terminal =
                crate::settings::TerminalPref::from_parts(&kind, self.draft.terminal.command());
            let terminal_testable = crate::shell::terminal_available(&self.draft.terminal);
            if ui.add_enabled(terminal_testable, egui::Button::new("测试终端")).clicked() {
                test_terminal = true;
            }
            let custom_blank = self.draft.terminal.kind_tag() == "custom"
                && self.draft.terminal.command().trim().is_empty();
            let terminal_hint = if custom_blank {
                "自定义命令未填写；保存后将回退系统默认。".to_owned()
            } else {
                self.draft.terminal.label()
            };
            super::views::hint_label(ui, &terminal_hint, true);
            }
            if self.tab == SettingsTab::Appearance {
            ui.separator();
            ui.label("搜索框位置");
            let mut chosen = match &self.draft.launcher {
                crate::settings::LauncherPlacement::FollowPointer => 0usize,
                crate::settings::LauncherPlacement::Screen(key) => self
                    .launcher_monitors
                    .iter()
                    .position(|(candidate, _)| candidate == key)
                    .map(|index| index + 1)
                    .unwrap_or(0),
            };
            let selected_text = if chosen == 0 {
                "跟随鼠标（默认）".to_owned()
            } else {
                self.launcher_monitors
                    .get(chosen - 1)
                    .map(|(_, label)| label.clone())
                    .unwrap_or_else(|| "跟随鼠标（默认）".to_owned())
            };
            egui::ComboBox::from_id_salt("launcher-placement")
                .selected_text(selected_text)
                .width(430.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut chosen, 0usize, "跟随鼠标（默认）");
                    for (index, (_, label)) in self.launcher_monitors.iter().enumerate() {
                        ui.selectable_value(&mut chosen, index + 1, label);
                    }
                });
            if chosen == 0 {
                self.draft.launcher = crate::settings::LauncherPlacement::FollowPointer;
            } else if let Some((key, _)) = self.launcher_monitors.get(chosen - 1) {
                self.draft.launcher = crate::settings::LauncherPlacement::Screen(key.clone());
            }
            super::views::hint_label(
                ui,
                "默认在鼠标所在屏幕正中间；固定到某块屏幕后记住该位置（多屏/横竖屏自动适配）",
                true,
            );
            }
                },
                );
            }
            ui.add_space(8.0);
            if self.tab == SettingsTab::General {
                settings_card(ui, "系统集成", "右键动作探测与当前平台能力", |ui| {
                if self.tray_supported {
                    if ui
                        .checkbox(&mut self.draft.tray_enabled, "托盘/菜单栏常驻")
                        .changed()
                    {
                        self.post_cmd(Cmd::SetTrayEnabled(self.draft.tray_enabled));
                    }
                } else {
                    ui.label("托盘/菜单栏: 当前平台暂不可用");
                }
                super::views::hint_label(
                    ui,
                    "关闭后仍可通过快捷键和完整搜索窗口使用。",
                    true,
                );
                ui.separator();
                if ui.button("探测系统右键菜单项 (S82)").clicked() {
                    probe = true;
                }
                if !self.verb_report.is_empty() && ui.button("清除").clicked() {
                    clear_verbs = true;
                }
            egui::ScrollArea::vertical()
                .id_salt("settings-verb-report")
                .max_height(110.0)
                .show(ui, |ui| {
                    for line in self.verb_report.clone() {
                        super::views::hint_label(ui, &line, true);
                    }
                });
            ui.separator();
            ui.collapsing("平台能力 (S80)", |ui| {
                for (tag, enabled, note) in super::shell::capability_notes() {
                    let mark = if enabled { "✓" } else { "✗" };
                    ui.horizontal(|ui| {
                        ui.label(mark);
                        ui.label(format!("{tag} — {note}"));
                    });
                }
            });
                },
            );
            }
            ui.add_space(8.0);
            if self.tab == SettingsTab::Diagnostics {
                settings_card(ui, "后台服务", "只读诊断和主动重连探测；GUI 不启动后台", |ui| {
                super::views::hint_label(
                    ui,
                    &format!("状态: {}", if self.backend_down { "未连接（自动探测中）" } else { "已连接" }),
                    self.backend_down,
                );
                super::views::hint_label(ui, &format!("数据目录: {}", self.data_dir), true);
                super::views::hint_label(ui, &format!("IPC: {}", self.ipc_endpoint), true);
                super::views::hint_label(ui, &daemon_capability_state_line(&self.daemon_capabilities, self.backend_down), true);
                if let Some(status) = &self.model_status {
                    for (name, lane) in [
                        ("BGE", &status.bge),
                        ("OCR", &status.ocr),
                        ("PicoDet", &status.det),
                        ("CLIP", &status.clip),
                        ("VLM", &status.vlm),
                        ("ASR", &status.asr),
                    ] {
                        let mark = if lane.ready { "✓" } else { "✗" };
                        super::views::hint_label(
                            ui,
                            &format!("模型 {name}: {mark} {}", lane.detail),
                            true,
                        );
                    }
                } else {
                    super::views::hint_label(
                        ui,
                        "模型状态: 读取中或后台未连接",
                        self.backend_down,
                    );
                }
                if ui.button("立即检测后台").clicked() {
                    probe_backend = true;
                }
                if self.confirm_rebuild {
                    if ui
                        .add_enabled(!self.backend_down, egui::Button::new("确认重建"))
                        .clicked()
                    {
                        rebuild = true;
                        self.confirm_rebuild = false;
                    }
                    if ui.button("取消").clicked() {
                        cancel_rebuild = true;
                    }
                } else if ui
                    .add_enabled(!self.backend_down, egui::Button::new("重建索引"))
                    .clicked()
                {
                    self.confirm_rebuild = true;
                }
                super::views::hint_label(
                    ui,
                    "重建会对所有扫描位置强制重新提取，后台负载较高。",
                    true,
                );
                if ui.button("导出诊断").clicked() {
                    export_diagnostics = true;
                }
                if ui.button("打开日志目录").clicked() {
                    open_log_dir = true;
                }
            });
            }
            if matches!(
                self.tab,
                SettingsTab::General
                    | SettingsTab::Appearance
                    | SettingsTab::Privacy
                    | SettingsTab::Advanced
            ) {
                let (title, subtitle) = match self.tab {
                    SettingsTab::Appearance => ("外观", "主题、密度和动效"),
                    SettingsTab::Privacy => ("隐私", "历史、业务数据和清理"),
                    SettingsTab::Advanced => ("高级", "业务数据维护和全局重置"),
                    _ => ("常规", "启动、语言和默认打开方式"),
                };
                settings_card(
            ui,
            title,
            subtitle,
            |ui| {
                if self.tab == SettingsTab::General {
                ui.label(tr(crate::i18n::Text::Language));
                for choice in crate::settings::UiLanguage::ALL {
                    let label = tr(match choice {
                        crate::settings::UiLanguage::System => crate::i18n::Text::LanguageSystem,
                        crate::settings::UiLanguage::Zh => crate::i18n::Text::LanguageZh,
                        crate::settings::UiLanguage::En => crate::i18n::Text::LanguageEn,
                    });
                    if ui
                        .selectable_label(self.draft.ui_language == choice, label)
                        .clicked()
                    {
                        self.draft.ui_language = choice;
                    }
                }
                super::views::hint_label(ui, tr(crate::i18n::Text::LanguageHint), true);
                ui.separator();
                ui.label(tr(crate::i18n::Text::DefaultOpen));
                for action in crate::settings::OpenAction::ALL {
                    let label = tr(match action {
                        crate::settings::OpenAction::Open => crate::i18n::Text::Open,
                        crate::settings::OpenAction::Reveal => crate::i18n::Text::Reveal,
                    });
                    if ui
                        .selectable_label(self.draft.default_open == action, label)
                        .clicked()
                    {
                        self.draft.default_open = action;
                    }
                }
                super::views::hint_label(ui, tr(crate::i18n::Text::DefaultOpenHint), true);
                ui.separator();
                if self.autostart_supported {
                    let label = if self.autostart_active {
                        tr(crate::i18n::Text::AutostartEnabled)
                    } else {
                        tr(crate::i18n::Text::AutostartDisabled)
                    };
                    ui.checkbox(&mut self.draft.launch_at_login, label);
                } else {
                    ui.label(tr(crate::i18n::Text::AutostartUnsupported));
                }
                ui.checkbox(&mut self.draft.clear_on_summon, tr(crate::i18n::Text::ClearOnSummon));
                }
                if self.tab == SettingsTab::Appearance {
                ui.checkbox(&mut self.draft.reduced_motion, tr(crate::i18n::Text::ReducedMotion));
                ui.checkbox(&mut self.draft.high_contrast, tr(crate::i18n::Text::HighContrast));
                }
                if self.tab == SettingsTab::Privacy {
                ui.checkbox(&mut self.draft.use_local_history, tr(crate::i18n::Text::UseLocalHistory));
                if ui
                    .add_enabled(
                        self.draft.use_local_history,
                        egui::Button::new(tr(crate::i18n::Text::ClearSearchHistory)),
                    )
                    .clicked()
                {
                    clear_search_history = true;
                }
                if ui
                    .add_enabled(
                        self.draft.use_local_history,
                        egui::Button::new(tr(crate::i18n::Text::ClearRecentFiles)),
                    )
                    .clicked()
                {
                    clear_recent_files = true;
                }
                if ui
                    .add_enabled(
                        self.preview_cache_clear_supported(),
                        egui::Button::new(tr(crate::i18n::Text::ClearPreviewCache)),
                    )
                    .clicked()
                {
                    clear_preview_cache = true;
                }
                ui.separator();
                ui.label(tr(crate::i18n::Text::BusinessData));
                for kind in [ClearKind::Notes, ClearKind::Bookmarks] {
                    let enabled = self.clear_supported(kind);
                    if self.confirm_clear == Some(kind) {
                        if ui
                            .add_enabled(
                                enabled,
                                egui::Button::new(tr(crate::i18n::Text::ConfirmDeleteAll)),
                            )
                            .clicked()
                        {
                            confirm_clear = Some(kind);
                            self.confirm_clear = None;
                        }
                        if ui.button(tr(crate::i18n::Text::Cancel)).clicked() {
                            cancel_clear = true;
                        }
                    } else {
                        let label = tr(match kind {
                            ClearKind::Notes => crate::i18n::Text::ClearNotes,
                            ClearKind::Bookmarks => crate::i18n::Text::ClearBookmarks,
                        });
                        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                            self.confirm_clear = Some(kind);
                        }
                    }
                }
                super::views::hint_label(ui, tr(crate::i18n::Text::NotesWarning), true);
                super::views::hint_label(ui, tr(crate::i18n::Text::PreviewWarning), true);
                }
                if self.tab == SettingsTab::Advanced {
                ui.separator();
                let business_backup = self.business_backup_supported();
                if !business_backup {
                    super::views::hint_label(
                        ui,
                        "备份/恢复需要后台已连接且支持 business-backup。",
                        false,
                    );
                }
                ui.label(tr(crate::i18n::Text::BusinessBackupPath));
                let backup_response = ui.add(
                    egui::TextEdit::singleline(&mut self.backup_input)
                        .hint_text("D:\\backups\\business.db")
                        .desired_width(430.0),
                );
                if backup_response.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    && business_backup
                {
                    backup_action = true;
                }
                if ui
                    .add_enabled(
                        business_backup,
                        egui::Button::new(tr(crate::i18n::Text::BusinessBackup)),
                    )
                    .clicked()
                {
                    backup_action = true;
                }
                ui.label(tr(crate::i18n::Text::BusinessRestorePath));
                let restore_response = ui.add(
                    egui::TextEdit::singleline(&mut self.restore_input)
                        .hint_text("D:\\backups\\business.db")
                        .desired_width(430.0),
                );
                if restore_response.changed() {
                    self.confirm_restore = false;
                }
                if restore_response.lost_focus()
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    && business_backup
                    && self.confirm_restore
                {
                    restore_action = true;
                }
                if self.confirm_restore {
                    if ui
                        .add_enabled(
                            business_backup,
                            egui::Button::new(tr(crate::i18n::Text::BusinessRestoreConfirm)),
                        )
                        .clicked()
                    {
                        restore_action = true;
                    }
                    if ui.button(tr(crate::i18n::Text::Cancel)).clicked() {
                        cancel_restore = true;
                    }
                } else if ui
                    .add_enabled(
                        business_backup,
                        egui::Button::new(tr(crate::i18n::Text::BusinessRestore)),
                    )
                    .clicked()
                {
                    restore_action = true;
                    self.confirm_restore = true;
                }
                super::views::hint_label(ui, tr(crate::i18n::Text::BusinessBackupHint), true);
                ui.separator();
                }
                if self.tab == SettingsTab::Appearance {
                ui.label(tr(crate::i18n::Text::Appearance));
                for choice in crate::theme::ThemeChoice::ALL {
                    let label = tr(match choice {
                        crate::theme::ThemeChoice::System => crate::i18n::Text::ThemeSystem,
                        crate::theme::ThemeChoice::Light => crate::i18n::Text::ThemeLight,
                        crate::theme::ThemeChoice::Dark => crate::i18n::Text::ThemeDark,
                    });
                    if ui
                        .selectable_label(self.draft.theme == choice, label)
                        .clicked()
                    {
                        self.draft.theme = choice;
                    }
                }
                let theme_label = tr(match crate::theme::ThemeChoice::effective(ui.ctx()) {
                    egui::Theme::Light => crate::i18n::Text::ThemeLight,
                    egui::Theme::Dark => crate::i18n::Text::ThemeDark,
                });
                super::views::hint_label(
                    ui,
                    &format!(
                        "{}: {}",
                        tr(crate::i18n::Text::CurrentAppearance),
                        theme_label
                    ),
                    true,
                );
                ui.separator();
                ui.label(tr(crate::i18n::Text::ResultDensity));
                for density in crate::settings::UiDensity::ALL {
                    let label = tr(match density {
                        crate::settings::UiDensity::Standard => crate::i18n::Text::Standard,
                        crate::settings::UiDensity::Compact => crate::i18n::Text::Compact,
                    });
                    if ui
                        .selectable_label(self.draft.ui_density == density, label)
                        .clicked()
                    {
                        self.draft.ui_density = density;
                    }
                }
                super::views::hint_label(ui, tr(crate::i18n::Text::DensityHint), true);
                ui.separator();
                }
                if self.tab == SettingsTab::Advanced {
                if self.confirm_reset_all {
                    if ui.button(tr(crate::i18n::Text::ConfirmResetSettings)).clicked() {
                        reset_all = true;
                        self.confirm_reset_all = false;
                    }
                    if ui.button(tr(crate::i18n::Text::Cancel)).clicked() {
                        cancel_reset_all = true;
                    }
                } else if ui.button(tr(crate::i18n::Text::ResetSettings)).clicked() {
                    self.confirm_reset_all = true;
                }
                super::views::hint_label(ui, tr(crate::i18n::Text::ResetSettingsHint), true);
                }
                },
            );
            }
            ui.add_space(8.0);
        });
        });
        if probe {
            self.post_cmd(Cmd::Probe);
        }
        if reset_hotkey {
            self.post_cmd(Cmd::ResetHotkey);
        }
        if reset_all {
            self.post_cmd(Cmd::ResetAll);
        }
        if cancel_reset_all {
            self.confirm_reset_all = false;
        }
        if clear_verbs {
            self.verb_report.clear();
            self.post_cmd(Cmd::ClearVerbs);
        }
        if clear_search_history {
            self.post_cmd(Cmd::ClearSearchHistory);
        }
        if clear_recent_files {
            self.post_cmd(Cmd::ClearRecentFiles);
        }
        if clear_preview_cache {
            self.post_cmd(Cmd::ClearPreviewCache);
        }
        if backup_action {
            match self.validated_business_path(&self.backup_input, BusinessPathKind::Backup) {
                Ok(path) => self.post_cmd(Cmd::BackupBusiness { path }),
                Err(message) => self.set_settings_note(message),
            }
        }
        if restore_action {
            match self.validated_business_path(&self.restore_input, BusinessPathKind::Restore) {
                Ok(path) => self.post_cmd(Cmd::RestoreBusiness { path }),
                Err(message) => self.set_settings_note(message),
            }
            self.confirm_restore = false;
        }
        if cancel_restore {
            self.confirm_restore = false;
        }
        if let Some(kind) = confirm_clear {
            self.post_cmd(match kind {
                ClearKind::Notes => Cmd::ClearNotes,
                ClearKind::Bookmarks => Cmd::ClearBookmarks,
            });
        }
        if cancel_clear {
            self.confirm_clear = None;
        }
        if test_terminal {
            self.post_cmd(Cmd::TestTerminal(self.draft.terminal.clone()));
        }
        if probe_backend {
            self.post_cmd(Cmd::ProbeBackend);
        }
        if rebuild {
            self.post_cmd(Cmd::RescanAll);
        }
        if cancel_rebuild {
            self.confirm_rebuild = false;
        }
        if export_diagnostics {
            self.post_cmd(Cmd::ExportDiagnostics);
        }
        if open_log_dir {
            self.post_cmd(Cmd::OpenLogDir);
        }
        if cancel {
            self.cancel();
        } else if save {
            self.save();
        }
        if let Some(purpose) = pick_purpose {
            self.post_cmd(Cmd::Pick(purpose));
        }
        if let Some(index) = remove_exclude
            && index < self.draft.exclude_dirs.len()
        {
            self.draft.exclude_dirs.remove(index);
            self.exclude_note = "已从草稿移除；保存后生效".to_owned();
        }
        if add_exclude {
            let input = self.exclude_input.clone();
            if let Some(rule) = self.validated_exclude_rule(&input) {
                self.draft.exclude_dirs.push(rule);
                self.exclude_input.clear();
            }
        }
    }

    fn scan_root_section(&mut self, ui: &mut egui::Ui) {
        let show_locations = self.tab == SettingsTab::Locations;
        let show_performance = self.tab == SettingsTab::Performance;
        let mut add_root = false;
        let mut toggle_root: Option<(i64, bool)> = None;
        let mut remove_root: Option<i64> = None;
        let mut rescan = false;
        let mut pick_root = false;
        let mut index_control = None;
        let mut reconcile_root: Option<i64> = None;
        let mut rescan_root: Option<i64> = None;

        super::views::hint_label(ui, &self.index_summary, true);
        if self.backend_down {
            super::views::hint_label(
                ui,
                "后台服务未连接；来源操作已暂停，请等待重新连接。",
                false,
            );
        } else if let Some(hint) = self.index_consistency_hint() {
            super::views::hint_label(ui, hint, false);
        }
        if !self.scan_note.is_empty() {
            super::views::hint_label(ui, &self.scan_note, true);
        }
        if show_locations {
            egui::ScrollArea::vertical()
                .id_salt("settings-scan-roots")
                .max_height(104.0)
                .show(ui, |ui| {
                    if self.roots.is_empty() {
                        super::views::hint_label(
                            ui,
                            "还没有扫描位置；添加后即可搜索其中的文件。",
                            true,
                        );
                    }
                    for root in self.roots.clone() {
                        let mut enabled = root.enabled;
                        let can_reconcile = self.reconcile_root_supported();
                        let can_rescan = self.rescan_root_supported();
                        ui.horizontal(|ui| {
                            let toggle = ui.add_enabled(
                                !self.backend_down,
                                egui::Checkbox::new(&mut enabled, ""),
                            );
                            if toggle.changed() && enabled != root.enabled {
                                toggle_root = Some((root.id, enabled));
                            }
                            ui.vertical(|ui| {
                                let label = if root.label.is_empty() {
                                    &root.path
                                } else {
                                    &root.label
                                };
                                ui.label(label);
                                if !root.label.is_empty() {
                                    super::views::hint_label(ui, &root.path, true);
                                }
                                super::views::hint_label(ui, &self.root_status_line(&root), true);
                                for status in self
                                    .root_statuses
                                    .iter()
                                    .filter(|status| status.id == root.id)
                                    .flat_map(crate::source_status_details)
                                {
                                    super::views::hint_label(ui, &status, true);
                                }
                            });
                            if self.confirm_remove == Some(root.id) {
                                if ui.small_button("确认移除").clicked() {
                                    remove_root = Some(root.id);
                                    self.confirm_remove = None;
                                }
                                if ui.small_button("取消").clicked() {
                                    self.confirm_remove = None;
                                }
                            } else {
                                if self.confirm_rescan == Some(root.id) {
                                    if can_rescan
                                        && ui
                                            .add_enabled(
                                                !self.backend_down,
                                                egui::Button::new("确认重扫"),
                                            )
                                            .clicked()
                                    {
                                        rescan_root = Some(root.id);
                                        self.confirm_rescan = None;
                                    }
                                    if ui.small_button("取消").clicked() {
                                        self.confirm_rescan = None;
                                    }
                                }
                                if can_reconcile
                                    && ui
                                        .add_enabled(!self.backend_down, egui::Button::new("校准"))
                                        .clicked()
                                {
                                    reconcile_root = Some(root.id);
                                }
                                if ui
                                    .add_enabled(!self.backend_down, egui::Button::new("移除"))
                                    .clicked()
                                {
                                    self.confirm_remove = Some(root.id);
                                }
                                if can_rescan
                                    && ui
                                        .add_enabled(!self.backend_down, egui::Button::new("重扫"))
                                        .clicked()
                                {
                                    self.confirm_rescan = Some(root.id);
                                }
                            }
                        });
                    }
                });
            if !super::picker::Picker::supported() {
                super::views::hint_label(ui, "此平台暂无系统目录选择器，可直接粘贴路径。", true);
            }
            if self.picker_note_for == Some(super::picker::Purpose::ScanRoot)
                && !self.picker_note.is_empty()
            {
                super::views::hint_label(ui, &self.picker_note, true);
            }
            ui.horizontal(|ui| {
                let edit = egui::TextEdit::singleline(&mut self.scan_root_input)
                    .hint_text("E:\\path\\to\\folder")
                    .desired_width(340.0);
                let response = ui.add_enabled(!self.backend_down, edit);
                let submit =
                    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if ui
                    .add_enabled(!self.backend_down, egui::Button::new("添加"))
                    .clicked()
                    || submit
                {
                    add_root = true;
                }
                if ui
                    .add_enabled(
                        !self.backend_down && !self.pick_busy,
                        egui::Button::new(super::PICK_BUTTON),
                    )
                    .clicked()
                {
                    pick_root = true;
                }
                if ui
                    .add_enabled(!self.backend_down, egui::Button::new("全面重扫"))
                    .clicked()
                {
                    rescan = true;
                }
            });
        }
        if show_performance {
            ui.separator();
            ui.horizontal(|ui| {
                let action = if self.index_paused {
                    IndexAction::Resume
                } else {
                    IndexAction::Pause
                };
                let label = if self.index_paused {
                    "恢复索引"
                } else {
                    "暂停索引"
                };
                if ui
                    .add_enabled(!self.backend_down, egui::Button::new(label))
                    .clicked()
                {
                    index_control = Some(action);
                }
            });
            if ui
                .checkbox(&mut self.draft.hide_offline_roots, "隐藏离线来源结果")
                .changed()
            {
                self.post_cmd(Cmd::SetHideOffline(self.draft.hide_offline_roots));
            }
            super::views::hint_label(
                ui,
                "搜索时隐藏来自离线来源的结果；不改变后台索引内容。",
                true,
            );
            ui.separator();
            ui.label("内容分析通道");
            let mut lanes_changed = false;
            if ui
                .add_enabled(
                    !self.backend_down,
                    egui::Checkbox::new(&mut self.draft.index_l2, "语义描述索引"),
                )
                .changed()
            {
                lanes_changed = true;
            }
            if ui
                .add_enabled(
                    !self.backend_down,
                    egui::Checkbox::new(&mut self.draft.index_l2_clip, "图像 CLIP 索引"),
                )
                .changed()
            {
                lanes_changed = true;
            }
            if ui
                .add_enabled(
                    !self.backend_down,
                    egui::Checkbox::new(&mut self.draft.index_video_frames, "视频关键帧"),
                )
                .changed()
            {
                lanes_changed = true;
            }
            ui.horizontal(|ui| {
                ui.label("视频语音识别");
                if !self.backend_down {
                    let asr = ui.add(
                        egui::DragValue::new(&mut self.draft.index_video_asr_seconds)
                            .range(0..=3_600)
                            .speed(30)
                            .suffix(" 秒"),
                    );
                    lanes_changed |= asr.changed();
                }
            });
            if ui
                .add_enabled(
                    !self.backend_down,
                    egui::Checkbox::new(&mut self.draft.index_concepts, "图像概念库"),
                )
                .changed()
            {
                lanes_changed = true;
            }
            if lanes_changed {
                self.queue_analysis_lanes();
            }
            super::views::hint_label(
                ui,
                if self.backend_down {
                    "后台未连接，通道尚未应用"
                } else if self.draft.index_l2 == self.backend_analysis_l2
                    && self.draft.index_l2_clip == self.backend_analysis_l2_clip
                    && self.draft.index_video_frames == self.backend_analysis_video_frames
                    && self.draft.index_video_asr_seconds == self.backend_analysis_video_asr_seconds
                    && self.draft.index_concepts == self.backend_analysis_concepts
                {
                    "当前已生效"
                } else {
                    "正在应用；已有索引内容需重扫后更新"
                },
                true,
            );
            ui.separator();
            if ui
                .add_enabled(
                    !self.backend_down,
                    egui::Checkbox::new(&mut self.draft.index_hidden_files, "索引隐藏文件"),
                )
                .changed()
            {
                self.post_cmd(Cmd::IndexControl(IndexAction::SetIncludeHidden(
                    self.draft.index_hidden_files,
                )));
            }
            super::views::hint_label(
                ui,
                if self.backend_down {
                    "后台未连接，开关尚未应用"
                } else if self.draft.index_hidden_files == self.backend_include_hidden {
                    "当前已生效"
                } else {
                    "正在应用并重新校准…"
                },
                true,
            );
            ui.separator();
            ui.label("索引性能模式");
            let mode_options = [
                (ps_ipc::IndexMode::Auto, "自适应"),
                (ps_ipc::IndexMode::Quiet, "安静"),
                (ps_ipc::IndexMode::Fast, "快速索引"),
            ];
            let mut mode_change: Option<ps_ipc::IndexMode> = None;
            for (mode, label) in mode_options {
                let selected = self.draft.index_mode == mode;
                let text = if selected {
                    egui::RichText::new(label).strong()
                } else {
                    egui::RichText::new(label).weak()
                };
                if ui
                    .add_enabled(
                        !self.backend_down && self.governor_mode_supported,
                        egui::Button::new(text).corner_radius(egui::CornerRadius::same(8)),
                    )
                    .clicked()
                    && !selected
                {
                    self.draft.index_mode = mode;
                    mode_change = Some(mode);
                }
            }
            if let Some(mode) = mode_change {
                self.post_cmd(Cmd::IndexControl(IndexAction::SetIndexMode(mode)));
            }
            super::views::hint_label(
                ui,
                if self.backend_down {
                    "后台未连接，模式尚未应用"
                } else if !self.governor_mode_supported {
                    "当前后台不支持模式切换"
                } else if self.draft.index_mode == self.backend_index_mode {
                    "当前已生效"
                } else {
                    "正在应用…"
                },
                true,
            );
            let (battery_line, fullscreen_line) =
                resource_guard_lines(self.on_battery, self.user_uninterruptible);
            super::views::hint_label(ui, battery_line, false);
            super::views::hint_label(ui, fullscreen_line, false);
            ui.separator();
        }

        if add_root {
            let root = self.scan_root_input.trim().to_owned();
            if !root.is_empty() {
                self.post_cmd(Cmd::AddScanRoot(root));
            }
            self.scan_root_input.clear();
        }
        if let Some((id, enabled)) = toggle_root {
            self.post_cmd(Cmd::ToggleScanRoot { id, enabled });
        }
        if let Some(id) = remove_root {
            self.post_cmd(Cmd::RemoveScanRoot(id));
        }
        if let Some(id) = reconcile_root {
            index_control = Some(IndexAction::ReconcileRoot(id));
        }
        if let Some(id) = rescan_root {
            index_control = Some(IndexAction::RescanRoot(id));
        }
        if rescan {
            self.post_cmd(Cmd::RescanAll);
        }
        if pick_root {
            self.post_cmd(Cmd::Pick(super::picker::Purpose::ScanRoot));
        }
        if let Some(action) = index_control {
            self.post_cmd(Cmd::IndexControl(action));
        }
    }
}

#[cfg(test)]
mod settings_tab_tests {
    use super::tests::panel_and_rx;
    use super::*;

    #[test]
    fn analysis_lane_changes_send_every_runtime_field() {
        let (mut panel, rx) = panel_and_rx();
        panel.draft.index_l2 = true;
        panel.draft.index_l2_clip = true;
        panel.draft.index_video_frames = false;
        panel.draft.index_video_asr_seconds = 180;
        panel.draft.index_concepts = true;

        panel.queue_analysis_lanes();

        assert_eq!(
            rx.try_recv(),
            Ok(Cmd::IndexControl(IndexAction::SetAnalysisLanes {
                l2: true,
                l2_clip: true,
                video_frames: false,
                video_asr_seconds: 180,
                concepts: true,
            }))
        );
    }

    #[test]
    fn settings_tabs_have_the_fixed_group_order() {
        assert_eq!(
            SettingsTab::ALL,
            [
                SettingsTab::General,
                SettingsTab::Locations,
                SettingsTab::Search,
                SettingsTab::Performance,
                SettingsTab::Shortcuts,
                SettingsTab::Terminal,
                SettingsTab::Appearance,
                SettingsTab::Privacy,
                SettingsTab::Advanced,
                SettingsTab::Diagnostics,
            ]
        );
        assert_eq!(SettingsTab::default(), SettingsTab::General);
        let labels = [
            "常规",
            "位置",
            "搜索",
            "性能",
            "快捷键",
            "终端",
            "外观",
            "隐私",
            "高级",
            "诊断",
        ];
        for (tab, label) in SettingsTab::ALL.iter().zip(labels) {
            assert_eq!(tab.label(), label);
        }
    }
}

fn settings_card(ui: &mut egui::Ui, title: &str, subtitle: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(crate::theme::settings_card_fill(ui.visuals()))
        .stroke(egui::Stroke::new(
            1.0,
            crate::theme::settings_card_stroke(ui.visuals()),
        ))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.strong(title);
            super::views::hint_label(ui, subtitle, true);
            ui.add_space(8.0);
            body(ui);
        });
}

/// Formats daemon capabilities into one bounded UI line. The hard display cap
/// protects the fixed settings surface from a future oversized protocol list.
#[must_use]
fn daemon_capability_line(capabilities: &[String]) -> String {
    const MAX_SHOWN: usize = 24;
    let shown = capabilities.len().min(MAX_SHOWN);
    let mut text = format!("后台能力 ({}): ", capabilities.len());
    text.push_str(&capabilities[..shown].join(", "));
    if capabilities.len() > MAX_SHOWN {
        text.push_str(", …");
    }
    text
}

/// Distinguishes "not connected yet" from a connected daemon that legitimately
/// advertised no capabilities; empty is not treated as an unknown failure.
#[must_use]
fn daemon_capability_state_line(capabilities: &[String], backend_down: bool) -> String {
    if backend_down {
        "后台能力: 后台未连接".to_owned()
    } else if capabilities.is_empty() {
        "后台能力: 后台未上报能力列表".to_owned()
    } else {
        daemon_capability_line(capabilities)
    }
}

/// Describes the two automatic safeguards already enforced by the daemon.
/// Unknown states are honest rather than pretending the platform answered.
#[must_use]
fn resource_guard_lines(
    on_battery: Option<bool>,
    user_uninterruptible: Option<bool>,
) -> (&'static str, &'static str) {
    let battery = match on_battery {
        Some(true) => "电池防护：深索引和模型任务自动降低",
        Some(false) => "外接电源：电池防护待命",
        None => "电池状态：未知（仍使用自适应治理）",
    };
    let fullscreen = match user_uninterruptible {
        Some(true) => "全屏/演示防护：后台活动自动降低",
        Some(false) => "前台使用：全屏/演示防护待命",
        None => "全屏/游戏状态：未知（仍使用自适应治理）",
    };
    (battery, fullscreen)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn panel_and_rx() -> (Panel, mpsc::Receiver<Cmd>) {
        let (tx, rx) = mpsc::sync_channel(32);
        (Panel::new(tx), rx)
    }

    #[test]
    fn daemon_capability_line_is_bounded_and_labeled() {
        assert_eq!(daemon_capability_line(&[]), "后台能力 (0): ");
        let capabilities = (0..25)
            .map(|index| format!("cap-{index}"))
            .collect::<Vec<_>>();
        let line = daemon_capability_line(&capabilities);
        assert!(line.starts_with("后台能力 (25): "));
        assert!(line.contains("cap-23"));
        assert!(!line.contains("cap-24"));
        assert!(line.ends_with(", …"));
    }

    #[test]
    fn daemon_capability_state_distinguishes_down_and_empty_report() {
        assert_eq!(
            daemon_capability_state_line(&[], true),
            "后台能力: 后台未连接"
        );
        assert_eq!(
            daemon_capability_state_line(&[], false),
            "后台能力: 后台未上报能力列表"
        );
        assert_eq!(
            daemon_capability_state_line(&["stream".to_owned()], true),
            "后台能力: 后台未连接"
        );
        assert_eq!(
            daemon_capability_state_line(&["stream".to_owned()], false),
            "后台能力 (1): stream"
        );
    }

    #[test]
    fn resource_guard_lines_report_all_known_and_unknown_states() {
        assert_eq!(
            resource_guard_lines(Some(true), Some(true)),
            (
                "电池防护：深索引和模型任务自动降低",
                "全屏/演示防护：后台活动自动降低"
            )
        );
        assert_eq!(
            resource_guard_lines(Some(false), Some(false)),
            ("外接电源：电池防护待命", "前台使用：全屏/演示防护待命")
        );
        assert_eq!(
            resource_guard_lines(None, None),
            (
                "电池状态：未知（仍使用自适应治理）",
                "全屏/游戏状态：未知（仍使用自适应治理）"
            )
        );
    }

    #[test]
    fn index_consistency_hint_reports_reconcile_only_when_backend_is_up() {
        let (mut panel, _rx) = panel_and_rx();
        assert!(panel.index_consistency_hint().is_none());

        panel.root_statuses.push(ps_ipc::RootStatus {
            id: 1,
            path: "E:\\one".to_owned(),
            enabled: true,
            needs_reconcile: true,
            indexed_files: 7,
            watcher_alive: true,
            permission_denied_skipped: 0,
            hash_reuses: 0,
            hash_computes: 0,
            offline: false,
            offline_since_ms: 0,
        });
        assert!(panel.index_consistency_hint().is_some());

        panel.root_statuses[0].enabled = false;
        assert!(panel.index_consistency_hint().is_none());
        panel.root_statuses[0].enabled = true;
        panel.root_statuses[0].offline = true;
        assert!(panel.index_consistency_hint().is_none());

        panel.backend_down = true;
        assert!(panel.index_consistency_hint().is_none());
    }

    #[test]
    fn starts_closed_with_default_draft() {
        let (panel, _rx) = panel_and_rx();
        assert!(!panel.is_open());
        assert_eq!(panel.draft_clone(), crate::settings::GuiSettings::default());
    }

    #[test]
    fn save_posts_cmd_and_stays_open_until_app_confirms() {
        let (mut panel, rx) = panel_and_rx();
        panel.open_from_app(
            &crate::settings::GuiSettings::default(),
            PanelDisplay {
                hover_effective: String::new(),
                rules: Vec::new(),
                launcher_monitors: Vec::new(),
                roots: Vec::new(),
                root_statuses: Vec::new(),
                index_summary: String::new(),
                backend_down: false,
                index_paused: false,
                backend_include_hidden: false,
                backend_index_mode: ps_ipc::IndexMode::Auto,
                backend_analysis_l2: false,
                backend_analysis_l2_clip: false,
                backend_analysis_video_frames: true,
                backend_analysis_video_asr_seconds: 600,
                backend_analysis_concepts: true,
                governor_mode_supported: false,
                on_battery: None,
                user_uninterruptible: None,
                data_dir: String::new(),
                ipc_endpoint: String::new(),
                daemon_capabilities: Vec::new(),
                autostart_supported: true,
                autostart_active: false,
                tray_supported: false,
                model_status: None,
            },
        );
        panel.save();
        assert!(panel.is_open());
        assert_eq!(rx.try_recv(), Ok(Cmd::Save));
        panel.close_from_app();
        assert!(!panel.is_open());
    }

    #[test]
    fn cancel_posts_cmd_and_closes() {
        let (mut panel, rx) = panel_and_rx();
        panel.cancel();
        assert!(!panel.is_open());
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
    }

    #[test]
    fn open_from_app_refreshes_draft_and_display_sections() {
        let (mut panel, _rx) = panel_and_rx();
        let applied = crate::settings::GuiSettings {
            hotkey: "ctrl+alt+space".to_owned(),
            duplicate_hover_ms: Some(500),
            duplicate_badge: false,
            fuzzy_search: false,
            semantic_search: true,
            clear_on_summon: true,
            reduced_motion: false,
            high_contrast: false,
            use_local_history: true,
            onboarding_done: true,
            max_results: 123,
            search_coalesce_ms: 45,
            default_root_id: None,
            terminal: crate::settings::TerminalPref::SystemDefault,
            default_open: crate::settings::OpenAction::Open,
            launch_at_login: false,
            tray_enabled: false,
            exclude_dirs: vec!["E:\\one".to_owned()],
            launcher: crate::settings::LauncherPlacement::FollowPointer,
            theme: crate::theme::ThemeChoice::default(),
            ui_density: crate::settings::UiDensity::Compact,
            index_hidden_files: false,
            index_mode: ps_ipc::IndexMode::Auto,
            index_l2: true,
            index_l2_clip: true,
            index_video_frames: true,
            index_video_asr_seconds: 180,
            index_concepts: false,
            hide_offline_roots: true,
            ui_language: crate::settings::UiLanguage::En,
        };
        let roots = vec![ps_ipc::RootInfo {
            id: 1,
            path: "E:\\one".to_owned(),
            label: "one".to_owned(),
            enabled: true,
        }];
        panel.open_from_app(
            &applied,
            PanelDisplay {
                hover_effective: "500ms".to_owned(),
                rules: vec![RuleLine {
                    text: "E:\\one".to_owned(),
                    covered: true,
                }],
                launcher_monitors: vec![("0,0,1,1".to_owned(), "屏幕 1".to_owned())],
                roots,
                root_statuses: vec![ps_ipc::RootStatus {
                    id: 1,
                    path: "E:\\one".to_owned(),
                    enabled: true,
                    needs_reconcile: false,
                    indexed_files: 7,
                    watcher_alive: true,
                    hash_reuses: 0,
                    hash_computes: 0,
                    permission_denied_skipped: 2,
                    offline: false,
                    offline_since_ms: 0,
                }],
                index_summary: "对象 0 · 内容 0".to_owned(),
                backend_down: false,
                index_paused: false,
                backend_include_hidden: false,
                backend_index_mode: ps_ipc::IndexMode::Auto,
                backend_analysis_l2: false,
                backend_analysis_l2_clip: false,
                backend_analysis_video_frames: true,
                backend_analysis_video_asr_seconds: 600,
                backend_analysis_concepts: true,
                governor_mode_supported: false,
                on_battery: None,
                user_uninterruptible: None,
                data_dir: String::new(),
                ipc_endpoint: String::new(),
                daemon_capabilities: Vec::new(),
                autostart_supported: true,
                autostart_active: false,
                tray_supported: false,
                model_status: None,
            },
        );
        assert!(panel.is_open());
        assert_eq!(panel.draft_clone(), applied);
        assert_eq!(panel.hover_effective, "500ms");
        assert_eq!(panel.rules.len(), 1);
        assert!(panel.rules[0].covered);
        assert_eq!(panel.launcher_monitors.len(), 1);
        assert_eq!(panel.launcher_monitors[0].1, "屏幕 1");
        assert_eq!(panel.roots.len(), 1);
        assert_eq!(panel.roots[0].path, "E:\\one");
        assert_eq!(
            panel.root_status_line(&panel.roots[0]),
            "已索引 7 · 权限跳过 2"
        );
        assert_eq!(panel.index_summary, "对象 0 · 内容 0");
    }

    #[test]
    fn sync_from_app_replaces_draft_and_keeps_note() {
        let (mut panel, _rx) = panel_and_rx();
        panel.set_hotkey_note("已启用 ctrl+alt+space".to_owned());
        let applied = crate::settings::GuiSettings::default();
        let model_status = ps_ipc::ModelStatus {
            bge: ps_ipc::ModelLaneStatus {
                ready: true,
                detail: "已加载".to_owned(),
            },
            ..ps_ipc::ModelStatus::default()
        };
        panel.sync_from_app(
            &applied,
            PanelDisplay {
                hover_effective: "关闭".to_owned(),
                rules: Vec::new(),
                launcher_monitors: Vec::new(),
                roots: Vec::new(),
                root_statuses: Vec::new(),
                index_summary: String::new(),
                backend_down: false,
                index_paused: false,
                backend_include_hidden: false,
                backend_index_mode: ps_ipc::IndexMode::Auto,
                backend_analysis_l2: false,
                backend_analysis_l2_clip: false,
                backend_analysis_video_frames: true,
                backend_analysis_video_asr_seconds: 600,
                backend_analysis_concepts: true,
                governor_mode_supported: false,
                on_battery: None,
                user_uninterruptible: None,
                data_dir: String::new(),
                ipc_endpoint: String::new(),
                daemon_capabilities: Vec::new(),
                autostart_supported: true,
                autostart_active: false,
                tray_supported: false,
                model_status: Some(model_status),
            },
        );
        assert_eq!(panel.draft_clone(), applied);
        assert_eq!(panel.hotkey_note, "已启用 ctrl+alt+space");
        assert_eq!(
            panel.model_status.map(|status| status.bge.detail),
            Some("已加载".to_owned())
        );
    }

    #[test]
    fn immediate_hotkey_update_keeps_other_draft_edits() {
        let (mut panel, _rx) = panel_and_rx();
        panel.draft.max_results = 25;

        panel.set_hotkey_applied("ctrl+alt+space".to_owned());

        assert_eq!(panel.draft.hotkey, "ctrl+alt+space");
        assert_eq!(panel.draft.max_results, 25);
    }

    #[test]
    fn immediate_exclude_update_keeps_other_draft_edits() {
        let (mut panel, _rx) = panel_and_rx();
        panel.draft.max_results = 25;

        panel.set_exclude_dirs_applied(
            vec!["D:\\private".to_owned()],
            vec![RuleLine {
                text: "D:\\private".to_owned(),
                covered: true,
            }],
        );

        assert_eq!(panel.draft.exclude_dirs, vec!["D:\\private".to_owned()]);
        assert_eq!(panel.draft.max_results, 25);
        assert_eq!(panel.rules.len(), 1);
        assert!(panel.rules[0].covered);
    }

    #[test]
    fn scan_note_roundtrips_for_ipc_feedback() {
        let (mut panel, _rx) = panel_and_rx();
        panel.set_scan_note("已添加来源 E:\\one".to_owned());
        assert_eq!(panel.scan_note, "已添加来源 E:\\one");
    }

    #[test]
    fn clear_preview_cache_command_is_forwarded_to_app() {
        let (panel, rx) = panel_and_rx();
        panel.post_cmd(Cmd::ClearPreviewCache);
        assert_eq!(rx.try_recv(), Ok(Cmd::ClearPreviewCache));
    }

    #[test]
    fn open_log_dir_command_is_forwarded_to_app() {
        let (panel, rx) = panel_and_rx();
        panel.post_cmd(Cmd::OpenLogDir);
        assert_eq!(rx.try_recv(), Ok(Cmd::OpenLogDir));
    }

    #[test]
    fn preview_cache_clear_is_gated_by_real_daemon_capability() {
        let (mut panel, _rx) = panel_and_rx();
        assert!(!panel.preview_cache_clear_supported());
        panel.backend_down = false;
        panel.daemon_capabilities = vec!["stream".to_owned()];
        assert!(!panel.preview_cache_clear_supported());
        panel.daemon_capabilities = vec!["preview-cache-clear".to_owned()];
        assert!(panel.preview_cache_clear_supported());
        panel.backend_down = true;
        assert!(!panel.preview_cache_clear_supported());
    }

    #[test]
    fn reconcile_root_is_gated_by_connected_daemon_capability() {
        let (mut panel, _rx) = panel_and_rx();
        assert!(!panel.reconcile_root_supported());
        panel.backend_down = false;
        panel.daemon_capabilities = vec!["stream".to_owned()];
        assert!(!panel.reconcile_root_supported());
        panel.daemon_capabilities = vec!["reconcile-root".to_owned()];
        assert!(panel.reconcile_root_supported());
        panel.backend_down = true;
        assert!(!panel.reconcile_root_supported());
    }

    #[test]
    fn rescan_root_is_gated_by_connected_daemon_capability() {
        let (mut panel, _rx) = panel_and_rx();
        assert!(!panel.rescan_root_supported());
        panel.backend_down = false;
        panel.daemon_capabilities = vec!["stream".to_owned()];
        assert!(!panel.rescan_root_supported());
        panel.daemon_capabilities = vec!["rescan-root".to_owned()];
        assert!(panel.rescan_root_supported());
        panel.backend_down = true;
        assert!(!panel.rescan_root_supported());
    }

    #[test]
    fn exclude_rule_validation_accepts_trimmed_absolute_path() {
        let (mut panel, _rx) = panel_and_rx();
        assert_eq!(
            panel.validated_exclude_rule("  d:/notes  "),
            Some("d:/notes".to_owned())
        );
        assert!(panel.exclude_note.is_empty());
    }

    #[test]
    fn exclude_rule_validation_rejects_empty_relative_and_nul_paths() {
        let (mut panel, _rx) = panel_and_rx();
        assert_eq!(panel.validated_exclude_rule("   "), None);
        assert_eq!(panel.exclude_note, "排除路径不能为空");

        assert_eq!(panel.validated_exclude_rule("notes"), None);
        assert_eq!(panel.exclude_note, "排除路径必须是绝对路径");

        let nul_path = format!("d:/a{}b", '\0');
        assert_eq!(panel.validated_exclude_rule(&nul_path), None);
        assert_eq!(panel.exclude_note, "排除路径不能包含 NUL 字符");
    }

    #[test]
    fn exclude_rule_validation_rejects_duplicate_and_limit() {
        let (mut panel, _rx) = panel_and_rx();
        panel.draft.exclude_dirs = vec!["d:/notes".to_owned()];
        assert_eq!(panel.validated_exclude_rule("D:/NOTES"), None);
        assert_eq!(panel.exclude_note, "该排除路径已存在");

        panel.draft.exclude_dirs = (0..crate::settings::MAX_EXCLUDE_DIRS)
            .map(|index| format!("d:/exclude-{index}"))
            .collect();
        assert_eq!(panel.validated_exclude_rule("d:/new"), None);
        assert_eq!(
            panel.exclude_note,
            format!("排除规则最多 {} 条", crate::settings::MAX_EXCLUDE_DIRS)
        );
    }

    #[test]
    fn exclude_rule_validation_rejects_paths_over_character_limit() {
        let (mut panel, _rx) = panel_and_rx();
        let path = format!("d:/{}", "x".repeat(crate::settings::MAX_PATH_CHARS));
        assert_eq!(panel.validated_exclude_rule(&path), None);
        assert_eq!(
            panel.exclude_note,
            format!("排除路径最长 {} 个字符", crate::settings::MAX_PATH_CHARS)
        );
    }

    #[test]
    fn business_path_validation_rejects_empty_relative_and_oversized_paths() {
        let (panel, _rx) = panel_and_rx();
        let oversized = format!("d:/{}", "x".repeat(crate::settings::MAX_PATH_CHARS));
        assert!(
            panel
                .validated_business_path(" ", BusinessPathKind::Backup)
                .is_err()
        );
        assert!(
            panel
                .validated_business_path("backups/business.db", BusinessPathKind::Restore)
                .is_err()
        );
        assert!(
            panel
                .validated_business_path(&oversized, BusinessPathKind::Backup)
                .is_err()
        );
        assert_eq!(
            panel
                .validated_business_path(" d:/backups/business.db ", BusinessPathKind::Restore)
                .unwrap(),
            "d:/backups/business.db"
        );
    }

    #[test]
    fn business_backup_requires_connected_capability() {
        let (mut panel, _rx) = panel_and_rx();
        panel.backend_down = true;
        assert!(!panel.business_backup_supported());
        panel.daemon_capabilities = vec!["business-backup".to_owned()];
        assert!(!panel.business_backup_supported());
        panel.backend_down = false;
        assert!(panel.business_backup_supported());
    }

    #[test]
    fn sync_from_app_refreshes_backend_state_and_cancels_remove_confirmation() {
        let (mut panel, _rx) = panel_and_rx();
        panel.confirm_remove = Some(7);
        panel.set_settings_note("已清理最近记录".to_owned());
        panel.sync_from_app(
            &crate::settings::GuiSettings::default(),
            PanelDisplay {
                hover_effective: "关闭".to_owned(),
                rules: Vec::new(),
                launcher_monitors: Vec::new(),
                roots: Vec::new(),
                root_statuses: Vec::new(),
                index_summary: "后台服务未连接".to_owned(),
                backend_down: true,
                index_paused: true,
                backend_include_hidden: false,
                backend_index_mode: ps_ipc::IndexMode::Auto,
                backend_analysis_l2: false,
                backend_analysis_l2_clip: false,
                backend_analysis_video_frames: true,
                backend_analysis_video_asr_seconds: 600,
                backend_analysis_concepts: true,
                governor_mode_supported: false,
                on_battery: None,
                user_uninterruptible: None,
                data_dir: "D:/tmp".to_owned(),
                ipc_endpoint: "test".to_owned(),
                daemon_capabilities: Vec::new(),
                autostart_supported: true,
                autostart_active: false,
                tray_supported: false,
                model_status: None,
            },
        );
        assert!(panel.backend_down);
        assert!(panel.index_paused);
        assert_eq!(panel.confirm_remove, None);
        assert_eq!(panel.settings_note, "已清理最近记录");
    }

    #[test]
    fn sync_from_app_keeps_launcher_screen_draft_when_monitor_still_live() {
        let (mut panel, _rx) = panel_and_rx();
        let applied = crate::settings::GuiSettings {
            launcher: crate::settings::LauncherPlacement::Screen("0,0,1920,1080".to_owned()),
            ..crate::settings::GuiSettings::default()
        };
        panel.sync_from_app(
            &applied,
            PanelDisplay {
                hover_effective: "关闭".to_owned(),
                rules: Vec::new(),
                launcher_monitors: vec![
                    ("0,0,1920,1080".to_owned(), "屏幕 1".to_owned()),
                    ("-1440,-640,-288,1378".to_owned(), "屏幕 2".to_owned()),
                ],
                roots: Vec::new(),
                root_statuses: Vec::new(),
                index_summary: String::new(),
                backend_down: false,
                index_paused: false,
                backend_include_hidden: false,
                backend_index_mode: ps_ipc::IndexMode::Auto,
                backend_analysis_l2: false,
                backend_analysis_l2_clip: false,
                backend_analysis_video_frames: true,
                backend_analysis_video_asr_seconds: 600,
                backend_analysis_concepts: true,
                governor_mode_supported: false,
                on_battery: None,
                user_uninterruptible: None,
                data_dir: String::new(),
                ipc_endpoint: String::new(),
                daemon_capabilities: Vec::new(),
                autostart_supported: true,
                autostart_active: false,
                tray_supported: false,
                model_status: None,
            },
        );
        assert_eq!(panel.draft_clone(), applied);
    }

    #[test]
    fn commands_are_bounded_and_non_blocking() {
        let (panel, rx) = panel_and_rx();
        for _ in 0..64 {
            panel.post_cmd(Cmd::Save);
        }
        // The sync channel holds 32; the rest were dropped, never blocked.
        let mut got = 0;
        while rx.try_recv().is_ok() {
            got += 1;
        }
        assert_eq!(got, 32);
    }
}
