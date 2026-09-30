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
//! `exclude::MAX_RULES`, verb report capped by `shellmenu::MAX_VERBS`).

use eframe::egui;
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
    /// Hotkey capture finished with a canonical chord string.
    Hotkey(String),
    /// Enumerate shell verbs of the current Active Result (S82).
    Probe,
    /// Drop a running verb probe and clear its report.
    ClearVerbs,
    /// Privacy -> 清理最近记录 (doc §29): clears recent opens/queries but
    /// keeps the user's explicit pins.
    ClearRecent,
    /// Open the native folder picker for the given list.
    Pick(super::picker::Purpose),
}

/// One displayed exclude rule plus whether a configured root covers it.
#[derive(Debug, Clone)]
pub struct RuleLine {
    pub text: String,
    pub covered: bool,
}

/// Settings dialog state shared between the Settings viewport and the App.
///
/// `open` and the edit draft are owned here; the App mirrors applied state in
/// via [`Panel::sync_from_app`] and acts on [`Cmd`]s.
pub struct Panel {
    open: bool,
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
    /// Live monitor list for the launcher-position picker: (physical key,
    /// display label). Empty on platforms without monitor enumeration, which
    /// hides every option except "follow the pointer".
    launcher_monitors: Vec<(String, String)>,
    cmd_tx: mpsc::SyncSender<Cmd>,
}

impl Panel {
    pub fn new(cmd_tx: mpsc::SyncSender<Cmd>) -> Self {
        Self {
            open: false,
            draft: crate::settings::GuiSettings::default(),
            hotkey_capture: false,
            hotkey_note: String::new(),
            hover_effective: "关闭".to_owned(),
            rules: Vec::new(),
            verb_report: Vec::new(),
            picker_note: String::new(),
            picker_note_for: None,
            pick_busy: false,
            launcher_monitors: Vec::new(),
            cmd_tx,
        }
    }

    /// Whether the Settings window should exist this pass.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the dialog and refreshes the draft from applied settings.
    pub fn open_from_app(
        &mut self,
        applied: &crate::settings::GuiSettings,
        hover_effective: String,
        rules: Vec<RuleLine>,
        launcher_monitors: Vec<(String, String)>,
    ) {
        self.open = true;
        self.hotkey_capture = false;
        self.sync_from_app(applied, hover_effective, rules, launcher_monitors);
    }

    /// Refreshes the editable draft and display-only sections from applied
    /// state (open, save, cancel, and after any persist).
    pub fn sync_from_app(
        &mut self,
        applied: &crate::settings::GuiSettings,
        hover_effective: String,
        rules: Vec<RuleLine>,
        launcher_monitors: Vec<(String, String)>,
    ) {
        self.draft = applied.clone();
        self.hover_effective = hover_effective;
        self.rules = rules;
        self.launcher_monitors = launcher_monitors;
    }

