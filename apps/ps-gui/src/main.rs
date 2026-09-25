//! ps-gui: OmniRepere desktop GUI (authority doc
//! `documents/OmniRepere_GUI_唯一权威设计文档_v1.0_2026-09-25.md`).
//!
//! Architecture (doc §5/§46):
//! - The GUI is a SEPARATE process from the daemons; every operation goes
//!   over frozen IPC (`ps_ipc`) to `personal-queryd`; the GUI holds no
//!   business authority.
//! - Event-driven resource discipline (§30.1/§47.4): no fixed framerate, no
//!   background polling. External events (hotkey, tray, IPC replies, thumb
//!   completion) request repaints; when idle/hidden the process sleeps.
//! - Two workspaces share ONE query model / ranking / selection (§5):
//!   Quick Search launcher and Full Search share `query::QueryRunner`.
//! - Streaming (Start→Lexical→Fused), stale-drop by generation, visible
//!   order freeze after user interaction, selection restored by object id
//!   (§9.2/§46) live in `query.rs`.
//! - Preview is Tier-0 metadata + Tier-1 thumbnails gated by selection
//!   stability (§18.2) in `preview.rs`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod filters;
mod hotkey;
mod ipc;
mod launcher;
mod preview;
mod query;
mod shell;
mod thumbs;
mod views;

#[cfg(windows)]
mod winapi;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui;
use ps_ipc::{IndexAction, IndexStatus, Request, Response, RootInfo};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};

use query::{QueryRunner, RankState};

/// Minimum gap between search dispatches (bounded coalescing, AGENTS.md §36;
/// the authority doc wants lexical "as soon as the query changes", a single
/// frame of coalescing keeps the IPC bounded without visible latency).
const SEARCH_COALESCE: Duration = Duration::from_millis(20);
/// Thumb result polling cadence while thumbs are outstanding.
const THUMB_POLL: Duration = Duration::from_millis(30);
/// Reconnect probe cadence while the daemon is unreachable.
const RECONNECT_POLL: Duration = Duration::from_millis(1500);
/// Hard cap for in-flight IPC jobs (bounded queues).
const MAX_IN_FLIGHT: usize = 64;
/// Preview thumbnail side in logical px (doc §18.4). Unlike the old
/// high-bit id namespace (which collided with real object ids ≥ 2^63), the
/// GUI routes preview vs row results by this side field on `ThumbResult`.
const PREVIEW_SIDE: u32 = 256;
const FULL_SIZE: [f32; 2] = [1180.0, 760.0];

