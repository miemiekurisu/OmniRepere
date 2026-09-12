//! ps-gui: Phase 1 GUI (Batch 1G early milestone).
//!
//! GUI owns NO business authority (doc §30/§33): every operation goes
//! through the frozen IPC wire to the daemon; the UI is only a projection.
//! IPC runs on a dedicated worker thread — the UI thread never blocks.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::mpsc;

use eframe::egui;
use ps_ipc::{Request, Response, SearchHit};

fn main() -> anyhow::Result<()> {
    let config = ps_config::Config::load(None)?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Personal Search")
            .with_inner_size([860.0, 600.0]),
        ..Default::default()
    };
    let endpoint = config.ipc.endpoint_name;
    eframe::run_native(
        "personal-search-gui",
        options,
        Box::new(move |cc| {
            install_system_cjk_fonts(&cc.egui_ctx);
            Ok(Box::new(App::new(endpoint)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))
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
        fonts.families.entry(family).or_default().push("system-cjk".to_owned());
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
}

impl App {
    fn new(endpoint: String) -> Self {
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
        }
    }

    fn send(&mut self, request: Request) {
        let _ = self.ipc_tx.send((request, self.response_tx.clone()));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(std::time::Duration::from_millis(50));

        while let Ok(response) = self.response_rx.try_recv() {
            match response {
                Response::SearchFound { generation, hits } => {
                    self.hits = hits;
                    self.status_text = format!("generation {generation}: {} hits", self.hits.len());
                }
                Response::ScanDone { files, root } => {
                    self.status_text = format!("scan done: {files} files under {root}");
                }
                Response::NoteStored { id } => {
                    self.status_text = format!("note #{id} stored");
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
            egui::ScrollArea::vertical().show(ui, |ui| {
                for hit in &self.hits {
                    ui.monospace(format!("[{:.3}] {}  {}", hit.score, hit.kind, hit.name));
                    ui.monospace(format!("        {}", hit.path));
                }
            });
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
            });
        });
    }
}
