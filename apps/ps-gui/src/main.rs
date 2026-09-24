//! ps-gui: Phase 1 GUI (Batch 1G early milestone).
//!
//! GUI owns NO business authority (doc §30/§33): every operation goes
//! through the frozen IPC wire to the daemon; the UI is only a projection.
//! IPC runs on a dedicated worker thread — the UI thread never blocks.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod hotkey;
mod shell;
mod thumbs;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use eframe::egui;
use ps_ipc::{Request, Response, SearchHit};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};

fn main() -> anyhow::Result<()> {
    // Optional explicit config path (same fail-closed contract as the
    // daemons): `ps-gui [config.toml]`. Without it the default config is
    // used — the GUI carries no data authority either way.
    let config_path = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Some(path) = &config_path
        && !path.try_exists().unwrap_or(false)
    {
        anyhow::bail!("config file not found: {}", path.display());
    }
    let config = ps_config::Config::load(config_path.as_deref())?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Personal Search")
            .with_inner_size([860.0, 600.0]),
        ..Default::default()
    };
    let endpoint = config.ipc.endpoint_name;
    // Tray on the main thread (Windows Shell_NotificationIcon contract);
    // failure degrades to a plain window, never a crash-on-start.
    let tray_state = match build_tray() {
        Ok((tray, show_id, quit_id)) => Some((tray, show_id, quit_id)),
        Err(e) => {
            eprintln!("ps-gui: tray unavailable ({e}); running as plain window");
            None
        }
    };
    // Global hotkey (doc §7.4 Windows: RegisterHotKey fast path) summons
    // the window from any app. Bounded + coalescing (§36): a busy UI drops
    // redundant summons. Failure degrades to tray-only, never a crash.
    let (hotkey_tx, hotkey_rx) = mpsc::sync_channel(8);
    let hotkey_spec = hotkey::default_spec();
    let hotkey = match hotkey::GlobalHotkey::register(hotkey_spec, hotkey_tx) {
        Ok(hotkey) => {
            eprintln!("ps-gui: global hotkey {hotkey_spec} active");
            Some(hotkey)
        }
        Err(err) => {
            eprintln!("ps-gui: hotkey unavailable ({err}); tray still summons");
            None
        }
    };

    eframe::run_native(
        "personal-search-gui",
        options,
        Box::new(move |cc| {
            install_system_cjk_fonts(&cc.egui_ctx);
            let egui_ctx = cc.egui_ctx.clone();
            // Unused sentinels keep types uniform when the tray is absent.
            let (tray, show_id, quit_id) = tray_state.map_or(
                (None, MenuId::from("noop-show"), MenuId::from("noop-quit")),
                |(t, s, q)| (Some(t), s, q),
            );
            Ok(Box::new(App::new(
                endpoint, egui_ctx, tray, show_id, quit_id, hotkey_rx, hotkey,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))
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
            // White ring at mid radius reads as a "lens" at tray size.
            let ring = (r - 8.5).abs() < 1.4;
            let px = if ring { [255, 255, 255, 235] } else { rgba8 };
            rgba.extend_from_slice(&px);
        }
    }
    rgba
}

/// egui's bundled fonts have no CJK glyphs; UI text must render the user
/// language, so load one system font that does. Per-OS candidates, first
/// match wins; missing fonts degrade to the bundled set (ASCII-only UI).
fn install_system_cjk_fonts(ctx: &egui::Context) {
    let candidates: &[&str] = &[
        // Windows: Microsoft YaHei (Vista+), SimSun fallback.
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        // macOS: PingFang ships with the OS.
        "/System/Library/Fonts/PingFang.ttc",
        // Linux: distro-dependent; several common locations.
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
    // Appended, not prepended: latin glyphs stay on the bundled font, CJK
    // falls through to the system font (egui walks the list per glyph).
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("system-cjk".to_owned());
    }
    ctx.set_fonts(fonts);
}

type IpcJob = (Request, mpsc::Sender<Response>);

fn spawn_ipc_worker(endpoint: String, rx: mpsc::Receiver<IpcJob>) {
    std::thread::spawn(move || {
        for (request, reply) in rx {
            // at most: one live attempt + one fresh-reconnect attempt
            let mut response: Option<Response> = None;
            for attempt in 0..2 {
                let connect = ps_ipc::Connection::connect(&endpoint);
                let mut conn = match connect {
                    Ok(conn) if attempt == 0 => {
                        // try to reuse a path that may still be connected
                        conn
                    }
                    Ok(conn) => conn,
                    Err(e) => {
                        response = Some(Response::Error {
                            message: format!("daemon offline: {e}"),
                        });
                        break;
                    }
                };
                match conn.request(request.clone()) {
                    Ok(resp) => {
                        response = Some(resp);
                        break;
                    }
                    Err(e) => {
                        // fall through to one reconnect attempt, then surface
                        response = Some(Response::Error {
                            message: format!("ipc error: {e}"),
                        });
                    }
                }
            }
            if let Some(resp) = response {
                let _ = reply.send(resp);
            }
        }
    });
}

struct App {
    query: String,
    top_k: usize,
    note_title: String,
    note_body: String,
    scan_root: String,
    status_text: String,
    hits: Vec<SearchHit>,
    response_tx: mpsc::Sender<Response>,
    response_rx: mpsc::Receiver<Response>,
    ipc_tx: mpsc::Sender<IpcJob>,
    // Tray residency (§38D.5 Fast-Launcher groundwork): close hides, the
    // tray finds the window again, Quit is the only real exit.
    egui_ctx: egui::Context,
    /// Ownership only: dropping `TrayIcon` removes the shell icon. There
    /// is intentionally no other read on this side of the boundary.
    #[allow(dead_code)]
    tray: Option<TrayIcon>,
    tray_show_id: MenuId,
    tray_quit_id: MenuId,
    /// Global hotkey kept alive exactly as long as the App.
    _hotkey: Option<hotkey::GlobalHotkey>,
    /// Hotkey press notifications; polled every frame (non-blocking).
    hotkey_rx: mpsc::Receiver<()>,
    quit_requested: bool,
    thumbs: Option<thumbs::ThumbService>,
    thumb_textures: HashMap<u64, egui::TextureHandle>,
    thumb_done: HashSet<u64>,
}

impl App {
    fn new(
        endpoint: String,
        egui_ctx: egui::Context,
        tray: Option<TrayIcon>,
        tray_show_id: MenuId,
        tray_quit_id: MenuId,
        hotkey_rx: mpsc::Receiver<()>,
        hotkey: Option<hotkey::GlobalHotkey>,
    ) -> Self {
        let (response_tx, response_rx) = mpsc::channel();
        let (ipc_tx, ipc_rx) = mpsc::channel();
        spawn_ipc_worker(endpoint, ipc_rx);
        Self {
            query: String::new(),
            top_k: 50,
            note_title: String::new(),
            note_body: String::new(),
            scan_root: String::new(),
            status_text: "not connected yet — press Ping".into(),
            hits: Vec::new(),
            response_tx,
            response_rx,
            ipc_tx,
            egui_ctx,
            tray,
            tray_show_id,
            tray_quit_id,
            _hotkey: hotkey,
            hotkey_rx,
            quit_requested: false,
            thumbs: match thumbs::ThumbService::start() {
                Ok(service) => Some(service),
                Err(err) => {
                    eprintln!("ps-gui: thumbnails unavailable ({err}); text-only rows");
                    None
                }
            },
            thumb_textures: HashMap::new(),
            thumb_done: HashSet::new(),
        }
    }

    fn send(&mut self, request: Request) {
        let _ = self.ipc_tx.send((request, self.response_tx.clone()));
    }

    fn show_window(&self) {
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(true));
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    /// Non-blocking tray pumps; runs every frame so hidden-window events
    /// still land (frames continue via request_repaint_after).
    fn poll_tray(&mut self) {
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.tray_show_id {
                self.show_window();
            } else if ev.id == self.tray_quit_id {
                self.quit_requested = true;
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if matches!(
                ev,
                TrayIconEvent::Click {
                    button: tray_icon::MouseButton::Left,
                    button_state: tray_icon::MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick { .. }
            ) {
                self.show_window();
            }
        }
    }
    /// Non-blocking hotkey pump: a global-hotkey press summons the window.
    fn poll_hotkey(&mut self) {
        while self.hotkey_rx.try_recv().is_ok() {
            self.show_window();
        }
    }

    /// Reveal a search hit in the OS file manager (Windows: Explorer).
    fn reveal(&mut self, path: String) {
        match shell::resolve(Path::new(&path)) {
            Ok(spec) => match shell::reveal(&spec) {
                Ok(()) => {
                    self.status_text = format!("revealed: {}", spec.select.display());
                }
                Err(err) => {
                    self.status_text = format!("reveal failed: {err}");
                }
            },
            Err(err) => {
                self.status_text = format!("reveal: {err}");
            }
        }
    }

    /// Drains completed thumbnails into GPU textures, then requests thumbs
    /// for current hits that have none yet. Bounded: one request per hit id,
    /// deduped in service, textures pruned below.
    fn sync_thumbs(&mut self) {
        if let Some(service) = &mut self.thumbs {
            for result in service.poll() {
                if result.failed
                    || result.width == 0
                    || result.height == 0
                    || result.rgba.is_empty()
                {
                    self.thumb_done.insert(result.id);
                    continue;
                }
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [result.width as usize, result.height as usize],
                    &result.rgba,
                );
                let texture = self.egui_ctx.load_texture(
                    format!("ps-thumb-{}", result.id),
                    image,
                    egui::TextureOptions::LINEAR,
                );
                self.thumb_textures.insert(result.id, texture);
            }
            // Request thumbs for hits that have neither texture nor terminal fail.
            let mut requests: Vec<(u64, PathBuf, thumbs::ThumbKind, u32)> =
                Vec::with_capacity(self.hits.len());
            for hit in &self.hits {
                if self.thumb_textures.contains_key(&hit.object_id)
                    || self.thumb_done.contains(&hit.object_id)
                {
                    continue;
                }
                let path = PathBuf::from(&hit.path);
                let kind = thumbs::ThumbKind::for_path(&path);
                let side = match kind {
                    thumbs::ThumbKind::Thumbnail => thumbs::DEFAULT_THUMB_SIZE,
                    thumbs::ThumbKind::Icon => thumbs::DEFAULT_ICON_SIZE,
                };
                requests.push((hit.object_id, path, kind, side));
            }
            for (id, path, kind, side) in requests {
                // in_flight dedup: never re-queue an id the service is still
                // processing across frames.
                if !service.in_flight(id) {
                    let _ = service.request(thumbs::ThumbRequest {
                        id,
                        path,
                        kind,
                        side,
                    });
                }
            }
        }
    }

    /// Prunes thumb assets not present in the current hit set (bounded by
    /// top_k). Called when a fresh result set replaces the hits.
    fn prune_thumbs(&mut self) {
        let keep: HashSet<u64> = self.hits.iter().map(|h| h.object_id).collect();
        self.thumb_textures.retain(|id, _| keep.contains(id));
        self.thumb_done.retain(|id| keep.contains(id));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        self.poll_tray();
        self.poll_hotkey();

        // Close-to-tray (§38D.5): intercept the X button every frame —
        // the window hides, the process stays resident with its tray
        // glyph as the visible "alive" indicator; the tray Quit menu is
        // the only real exit.
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.quit_requested {
                // fall through: the close completes, the app exits
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }

        while let Ok(response) = self.response_rx.try_recv() {
            match response {
                Response::SearchFound { generation, hits } => {
                    self.hits = hits;
                    self.prune_thumbs();
                    self.sync_thumbs();
                    self.status_text = format!("generation {generation}: {} hits", self.hits.len());
                }
                Response::ScanDone { files, root } => {
                    self.status_text = format!("scan done: {files} files under {root}");
                }
                Response::NoteStored { id } => {
                    self.status_text = format!("note #{id} stored");
                }
                Response::ContentGroupList { .. } => {
                    // No content-group UI yet (GUI backlog); acknowledge so
                    // a forwarded reply never panics the response pump.
                    self.status_text = "content groups listed".to_owned();
                }
                Response::Error { message } => {
                    self.status_text = format!("error: {message}");
                }
                Response::Pong { server_version, .. } => {
                    self.status_text = format!("daemon version {server_version}");
                }
                Response::Status {
                    server_version,
                    uptime_ms,
                } => {
                    self.status_text = format!("{server_version} up {uptime_ms} ms");
                }
                Response::Bye => {
                    self.status_text = "daemon stopping…".into();
                }
                Response::Ack { message } => {
                    self.status_text = format!("ack: {message}");
                }
                Response::RootList { roots } => {
                    self.status_text = format!("{} roots configured", roots.len());
                }
                Response::IndexInfo { status } => {
                    self.status_text = format!(
                        "index: {} object docs, {} content docs, paused={}",
                        status.object_docs, status.content_docs, status.paused
                    );
                }
                // GUI never requests duplicates; workers ignore the answer
                Response::DuplicateList { .. } => {}
                Response::SimilarList { .. } => {}
                Response::PhotoSimilarList { .. } => {}
                Response::PhotoDupesList { .. } => {}
                Response::VideoSimilarList { .. } => {}
                // GUI asks plain Search (single terminal frame); the
                // streaming wire variant (ADR-IPC-WIRE-002) has no GUI
                // surface yet — accept and ignore to stay exhaustive.
                Response::StreamBatch { .. } => {}
                Response::PreviewPath { .. } => {}
                Response::PhotoMetadataList { .. } => {}
                Response::CapabilitiesList { .. } => {}
                Response::SearchPageFound { .. } => {}
                // Batch 4C-v1 directory rows have no GUI surface yet (the
                // CLI is the current consumer) — accept and ignore to stay
                // exhaustive.
                Response::HierarchyDirList { .. } => {}
            }
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Personal Search Engine");
            ui.horizontal(|ui| {
                if ui.button("Ping").clicked() {
                    self.send(Request::Ping {
                        client_version: "gui".into(),
                    });
                }
                if ui.button("Status").clicked() {
                    self.send(Request::Status);
                }
                ui.label(&self.status_text);
            });
            ui.separator();
            ui.heading("Search");
            ui.horizontal(|ui| {
                ui.add_sized(
                    [ui.available_width() - 120.0, 24.0],
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("query (CJK/prefix/phrase ok)"),
                );
                let submit =
                    ui.button("Search").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
                if submit && !self.query.is_empty() {
                    let query = self.query.clone();
                    let top_k = self.top_k;
                    self.send(Request::Search { query, top_k });
                }
            });
            ui.add(egui::Slider::new(&mut self.top_k, 1..=200).text("top_k"));
            ui.separator();
            let mut reveal_request: Option<String> = None;
            egui::ScrollArea::vertical().show(ui, |ui| {
                for hit in &self.hits {
                    ui.horizontal(|ui| {
                        // File icon / thumbnail (doc §74); placeholder box
                        // while pending or missing. 20px keeps rows compact.
                        match self.thumb_textures.get(&hit.object_id) {
                            Some(texture) => {
                                ui.add(egui::Image::from_texture(texture).max_size(egui::vec2(20.0, 20.0)));
                            }
                            None => {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(20.0, 20.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(3),
                                    egui::Color32::from_gray(if self.thumb_done.contains(&hit.object_id) { 60 } else { 90 }),
                                );
                            }
                        }
                        ui.monospace(format!("[{:.3}] {}  {}", hit.score, hit.kind, hit.name));
                        if ui.small_button("Reveal").clicked() {
                            reveal_request = Some(hit.path.clone());
                        }
                    });
                    ui.monospace(format!("        {}", hit.path));
                }
            });
            if let Some(path) = reveal_request {
                self.reveal(path);
            }
            ui.separator();
            ui.heading("Add Note");
            ui.add_sized(
                [400.0, 20.0],
                egui::TextEdit::singleline(&mut self.note_title),
            );
            egui::TextEdit::multiline(&mut self.note_body)
                .desired_rows(3)
                .desired_width(560.0)
                .show(ui);
            if ui.button("Add Note").clicked() && !self.note_title.is_empty() {
                let title = self.note_title.clone();
                let body = self.note_body.clone();
                self.send(Request::PutNote { title, body });
            }
            ui.separator();
            ui.heading("Scan Directory");
            ui.horizontal(|ui| {
                let editor =
                    egui::TextEdit::singleline(&mut self.scan_root).hint_text("D:/path/to/scan");
                if ui.add_sized([400.0, 20.0], editor).lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                {
                    let root = self.scan_root.clone();
                    if !root.is_empty() {
                        self.send(Request::ScanRoot { root });
                    }
                }
                if ui.button("Scan").clicked() {
                    let root = self.scan_root.clone();
                    if !root.is_empty() {
                        self.send(Request::ScanRoot { root });
                    }
                }
                if ui
                    .button("Rescan all (re-extract)")
                    .on_hover_text("Drop cached per-file state and re-run the full extraction pipeline on every root (test lever).")
                    .clicked()
                {
                    self.send(Request::IndexControl {
                        action: ps_ipc::IndexAction::RescanAll,
                    });
                }
            });
        });
    }
}