fn main() -> anyhow::Result<()> {
    // Optional explicit config path (same fail-closed contract as the
    // daemons): `ps-gui [config.toml]`; the GUI carries no data authority.
    let config_path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Some(path) = &config_path
        && !path.try_exists().unwrap_or(false)
    {
        anyhow::bail!("config file not found: {}", path.display());
    }
    let config = ps_config::Config::load(config_path.as_deref())?;
    let endpoint = config.ipc.endpoint_name;
    let options = eframe::NativeOptions {
        // Launcher is a borderless rounded search-box window (v1.2 §6.1:
        // no traditional title bar). Creation-time decorations(false) so the
        // first frame is already undecorated; Full Search re-arms them.
        viewport: egui::ViewportBuilder::default()
            .with_decorations(false)
            .with_resizable(false)
            .with_title("Personal Search")
            .with_inner_size(egui::vec2(
                launcher::LAUNCHER_W,
                launcher::clamp_height(launcher::target_height(false, 0)),
            )),
        ..Default::default()
    };

    // Tray on the main thread (Windows Shell_NotificationIcon contract);
    // failure degrades to a plain window, never a crash-on-start.
    let tray_state = match build_tray() {
        Ok((tray, show_id, quit_id)) => Some((tray, show_id, quit_id)),
        Err(e) => {
            eprintln!("ps-gui: tray unavailable ({e}); running as plain window");
            None
        }
    };

    // Global hotkey (§7.4 Windows: RegisterHotKey fast path). Bounded +
    // coalescing: a busy UI drops redundant summon notifications.
    let (hotkey_tx, hotkey_rx) = mpsc::sync_channel(8);
    let hotkey = match hotkey::GlobalHotkey::register(hotkey::default_spec(), hotkey_tx) {
        Ok(hotkey) => {
            eprintln!("ps-gui: global hotkey {} active", hotkey::default_spec());
            Some(hotkey)
        }
        Err(err) => {
            eprintln!("ps-gui: hotkey unavailable ({err}); tray still summons");
            None
        }
    };

    #[cfg(windows)]
    winapi::maybe_start();

    eframe::run_native(
        "personal-search-gui",
        options,
        Box::new(move |cc| {
            install_system_cjk_fonts(&cc.egui_ctx);
            let (tray, show_id, quit_id) = tray_state.map_or(
                (None, MenuId::from("noop-show"), MenuId::from("noop-quit")),
                |(t, s, q)| (Some(t), s, q),
            );
            Ok(Box::new(App::new(
                endpoint,
                cc.egui_ctx.clone(),
                tray,
                show_id,
                quit_id,
                hotkey_rx,
                hotkey,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))
}

/// Event-driven system notifications forwarded to the App. Each bridge is a
/// BLOCKING receiver thread that only wakes eframe when something happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemEvent {
    Show,
    Quit,
    TrayToggle,
}

fn build_tray() -> anyhow::Result<(TrayIcon, MenuId, MenuId)> {
    let menu = Menu::new();
    let show_item = MenuItem::new("Show / Hide", true, None);
    let quit_item = MenuItem::new("Quit", true, None);
    menu.append_items(&[&show_item, &quit_item])
        .map_err(|e| anyhow::anyhow!("tray menu: {e}"))?;
    let icon = tray_icon::Icon::from_rgba(tray_icon_rgba(32), 32, 32)
        .map_err(|e| anyhow::anyhow!("tray icon: {e}"))?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Personal Search")
        .with_icon(icon)
        .build()
        .map_err(|e| anyhow::anyhow!("tray build: {e}"))?;
    Ok((tray, show_item.id().clone(), quit_item.id().clone()))
}

/// Procedural lens icon (no binary asset, license-free): blue disc with a
/// white ring, transparent corners.
fn tray_icon_rgba(side: usize) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(side * side * 4);
    let center = (side - 1) as f32 / 2.0;
    for y in 0..side {
        for x in 0..side {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let r = (dx * dx + dy * dy).sqrt();
            let rgba8: [u8; 4] = if r <= 14.0 {
                [16, 132, 255, 255]
            } else if r <= 15.5 {
                [16, 132, 255, 128]
            } else {
                [0, 0, 0, 0]
            };
            let ring = (r - 8.5).abs() < 1.4;
            let px = if ring { [255, 255, 255, 235] } else { rgba8 };
            rgba.extend_from_slice(&px);
        }
    }
    rgba
}

/// egui's bundled fonts have no CJK glyphs; load a system font that does.
fn install_system_cjk_fonts(ctx: &egui::Context) {
    let candidates: &[&str] = &[
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        eprintln!("ps-gui: no system CJK font found; CJK query text will render blank");
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "system-cjk".to_owned(),
        egui::FontData::from_owned(bytes).into(),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("system-cjk".to_owned());
    }
    ctx.set_fonts(fonts);
}

/// Selects the whole search-box text (used on re-show — doc §7.4).
fn select_all_text(ctx: &egui::Context, id: egui::Id, char_len: usize) {
    let mut state = egui::TextEdit::load_state(ctx, id);
    if let Some(mut state) = state.take() {
        use egui::text::{CCursor, CCursorRange};
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(char_len),
        )));
        egui::TextEdit::store_state(ctx, id, state);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Workspace {
    Launcher,
    FullSearch,
}

/// Role of one in-flight IPC job, keyed by the job tag.
#[derive(Debug)]
enum Pending {
    Search { generation: u64 },
    Ping,
    RootList,
    IndexStatus,
    AddRoot,
    SetRoot { id: i64, enabled: bool },
    RemoveRoot { id: i64 },
    IndexControl { action: IndexAction },
}

/// Light Tier-0/1 preview binding for the selected row (§18.1).
#[derive(Clone)]
struct PreviewItem {
    object_id: u64,
    name: String,
    kind: String,
    path: String,
    size: Option<u64>,
    mtime_ms: Option<i64>,
}

struct App {
    egui_ctx: egui::Context,
    ipc: ipc::IpcClient,
    next_tag: u64,
    pending: HashMap<u64, Pending>,
    sys_rx: mpsc::Receiver<SystemEvent>,
    _hotkey: Option<hotkey::GlobalHotkey>,
    _tray: Option<TrayIcon>,
    quit_requested: bool,
    /// Whether the OS window is currently shown (hidden to tray / close).
    window_shown: bool,

    // Search state (single query model shared by both workspaces).
    query_draft: String,
    issued_query: String,
    search_dirty: bool,
    coalesce_until: Option<Instant>,
    query_generation: u64,
    filters: filters::TypeFilter,
    runner: QueryRunner,
    backend_down: bool,
    reconnect_inflight: bool,
    error_line: Option<String>,

    // Result rendering.
    thumb_textures: HashMap<u64, egui::TextureHandle>,
    thumb_done: HashSet<u64>,
    thumb_outstanding: HashSet<u64>,
    thumbs: Option<thumbs::ThumbService>,
    visible_rows_budget: usize,
    scroll_target_row: Option<usize>,

    // Preview.
    last_selection: Option<u64>,
    preview_gate: preview::PreviewGate,
    preview_item: Option<PreviewItem>,
    preview_texture: Option<egui::TextureHandle>,
    preview_loading: bool,

    // Network overview (status dot + sources window).
    roots: Vec<RootInfo>,
    index_status: Option<IndexStatus>,
    status_text: String,

    // Windows / panels.
    workspace: Workspace,
    focus_search: bool,
    pending_select_all: bool,
    sources_open: bool,
    action_panel: bool,
    quick_look: bool,
    add_root_input: String,

    // Launcher geometry + reveal animation (v1.2 §7.2). Kept in the
    // App so the smoke opens/reads our own window without global input.
    reveal: launcher::RevealAnim,
    launcher_pos: Option<egui::Pos2>,

    // Diagnostics (smoke band + title).
    smoke_mode: bool,
    last_title: String,
}

impl App {
    fn new(
        endpoint: String,
        egui_ctx: egui::Context,
        tray: Option<TrayIcon>,
        show_id: MenuId,
        quit_id: MenuId,
        hotkey_rx: mpsc::Receiver<()>,
        hotkey: Option<hotkey::GlobalHotkey>,
    ) -> Self {
        let ipc = ipc::IpcClient::start(endpoint);

        // --- Event-driven wake bridges (blocking receivers, §30.1). ---
        let (sys_tx, sys_rx) = mpsc::sync_channel(32);
        let wake = egui_ctx.clone();
        let sys_tx_hotkey = sys_tx.clone();
        std::thread::Builder::new()
            .name("ps-gui-hotkey-bridge".into())
            .spawn(move || {
                while hotkey_rx.recv().is_ok() {
                    wake.request_repaint();
                    let _ = sys_tx_hotkey.try_send(SystemEvent::Show);
                }
            })
            .expect("spawn hotkey bridge");
        if tray.is_some() {
            let wake = egui_ctx.clone();
            let menu_sys = sys_tx.clone();
            std::thread::Builder::new()
                .name("ps-gui-menu-bridge".into())
                .spawn(move || {
                    while let Ok(ev) = MenuEvent::receiver().recv() {
                        if ev.id == quit_id {
                            wake.request_repaint();
                            let _ = menu_sys.try_send(SystemEvent::Quit);
                        } else if ev.id == show_id {
                            wake.request_repaint();
                            let _ = menu_sys.try_send(SystemEvent::Show);
                        }
                    }
                })
                .expect("spawn menu bridge");
            let wake = egui_ctx.clone();
            let tray_sys = sys_tx.clone();
            std::thread::Builder::new()
                .name("ps-gui-tray-bridge".into())
                .spawn(move || {
                    while let Ok(ev) = TrayIconEvent::receiver().recv() {
                        if matches!(
                            ev,
                            TrayIconEvent::Click {
                                button: tray_icon::MouseButton::Left,
                                button_state: tray_icon::MouseButtonState::Up,
                                ..
                            } | TrayIconEvent::DoubleClick { .. }
                        ) {
                            wake.request_repaint();
                            let _ = tray_sys.try_send(SystemEvent::TrayToggle);
                        }
                    }
                })
                .expect("spawn tray bridge");
        }

        let smoke_mode = std::env::var("PS_GUI_WINAPI_SMOKE").unwrap_or_default() == "1";
        let mut app = Self {
            egui_ctx,
            ipc,
            next_tag: 1,
            pending: HashMap::new(),
            sys_rx,
            _hotkey: hotkey,
            _tray: tray,
            quit_requested: false,
            window_shown: true,
            query_draft: String::new(),
            issued_query: String::new(),
            search_dirty: false,
            coalesce_until: None,
            query_generation: 0,
            filters: filters::TypeFilter::All,
            runner: QueryRunner::new(50),
            backend_down: false,
            reconnect_inflight: false,
            error_line: None,
            thumb_textures: HashMap::new(),
            thumb_done: HashSet::new(),
            thumb_outstanding: HashSet::new(),
            thumbs: match thumbs::ThumbService::start() {
                Ok(service) => Some(service),
                Err(err) => {
                    eprintln!("ps-gui: thumbnails unavailable ({err}); text-only rows");
                    None
                }
            },
            visible_rows_budget: 10,
            scroll_target_row: None,
            last_selection: None,
            preview_gate: preview::PreviewGate::new(preview::DEFAULT_SETTLE_MS),
            preview_item: None,
            preview_texture: None,
            preview_loading: false,
            roots: Vec::new(),
            index_status: None,
            status_text: "正在连接索引服务…".into(),
            workspace: Workspace::Launcher,
            focus_search: true,
            pending_select_all: false,
            sources_open: false,
            action_panel: false,
            quick_look: false,
            add_root_input: String::new(),
            reveal: launcher::RevealAnim::default(),
            launcher_pos: None,
            smoke_mode,
            last_title: String::new(),
        };
        app.refresh_network();
        app
    }

    // ---------- tags / sends ----------

    fn next_tag(&mut self) -> u64 {
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        self.next_tag
    }

    /// Sends an auxiliary one-shot job through the bounded pending table.
    fn send_aux(&mut self, pending: Pending, request: Request) {
        if self.pending.len() >= MAX_IN_FLIGHT {
            self.error_line = Some("请求队列已满，稍后重试".into());
            return;
        }
        let tag = self.next_tag();
        self.pending.insert(tag, pending);
        let _ = self.ipc.send(tag, ipc::JobKind::One, request);
    }

    fn send_search(&mut self, generation: u64, kind: ipc::JobKind, request: Request) {
        if self.pending.len() >= MAX_IN_FLIGHT {
            self.error_line = Some("请求队列已满，稍后重试".into());
            return;
        }
        let tag = self.next_tag();
        self.pending.insert(tag, Pending::Search { generation });
        let _ = self.ipc.send(tag, kind, request);
        // Drain the streaming burst even if the user does nothing else.
        self.egui_ctx
            .request_repaint_after(Duration::from_millis(20));
    }

    fn mark_search_dirty(&mut self, force: bool) {
        self.search_dirty = true;
        if force {
            self.coalesce_until = None;
            self.egui_ctx.request_repaint();
        }
    }

    // ---------- search dispatch ----------

    fn maybe_dispatch_search(&mut self) {
        if !self.search_dirty {
            return;
        }
        if let Some(until) = self.coalesce_until
            && Instant::now() < until
        {
            return;
        }
        let query = self.query_draft.trim().to_owned();
        if query.is_empty() {
            self.query_generation = self.query_generation.wrapping_add(1);
            self.runner.begin(self.query_generation, String::new());
            self.issued_query.clear();
            self.search_dirty = false;
            self.clear_results();
            return;
        }
        self.query_generation = self.query_generation.wrapping_add(1);
        let generation = self.query_generation;
        self.runner.begin(generation, query.clone());
        self.issued_query = query.clone();
        self.search_dirty = false;
        self.coalesce_until = Some(Instant::now() + SEARCH_COALESCE);
        self.clear_results();
        let top_k = self.runner.top_k();
        let (kind, request) = if self.filters.is_unfiltered() {
            (
                ipc::JobKind::Stream,
                Request::StreamSearch {
                    query: query.clone(),
                    top_k,
                },
            )
        } else {
            (
                ipc::JobKind::One,
                Request::SearchFiltered {
                    query,
                    top_k,
                    filters: self.filters.to_filters(),
                },
            )
        };
        self.send_search(generation, kind, request);
    }

    /// Clears per-generation UI (preview, quick look, thumbs) after a fresh
    /// query begins or empties.
    fn clear_results(&mut self) {
        self.preview_item = None;
        self.preview_texture = None;
        self.preview_loading = false;
        self.quick_look = false;
        self.action_panel = false;
        self.last_selection = self.runner.selected_id();
        self.preview_gate.reset();
        self.preview_texture = None;
        self.prune_thumbs();
        self.update_title();
    }

    fn after_results(&mut self) {
        if self.runner.selected_id().is_none() && !self.runner.is_empty() {
            self.runner.select_first_soft();
        }
        self.prune_thumbs();
        self.update_title();
        self.egui_ctx.request_repaint();
    }

    // ---------- IPC reply routing ----------

    fn pump_ipc(&mut self) {
        while let Some(reply) = self.ipc.try_recv() {
            match reply {
                ipc::JobReply::One { tag, result } => {
                    let Some(pending) = self.pending.remove(&tag) else {
                        continue;
                    };
                    match result {
                        Ok(response) => self.apply_one(pending, response),
                        Err(e) => {
                            self.backend_down = true;
                            self.error_line = Some(e);
                        }
                    }
                }
                ipc::JobReply::Stream { tag, result } => {
                    let Some(Pending::Search { generation }) = self.pending.remove(&tag) else {
                        continue;
                    };
                    match result {
                        Ok(batches) => {
                            self.backend_down = false;
                            for batch in batches {
                                match batch {
                                    Response::StreamBatch { phase, hits, .. } => {
                                        let rank = match phase {
                                            ps_ipc::StreamPhase::Start => continue,
                                            ps_ipc::StreamPhase::Lexical => RankState::Lexical,
                                            ps_ipc::StreamPhase::Fused => RankState::Fused,
                                        };
                                        self.runner.apply_batch(generation, rank, hits);
                                    }
                                    Response::Error { message } => {
                                        self.error_line = Some(message);
                                    }
                                    _ => {}
                                }
                            }
                            self.after_results();
                        }
                        Err(e) => {
                            self.backend_down = true;
                            self.error_line = Some(e);
                        }
                    }
                }
            }
        }
    }

    fn apply_one(&mut self, pending: Pending, response: Response) {
        match (pending, response) {
            (Pending::Search { generation }, Response::SearchFound { hits, .. }) => {
                self.backend_down = false;
                self.runner
                    .apply_batch(generation, RankState::Lexical, hits.clone());
                self.runner.apply_batch(generation, RankState::Fused, hits);
                self.after_results();
            }
            (Pending::Ping, Response::Pong { .. }) => {
                self.backend_down = false;
                self.error_line = None;
                self.reconnect_inflight = false;
                self.refresh_network();
            }
            (Pending::Ping, Response::Error { message }) => {
                self.backend_down = true;
                self.error_line = Some(message);
                self.reconnect_inflight = false;
            }
            (Pending::RootList, Response::RootList { roots }) => {
                self.roots = roots;
                self.refresh_status_text();
            }
            (Pending::IndexStatus, Response::IndexInfo { status }) => {
                self.index_status = Some(status);
                self.refresh_status_text();
            }
            (Pending::AddRoot, Response::Ack { message }) => {
                self.status_text = format!("已添加来源: {message}");
                self.refresh_network();
            }
            (Pending::SetRoot { id, enabled }, Response::Ack { .. }) => {
                self.status_text =
                    format!("来源 #{id} 已{}", if enabled { "启用" } else { "停用" });
                self.refresh_network();
            }
            (Pending::RemoveRoot { id }, Response::Ack { .. }) => {
                self.status_text = format!("已移除来源 #{id}");
                self.refresh_network();
            }
            (Pending::IndexControl { action }, Response::Ack { .. }) => {
                self.status_text = match action {
                    IndexAction::Pause => "索引已暂停".to_owned(),
                    IndexAction::Resume => "索引已恢复".to_owned(),
                    IndexAction::RescanAll => "全面重扫已开始".to_owned(),
                };
                self.refresh_network();
            }
            (_, Response::Error { message }) => {
                self.error_line = Some(message);
            }
            (pending, other) => {
                eprintln!("ps-gui: unexpected reply {:?} for {:?}", other, pending);
            }
        }
    }

    fn refresh_network(&mut self) {
        self.send_aux(Pending::RootList, Request::ListRoots);
        self.send_aux(Pending::IndexStatus, Request::IndexStatus);
    }

    fn refresh_status_text(&mut self) {
        let dot = self.connection_indicator();
        self.status_text = format!("{} · {} 个来源", dot.1, self.roots.len());
    }

    /// Returns (dot colour, textual status) - doc §27: never colour alone.
    fn connection_indicator(&self) -> (egui::Color32, &'static str) {
        if self.backend_down {
            return (egui::Color32::from_rgb(220, 80, 80), "正在重新连接");
        }
        if let Some(st) = &self.index_status {
            if st.paused {
                return (egui::Color32::from_rgb(240, 150, 60), "已暂停");
            }
            if st.pending_changes > 0 || st.heavy_pending > 0 {
                return (egui::Color32::from_rgb(240, 190, 80), "正在完善索引…");
            }
        }
        if self.index_status.is_none() {
            return (egui::Color32::from_rgb(150, 150, 160), "正在连接");
        }
        (egui::Color32::from_rgb(80, 200, 120), "已就绪")
    }

    // ---------- state machine ----------

    fn show_window(&mut self) {
        self.window_shown = true;
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(true));
        if self.workspace == Workspace::Launcher {
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Decorations(false));
            if self.launcher_pos.is_none() {
                self.launcher_pos = self.compute_launcher_position();
                if let Some(pos) = self.launcher_pos {
                    self.egui_ctx
                        .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                }
            }
        }
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Focus);
        self.focus_search = true;
        if !self.query_draft.is_empty() {
            self.pending_select_all = true;
        }
        self.egui_ctx.request_repaint();
    }

    fn hide_window(&mut self) {
        self.window_shown = false;
        self.quick_look = false;
        self.action_panel = false;
        self.egui_ctx.memory_mut(|m| m.stop_text_input());
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    /// True while the app must not schedule UI work: hidden to tray or
    /// minimized/fully-occluded. eframe still runs `logic` while hidden, so
    /// without this guard our fixed-cadence repaints would keep the invisible
    /// window busy at ~20-30ms (authority §30.1, §47.4).
    fn is_hidden(&self, ctx: &egui::Context) -> bool {
        if !self.window_shown {
            return true;
        }
        ctx.input(|i| i.viewport().visible() == Some(false))
    }

    fn set_workspace(&mut self, workspace: Workspace) {
        self.workspace = workspace;
        self.focus_search = true;
        match workspace {
            // Launcher: borderless rounded search-box window (v1.2 §6.1).
            Workspace::Launcher => {
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Decorations(false));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Resizable(false));
                self.launcher_pos = None;
                let h = launcher::clamp_height(launcher::target_height(false, 0));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        launcher::LAUNCHER_W,
                        h,
                    )));
                self.reveal = launcher::RevealAnim::default();
            }
            // Full Search: normal decorated window (v1.2 §6.2).
            Workspace::FullSearch => {
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Decorations(true));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Resizable(true));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        FULL_SIZE[0],
                        FULL_SIZE[1],
                    )));
            }
        }
    }

    /// v1.2 §7.2: FIRST BATCH 到达前 launcher 只显示搜索框（§3.4/§50.3）。
    fn launcher_has_tabs(&self) -> bool {
        !self.runner.query().is_empty() && (!self.runner.is_empty() || !self.query_in_flight())
    }

    /// Drives the launcher window height toward the content target with an
    /// ease-out reveal (§7.2, 100~140 ms). A settled window schedules nothing
    /// (§30.1): only an in-flight animation repaints.
    fn drive_launcher_geometry(&mut self, ctx: &egui::Context) {
        let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        if self.launcher_pos.is_none() {
            self.launcher_pos = self.compute_launcher_position();
            if let Some(pos) = self.launcher_pos {
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
        }
        let has_tabs = self.launcher_has_tabs();
        let target = launcher::clamp_height(launcher::target_height(has_tabs, self.runner.len()));
        let cur = self.reveal.current_h(now_ms);
        self.reveal.start(cur, target, now_ms);
        let h = self.reveal.current_h(now_ms);
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                launcher::LAUNCHER_W,
                h,
            )));
        if !self.reveal.settled(now_ms) {
            // Anchor the top edge so the launcher only grows downward.
            if let Some(pos) = self.launcher_pos {
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    /// Launcher outer position: centered on the monitor under the cursor at
    /// ~20-25% vertical (v1.2 §6.1/§43.2). Windows reads the real monitor
    /// work-area; other platforms fall back to None (taskbar-agnostic 0,0).
    fn compute_launcher_position(&self) -> Option<egui::Pos2> {
        #[cfg(windows)]
        {
            let work = winapi::current_monitor_workarea()?;
            let floor_h = launcher::clamp_height(launcher::target_height(false, 0));
            let (x, y) = launcher::center_position(work, launcher::LAUNCHER_W, floor_h, 0.22)?;
            Some(egui::pos2(x, y))
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn update_title(&mut self) {
        let title = if self.smoke_mode {
            format!(
                "Personal Search · g{} n{} q{}",
                self.runner.generation(),
                self.runner.len(),
                self.issued_query
            )
        } else {
            "Personal Search".to_owned()
        };
        if title != self.last_title {
            self.last_title = title.clone();
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    // ---------- actions ----------

    fn selected_hit(&self) -> Option<&ps_ipc::SearchHit> {
        self.runner.selected()
    }

    fn open_selected(&mut self) {
        if let Some(hit) = self.selected_hit().cloned() {
            let path = PathBuf::from(&hit.path);
            match shell::open(&path) {
                Ok(()) => self.status_text = format!("已打开: {}", hit.name),
                Err(e) => self.error_line = Some(format!("打开失败: {e}")),
            }
        }
    }

    fn reveal_selected(&mut self) {
        if let Some(hit) = self.selected_hit().cloned() {
            match shell::resolve(std::path::Path::new(&hit.path)) {
                Ok(spec) => match shell::reveal(&spec) {
                    Ok(()) => self.status_text = format!("已在资源管理器中显示: {}", hit.name),
                    Err(e) => self.error_line = Some(format!("显示失败: {e}")),
                },
                Err(e) => self.error_line = Some(format!("显示失败: {e}")),
            }
        }
    }

    fn copy_selected_path(&mut self, ctx: &egui::Context) {
        if let Some(hit) = self.selected_hit() {
            ctx.copy_text(hit.path.clone());
            self.status_text = "已复制路径".into();
        }
    }

    fn toggle_action_panel(&mut self) {
        self.action_panel = !self.action_panel;
        if self.action_panel {
            self.quick_look = false;
        }
    }

    // ---------- preview ----------

    fn recompute_preview(&mut self) {
        match self.selected_hit().cloned() {
            Some(hit) => {
                let meta = std::fs::metadata(&hit.path).ok();
                self.preview_item = Some(PreviewItem {
                    object_id: hit.object_id,
                    name: hit.name.clone(),
                    kind: hit.kind.clone(),
                    path: hit.path.clone(),
                    size: meta.as_ref().and_then(|m| m.len().checked_sub(0)),
                    mtime_ms: meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| {
                        t.duration_since(std::time::UNIX_EPOCH)
                            .ok()
                            .map(|d| d.as_millis() as i64)
                    }),
                });
                self.preview_texture = None;
                self.preview_loading = false;
            }
            None => {
                self.preview_item = None;
                self.preview_texture = None;
                self.preview_loading = false;
            }
        }
    }

    fn request_preview(&mut self, object_id: u64) {
        let Some(hit) = self
            .runner
            .hits()
            .iter()
            .find(|h| h.object_id == object_id)
            .cloned()
        else {
            return;
        };
        if !filters::is_image_path(&hit.path) {
            // Tier 1 for non-images is already the metadata panel.
            self.preview_loading = false;
            return;
        }
        if let Some(svc) = &mut self.thumbs {
            let req = thumbs::ThumbRequest {
                id: object_id,
                path: PathBuf::from(&hit.path),
                kind: thumbs::ThumbKind::Thumbnail,
                side: PREVIEW_SIDE,
            };
            if matches!(
                svc.request(req),
                thumbs::RequestOutcome::Accepted | thumbs::RequestOutcome::Duplicate
            ) {
                self.preview_loading = true;
                self.thumb_outstanding.insert(object_id);
            }
        }
    }

    fn pump_preview(&mut self, ctx: &egui::Context) {
        let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        let sel = self.runner.selected_id();
        if sel != self.last_selection {
            let changed = sel != self.last_selection;
            self.last_selection = sel;
            self.preview_gate.on_change(sel, now_ms);
            if changed {
                self.recompute_preview();
            }
        }
        if sel.is_some()
            && let Some(id) = self.preview_gate.tick(now_ms)
        {
            self.request_preview(id);
        }
    }

    // ---------- thumbs ----------

    fn pump_thumbs(&mut self, ctx: &egui::Context) {
        let Some(svc) = &mut self.thumbs else {
            return;
        };
        let _ = ctx;
        for result in svc.poll() {
            // Route by side: a 256px decode is the preview of the selected
            // item, everything else is a row icon/thumb (`result.id` is always
            // the raw object_id — no id-bit namespace).
            let is_preview = result.side == PREVIEW_SIDE;
            self.thumb_outstanding.remove(&result.id);
            if result.failed || result.width == 0 || result.height == 0 || result.rgba.is_empty() {
                if !is_preview {
                    // A failed row result is terminal for this object; do not
                    // re-request it in the same session. A failed preview is
                    // per-selection and retried on the next selection.
                    self.thumb_done.insert(result.id);
                } else {
                    self.preview_loading = false;
                }
                continue;
            }
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [result.width as usize, result.height as usize],
                &result.rgba,
            );
            if is_preview {
                if self.preview_item.as_ref().map(|p| p.object_id) == Some(result.id) {
                    self.preview_texture = Some(self.egui_ctx.load_texture(
                        format!("ps-preview-{}", result.id),
                        image,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                self.preview_loading = false;
            } else {
                let texture = self.egui_ctx.load_texture(
                    format!("ps-thumb-{}", result.id),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                self.thumb_textures.insert(result.id, texture);
            }
        }

        // Request row thumbs for the visible + overscan window (§30.2).
        let budget = self.visible_rows_budget.saturating_add(6);
        for hit in self.runner.hits().iter().take(budget) {
            if self.thumb_textures.contains_key(&hit.object_id)
                || self.thumb_done.contains(&hit.object_id)
                || self.thumb_outstanding.contains(&hit.object_id)
                || svc.in_flight(hit.object_id)
            {
                continue;
            }
            let path = PathBuf::from(&hit.path);
            let kind = thumbs::ThumbKind::for_path(&path);
            let side = match kind {
                thumbs::ThumbKind::Thumbnail => thumbs::DEFAULT_THUMB_SIZE,
                thumbs::ThumbKind::Icon => thumbs::DEFAULT_ICON_SIZE,
            };
            let req = thumbs::ThumbRequest {
                id: hit.object_id,
                path,
                kind,
                side,
            };
            if matches!(
                svc.request(req),
                thumbs::RequestOutcome::Accepted | thumbs::RequestOutcome::Duplicate
            ) {
                self.thumb_outstanding.insert(hit.object_id);
            }
        }
    }

    fn prune_thumbs(&mut self) {
        let keep: HashSet<u64> = self.runner.hits().iter().map(|h| h.object_id).collect();
        self.thumb_textures.retain(|id, _| keep.contains(id));
        self.thumb_done.retain(|id| keep.contains(id));
        // Outstanding row thumbs for dropped ids drain naturally; their
        // results are dropped by the keep() check.
    }

    fn thumbs_busy(&self) -> bool {
        !self.thumb_outstanding.is_empty()
    }

    // ---------- pumps ----------

    fn pump_sys(&mut self) {
        while let Ok(ev) = self.sys_rx.try_recv() {
            match ev {
                SystemEvent::Show | SystemEvent::TrayToggle => self.show_window(),
                SystemEvent::Quit => {
                    self.quit_requested = true;
                    self.egui_ctx
                        .send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        self.pump_sys();
        self.pump_ipc();
        self.pump_thumbs(ctx);
        self.pump_preview(ctx);
    }

    /// Periodic reconnect probe while the daemon is down (bounded).
    fn reconnect_probe(&mut self) {
        if self.reconnect_inflight {
            return;
        }
        self.reconnect_inflight = true;
        self.send_aux(
            Pending::Ping,
            Request::Ping {
                client_version: "ps-gui".into(),
            },
        );
    }

    // ---------- keyboard ----------

    fn handle_keys(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let _ = ctx;

        if self.quick_look {
            if ui.input(|i| i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Escape)) {
                self.quick_look = false;
                self.egui_ctx.request_repaint();
            }
            return;
        }
        if self.sources_open && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.sources_open = false;
        }
        if self.action_panel {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.action_panel = false;
            }
            return;
        }

        let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);

        if ctrl && ui.input(|i| i.key_pressed(egui::Key::K)) {
            self.toggle_action_panel();
            return;
        }
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::L)) {
            self.focus_search = true;
            self.pending_select_all = true;
            return;
        }
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::C)) && self.selected_hit().is_some() {
            self.copy_selected_path(ui.ctx());
            return;
        }
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.selected_hit().is_some() {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter));
            self.reveal_selected();
            return;
        }

        // Result navigation (Spotlight model: arrows stay out of the text
        // caret while results exist; modifiers still select text).
        if !self.runner.is_empty() {
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                if let Some(idx) = self.runner.select_next() {
                    self.scroll_target_row = Some(idx);
                }
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                if let Some(idx) = self.runner.select_prev() {
                    self.scroll_target_row = Some(idx);
                }
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.selected_hit().is_some() {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                self.open_selected();
                return;
            }
            // Space = Quick Look only when the query is settled (§20); while
            // composing a new query a space is a literal character.
            if ui.input(|i| i.key_pressed(egui::Key::Space))
                && self.selected_hit().is_some()
                && !self.search_dirty
            {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space));
                self.quick_look = true;
                return;
            }
        }

        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.action_panel {
                self.action_panel = false;
            } else if self.quick_look {
                self.quick_look = false;
            } else {
                self.hide_window();
            }
        }
    }

    // ---------- render: shared header ----------

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        // Fixed-height rounded search box row (v1.2 §6.1: 54~58 dp box).
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), launcher::SEARCH_BOX_H),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(16),
            ui.visuals().extreme_bg_color,
        );
        let inner = rect.shrink(6.0);
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label("🔎");
                    let edit = egui::TextEdit::singleline(&mut self.query_draft)
                        .hint_text("搜索电脑上的任何内容…")
                        .font(egui::FontId::proportional(15.0))
                        .desired_width(ui.available_width() - 64.0);
                    let resp = ui.add(edit);
                    let typed = resp.changed();
                    if self.focus_search {
                        resp.request_focus();
                        self.focus_search = false;
                    }
                    if self.pending_select_all {
                        select_all_text(ui.ctx(), resp.id, self.query_draft.chars().count());
                        self.pending_select_all = false;
                    }
                    // Typing re-arms the debounced dispatch (single query state
                    // machine §46); the coalesce absorbs keystroke bursts.
                    if typed {
                        self.mark_search_dirty(false);
                    }
                    // v1.2 §7.1: 零输入只显示搜索框 —— 清除按钮只在有文本时出现。
                    if !self.query_draft.is_empty()
                        && ui.button("✕").on_hover_text("清空").clicked()
                    {
                        self.query_draft.clear();
                        self.mark_search_dirty(true);
                    }
                })
            },
        );
    }

    fn filter_chips(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for chip in filters::TYPE_FILTERS {
                let selected = self.filters == chip;
                if ui.selectable_label(selected, chip.label()).clicked() && !selected {
                    self.filters = chip;
                    self.mark_search_dirty(true);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("来源").clicked() {
                    self.sources_open = !self.sources_open;
                    if self.sources_open {
                        self.refresh_network();
                    }
                }
                let (color, label) = self.connection_indicator();
                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, color);
                ui.label(
                    egui::RichText::new(label)
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                if self.error_line.is_some() && ui.button("!").on_hover_text("查看错误").clicked()
                {
                    self.error_line = None;
                }
            });
        });
    }

    // ---------- render: results ----------

    fn results_rows(&mut self, ui: &mut egui::Ui) {
        let n = self.runner.len();
        if n == 0 {
            return;
        }
        let row_h = views::ROW_HEIGHT;
        let viewport_h = ui.available_height().max(1.0);
        // One-shot navigation scroll: arrow keys / selection changes arm
        // `scroll_target_row`; it is consumed this frame so egui never
        // re-requests a repaint just because a row is selected (authority
        // §30.1: a静止 window must not repaint). Virtualized rows outside the
        // viewport are reached by clamping the scroll offset directly.
        let scroll_target = self.scroll_target_row.take();
        let total_h = n as f32 * row_h;
        let max_offset = (total_h - viewport_h).max(0.0);
        let scroll_area = match scroll_target {
            Some(target) => {
                let offset = (target as f32 * row_h).clamp(0.0, max_offset);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .vertical_scroll_offset(offset)
            }
            None => egui::ScrollArea::vertical().auto_shrink([false, false]),
        };
        let mut actions: Vec<(usize, views::RowAction)> = Vec::new();
        scroll_area.show_rows(ui, row_h, n, |ui, range| {
            for i in range {
                let hit = &self.runner.hits()[i];
                let selected = self.runner.selected_index() == Some(i);
                let texture = self.thumb_textures.get(&hit.object_id);
                if let Some(action) = views::result_row(ui, hit, texture, selected) {
                    actions.push((i, action));
                }
                if selected && scroll_target == Some(i) {
                    // Precise scroll for the rendered target row; the clamp
                    // above handles targets still outside the viewport.
                    ui.scroll_to_rect(
                        egui::Rect::from_min_size(
                            egui::pos2(
                                ui.min_rect().left(),
                                ui.min_rect().top() + i as f32 * row_h,
                            ),
                            egui::vec2(ui.available_width(), row_h),
                        ),
                        None,
                    );
                }
            }
        });
        for action in actions {
            match action {
                (i, views::RowAction::Select) => {
                    self.runner.select_index(i);
                }
                (i, views::RowAction::Open) => {
                    self.runner.select_index(i);
                    self.open_selected();
                }
            }
        }
    }

    fn results_area(&mut self, ui: &mut egui::Ui) {
        if self.runner.query().is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new("输入关键词开始搜索")
                        .size(13.0)
                        .color(ui.visuals().weak_text_color()),
                );
            });
            return;
        }
        if self.runner.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                let text = if self.query_in_flight() {
                    "正在搜索…"
                } else {
                    "没有匹配内容"
                };
                ui.label(
                    egui::RichText::new(text)
                        .size(13.0)
                        .color(ui.visuals().weak_text_color()),
                );
            });
            return;
        }
        let row_h = views::ROW_HEIGHT;
        self.visible_rows_budget = (ui.available_height() / row_h).ceil().max(1.0) as usize;
        self.results_rows(ui);
    }

    fn query_in_flight(&self) -> bool {
        self.pending
            .values()
            .any(|p| matches!(p, Pending::Search { .. }))
    }

    // ---------- render: launcher ----------

    fn render_launcher(&mut self, ui: &mut egui::Ui) {
        let settings = ui.style().clone();
        // v1.2 §7.1/§50.3: 零输入（及 FIRST BATCH 前）Launcher 只显示搜索框。
        let box_only = !self.launcher_has_tabs();
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&settings).inner_margin(egui::Margin::ZERO))
            .show(ui, |ui| {
                ui.add_space(launcher::PAD_TOP);
                self.search_bar(ui);
                if !box_only {
                    ui.add_space(launcher::BLOCK_GAP);
                    self.filter_chips(ui);
                    ui.add_space(launcher::BLOCK_GAP);
                    self.results_area(ui);
                    ui.add_space(launcher::BLOCK_GAP);
                    ui.horizontal(|ui| {
                        let mut hint =
                            "↑↓ 选择 · Enter 打开 · Ctrl+Enter 显示位置 · Space 预览 · 右键菜单 · Esc 隐藏"
                                .to_owned();
                        if ui.button("展开为 Full Search").clicked() {
                            self.set_workspace(Workspace::FullSearch);
                        }
                        if self.runner.frozen() && self.runner.phase() == RankState::Fused {
                            hint.push_str(" · 已锁定本轮排序");
                        }
                        views::hint_label(ui, &hint, true);
                    });
                }
                ui.add_space(launcher::PAD_BOTTOM);
                self.overlays(ui.ctx());
            });
    }

    // ---------- render: full search ----------

    fn render_full(&mut self, ui: &mut egui::Ui) {
        let settings = ui.style().clone();
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&settings).inner_margin(egui::Margin::same(12)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("←").on_hover_text("返回 Quick Search").clicked() {
                        self.set_workspace(Workspace::Launcher);
                    }
                    let edit = egui::TextEdit::singleline(&mut self.query_draft)
                        .hint_text("搜索电脑上的任何内容…")
                        .font(egui::FontId::proportional(15.0))
                        .desired_width(ui.available_width() - 40.0);
                    let resp = ui.add(edit);
                    let typed = resp.changed();
                    if self.focus_search {
                        resp.request_focus();
                        self.focus_search = false;
                    }
                    if self.pending_select_all {
                        select_all_text(ui.ctx(), resp.id, self.query_draft.chars().count());
                        self.pending_select_all = false;
                    }
                    if typed {
                        self.mark_search_dirty(false);
                    }
                });
                ui.add_space(6.0);
                self.filter_chips(ui);
                ui.separator();
                ui.columns(2, |cols| {
                    let ui = &mut cols[0];
                    ui.strong("结果");
                    ui.add_space(4.0);
                    if !self.runner.query().is_empty() && !self.runner.is_empty() {
                        self.visible_rows_budget =
                            (ui.available_height() / views::ROW_HEIGHT).ceil().max(1.0) as usize;
                        self.results_rows(ui);
                    } else {
                        ui.label("输入关键词开始搜索");
                    }
                    let ui = &mut cols[1];
                    self.preview_panel(ui);
                });
                self.overlays(ui.ctx());
            });
    }

    fn preview_panel(&mut self, ui: &mut egui::Ui) {
        ui.strong("预览");
        ui.add_space(4.0);
        let Some(item) = &self.preview_item else {
            ui.label(
                egui::RichText::new("选择一条结果查看预览")
                    .size(12.0)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        };
        ui.add_space(4.0);
        ui.label(egui::RichText::new(&item.name).strong().size(15.0));
        ui.label(
            egui::RichText::new(views::kind_badge(&item.kind, &item.path))
                .size(11.0)
                .color(ui.visuals().weak_text_color()),
        );
        ui.add_space(4.0);
        ui.label(egui::RichText::new(&item.path).size(12.0));
        if let Some(size) = item.size {
            ui.label(
                egui::RichText::new(format!("大小: {}", views::format_bytes(size))).size(12.0),
            );
        }
        if let Some(ms) = item.mtime_ms {
            ui.label(
                egui::RichText::new(format!("修改: {}", views::format_date_ms(ms))).size(12.0),
            );
        }
        ui.add_space(6.0);
        if let Some(texture) = &self.preview_texture {
            let available = ui.available_width().clamp(120.0, 420.0);
            ui.add(
                egui::Image::from_texture(texture)
                    .fit_to_exact_size(egui::vec2(available, available * 0.66)),
            );
        } else if self.preview_loading {
            ui.label(
                egui::RichText::new("加载预览…")
                    .size(12.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("打开").clicked() {
                self.open_selected();
            }
            if ui.button("显示位置").clicked() {
                self.reveal_selected();
            }
            if ui.button("复制路径").clicked() {
                self.copy_selected_path(ui.ctx());
            }
        });
    }

    // ---------- overlays ----------

    fn overlays(&mut self, ctx: &egui::Context) {
        if self.sources_open {
            self.render_sources(ctx);
        }
        if self.action_panel {
            self.render_action_panel(ctx);
        }
        if self.quick_look {
            self.render_quick_look(ctx);
        }
        if let Some(err) = self.error_line.clone() {
            egui::Window::new("注意")
                .id(egui::Id::new("error-banner"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -8.0))
                .show(ctx, |ui| {
                    ui.label(&err);
                    if ui.button("知道了").clicked() {
                        self.error_line = None;
                    }
                });
        }
    }

    fn render_sources(&mut self, ctx: &egui::Context) {
        let mut remove: Option<i64> = None;
        let mut toggle: Option<(i64, bool)> = None;
        let mut control: Option<IndexAction> = None;
        egui::Window::new("来源 / Sources")
            .id(egui::Id::new("sources"))
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 420.0])
            .show(ctx, |ui| {
                if let Some(st) = &self.index_status {
                    ui.label(format!(
                        "对象 {} · 内容 {} · 待处理 {} · 重型任务 {}",
                        st.object_docs, st.content_docs, st.pending_changes, st.heavy_pending
                    ));
                }
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(260.0)
                    .show(ui, |ui| {
                        if self.roots.is_empty() {
                            ui.label("还没有配置任何搜索位置");
                        }
                        for root in &self.roots {
                            ui.horizontal(|ui| {
                                let mut enabled = root.enabled;
                                if ui.checkbox(&mut enabled, "").changed()
                                    && enabled != root.enabled
                                {
                                    toggle = Some((root.id, enabled));
                                }
                                ui.vertical(|ui| {
                                    let title = if root.label.is_empty() {
                                        &root.path
                                    } else {
                                        &root.label
                                    };
                                    ui.label(egui::RichText::new(title).strong());
                                    ui.label(
                                        egui::RichText::new(&root.path)
                                            .size(11.0)
                                            .color(ui.visuals().weak_text_color()),
                                    );
                                });
                                if ui.small_button("移除").clicked() {
                                    remove = Some(root.id);
                                }
                            });
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("添加来源:");
                    let edit = egui::TextEdit::singleline(&mut self.add_root_input)
                        .hint_text("E:\\path\\to\\folder")
                        .desired_width(280.0);
                    let resp = ui.add(edit);
                    let submit = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("添加").clicked() || submit {
                        let root = self.add_root_input.trim().to_owned();
                        if !root.is_empty() {
                            let label = root.rsplit(['\\', '/']).next().unwrap_or("").to_owned();
                            self.send_aux(Pending::AddRoot, Request::AddRoot { root, label });
                            self.add_root_input.clear();
                        }
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("暂停索引").clicked() {
                        control = Some(IndexAction::Pause);
                    }
                    if ui.button("恢复索引").clicked() {
                        control = Some(IndexAction::Resume);
                    }
                    if ui
                        .button("全面重扫")
                        .on_hover_text("丢弃每文件状态并重跑完整提取管线（重量级）")
                        .clicked()
                    {
                        control = Some(IndexAction::RescanAll);
                    }
                });
                ui.add_space(4.0);
                views::hint_label(ui, "删除来源只移除索引，不删除原始文件", true);
            });
        if let Some(id) = remove {
            self.send_aux(Pending::RemoveRoot { id }, Request::RemoveRoot { id });
        }
        if let Some((id, enabled)) = toggle {
            self.send_aux(
                Pending::SetRoot { id, enabled },
                Request::SetRoot { id, enabled },
            );
        }
        if let Some(action) = control {
            self.send_aux(
                Pending::IndexControl { action },
                Request::IndexControl { action },
            );
        }
    }

    fn render_action_panel(&mut self, ctx: &egui::Context) {
        egui::Window::new("操作")
            .id(egui::Id::new("actions"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                if self.selected_hit().is_none() {
                    ui.label("先选择一条结果");
                } else {
                    if ui.button("打开").clicked() {
                        self.open_selected();
                        self.action_panel = false;
                    }
                    if ui.button("显示位置 (Explorer)").clicked() {
                        self.reveal_selected();
                        self.action_panel = false;
                    }
                    if ui.button("复制路径").clicked() {
                        self.copy_selected_path(ctx);
                        self.action_panel = false;
                    }
                }
                if ui.button("关闭").clicked() {
                    self.action_panel = false;
                }
            });
    }

    fn render_quick_look(&mut self, ctx: &egui::Context) {
        if self.preview_item.is_none() {
            // No metadata bound yet (e.g. Space pressed before pump settled).
            self.recompute_preview();
        }
        if let Some(item) = self.preview_item.clone() {
            self.render_quick_look_item(ctx, item);
        }
    }

    fn render_quick_look_item(&mut self, ctx: &egui::Context, item: PreviewItem) {
        egui::Window::new("Quick Look")
            .id(egui::Id::new("quicklook"))
            .collapsible(false)
            .resizable(false)
            .default_size([620.0, 460.0])
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(egui::RichText::new(&item.name).strong().size(15.0));
                ui.label(
                    egui::RichText::new(&item.path)
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(6.0);
                if let Some(texture) = &self.preview_texture {
                    let avail = ui.available_width().min(560.0);
                    ui.add(
                        egui::Image::from_texture(texture)
                            .fit_to_exact_size(egui::vec2(avail, 320.0)),
                    );
                } else if self.preview_loading {
                    ui.label("加载预览…");
                } else if filters::is_image_path(&item.path) {
                    ui.label("图片预览未就绪，请再次选择该结果");
                } else {
                    ui.label("该类型暂无富预览（v0.1 为基础元数据预览）");
                }
                ui.add_space(6.0);
                views::hint_label(ui, "Space / Esc 关闭", true);
            });
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // While hidden eframe skips the UI pass but still calls `logic`; if
        // we kept scheduling fixed-cadence repaints here the invisible window
        // would wake ~33-50x/s. Instead drain IPC/sys only, and rely on the
        // tray/hotkey bridges (which wake us via `request_repaint`) to resume.
        if self.is_hidden(ctx) {
            self.pump_sys();
            self.pump_ipc();
            return;
        }
        self.pump(ctx);
        if self.workspace == Workspace::Launcher {
            self.drive_launcher_geometry(ctx);
        }
        if self.query_in_flight() {
            ctx.request_repaint_after(Duration::from_millis(20));
        }
        if self.thumbs_busy() {
            ctx.request_repaint_after(THUMB_POLL);
        }
        if self.backend_down {
            ctx.request_repaint_after(RECONNECT_POLL);
            self.reconnect_probe();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Close-to-tray (§38D.5): X hides instead of quitting; the tray
        // Quit menu is the only real exit.
        if ui.input(|i| i.viewport().close_requested()) && !self.quit_requested {
            self.window_shown = false;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.handle_keys(ui);
        match self.workspace {
            Workspace::Launcher => self.render_launcher(ui),
            Workspace::FullSearch => self.render_full(ui),
        }
        self.maybe_dispatch_search();
        self.update_title();
    }
}