    /// Clone of the current edit draft (what a Save should commit).
    pub fn draft_clone(&self) -> crate::settings::GuiSettings {
        self.draft.clone()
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

    fn post_cmd(&self, cmd: Cmd) {
        // Bounded + non-blocking by design: a full queue means the main
        // viewport is already carrying the latest intent (settings UI is
        // human-paced, so this is never more than one slot in practice).
        let _ = self.cmd_tx.try_send(cmd);
    }

    /// Save: commit the draft and close the window.
    fn save(&mut self) {
        self.open = false;
        self.hotkey_capture = false;
        self.post_cmd(Cmd::Save);
    }

    /// Cancel: discard the draft and close the window.
    fn cancel(&mut self) {
        self.open = false;
        self.hotkey_capture = false;
        self.post_cmd(Cmd::Cancel);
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
        let mut clear_recent = false;
        let mut pick_purpose: Option<super::picker::Purpose> = None;
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("全局快捷键");
                let text = &mut self.draft.hotkey;
                let edit = egui::TextEdit::singleline(text)
                    .hint_text("ctrl+alt+space")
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
            ui.separator();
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
                for (label, value) in labels {
                    if ui
                        .selectable_label(self.draft.duplicate_hover_ms == Some(value), label)
                        .clicked()
                    {
                        ms = value;
                    }
                }
                let enabled = ms != 0;
                self.draft.duplicate_hover_ms = if enabled { Some(ms) } else { None };
            });
            super::views::hint_label(
                ui,
                &format!("当前生效: {}（保存后应用）", self.hover_effective),
                true,
            );
            ui.separator();
            ui.label("排除位置（每行一个路径）");
            let mut excludes = self.draft.exclude_dirs.join("\n");
            egui::ScrollArea::vertical()
                .max_height(90.0)
                .show(ui, |ui| {
                    let edit = egui::TextEdit::multiline(&mut excludes)
                        .desired_rows(4)
                        .desired_width(390.0);
                    ui.add(edit);
                });
            if excludes != self.draft.exclude_dirs.join("\n") {
                self.draft.exclude_dirs = excludes.split('\n').map(|s| s.to_owned()).collect();
            }
            super::views::hint_label(
                ui,
                &format!(
                    "当前生效 {}/{} 条（保存后应用）",
                    self.rules.len(),
                    super::exclude::MAX_RULES
                ),
                true,
            );
            ui.horizontal(|ui| {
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

            for rule in &self.rules {
                if rule.covered {
                    super::views::hint_label(ui, &format!("· {}", rule.text), true);
                } else {
                    super::views::hint_label(
                        ui,
                        &format!("· {} — 不在任何已配置位置下", rule.text),
                        false,
                    );
                }
            }
            ui.separator();
            ui.label("终端");
            let pref_labels: [(&str, &str); 3] = [
                ("system", "系统默认"),
                ("windows-terminal", "Windows Terminal"),
                ("custom", "自定义命令"),
            ];
            let mut kind = self.draft.terminal.kind_tag().to_owned();
            for (tag, label) in pref_labels {
                if ui.selectable_label(kind == tag, label).clicked() {
                    kind = tag.to_owned();
                }
            }
            if kind == "custom" {
                let mut cmd = self.draft.terminal.command().to_owned();
                if ui
                    .add(egui::TextEdit::singleline(&mut cmd).desired_width(390.0))
                    .changed()
                {
                    self.draft.terminal = crate::settings::TerminalPref::Custom(cmd);
                }
            }
            self.draft.terminal =
                crate::settings::TerminalPref::from_parts(&kind, self.draft.terminal.command());
            super::views::hint_label(ui, &self.draft.terminal.label(), true);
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
                .width(360.0)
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
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("探测系统右键菜单项 (S82)").clicked() {
                    probe = true;
                }
                if !self.verb_report.is_empty() && ui.button("清除").clicked() {
                    clear_verbs = true;
                }
            });
            egui::ScrollArea::vertical()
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
            ui.separator();
            ui.checkbox(&mut self.draft.clear_on_summon, "每次唤起清空上次 query");
            ui.checkbox(&mut self.draft.reduced_motion, "减少动画（直接展开）");
            ui.checkbox(
                &mut self.draft.use_local_history,
                "使用本地访问历史（最近打开 / 最近搜索）",
            );
            if ui.button("清理最近记录").clicked() {
                clear_recent = true;
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("保存").clicked() {
                    save = true;
                }
                if ui.button("取消").clicked() {
                    cancel = true;
                }
            });
        });
        if probe {
            self.post_cmd(Cmd::Probe);
        }
        if reset_hotkey {
            self.post_cmd(Cmd::ResetHotkey);
        }
        if clear_verbs {
            self.verb_report.clear();
            self.post_cmd(Cmd::ClearVerbs);
        }
        if clear_recent {
            self.post_cmd(Cmd::ClearRecent);
        }
        if cancel {
            self.cancel();
        } else if save {
            self.save();
        }
        if let Some(purpose) = pick_purpose {
            self.post_cmd(Cmd::Pick(purpose));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel_and_rx() -> (Panel, mpsc::Receiver<Cmd>) {
        let (tx, rx) = mpsc::sync_channel(32);
        (Panel::new(tx), rx)
    }

    #[test]
    fn starts_closed_with_default_draft() {
        let (panel, _rx) = panel_and_rx();
        assert!(!panel.is_open());
        assert_eq!(panel.draft_clone(), crate::settings::GuiSettings::default());
    }

    #[test]
    fn save_posts_cmd_and_closes() {
        let (mut panel, rx) = panel_and_rx();
        panel.save();
        assert!(!panel.is_open());
        assert_eq!(rx.try_recv(), Ok(Cmd::Save));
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
            clear_on_summon: true,
            reduced_motion: false,
            use_local_history: true,
            onboarding_done: true,
            terminal: crate::settings::TerminalPref::SystemDefault,
            exclude_dirs: vec!["E:\\one".to_owned()],
            launcher: crate::settings::LauncherPlacement::FollowPointer,
        };
        panel.open_from_app(
            &applied,
            "500ms".to_owned(),
            vec![RuleLine {
                text: "E:\\one".to_owned(),
                covered: true,
            }],
            vec![("0,0,1,1".to_owned(), "屏幕 1".to_owned())],
        );
        assert!(panel.is_open());
        assert_eq!(panel.draft_clone(), applied);
        assert_eq!(panel.hover_effective, "500ms");
        assert_eq!(panel.rules.len(), 1);
        assert!(panel.rules[0].covered);
        assert_eq!(panel.launcher_monitors.len(), 1);
        assert_eq!(panel.launcher_monitors[0].1, "屏幕 1");
    }

    #[test]
    fn sync_from_app_replaces_draft_and_keeps_note() {
        let (mut panel, _rx) = panel_and_rx();
        panel.set_hotkey_note("已启用 ctrl+alt+space".to_owned());
        let applied = crate::settings::GuiSettings::default();
        panel.sync_from_app(&applied, "关闭".to_owned(), Vec::new(), Vec::new());
        assert_eq!(panel.draft_clone(), applied);
        assert_eq!(panel.hotkey_note, "已启用 ctrl+alt+space");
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
            "关闭".to_owned(),
            Vec::new(),
            vec![
                ("0,0,1920,1080".to_owned(), "屏幕 1".to_owned()),
                ("-1440,-640,-288,1378".to_owned(), "屏幕 2".to_owned()),
            ],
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
