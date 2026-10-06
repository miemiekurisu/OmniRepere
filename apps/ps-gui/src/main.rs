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

mod action_panel;
mod active;
mod autostart;
mod diagnostics;
mod dupgate;
mod eframe;
mod file_buffer;
use ps_fs::Exclusions;
mod filters;
mod hotkey;
mod i18n;
mod ipc;
mod launcher;
mod logs;
mod menu;
/// Windows-only GDI presentation path (FRAMEWORK_NOTES.md #26).
#[cfg(windows)]
mod painter;
mod picker;
mod preview;
mod query;
mod query_builder;
mod raster;
mod recent;
mod saved;
mod search_sessions;
mod settings;
mod settings_panel;
mod shell;
mod shell_ops;
mod shellmenu;
mod snippets;
mod sortmeta;
mod templates;
mod theme;
mod thumbs;
mod timeline;
mod views;
mod window_state;

#[cfg(test)]
mod scratch;

#[cfg(windows)]
mod winapi;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use ps_ipc::{IndexAction, IndexStatus, Request, Response, RootInfo};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};

use query::{QueryRunner, RankState};

/// Minimum gap between search dispatches (bounded coalescing, AGENTS.md §36;
/// the authority doc wants lexical "as soon as the query changes", a single
/// frame of coalescing keeps the IPC bounded without visible latency).
/// Deadline for the bounded coalescing window. A window that is still open keeps
/// its own deadline - pushing it back on every keystroke would starve the query
/// for as long as the user keeps typing - while an expired or absent one starts
/// a fresh user-configured budget. A zero budget dispatches every dirty mark.
fn coalesce_deadline(now: Instant, current: Option<Instant>, coalesce_ms: u64) -> Instant {
    match current {
        Some(until) if until > now => until,
        _ => now + Duration::from_millis(coalesce_ms),
    }
}

/// Thumb result polling cadence while thumbs are outstanding.
const THUMB_POLL: Duration = Duration::from_millis(30);
use file_buffer::{FileBuffer, FileBufferChange, FileBufferStore, FileBufferTagError};

use search_sessions::{SearchSessionStore, SearchSessions, SimilarPivot};
/// Fallback drain tick for an in-flight search. The workers wake the App with
/// every answer, so this timer only covers a wake that never arrived and is
/// deliberately slow: a poll quantum must never be what makes latency.
const IPC_SAFETY_POLL: Duration = Duration::from_millis(150);
/// Reconnect probe cadence while the daemon is unreachable.
const RECONNECT_POLL: Duration = Duration::from_millis(1500);
/// Polling cadence while a native folder picker owns the interaction (SS26).
const PICK_POLL: Duration = Duration::from_millis(200);
/// Low-frequency refresh cadence while Settings is open; reactive repaints
/// stay event-driven and only this monitoring path wakes the UI on a timer.
const SETTINGS_STATUS_REFRESH: Duration = Duration::from_millis(5000);
const SETTINGS_STATUS_REFRESH_MS: u64 = SETTINGS_STATUS_REFRESH.as_millis() as u64;
/// Caption shared by the two SS26 folder-picker buttons.
const PICK_BUTTON: &str = "\u{9009}\u{62e9}\u{76ee}\u{5f55}\u{2026}";
/// Shown where the picker lives on a platform without a native dialog (SS80).
const PICK_UNSUPPORTED_HINT: &str = "\u{672c}\u{5730}\u{65e0}\u{539f}\u{751f}\u{9009}\u{62e9}\u{5668}\u{ff0c}\u{8bf7}\u{8f93}\u{5165}\u{8def}\u{5f84}";
/// Hard cap for in-flight IPC jobs (bounded queues).
const MAX_IN_FLIGHT: usize = 64;
/// Find-Similar answer budget (doc §63): a bounded list the daemon can scan
/// for cheaply; the engine clamps its own side to 10_000 anyway.
const SIMILAR_TOP_K: usize = 200;
/// Gallery cell width in logical dp (doc §23.2: fixed rules grid).
const GALLERY_CELL_W: f32 = 176.0;
/// Gallery cell image-area height.
const GALLERY_IMG_H: f32 = 116.0;
/// Gallery cell text-area height (name + kind badge).
const GALLERY_TEXT_H: f32 = 42.0;
/// Gap between gallery cells.
const GALLERY_GAP: f32 = 8.0;
/// Maximum gallery columns (wider windows keep large, readable cells).
const GALLERY_MAX_COLS: usize = 6;
/// Preview thumbnail side in logical px (doc §18.4). Unlike the old
/// high-bit id namespace (which collided with real object ids ≥ 2^63), the
/// GUI routes preview vs row results by this side field on `ThumbResult`.
const PREVIEW_SIDE: u32 = 256;
const FULL_SIZE: [f32; 2] = [1180.0, 760.0];

/// Stable display labels for the five §28 onboarding presets, in the same
/// order as [`onboarding_preset_paths`]. Windows takes them from the shell
/// folder enum so label and path always stay paired.
fn onboarding_preset_labels() -> [&'static str; 5] {
    #[cfg(windows)]
    {
        use winapi::KnownFolder::*;
        [
            Documents.label(),
            Desktop.label(),
            Downloads.label(),
            Pictures.label(),
            Videos.label(),
        ]
    }
    #[cfg(not(windows))]
    {
        ["文档", "桌面", "下载", "图片", "视频"]
    }
}

/// Resolves the five §28 onboarding presets in display order. Windows asks
/// the shell for the real known folders (`SHGetKnownFolderPath`, so
/// redirected/OneDrive folders come back exactly as the OS reports them);
/// other platforms fall back to the well-known `$HOME` subfolders so the
/// onboarding still offers something concrete there. Resolution happens once
/// at startup, never per frame.
fn onboarding_preset_paths() -> [Option<PathBuf>; 5] {
    #[cfg(windows)]
    {
        use winapi::KnownFolder;
        // Known-folder resolution does not verify the directory (it must not
        // create one either), so a folder the user moved or removed still
        // resolves. Onboarding only ever offers directories that exist.
        let resolve = |folder: KnownFolder| folder.path().filter(|path| path.is_dir());
        [
            resolve(KnownFolder::Documents),
            resolve(KnownFolder::Desktop),
            resolve(KnownFolder::Downloads),
            resolve(KnownFolder::Pictures),
            resolve(KnownFolder::Videos),
        ]
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let dirs = ["Documents", "Desktop", "Downloads", "Pictures", "Videos"];
        std::array::from_fn(|i| {
            home.as_ref()
                .map(|home| home.join(dirs[i]))
                .filter(|path| path.is_dir())
        })
    }
}

/// Doc SS34: why the Launcher result area is empty, sampled once per paint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct EmptyStateContext {
    backend_down: bool,
    in_flight: bool,
    offline_roots: usize,
    paused: bool,
    warming: bool,
}

/// Doc SS34: an empty result area names the real reason instead of looking
/// like a broken search. Ordered by diagnostic value: a restarting backend
/// explains every empty list, then a source that is currently unreachable,
/// then an index that has not finished warming. Only after all of those may
/// the Launcher say "no match", and it never blames the user or the query.
#[must_use]
fn empty_state_text(ctx: EmptyStateContext) -> &'static str {
    if ctx.backend_down {
        "搜索后端正在重启，请稍候"
    } else if ctx.in_flight {
        "正在搜索…"
    } else if ctx.offline_roots > 0 {
        "来源当前不可用，结果可能不完整"
    } else if ctx.paused {
        "索引已暂停，结果可能不完整"
    } else if ctx.warming {
        "索引仍在完善，结果可能不完整"
    } else {
        "没有匹配内容"
    }
}

/// Samples the SS34 context from the last IndexStatus reply. Absent status
/// (daemon not answering yet) is not the same as a healthy idle index: the
/// caller still says "no match" only once a status has actually been seen,
/// because `warming` stays false and the search itself just settled.
#[must_use]
fn empty_state_context_for(
    backend_down: bool,
    in_flight: bool,
    status: Option<&IndexStatus>,
) -> EmptyStateContext {
    let Some(status) = status else {
        return EmptyStateContext {
            backend_down,
            in_flight,
            ..EmptyStateContext::default()
        };
    };
    EmptyStateContext {
        backend_down,
        in_flight,
        offline_roots: status.roots.iter().filter(|root| root.offline).count(),
        paused: status.paused,
        warming: !status.paused && (status.pending_changes > 0 || status.heavy_pending > 0),
    }
}

fn main() -> anyhow::Result<()> {
    // Harness-only first measurement: private bytes before eframe can create a
    // window or a GL context, so scenario X can tell the renderer floor apart
    // from memory the GUI itself allocated.
    #[cfg(windows)]
    winapi::record_pre_init_private();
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
    // GUI preferences (§29) live in the same data dir the daemons own. A
    // damaged file degrades to defaults plus a warning; it must never stop
    // the GUI from starting (AGENTS.md §30).
    let data_dir = config.data.data_dir.clone();
    if let Err(err) = logs::init(&data_dir) {
        eprintln!("ps-gui: file logging unavailable: {err}");
    }
    let (gui_settings, settings_warning) = settings::GuiSettings::load(&data_dir);
    views::set_density(gui_settings.ui_density);
    #[cfg(windows)]
    winapi::set_pinned_launcher_key(match &gui_settings.launcher {
        settings::LauncherPlacement::Screen(key) => Some(key),
        settings::LauncherPlacement::FollowPointer => None,
    });
    if let Some(warning) = &settings_warning {
        eprintln!("ps-gui: settings degraded to defaults: {warning}");
    }
    // A valid PS_GUI_HOTKEY wins over the saved chord: a machine where the
    // default belongs to another program stays testable without rewriting the
    // user settings file (hotkey::effective_spec owns the precedence).
    let hotkey_spec = hotkey::effective_spec(
        std::env::var(hotkey::ENV_HOTKEY).ok().as_deref(),
        &gui_settings.hotkey,
    );
    let options = eframe::NativeOptions {
        // Launcher is a borderless rounded search-box window (v1.2 §6.1:
        // no traditional title bar). Creation-time decorations(false) so the
        // first frame is already undecorated; Full Search re-arms them.
        // Always-on-top is a launcher property (SS: the floating box stays in
        // front of the program that summoned it); Full Search lowers it.
        viewport: egui::ViewportBuilder::default()
            .with_decorations(false)
            .with_always_on_top()
            .with_resizable(false)
            .with_title("Personal Search")
            .with_inner_size(egui::vec2(
                launcher::LAUNCHER_W,
                launcher::clamp_height(launcher::target_height(false, 0)),
            )),
    };

    // Tray on the main thread (Windows Shell_NotificationIcon contract);
    // failure degrades to a plain window, never a crash-on-start.
    let tray_state = match build_tray() {
        Ok((tray, menu_items)) => {
            if let Err(err) = tray.set_visible(gui_settings.tray_enabled) {
                eprintln!("ps-gui: tray visibility unavailable ({err})");
                None
            } else {
                Some((tray, menu_items))
            }
        }
        Err(e) => {
            eprintln!("ps-gui: tray unavailable ({e}); running as plain window");
            None
        }
    };

    // Global hotkey (§7.4 Windows: RegisterHotKey fast path). Bounded +
    // coalescing: a busy UI drops redundant summon notifications. The extra
    // sender is what §85 re-registration hands to the new hotkey.
    let (hotkey_tx, hotkey_rx) = mpsc::sync_channel(8);
    let hotkey_reregister = hotkey_tx.clone();
    let hotkey = match hotkey::GlobalHotkey::register(hotkey_spec, hotkey_tx) {
        Ok(hotkey) => {
            eprintln!("ps-gui: global hotkey {} active", hotkey_spec.display());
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
            // The floating search box must never be OS-draggable (SS: the
            // launcher is placed by the app, not moved by hand). The subclass
            // lives on the root viewport and is armed per-workspace.
            #[cfg(windows)]
            {
                use raw_window_handle::HasWindowHandle as _;
                if let Ok(handle) = cc.window_handle()
                    && let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw()
                {
                    winapi::install_launcher_no_drag(win32.hwnd.get());
                    winapi::apply_launcher_window_shape(win32.hwnd.get());
                }
            }
            let (tray, menu_items) =
                tray_state.map_or((None, Vec::new()), |(t, items)| (Some(t), items));
            Ok(Box::new(App::new(
                endpoint,
                cc.egui_ctx.clone(),
                tray,
                menu_items,
                hotkey_rx,
                hotkey,
                hotkey_reregister,
                gui_settings,
                data_dir.clone(),
                saved::SavedStore::load(&data_dir).0,
                recent::RecentStore::load(&data_dir).0,
                snippets::SnippetStore::load(&data_dir).0,
                templates::TemplateStore::load(&data_dir).0,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe: {e}"))
}

/// Event-driven system notifications forwarded to the App. Each bridge is a
/// BLOCKING receiver thread that only wakes eframe when something happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemEvent {
    /// Summon Quick Search (tray 搜索).
    Show,
    /// Toggle Quick Search visibility (global hotkey).
    HotkeyToggle,
    /// Open the Full Search workspace (§84 打开完整搜索).
    OpenFull,
    /// Open the Settings window (§29 设置).
    Settings,
    /// Pause or resume indexing (§84 暂停索引).
    ToggleIndexPause,
    /// Quit the GUI only; the daemons keep running (§84).
    Quit,
    /// Left click on the tray icon toggles Quick Search (§84).
    TrayToggle,
}

/// §84 tray menu: exactly 搜索 / 打开完整搜索 / 设置 / ─── / 暂停索引 / ─── /
/// 退出 OmniRepere GUI. Returns the menu ids routed to their SystemEvent so
/// the bridge thread stays a pure translator.
fn build_tray() -> anyhow::Result<(TrayIcon, Vec<(MenuId, SystemEvent)>)> {
    let menu = Menu::new();
    let search_item = MenuItem::new("搜索", true, None);
    let full_item = MenuItem::new("打开完整搜索", true, None);
    let settings_item = MenuItem::new("设置", true, None);
    let pause_item = MenuItem::new("暂停索引", true, None);
    let quit_item = MenuItem::new("退出 OmniRepere GUI", true, None);
    menu.append_items(&[
        &search_item,
        &full_item,
        &settings_item,
        &PredefinedMenuItem::separator(),
        &pause_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
    ])
    .map_err(|e| anyhow::anyhow!("tray menu: {e}"))?;
    let icon = tray_icon::Icon::from_rgba(tray_icon_rgba(32), 32, 32)
        .map_err(|e| anyhow::anyhow!("tray icon: {e}"))?;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Personal Search")
        .with_icon(icon)
        .build()
        .map_err(|e| anyhow::anyhow!("tray build: {e}"))?;
    let routed = vec![
        (search_item.id().clone(), SystemEvent::Show),
        (full_item.id().clone(), SystemEvent::OpenFull),
        (settings_item.id().clone(), SystemEvent::Settings),
        (pause_item.id().clone(), SystemEvent::ToggleIndexPause),
        (quit_item.id().clone(), SystemEvent::Quit),
    ];
    Ok((tray, routed))
}

/// HWND of our own top-level window as a plain `isize`, handed to the native
/// shell menu so it can return foreground focus after tracking (§82). `0`
/// means "no restore target" and is always safe.
#[cfg(windows)]
fn own_foreground_hwnd() -> isize {
    winapi::own_hwnd_isize()
}

/// Non-Windows has no `IContextMenu` adapter (§82), so nothing asks for this.
#[cfg(not(windows))]
fn own_foreground_hwnd() -> isize {
    0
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

/// Corner radius used by Full Search's embedded input. The floating launcher
/// field itself is a full-bleed row in Launcher mode, so neither the dark nor
/// light theme exposes the CentralPanel background. Full Search keeps a small
/// inset field.
const SEARCH_BOX_RADIUS: u8 = 8;
const SEARCH_QUERY_FONT_SIZE: f32 = 23.0;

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OverlayPanel {
    MetaFilter,
    QueryBuilder,
    Sources,
    Collections,
    Schedules,
}

impl OverlayPanel {
    fn title(self) -> &'static str {
        match self {
            Self::MetaFilter => "更多筛选",
            Self::QueryBuilder => "高级查询 Builder",
            Self::Sources => "来源",
            Self::Collections => "收藏",
            Self::Schedules => "日程",
        }
    }

    fn drawer_id(self) -> &'static str {
        match self {
            Self::MetaFilter => "meta-filter-drawer",
            Self::QueryBuilder => "query-builder-drawer",
            Self::Sources => "sources-drawer",
            Self::Collections => "collections-drawer",
            Self::Schedules => "schedules-drawer",
        }
    }

    fn viewport_id(self) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(egui::Id::new(self.drawer_id()))
    }

    fn size(self) -> egui::Vec2 {
        match self {
            Self::MetaFilter => egui::vec2(360.0, 520.0),
            Self::QueryBuilder => egui::vec2(430.0, 580.0),
            Self::Sources | Self::Collections | Self::Schedules => egui::vec2(430.0, 580.0),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct ViewportRuntime {
    position: Option<egui::Vec2>,
}

#[derive(Clone)]
struct DrawerWindow {
    panel: OverlayPanel,
    runtime: Arc<ViewportRuntimeSlot>,
}

#[derive(Default)]
struct ViewportRuntimeSlot {
    close_requested: AtomicBool,
    runtime: Mutex<ViewportRuntime>,
}

impl DrawerWindow {
    fn show<F>(self, ctx: &egui::Context, mut contents: F) -> bool
    where
        F: FnMut(&mut egui::Ui),
    {
        let id = self.panel.viewport_id();
        let position = self
            .runtime
            .runtime
            .lock()
            .map(|runtime| runtime.position)
            .unwrap_or_default();
        let mut builder = egui::ViewportBuilder::default()
            .with_title(self.panel.title())
            .with_inner_size([self.panel.size().x, self.panel.size().y])
            .with_resizable(true)
            .with_decorations(true);
        if let Some(position) = position {
            builder = builder.with_position([position.x, position.y]);
        }
        let runtime = self.runtime.clone();
        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            let outer_rect = ui.input(|input| input.viewport().outer_rect);
            if let Some(rect) = outer_rect
                && let Ok(mut runtime) = runtime.runtime.lock()
            {
                runtime.position = Some(rect.min.to_vec2());
            }
            if ui.input(|input| input.viewport().close_requested()) {
                runtime.close_requested.store(true, Ordering::Relaxed);
                return;
            }
            contents(ui);
        });
        self.runtime.close_requested.swap(false, Ordering::Relaxed)
    }
}

impl App {
    fn set_overlay(&mut self, panel: OverlayPanel) {
        let opening = self.overlay_panel != Some(panel);
        if opening {
            self.overlay_panel = Some(panel);
            self.overlay_position = self.default_overlay_position();
            let runtime = Arc::new(ViewportRuntimeSlot::default());
            if let Ok(mut slot) = runtime.runtime.lock() {
                slot.position = self.overlay_position.map(egui::Pos2::to_vec2);
            }
            self.overlay_runtime = Some(runtime);
            match panel {
                OverlayPanel::Sources => self.refresh_network(),
                OverlayPanel::Collections => self.refresh_collections(),
                OverlayPanel::Schedules => self.refresh_schedules(),
                OverlayPanel::MetaFilter | OverlayPanel::QueryBuilder => {}
            }
        } else {
            self.overlay_panel = None;
            self.overlay_runtime = None;
        }
        self.egui_ctx.request_repaint();
    }

    fn close_overlay(&mut self) {
        if self.overlay_panel.take().is_some() {
            self.overlay_runtime = None;
            self.egui_ctx.request_repaint();
        }
    }

    fn close_overlay_if_os_requested(&mut self) {
        if let Some(runtime) = &self.overlay_runtime
            && runtime.close_requested.swap(false, Ordering::Relaxed)
        {
            self.overlay_panel = None;
            self.overlay_runtime = None;
            self.egui_ctx.request_repaint();
        }
    }

    fn overlay_is_open(&self, panel: OverlayPanel) -> bool {
        self.overlay_panel == Some(panel)
    }

    fn default_overlay_position(&self) -> Option<egui::Pos2> {
        self.egui_ctx.input(|input| {
            input
                .viewport()
                .outer_rect
                .map(|rect| egui::pos2(rect.right() + 8.0, rect.top()))
                .or(self.launcher_pos)
        })
    }

    fn drawer_window(
        &mut self,
        _ui: &mut egui::Ui,
        panel: OverlayPanel,
        _width: f32,
        _height: f32,
    ) -> DrawerWindow {
        if self.overlay_runtime.is_none() {
            let runtime = Arc::new(ViewportRuntimeSlot::default());
            self.overlay_position = self.default_overlay_position();
            if let Ok(mut slot) = runtime.runtime.lock() {
                slot.position = self.overlay_position.map(egui::Pos2::to_vec2);
            }
            self.overlay_runtime = Some(runtime);
        }
        let runtime = self
            .overlay_runtime
            .clone()
            .unwrap_or_else(|| Arc::new(ViewportRuntimeSlot::default()));
        DrawerWindow { panel, runtime }
    }

    fn drawer_header(&mut self, ui: &mut egui::Ui, panel: OverlayPanel) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(panel.title()).strong().size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let close = ui
                    .add(egui::Button::new("×").min_size(egui::vec2(32.0, 28.0)))
                    .on_hover_text("收起面板");
                if close.clicked() {
                    self.close_overlay();
                }
            });
        });
        ui.separator();
    }
}

/// GUI-side hard bound for daemon capability discovery. The current daemon
/// sends a small static list, but a hostile/stale backend must not grow this
/// state without limit.
const MAX_DAEMON_CAPABILITIES: usize = 64;

/// GUI-side hard bound on model-lane diagnostic detail strings. The daemon
/// owns a fixed vocabulary; this stops a stale/hostile reply from growing
/// Settings state.
const MAX_MODEL_LANE_DETAIL: usize = 80;

/// Role of one in-flight IPC job, keyed by the job tag.
#[derive(Debug)]
enum Pending {
    Search {
        generation: u64,
    },
    Ping,
    Capabilities,
    ModelStatus,
    ClearPreviewCache,
    ClearNotes,
    ClearBookmarks,
    BackupBusiness,
    RestoreBusiness,
    RootList,
    IndexStatus,
    AddRoot,
    SetRoot {
        id: i64,
        enabled: bool,
    },
    RemoveRoot {
        id: i64,
    },
    IndexControl {
        action: IndexAction,
    },
    /// One Find-Similar answer (doc §63): SimilarTo / PhotoSimilar /
    /// VideoSimilar all land as a hits list with the dimension label. The
    /// generation guards stale answers from a superseded session.
    Similar {
        generation: u64,
    },
    /// One backend same-time-neighbour answer for the Inspector. The
    /// generation drops replies after the selected object or window changes.
    TimeNeighbors {
        generation: u64,
    },
    /// §22 drop-in: a dropped file is resolved to its indexed hit via an
    /// exact-path search before the Find-Similar session starts; the path
    /// travels here so the reply can be matched and the state cleared.
    DropSimilar {
        path: String,
    },
    /// doc §25.3: the note attached to the selected file path.
    GetFileNote {
        path: String,
    },
    /// doc §25.3: save the note for the selected file path.
    PutFileNote {
        path: String,
    },
    /// doc §25.3: remove the note for the selected file path.
    DeleteFileNote,
    /// doc §25.2: all collections with member counts (window + Inspector).
    ListCollections,
    /// doc §25.2: the collections referencing the selected file path.
    GetFileCollections {
        path: String,
    },
    /// doc §25.2: add the selected file path to one collection.
    AddFileToCollection {
        collection_id: i64,
        path: String,
    },
    /// doc §25.2: remove the selected file path from one collection.
    RemoveFileFromCollection {
        collection_id: i64,
        path: String,
    },
    /// doc §25.2: create a collection from the window drafts; a pending
    /// Inspector "新建并加入" follows automatically after the reply.
    CreateCollection,
    /// doc §25.2: delete one collection (member bindings cascade).
    DeleteCollection {
        id: i64,
    },
    /// doc §25.2: bounded schedule list for the management window.
    ListSchedule,
    PutSmartCollection,
    ListSmartCollections,
    /// doc §25.2: create one schedule row from the window drafts.
    PutSchedule,
    /// doc §25.2: delete one schedule row after the window requests it.
    DeleteSchedule {
        id: i64,
    },
    /// doc §25.2: the member file paths inside one collection.
    ListCollectionFiles {
        collection_id: i64,
    },
    DeleteSmartCollection {
        id: i64,
    },
}

/// The four logical Inspector tabs (doc §59): Preview / Matches / Info /
/// Related share one selected object and request data independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Preview,
    Matches,
    Info,
    Related,
}

impl InspectorTab {
    fn all() -> [(Self, &'static str); 4] {
        [
            (Self::Preview, "预览"),
            (Self::Matches, "命中依据"),
            (Self::Info, "信息"),
            (Self::Related, "相关"),
        ]
    }
}

/// One derived Find-Similar session (doc §62/§63): the source object, the
/// comparison dimension, and the bounded answer rows. While present, the
/// results column shows a breadcrumb + Back instead of the live stream;
/// the original query and selection stay untouched underneath.
struct SimilarState {
    /// Bounded identity of the object the user asked "more like this" from.
    source: SimilarPivot,
    /// Honest comparison dimension (doc §63: never one blended percent).
    dimension: &'static str,
    rows: Vec<ps_ipc::SearchHit>,
    loading: bool,
    selected: Option<usize>,
    /// Monotonic session id: a reply only applies when it matches the
    /// session the user is still looking at.
    generation: u64,
}

/// Backend-backed same-time neighbours for one Inspector object. Unlike
/// Find-Similar, this is an Inspector panel state rather than a results-page
/// session; rows can point outside the current result stream.
struct TimeNeighborsState {
    object_id: u64,
    window: TimeWindow,
    center_ms: Option<i64>,
    loading: bool,
    rows: Vec<RelationRow>,
    error: Option<String>,
    generation: u64,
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
    /// Why the indexed file no longer matches the live file, or `None` when
    /// the snapshot is still consistent.
    stale_reason: Option<StaleReason>,
    /// Match evidence of the selected row (doc §59.2 Matches): the single
    /// best kind + snippet + further-match count carried from the engine.
    evidence: Option<ps_ipc::MatchEvidence>,
    /// Confirmed duplicate count (ContentIdentity group size - 1).
    duplicates: u16,
    /// Fused relevance score, kept for the Info tab display only.
    score: f64,
}

/// Distinguishes a file that cannot be read from one that still exists but
/// no longer matches the indexed snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StaleReason {
    Unavailable,
    Changed,
}

struct App {
    egui_ctx: egui::Context,
    ipc: ipc::IpcClient,
    next_tag: u64,
    pending: HashMap<u64, Pending>,
    sys_rx: mpsc::Receiver<SystemEvent>,
    _hotkey: Option<hotkey::GlobalHotkey>,
    tray: Option<TrayIcon>,
    quit_requested: bool,
    /// Whether the OS window is currently shown (hidden to tray / close).
    window_shown: bool,

    // Search state (single query model shared by both workspaces).
    query_draft: String,
    issued_query: String,
    search_dirty: bool,
    /// The one search the App still expects frames from, as `(tag, wire id)`;
    /// id 0 means the worker has not reported the id yet. Held so a superseded
    /// query can actually be stopped instead of merely ignored (§8.5).
    search_inflight: Option<(u64, u64)>,
    coalesce_until: Option<Instant>,
    /// Start of the live coalescing window, kept so the dispatch can report how
    /// long the window actually held the query (smoke band slot `cq`).
    coalesce_armed_at: Option<Instant>,
    /// Smoke band slot `cq{N}`: milliseconds the last coalescing window really
    /// waited before the search left the UI thread. The window itself is 20 ms
    /// while the first-batch budget is 100 ms, so this is the slot that separates
    /// "the event loop slept past its own deadline" from "the answer was late".
    coalesce_wait_ms: Option<usize>,
    /// Smoke band slot `ff{N}`: milliseconds from the moment a search left the
    /// UI thread until the first reply frame of that request. It splits a
    /// first-batch miss into daemon work versus GUI paint.
    search_dispatched_at: Option<Instant>,
    search_last_dispatch_at: Option<Instant>,
    search_first_frame_ms: Option<usize>,
    /// Smoke band slot `pw{N}`: slowest `logic` pass since the last dispatch, so
    /// a keystroke that landed late is attributable to the UI thread instead of
    /// to the event loop having slept.
    pass_worst_ms: usize,
    query_generation: u64,
    filters: filters::TypeFilter,
    /// doc §15.2 additional filters (time window / root / extension / size
    /// range) composed with the type chip into the IPC filter set.
    meta_filter: filters::MetaFilter,
    /// The one right-hand utility drawer that may be open at a time.
    overlay_panel: Option<OverlayPanel>,
    /// OS-viewport bridge for the active drawer: position persistence and the
    /// OS close request arrive inside the child viewport, never in the root.
    overlay_runtime: Option<Arc<ViewportRuntimeSlot>>,
    /// Last requested drawer position; the viewport updates this while the
    /// user drags its native title bar.
    overlay_position: Option<egui::Pos2>,
    /// Size-range draft inputs in MB; parsed only on apply so typing never
    /// churns the active filter.
    filter_size_min_mb: String,
    filter_size_max_mb: String,
    /// Custom time-range draft inputs (YYYY-MM-DD); parsed on apply.
    filter_time_start: String,
    filter_time_end: String,
    /// Doc §55 assisted rows; the committed state remains the one query model.
    query_builder: query_builder::Builder,
    builder_name_applied: Option<String>,
    builder_expr_applied: Option<ps_ipc::SearchFilterExpr>,
    runner: QueryRunner,
    /// Display-only diagnostics copy of the configured IPC endpoint.
    ipc_endpoint: String,
    backend_down: bool,
    reconnect_inflight: bool,
    /// Real capabilities advertised by the connected daemon (§29 diagnostics).
    daemon_capabilities: Vec<String>,
    /// Latest model lane availability, refreshed with capabilities.
    model_status: Option<ps_ipc::ModelStatus>,
    error_line: Option<String>,

    // Result rendering.
    thumb_textures: HashMap<u64, egui::TextureHandle>,
    thumb_done: HashSet<u64>,
    thumb_outstanding: HashSet<u64>,
    thumbs: Option<thumbs::ThumbService>,
    visible_rows_budget: usize,
    scroll_target_row: Option<usize>,
    /// Last scroll offset the result list actually used, so a keyboard
    /// selection can scroll the minimum needed instead of jumping.
    scroll_offset_px: f32,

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
    action_panel: bool,
    action_panel_state: action_panel::PanelState,
    quick_look: bool,
    tag_prompt: bool,
    tag_prompt_draft: String,
    add_root_input: String,
    /// SS26 native folder picker (Settings -> scan roots / exclude dirs).
    folder_picker: picker::Picker,
    /// Last picker outcome, shown under the section that asked for it.
    picker_note: String,
    /// Which section asked for the last pick, so the note is not duplicated.
    picker_note_for: Option<picker::Purpose>,
    /// Settings dialog state (its own OS window, SS two windows). Shared with
    /// the Settings viewport; the App mirrors applied state in and drains the
    /// dialog's commands on the main thread.
    settings_panel: Arc<Mutex<settings_panel::Panel>>,
    settings_cmd_rx: mpsc::Receiver<settings_panel::Cmd>,

    // Launcher geometry + reveal animation (v1.2 §7.2). Kept in the
    // App so the smoke opens/reads our own window without global input.
    reveal: launcher::RevealAnim,
    launcher_pos: Option<egui::Pos2>,
    /// Height the launcher last asked eframe for, plus the bounded number of
    /// re-asserts since then. A resize is new input and new input is a repaint,
    /// so an untouched window must send nothing (SS30.1).
    launcher_inner_h: Option<f32>,
    launcher_inner_retries: u8,
    /// Height the overlays measured last frame need so the borderless launcher
    /// does not clip them: the launcher viewport is the only surface an overlay
    /// gets (v1.3 SS6.1). Reset at the top of every overlay pass, so a closed
    /// banner stops holding the window open one frame later.
    overlay_demand_h: f32,
    /// Active Inspector tab in the Full Search window (doc §59).
    inspector_tab: InspectorTab,

    // v1.2 §29 preferences + the data dir they persist into.
    settings: settings::GuiSettings,
    /// Actual OS login-launch registration; Settings displays this, not just
    /// the preference file (v1.3 S29).
    autostart_active: bool,
    /// Next bounded Settings status refresh deadline in UI milliseconds.
    autostart_refresh_at_ms: u64,
    data_dir: PathBuf,
    /// Persisted saved searches (doc §56): bounded, load-tolerant, saved on
    /// change; the Full Search top bar re-runs a selected entry.
    saved_store: saved::SavedStore,
    /// Whether the "☆ 保存" name prompt is open.
    save_open: bool,
    /// Draft name while the save prompt is open.
    save_name_draft: String,
    /// Name of the saved search last applied, so 删除 targets the right row.
    saved_applied: Option<String>,
    /// One-line status for the saved-search row (success / error text).
    saved_status: Option<String>,
    /// Persisted reusable metadata filters (doc §56): bounded, load-tolerant,
    /// saved on change; the Full Search top bar applies a selected entry.
    snippet_store: snippets::SnippetStore,
    /// Whether the reusable-filter name prompt is open.
    snippet_open: bool,
    /// Draft name while the snippet prompt is open.
    snippet_name_draft: String,
    /// Name of the snippet last applied, so 删除 targets the right row.
    snippet_applied: Option<String>,
    /// One-line status for the snippet row (success / error text).
    snippet_status: Option<String>,
    /// Persisted query structures (doc §56): bounded, load-tolerant, saved
    /// on change; the Full Search top bar expands a selected template.
    template_store: templates::TemplateStore,
    /// Whether the template name prompt is open.
    template_open: bool,
    /// Draft name while the template prompt is open.
    template_name_draft: String,
    /// Selected template awaiting placeholder input; `None` = normal saved UI.
    template_selected: Option<String>,
    /// One value per distinct placeholder, in first-seen order.
    template_values: Vec<(String, String)>,
    /// One-line status for the template row (success / error text).
    template_status: Option<String>,
    /// Persisted live-query definitions (doc §56 Smart Collection).
    smart_collections: Vec<ps_ipc::SmartCollectionView>,
    /// Whether the Smart Collection list request is in flight.
    smart_collections_loading: bool,
    /// Whether the save-name prompt is open.
    smart_open: bool,
    /// Draft title while the save prompt is open.
    smart_name_draft: String,
    /// Selected dynamic-collection id; deletion targets this row.
    smart_selected: Option<i64>,
    /// One-line status for the Smart Collection row.
    smart_status: Option<String>,
    /// Active Find-Similar session (doc §62/§63); `None` = normal results.
    similar: Option<SimilarState>,
    /// Monotonic counter for Find-Similar sessions (starts at 0, so the
    /// first real session is generation 1).
    similar_generation: u64,
    /// Related panel same-time window selection (doc §17.3); session state
    /// so the user does not re-pick it on every row.
    rel_window: TimeWindow,
    /// Backend same-time-neighbour panel state (doc §17.3/§59.4).
    time_neighbors: Option<TimeNeighborsState>,
    /// Monotonic counter guarding stale TimeNeighbors replies.
    time_neighbors_generation: u64,
    /// Zero-query access history (doc §7.3/§24): recent opens, recent
    /// queries and the user's pinned set, persisted in the data dir.
    recent: recent::RecentStore,
    /// Persisted Full Search window state (doc §43.1): window size, view
    /// mode and the last issued query; loaded once at startup.
    window_state: window_state::WindowState,
    /// Whether [`Self::window_state`] has unsaved changes.
    window_state_dirty: bool,
    /// Last time the throttled window-state save ran (doc §30.1: no
    /// continuous writes; at most one save per second).
    window_state_saved_at: Option<Instant>,
    /// Path of a dropped file awaiting index lookup for find-similar (§22);
    /// `None` when idle. One resolution in flight at a time.
    drop_similar: Option<String>,
    /// First-run onboarding active (doc §28): shown while no sources have
    /// been configured and the user has not completed or skipped it.
    onboarding: bool,
    /// Checked state of the five onboarding preset folders
    /// (doc/desktop/downloads/pictures/videos; videos optional).
    onboarding_presets: [bool; 5],
    /// Resolved paths of the five §28 preset folders, computed once at
    /// startup (`None` = the shell/home could not resolve that folder).
    onboarding_paths: [Option<PathBuf>; 5],
    /// doc §21.1 `/`: the filter chips row is normally hidden while the
    /// search box is empty; this flag keeps it open once revealed.
    filters_revealed: bool,
    /// doc §25.3: the note attached to the currently selected file path
    /// (Inspector 备注 section). `None` while loading or when the path has
    /// no note yet.
    file_note: Option<ps_ipc::FileNoteView>,
    /// The file path `file_note` refers to; `None` when no selection is
    /// tracked. Used to invalidate the Inspector when the selection moves.
    file_note_path: Option<String>,
    /// Edit buffers for a new/updated note (title + body).
    file_note_title_draft: String,
    file_note_body_draft: String,
    /// Whether the 备注 editor is open for the selected file.
    file_note_editing: bool,
    /// True between firing GetFileNote and its reply (shows "加载备注…").
    file_note_loading: bool,
    /// True while a PutFileNote is in flight (disables the save button).
    file_note_saving: bool,
    /// doc §25.2: all collections (window list + Inspector combo), newest
    /// update first.
    collections: Vec<ps_ipc::CollectionView>,
    /// True between firing ListCollections and its reply.
    collections_loading: bool,
    /// Create-collection form drafts.
    collection_draft_title: String,
    collection_draft_description: String,
    /// True while a CreateCollection is in flight (disables 创建).
    collection_creating: bool,
    /// The collection whose member file list is open in the window.
    collection_viewing: Option<i64>,
    /// Member file paths of `collection_viewing`, if loaded.
    collection_files: Vec<String>,
    collection_files_loading: bool,
    /// doc §25.2 Inspector 收藏: the collections referencing the selected
    /// file. `None` while loading or when the path has no memberships.
    file_collections: Vec<ps_ipc::CollectionRefView>,
    /// The file path `file_collections` refers to; guards stale replies.
    file_collections_path: Option<String>,
    file_collections_loading: bool,
    /// Combo selection for "加入收藏": `None` = create a new collection.
    file_collection_pick: Option<i64>,
    /// Bounded schedule rows for the management window, ordered by daemon.
    schedules: Vec<ps_ipc::ScheduleEntryView>,
    schedules_loading: bool,
    schedule_title_draft: String,
    schedule_start_draft: String,
    schedule_end_draft: String,
    schedule_note_draft: String,
    schedule_creating: bool,
    /// doc §64: bounded file references retained across queries; GUI-local
    /// staging state with no file contents and no business authority.
    file_buffer: FileBuffer,
    /// Draft for the File Buffer batch tag input.
    file_buffer_tag: String,
    file_buffer_open: bool,
    /// doc §54: bounded Full Search inquiry tabs; no inactive result stores.
    search_sessions: SearchSessions,
    /// Path awaiting a CreateCollection reply so it can be added to the
    /// freshly created collection (Inspector "新建并加入").
    pending_add_to_new: Option<String>,
    /// Full Search results view: `true` = rules grid (doc §23.2), `false` =
    /// the default list. Launcher always stays in list view.
    gallery: bool,
    /// Full Search metadata table view (doc §57.2); Gallery wins if both
    /// persisted flags are somehow true.
    details: bool,
    /// Full Search Timeline view (doc §52); takes precedence over legacy
    /// Gallery/Details flags when restoring older persisted state.
    timeline: bool,
    /// Gallery columns of the last painted grid (doc §23.2); 0 while the list
    /// view is active. Published on the smoke band so the harness can verify
    /// grid navigation steps one cell per Right/Left and one row per Down/Up.
    gallery_cols: usize,
    /// Smoke-mode widget zones: name -> last rendered rect in egui points.
    /// The WinAPI harness clicks them by name through the in-process Primary
    /// feed (`winapi::request_named_click`), so a "real click" goes through
    /// egui's actual hit-testing without ever touching the user's mouse.
    smoke_zones: HashMap<&'static str, egui::Rect>,
    /// Full Search sort popup on screen right now (band `pop`): reset before
    /// the combo renders each frame and set while its options are visible, so
    /// the harness can wait for the popup before clicking an option zone.
    sort_popup_open: bool,
    /// User-selected result order (doc §16); Quick Search stays Relevance.
    sort_mode: query::SortMode,
    /// Bounded background metadata for non-Relevance sorting.
    sortmeta: sortmeta::SortMetaStore,
    /// Sender handed to a replacement hotkey (§85 transactional re-register).
    hotkey_tx: mpsc::SyncSender<()>,
    /// §26 Exclude-directories projection over returned hits.
    exclusions: Exclusions,
    /// §13.3 Exact-Duplicate hover / pinned state machine.
    dupgate: dupgate::DupGate,
    /// §21.2 last-input-wins Active Result arbitration.
    active: active::ActiveOwner,
    /// Row / duplicate child currently under the pointer (§20: right-click
    /// always targets the hovered row, never the keyboard selection).
    hover_row: Option<usize>,
    hover_child: Option<(usize, usize)>,
    /// `RawInput::focused` of the last painted frame. This is the very signal
    /// that cancels the duplicate dwell (doc 13.4), so the smoke band can
    /// distinguish an unfocused window from a broken timer.
    window_focused: bool,
    /// Selected duplicate child object id; `Enter` opens it while set (§13.3).
    selected_child: Option<u64>,
    /// Four-slot menu (§20).
    menu_open: bool,
    /// Monotonic count of menu opens, for the diagnostics band.
    menu_opens: usize,
    menu_pos: egui::Pos2,
    menu_nav: menu::MenuNav,
    menu_path: Option<String>,
    menu_name: Option<String>,
    /// Native IContextMenu adapter (§82), created on first use.
    shell_menu: Option<shellmenu::ShellMenu>,
    /// Dedicated bounded worker for open/reveal/terminal Shell calls.
    shell_ops: Option<shell_ops::ShellOps>,

    index_paused: bool,

    /// §82 verb-probe reply channel; `Some` only while the Settings
    /// diagnostics row is waiting on the Shell thread (never blocks the UI).
    verbs_probe: Option<mpsc::Receiver<Result<Vec<shellmenu::VerbInfo>, shellmenu::MenuError>>>,

    // Diagnostics (smoke band + title).
    smoke_mode: bool,
    last_title: String,
    /// Scenario S counters published through the smoke title band: the
    /// harness cannot synthesize a Ctrl modifier (winit reads the real key
    /// state), so Reveal is driven by a smoke-only key and asserted here.
    reveal_calls: u32,
    reveal_ok: u32,
    /// Why the last Reveal failed, published through the smoke band so the
    /// harness can tell an environment denial (a restricted desktop session
    /// refusing the shell namespace API) from a real GUI defect.
    reveal_err: Option<String>,
    /// Smoke band slot `drv{N}`: bit set of the subsystems that asked for the
    /// previous frame (see [`drv`]). A visible, idle launcher must read `0`; a
    /// bit that stays set is a repaint loop, which doc SS4 forbids, and the
    /// harness prints the decoded names when it fails.
    repaint_drivers: u32,
}

/// Bit set of the subsystems that are allowed to ask for the next frame.
///
/// The GUI is event-driven (doc SS4 forbids fixed-rate repaint), so when a frame
/// counter moves while nobody is typing, the *identity* of the thing holding the
/// repaint open is the only useful diagnostic. `App::logic` attributes every
/// `request_repaint_after` it makes to one of these bits and publishes the set in
/// the smoke band (`drv{N}`); scenario W decodes it on failure.
/// Counts the `request_repaint` calls made from the blocking wake bridges (global
/// hotkey, tray icon, tray menu). A counter that climbs while the launcher is idle
/// and `drv` reads `0x0` is an event-driven wake, not a self-perpetuating frame
/// loop, so scenario W can tell the two apart.
static WAKE_BRIDGE_PINGS: AtomicU64 = AtomicU64::new(0);

/// Reads [`WAKE_BRIDGE_PINGS`] for the smoke band.
fn wake_bridge_pings() -> u64 {
    WAKE_BRIDGE_PINGS.load(Ordering::Relaxed)
}

/// One token per repaint the app itself asked for, waiting to be claimed by the
/// pass that will run it.
///
/// Scenario T has to decide *why* an invisible window was handed to `App::ui`,
/// and there are only three possible causes: the app armed the pass (a product
/// bug, doc 20 forbids it), eframe/egui armed it (the invisible-window poll of
/// FRAMEWORK_NOTES.md #14, which user code cannot refuse), or the desktop
/// delivered an input event. `events.is_empty()` cannot tell the first two
/// apart, so every `request_repaint` reachable while the launcher is hidden
/// leaves a token here and the hidden pass claims at most one of them.
static PENDING_ARMS: AtomicUsize = AtomicUsize::new(0);

/// Records that the app asked for a repaint: one relaxed add on a path that is
/// already paying for a wake-up (AGENTS.md section 33).
fn note_repaint_arm() {
    PENDING_ARMS.fetch_add(1, Ordering::Relaxed);
}

/// Claims one arm token for a hidden pass. Taking at most one per pass is what
/// keeps a burst of arms from hiding behind a single entry.
#[cfg(windows)]
fn take_pending_arm() -> bool {
    PENDING_ARMS
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
            value.checked_sub(1)
        })
        .is_ok()
}

/// Drops tokens left over from before a measurement window, so a pass the
/// harness itself caused cannot be charged to the idle window it is about to
/// measure.
#[cfg(windows)]
pub fn clear_pending_arms() {
    PENDING_ARMS.store(0, Ordering::Relaxed);
}

/// Frame counters the WinAPI harness reads from inside this process.
///
/// They deliberately do *not* live in the window title: `ViewportCommand::Title`
/// is a `SetWindowTextW`, which invalidates the window, and winit turns the
/// resulting paint message into `RedrawRequested`. A title slot that changes
/// every frame therefore drives the very frame loop it is meant to observe -
/// scenario W measured 75 fps of pure instrumentation before this moved
/// (FRAMEWORK_NOTES.md).
static UI_PASS_FRAMES: AtomicU64 = AtomicU64::new(0);

/// Times `ui()` was entered while the window was hidden. eframe hands an
/// invisible window to `App::ui` anyway (see FRAMEWORK_NOTES.md), so scenario T
/// can tell "eframe woke us" apart from "we actually painted a frame".
static UI_HIDDEN_PASSES: AtomicU64 = AtomicU64::new(0);

/// Reads [`UI_PASS_FRAMES`]: one tick per painted frame.
fn ui_pass_frames() -> u64 {
    UI_PASS_FRAMES.load(Ordering::Relaxed)
}

/// Monotonic reference shared by the UI thread and the in-process WinAPI harness.
///
/// `Instant` only compares inside one process, and the harness deliberately runs
/// in this very process (it reads [`UI_PASS_FRAMES`] directly), so a microsecond
/// offset from one epoch is the cheapest way to put both sides of a latency
/// measurement on the same clock.
static CLOCK_EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds since [`CLOCK_EPOCH`], saturating.
pub fn clock_micros() -> u64 {
    u64::try_from(CLOCK_EPOCH.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// What the harness still could not see: the two halves of a painted frame that
/// belong to neither `App::logic` nor the model.
///
/// `pw` on the smoke band only times `App::logic`, so scenario Z could read
/// `pw=0ms` for a sample whose first row-carrying frame cost ~100 ms more than
/// that: building the immediate-mode list, the glow paint and `SwapBuffers` all
/// happen outside the one stage the band priced. `ub` is the build, `pg` is
/// paint/present plus the wake that ended it, and together they decide whether a
/// first-batch budget miss belongs to the app or to the presentation path
/// (AGENTS.md section 13).
static UI_BUILD_LAST_US: AtomicU64 = AtomicU64::new(0);
/// Microseconds between the end of the last `App::ui` and the start of the next
/// `App::logic`. `0` means "no full round trip measured yet".
static PAINT_GAP_LAST_US: AtomicU64 = AtomicU64::new(0);
/// [`clock_micros`] taken when the last `App::ui` finished, the other half of
/// [`PAINT_GAP_LAST_US`].
static UI_EXIT_US: AtomicU64 = AtomicU64::new(0);

/// Turns a microsecond counter into the millisecond the harness prints, with
/// `0` reserved for "never measured" so an uninstrumented pass cannot be read as
/// a fast one.
///
/// Only the WinAPI harness reads it; the counters themselves stay platform-wide
/// so a macOS/Linux harness can add its own reader without touching the app.
#[cfg(windows)]
fn micros_to_ms(value: u64) -> Option<u128> {
    (value > 0).then(|| u128::from(value) / 1_000)
}

/// Charges one finished `ui()` build: `(build micros, exit stamp)`.
fn ui_build_charge(started_us: u64, now_us: u64) -> (u64, u64) {
    (now_us.saturating_sub(started_us), now_us)
}

/// Charges the paint/present round trip that ended with this `App::logic`, or
/// `None` when no `ui()` has finished yet - a gap without a start is not data.
fn paint_gap_charge(exit_us: u64, now_us: u64) -> Option<u64> {
    (exit_us != 0).then(|| now_us.saturating_sub(exit_us))
}

/// Milliseconds the last `ui()` build cost, read in-process by the harness.
#[cfg(windows)]
pub fn ui_build_last_ms() -> Option<u128> {
    micros_to_ms(UI_BUILD_LAST_US.load(Ordering::Relaxed))
}

/// Milliseconds the last paint/present round trip cost, same channel.
#[cfg(windows)]
pub fn paint_gap_last_ms() -> Option<u128> {
    micros_to_ms(PAINT_GAP_LAST_US.load(Ordering::Relaxed))
}

/// The settled-query latency clock, read in-process.
///
/// Every stage is one relaxed store on the UI thread and nothing at all happens
/// outside smoke mode (AGENTS.md section 33). A stage of `0` means "not reached
/// since the last [`latency_reset`]".
///
/// These deliberately do *not* live in the window title: the title is an
/// instrument of our own (see [`UI_PASS_FRAMES`]), and scenario Z measured
/// 139-188 ms on the title channel while the in-app stages behind it only
/// accounted for 40-90 ms, so the channel was the one unmeasured link in the
/// chain - which is how the actual fault, a repaint deadline eframe threw away,
/// stayed invisible (FRAMEWORK_NOTES.md #14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LatencyMarks {
    /// A pressed key reached the custom eframe event handler.
    pub key_input: u64,
    /// Query handed to the backend.
    pub dispatch: u64,
    /// First reply frame of that dispatch.
    pub first_frame: u64,
    /// First painted pass that showed rows belonging to that dispatch.
    pub rows: u64,
    /// Last smoke-band publish.
    pub title: u64,
}

/// How soon a queued title change asks for the pass that will apply it.
///
/// `ViewportCommand::Title` is applied on a *later* pass, and once a query has
/// finished nothing else schedules a repaint, so the band that reports a batch
/// could surface long after the pass that painted it. Only the smoke observer
/// arms this, and only while a latency sample is open.
const TITLE_ARM_POLL: Duration = Duration::from_millis(8);

static LAT_DISPATCH: AtomicU64 = AtomicU64::new(0);
static LAT_KEY_INPUT: AtomicU64 = AtomicU64::new(0);
static LAT_FIRST_FRAME: AtomicU64 = AtomicU64::new(0);
static LAT_ROWS: AtomicU64 = AtomicU64::new(0);
static LAT_TITLE: AtomicU64 = AtomicU64::new(0);
/// The generation owned by the last smoke-mode dispatch, `0` for none.
///
/// The band publishes its own `g{N}`, and the harness will only let a band
/// read answer for a keystroke when the two agree: scenario Z types the same
/// query text in every sample and a queued title carries the previous
/// generation, so text equality alone cannot identify a generation
/// (FRAMEWORK_NOTES.md #15).
static LAT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// The newest generation a latency sample already treats as answered, `0` for
/// no open sample.
///
/// [`LAT_ROWS`] is first-write-wins and one query paints twice (lexical then
/// fused), so "rows are on screen" cannot say *which* keystroke they answer: a
/// prefix batch that painted after the clock was armed claimed the settled
/// query's stage, and scenario Z read a ~70 ms batch for a keystroke that had
/// not been dispatched yet. A sample therefore names the generation it has
/// already seen answered and only a strictly newer dispatch may claim the batch
/// stage (FRAMEWORK_NOTES.md #19).
static LAT_TRACK: AtomicU64 = AtomicU64::new(0);

/// Smoke-only gate for the extra key clock read; false in production.
static KEY_LATENCY_ENABLED: AtomicBool = AtomicBool::new(false);

/// Reads [`LAT_GENERATION`]. Deliberately *not* part of [`latency_reset`]: the
/// harness anchors after the keystrokes, so the settled dispatch may already
/// have happened, and a cleared stamp would silently discard the sample.
pub fn dispatch_generation() -> u64 {
    LAT_GENERATION.load(Ordering::Relaxed)
}

/// Reads the whole latency clock.
pub fn latency_marks() -> LatencyMarks {
    LatencyMarks {
        key_input: LAT_KEY_INPUT.load(Ordering::Relaxed),
        dispatch: LAT_DISPATCH.load(Ordering::Relaxed),
        first_frame: LAT_FIRST_FRAME.load(Ordering::Relaxed),
        rows: LAT_ROWS.load(Ordering::Relaxed),
        title: LAT_TITLE.load(Ordering::Relaxed),
    }
}

/// Empties the latency clock and arms it for one sample.
///
/// `answered` is the newest generation the harness has already seen on screen:
/// a stage may only be claimed by a dispatch newer than it, which is what makes
/// the batch stage belong to the keystroke under test rather than to a prefix of
/// the same burst. The caller anchors on [`clock_micros`] right after this
/// returns, because marks made by earlier query generations belong to a clock
/// nobody is reading.
pub fn latency_reset(answered: u64) {
    for slot in [
        &LAT_KEY_INPUT,
        &LAT_DISPATCH,
        &LAT_FIRST_FRAME,
        &LAT_ROWS,
        &LAT_TITLE,
    ] {
        slot.store(0, Ordering::Relaxed);
    }
    LAT_TRACK.store(answered, Ordering::Relaxed);
}

/// Enables the smoke-only key-delivery stage before the harness starts.
pub fn set_key_latency_enabled(enabled: bool) {
    KEY_LATENCY_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Stamps the first pressed key handled after a latency reset.
///
/// This is the missing boundary between a harness `PostMessageW` and the
/// existing dispatch clock; production input pays one relaxed boolean read.
pub fn note_key_input_latency(pressed: bool) {
    if KEY_LATENCY_ENABLED.load(Ordering::Relaxed) && pressed {
        LAT_KEY_INPUT.store(clock_micros(), Ordering::Relaxed);
    }
}

/// Whether the pass that is painting may claim the [`LAT_ROWS`] stage.
///
/// Each condition removes one way the stage could answer for a keystroke other
/// than the one being measured:
///
/// - `smoke`: production pays one branch and writes nothing (AGENTS.md section 33).
/// - `has_rows`: an empty answer is not a batch (doc section 4 prices a batch).
/// - `dispatched != 0`: the clock is open, so a stage cannot survive a reset.
/// - `published != 0`: a dispatch happened after the reset.
/// - `shown_generation == published`: the rows on screen belong to that dispatch,
///   not to an older generation whose batch arrived late (doc section 9.4).
/// - `published > tracked`: that dispatch is the keystroke under test, not a
///   prefix the harness already saw answered.
fn rows_mark_armed(
    smoke: bool,
    shown_generation: u64,
    has_rows: bool,
    dispatched: u64,
    published: u64,
    tracked: u64,
) -> bool {
    smoke
        && has_rows
        && dispatched != 0
        && published != 0
        && shown_generation == published
        && published > tracked
}

/// Stamps one latency stage. Outside smoke mode this costs one branch.
fn note_latency(slot: &AtomicU64, smoke: bool) {
    if smoke {
        slot.store(clock_micros(), Ordering::Relaxed);
    }
}

/// Stamps one latency stage only while it is still empty.
///
/// Two stages have to be first-write-wins. The title band keeps changing after
/// the batch landed (`ff`, `wake`, reveal), and a last-write-wins stamp would
/// report a later publish as if it were the one the harness waited for, which
/// made the first measured title stage read 197 ms for a 61 ms batch
/// (FRAMEWORK_NOTES.md #15).
/// Joins the wire sidecar (`Response::* evidence`) back onto each hit for
/// in-process rendering (doc §11.2/§32). The `SearchHit` wire shape stays
/// byte-identical across versions; the aligned vec is the additive trailing
/// channel (ADR-IPC-WIRE-003). A shorter vec (old daemon) leaves the tail
/// evidence-free.
fn zip_evidence(
    mut hits: Vec<ps_ipc::SearchHit>,
    evidence: Vec<Option<ps_ipc::MatchEvidence>>,
) -> Vec<ps_ipc::SearchHit> {
    for (hit, evidence) in hits.iter_mut().zip(evidence) {
        hit.evidence = evidence;
    }
    hits
}

/// True when the evidence kind is a text-lane kind that carries a PDF page
/// anchor once the object is reindexed (doc §18.3). Name/path/extension
/// and semantic-recall kinds never page-anchor.
fn is_text_evidence_kind(kind: &str) -> bool {
    matches!(
        kind,
        ps_ipc::evidence_kind::BODY | ps_ipc::evidence_kind::SECTION | ps_ipc::evidence_kind::OCR
    )
}

/// Parses a non-negative MB value for the doc §15.2 size filter; blank and
/// invalid input mean "unbounded". Saturating to u64 keeps hostile input
/// bounded (a pathological "1e300" clamps instead of overflowing).
fn parse_size_mb(input: &str) -> Option<u64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let value: f64 = trimmed.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(value.min(u64::MAX as f64) as u64)
}

/// High-value metadata rows for the Info tab (doc §59.3). Stable key order
/// so the panel does not jitter when the selection changes.
fn info_rows(item: &PreviewItem) -> Vec<(&'static str, String)> {
    let mut rows = Vec::with_capacity(7);
    rows.push(("名称", item.name.clone()));
    rows.push(("类型", views::kind_badge(&item.kind, &item.path).to_owned()));
    rows.push(("路径", item.path.clone()));
    if let Some(size) = item.size {
        rows.push(("大小", views::format_bytes(size)));
    }
    if let Some(ms) = item.mtime_ms {
        rows.push(("修改", views::format_date_ms(ms)));
    }
    rows.push(("相关度", format!("{:.4}", item.score)));
    rows.push(("重复", format!("{}", item.duplicates)));
    rows
}

/// §22 drop-in pivot matching: the dropped path must equal the indexed
/// hit's path. Windows paths are case-insensitive in practice (NTFS), so
/// compare ASCII case-insensitively there; other platforms match exactly.
fn same_file_path(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

/// Caps a dropped-file path for the find-similar lookup, mirroring the
/// recent store's path bound (AGENTS.md: bounded allocations).
fn trim_path_cap(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .chars()
        .take(window_state::MAX_PATH_CHARS)
        .collect()
}

/// Builds the Inspector PreviewItem from a hit, reading size/mtime from the
/// live file system (best-effort: a missing file leaves them `None`). Shared
/// by the runner-selected row and the Find-Similar session so both preview
/// paths show identical metadata.
fn preview_item_from_hit(hit: &ps_ipc::SearchHit) -> PreviewItem {
    let meta = std::fs::metadata(&hit.path).ok();
    let live_meta = meta.as_ref().map(|meta| crate::query::HitSortMeta {
        mtime_ms: meta.modified().ok().and_then(|time| {
            time.duration_since(std::time::UNIX_EPOCH)
                .ok()
                .map(|duration| duration.as_millis() as u64)
        }),
        created_ms: None,
        size: Some(meta.len()),
    });
    let stale_reason = if hit.kind == "file" {
        if meta.is_none() {
            Some(StaleReason::Unavailable)
        } else if crate::query::indexed_file_is_stale(hit, live_meta) {
            Some(StaleReason::Changed)
        } else {
            None
        }
    } else {
        None
    };
    PreviewItem {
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
        stale_reason,
        evidence: hit.evidence.clone(),
        duplicates: hit.duplicates,
        score: hit.score,
    }
}

/// Default title for a newly-created file note (doc §25.3): the file's
/// stem, falling back to the file name, then the path itself. The user can
/// always change it before saving.
#[must_use]
fn default_note_title(path: &str) -> String {
    let path = std::path::Path::new(path);
    let name = path
        .file_stem()
        .or_else(|| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name.is_empty() {
        path.to_string_lossy().into_owned()
    } else {
        name
    }
}

/// Returns the Inspector notice for an indexed file whose live path is no
/// longer available. Non-file business rows and virtual objects are excluded.
#[must_use]
fn stale_file_notice(item: &PreviewItem) -> Option<&'static str> {
    match (item.kind.as_str(), item.stale_reason) {
        ("file", Some(StaleReason::Unavailable)) => {
            Some("索引记录可能已过期；文件无法读取，可能已删除、移动或所在存储离线。")
        }
        ("file", Some(StaleReason::Changed)) => {
            Some("索引记录可能已过期；文件内容或元数据在索引后发生变化。")
        }
        _ => None,
    }
}

/// Same-time window presets (doc §17.3): "我记得当时还拍了/做了另一个东西".
/// The window is centered on the selected row's modified time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TimeWindow {
    #[default]
    OneHour,
    SameDay,
    SameWeek,
}

impl TimeWindow {
    pub const ALL: [TimeWindow; 3] = [
        TimeWindow::OneHour,
        TimeWindow::SameDay,
        TimeWindow::SameWeek,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::OneHour => "±1 小时",
            Self::SameDay => "当天",
            Self::SameWeek => "本周",
        }
    }

    /// Half-window in milliseconds (checked arithmetic; the presets are all
    /// far below any overflow boundary).
    pub fn half_ms(self) -> i64 {
        match self {
            Self::OneHour => 3_600_000,
            Self::SameDay => 43_200_000,
            Self::SameWeek => 302_400_000,
        }
    }

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|w| *w == self).unwrap_or(0)
    }

    pub fn from_index(i: usize) -> Self {
        Self::ALL.get(i).copied().unwrap_or_default()
    }
}

/// One bounded row of the Related panel: an object related by time or by
/// name-derived version, with the localised distance/format label and the
/// canonical flag for version groups (doc §13.3 marks current/latest).
#[derive(Debug, Clone, PartialEq)]
struct RelationRow {
    object_id: u64,
    name: String,
    path: String,
    label: String,
    canonical: bool,
}

/// Normalised "version key" of a file name (doc §13.2): strips version-ish
/// suffixes so `年度报告最终版.docx` / `年度报告 v2.docx` / `年度报告.docx`
/// compare equal while unrelated names do not. Pure and deterministic; the
/// suffix list is intentionally conservative so unrelated names never fuse.
/// Normalised "version key" of a file name (doc §13.2): strips version-ish
/// suffixes so `年度报告最终版.docx` / `年度报告 v2.docx` / `年度报告(1).docx`
/// compare equal while unrelated names do not. Pure and deterministic; the
/// pattern list is intentionally conservative so unrelated names never fuse.
/// Normalised "version key" of a file name (doc §13.2): strips version-ish
/// suffixes so `年度报告最终版.docx` / `年度报告 v2.docx` / `年度报告(1).docx`
/// compare equal while unrelated names do not. Pure and deterministic; the
/// token list is intentionally conservative so unrelated names never fuse.
fn version_key(file_name: &str) -> String {
    let stem = std::path::Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut s = stem.to_lowercase();
    // Repeatedly strip ONE trailing token: "(1)", "[2]", " v2", "-final",
    // "_copy", " 2024". Each pass removes at most one token (bounded by the
    // token count of the name), then normalises the separator left behind.
    loop {
        let before = s.clone();
        let trimmed = s.trim_end().to_string();
        if let Some(stripped) = strip_bracket_number(&trimmed) {
            s = stripped;
            continue;
        }
        if let Some(stripped) = strip_trailing_number(&trimmed) {
            s = stripped;
            continue;
        }

        if let Some(stripped) = strip_v_number(&trimmed) {
            s = stripped;
            continue;
        }
        if let Some(stripped) = strip_version_word(&trimmed) {
            s = stripped;
            continue;
        }
        s = before;
        break;
    }
    s
}

/// Strips a trailing bracketed copy number `(12)` / `[7]` (both ASCII and
/// half-width digits only), returning the remainder with any separator
/// normalised away.
fn strip_bracket_number(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    let open = match bytes[bytes.len() - 1] {
        b')' => b'(',
        b']' => b'[',
        _ => return None,
    };
    let digits_end = bytes.len() - 1;
    let mut i = digits_end;
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == digits_end || i == 0 || bytes[i - 1] != open {
        return None;
    }
    Some(normalise_version_separators(&s[..i - 1]))
}

/// Strips a trailing bare number run (` 2024`, `-2024`) after a separator,
/// used for year/copy numbers without a "v" or brackets.
fn strip_trailing_number(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut i = bytes.len();
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == bytes.len() {
        return None;
    }
    // "v2"-style numbers are handled by strip_v_number; a bare number run
    // directly after a "v" would otherwise leave a dangling "v".
    if i > 0 && bytes[i - 1] == b'v' {
        return None;
    }
    if i == bytes.len() {
        return None;
    }
    let cut = normalise_version_separators(&s[..i]);
    if cut == s {
        return None;
    }
    Some(cut)
}

/// Strips a trailing `vN` group (` v2`, `-v12`) — the "v" plus all digits
/// after it, with the separator normalised away.
fn strip_v_number(s: &str) -> Option<String> {
    let vpos = s.rfind('v')?;
    let after = &s[vpos + 1..];
    if after.is_empty() || !after.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(normalise_version_separators(&s[..vpos]))
}

/// Strips one conservative version word when it is the trailing token.
fn strip_version_word(s: &str) -> Option<String> {
    const WORDS: [&str; 8] = [
        "final",
        "最终",
        "最终版",
        "新版",
        "copy",
        "副本",
        "备份",
        "v",
    ];
    for w in WORDS {
        if let Some(rest) = s.strip_suffix(w) {
            return Some(normalise_version_separators(rest));
        }
    }
    None
}

/// Trims trailing version separators after a token was removed.
fn normalise_version_separators(s: &str) -> String {
    s.trim_end_matches([' ', '-', '_', '.', '(', '[', ')'])
        .to_string()
}
/// Bounded "relative distance" label: how far a neighbour sits from the
/// selected row's mtime. Minutes/hours for the ±1h window, days beyond.
fn format_time_distance(other_ms: i64, center_ms: i64) -> String {
    let delta_ms = (other_ms - center_ms).unsigned_abs();
    if delta_ms < 3_600_000 {
        let mins = (delta_ms / 60_000).max(1);
        format!("{mins} 分钟")
    } else if delta_ms < 43_200_000 {
        let hours = delta_ms / 3_600_000;
        format!("{hours} 小时")
    } else {
        let days = delta_ms / 86_400_000;
        format!("{days} 天")
    }
}

/// Version-like siblings over the current result stream (doc §13.2/§13.3):
/// OTHER rows in the same directory whose normalised version key matches the
/// selected row, or that share the same stem across a different extension
/// (format variants). Pure; bounded to `max_rows`; the canonical row is the
/// one whose plain stem matches the selected stem exactly.
fn version_rows(
    hits: &[ps_ipc::SearchHit],
    selected_path: &str,
    selected_id: u64,
    max_rows: usize,
) -> Vec<RelationRow> {
    let Some(selected) = std::path::Path::new(selected_path).parent() else {
        return Vec::new();
    };
    let selected_key = path_key(selected);
    let selected_vkey = version_key(selected_path);
    let selected_ext = std::path::Path::new(selected_path)
        .extension()
        .map(|s| s.to_string_lossy().to_lowercase());
    if selected_vkey.is_empty() {
        return Vec::new();
    }
    let mut rows: Vec<RelationRow> = hits
        .iter()
        .filter(|hit| hit.object_id != selected_id)
        .filter_map(|hit| {
            let parent = std::path::Path::new(&hit.path).parent()?;
            if path_key(parent) != selected_key {
                return None;
            }
            let stem = std::path::Path::new(&hit.path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let vkey = version_key(&hit.path);
            let ext = std::path::Path::new(&hit.path)
                .extension()
                .map(|s| s.to_string_lossy().to_lowercase());
            if vkey.is_empty() {
                return None;
            }
            let same_vkey = vkey == selected_vkey;
            // A row is related when its version key OR its plain stem matches
            // the selected row's version key (the selected row's bare name).
            if !same_vkey && !stem.eq_ignore_ascii_case(&selected_vkey) {
                return None;
            }
            // Canonical = the bare-name row in the SAME format (doc §13.2:
            // exact duplicates and format versions stay separate concepts).
            let canonical = stem.eq_ignore_ascii_case(&vkey) && ext == selected_ext;
            let label = if canonical {
                "同源".to_owned()
            } else if stem.eq_ignore_ascii_case(&vkey) {
                "格式版本".to_owned()
            } else {
                "相关版本".to_owned()
            };
            Some(RelationRow {
                object_id: hit.object_id,
                name: hit.name.clone(),
                path: hit.path.clone(),
                label,
                canonical,
            })
        })
        .collect();
    rows.sort_by(|a, b| b.canonical.cmp(&a.canonical).then(a.name.cmp(&b.name)));
    rows.truncate(max_rows);
    rows
}

/// How many OTHER result rows share the selected row's parent directory
/// (doc §59.4 same-folder relation, computed from the current stream — no
/// extra IPC). Windows paths compare case-insensitively (doc §26).
fn same_folder_count(hits: &[ps_ipc::SearchHit], selected_path: &str, selected_id: u64) -> usize {
    let Some(selected) = std::path::Path::new(selected_path).parent() else {
        return 0;
    };
    let selected_key = path_key(selected);
    hits.iter()
        .filter(|hit| hit.object_id != selected_id)
        .filter_map(|hit| std::path::Path::new(&hit.path).parent())
        .filter(|parent| path_key(parent) == selected_key)
        .count()
}

/// Normalized parent-directory key: Windows is case-insensitive, so the
/// comparison lowercases ASCII only (non-ASCII bytes compare exactly).
fn path_key(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        raw.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        raw
    }
}

/// Lexically normalises a source-root path into the canonical form the engine
/// indexes with, so a root stored by an older client as
/// `crates\ps-uat\..\..\_tmp\x` still matches the hit
/// `D:\...\_tmp\x\file.txt`: `.`/`..` segments collapse, the `\\?\` device
/// prefix is dropped, separators unify, and Windows folds case. Pure (no IO):
/// comparing must never depend on the path still existing (offline source).
fn normalize_path_key(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    let raw = {
        let owned;
        let mut view = raw.as_str();
        if let Some(rest) = view.strip_prefix(r"\\?\UNC\") {
            owned = format!("\\\\{rest}");
            view = &owned;
        } else if let Some(rest) = view.strip_prefix(r"\\?\") {
            owned = rest.to_owned();
            view = &owned;
        }
        view.to_lowercase()
    };
    #[cfg(not(windows))]
    let raw = raw;
    let mut parts: Vec<String> = Vec::new();
    let mut absolute = false;
    for component in std::path::Path::new(&raw).components() {
        match component {
            std::path::Component::Prefix(prefix) => {
                parts.push(prefix.as_os_str().to_string_lossy().into_owned());
            }
            std::path::Component::RootDir => absolute = true,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                // `..` above a drive/UNC/root prefix is a no-op (Windows
                // resolves it to the root itself); otherwise pop the previous
                // segment.
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            std::path::Component::Normal(part) => {
                parts.push(part.to_string_lossy().into_owned());
            }
        }
    }
    let mut out = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push(std::path::MAIN_SEPARATOR);
        }
        out.push_str(part);
    }
    if absolute {
        if out.is_empty() {
            out.push(std::path::MAIN_SEPARATOR);
        }
        #[cfg(not(windows))]
        if !out.starts_with(std::path::MAIN_SEPARATOR) {
            out.insert(0, std::path::MAIN_SEPARATOR);
        }
        #[cfg(windows)]
        if parts.len() == 1 && parts[0].ends_with(':') {
            out.push(std::path::MAIN_SEPARATOR);
        }
    }
    out
}

/// Resolves the owning root id for a hit path (doc §63 Find Similar needs
/// `root_id`): longest enabled-root prefix wins, Windows case-insensitive.
/// `None` when no root covers the path (e.g. a business note row).
fn root_id_for_path(roots: &[ps_ipc::RootInfo], path: &str) -> Option<i64> {
    let key = path_key(std::path::Path::new(path));
    roots
        .iter()
        .filter(|root| root.enabled)
        .filter_map(|root| {
            let root_key = path_key(std::path::Path::new(&root.path));
            // A trailing separator in the root path must not defeat the
            // boundary check, and a sibling directory ("D:/Pictures2") must
            // never be claimed by the "D:/Pictures" root.
            let root_key = root_key.trim_end_matches(['/', '\\']);
            let boundary_ok = key.len() == root_key.len()
                || key
                    .as_bytes()
                    .get(root_key.len())
                    .is_some_and(|b| *b == b'/' || *b == b'\\');
            key.starts_with(root_key)
                .then_some((root.path.len(), root.id))
                .filter(|_| boundary_ok)
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, id)| id)
}

/// One clickable 所在位置 crumb (doc §17.1): `label` is the displayed
/// segment, `prefix` the full path up to that level, `filterable` true only
/// for the owning root (the sole level the IPC can express today, via
/// `RootId`); each directory below it filters by `SearchFilter::PathPrefix`
/// (doc §17.1, both toggleable from the Related breadcrumb).
#[derive(Debug, Clone, PartialEq, Eq)]
struct LocationCrumb {
    label: String,
    prefix: String,
    filterable: bool,
    /// Owning root id, present only for the filterable root crumb.
    root_id: Option<u64>,
}

/// Breadcrumb chain for a hit path: owning root (label + RootId filterable),
/// each directory below it (PathPrefix filterable, doc §17.1), then the file
/// name (never filterable). Falls back to the bare path when no enabled root
/// covers it (business rows). Pure: no filesystem I/O, labels come from the
/// path's own components.
fn location_crumbs(roots: &[ps_ipc::RootInfo], path: &str) -> Vec<LocationCrumb> {
    let key = path_key(std::path::Path::new(path));
    let root = roots
        .iter()
        .filter(|root| root.enabled)
        .filter_map(|root| {
            let root_key = path_key(std::path::Path::new(&root.path));
            let root_key = root_key.trim_end_matches(['/', '\\']);
            let boundary_ok = key.len() == root_key.len()
                || key
                    .as_bytes()
                    .get(root_key.len())
                    .is_some_and(|b| *b == b'/' || *b == b'\\');
            key.starts_with(root_key)
                .then_some((root_key.len(), root))
                .filter(|_| boundary_ok)
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, root)| root);
    let mut crumbs: Vec<LocationCrumb> = Vec::new();
    if let Some(root) = root {
        let label = if root.label.is_empty() {
            root.path.clone()
        } else {
            root.label.clone()
        };
        crumbs.push(LocationCrumb {
            label,
            prefix: root.path.clone(),
            filterable: true,
            root_id: u64::try_from(root.id).ok(),
        });
    }
    let skip = root.map_or(0, |r| std::path::Path::new(&r.path).components().count());
    let total = std::path::Path::new(path).components().count();
    let mut prefix = root.map_or_else(String::new, |r| r.path.clone());
    for (i, component) in std::path::Path::new(path).components().enumerate() {
        let part = component.as_os_str().to_string_lossy();
        if part.is_empty() || i < skip || matches!(component, std::path::Component::RootDir) {
            continue;
        }
        let label = part.into_owned();
        let next = if prefix.is_empty() {
            label.clone()
        } else {
            format!("{prefix}{}{label}", std::path::MAIN_SEPARATOR)
        };
        // doc §17.1: within a scanned root every segment below it is a
        // directory and becomes a PathPrefix filter target; only the final
        // file-name component is orientation (a file is not a directory
        // filter). Paths no enabled root covers stay orientation-only.
        let is_file_component = i + 1 == total;
        crumbs.push(LocationCrumb {
            label,
            prefix: next.clone(),
            filterable: root.is_some() && !is_file_component,
            root_id: None,
        });
        prefix = next;
    }
    if crumbs.is_empty() {
        crumbs.push(LocationCrumb {
            label: path.to_owned(),
            prefix: path.to_owned(),
            filterable: false,
            root_id: None,
        });
    }
    crumbs
}

/// Honest comparison dimension for Find Similar (doc §63): images compare
/// by visual pHash, videos by scene keyframes, everything else by text
/// SimHash. Never a blended percentage.
fn similar_dimension_for(kind: &str, path: &str) -> &'static str {
    if filters::is_image_path(path) {
        "相似画面"
    } else if kind == "video" || filters::is_video_path(path) {
        "相似场景"
    } else {
        "相似文本"
    }
}

/// Number of gallery columns for a given content width (doc §23.2): a fixed
/// rules grid, clamped to [`GALLERY_MAX_COLS`]; degenerate/negative widths
/// yield a single column so the grid never divides by zero.
fn gallery_cols_for(width: f32) -> usize {
    if width.is_nan() || width <= 0.0 {
        return 1;
    }
    (((width + GALLERY_GAP) / (GALLERY_CELL_W + GALLERY_GAP))
        .floor()
        .max(1.0) as usize)
        .min(GALLERY_MAX_COLS)
}

/// §26 per-source status line: online/offline, watcher health and indexed
/// count. `needs_reconcile` (a pending full rescan) outranks the watcher
/// state because it tells the user the numbers may be stale.
fn source_status_line(root: &ps_ipc::RootStatus) -> String {
    let mut out = String::with_capacity(32);
    out.push_str(if root.offline { "离线" } else { "在线" });
    if root.needs_reconcile {
        out.push_str(" · 待重扫");
    } else if !root.offline && root.watcher_alive {
        out.push_str(" · 监视中");
    }
    out.push_str(&format!(" · 已索引 {}", root.indexed_files));
    out
}

/// §26 bounded per-source detail lines (at most two): a permission-denied
/// hint and this-session hash stats. Empty when the source is healthy.
fn source_status_details(root: &ps_ipc::RootStatus) -> Vec<String> {
    let mut details = Vec::with_capacity(2);
    if root.permission_denied_skipped > 0 {
        details.push(format!(
            "{} 个文件因权限被跳过（见后端日志）",
            root.permission_denied_skipped
        ));
    }
    if root.hash_computes > 0 || root.hash_reuses > 0 {
        details.push(format!(
            "本次会话：内容哈希 计算 {} · 复用 {}",
            root.hash_computes, root.hash_reuses
        ));
    }
    details
}

fn note_latency_first(slot: &AtomicU64, armed: bool) {
    if armed && slot.load(Ordering::Relaxed) == 0 {
        slot.store(clock_micros(), Ordering::Relaxed);
    }
}

/// Virtualization counters for the WinAPI harness (scenario SC).
///
/// They prove the result list really is virtualized *live*, rather than only
/// in the unit tests: `FRAME_ROWS` is how many line widgets the most recent
/// painted frame built, `FRAME_TOP` is the index of the first of them and
/// `FRAME_PLAN` is the size of the (capped) plan they were cut from. Posted
/// wheels move `FRAME_TOP` while `FRAME_ROWS` stays bounded, which is exactly
/// what doc SS47.2 asks us to demonstrate. Like the frame counters these never
/// go through the window title - see [`UI_PASS_FRAMES`].
static FRAME_ROWS: AtomicU64 = AtomicU64::new(0);
static FRAME_TOP: AtomicU64 = AtomicU64::new(0);
static FRAME_PLAN: AtomicU64 = AtomicU64::new(0);

/// Publishes one virtualized frame. Called from the paint pass, so it only
/// touches relaxed atomics and never allocates.
fn note_frame_lines(rows: usize, top: usize, plan: usize) {
    FRAME_ROWS.store(rows as u64, Ordering::Relaxed);
    FRAME_TOP.store(top as u64, Ordering::Relaxed);
    FRAME_PLAN.store(plan as u64, Ordering::Relaxed);
}

/// Reads [`FRAME_ROWS`]: lines built by the most recent painted frame.
fn frame_rows() -> u64 {
    FRAME_ROWS.load(Ordering::Relaxed)
}

/// Reads [`FRAME_TOP`]: index of the first line of that frame.
fn frame_top() -> u64 {
    FRAME_TOP.load(Ordering::Relaxed)
}

/// Reads [`FRAME_PLAN`]: rendered lines in that frame's capped plan.
fn frame_plan() -> u64 {
    FRAME_PLAN.load(Ordering::Relaxed)
}

/// Reads [`UI_HIDDEN_PASSES`].
fn ui_hidden_passes() -> u64 {
    UI_HIDDEN_PASSES.load(Ordering::Relaxed)
}

mod drv {
    /// Duplicate-group timer that is already due, i.e. a zero-delay repaint.
    pub const DUP_DUE: u32 = 1 << 0;
    /// Duplicate-group timer still counting down.
    pub const DUP_TIMER: u32 = 1 << 1;
    /// Native Shell menu is tracking, or its STA thread has not settled.
    pub const SHELL_BUSY: u32 = 1 << 2;
    /// Doc SS82 verb probe reply has not arrived yet.
    pub const VERBS_PENDING: u32 = 1 << 3;
    /// Native folder picker dialog is still open on its own thread.
    pub const PICKER_BUSY: u32 = 1 << 4;
    /// A query generation is still streaming.
    pub const QUERY_IN_FLIGHT: u32 = 1 << 5;
    /// Thumbnail decodes outstanding.
    pub const THUMBS_BUSY: u32 = 1 << 6;
    /// Backend is down, so the reconnect probe owns the cadence.
    pub const BACKEND_DOWN: u32 = 1 << 7;
    /// Launcher reveal animation still in flight (SS7.2 growth frames).
    pub const REVEAL: u32 = 1 << 8;
    /// Settings is open and owns a bounded status-refresh timer.
    pub const SETTINGS_STATUS: u32 = 1 << 9;
    /// Every defined bit; anything outside it is an instrumentation bug.
    pub const ALL: u32 = DUP_DUE
        | DUP_TIMER
        | SHELL_BUSY
        | VERBS_PENDING
        | PICKER_BUSY
        | QUERY_IN_FLIGHT
        | THUMBS_BUSY
        | BACKEND_DOWN
        | REVEAL
        | SETTINGS_STATUS;
}

/// Decodes the repaint-driver bit set into short stable names, in bit order.
///
/// Unknown bits collapse into one `?` so a mask that was never filled in cannot
/// silently read as "no driver".
fn driver_labels(bits: u32) -> Vec<&'static str> {
    let table: [(u32, &'static str); 10] = [
        (drv::DUP_DUE, "dup-due"),
        (drv::DUP_TIMER, "dup"),
        (drv::SHELL_BUSY, "shell"),
        (drv::VERBS_PENDING, "verbs"),
        (drv::PICKER_BUSY, "picker"),
        (drv::QUERY_IN_FLIGHT, "query"),
        (drv::THUMBS_BUSY, "thumbs"),
        (drv::BACKEND_DOWN, "reconnect"),
        (drv::REVEAL, "reveal"),
        (drv::SETTINGS_STATUS, "settings-status"),
    ];
    let mut labels: Vec<&'static str> = table
        .iter()
        .filter(|(bit, _name)| bits & *bit != 0)
        .map(|(_bit, name)| *name)
        .collect();
    if bits & !drv::ALL != 0 {
        labels.push("?");
    }
    labels
}

/// The next bounded Settings status refresh deadline, saturating at `u64::MAX`.
const fn next_settings_status_refresh_ms(now_ms: u64) -> u64 {
    now_ms.saturating_add(SETTINGS_STATUS_REFRESH_MS)
}

/// Remaining delay until a refresh, never longer than the refresh period.
/// This prevents late frames from repeatedly resetting an already-due timer.
const fn settings_status_delay_ms(now_ms: u64, due_ms: u64) -> u64 {
    let remaining_ms = due_ms.saturating_sub(now_ms);
    if remaining_ms > SETTINGS_STATUS_REFRESH_MS {
        SETTINGS_STATUS_REFRESH_MS
    } else {
        remaining_ms
    }
}

/// Encodes pressed modifiers + a non-modifier egui `Key` into the canonical
/// chord string the hotkey parser understands (SS85). Returns `None` when the
/// key is itself a modifier (a bare chord needs one non-modifier key), or when
/// the key has no parser representation. Escape maps to the empty string (the
/// caller treats it as "cancel capture").
fn chord_from_key(ui: &egui::Ui, key: egui::Key) -> Option<String> {
    if key == egui::Key::Escape {
        return Some(String::new());
    }
    let key_name = match key {
        egui::Key::Space => "space",
        egui::Key::Enter => "enter",
        egui::Key::Tab => "tab",
        egui::Key::Backspace => "backspace",
        egui::Key::Delete => "delete",
        egui::Key::Insert => "insert",
        egui::Key::Home => "home",
        egui::Key::End => "end",
        egui::Key::PageUp => "pageup",
        egui::Key::PageDown => "pagedown",
        egui::Key::ArrowUp => "up",
        egui::Key::ArrowDown => "down",
        egui::Key::ArrowLeft => "left",
        egui::Key::ArrowRight => "right",
        egui::Key::Minus => "-",
        egui::Key::Equals => "=",
        egui::Key::OpenBracket => "[",
        egui::Key::CloseBracket => "]",
        egui::Key::Semicolon => ";",
        egui::Key::Quote => "'",
        egui::Key::Backtick => "`",
        egui::Key::Comma => ",",
        egui::Key::Period => ".",
        egui::Key::Slash => "/",
        egui::Key::Backslash => "\\",
        egui::Key::Num0 => "0",
        egui::Key::Num1 => "1",
        egui::Key::Num2 => "2",
        egui::Key::Num3 => "3",
        egui::Key::Num4 => "4",
        egui::Key::Num5 => "5",
        egui::Key::Num6 => "6",
        egui::Key::Num7 => "7",
        egui::Key::Num8 => "8",
        egui::Key::Num9 => "9",
        egui::Key::A => "a",
        egui::Key::B => "b",
        egui::Key::C => "c",
        egui::Key::D => "d",
        egui::Key::E => "e",
        egui::Key::F => "f",
        egui::Key::G => "g",
        egui::Key::H => "h",
        egui::Key::I => "i",
        egui::Key::J => "j",
        egui::Key::K => "k",
        egui::Key::L => "l",
        egui::Key::M => "m",
        egui::Key::N => "n",
        egui::Key::O => "o",
        egui::Key::P => "p",
        egui::Key::Q => "q",
        egui::Key::R => "r",
        egui::Key::S => "s",
        egui::Key::T => "t",
        egui::Key::U => "u",
        egui::Key::V => "v",
        egui::Key::W => "w",
        egui::Key::X => "x",
        egui::Key::Y => "y",
        egui::Key::Z => "z",
        egui::Key::F1 => "f1",
        egui::Key::F2 => "f2",
        egui::Key::F3 => "f3",
        egui::Key::F4 => "f4",
        egui::Key::F5 => "f5",
        egui::Key::F6 => "f6",
        egui::Key::F7 => "f7",
        egui::Key::F8 => "f8",
        egui::Key::F9 => "f9",
        egui::Key::F10 => "f10",
        egui::Key::F11 => "f11",
        egui::Key::F12 => "f12",
        _ => return None,
    };
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    let mods = ui.input(|i| i.modifiers);
    if mods.ctrl {
        parts.push("ctrl");
    }
    if mods.alt {
        parts.push("alt");
    }
    if mods.shift {
        parts.push("shift");
    }
    if mods.command {
        parts.push("win");
    }
    parts.push(key_name);
    Some(parts.join("+"))
}

/// Max Related rows rendered per section (time / versions): bounded UI,
/// with the total count shown so "more" is still discoverable.
const RELATION_ROWS_MAX: usize = 6;

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        endpoint: String,
        egui_ctx: egui::Context,
        tray: Option<TrayIcon>,
        tray_menu: Vec<(MenuId, SystemEvent)>,
        hotkey_rx: mpsc::Receiver<()>,
        hotkey: Option<hotkey::GlobalHotkey>,
        hotkey_tx: mpsc::SyncSender<()>,
        settings: settings::GuiSettings,
        data_dir: PathBuf,
        saved_store: saved::SavedStore,
        recent_store: recent::RecentStore,
        snippet_store: snippets::SnippetStore,
        template_store: templates::TemplateStore,
    ) -> Self {
        #[cfg(windows)]
        // The harness thread starts before this context exists, so the
        // synthetic pointer feed can only get its wake channel from here.
        winapi::bind_pointer_context(&egui_ctx);
        // Event-driven IPC wake (doc 8.5 first-batch budget): both workers push
        // one repaint with every answer, so a batch is visible the moment it
        // lands instead of on the next drain tick. `note_repaint_arm` leaves the
        // token that lets scenario T charge such a pass to the app, matching the
        // other wake bridges.
        let ipc_wake = egui_ctx.clone();
        let ipc_endpoint = endpoint.clone();
        let ipc = ipc::IpcClient::start_with_wake(
            endpoint,
            Some(std::sync::Arc::new(move || {
                note_repaint_arm();
                ipc_wake.request_repaint();
            })),
        );

        // --- Event-driven wake bridges (blocking receivers, §30.1). ---
        let (sys_tx, sys_rx) = mpsc::sync_channel(32);
        let wake = egui_ctx.clone();
        let sys_tx_hotkey = sys_tx.clone();
        std::thread::Builder::new()
            .name("ps-gui-hotkey-bridge".into())
            .spawn(move || {
                while hotkey_rx.recv().is_ok() {
                    WAKE_BRIDGE_PINGS.fetch_add(1, Ordering::Relaxed);
                    note_repaint_arm();
                    wake.request_repaint();
                    let _ = sys_tx_hotkey.try_send(SystemEvent::HotkeyToggle);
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
                        // ≤ 7 items: a linear scan beats a map here and keeps
                        // MenuId free of a Hash requirement.
                        let Some(event) = tray_menu
                            .iter()
                            .find(|(id, _)| *id == ev.id)
                            .map(|(_, event)| *event)
                        else {
                            continue;
                        };
                        WAKE_BRIDGE_PINGS.fetch_add(1, Ordering::Relaxed);
                        note_repaint_arm();
                        wake.request_repaint();
                        let _ = menu_sys.try_send(event);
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
                            WAKE_BRIDGE_PINGS.fetch_add(1, Ordering::Relaxed);
                            note_repaint_arm();
                            wake.request_repaint();
                            let _ = tray_sys.try_send(SystemEvent::TrayToggle);
                        }
                    }
                })
                .expect("spawn tray bridge");
        }

        let smoke_mode = std::env::var("PS_GUI_WINAPI_SMOKE").unwrap_or_default() == "1";
        set_key_latency_enabled(smoke_mode);
        // §26: Windows paths compare case-insensitively; the rule set is
        // canonicalized and hard-bounded inside `Exclusions`.
        let exclusions = Exclusions::new(&settings.exclude_dirs, cfg!(windows));
        let autostart_active = autostart::status().unwrap_or(false);
        let dupgate = dupgate::DupGate::new(dupgate::HoverExpand::from_millis_option(
            settings.duplicate_hover_ms,
        ));
        let native_menu = shellmenu::native_menu_supported();
        // Settings dialog owns a bounded command queue to the main thread; the
        // panel state itself is shared with the Settings viewport (SS 2 windows).
        let (settings_cmd_tx, settings_cmd_rx) = mpsc::sync_channel(settings_panel::CMD_QUEUE);
        let settings_panel = Arc::new(Mutex::new(settings_panel::Panel::new(settings_cmd_tx)));
        let (window_state, window_state_warning) = window_state::WindowState::load(&data_dir);
        if let Some(warning) = window_state_warning {
            eprintln!("ps-gui: {warning}");
        }
        let (restored_sessions, search_sessions_warning) = SearchSessionStore::load(&data_dir);
        if let Some(warning) = search_sessions_warning {
            eprintln!("ps-gui: {warning}");
        }
        let (file_buffer_store, file_buffer_warning) = FileBufferStore::load(&data_dir);
        if let Some(warning) = file_buffer_warning {
            eprintln!("ps-gui: {warning}");
        }
        // §28 first-run state: derived before `settings` moves into the App.
        // Smoke runs stay deterministic — they measure the launcher geometry
        // and never touch the user's real settings, so the onboarding window
        // is skipped there without persisting anything.
        let onboarding = !smoke_mode && !settings.onboarding_done;
        let mut app = Self {
            egui_ctx,
            ipc,
            next_tag: 1,
            pending: HashMap::new(),
            daemon_capabilities: Vec::new(),
            model_status: None,
            sys_rx,
            _hotkey: hotkey,
            tray,
            quit_requested: false,
            settings_panel,
            settings_cmd_rx,
            window_shown: true,
            query_draft: String::new(),
            issued_query: String::new(),
            search_dirty: false,
            search_inflight: None,
            coalesce_until: None,
            coalesce_armed_at: None,
            coalesce_wait_ms: None,
            search_dispatched_at: None,
            search_last_dispatch_at: None,
            search_first_frame_ms: None,
            pass_worst_ms: 0,
            query_generation: 0,
            filters: filters::TypeFilter::All,
            meta_filter: filters::MetaFilter::default(),
            overlay_panel: None,
            overlay_runtime: None,
            overlay_position: None,
            filter_size_min_mb: String::new(),
            filter_size_max_mb: String::new(),
            filter_time_start: String::new(),
            filter_time_end: String::new(),
            query_builder: query_builder::Builder::default(),
            builder_name_applied: None,
            builder_expr_applied: None,
            runner: QueryRunner::new(50),
            ipc_endpoint,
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
            scroll_offset_px: 0.0,
            last_selection: None,
            preview_gate: preview::PreviewGate::new(preview::DEFAULT_SETTLE_MS),
            preview_item: None,
            preview_texture: None,
            preview_loading: false,
            roots: Vec::new(),
            index_status: None,
            status_text: "正在连接索引服务…".into(),
            workspace: Workspace::Launcher,
            inspector_tab: InspectorTab::Preview,
            focus_search: true,
            pending_select_all: false,
            action_panel: false,
            action_panel_state: action_panel::PanelState::default(),
            quick_look: false,
            tag_prompt: false,
            tag_prompt_draft: String::new(),
            add_root_input: String::new(),
            folder_picker: picker::Picker::new(),
            picker_note: String::new(),
            picker_note_for: None,
            reveal: launcher::RevealAnim::default(),
            launcher_pos: None,
            launcher_inner_h: None,
            launcher_inner_retries: 0,
            overlay_demand_h: 0.0,
            settings,
            autostart_active,
            autostart_refresh_at_ms: 0,
            data_dir,
            saved_store,
            save_open: false,
            save_name_draft: String::new(),
            saved_applied: None,
            saved_status: None,
            snippet_store,
            snippet_open: false,
            snippet_name_draft: String::new(),
            snippet_applied: None,
            snippet_status: None,
            template_store,
            template_open: false,
            template_name_draft: String::new(),
            template_selected: None,
            template_values: Vec::new(),
            smart_collections: Vec::new(),
            smart_collections_loading: false,
            smart_open: false,
            smart_name_draft: String::new(),
            smart_selected: None,
            smart_status: None,
            template_status: None,
            similar: None,
            similar_generation: 0,
            rel_window: TimeWindow::default(),
            time_neighbors: None,
            time_neighbors_generation: 0,
            recent: recent_store,
            window_state,
            window_state_dirty: false,
            window_state_saved_at: None,
            drop_similar: None,
            onboarding,
            onboarding_presets: [true, true, true, true, false],
            onboarding_paths: onboarding_preset_paths(),
            filters_revealed: false,
            file_note: None,
            file_note_path: None,
            file_note_title_draft: String::new(),
            file_note_body_draft: String::new(),
            file_note_editing: false,
            file_note_loading: false,
            file_note_saving: false,
            collections: Vec::new(),
            collections_loading: false,
            collection_draft_title: String::new(),
            collection_draft_description: String::new(),
            collection_creating: false,
            collection_viewing: None,
            collection_files: Vec::new(),
            collection_files_loading: false,
            file_collections: Vec::new(),
            file_collections_path: None,
            file_collections_loading: false,
            file_collection_pick: None,
            schedules: Vec::new(),
            schedules_loading: false,
            schedule_title_draft: String::new(),
            schedule_start_draft: String::new(),
            schedule_end_draft: String::new(),
            schedule_note_draft: String::new(),
            schedule_creating: false,
            file_buffer: file_buffer_store,
            file_buffer_tag: String::new(),
            file_buffer_open: false,
            search_sessions: restored_sessions,
            pending_add_to_new: None,
            gallery: false,
            details: false,
            timeline: false,
            gallery_cols: 0,
            smoke_zones: HashMap::new(),
            sort_popup_open: false,
            sort_mode: query::SortMode::Relevance,
            sortmeta: sortmeta::SortMetaStore::new(),
            hotkey_tx,
            exclusions,
            dupgate,
            active: active::ActiveOwner::default(),
            hover_row: None,
            hover_child: None,
            window_focused: false,
            selected_child: None,
            menu_open: false,
            menu_opens: 0,
            menu_pos: egui::Pos2::ZERO,
            menu_nav: menu::MenuNav::new(native_menu),
            menu_path: None,
            menu_name: None,
            // Pre-warm ShellMenu: the STA thread + hidden host window setup
            // is ~100-300 ms on first use; doing it at startup keeps the
            // first system context menu fast.
            shell_menu: if shellmenu::native_menu_supported() {
                shellmenu::ShellMenu::new().ok()
            } else {
                None
            },
            // Pre-warm ShellOps: the thread spawn + COM init is ~50-200 ms on
            // first use; doing it at startup keeps the first right-click snappy.
            shell_ops: shell_ops::ShellOps::new().ok(),

            index_paused: false,
            verbs_probe: None,
            smoke_mode,
            last_title: String::new(),
            reveal_calls: 0,
            reveal_ok: 0,
            reveal_err: None,
            repaint_drivers: 0,
        };
        // The app boots directly into the Launcher workspace, which never
        // passes through set_workspace/show_window, so arm the OS no-drag
        // subclass here (SS: the floating box is placed by the app, never
        // dragged by hand).
        #[cfg(windows)]
        winapi::set_launcher_drag_locked(true);
        // Restore persisted Full Search view state (doc §43.1): view mode
        // and the last issued query. Smoke runs stay deterministic.
        app.gallery = app.window_state.gallery;
        app.details = app.window_state.details && !app.gallery;
        app.timeline = app.window_state.timeline;
        if app.timeline {
            app.gallery = false;
            app.details = false;
        }
        let has_restored_session = app
            .search_sessions
            .tabs
            .iter()
            .any(|session| session.pinned);
        if !app.smoke_mode && has_restored_session {
            app.query_draft = app.window_state.last_query.clone();
        }
        if !app.smoke_mode {
            let session = app.search_sessions.active().clone();
            app.query_draft = session.query;
            app.filters = session.type_filter;
            app.set_meta_filter(session.meta_filter);
            app.filter_time_start = session.filter_time_start;
            app.filter_time_end = session.filter_time_end;
            app.filter_size_min_mb = session.filter_size_min_mb;
            app.filter_size_max_mb = session.filter_size_max_mb;
            app.sort_mode = session.sort_mode;
            app.gallery = session.gallery;
            app.details = session.details && !session.gallery;
            app.timeline = false;
            app.last_selection = session.selected_id;
        }
        app.refresh_network();
        app
    }

    // ---------- tags / sends ----------

    fn search_options(&self) -> ps_ipc::SearchOptions {
        ps_ipc::SearchOptions {
            fuzzy: self.settings.fuzzy_search,
            semantic: self.settings.semantic_search,
        }
    }

    fn next_tag(&mut self) -> u64 {
        self.next_tag = self.next_tag.wrapping_add(1).max(1);
        self.next_tag
    }

    /// Sends an auxiliary one-shot job through the bounded pending table.
    fn send_aux(&mut self, pending: Pending, request: Request) -> bool {
        if self.pending.len() >= MAX_IN_FLIGHT {
            self.error_line = Some("请求队列已满，稍后重试".into());
            return false;
        }
        let tag = self.next_tag();
        self.pending.insert(tag, pending);
        let queued = self.ipc.send(tag, ipc::JobKind::One, request);
        if !queued {
            self.pending.remove(&tag);
            self.error_line = Some("请求队列已满，稍后重试".into());
        }
        queued
    }

    fn send_search(&mut self, generation: u64, kind: ipc::JobKind, request: Request) {
        if self.pending.len() >= MAX_IN_FLIGHT {
            self.error_line = Some("请求队列已满，稍后重试".into());
            return;
        }
        let tag = self.next_tag();
        self.pending.insert(tag, Pending::Search { generation });
        let queued = match kind {
            // Streaming searches carry the generation so the worker can skip
            // one that is already stale instead of running it first (§8.5).
            ipc::JobKind::Stream => self.ipc.send_search(tag, request, generation),
            ipc::JobKind::One => self.ipc.send(tag, ipc::JobKind::One, request),
        };
        if !queued {
            self.pending.remove(&tag);
            self.error_line = Some("请求队列已满，稍后重试".into());
            return;
        }
        self.search_inflight = Some((tag, 0));
        self.search_dispatched_at = Some(Instant::now());
        self.search_last_dispatch_at = Some(Instant::now());
        self.search_first_frame_ms = None;
        self.pass_worst_ms = 0;
        // Safety net only: the worker wakes the App per frame and
        // `after_results` asks for the pass that paints it. A hidden window
        // must not arm a timer (or keep an old stream alive just for a UI
        // update); showing the window is the explicit resume event.
        if !self.is_hidden(&self.egui_ctx) {
            self.egui_ctx.request_repaint_after(IPC_SAFETY_POLL);
        }
    }

    /// Stamps dispatch -> first reply frame once per search (smoke band `ff`).
    fn stamp_first_frame(&mut self) {
        let Some(started) = self.search_dispatched_at.take() else {
            return;
        };
        let elapsed = started.elapsed().as_millis();
        self.search_first_frame_ms = Some(usize::try_from(elapsed).unwrap_or(usize::MAX));
        note_latency(&LAT_FIRST_FRAME, self.smoke_mode);
    }

    /// Drops interest in the running search and asks the daemon to stop it.
    /// The cancel rides the auxiliary connection on purpose: the search
    /// connection is mid-stream and the daemon reads one request at a time per
    /// connection, so it could never see a cancel sent over the busy one.
    /// A not-yet-started stream (id 0) is handled by the `StreamStarted` arm.
    fn supersede_search(&mut self) {
        let Some((stale_tag, stale_id)) = self.search_inflight.take() else {
            return;
        };
        self.pending.remove(&stale_tag);
        if stale_id != 0 {
            self.ipc.cancel_search(stale_id);
        }
    }

    fn mark_search_dirty(&mut self, force: bool) {
        self.search_dirty = true;
        let hidden = self.is_hidden(&self.egui_ctx);
        let coalesce_ms = self.settings.search_coalesce_ms;
        if force || coalesce_ms == 0 {
            self.coalesce_until = None;
            self.coalesce_armed_at = None;
            if !hidden {
                self.egui_ctx.request_repaint();
            }
            return;
        }
        // The deadline owns the wake-up. A visible launcher that nobody else
        // touches only repaints because of us, so without this one-shot the
        // settled draft would wait for an unrelated frame and blow the doc 4
        // first-batch budget (the harness clock starts at the last keystroke).
        let now = Instant::now();
        // A fresh window owns a fresh start stamp; a live window keeps the stamp
        // it was armed with, exactly like it keeps its own deadline. The test
        // mirrors `coalesce_deadline` so the stamp and the window cannot drift.
        if self.coalesce_until.is_none_or(|until| until <= now) {
            self.coalesce_armed_at = Some(now);
        }
        let until = coalesce_deadline(now, self.coalesce_until, coalesce_ms);
        self.coalesce_until = Some(until);
        if !hidden {
            self.egui_ctx
                .request_repaint_after(until.saturating_duration_since(now));
        }
    }

    /// Centralizes filter restoration so an empty restored filter cannot
    /// leave a stale "applied snippet" indicator behind.
    fn set_meta_filter(&mut self, filter: filters::MetaFilter) {
        if !filter.is_active() {
            self.snippet_applied = None;
        }
        self.meta_filter = filter;
    }

    // ---------- search dispatch ----------

    fn maybe_dispatch_search(&mut self) {
        if !self.search_dirty {
            return;
        }
        if let Some(until) = self.coalesce_until {
            let now = Instant::now();
            if now < until {
                self.egui_ctx
                    .request_repaint_after(until.saturating_duration_since(now));
                return;
            }
        }
        self.coalesce_until = None;
        self.coalesce_wait_ms = self
            .coalesce_armed_at
            .take()
            .map(|armed| usize::try_from(armed.elapsed().as_millis()).unwrap_or(usize::MAX));
        // Anything still running belongs to an older query: stop it before the
        // new one is queued so it cannot hold the search worker hostage.
        self.supersede_search();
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
        // §43.1: remember the last issued query for the next Full Search run.
        let changed = self.window_state.set_last_query(&query);
        self.window_state_dirty |= changed;
        // Recent history: remember real user queries only when local history
        // is enabled; harness runs (smoke_mode) must never pollute it.
        if !self.smoke_mode && self.settings.use_local_history && self.recent.record_query(&query) {
            self.persist_recent();
        }
        note_latency(&LAT_DISPATCH, self.smoke_mode);
        if self.smoke_mode {
            LAT_GENERATION.store(generation, Ordering::Relaxed);
        }
        self.search_dirty = false;
        self.clear_results();
        let top_k = self.runner.top_k();
        let (kind, request) = if self.effective_root_id().is_none()
            && !Self::needs_filtered_path(
                self.filters,
                self.meta_filter.is_active(),
                self.settings.hide_offline_roots,
                self.index_status.is_some(),
            ) {
            (
                ipc::JobKind::Stream,
                Request::StreamSearchOptions {
                    query: query.clone(),
                    top_k,
                    options: self.search_options(),
                },
            )
        } else {
            (
                ipc::JobKind::One,
                Request::SearchFilteredExpr {
                    query,
                    top_k,
                    filters: self.build_filters(),
                    filter_expr: self.builder_expr_applied.clone(),
                    options: self.search_options(),
                },
            )
        };
        self.send_search(generation, kind, request);
    }

    /// Clears per-generation UI (preview, quick look, thumbs) after a fresh
    /// query begins or empties.
    fn clear_results(&mut self) {
        // A fresh query invalidates the Find-Similar breadcrumb session: the
        // underlying result stream it was browsing no longer exists (§62).
        self.similar = None;
        self.preview_item = None;
        self.preview_texture = None;
        self.preview_loading = false;
        self.quick_look = false;
        self.action_panel = false;
        // A menu opened against a previous query targets stale state (§20).
        self.close_menu();
        self.selected_child = None;
        self.hover_row = None;
        self.hover_child = None;
        self.scroll_target_row = Some(0);
        self.scroll_offset_px = 0.0;
        self.last_selection = self.runner.selected_id();
        self.preview_gate.reset();
        self.preview_texture = None;
        self.prune_thumbs();
        // Related-panel mtime cache is per-result-stream: a fresh query
        // invalidates every stat (paths/ids may not repeat).
        self.prune_thumbs();
        self.update_title();
    }

    fn capture_search_session(&mut self) {
        let session = self.search_sessions.active_mut();
        session.query = self.query_draft.clone();
        session.type_filter = self.filters;
        session.meta_filter = self.meta_filter.clone();
        session.filter_time_start = self.filter_time_start.clone();
        session.filter_time_end = self.filter_time_end.clone();
        session.filter_size_min_mb = self.filter_size_min_mb.clone();
        session.filter_size_max_mb = self.filter_size_max_mb.clone();
        session.builder = self.query_builder.clone();
        session.builder_name_applied = self.builder_name_applied.clone();
        session.builder_expr_applied = self.builder_expr_applied.clone();
        session.sort_mode = self.sort_mode;
        session.gallery = self.gallery;
        session.details = self.details;
        session.timeline = self.timeline;
        session.selected_id = self.runner.selected_id();
        session.similar_pivot = self.similar.as_ref().map(|similar| similar.source.clone());
    }

    fn apply_search_session(&mut self) {
        let session = self.search_sessions.active().clone();
        self.query_draft = session.query;
        self.filters = session.type_filter;
        self.set_meta_filter(session.meta_filter);
        self.filter_time_start = session.filter_time_start;
        self.filter_time_end = session.filter_time_end;
        self.filter_size_min_mb = session.filter_size_min_mb;
        self.filter_size_max_mb = session.filter_size_max_mb;
        self.query_builder = session.builder;
        self.builder_name_applied = session.builder_name_applied;
        self.builder_expr_applied = session.builder_expr_applied.clone();
        self.sort_mode = session.sort_mode;
        self.gallery = session.gallery;
        self.details = session.details && !session.gallery;
        self.timeline = session.timeline && !session.gallery && !self.details;
        self.issued_query.clear();
        self.clear_results();
        self.last_selection = session.selected_id;
        self.search_dirty = true;
        if let Some(pivot) = session.similar_pivot {
            self.start_similar_pivot(pivot);
        }
        self.egui_ctx.request_repaint();
    }

    fn switch_search_session(&mut self, index: usize) {
        if index == self.search_sessions.active_index() {
            return;
        }
        self.capture_search_session();
        self.search_sessions.select(index);
        self.apply_search_session();
    }

    /// Switches among the three Full Search views. The window-level flags are
    /// kept mutually exclusive here so legacy Gallery persisted state and a
    /// future legacy Details flag cannot both claim the results column.
    /// Four-view mutual exclusion: Timeline > Gallery > Details > List. The
    /// state machine is the only way to switch result presentation.
    fn set_result_view_with_timeline(&mut self, gallery: bool, details: bool, timeline: bool) {
        self.timeline = timeline;
        self.gallery = gallery && !timeline;
        self.details = details && !timeline && !self.gallery;
        let gallery_changed = self.window_state.set_gallery(self.gallery);
        let details_changed = self.window_state.set_details(self.details);
        let timeline_changed = self.window_state.set_timeline(self.timeline);
        self.window_state_dirty |= gallery_changed || details_changed || timeline_changed;
        self.scroll_target_row = None;
        self.egui_ctx.request_repaint();
    }

    fn new_search_session(&mut self) {
        self.capture_search_session();
        if let Err(error) = self.search_sessions.create() {
            self.error_line = Some(error.to_string());
            return;
        }
        self.apply_search_session();
        self.focus_search = true;
    }

    fn close_search_session(&mut self) {
        if !self.search_sessions.close_active() {
            self.status_text = "至少保留一个搜索会话".to_owned();
            return;
        }
        self.apply_search_session();
        if let Err(error) = SearchSessionStore.save(&self.data_dir, &self.search_sessions) {
            self.error_line = Some(format!("保存固定搜索会话失败: {error}"));
        }
    }

    fn toggle_search_session_pin(&mut self) {
        self.capture_search_session();
        let pinned = !self.search_sessions.active().pinned;
        self.search_sessions.active_mut().pinned = pinned;
        if let Err(error) = SearchSessionStore.save(&self.data_dir, &self.search_sessions) {
            self.error_line = Some(format!("保存固定搜索会话失败: {error}"));
            return;
        }
        self.status_text = if pinned {
            "已固定当前搜索会话，重启后会恢复".to_owned()
        } else {
            "已取消固定搜索会话".to_owned()
        };
    }

    fn search_session_bar(&mut self, ui: &mut egui::Ui) {
        let labels = self.search_sessions.labels();
        let active_index = self.search_sessions.active_index();
        let active_pinned = self.search_sessions.active().pinned;
        let mut selected: Option<usize> = None;
        let mut new_session = false;
        let mut close_session = false;
        let mut toggle_pin = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("会话").strong().size(11.5));
            for (index, label) in labels.iter().enumerate() {
                let response = ui.selectable_label(index == active_index, label);
                if response.clicked() {
                    selected = Some(index);
                }
            }
            let pin_label = if active_pinned { "★" } else { "☆" };
            if ui
                .button(pin_label)
                .on_hover_text(if active_pinned {
                    "取消固定当前搜索会话"
                } else {
                    "固定当前搜索会话，重启后会恢复"
                })
                .clicked()
            {
                toggle_pin = true;
            }
            if ui
                .add_enabled(self.search_sessions.can_create(), egui::Button::new("+"))
                .clicked()
            {
                new_session = true;
            }
            if ui
                .add_enabled(labels.len() > 1, egui::Button::new("×"))
                .clicked()
            {
                close_session = true;
            }
        });
        if let Some(index) = selected {
            self.switch_search_session(index);
        }
        if new_session {
            self.new_search_session();
        }
        if close_session {
            self.close_search_session();
        }
        if toggle_pin {
            self.toggle_search_session_pin();
        }
    }

    /// Switches the Full Search result order (doc §16). Changing the mode is
    /// the user's explicit interaction, so it re-sorts immediately (even over
    /// a frozen batch) and kicks off background metadata for the current
    /// window when the new mode needs it.
    fn set_sort_mode(&mut self, mode: query::SortMode) {
        if self.sort_mode == mode {
            return;
        }
        self.sort_mode = mode;
        self.resort_results();
        self.scroll_target_row = None;
        self.egui_ctx.request_repaint();
    }

    /// Requests live metadata for indexed files and re-sorts the visible
    /// window by the current mode. Empty runners are the only no-op.
    fn resort_results(&mut self) {
        if self.runner.is_empty() {
            return;
        }
        let hits: Vec<(u64, String)> = self
            .runner
            .hits()
            .iter()
            .filter(|hit| hit.kind == "file")
            .map(|hit| (hit.object_id, hit.path.clone()))
            .collect();
        for (id, path) in hits {
            self.sortmeta.request(id, std::path::Path::new(&path));
        }
        let mode = self.sort_mode;
        let changed = self.runner.resort(mode, |id| self.sortmeta.get(id));
        if changed {
            self.egui_ctx.request_repaint();
        }
    }

    fn after_results(&mut self) {
        self.resort_results();
        if self.runner.selected_id().is_none() && !self.runner.is_empty() {
            self.runner.select_first_soft();
        }
        // §13.4: a new round cancels every temporary expansion and forgets
        // groups that are no longer on screen (bounded state, §15).
        self.dupgate.on_generation(self.runner.generation());
        self.dupgate.prune(
            self.runner
                .hits()
                .iter()
                .take(views::MAX_PARENT_LINES)
                .map(|hit| hit.object_id),
        );
        self.prune_thumbs();
        self.update_title();
        if !self.is_hidden(&self.egui_ctx) {
            note_repaint_arm();
            self.egui_ctx.request_repaint();
        }
    }

    /// §26 Exclude directories filter returned hits inside the GUI (documented
    /// gap: the daemon has no exclude concept yet). No rules → no copy.
    fn filter_hits(&self, hits: Vec<ps_ipc::SearchHit>) -> Vec<ps_ipc::SearchHit> {
        if self.exclusions.is_empty() {
            return hits;
        }
        hits.into_iter()
            .filter(|hit| !self.exclusions.is_excluded(std::path::Path::new(&hit.path)))
            .collect()
    }

    // ---------- IPC reply routing ----------

    fn pump_ipc(&mut self) {
        while let Some(reply) = self.ipc.try_recv() {
            match reply {
                ipc::JobReply::One { tag, result } => {
                    if self.search_inflight.is_some_and(|(t, _)| t == tag) {
                        self.search_inflight = None;
                    }
                    let Some(pending) = self.pending.remove(&tag) else {
                        continue;
                    };
                    if matches!(pending, Pending::Search { .. }) {
                        self.stamp_first_frame();
                    }
                    match result {
                        Ok(response) => self.apply_one(pending, response),
                        Err(e) => {
                            if matches!(pending, Pending::DropSimilar { .. }) {
                                self.drop_similar = None;
                            }
                            self.backend_down = true;
                            self.error_line = Some(e);
                        }
                    }
                }
                ipc::JobReply::StreamStarted { tag, request_id } => {
                    if self.search_inflight == Some((tag, 0)) {
                        self.search_inflight = Some((tag, request_id));
                    } else if !self.pending.contains_key(&tag) {
                        // Superseded before the id landed: cancel immediately so
                        // the daemon stops working on a query nobody reads.
                        self.ipc.cancel_search(request_id);
                    }
                }
                ipc::JobReply::Stream {
                    tag,
                    result,
                    terminal,
                } => {
                    // Frames of a superseded query land nowhere: the fresh
                    // query owns the slot, and QueryRunner would reject the
                    // stale generation anyway.
                    let Some(Pending::Search { generation }) = self.pending.get(&tag) else {
                        continue;
                    };
                    let generation = *generation;
                    self.stamp_first_frame();
                    match result {
                        Ok(Response::StreamBatch {
                            phase,
                            hits,
                            evidence,
                            ..
                        }) => {
                            self.backend_down = false;
                            let rank = match phase {
                                ps_ipc::StreamPhase::Start => None,
                                ps_ipc::StreamPhase::Lexical => Some(RankState::Lexical),
                                ps_ipc::StreamPhase::Fused => Some(RankState::Fused),
                            };
                            if let Some(rank) = rank {
                                let hits = zip_evidence(hits, evidence);
                                self.runner
                                    .apply_batch(generation, rank, self.filter_hits(hits));
                            }
                        }
                        Ok(Response::Error { message }) => {
                            self.error_line = Some(Self::friendly_backend_message(&message));
                        }
                        Ok(_) => {}
                        Err(e) => {
                            self.backend_down = true;
                            self.error_line = Some(Self::friendly_backend_message(&e));
                        }
                    }
                    if terminal {
                        self.pending.remove(&tag);
                        if self.search_inflight.is_some_and(|(t, _)| t == tag) {
                            self.search_inflight = None;
                        }
                        self.after_results();
                    } else {
                        // Handled per frame rather than after the burst so a
                        // lexical batch is visible while the semantic phase is
                        // still running (§9.1); the next frame may already be
                        // on the wire, so ask for another pass.
                        self.after_results();
                    }
                }
            }
        }
    }

    fn apply_one(&mut self, pending: Pending, response: Response) {
        match (pending, response) {
            (Pending::Search { generation }, Response::SearchFound { hits, evidence, .. }) => {
                self.backend_down = false;
                let hits = self.filter_hits(zip_evidence(hits, evidence));
                self.runner
                    .apply_batch(generation, RankState::Lexical, hits.clone());
                self.runner.apply_batch(generation, RankState::Fused, hits);
                self.after_results();
            }
            (Pending::TimeNeighbors { generation }, Response::SimilarList { hits, .. }) => {
                self.backend_down = false;
                self.apply_time_neighbors(generation, hits);
            }
            (Pending::TimeNeighbors { generation }, Response::Error { message }) => {
                if let Some(state) = self.time_neighbors.as_mut()
                    && state.generation == generation
                {
                    state.loading = false;
                    state.error = Some(Self::friendly_backend_message(&message));
                }
                self.error_line = Some(Self::friendly_backend_message(&message));
            }
            (Pending::Similar { generation }, Response::SimilarList { hits, .. }) => {
                self.apply_similar(generation, hits);
            }
            (Pending::Similar { generation }, Response::PhotoSimilarList { hits, .. }) => {
                self.apply_similar(generation, hits);
            }
            (Pending::Similar { generation }, Response::VideoSimilarList { hits, .. }) => {
                self.apply_similar(generation, hits);
            }
            (Pending::Similar { generation }, Response::Error { message }) => {
                // Daemon refused the relation query: end the loading spinner
                // and surface the reason instead of hanging forever.
                if let Some(sim) = self.similar.as_mut()
                    && sim.generation == generation
                {
                    sim.loading = false;
                }
                self.error_line = Some(message);
            }
            (Pending::DropSimilar { path }, Response::SearchFound { hits, .. }) => {
                self.backend_down = false;
                self.drop_similar = None;
                // The drop was resolved against the live index: start the
                // same Find-Similar session the Inspector uses. The exact
                // path search may also surface other rows; only the dropped
                // path itself is a valid pivot.
                let target = hits
                    .into_iter()
                    .find(|hit| same_file_path(&hit.path, &path));
                match target {
                    Some(hit) => {
                        let item = preview_item_from_hit(&hit);
                        self.start_similar(&item);
                    }
                    None => {
                        self.error_line = Some("该文件尚未被索引，无法查找相似项".to_owned());
                    }
                }
            }
            (Pending::DropSimilar { path: _ }, Response::Error { message }) => {
                self.drop_similar = None;
                self.error_line = Some(message);
            }
            (Pending::Ping, Response::Pong { .. }) => {
                self.backend_down = false;
                self.error_line = None;
                self.reconnect_inflight = false;
                self.send_aux(
                    Pending::IndexControl {
                        action: IndexAction::SetIncludeHidden(self.settings.index_hidden_files),
                    },
                    Request::IndexControl {
                        action: IndexAction::SetIncludeHidden(self.settings.index_hidden_files),
                    },
                );
                self.send_aux(
                    Pending::IndexControl {
                        action: IndexAction::SetExcludeDirs(self.settings.exclude_dirs.clone()),
                    },
                    Request::IndexControl {
                        action: IndexAction::SetExcludeDirs(self.settings.exclude_dirs.clone()),
                    },
                );
                self.send_index_mode(self.settings.index_mode);
                self.refresh_network();
                self.send_aux(Pending::Capabilities, Request::Capabilities);
                self.send_aux(Pending::ModelStatus, Request::ModelStatus);
                self.mark_search_dirty(false);
            }
            (Pending::Ping, Response::Error { message }) => {
                self.backend_down = true;
                self.error_line = Some(Self::friendly_backend_message(&message));
                self.reconnect_inflight = false;
            }
            (Pending::RootList, Response::RootList { roots }) => {
                // Roots can arrive from any client with a non-canonical path
                // (a `..`-laden AddRoot), while hits are always indexed with
                // the canonical form; normalize once here so every downstream
                // comparison (Find Similar root id, 所在位置 crumbs, exclude
                // coverage) sees one representation (smoke scenario SI caught
                // the mismatch).
                self.roots = roots
                    .into_iter()
                    .map(|mut root| {
                        root.path = normalize_path_key(std::path::Path::new(&root.path));
                        root
                    })
                    .collect();
                self.refresh_status_text();
                self.sync_settings_panel();
            }
            (Pending::IndexStatus, Response::IndexInfo { status }) => {
                // Tray 暂停索引 keeps its label honest through daemon-side
                // changes too (§84).
                let include_hidden = status.include_hidden;
                self.index_paused = status.paused;
                self.settings.index_l2 = status.l2;
                self.settings.index_l2_clip = status.l2_clip;
                self.settings.index_video_frames = status.video_frames;
                self.settings.index_video_asr_seconds = status.video_asr_seconds;
                self.settings.index_concepts = status.concepts;
                self.settings.index_mode = status.index_mode;
                self.index_status = Some(status);
                self.settings.index_hidden_files = include_hidden;
                self.refresh_status_text();
                self.sync_settings_panel();
            }
            (Pending::Capabilities, Response::CapabilitiesList { capabilities }) => {
                self.daemon_capabilities = capabilities
                    .into_iter()
                    .take(MAX_DAEMON_CAPABILITIES)
                    .collect();
                self.send_index_mode(self.settings.index_mode);
                self.send_analysis_lanes();
                self.sync_settings_panel();
            }
            (Pending::ModelStatus, Response::ModelStatus { mut status }) => {
                status.bge.detail.truncate(MAX_MODEL_LANE_DETAIL);
                status.ocr.detail.truncate(MAX_MODEL_LANE_DETAIL);
                status.det.detail.truncate(MAX_MODEL_LANE_DETAIL);
                status.clip.detail.truncate(MAX_MODEL_LANE_DETAIL);
                status.vlm.detail.truncate(MAX_MODEL_LANE_DETAIL);
                status.asr.detail.truncate(MAX_MODEL_LANE_DETAIL);
                self.model_status = Some(status);
                self.sync_settings_panel();
            }
            (Pending::ClearPreviewCache, Response::Ack { .. }) => {
                self.set_settings_note("已清理 Preview cache".to_owned());
            }
            (Pending::ClearPreviewCache, Response::Error { message }) => {
                self.set_settings_note(Self::friendly_backend_message(&message));
            }
            (Pending::ClearNotes, Response::Ack { .. }) => {
                self.set_settings_note("已清理全部 Notes".to_owned());
            }
            (Pending::ClearNotes, Response::Error { message }) => {
                self.set_settings_note(Self::friendly_backend_message(&message));
            }
            (Pending::ClearBookmarks, Response::Ack { .. }) => {
                self.set_settings_note("已清理全部 Bookmarks".to_owned());
            }
            (Pending::ClearBookmarks, Response::Error { message }) => {
                self.set_settings_note(Self::friendly_backend_message(&message));
            }
            (Pending::BackupBusiness, Response::Ack { message }) => {
                self.set_settings_note(format!("业务数据备份完成: {message}"));
            }
            (Pending::BackupBusiness, Response::Error { message }) => {
                self.set_settings_note(Self::friendly_backend_message(&message));
            }
            (Pending::RestoreBusiness, Response::Ack { message }) => {
                self.set_settings_note(format!("业务数据恢复完成: {message}"));
            }
            (Pending::RestoreBusiness, Response::Error { message }) => {
                self.set_settings_note(Self::friendly_backend_message(&message));
            }
            (Pending::AddRoot, Response::Ack { message }) => {
                self.status_text = format!("已添加来源: {message}");
                self.set_scan_note(self.status_text.clone());
                self.refresh_network();
                self.sync_settings_panel();
            }
            (Pending::SetRoot { id, enabled }, Response::Ack { .. }) => {
                self.status_text =
                    format!("来源 #{id} 已{}", if enabled { "启用" } else { "停用" });
                self.set_scan_note(self.status_text.clone());
                self.refresh_network();
                self.sync_settings_panel();
            }
            (Pending::RemoveRoot { id }, Response::Ack { .. }) => {
                self.status_text = format!("已移除来源 #{id}");
                self.set_scan_note(self.status_text.clone());
                self.refresh_network();
                self.sync_settings_panel();
            }
            (Pending::IndexControl { action }, Response::Ack { .. }) => {
                self.status_text = match action {
                    IndexAction::Pause => "索引已暂停".to_owned(),
                    IndexAction::Resume => "索引已恢复".to_owned(),
                    IndexAction::RescanAll => "全面重扫已开始".to_owned(),
                    IndexAction::ReconcileRoot(id) => {
                        format!("根 {id} 校准已开始")
                    }
                    IndexAction::RescanRoot(id) => {
                        format!("根 {id} 重扫已开始")
                    }
                    IndexAction::SetIncludeHidden(include_hidden) => {
                        self.settings.index_hidden_files = include_hidden;
                        "隐藏文件索引策略已应用".to_owned()
                    }
                    IndexAction::SetExcludeDirs(ref rules) => {
                        self.settings.exclude_dirs = rules.clone();
                        self.exclusions =
                            Exclusions::new(&self.settings.exclude_dirs, cfg!(windows));
                        self.refresh_visible_results();
                        "排除目录策略已应用".to_owned()
                    }
                    IndexAction::SetIndexMode(mode) => {
                        self.settings.index_mode = mode;
                        format!("索引模式已切换为 {}", mode.tag())
                    }
                    IndexAction::SetAnalysisLanes { .. } => "内容分析通道已应用".to_owned(),
                };
                if matches!(action, IndexAction::Pause | IndexAction::Resume) {
                    self.index_paused = matches!(action, IndexAction::Pause);
                }
                if matches!(action, IndexAction::RescanAll) {
                    self.set_scan_note(self.status_text.clone());
                }
                self.refresh_network();
            }
            // doc §25.3 Inspector 备注: a reply for a superseded selection
            // (user already moved on) must not land on the new row, so it is
            // applied only when the tracked path still matches.
            (Pending::GetFileNote { path }, Response::FileNote { note }) => {
                if self.file_note_path.as_deref() == Some(path.as_str()) {
                    self.file_note_loading = false;
                    self.file_note = note;
                    if let Some(note) = &self.file_note {
                        self.file_note_title_draft = note.title.clone();
                        self.file_note_body_draft = note.body.clone();
                    }
                }
            }
            (Pending::PutFileNote { path }, Response::NoteStored { .. }) => {
                self.file_note_saving = false;
                self.file_note_editing = false;
                self.status_text = "备注已保存".to_owned();
                self.send_aux(
                    Pending::GetFileNote { path: path.clone() },
                    Request::GetFileNote { path },
                );
            }
            (Pending::PutFileNote { .. }, Response::Error { message }) => {
                self.file_note_saving = false;
                self.error_line = Some(message);
            }
            (Pending::DeleteFileNote, Response::Ack { .. }) => {
                self.file_note = None;
                self.file_note_editing = false;
                self.status_text = "备注已删除".to_owned();
            }
            (Pending::DeleteFileNote, Response::Error { message }) => {
                self.error_line = Some(message);
            }
            // doc §25.2 Collections: replies apply only when the tracked
            // selection/path still matches, mirroring the file-note guard.
            (Pending::ListCollections, Response::CollectionList { collections }) => {
                self.collections = collections;
                self.collections_loading = false;
            }
            (Pending::GetFileCollections { path }, Response::FileCollections { collections }) => {
                if self.file_collections_path.as_deref() == Some(path.as_str()) {
                    self.file_collections = collections;
                    self.file_collections_loading = false;
                }
            }
            (
                Pending::AddFileToCollection {
                    collection_id,
                    path,
                },
                Response::Ack { .. },
            ) => {
                self.status_text = format!("已加入收藏 #{collection_id}");
                self.file_collection_pick = None;
                self.refresh_collections();
                if self.file_collections_path.as_deref() == Some(path.as_str()) {
                    self.request_file_collections(&path);
                }
            }
            (
                Pending::RemoveFileFromCollection {
                    collection_id,
                    path,
                },
                Response::Ack { .. },
            ) => {
                self.status_text = format!("已从收藏 #{collection_id} 移除");
                self.refresh_collections();
                if self.file_collections_path.as_deref() == Some(path.as_str()) {
                    self.request_file_collections(&path);
                }
            }
            (Pending::CreateCollection, Response::CollectionStored { id }) => {
                self.collection_creating = false;
                self.status_text = format!("已创建收藏 #{id}");
                if let Some(path) = self.pending_add_to_new.take() {
                    self.send_aux(
                        Pending::AddFileToCollection {
                            collection_id: id,
                            path: path.clone(),
                        },
                        Request::AddFileToCollection {
                            collection_id: id,
                            path,
                        },
                    );
                } else {
                    self.refresh_collections();
                }
                self.collection_draft_title.clear();
                self.collection_draft_description.clear();
            }
            (Pending::CreateCollection, Response::Error { message }) => {
                self.collection_creating = false;
                self.pending_add_to_new = None;
                self.error_line = Some(message);
            }
            (Pending::DeleteCollection { id }, Response::Ack { .. }) => {
                self.status_text = format!("已删除收藏 #{id}");
                if self.collection_viewing == Some(id) {
                    self.collection_viewing = None;
                    self.collection_files.clear();
                }
                self.refresh_collections();
                if let Some(path) = self.file_collections_path.clone() {
                    self.request_file_collections(&path);
                }
            }
            (
                Pending::ListCollectionFiles { collection_id },
                Response::CollectionFilesList { files },
            ) => {
                if self.collection_viewing == Some(collection_id) {
                    self.collection_files = files;
                    self.collection_files_loading = false;
                }
            }
            (Pending::ListSchedule, Response::ScheduleList { entries }) => {
                self.schedules = entries;
                self.schedules_loading = false;
            }
            (Pending::ListSmartCollections, Response::SmartCollectionList { collections }) => {
                self.smart_collections = collections;
                self.smart_collections_loading = false;
                self.smart_status = None;
            }
            (Pending::PutSmartCollection, Response::Ack { .. }) => {
                self.smart_status = Some("已保存动态集合".to_owned());
                self.smart_open = false;
                self.smart_name_draft.clear();
                self.send_aux(Pending::ListSmartCollections, Request::ListSmartCollections);
            }
            (Pending::DeleteSmartCollection { id }, Response::Ack { .. }) => {
                self.smart_status = Some(format!("已删除动态集合 #{id}"));
                self.smart_selected = None;
                self.send_aux(Pending::ListSmartCollections, Request::ListSmartCollections);
            }
            (Pending::PutSchedule, Response::Ack { .. }) => {
                self.schedule_creating = false;
                self.status_text = "日程已创建".to_owned();
                self.schedule_title_draft.clear();
                self.schedule_start_draft.clear();
                self.schedule_end_draft.clear();
                self.schedule_note_draft.clear();
                self.refresh_schedules();
            }
            (Pending::PutSchedule, Response::Error { message }) => {
                self.schedule_creating = false;
                self.error_line = Some(message);
            }
            (Pending::DeleteSchedule { id }, Response::Ack { .. }) => {
                self.status_text = format!("已删除日程 #{id}");
                self.refresh_schedules();
            }
            (Pending::ListSchedule, Response::Error { message })
            | (Pending::DeleteSchedule { .. }, Response::Error { message }) => {
                self.schedules_loading = false;
                self.error_line = Some(message);
            }
            (Pending::AddRoot, Response::Error { message }) => {
                self.set_scan_note(format!("添加位置失败: {message}"));
                self.error_line = Some(Self::friendly_backend_message(&message));
            }
            (Pending::SetRoot { id, .. }, Response::Error { message }) => {
                self.set_scan_note(format!("更新位置 #{id} 失败: {message}"));
                self.error_line = Some(Self::friendly_backend_message(&message));
            }
            (Pending::RemoveRoot { id }, Response::Error { message }) => {
                self.set_scan_note(format!("移除位置 #{id} 失败: {message}"));
                self.error_line = Some(Self::friendly_backend_message(&message));
            }
            (
                Pending::IndexControl {
                    action: IndexAction::RescanAll,
                },
                Response::Error { message },
            ) => {
                self.set_scan_note(format!("全面重扫失败: {message}"));
                self.error_line = Some(Self::friendly_backend_message(&message));
            }
            (_, Response::Error { message }) => {
                self.error_line = Some(Self::friendly_backend_message(&message));
            }
            (pending, other) => {
                eprintln!("ps-gui: unexpected reply {:?} for {:?}", other, pending);
            }
        }
    }

    // ---------- Find Similar session (doc §62/§63) ----------

    /// Starts (or restarts) the backend same-time-neighbour panel query.
    /// A selected object without an enabled source still gets an explicit
    /// panel error rather than silently showing the old object's rows.
    fn start_time_neighbors(&mut self, item: &PreviewItem) {
        self.time_neighbors_generation = self.time_neighbors_generation.wrapping_add(1);
        let generation = self.time_neighbors_generation;
        self.time_neighbors = Some(TimeNeighborsState {
            object_id: item.object_id,
            window: self.rel_window,
            center_ms: item.mtime_ms,
            loading: true,
            rows: Vec::new(),
            error: None,
            generation,
        });
        let Some(root_id) =
            root_id_for_path(&self.roots, &item.path).and_then(|id| u64::try_from(id).ok())
        else {
            if let Some(state) = self.time_neighbors.as_mut()
                && state.generation == generation
            {
                state.loading = false;
                state.error = Some("该结果不属于任何已启用来源，无法查找时间邻接项".to_owned());
            }
            return;
        };
        let request = Request::TimeNeighbors {
            root_id,
            object_id: item.object_id,
            window_ms: self.rel_window.half_ms(),
            top_k: RELATION_ROWS_MAX,
        };
        let queued = self.send_aux(Pending::TimeNeighbors { generation }, request);
        if !queued
            && let Some(state) = self.time_neighbors.as_mut()
            && state.generation == generation
        {
            state.loading = false;
            state.error = Some("请求队列已满，稍后重试".to_owned());
        }
    }

    fn ensure_time_neighbors(&mut self, item: &PreviewItem) {
        let current = self.time_neighbors.as_ref().is_some_and(|state| {
            state.object_id == item.object_id && state.window == self.rel_window
        });
        if !current {
            self.start_time_neighbors(item);
        }
    }

    fn apply_time_neighbors(&mut self, generation: u64, hits: Vec<ps_ipc::SearchHit>) {
        let Some(state) = self.time_neighbors.as_mut() else {
            return;
        };
        if state.generation != generation {
            return;
        }
        let center_ms = state.center_ms;
        state.loading = false;
        state.error = None;
        state.rows = hits
            .into_iter()
            .take(RELATION_ROWS_MAX)
            .map(|hit| RelationRow {
                object_id: hit.object_id,
                name: hit.name,
                path: hit.path,
                label: hit
                    .indexed_mtime_ms
                    .and_then(|mtime| i64::try_from(mtime).ok())
                    .zip(center_ms)
                    .map_or_else(
                        || "时间邻近".to_owned(),
                        |(mtime, center)| format_time_distance(mtime, center),
                    ),
                canonical: false,
            })
            .collect();
        self.egui_ctx.request_repaint();
    }

    /// Starts a Find-Similar session for the selected Inspector object. The
    /// comparison dimension is honest per object kind (doc §63: images by
    /// pHash, videos by scene keyframes, everything else by text SimHash);
    /// the daemon owns the actual relation scan.
    fn start_similar(&mut self, item: &PreviewItem) {
        if root_id_for_path(&self.roots, &item.path).is_none() {
            self.error_line = Some("该结果不属于任何已启用来源，无法查找相似项".to_owned());
            return;
        }
        let pivot = SimilarPivot::new(
            item.object_id,
            item.name.clone(),
            item.kind.clone(),
            item.path.clone(),
        );
        self.start_similar_pivot(pivot);
    }

    fn start_similar_pivot(&mut self, pivot: SimilarPivot) {
        let Some(root_id) =
            root_id_for_path(&self.roots, &pivot.path).and_then(|id| u64::try_from(id).ok())
        else {
            self.error_line = Some("该结果不属于任何已启用来源，无法查找相似项".to_owned());
            return;
        };
        let dimension = similar_dimension_for(&pivot.kind, &pivot.path);
        let request = if filters::is_image_path(&pivot.path) {
            Request::PhotoSimilar {
                root_id,
                object_id: pivot.object_id,
                top_k: SIMILAR_TOP_K,
            }
        } else if filters::is_video_path(&pivot.path) {
            Request::VideoSimilar {
                root_id,
                object_id: pivot.object_id,
                top_k: SIMILAR_TOP_K,
            }
        } else {
            Request::SimilarTo {
                root_id,
                object_id: pivot.object_id,
                top_k: SIMILAR_TOP_K,
            }
        };
        self.similar_generation = self.similar_generation.wrapping_add(1);
        let generation = self.similar_generation;
        self.similar = Some(SimilarState {
            source: pivot,
            dimension,
            rows: Vec::new(),
            loading: true,
            selected: None,
            generation,
        });
        self.send_aux(Pending::Similar { generation }, request);
    }

    /// Applies a relation answer, guarded by the session generation: a stale
    /// reply from a superseded session is dropped silently.
    fn apply_similar(&mut self, generation: u64, hits: Vec<ps_ipc::SearchHit>) {
        if !self
            .similar
            .as_ref()
            .is_some_and(|s| s.generation == generation)
        {
            return;
        }
        let rows = self.filter_hits(hits);
        if let Some(sim) = self.similar.as_mut() {
            sim.loading = false;
            sim.rows = rows;
        }
        // First answer row is selected so Enter works straight after loading;
        // similar_select also points the Inspector at it.
        self.similar_select(0);
        self.egui_ctx.request_repaint();
    }

    fn exit_similar(&mut self) {
        self.similar = None;
        // The Inspector returns to the frozen source row underneath.
        self.preview_gate.reset();
        self.recompute_preview();
        self.egui_ctx.request_repaint();
    }

    fn similar_selected(&self) -> Option<usize> {
        self.similar.as_ref().and_then(|s| s.selected)
    }

    fn similar_hit(&self, index: usize) -> Option<&ps_ipc::SearchHit> {
        self.similar.as_ref().and_then(|s| s.rows.get(index))
    }

    fn similar_select(&mut self, index: usize) {
        let changed = if let Some(sim) = self.similar.as_mut() {
            if index < sim.rows.len() && sim.selected != Some(index) {
                sim.selected = Some(index);
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            self.recompute_similar_preview();
            self.egui_ctx.request_repaint();
        }
    }

    fn similar_next(&mut self) {
        let Some(sim) = self.similar.as_mut() else {
            return;
        };
        if sim.rows.is_empty() {
            return;
        }
        sim.selected = Some(match sim.selected {
            Some(index) => (index + 1).min(sim.rows.len() - 1),
            None => 0,
        });
        self.egui_ctx.request_repaint();
    }

    fn similar_prev(&mut self) {
        let Some(sim) = self.similar.as_mut() else {
            return;
        };
        if sim.rows.is_empty() {
            return;
        }
        sim.selected = Some(match sim.selected {
            Some(0) | None => 0,
            Some(index) => index - 1,
        });
        self.egui_ctx.request_repaint();
    }

    fn open_similar_selected(&mut self) {
        let Some(sim) = &self.similar else {
            return;
        };
        let Some(index) = sim.selected else {
            return;
        };
        let Some(hit) = sim.rows.get(index) else {
            return;
        };
        let (path, name) = (hit.path.clone(), hit.name.clone());
        self.open_target(&path, &name);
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
        if let Some(panel) = self.overlay_panel {
            self.egui_ctx
                .send_viewport_cmd_to(panel.viewport_id(), egui::ViewportCommand::Visible(true));
        }
        if self.workspace == Workspace::Launcher {
            #[cfg(windows)]
            winapi::set_launcher_drag_locked(true);
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Decorations(false));
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                    egui::WindowLevel::AlwaysOnTop,
                ));
            // Re-evaluate the home screen on EVERY summon: the floating box
            // resolves the placement rule on every summon (SS position; a
            // one-shot memo here froze the launcher on its first screen).
            // FollowPointer chooses the monitor under the cursor; a pinned
            // screen from Settings resolves to the same position each time.
            self.launcher_pos = self.launcher_placement_position();
            if let Some(pos) = self.launcher_pos {
                #[cfg(windows)]
                {
                    // Keep this on the same physical-coordinate path as the
                    // hotkey fast summon; OuterPosition is logical and can
                    // re-anchor the box across mixed-DPI screens.
                    let _placed = winapi::place_launcher_at_physical(
                        pos.x.round() as i32,
                        pos.y.round() as i32,
                    );
                }
                #[cfg(not(windows))]
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
        }
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Focus);
        self.focus_search = true;
        // General -> "每次唤起" (SS29): keep the previous query by default,
        // or start from an empty box when the user chose auto-clear.
        if self.settings.clear_on_summon {
            self.query_draft.clear();
            self.issued_query.clear();
            self.mark_search_dirty(true);
        } else if !self.query_draft.is_empty() {
            self.pending_select_all = true;
        }
        note_repaint_arm();
        self.egui_ctx.request_repaint();
    }

    fn hide_window(&mut self) {
        self.window_shown = false;
        self.quick_look = false;
        self.action_panel = false;
        // The `/`-revealed chips row is a per-summon state: the next summon
        // returns to the minimal empty box (§7.1) unless the user reveals it
        // again.
        self.filters_revealed = false;
        // A hidden window must not leave a menu layer or a hover expansion
        // half-open (SS30.1: hidden == no live state). The Settings dialog is a
        // separate window (SS two windows), so hiding the launcher leaves it
        // untouched.
        self.close_menu();
        self.hover_row = None;
        self.hover_child = None;
        self.selected_child = None;
        self.active.reset_anchor();
        // A stream left running behind a hidden window is unowned work: the
        // worker would keep reading frames and every one would wake an
        // invisible UI. Cancel now; showing the window resumes the draft.
        self.supersede_search();
        self.egui_ctx.memory_mut(|m| m.stop_text_input());
        self.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        if let Some(panel) = self.overlay_panel {
            self.egui_ctx
                .send_viewport_cmd_to(panel.viewport_id(), egui::ViewportCommand::Visible(false));
        }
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
                #[cfg(windows)]
                winapi::set_launcher_drag_locked(true);
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Decorations(false));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                        egui::WindowLevel::AlwaysOnTop,
                    ));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Resizable(false));
                self.launcher_pos = None;
                let h = launcher::clamp_height(launcher::target_height(false, 0));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        launcher::LAUNCHER_W,
                        h,
                    )));
                self.launcher_inner_h = Some(h);
                self.launcher_inner_retries = 0;
                self.reveal = launcher::RevealAnim::default();
            }
            // Full Search: normal decorated window (v1.2 §6.2).
            Workspace::FullSearch => {
                #[cfg(windows)]
                winapi::set_launcher_drag_locked(false);
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Decorations(true));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                        egui::WindowLevel::Normal,
                    ));
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Resizable(true));
                let [w, h] = self
                    .window_state
                    .full_size
                    .unwrap_or([FULL_SIZE[0], FULL_SIZE[1]]);
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(w, h)));
            }
        }
    }

    /// v1.2 §7.2: FIRST BATCH 到达前 launcher 只显示搜索框（§3.4/§50.3）。
    fn launcher_has_tabs(&self) -> bool {
        // A Find-Similar session deserves the results column even when the
        // stream is momentarily empty. `/` (doc §21.1) reveals the filter
        // chips row even with an empty box, which also needs expanded geometry.
        self.filters_revealed
            || self.similar.is_some()
            || (!self.runner.query().is_empty()
                && (!self.runner.is_empty() || !self.query_in_flight()))
    }

    /// Drives the launcher window height toward the content target with an
    /// ease-out reveal (§7.2, 100~140 ms). A settled window schedules nothing
    /// (§30.1): only an in-flight animation repaints.
    ///
    /// Returns whether the reveal asked for another frame, so `logic` can
    /// attribute the repaint to [`drv::REVEAL`] instead of leaving scenario W
    /// with an unexplained frame budget overrun.
    /// Records how much vertical space an overlay asked for this frame. Only
    /// finite, positive measurements count and the largest of the frame wins:
    /// overlays share the launcher viewport, so the tallest one decides whether
    /// anything is clipped.
    fn note_overlay_demand(&mut self, h: f32) {
        if h.is_finite() && h > self.overlay_demand_h {
            self.overlay_demand_h = h;
        }
    }

    fn drive_launcher_geometry(&mut self, ctx: &egui::Context) -> bool {
        let now_ms = (ctx.input(|i| i.time) * 1000.0) as u64;
        if self.launcher_pos.is_none() {
            self.launcher_pos = self.launcher_placement_position();
            if let Some(pos) = self.launcher_pos {
                #[cfg(windows)]
                {
                    let _placed = winapi::place_launcher_at_physical(
                        pos.x.round() as i32,
                        pos.y.round() as i32,
                    );
                }
                #[cfg(not(windows))]
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
        }
        let has_tabs = self.launcher_has_tabs();
        // Content-driven height (SS7.2/SS13.3): parent rows plus any expanded
        // duplicate children, so an opened group grows the launcher instead of
        // pushing rows out of the visible window.
        let content_h = if has_tabs {
            self.plan_content_height(now_ms)
        } else {
            0.0
        };
        // An overlay floats inside this same borderless viewport, so the window
        // has to be tall enough for it too, or the banner/onboarding card gets
        // cut off at the top. Both measure their own height, which never
        // depends on the window height, so this cannot oscillate.
        let overlay_h = launcher::height_for_overlay(self.overlay_demand_h);
        let target =
            launcher::clamp_height(launcher::target_height_for(has_tabs, content_h).max(overlay_h));
        let cur = self.reveal.current_h(now_ms);
        // §31.5 "reduce motion": same geometry, zero-duration reveal, so the
        // window still lands on target without animating through frames.
        if self.settings.reduced_motion {
            self.reveal.start_with(cur, target, now_ms, 0);
        } else {
            self.reveal.start(cur, target, now_ms);
        }
        let h = launcher::clamp_height(self.reveal.current_h(now_ms));
        // Only send a resize when the target changed or the window really is the
        // wrong size. Re-issuing the same `InnerSize` every frame makes winit
        // report a resize, egui treats a resize as new input, and new input
        // repaints, so an untouched launcher never goes idle (caught by harness
        // scenario W at ~75 fps). `launcher_inner_retries` bounds the correction
        // pass so a height the OS refuses cannot loop either.
        let actual_h = ctx.input(|i| i.viewport().inner_rect.map(|rect| rect.height()));
        let new_target = launcher::is_new_height_target(h, self.launcher_inner_h);
        if new_target {
            self.launcher_inner_h = Some(h);
            self.launcher_inner_retries = 0;
        }
        if new_target
            || (launcher::height_is_stale(h, actual_h)
                && self.launcher_inner_retries < launcher::MAX_RESIZE_RETRY)
        {
            if !new_target {
                self.launcher_inner_retries = self.launcher_inner_retries.saturating_add(1);
            }
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                    launcher::LAUNCHER_W,
                    h,
                )));
        }
        if !self.reveal.settled(now_ms) {
            // Anchor the top edge so the launcher only grows downward.
            // Windows has already pinned the outer edge in virtual-desktop
            // physical pixels; re-sending that physical point as a logical
            // OuterPosition rescales it and lands the box on the wrong
            // monitor/DPI boundary. Winit preserves the top edge while height
            // changes, so only logical-coordinate platforms need this command.
            #[cfg(not(windows))]
            if let Some(pos) = self.launcher_pos {
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            ctx.request_repaint_after(Duration::from_millis(16));
            return true;
        }
        false
    }

    /// Centred position (logical points, primary-monitor space) for the
    /// Settings window. Falls back to None (OS default placement) when the
    /// work area cannot be measured.
    #[cfg(windows)]
    fn settings_window_position(&self) -> Option<[f32; 2]> {
        let work = winapi::primary_workarea()?;
        let (x, y) = launcher::center_on_work(work, 460.0, 520.0)?;
        Some([x, y])
    }

    /// Centred position for the Settings window on non-Windows platforms:
    /// no WinAPI measurement, so let the OS place it (default centred by
    /// the platform anyway).
    #[cfg(not(windows))]
    fn settings_window_position(&self) -> Option<[f32; 2]> {
        None
    }

    /// Launcher outer position in Windows global physical pixels. This is the
    /// only coordinate system that is valid across mixed-DPI monitors: per-
    /// monitor logical origins cannot be combined into one virtual-desktop
    /// position. The target is the Settings-pinned screen when set, otherwise
    /// the monitor under the pointer, then the foreground window's monitor,
    /// then the primary (SS: the box opens where the mouse is, like
    /// Listary/PowerToys Run; user ruling 2026-09-30: multi-monitor default =
    /// centre of the pointer's screen, portrait/landscape aware). Non-Windows
    /// platforms let the OS place it.
    fn launcher_placement_position(&self) -> Option<egui::Pos2> {
        #[cfg(windows)]
        {
            let (work, scale) = self.launcher_work_area_and_scale()?;
            let floor_h = launcher::clamp_height(launcher::target_height(false, 0));
            let (x, y) = launcher::center_or_clamp_on_work(
                work,
                launcher::LAUNCHER_W * scale,
                floor_h * scale,
            );
            Some(egui::pos2(x, y))
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    /// Target monitor work area for the launcher (Windows). A pinned screen
    /// that is still attached wins; a stale key (monitor unplugged) or the
    /// default follows the pointer, then the foreground window, then primary.
    #[cfg(windows)]
    fn launcher_work_area_and_scale(&self) -> Option<(crate::launcher::WorkRect, f32)> {
        if let crate::settings::LauncherPlacement::Screen(key) = &self.settings.launcher
            && let Some(work) = winapi::workarea_physical_by_physical_key(key)
        {
            return Some(work);
        }
        winapi::cursor_physical_workarea()
            .or_else(winapi::foreground_physical_workarea)
            .or_else(winapi::primary_physical_workarea)
    }

    fn logic_inner(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        {
            let hidden = self.is_hidden(ctx);
            // The visible launcher lives on 16-20 ms deadlines, so it holds the
            // 1 ms process clock and hands it straight back when hidden
            // (`winapi::set_timer_boost`, FRAMEWORK_NOTES.md #14).
            winapi::set_timer_boost(!hidden);
            winapi::diag_pointer(
                ctx,
                hidden,
                self.menu_open,
                self.focus_search,
                ui_pass_frames(),
                self.repaint_drivers,
            );
        }
        // While hidden eframe skips the UI pass but still calls `logic`; if
        // we kept scheduling fixed-cadence repaints here the invisible window
        // would wake ~33-50x/s. Instead drain IPC/sys only, and rely on the
        // tray/hotkey bridges (which wake us via `request_repaint`) to resume.
        if self.is_hidden(ctx) {
            self.pump_sys();
            self.pump_ipc();
            self.flush_window_state(true);
            return;
        }
        // doc SS29 Appearance / SS31.6: keep egui's theme in step with the
        // saved choice and the live OS theme. `apply` is a no-op while nothing
        // changes, so an idle launcher still schedules zero repaints (SS30.1).
        theme::ThemeChoice::apply(ctx, self.settings.theme);
        theme::apply_high_contrast(ctx, self.settings.high_contrast);
        self.pump(ctx);
        // §43.1: remember the Full Search window size while it is live; the
        // save itself is throttled below so a resize storm writes at most
        // once per second (§30.1).
        if self.workspace == Workspace::FullSearch
            && let Some(rect) = ctx.input(|i| i.viewport().inner_rect)
            && self.window_state.set_full_size(rect.width(), rect.height())
        {
            self.window_state_dirty = true;
        }
        self.flush_window_state(false);
        // Sort metadata (doc §16): completed background stats re-sort the
        // visible window, but never while the user is interacting (frozen).
        if (self.sort_mode.needs_metadata() || self.details || self.timeline)
            && !self.runner.frozen()
        {
            if !self.sortmeta.drain().is_empty() {
                if self.sort_mode.needs_metadata() {
                    self.resort_results();
                } else {
                    self.egui_ctx.request_repaint();
                }
            }
        } else {
            let _ = self.sortmeta.drain();
        }
        let mut reveal_pending = false;
        if self.workspace == Workspace::Launcher {
            reveal_pending = self.drive_launcher_geometry(ctx);
        }
        // Duplicate hover dwell / collapse grace schedules the only repaint it
        // is allowed to (SS30.1/SS47.4): a due timer repaints exactly once.
        let mut drivers = 0u32;
        if reveal_pending {
            drivers |= drv::REVEAL;
        }
        if self.dupgate.any_activity() {
            let delay = self
                .dupgate
                .next_delay_ms(self.now_ms())
                .unwrap_or(0)
                .min(3000);
            if delay == 0 {
                drivers |= drv::DUP_DUE;
            } else {
                drivers |= drv::DUP_TIMER;
            }
            ctx.request_repaint_after(Duration::from_millis(delay));
        }
        // Native Shell menu: while busy one poll per frame keeps draining;
        // the moment it settles we consume the outcome once and hand the
        // foreground/keyboard back to the Launcher (SS21.2/SS82).
        self.drain_shell_results();
        if let Some(shell_menu) = &self.shell_menu {
            if shell_menu.is_busy() {
                drivers |= drv::SHELL_BUSY;
                ctx.request_repaint_after(Duration::from_millis(16));
            } else if let Some(outcome) = shell_menu.poll() {
                let error = match outcome {
                    shellmenu::MenuOutcome::Invoked { .. } | shellmenu::MenuOutcome::Dismissed => {
                        None
                    }
                    shellmenu::MenuOutcome::Failed(message) => Some(message),
                };
                if let Some(message) = error {
                    self.error_line = Some(format!("系统右键菜单: {message}"));
                }
                // The Shell owns the foreground while tracking; give it back.
                self.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        // Verb-probe replies (§82 diagnostics) arrive on their own channel:
        // poll, never block, and stop scheduling as soon as one lands.
        if self.verbs_probe.is_some() {
            let reply = self.verbs_probe.as_ref().map(|rx| rx.try_recv());
            match reply {
                Some(Ok(Ok(verbs))) => {
                    let lines = verbs
                        .iter()
                        .take(shellmenu::MAX_VERBS)
                        .map(|verb| format!("[{}] {} — {}", verb.offset, verb.verb, verb.title))
                        .collect();
                    self.settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .set_verb_report(lines);
                    self.verbs_probe = None;
                    self.wake_settings_viewport();
                }
                Some(Ok(Err(err))) => {
                    self.settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .set_verb_report(vec![format!("探测失败: {err}")]);
                    self.verbs_probe = None;
                    self.wake_settings_viewport();
                }
                Some(Err(mpsc::TryRecvError::Empty)) => {
                    drivers |= drv::VERBS_PENDING;
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) | None => {
                    self.settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .set_verb_report(vec!["探测线程未返回结果".to_owned()]);
                    self.verbs_probe = None;
                    self.wake_settings_viewport();
                }
            }
        }
        // Native folder picker (SS26): the dialog lives on its own thread, so
        // the UI only drains the reply, hands the foreground back, and stops
        // scheduling until the next pick starts.
        if self.folder_picker.is_busy() {
            drivers |= drv::PICKER_BUSY;
            ctx.request_repaint_after(PICK_POLL);
        } else if let Some((purpose, answer)) = self.folder_picker.poll() {
            self.apply_pick(purpose, answer);
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        if self.query_in_flight() {
            drivers |= drv::QUERY_IN_FLIGHT;
            ctx.request_repaint_after(Duration::from_millis(20));
        }
        if self.thumbs_busy() {
            drivers |= drv::THUMBS_BUSY;
            ctx.request_repaint_after(THUMB_POLL);
        }
        if self.backend_down {
            drivers |= drv::BACKEND_DOWN;
            ctx.request_repaint_after(RECONNECT_POLL);
            self.reconnect_probe();
        }
        if autostart::supported() && self.settings_is_open() {
            drivers |= drv::SETTINGS_STATUS;
            let now_ms = self.now_ms();
            if now_ms >= self.autostart_refresh_at_ms {
                self.refresh_settings_status();
                ctx.request_repaint_after(SETTINGS_STATUS_REFRESH);
            } else {
                let delay_ms = settings_status_delay_ms(now_ms, self.autostart_refresh_at_ms);
                let delay = Duration::from_millis(delay_ms.max(1));
                ctx.request_repaint_after(delay);
            }
        }
        self.repaint_drivers = drivers;
    }

    /// Renders an optional index for the smoke band as `-` or the number.
    fn diag_slot(value: Option<usize>) -> String {
        value.map_or_else(|| "-".to_owned(), |index| index.to_string())
    }

    /// Publishes the smoke band through the window title.
    ///
    /// Every slot has to be event-driven state or configuration. A slot that
    /// moves every frame turns this into one `SetWindowTextW` per frame, and
    /// each of those is a paint message, so the observer would drive the very
    /// frame loop it is measuring (scenario W, FRAMEWORK_NOTES.md).
    fn update_title(&mut self) {
        let title = if self.smoke_mode {
            // `pw` and `cq` share one argument slot so the band template needs no
            // second placeholder line: the harness still reads them as two
            // separate `key{N}` tokens.
            let worst_pass = format!(
                "{} cq{}",
                self.pass_worst_ms,
                Self::diag_slot(self.coalesce_wait_ms)
            );
            format!(
                "Personal Search · ws{} · g{} n{} q{} · reveal {}/{}ms · exp{} · active {} \
                 · sel{} hov{} dup{} dwell{} fcs{} rev{}/{} thumb{} drv{} wake{} mnu{} ctx{} cur{} slots{}{} ff{} pw{} gal{} cols{} sim{} simsel{} simn{} clk{} tf{} sort{} pop{}",
                if self.workspace == Workspace::FullSearch {
                    'F'
                } else {
                    'L'
                },
                self.runner.generation(),
                self.runner.len(),
                self.issued_query,
                self.reveal.duration_ms(),
                launcher::REVEAL_MS,
                self.dupgate.expanded_count(),
                if self.active.keyboard_owns() {
                    "kbd"
                } else {
                    "ptr"
                },
                Self::diag_slot(self.runner.selected_index()),
                Self::diag_slot(self.hover_row),
                self.selected_hit()
                    .map_or(0, |hit| usize::from(hit.duplicates)),
                self.dupgate.hover().millis().unwrap_or_default(),
                usize::from(self.window_focused),
                self.reveal_calls,
                self.reveal_ok,
                self.thumb_outstanding.len(),
                self.repaint_drivers,
                wake_bridge_pings(),
                usize::from(self.menu_open),
                self.menu_opens,
                Self::diag_slot(self.menu_nav.cursor()),
                self.menu_nav.actionable_count(),
                self.reveal_err
                    .as_ref()
                    .map_or_else(String::new, |err| format!(" rev!{err}")),
                Self::diag_slot(self.search_first_frame_ms),
                worst_pass,
                usize::from(self.gallery),
                self.gallery_cols,
                usize::from(self.similar.is_some()),
                self.similar
                    .as_ref()
                    .and_then(|session| session.selected)
                    .unwrap_or(0),
                self.similar
                    .as_ref()
                    .map_or(0, |session| session.rows.len()),
                winapi::click_drained(),
                filters::TYPE_FILTERS
                    .iter()
                    .position(|candidate| *candidate == self.filters)
                    .unwrap_or(0),
                query::SortMode::ALL
                    .iter()
                    .position(|candidate| *candidate == self.sort_mode)
                    .unwrap_or(0),
                usize::from(self.sort_popup_open),
            )
        } else {
            "Personal Search".to_owned()
        };
        if title != self.last_title {
            // Is a latency sample open and already past the rows pass? Then this
            // publish is the observable counterpart of that pass, and the two
            // numbers have to be comparable or the whole first-batch clock stays
            // unattributable.
            let sample_open = self.smoke_mode
                && LAT_DISPATCH.load(Ordering::Relaxed) != 0
                && LAT_ROWS.load(Ordering::Relaxed) != 0
                && !self.runner.is_empty();
            note_latency_first(&LAT_TITLE, sample_open);
            self.last_title = title.clone();
            self.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::Title(title));
            if sample_open {
                // Nothing else wakes the loop once the query is done, so the
                // queued command would wait for an unrelated message: scenario Z
                // measured the rows pass and the band that reported it 18-103 ms
                // apart. The observer pays one extra pass, only in smoke mode and
                // only inside a sample, so the idle-window checks (W, T) never
                // see it.
                self.egui_ctx.request_repaint_after(TITLE_ARM_POLL);
            }
        }
    }

    // ---------- actions ----------

    fn selected_hit(&self) -> Option<&ps_ipc::SearchHit> {
        self.runner.selected()
    }

    fn open_selected(&mut self) {
        let Some(hit) = self.selected_hit().cloned() else {
            // No row is selected (typing raced the first batch, or the panel
            // button was hit without a pick): say so instead of silently doing
            // nothing, so "打开" never looks unwired.
            self.error_line = Some("没有选中的结果，先用 ↑↓ 或点击选择一行".to_owned());
            return;
        };
        if self.settings.default_open == settings::OpenAction::Reveal {
            self.reveal_selected();
            return;
        }
        if hit.kind == "bookmark" {
            let path = PathBuf::from(&hit.path);
            match shell::open_at(&path, None) {
                Ok(()) => self.status_text = format!("已打开: {}", hit.name),
                Err(e) => self.error_line = Some(format!("打开失败: {e}")),
            }
            return;
        }
        if hit.kind == "note" && hit.path.starts_with("notes://") {
            self.inspector_tab = InspectorTab::Preview;
            self.quick_look = true;
            self.status_text = format!("已打开预览: {}", hit.name);
            return;
        }
        if matches!(hit.kind.as_str(), "collection" | "schedule" | "setting") {
            self.inspector_tab = InspectorTab::Preview;
            self.quick_look = true;
            self.status_text = format!("已打开预览: {}", hit.name);
            return;
        }
        let path = PathBuf::from(&hit.path);
        // doc §40.3: a timed video hit opens straight at its best-match
        // timestamp when the default player supports seeking.
        let secs = hit
            .evidence
            .as_ref()
            .and_then(|evidence| evidence.best_ts_secs);
        match shell::open_at(&path, secs) {
            Ok(()) => self.status_text = format!("已打开: {}", hit.name),
            Err(e) => self.error_line = Some(format!("打开失败: {e}")),
        }
    }

    fn reveal_selected(&mut self) {
        if let Some(hit) = self.selected_hit().cloned() {
            self.reveal_calls = self.reveal_calls.saturating_add(1);
            match shell::resolve(std::path::Path::new(&hit.path)) {
                Ok(spec) => match shell::reveal(&spec) {
                    Ok(()) => {
                        self.reveal_ok = self.reveal_ok.saturating_add(1);
                        self.reveal_err = None;
                        self.status_text = format!("已在资源管理器中显示: {}", hit.name);
                    }
                    Err(e) => {
                        self.reveal_err = Some(e.to_string());
                        self.error_line = Some(format!("显示失败: {e}"));
                    }
                },
                Err(e) => {
                    self.reveal_err = Some(e.to_string());
                    self.error_line = Some(format!("显示失败: {e}"));
                }
            }
        }
    }

    fn toggle_selected_file_buffer(&mut self) {
        let Some(hit) = self.selected_hit().cloned() else {
            self.error_line = Some("没有选中的结果，先用 ↑↓ 或点击选择一行".to_owned());
            return;
        };
        match self
            .file_buffer
            .toggle(hit.object_id, hit.name.clone(), hit.path.clone())
        {
            Ok(FileBufferChange::Added) => {
                self.status_text = format!("已加入文件缓冲: {}", hit.name);
                self.persist_file_buffer();
            }
            Ok(FileBufferChange::Removed) => {
                self.status_text = format!("已移出文件缓冲: {}", hit.name);
                self.persist_file_buffer();
            }
            Err(error) => {
                self.error_line = Some(error.to_string());
            }
        }
    }

    fn open_tag_prompt(&mut self) {
        let Some(hit) = self.selected_hit().cloned() else {
            self.error_line = Some("没有选中的结果，先用 ↑↓ 或点击选择一行".to_owned());
            return;
        };
        if !self
            .file_buffer
            .items()
            .iter()
            .any(|item| item.object_id == hit.object_id)
        {
            if let Err(error) =
                self.file_buffer
                    .toggle(hit.object_id, hit.name.clone(), hit.path.clone())
            {
                self.error_line = Some(error.to_string());
                return;
            }
            self.persist_file_buffer();
        }
        self.action_panel = false;
        self.quick_look = false;
        self.tag_prompt = true;
        self.tag_prompt_draft.clear();
    }

    fn apply_selected_tag(&mut self, add: bool) {
        let Some(hit) = self.selected_hit().cloned() else {
            self.tag_prompt = false;
            return;
        };
        let tag = self.tag_prompt_draft.clone();
        let changed = if add {
            self.file_buffer.tag_object(hit.object_id, &tag)
        } else {
            self.file_buffer.remove_tag_object(hit.object_id, &tag)
        };
        match changed {
            Ok(false) => {
                self.status_text = if add {
                    "该项已带有此标签".to_owned()
                } else {
                    "该项没有此标签".to_owned()
                };
            }
            Ok(true) => {
                self.persist_file_buffer();
                self.status_text = if add {
                    format!("已添加标签: {tag}")
                } else {
                    format!("已移除标签: {tag}")
                };
            }
            Err(error) => {
                self.error_line = Some(error.to_string());
                return;
            }
        }
        self.tag_prompt = false;
        self.tag_prompt_draft.clear();
    }

    fn render_tag_prompt(&mut self, ctx: &egui::Context) {
        let Some(hit) = self.selected_hit().cloned() else {
            self.tag_prompt = false;
            return;
        };
        let mut add_tag = false;
        let mut remove_tag = false;
        let mut close = false;
        egui::Window::new("标签")
            .id(egui::Id::new("file-tag"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(egui::RichText::new(&hit.name).strong());
                let tags = self
                    .file_buffer
                    .tags_for_object(hit.object_id)
                    .unwrap_or(&[])
                    .join("  ");
                if tags.is_empty() {
                    ui.label(
                        egui::RichText::new("暂无标签")
                            .size(11.0)
                            .color(ui.visuals().weak_text_color()),
                    );
                } else {
                    ui.label(tags);
                }
                let mut draft = self.tag_prompt_draft.clone();
                let response = ui.add(
                    egui::TextEdit::singleline(&mut draft)
                        .hint_text("输入标签…")
                        .desired_width(260.0)
                        .char_limit(file_buffer::MAX_TAG_CHARS),
                );
                if draft != self.tag_prompt_draft {
                    self.tag_prompt_draft = draft;
                }
                response.request_focus();
                if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
                {
                    add_tag = true;
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    add_tag |= ui.button("添加").clicked();
                    remove_tag |= ui.button("移除").clicked();
                    close |= ui.button("关闭").clicked();
                });
            });
        if close {
            self.tag_prompt = false;
            self.tag_prompt_draft.clear();
        }
        if remove_tag && !add_tag {
            self.apply_selected_tag(false);
        } else if add_tag {
            self.apply_selected_tag(true);
        }
    }

    fn file_buffer_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("缓冲 · {} 项", self.file_buffer.len()))
                    .strong()
                    .size(11.5),
            );
            if ui.button("查看").clicked() {
                self.file_buffer_open = true;
            }
            if self.file_buffer.is_empty() {
                ui.label(
                    egui::RichText::new("暂无文件")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
            } else if ui.button("清空").clicked() {
                self.file_buffer.clear();
                self.persist_file_buffer();
                self.status_text = "文件缓冲已清空".to_owned();
            }
        });
    }

    fn render_file_buffer(&mut self, ctx: &egui::Context) {
        let mut remove_id: Option<u64> = None;
        let mut open_all = false;
        let mut reveal_all = false;
        let mut copy_paths = false;
        let mut copy_names = false;
        #[cfg(windows)]
        let mut copy_files = false;
        let mut export_items = false;
        let mut add_to_collection = false;
        let mut add_tag = false;
        let mut remove_tag = false;
        let mut clear_buffer_tags = false;
        #[cfg(windows)]
        let mut drag_all = false;
        let mut selected_collection = self.file_collection_pick;
        let mut tag_draft = self.file_buffer_tag.clone();
        egui::Window::new("文件缓冲 / File Buffer")
            .id(egui::Id::new("file-buffer"))
            .collapsible(false)
            .resizable(true)
            .default_size([520.0, 420.0])
            .show(ctx, |ui| {
                if self.file_buffer.is_empty() {
                    ui.label("缓冲为空；在结果上选择“加入 / 移除缓冲”");
                } else {
                    ui.horizontal(|ui| {
                        if ui.button("打开全部").clicked() {
                            open_all = true;
                        }
                        if ui.button("显示位置").clicked() {
                            reveal_all = true;
                        }
                        if ui.button("复制路径").clicked() {
                            copy_paths = true;
                        }
                        if ui.button("复制名称").clicked() {
                            copy_names = true;
                        }
                        #[cfg(windows)]
                        if ui.button("复制文件").clicked() {
                            copy_files = true;
                        }
                        if ui.button("导出列表").clicked() {
                            export_items = true;
                        }
                        if ui.button("清空").clicked() {
                            self.file_buffer.clear();
                            self.persist_file_buffer();
                            self.status_text = "文件缓冲已清空".to_owned();
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label("批量标签");
                        ui.add(
                            egui::TextEdit::singleline(&mut tag_draft)
                                .desired_width(180.0)
                                .hint_text("最多 24 个字符"),
                        );
                        if ui
                            .add_enabled(!tag_draft.trim().is_empty(), egui::Button::new("添加"))
                            .clicked()
                        {
                            add_tag = true;
                        }
                        if ui
                            .add_enabled(!tag_draft.trim().is_empty(), egui::Button::new("移除"))
                            .clicked()
                        {
                            remove_tag = true;
                        }
                        if ui.button("清除全部标签").clicked() {
                            clear_buffer_tags = true;
                        }
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("file-buffer-collection")
                            .selected_text(
                                self.collections
                                    .iter()
                                    .find(|collection| Some(collection.id) == selected_collection)
                                    .map(|collection| collection.title.clone())
                                    .unwrap_or_else(|| "选择收藏".to_owned()),
                            )
                            .show_ui(ui, |ui| {
                                for collection in &self.collections {
                                    ui.selectable_value(
                                        &mut selected_collection,
                                        Some(collection.id),
                                        &collection.title,
                                    );
                                }
                            });
                        if ui
                            .add_enabled(
                                selected_collection.is_some(),
                                egui::Button::new("加入收藏"),
                            )
                            .clicked()
                        {
                            add_to_collection = true;
                        }
                    });
                    ui.add_space(6.0);
                    #[cfg(windows)]
                    {
                        let drag_all_response = ui.add(
                            egui::Label::new(
                                egui::RichText::new("⠿ 拖出全部")
                                    .size(12.0)
                                    .color(ui.visuals().weak_text_color()),
                            )
                            .sense(egui::Sense::drag()),
                        );
                        let drag_all_started = drag_all_response.drag_started();
                        drag_all_response.on_hover_text("按住拖到资源管理器或其他应用");
                        if drag_all_started {
                            drag_all = true;
                        }
                    }
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let items: Vec<_> = self.file_buffer.items().iter().cloned().collect();
                            for item in &items {
                                ui.horizontal(|ui| {
                                    let drag_response = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new("⠿")
                                                .size(11.0)
                                                .color(ui.visuals().weak_text_color()),
                                        )
                                        .sense(egui::Sense::drag()),
                                    );
                                    let row_drag_started = drag_response.drag_started();
                                    drag_response.on_hover_text("拖动可拖出该文件");
                                    #[cfg(windows)]
                                    if row_drag_started {
                                        self.drag_out_paths(ui, &[PathBuf::from(&item.path)]);
                                    }
                                    ui.label(egui::RichText::new(&item.name).strong().size(12.0));
                                    for tag in &item.tags {
                                        ui.label(
                                            egui::RichText::new(format!("#{tag}"))
                                                .size(10.0)
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                    }
                                    ui.label(
                                        egui::RichText::new(&item.path)
                                            .size(11.0)
                                            .color(ui.visuals().weak_text_color()),
                                    );
                                    if ui.small_button("移除").clicked() {
                                        remove_id = Some(item.object_id);
                                    }
                                });
                            }
                        });
                    #[cfg(windows)]
                    if drag_all {
                        let paths: Vec<PathBuf> = self
                            .file_buffer
                            .paths()
                            .into_iter()
                            .map(PathBuf::from)
                            .collect();
                        self.drag_out_paths(ui, &paths);
                    }
                }
            });
        self.file_buffer_tag = tag_draft;
        if let Some(object_id) = remove_id {
            self.file_buffer.remove(object_id);
            self.persist_file_buffer();
        }
        if add_tag {
            match self.file_buffer.tag_all(&self.file_buffer_tag) {
                Ok(0) => self.status_text = "所有缓冲项已带该标签".to_owned(),
                Ok(count) => self.status_text = format!("已为 {count} 个缓冲项添加标签"),
                Err(FileBufferTagError::TooManyTags) => {
                    self.error_line = Some(FileBufferTagError::TooManyTags.to_string());
                }
                Err(error) => self.error_line = Some(error.to_string()),
            }
        }
        if remove_tag {
            match self.file_buffer.remove_tag_all(&self.file_buffer_tag) {
                Ok(0) => self.status_text = "没有缓冲项带有该标签".to_owned(),
                Ok(count) => self.status_text = format!("已从 {count} 个缓冲项移除标签"),
                Err(error) => self.error_line = Some(error.to_string()),
            }
        }
        if clear_buffer_tags {
            let count = self.file_buffer.clear_tags();
            self.status_text = if count == 0 {
                "缓冲项没有标签".to_owned()
            } else {
                format!("已清除 {count} 个缓冲项的标签")
            };
        }
        if add_tag || remove_tag || clear_buffer_tags {
            self.persist_file_buffer();
        }
        if copy_paths {
            ctx.copy_text(self.file_buffer.paths().join("\n"));
            self.status_text = "已复制缓冲路径".to_owned();
        }
        if copy_names {
            ctx.copy_text(self.file_buffer.names().join("\n"));
            self.status_text = "已复制缓冲名称".to_owned();
        }
        #[cfg(windows)]
        if copy_files {
            let paths: Vec<PathBuf> = self
                .file_buffer
                .paths()
                .into_iter()
                .map(PathBuf::from)
                .collect();
            if winapi::copy_files_to_clipboard(&paths) {
                self.status_text = format!("已复制 {} 个文件", paths.len());
            } else {
                self.error_line = Some("复制文件失败（剪贴板被占用或路径不可用）".to_owned());
            }
        }
        if export_items {
            match FileBufferStore::export(&self.data_dir, &self.file_buffer) {
                Ok(exported) => {
                    self.status_text = format!(
                        "已导出 {} 项: {}（{} 字节）",
                        self.file_buffer.len(),
                        exported.path.display(),
                        exported.bytes
                    );
                }
                Err(error) => self.error_line = Some(error.to_string()),
            }
        }
        if open_all {
            let items: Vec<_> = self.file_buffer.items().iter().cloned().collect();
            let mut failed = 0usize;
            for item in &items {
                if shell::open_at(std::path::Path::new(&item.path), None).is_err() {
                    failed = failed.saturating_add(1);
                }
            }
            self.status_text = if failed == 0 {
                format!("已打开 {}/{} 个文件", items.len(), items.len())
            } else {
                format!("已打开 {} 个文件，{} 个失败", items.len() - failed, failed)
            };
        }
        if reveal_all {
            let items: Vec<_> = self.file_buffer.items().iter().cloned().collect();
            let mut failed = 0usize;
            for item in items {
                let result = shell::resolve(std::path::Path::new(&item.path))
                    .and_then(|spec| shell::reveal(&spec));
                if result.is_err() {
                    failed = failed.saturating_add(1);
                }
            }
            self.status_text = if failed == 0 {
                format!("已显示 {} 个位置", self.file_buffer.len())
            } else {
                format!(
                    "已显示 {} 个位置，{} 个失败",
                    self.file_buffer.len() - failed,
                    failed
                )
            };
        }
        if add_to_collection && let Some(collection_id) = selected_collection {
            let items: Vec<_> = self.file_buffer.items().iter().cloned().collect();
            let mut queued = 0usize;
            for item in items {
                if self.send_aux(
                    Pending::AddFileToCollection {
                        collection_id,
                        path: item.path.clone(),
                    },
                    Request::AddFileToCollection {
                        collection_id,
                        path: item.path,
                    },
                ) {
                    queued = queued.saturating_add(1);
                } else {
                    break;
                }
            }
            self.status_text = format!("已提交 {queued} 个文件加入收藏");
        }
        self.file_collection_pick = selected_collection;
    }

    fn copy_selected_path(&mut self, ctx: &egui::Context) {
        if let Some(hit) = self.selected_hit() {
            ctx.copy_text(hit.path.clone());
            self.status_text = "已复制路径".into();
        }
    }

    fn copy_selected_name(&mut self, ctx: &egui::Context) {
        if let Some(hit) = self.selected_hit() {
            ctx.copy_text(hit.name.clone());
            self.status_text = "已复制名称".into();
        }
    }

    fn copy_selected_match(&mut self, ctx: &egui::Context) {
        let Some(hit) = self.selected_hit() else {
            return;
        };
        let Some(evidence) = hit
            .evidence
            .as_ref()
            .filter(|evidence| !evidence.snippet.is_empty())
        else {
            self.status_text = "没有可用命中依据".into();
            return;
        };
        ctx.copy_text(evidence.snippet.clone());
        self.status_text = "已复制命中依据".into();
    }

    fn search_selected_folder(&mut self) {
        let Some(hit) = self.selected_hit() else {
            return;
        };
        let Some(parent) = std::path::Path::new(&hit.path)
            .parent()
            .and_then(|path| path.to_str())
            .map(|path| path.to_owned())
            .filter(|path| !path.is_empty())
        else {
            self.error_line = Some("该结果没有可用的所在目录".to_owned());
            return;
        };
        self.meta_filter.path_prefix = Some(parent);
        self.filters_revealed = true;
        self.mark_search_dirty(true);
    }

    fn search_selected_same_date(&mut self) {
        let Some(indexed_mtime_ms) = self.selected_hit().and_then(|hit| hit.indexed_mtime_ms)
        else {
            return;
        };
        let Ok(mtime_ms) = i64::try_from(indexed_mtime_ms) else {
            self.error_line = Some("无法解析结果时间".to_owned());
            return;
        };
        let Some((start, end)) = action_panel::same_day_range_ms(mtime_ms) else {
            self.error_line = Some("无法解析结果时间".to_owned());
            return;
        };
        self.meta_filter.time = filters::TimePreset::Custom;
        self.meta_filter.time_start_ms = Some(start);
        self.meta_filter.time_end_ms = Some(end);
        self.filters_revealed = true;
        self.mark_search_dirty(true);
    }

    /// Opens the system "打开方式" dialog for the selected file (doc §20
    /// "Open with"). The dialog is modal, so it runs on a detached thread;
    /// the UI thread never blocks and the result is best-effort.
    #[cfg(windows)]
    fn open_with_selected(&mut self) {
        let Some(hit) = self.selected_hit().cloned() else {
            self.error_line = Some("没有选中的结果，先用 ↑↓ 或点击选择一行".to_owned());
            return;
        };
        let path = PathBuf::from(&hit.path);
        let owner = winapi::own_hwnd_isize();
        if winapi::open_with_async(path, owner) {
            self.status_text = "打开方式…".into();
        } else {
            self.error_line = Some("打开方式对话框已在显示中".to_owned());
        }
    }

    /// Copies the selected file itself to the clipboard as a CF_HDROP drag
    /// list (doc §20 "Copy file") so pasting yields the file, not a path.
    #[cfg(windows)]
    fn copy_selected_file(&mut self) {
        if let Some(hit) = self.selected_hit()
            && winapi::copy_files_to_clipboard(&[PathBuf::from(&hit.path)])
        {
            self.status_text = "已复制文件".into();
        } else {
            self.error_line = Some("复制文件失败（剪贴板被占用或路径不可用）".to_owned());
        }
    }

    /// Adds the selected result to the exclude rules (doc §20 "Exclude
    /// path/source"), persisting and re-projecting immediately so the row
    /// disappears from the visible stream like every other excluded path.
    fn exclude_selected(&mut self) {
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        let path = std::path::Path::new(&hit.path);
        let rule = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => path.to_path_buf(),
        };
        let rule_text = rule.display().to_string();
        if self
            .settings
            .exclude_dirs
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&rule_text))
        {
            self.status_text = "已在排除列表中".into();
            return;
        }
        self.settings.exclude_dirs.push(rule_text);
        self.apply_exclude_rules();
        self.persist_settings_keep_draft();
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_exclude_dirs_applied(
                self.settings.exclude_dirs.clone(),
                self.exclusion_rule_lines(),
            );
        // Re-project the current stream so the row disappears at once.
        self.refresh_visible_results();
        self.status_text = "已排除此路径".into();
    }

    /// Pins/unpins the selected result (doc §20 "Add favorite"), mirroring
    /// the Inspector pin button so the Action Panel and the Inspector share
    /// the same favorite source of truth.
    fn toggle_favorite_selected(&mut self) {
        self.recompute_preview();
        if let Some(item) = &self.preview_item {
            let pinned = self.recent.is_pinned(&item.path);
            if pinned {
                self.recent.unpin(&item.path);
                self.status_text = "已取消固定".into();
            } else {
                self.recent.pin(&item.path, &item.name, &item.kind);
                self.status_text = "已固定".into();
            }
            self.persist_recent();
            self.egui_ctx.request_repaint();
        }
    }

    /// Sends the current exclude policy to the backend, then re-runs the
    /// current query so newly excluded paths vanish from the visible list.
    fn apply_exclude_rules(&mut self) {
        self.exclusions = Exclusions::new(&self.settings.exclude_dirs, cfg!(windows));
        self.send_aux(
            Pending::IndexControl {
                action: IndexAction::SetExcludeDirs(self.settings.exclude_dirs.clone()),
            },
            Request::IndexControl {
                action: IndexAction::SetExcludeDirs(self.settings.exclude_dirs.clone()),
            },
        );
    }

    /// Re-runs the current query so freshly excluded paths vanish from the
    /// visible list.
    fn refresh_visible_results(&mut self) {
        let generation = self.query_generation;
        let query = self.issued_query.clone();
        if query.is_empty() {
            self.clear_results();
            return;
        }
        self.search_dirty = false;
        self.clear_results();
        let top_k = self.runner.top_k();
        let (kind, request) = if self.effective_root_id().is_none()
            && !Self::needs_filtered_path(
                self.filters,
                self.meta_filter.is_active(),
                self.settings.hide_offline_roots,
                self.index_status.is_some(),
            ) {
            (
                ipc::JobKind::Stream,
                Request::StreamSearchOptions {
                    query: query.clone(),
                    top_k,
                    options: self.search_options(),
                },
            )
        } else {
            (
                ipc::JobKind::One,
                Request::SearchFilteredExpr {
                    query,
                    top_k,
                    filters: self.build_filters(),
                    filter_expr: self.builder_expr_applied.clone(),
                    options: self.search_options(),
                },
            )
        };
        self.send_search(generation, kind, request);
    }

    fn toggle_action_panel(&mut self) {
        self.action_panel = !self.action_panel;
        if self.action_panel {
            self.quick_look = false;
            self.action_panel_state.open();
        }
    }

    /// Applies a type tab (决策 7: one unified relevance stream, the tabs are
    /// filters). Re-selecting the current tab is a no-op, so a chord cannot
    /// churn the result stream.
    fn set_filter(&mut self, chip: filters::TypeFilter) {
        if self.filters != chip {
            self.filters = chip;
            self.mark_search_dirty(true);
        }
    }

    // ---------- pointer / duplicate / menu / settings helpers ----------

    /// The UI clock in milliseconds. The reveal animation and the duplicate
    /// dwell/grace timers share this single clock domain, so a repaint delay
    /// is never computed against a different base (§30.1). A non-finite or
    /// negative `input.time` saturates to 0 through the `as u64` cast.
    fn now_ms(&self) -> u64 {
        (self.egui_ctx.input(|i| i.time).max(0.0) * 1000.0) as u64
    }

    /// The IPC filter set: type-chip extensions OR'd together, then the
    /// doc §15.2 meta filters (time/root/extension/size) ANDed on top.
    /// doc §15.2/§17.1: meta filters (time / root / size / directory prefix
    /// / extension box) force the filtered one-shot path — StreamSearch has
    /// no filter lanes and must never silently drop them.
    fn search_needs_filtered_path(chip: filters::TypeFilter, meta_active: bool) -> bool {
        !chip.is_unfiltered() || meta_active
    }

    /// Offline-root hiding is a GUI-side display filter and therefore needs
    /// the one-shot metadata-filter path whenever the daemon has told us the
    /// current root liveness. Until then, preserve streaming behavior.
    fn needs_filtered_path(
        chip: filters::TypeFilter,
        meta_active: bool,
        hide_offline: bool,
        has_status: bool,
    ) -> bool {
        Self::search_needs_filtered_path(chip, meta_active) || hide_offline && has_status
    }

    /// Effective indexed-root scope: an explicit / filter wins over the
    /// Settings default, so changing the default never silently rewrites a
    /// user's current filtered view (§29).
    fn effective_root_id(&self) -> Option<u64> {
        Self::effective_root_id_for(self.meta_filter.root_id, self.configured_default_root_id())
    }

    fn effective_root_id_for(meta_root: Option<u64>, default_root: Option<u64>) -> Option<u64> {
        meta_root.or(default_root)
    }

    /// A stale Settings root must not become a permanent empty-result trap.
    /// Treat unknown ids as unscoped until the user picks a live root.
    fn configured_default_root_id(&self) -> Option<u64> {
        Self::configured_default_root_id_for(self.settings.default_root_id, &self.roots)
    }

    fn configured_default_root_id_for(
        default_root_id: Option<u64>,
        roots: &[ps_ipc::RootInfo],
    ) -> Option<u64> {
        let default_root_id = default_root_id?;
        roots
            .iter()
            .any(|root| u64::try_from(root.id).ok() == Some(default_root_id))
            .then_some(default_root_id)
    }

    /// Builds the bounded root allowlist for “hide offline source results”.
    /// The engine ORs repeated `RootId` lanes; one unmatchable extension is
    /// the existing sentinel for “online scope is empty”.
    fn offline_root_filters_for(
        hide_offline: bool,
        default_root: Option<u64>,
        statuses: Option<&[ps_ipc::RootStatus]>,
        max_root_lanes: usize,
    ) -> Vec<ps_ipc::SearchFilter> {
        if !hide_offline || max_root_lanes == 0 {
            return Vec::new();
        }
        let Some(statuses) = statuses else {
            // The status snapshot is the source of truth for liveness; wait
            // for a refresh instead of making every result disappear.
            return Vec::new();
        };
        let online_roots: Vec<u64> = statuses
            .iter()
            .filter(|status| status.enabled && !status.offline)
            .filter_map(|status| u64::try_from(status.id).ok())
            .filter(|root_id| *root_id > 0)
            .collect();
        if let Some(default_root) = default_root
            && statuses
                .iter()
                .any(|status| u64::try_from(status.id).ok() == Some(default_root))
        {
            return if online_roots.contains(&default_root) {
                vec![ps_ipc::SearchFilter::RootId(default_root)]
            } else {
                vec![ps_ipc::SearchFilter::Extension("\u{1}offline".to_owned())]
            };
        }
        if online_roots.is_empty() {
            vec![ps_ipc::SearchFilter::Extension("\u{1}offline".to_owned())]
        } else if online_roots.len() > max_root_lanes {
            // Current IPC can express only bounded OR lanes. Showing every
            // result is safer than a partial allowlist that silently drops
            // reachable online results.
            Vec::new()
        } else {
            online_roots
                .into_iter()
                .map(ps_ipc::SearchFilter::RootId)
                .collect()
        }
    }

    /// Maps known backend error strings to user-facing Chinese. doc §17.1:
    /// a pre-`path_raw` index must answer the directory-prefix filter loudly
    /// ("reindex required"), never with silent empty results.
    fn friendly_backend_message(message: &str) -> String {
        let lowered = message.to_ascii_lowercase();
        if lowered.starts_with("io error:")
            || lowered.contains("connection closed by peer")
            || lowered.contains("server connection limit reached")
        {
            format!("后台搜索连接不可用，正在自动重连（{message}）")
        } else if message.contains("path_raw") && message.contains("reindex") {
            "目录过滤需要当前索引支持：请重新索引后再使用目录过滤".to_owned()
        } else {
            message.to_owned()
        }
    }

    fn build_filters(&self) -> Vec<ps_ipc::SearchFilter> {
        let now_ms = i64::try_from(self.now_ms()).unwrap_or(i64::MAX);
        let meta_extensions = self.meta_filter.extension_list();
        // doc §15.2: the extension box refines the type chips (AND). The
        // engine ORs repeated Extension filters, so the intersection is
        // computed here; an empty intersection is expressed as an extension
        // no indexed file can carry (zero matches on both lanes).
        let mut filters = if meta_extensions.is_empty() {
            self.filters.to_filters()
        } else {
            let narrowed =
                filters::effective_extensions(self.filters.extensions(), &meta_extensions);
            if narrowed.is_empty() {
                // Empty intersection: no extension can satisfy both lanes.
                vec![ps_ipc::SearchFilter::Extension("\u{1}no-match".to_owned())]
            } else {
                narrowed
                    .into_iter()
                    .map(ps_ipc::SearchFilter::Extension)
                    .collect()
            }
        };
        let mut meta_rest: Vec<ps_ipc::SearchFilter> = self
            .meta_filter
            .to_filters(now_ms)
            .into_iter()
            .filter(|f| !matches!(f, ps_ipc::SearchFilter::Extension(_)))
            .collect();
        if self.meta_filter.root_id.is_none() {
            let default_root_id = self.configured_default_root_id();
            let mut offline_root_filters = Self::offline_root_filters_for(
                self.settings.hide_offline_roots,
                default_root_id,
                self.index_status
                    .as_ref()
                    .map(|status| status.roots.as_slice()),
                ps_ipc::MAX_SEARCH_FILTERS
                    .saturating_sub(filters.len())
                    .saturating_sub(meta_rest.len()),
            );
            if offline_root_filters.is_empty() {
                if let Some(root_id) = default_root_id {
                    meta_rest.push(ps_ipc::SearchFilter::RootId(root_id));
                }
            } else {
                meta_rest.append(&mut offline_root_filters);
            }
        }
        filters.append(&mut meta_rest);
        filters
    }

    /// Closes the four-slot menu layer (§20). Deliberately does not touch
    /// focus — callers pick between [`App::restore_after_menu`] and a plain
    /// teardown (window hide, query change).
    fn close_menu(&mut self) {
        self.menu_open = false;
        self.menu_path = None;
        self.menu_name = None;
    }

    /// §21.2: after a popup closes the query keeps focus and the keyboard
    /// re-claims the Active Result; a stationary pointer must not keep it.
    fn restore_after_menu(&mut self) {
        self.close_menu();
        self.focus_search = true;
        self.active.restore_keyboard();
        self.egui_ctx.request_repaint();
    }

    /// Physical screen point for a logical window-space point, used by the
    /// native Shell menu (`TrackPopupMenuEx` works in device pixels, §82).
    fn physical_screen_point(&self, point: egui::Pos2) -> (i32, i32) {
        let ppp = f64::from(self.egui_ctx.pixels_per_point().max(0.25));
        let origin = self
            .egui_ctx
            .input(|i| i.viewport().inner_rect.map(|rect| rect.min))
            .unwrap_or(egui::Pos2::ZERO);
        let x = (f64::from(origin.x) + f64::from(point.x)) * ppp;
        let y = (f64::from(origin.y) + f64::from(point.y)) * ppp;
        let bound = f64::from(i32::MAX) - 1.0;
        (x.clamp(-bound, bound) as i32, y.clamp(-bound, bound) as i32)
    }

    /// Duplicate-group display state for one row, or `None` when the row has
    /// no exact duplicates (then no chevron/badge is drawn at all, §13.1).
    /// Child rows come from `SearchHit::duplicate_sample`, i.e. the locations
    /// the daemon already handed over — the hover path never touches disk
    /// (§22). Expanding the *whole* group on demand would need a second
    /// round-trip (documented gap: `Request::Duplicates` requires a
    /// `root_id` that a hit does not carry), so the `×N` badge stays a
    /// truthful aggregate while the sub-list shows the sampled locations.
    fn group_view_for(
        &mut self,
        object_id: u64,
        duplicates: u16,
        samples: usize,
        now_ms: u64,
    ) -> Option<views::GroupView> {
        if duplicates == 0 {
            return None;
        }
        let expanded = self.dupgate.is_expanded(object_id, now_ms);
        Some(views::GroupView {
            children: samples.min(views::MAX_CHILD_LINES),
            expanded,
            pinned: self.dupgate.state(object_id) == dupgate::GroupState::Pinned,
        })
    }

    /// Builds the bounded line-plan input for the visible rows. Ordering
    /// matches `runner.hits()`, truncated at `views::MAX_PARENT_LINES`.
    fn group_plan(&mut self, now_ms: u64) -> Vec<Option<views::GroupView>> {
        let metas: Vec<(u64, u16, usize)> = self
            .runner
            .hits()
            .iter()
            .take(views::MAX_PARENT_LINES)
            .map(|hit| (hit.object_id, hit.duplicates, hit.duplicate_sample.len()))
            .collect();
        metas
            .into_iter()
            .map(|(object_id, duplicates, samples)| {
                self.group_view_for(object_id, duplicates, samples, now_ms)
            })
            .collect()
    }

    fn open_target(&mut self, path: &str, name: &str) {
        // Zero-query panel (doc §24 "Recent opened"): every successful open
        // updates the local history so the launcher can surface it next time.
        let job = if self.settings.default_open == settings::OpenAction::Reveal {
            shell_ops::ShellJob::Reveal {
                path: PathBuf::from(path),
                name: name.to_owned(),
            }
        } else {
            shell_ops::ShellJob::Open {
                path: PathBuf::from(path),
                name: name.to_owned(),
                secs: None,
            }
        };
        if !self.submit_shell_job(job) {
            self.error_line = Some("Shell 操作队列不可用".to_owned());
            return;
        }
        self.status_text = format!("正在打开: {name}");
    }

    fn ensure_shell_ops(&mut self) -> bool {
        if self.shell_ops.is_none() {
            self.shell_ops = match shell_ops::ShellOps::new() {
                Ok(ops) => Some(ops),
                Err(err) => {
                    self.error_line = Some(format!("Shell 操作不可用: {err}"));
                    return false;
                }
            };
        }
        self.shell_ops.is_some()
    }

    fn submit_shell_job(&mut self, job: shell_ops::ShellJob) -> bool {
        if !self.ensure_shell_ops() {
            return false;
        }
        let Some(ops) = &self.shell_ops else {
            return false;
        };
        if !ops.submit(job) {
            self.error_line = Some("Shell 操作队列已满".to_owned());
            return false;
        }
        true
    }

    fn drain_shell_results(&mut self) {
        let Some(ops) = &mut self.shell_ops else {
            return;
        };
        let outcomes = ops.drain();
        for outcome in outcomes {
            match outcome.job {
                shell_ops::ShellJob::Open { path, name, .. } => match outcome.result {
                    Ok(()) => {
                        self.status_text = format!("已打开: {name}");
                        if Self::record_recent_open(
                            &mut self.recent,
                            true,
                            self.settings.use_local_history,
                            &path.display().to_string(),
                            &name,
                        ) {
                            self.persist_recent();
                        }
                    }
                    Err(err) => self.error_line = Some(format!("打开失败: {err}")),
                },
                shell_ops::ShellJob::Reveal { path, name } => match outcome.result {
                    Ok(()) => {
                        self.status_text = format!("已在文件管理器中显示: {name}");
                        if Self::record_recent_open(
                            &mut self.recent,
                            true,
                            self.settings.use_local_history,
                            &path.display().to_string(),
                            &name,
                        ) {
                            self.persist_recent();
                        }
                    }
                    Err(err) => self.error_line = Some(format!("显示失败: {err}")),
                },
                shell_ops::ShellJob::Terminal { .. } => match outcome.result {
                    Ok(()) => self.status_text = "已在此处打开终端".to_owned(),
                    Err(err) => self.error_line = Some(format!("终端启动失败: {err}")),
                },
            }
        }
        if !self
            .shell_ops
            .as_ref()
            .map(|ops| ops.is_idle())
            .unwrap_or(true)
        {
            self.egui_ctx
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    fn open_target_at(&mut self, path: &str, name: &str, secs: u32) {
        if self.settings.default_open == settings::OpenAction::Reveal {
            let job = shell_ops::ShellJob::Reveal {
                path: PathBuf::from(path),
                name: name.to_owned(),
            };
            if !self.submit_shell_job(job) {
                self.error_line = Some("Shell 操作队列不可用".to_owned());
            } else {
                self.status_text = format!("正在显示: {name}");
            }
        } else {
            let job = shell_ops::ShellJob::Open {
                path: PathBuf::from(path),
                name: name.to_owned(),
                secs: Some(secs),
            };
            if !self.submit_shell_job(job) {
                self.error_line = Some("Shell 操作队列不可用".to_owned());
            } else {
                self.status_text = format!("正在打开并跳转: {name}");
            }
        }
    }

    /// doc §40.3 Segment Jump: opens the file with the default player and
    /// seeks to `secs` when the platform player supports it (best-effort —
    /// an unknown player degrades to a plain open).
    fn record_recent_open(
        recent: &mut recent::RecentStore,
        opened: bool,
        use_local_history: bool,
        path: &str,
        name: &str,
    ) -> bool {
        opened && use_local_history && recent.record_file(path, name, "file")
    }

    fn reveal_target(&mut self, path: &str, name: &str) -> bool {
        let queued = self.submit_shell_job(shell_ops::ShellJob::Reveal {
            path: PathBuf::from(path),
            name: name.to_owned(),
        });
        if queued {
            self.status_text = format!("正在显示: {name}");
        }
        queued
    }

    fn open_terminal_for(&mut self, path: &str) {
        let pref = self.settings.terminal.clone();
        if !self.submit_shell_job(shell_ops::ShellJob::Terminal {
            path: PathBuf::from(path),
            pref,
        }) {
            self.error_line = Some("终端操作队列不可用".to_owned());
        } else {
            self.status_text = "正在打开终端…".to_owned();
        }
    }

    /// Content height of the current visible line plan (parent rows + any
    /// expanded duplicate children), bounded by the same ceiling the renderer
    /// uses (§7.2 content-driven grow; SS13.3 an opened group grows the
    /// window instead of pushing rows out of sight).
    fn plan_content_height(&mut self, now_ms: u64) -> f32 {
        let groups = self.group_plan(now_ms);
        let plan = views::plan_lines(&groups);
        views::total_height(&plan)
    }

    /// object_id of a physical row: the parent hit, or the duplicate sample
    /// child when child is set. Used to keep row-level state keyed by id
    /// (dupgate pin/hover, thumbnails, selected child).
    fn row_object_id(&self, parent: usize, child: Option<usize>) -> Option<u64> {
        let hit = self.runner.hits().get(parent)?;
        match child {
            None => Some(hit.object_id),
            Some(index) => hit
                .duplicate_sample
                .get(index)
                .map(|sample| sample.object_id),
        }
    }

    /// (path, name) of a physical row; the parent hit, or the duplicate
    /// sample child when child is set (§20 the four-slot menu acts on the
    /// row under the pointer).
    fn row_target(&self, parent: usize, child: Option<usize>) -> Option<(String, String)> {
        let hit = self.runner.hits().get(parent)?;
        match child {
            None => Some((hit.path.clone(), hit.name.clone())),
            Some(index) => hit
                .duplicate_sample
                .get(index)
                .map(|sample| (sample.path.clone(), sample.name.clone())),
        }
    }

    /// Opens the four-slot Quick Search menu for `path`/`name` at `origin`
    /// (§20/§21.2: the menu always targets the row under the pointer, never
    /// the keyboard Active Result). `path` unresolved means the caller had no
    /// physical target, which can only happen when no menu should appear.
    fn open_menu_at(&mut self, origin: egui::Pos2, path: Option<String>, name: Option<String>) {
        let Some(path) = path else {
            return;
        };
        self.menu_pos = origin;
        self.menu_path = Some(path);
        self.menu_name = name;
        // Fresh cursor every open: the menu is 5 rows, so rebuilding the nav
        // is cheaper and dumber than carrying stale-cursor rules (§20).
        self.menu_nav = menu::MenuNav::new(shellmenu::native_menu_supported());
        self.menu_open = true;
        self.menu_opens = self.menu_opens.saturating_add(1);
        self.egui_ctx.request_repaint();
    }

    fn activate_menu_slot(&mut self, slot: menu::Slot) {
        let target = self.menu_path.clone();
        let name = self.menu_name.clone().unwrap_or_default();
        if let Some(path) = target {
            match slot {
                menu::Slot::OpenFile => self.open_target(&path, &name),
                menu::Slot::Reveal => {
                    self.reveal_target(&path, &name);
                }
                menu::Slot::Terminal => self.open_terminal_for(&path),
                // §82: the Shell owns tracking from here on; our overlay
                // closes first and the outcome is polled from `logic`.
                menu::Slot::ShellMenu => self.show_native_menu(&path),
            }
        }
        self.restore_after_menu();
    }

    /// Lazily starts the dedicated STA shell-menu thread (§82: never on a
    /// query path) and queues one menu request (bounded: one at a time).
    fn show_native_menu(&mut self, path: &str) {
        if !shellmenu::native_menu_supported() {
            self.error_line = Some("本平台没有系统右键菜单能力".to_owned());
            return;
        }
        if self.shell_menu.is_none() {
            self.shell_menu = match shellmenu::ShellMenu::new() {
                Ok(shell_menu) => Some(shell_menu),
                Err(err) => {
                    self.error_line = Some(format!("系统右键菜单不可用: {err}"));
                    return;
                }
            };
        }
        let Some(shell_menu) = &self.shell_menu else {
            return;
        };
        let (x, y) = self.physical_screen_point(self.menu_pos);
        let request = shellmenu::MenuRequest {
            path: PathBuf::from(path),
            x,
            y,
            restore_foreground: own_foreground_hwnd(),
        };
        if let Err(err) = shell_menu.show(&request) {
            self.error_line = Some(format!("系统右键菜单: {err}"));
        }
    }

    /// §84 暂停索引: one toggle that sends the opposite of what the daemon
    /// last reported.
    fn toggle_index_pause(&mut self) {
        let action = if self.index_paused {
            IndexAction::Resume
        } else {
            IndexAction::Pause
        };
        self.status_text = if self.index_paused {
            "正在恢复索引…"
        } else {
            "正在暂停索引…"
        }
        .to_owned();
        self.send_aux(
            Pending::IndexControl {
                action: action.clone(),
            },
            Request::IndexControl { action },
        );
    }

    /// §82 diagnostics only: ask the Shell thread to enumerate the verbs of
    /// the Active Result. Fire-and-forget — `logic()` drains the reply, so a
    /// wedged third-party extension can never block or stall the UI.
    fn start_verb_probe(&mut self) {
        let Some(hit) = self.selected_hit().cloned() else {
            self.settings_panel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .set_verb_report(vec!["没有活动结果可探测".to_owned()]);
            self.wake_settings_viewport();
            return;
        };
        if self.shell_menu.is_none() {
            self.shell_menu = match shellmenu::ShellMenu::new() {
                Ok(shell_menu) => Some(shell_menu),
                Err(err) => {
                    self.settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .set_verb_report(vec![format!("探测失败: {err}")]);
                    self.wake_settings_viewport();
                    return;
                }
            };
        }
        let Some(shell_menu) = &self.shell_menu else {
            return;
        };
        match shell_menu.probe(std::path::Path::new(&hit.path)) {
            Ok(receiver) => {
                self.verbs_probe = Some(receiver);
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_verb_report(vec!["正在枚举…".to_owned()]);
                self.wake_settings_viewport();
            }
            Err(err) => {
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_verb_report(vec![format!("探测失败: {err}")]);
                self.wake_settings_viewport();
            }
        }
    }

    /// Normalises, persists and re-projects the settings (exclude rules and
    /// the duplicate dwell take effect immediately, no restart). The boolean
    /// tells the Save action whether the settings viewport may close.
    fn persist_settings_keep_draft(&mut self) -> bool {
        let normalized = self.settings.normalized();
        let root_scope_changed = normalized.default_root_id != self.settings.default_root_id;
        self.settings = normalized.clone();
        self.exclusions = Exclusions::new(&normalized.exclude_dirs, cfg!(windows));
        self.send_aux(
            Pending::IndexControl {
                action: IndexAction::SetExcludeDirs(normalized.exclude_dirs.clone()),
            },
            Request::IndexControl {
                action: IndexAction::SetExcludeDirs(normalized.exclude_dirs.clone()),
            },
        );
        self.send_index_mode(normalized.index_mode);
        views::set_density(normalized.ui_density);
        self.runner.set_top_k(normalized.max_results);
        self.dupgate
            .set_hover(dupgate::HoverExpand::from_millis_option(
                normalized.duplicate_hover_ms,
            ));
        #[cfg(windows)]
        winapi::set_pinned_launcher_key(match &normalized.launcher {
            settings::LauncherPlacement::Screen(key) => Some(key),
            settings::LauncherPlacement::FollowPointer => None,
        });
        if let Err(err) = settings::GuiSettings::save(&normalized, &self.data_dir) {
            self.error_line = Some(format!("设置保存失败: {err}"));
            self.set_settings_note(format!("设置保存失败: {err}"));
            return false;
        } else {
            self.set_settings_note("设置已保存".to_owned());
        }
        if root_scope_changed {
            self.mark_search_dirty(true);
        }
        true
    }

    /// Persists settings and refreshes the Settings draft from the applied
    /// state. Only whole-draft commits (Save/Reset All) should use this;
    /// immediate actions must keep unrelated draft edits intact.
    fn persist_settings(&mut self) -> bool {
        let saved = self.persist_settings_keep_draft();
        if saved {
            // Keep the dialog's draft in lockstep with what was actually applied.
            self.sync_settings_panel();
        }
        saved
    }

    /// Opens the Settings dialog (its own OS window) and refreshes the draft
    /// from applied settings.
    fn open_settings(&mut self) {
        self.sync_settings_panel();
        let display = self.settings_display();
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_from_app(&self.settings, display);
        self.wake_settings_viewport();
        note_repaint_arm();
        self.egui_ctx.request_repaint();
    }

    /// User-facing live summary for the Settings scan-location section. This
    /// is display-only: the daemon remains the authority for root state.
    fn settings_index_summary(&self) -> String {
        if self.backend_down {
            return "后台服务未连接，位置列表可能不是最新。".to_owned();
        }
        let Some(status) = &self.index_status else {
            return "正在读取索引状态…".to_owned();
        };
        let state = if self.index_paused {
            "已暂停"
        } else {
            "运行中"
        };
        format!(
            "索引 {state} · 对象 {} · 内容 {} · 待处理 {} · 重型任务 {}",
            status.object_docs, status.content_docs, status.pending_changes, status.heavy_pending
        )
    }

    /// Mirrors applied settings + display-only sections into the dialog draft
    /// without touching `open` (used by save/cancel/persist paths).
    fn sync_settings_panel(&self) {
        let display = self.settings_display();
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .sync_from_app(&self.settings, display);
    }

    fn settings_display(&self) -> settings_panel::PanelDisplay {
        settings_panel::PanelDisplay {
            hover_effective: self.hover_effective_label(),
            rules: self.exclusion_rule_lines(),
            launcher_monitors: self.launcher_monitor_labels(),
            roots: self.roots.clone(),
            root_statuses: self
                .index_status
                .as_ref()
                .map_or_else(Vec::new, |status| status.roots.clone()),
            index_summary: self.settings_index_summary(),
            backend_down: self.backend_down,
            index_paused: self.index_paused,
            backend_include_hidden: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_hidden_files, |status| {
                    status.include_hidden
                }),
            backend_index_mode: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_mode, |status| status.index_mode),
            backend_analysis_l2: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_l2, |status| status.l2),
            backend_analysis_l2_clip: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_l2_clip, |status| status.l2_clip),
            backend_analysis_video_frames: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_video_frames, |status| {
                    status.video_frames
                }),
            backend_analysis_video_asr_seconds: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_video_asr_seconds, |status| {
                    status.video_asr_seconds
                }),
            backend_analysis_concepts: self
                .index_status
                .as_ref()
                .map_or(self.settings.index_concepts, |status| status.concepts),
            governor_mode_supported: self.governor_mode_supported(),
            on_battery: self
                .index_status
                .as_ref()
                .and_then(|status| status.on_battery),
            user_uninterruptible: self
                .index_status
                .as_ref()
                .and_then(|status| status.user_uninterruptible),
            data_dir: self.data_dir.display().to_string(),
            ipc_endpoint: self.ipc_endpoint.clone(),
            daemon_capabilities: self.daemon_capabilities.clone(),
            model_status: self.model_status.clone(),
            autostart_supported: autostart::supported(),
            autostart_active: self.autostart_active,
            tray_supported: self.tray.is_some(),
        }
    }

    fn settings_is_open(&self) -> bool {
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_open()
    }

    /// Refreshes adapter-owned status while Settings is open. The backend
    /// state remains IPC-reply-driven; this only re-checks OS registration and
    /// requests one bounded IndexStatus snapshot every five seconds.
    fn refresh_settings_status(&mut self) {
        if !autostart::supported() || !self.settings_is_open() {
            return;
        }
        self.autostart_refresh_at_ms = next_settings_status_refresh_ms(self.now_ms());
        self.autostart_active = autostart::status().unwrap_or(self.autostart_active);
        if !self.backend_down {
            self.send_aux(Pending::IndexStatus, Request::IndexStatus);
        }
    }

    fn set_scan_note(&self, note: String) {
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_scan_note(note);
        self.wake_settings_viewport();
    }

    fn set_settings_note(&self, note: String) {
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_settings_note(note);
        self.wake_settings_viewport();
    }

    #[must_use]
    fn governor_mode_supported(&self) -> bool {
        self.daemon_capabilities
            .iter()
            .any(|capability| capability == "governor-mode")
    }

    fn send_index_mode(&mut self, mode: ps_ipc::IndexMode) {
        if !self.governor_mode_supported() {
            return;
        }
        self.send_aux(
            Pending::IndexControl {
                action: IndexAction::SetIndexMode(mode),
            },
            Request::IndexControl {
                action: IndexAction::SetIndexMode(mode),
            },
        );
    }

    fn send_analysis_lanes(&mut self) {
        if !self.analysis_lanes_supported() {
            return;
        }
        let action = IndexAction::SetAnalysisLanes {
            l2: self.settings.index_l2,
            l2_clip: self.settings.index_l2_clip,
            video_frames: self.settings.index_video_frames,
            video_asr_seconds: self.settings.index_video_asr_seconds,
            concepts: self.settings.index_concepts,
        };
        self.send_aux(
            Pending::IndexControl {
                action: action.clone(),
            },
            Request::IndexControl { action },
        );
    }

    #[must_use]
    fn analysis_lanes_supported(&self) -> bool {
        self.daemon_capabilities
            .iter()
            .any(|capability| capability == "analysis-lanes")
    }

    /// Live monitor list for the launcher-position picker: (physical key,
    /// display label). The label carries resolution, orientation and the
    /// primary marker so a vertical (portrait) screen is unambiguous.
    #[cfg(windows)]
    fn launcher_monitor_labels(&self) -> Vec<(String, String)> {
        winapi::enum_monitors()
            .into_iter()
            .enumerate()
            .map(|(index, mon)| {
                let width = mon.physical.2 - mon.physical.0;
                let height = mon.physical.3 - mon.physical.1;
                let orientation = if width >= height { "横屏" } else { "竖屏" };
                let primary = if mon.primary { " · 主屏" } else { "" };
                (
                    winapi::physical_key(&mon),
                    format!(
                        "屏幕 {} · {width}×{height} · {orientation}{primary}",
                        index + 1
                    ),
                )
            })
            .collect()
    }

    /// No monitor enumeration outside Windows: the picker only offers the
    /// default "follow the pointer" option.
    #[cfg(not(windows))]
    fn launcher_monitor_labels(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Display-only "当前生效" duplicate hover dwell label.
    fn hover_effective_label(&self) -> String {
        match self.dupgate.hover().millis() {
            Some(dwell) => format!("{dwell}ms"),
            None => "关闭".to_owned(),
        }
    }

    /// Display-only exclude rules with their covered-by-root flag.
    fn exclusion_rule_lines(&self) -> Vec<settings_panel::RuleLine> {
        self.exclusions
            .rules()
            .iter()
            .map(|rule| {
                let covered = self.roots.iter().any(|root| {
                    self.exclusions
                        .rule_under_root(rule, std::path::Path::new(&root.path))
                });
                settings_panel::RuleLine {
                    text: rule.display().to_string(),
                    covered,
                }
            })
            .collect()
    }

    /// Wakes the Settings viewport so an App-side update (probe reply, picker
    /// result, hotkey commit) repaints the dialog promptly.
    fn wake_settings_viewport(&self) {
        self.egui_ctx
            .request_repaint_after_for(Duration::ZERO, *settings_panel::VIEWPORT_ID);
    }

    /// Drains the Settings dialog's command queue on the main thread. Every
    /// command is human-paced and the queue is bounded (SS/AGENTS), so this
    /// never blocks and never grows.
    fn pump_settings(&mut self) {
        while let Ok(cmd) = self.settings_cmd_rx.try_recv() {
            match cmd {
                settings_panel::Cmd::Save => {
                    let desired = self
                        .settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .draft_clone()
                        .launch_at_login;
                    let Ok(actual) = autostart::status() else {
                        self.set_settings_note("读取开机启动状态失败".to_owned());
                        self.sync_settings_panel();
                        continue;
                    };
                    let autostart_changed = desired != actual;
                    if autostart_changed {
                        if let Err(err) = autostart::set_enabled(desired) {
                            self.set_settings_note(format!("开机启动保存失败: {err}"));
                            self.sync_settings_panel();
                            continue;
                        }
                        self.autostart_active = desired;
                    }
                    // Commit the dialog's draft: normalise + persist +
                    // re-project (persist_settings also re-syncs the draft).
                    self.settings = self
                        .settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .draft_clone();
                    let saved = self.persist_settings();
                    if saved {
                        self.settings_panel
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .close_from_app();
                    }
                    if !saved && autostart_changed {
                        match autostart::set_enabled(!desired) {
                            Ok(()) => self.autostart_active = !desired,
                            Err(err) => {
                                self.set_settings_note(format!(
                                    "设置保存失败，且开机启动状态恢复失败: {err}"
                                ));
                                self.wake_settings_viewport();
                                continue;
                            }
                        }
                        self.set_settings_note("设置保存失败，已恢复开机启动状态".to_owned());
                    }
                    self.wake_settings_viewport();
                }
                settings_panel::Cmd::Cancel => self.sync_settings_panel(),
                settings_panel::Cmd::ResetHotkey => self.restore_default_hotkey(),
                settings_panel::Cmd::ResetAll => {
                    let mut autostart_was_active = false;
                    match autostart::status() {
                        Ok(active) if autostart::supported() => autostart_was_active = active,
                        Ok(_) => {}
                        Err(err) => {
                            self.set_settings_note(format!("读取开机启动状态失败: {err}"));
                            self.wake_settings_viewport();
                            continue;
                        }
                    }
                    let keep_onboarding_done = self.settings.onboarding_done;
                    self.settings = settings::GuiSettings {
                        onboarding_done: keep_onboarding_done,
                        ..settings::GuiSettings::default()
                    };
                    let reset_saved = self.persist_settings();
                    if reset_saved {
                        self.send_aux(
                            Pending::IndexControl {
                                action: IndexAction::SetIncludeHidden(false),
                            },
                            Request::IndexControl {
                                action: IndexAction::SetIncludeHidden(false),
                            },
                        );
                        self.send_index_mode(self.settings.index_mode);
                        self.send_analysis_lanes();
                        if autostart_was_active {
                            if let Err(err) = autostart::set_enabled(false) {
                                self.set_settings_note(format!(
                                    "设置已恢复，但关闭开机启动失败: {err}"
                                ));
                                self.wake_settings_viewport();
                                continue;
                            }
                            self.autostart_active = false;
                        }
                        self.set_settings_note("已恢复默认设置".to_owned());
                    }
                    self.wake_settings_viewport();
                }
                settings_panel::Cmd::Hotkey(text) => self.commit_hotkey(&text),
                settings_panel::Cmd::Probe => self.start_verb_probe(),
                settings_panel::Cmd::ClearVerbs => {
                    self.verbs_probe = None;
                    self.settings_panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clear_verb_report();
                }
                settings_panel::Cmd::ClearSearchHistory => {
                    self.recent.clear_search_history();
                    self.persist_recent();
                    self.set_settings_note("已清理搜索历史".to_owned());
                }
                settings_panel::Cmd::ClearRecentFiles => {
                    self.recent.clear_recent_files();
                    self.persist_recent();
                    self.set_settings_note("已清理最近打开记录".to_owned());
                }
                settings_panel::Cmd::ClearPreviewCache => {
                    self.send_aux(Pending::ClearPreviewCache, Request::ClearPreviewCache);
                }
                settings_panel::Cmd::ClearNotes => {
                    self.send_aux(Pending::ClearNotes, Request::ClearNotes);
                }
                settings_panel::Cmd::ClearBookmarks => {
                    self.send_aux(Pending::ClearBookmarks, Request::ClearBookmarks);
                }
                settings_panel::Cmd::BackupBusiness { path } => {
                    let supported = self
                        .daemon_capabilities
                        .iter()
                        .any(|capability| capability == "business-backup");
                    if self.backend_down || !supported {
                        self.set_settings_note("后台未连接或不支持业务数据备份".to_owned());
                    } else {
                        self.send_aux(Pending::BackupBusiness, Request::BackupBusiness { path });
                    }
                }
                settings_panel::Cmd::RestoreBusiness { path } => {
                    let supported = self
                        .daemon_capabilities
                        .iter()
                        .any(|capability| capability == "business-backup");
                    if self.backend_down || !supported {
                        self.set_settings_note("后台未连接或不支持业务数据恢复".to_owned());
                    } else {
                        self.send_aux(Pending::RestoreBusiness, Request::RestoreBusiness { path });
                    }
                }
                settings_panel::Cmd::Pick(purpose) => self.start_pick(purpose),
                settings_panel::Cmd::AddScanRoot(path) => {
                    let label = picker::leaf_label(std::path::Path::new(&path));
                    self.send_aux(Pending::AddRoot, Request::AddRoot { root: path, label });
                }
                settings_panel::Cmd::ToggleScanRoot { id, enabled } => {
                    self.send_aux(
                        Pending::SetRoot { id, enabled },
                        Request::SetRoot { id, enabled },
                    );
                }
                settings_panel::Cmd::RemoveScanRoot(id) => {
                    self.send_aux(Pending::RemoveRoot { id }, Request::RemoveRoot { id });
                }
                settings_panel::Cmd::RescanAll => {
                    self.send_aux(
                        Pending::IndexControl {
                            action: IndexAction::RescanAll,
                        },
                        Request::IndexControl {
                            action: IndexAction::RescanAll,
                        },
                    );
                }
                settings_panel::Cmd::IndexControl(action) => {
                    self.send_aux(
                        Pending::IndexControl {
                            action: action.clone(),
                        },
                        Request::IndexControl { action },
                    );
                }
                settings_panel::Cmd::SetTrayEnabled(value) => {
                    self.settings.tray_enabled = value;
                    if self.persist_settings_keep_draft() {
                        let visibility = match (&self.tray, value) {
                            (Some(tray), _) => tray.set_visible(value),
                            (None, true) => Err(tray_icon::Error::OsError(std::io::Error::new(
                                std::io::ErrorKind::NotFound,
                                "tray adapter unavailable",
                            ))),
                            (None, false) => Ok(()),
                        };
                        if let Err(err) = visibility {
                            self.set_settings_note(format!("托盘状态切换失败: {err}"));
                        }
                    } else {
                        self.set_settings_note("托盘设置保存失败".to_owned());
                    }
                    self.wake_settings_viewport();
                }
                settings_panel::Cmd::SetHideOffline(value) => {
                    self.settings.hide_offline_roots = value;
                    if self.persist_settings_keep_draft() {
                        self.refresh_visible_results();
                    } else {
                        self.set_settings_note("隐藏离线来源设置保存失败".to_owned());
                    }
                    self.wake_settings_viewport();
                }
                settings_panel::Cmd::TestTerminal(terminal) => {
                    let note = match shell::open_terminal_here(&self.data_dir, &terminal) {
                        Ok(()) => "终端测试已启动".to_owned(),
                        Err(err) => format!("终端测试失败: {err}"),
                    };
                    self.set_settings_note(note);
                }
                settings_panel::Cmd::ExportDiagnostics => {
                    let note = match diagnostics::export(
                        &self.data_dir,
                        !self.backend_down,
                        &self.ipc_endpoint,
                        &self.settings_index_summary(),
                        &self.daemon_capabilities,
                        cfg!(windows),
                        self.autostart_active,
                    ) {
                        Ok(exported) => format!(
                            "诊断已导出: {}（{} 字节）",
                            exported.path.display(),
                            exported.bytes
                        ),
                        Err(err) => format!("诊断导出失败: {err}"),
                    };
                    self.set_settings_note(note);
                }
                settings_panel::Cmd::OpenLogDir => {
                    let note = match logs::open_log_dir(&self.data_dir) {
                        Ok(()) => format!("日志目录: {}", logs::log_dir(&self.data_dir).display()),
                        Err(err) => format!("打开日志目录失败: {err}"),
                    };
                    self.set_settings_note(note);
                }
                settings_panel::Cmd::ProbeBackend => {
                    self.reconnect_inflight = false;
                    self.reconnect_probe();
                    self.set_settings_note("正在探测后台连接…".to_owned());
                }
            }
        }
    }

    /// Opens the native folder picker (SS26). The dialog runs on its own
    /// thread; the UI only drains the slot later, so nothing here blocks.
    fn start_pick(&mut self, purpose: picker::Purpose) {
        let ctx = self.egui_ctx.clone();
        match self
            .folder_picker
            .pick(purpose, move || ctx.request_repaint())
        {
            Ok(()) => {
                self.picker_note.clear();
                self.picker_note_for = Some(purpose);
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_pick_busy(true);
            }
            // "\u{76ee}\u{5f55}\u{9009}\u{62e9}\u{5668}" = folder picker
            Err(err) => {
                self.error_line = Some(format!("\u{76ee}\u{5f55}\u{9009}\u{62e9}\u{5668}: {err}"));
            }
        }
        self.wake_settings_viewport();
    }

    /// Applies a finished pick: scan roots go to the daemon, exclude
    /// directories are persisted into the settings (SS26).
    fn apply_pick(&mut self, purpose: picker::Purpose, answer: Result<Option<PathBuf>, String>) {
        self.picker_note_for = Some(purpose);
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_pick_busy(false);
        match answer {
            Ok(Some(path)) => {
                let label = picker::leaf_label(&path);
                match purpose {
                    picker::Purpose::ScanRoot => {
                        // "\u{5df2}\u{6dfb}\u{52a0}" = added
                        self.picker_note = format!("\u{5df2}\u{6dfb}\u{52a0} {label}");
                        self.send_aux(
                            Pending::AddRoot,
                            Request::AddRoot {
                                root: path.to_string_lossy().into_owned(),
                                label,
                            },
                        );
                    }
                    picker::Purpose::ExcludeDir => {
                        // "\u{5df2}\u{6392}\u{9664}" = excluded
                        self.picker_note = format!("\u{5df2}\u{6392}\u{9664} {label}");
                        let rule_text = path.to_string_lossy().into_owned();
                        let added = if self
                            .settings
                            .exclude_dirs
                            .iter()
                            .any(|rule| rule.eq_ignore_ascii_case(&rule_text))
                        {
                            self.picker_note = "该路径已在排除列表中".to_owned();
                            false
                        } else if self.settings.exclude_dirs.len() >= ps_fs::MAX_RULES {
                            self.picker_note = format!("排除规则最多 {} 条", ps_fs::MAX_RULES);
                            false
                        } else {
                            self.picker_note = format!("已排除 {label}");
                            self.settings.exclude_dirs.push(rule_text);
                            self.apply_exclude_rules();
                            self.refresh_visible_results();
                            true
                        };
                        if added {
                            self.persist_settings_keep_draft();
                        }
                    }
                }
            }
            Ok(None) => {
                // "\u{5df2}\u{53d6}\u{6d88}" = cancelled
                self.picker_note = "\u{5df2}\u{53d6}\u{6d88}".to_owned();
            }
            Err(message) => {
                self.picker_note.clear();
                self.error_line = Some(format!(
                    "\u{76ee}\u{5f55}\u{9009}\u{62e9}\u{5668}: {message}"
                ));
            }
        }
        self.settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_picker_note(self.picker_note_for, self.picker_note.clone());
        self.wake_settings_viewport();
    }

    /// §85 transactional hotkey update: register the new chord FIRST, only
    /// then drop the old one, then persist. On failure the old chord keeps
    /// working and the dialog shows the conflict.
    fn commit_hotkey(&mut self, text: &str) {
        let spec = match hotkey::HotkeySpec::parse(text) {
            Ok(spec) => spec,
            Err(err) => {
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_hotkey_note(format!("无效组合: {err}"));
                self.wake_settings_viewport();
                return;
            }
        };
        if hotkey::same_spec(&self.settings.hotkey, &spec) {
            self.settings_panel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .set_hotkey_note(format!("已启用 {}", self.settings.hotkey));
            self.wake_settings_viewport();
            return;
        }
        match hotkey::GlobalHotkey::register(spec, self.hotkey_tx.clone()) {
            Ok(next) => {
                // Dropping the old handle unregisters it; it happens after the
                // new registration succeeded, so there is never a gap.
                let previous = self._hotkey.replace(next);
                drop(previous);
                self.settings.hotkey = spec.display();
                self.persist_settings_keep_draft();
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_hotkey_applied(self.settings.hotkey.clone());
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_hotkey_note(format!("已启用 {}", self.settings.hotkey));
                self.wake_settings_viewport();
            }
            Err(err) => {
                self.settings_panel
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .set_hotkey_note(format!("注册失败，保留 {}", self.settings.hotkey));
                self.error_line = Some(format!("快捷键 {spec} 冲突: {err}"));
                self.wake_settings_viewport();
            }
        }
    }

    /// Restores the platform default chord (§85: the user must always be able
    /// to get back to it).
    fn restore_default_hotkey(&mut self) {
        let text = hotkey::DEFAULT_HOTKEY.to_owned();
        self.commit_hotkey(&text);
    }

    // ---------- preview ----------

    fn recompute_preview(&mut self) {
        match self.selected_hit().cloned() {
            Some(hit) => {
                self.preview_item = Some(preview_item_from_hit(&hit));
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

    /// doc §25.3: tracks the note of the newly selected file. Invalidates
    /// the Inspector 备注 state first (so an in-flight reply for an old path
    /// cannot land on a new selection), then fires GetFileNote for file
    /// rows. Non-file rows (notes, bookmarks, folders, business objects)
    /// simply show nothing.
    fn refresh_file_note_for_selection(&mut self) {
        self.file_note = None;
        self.file_note_path = None;
        self.file_note_editing = false;
        self.file_note_saving = false;
        self.file_note_loading = false;
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        if hit.kind != "file" {
            return;
        }
        let path = hit.path;
        self.file_note_path = Some(path.clone());
        self.file_note_loading = true;
        self.send_aux(
            Pending::GetFileNote { path: path.clone() },
            Request::GetFileNote { path },
        );
    }

    /// doc §25.2: reload the collection list (window + Inspector combo).
    /// One request in flight at a time; a mutation reply calls this again
    /// after the previous list already settled.
    fn refresh_collections(&mut self) {
        if self.collections_loading {
            return;
        }
        self.collections_loading = true;
        self.send_aux(Pending::ListCollections, Request::ListCollections);
    }

    /// doc §25.2: reload the bounded schedule list. One request in flight at
    /// a time; mutation replies refresh only after the prior list settled.
    fn refresh_schedules(&mut self) {
        if self.schedules_loading {
            return;
        }
        self.schedules_loading = true;
        self.send_aux(Pending::ListSchedule, Request::ListSchedule);
    }

    /// doc §25.2: tracks the collections of the newly selected file.
    /// Invalidates first so an in-flight reply for an old path cannot land
    /// on a new selection; non-file rows show nothing.
    fn refresh_file_collections_for_selection(&mut self) {
        self.file_collections = Vec::new();
        self.file_collections_path = None;
        self.file_collections_loading = false;
        let Some(hit) = self.selected_hit().cloned() else {
            return;
        };
        if hit.kind != "file" {
            return;
        }
        let path = hit.path;
        self.file_collections_path = Some(path.clone());
        self.file_collections_loading = true;
        self.request_file_collections(&path);
    }

    /// doc §25.2: fires GetFileCollections for `path` when it is still the
    /// tracked selection (used after add/remove so the Inspector refreshes).
    fn request_file_collections(&mut self, path: &str) {
        if self.file_collections_path.as_deref() != Some(path) {
            return;
        }
        self.file_collections_loading = true;
        self.send_aux(
            Pending::GetFileCollections {
                path: path.to_owned(),
            },
            Request::GetFileCollections {
                path: path.to_owned(),
            },
        );
    }

    /// Inspector follows the Find-Similar selection: the Preview / Matches /
    /// Info / Related tabs and the Related "找相似" button act on the similar
    /// row being browsed (doc §62: pivot without losing the breadcrumb).
    fn recompute_similar_preview(&mut self) {
        let hit = self
            .similar
            .as_ref()
            .and_then(|s| s.selected.and_then(|index| s.rows.get(index)))
            .cloned();
        match hit {
            Some(hit) => {
                self.preview_item = Some(preview_item_from_hit(&hit));
                self.preview_texture = None;
                self.preview_loading = false;
                // Arm the settle gate so a photo/video preview decodes after
                // the standard debounce, like the runner-selected row.
                self.preview_gate
                    .on_change(Some(hit.object_id), self.now_ms());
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
            .or_else(|| {
                self.similar
                    .as_ref()
                    .and_then(|s| s.rows.iter().find(|h| h.object_id == object_id))
            })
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
        // In a Find-Similar session the breadcrumb list owns the selection;
        // the runner underneath stays frozen so its id is never the target.
        let sel = if self.similar.is_some() {
            self.similar
                .as_ref()
                .and_then(|s| s.selected.and_then(|index| s.rows.get(index)))
                .map(|hit| hit.object_id)
        } else {
            self.runner.selected_id()
        };
        if sel != self.last_selection {
            let changed = sel != self.last_selection;
            self.last_selection = sel;
            self.preview_gate.on_change(sel, now_ms);
            // The similar session recomputes its own preview on selection
            // change; re-running the runner-based recompute here would swap
            // the Inspector back to the frozen source row.
            if changed && self.similar.is_none() {
                self.recompute_preview();
                // doc §25.3: track the note of the newly selected file so
                // the Inspector 备注 section never shows a stale attachment.
                self.refresh_file_note_for_selection();
                // doc §25.2: same guard for the Inspector 收藏 section.
                self.refresh_file_collections_for_selection();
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
                SystemEvent::Show => self.show_window(),
                SystemEvent::HotkeyToggle | SystemEvent::TrayToggle => {
                    if self.window_shown {
                        self.hide_window();
                    } else {
                        self.show_window();
                    }
                }
                // §84 打开完整搜索: the same query, the deep workspace.
                SystemEvent::OpenFull => {
                    if self.workspace != Workspace::FullSearch {
                        self.set_workspace(Workspace::FullSearch);
                    }
                    self.show_window();
                }
                SystemEvent::Settings => {
                    // SS: settings is its own window, independent of the
                    // floating search box, so opening it does not summon the
                    // launcher.
                    self.open_settings();
                }
                // §84 暂停索引 toggles the daemon-side gate; the label stays
                // static because muda gives us no handle back after append
                // (documented gap), but `index_paused` mirrors the truth.
                SystemEvent::ToggleIndexPause => self.toggle_index_pause(),
                SystemEvent::Quit => {
                    self.quit_requested = true;
                    self.flush_window_state(true);
                    self.egui_ctx
                        .send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        self.pump_sys();
        self.pump_settings();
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
        let ctx = ui.ctx().clone();
        let _ = ctx;

        // Four-slot menu owns the keyboard while open (SS20): arrows move the
        // highlight, Enter/Right runs the selected slot, Left/Esc closes.
        if self.menu_open {
            if ui.input(|i| i.key_pressed(egui::Key::Escape))
                || ui.input(|i| i.key_pressed(egui::Key::ArrowLeft))
            {
                self.restore_after_menu();
            } else if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                self.menu_nav.move_by(1);
                self.egui_ctx.request_repaint();
            } else if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                self.menu_nav.move_by(-1);
                self.egui_ctx.request_repaint();
            } else if ui.input(|i| i.key_pressed(egui::Key::Enter))
                || ui.input(|i| i.key_pressed(egui::Key::ArrowRight))
            {
                if let Some(slot) = self.menu_nav.activate() {
                    self.activate_menu_slot(slot);
                } else {
                    self.restore_after_menu();
                }
            }
            return;
        }
        // Hotkey capture lives in the Settings window now (SS two windows):
        // handle_keys only owns the launcher/full-search keyboard.
        if self.quick_look {
            if ui.input(|i| i.key_pressed(egui::Key::Space) || i.key_pressed(egui::Key::Escape)) {
                self.quick_look = false;
                self.egui_ctx.request_repaint();
            }
            return;
        }
        if self.overlay_panel.is_some() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_overlay();
        }
        if self.action_panel {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.action_panel = false;
            }
            return;
        }

        let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
        let alt = ui.input(|i| i.modifiers.alt);

        if ctrl && ui.input(|i| i.key_pressed(egui::Key::K)) {
            self.toggle_action_panel();
            return;
        }
        if self.workspace == Workspace::FullSearch && ctrl {
            if ui.input(|i| i.key_pressed(egui::Key::T)) {
                self.new_search_session();
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::W)) {
                self.close_search_session();
                return;
            }
        }
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::L)) {
            self.focus_search = true;
            self.pending_select_all = true;
            return;
        }
        // Doc keyboard table §21.1: `/` opens the filter entry while the
        // box is empty (the chips row is hidden in the empty box-only
        // state). Both the key event and the text event are dropped, so the
        // slash opens the filters instead of being typed; Full Search keeps
        // its always-visible chips and types `/` normally.
        if self.workspace == Workspace::Launcher
            && self.query_draft.is_empty()
            && ui.input(|i| i.key_pressed(egui::Key::Slash))
        {
            ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Slash);
                i.events
                    .retain(|event| !matches!(event, egui::Event::Text(text) if text == "/"));
            });
            self.filters_revealed = true;
            self.focus_search = true;
            self.egui_ctx.request_repaint();
            return;
        }
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::C)) && self.selected_hit().is_some() {
            self.copy_selected_path(ui.ctx());
            return;
        }
        if alt && ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.selected_hit().is_some() {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::Enter));
            let hit = self.selected_hit().cloned();
            if let Some(hit) = hit {
                let origin = ui
                    .input(|i| i.viewport().inner_rect.map(|rect| rect.center()))
                    .unwrap_or(egui::Pos2::ZERO);
                self.open_menu_at(origin, Some(hit.path.clone()), Some(hit.name.clone()));
            }
            return;
        }
        if ctrl && ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.selected_hit().is_some() {
            ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter));
            self.reveal_selected();
            return;
        }
        // Doc keyboard table: `Ctrl/·+1..5` select the five fixed type tabs. The
        // mapping is pure (`filters::TypeFilter::from_digit`) because winit reads
        // the real modifier state, so no background harness can synthesize the
        // chord itself (FRAMEWORK_NOTES #8).
        if ctrl {
            for (key, digit) in [
                (egui::Key::Num1, '1'),
                (egui::Key::Num2, '2'),
                (egui::Key::Num3, '3'),
                (egui::Key::Num4, '4'),
                (egui::Key::Num5, '5'),
            ] {
                if ui.input(|i| i.key_pressed(key)) {
                    if let Some(chip) = filters::TypeFilter::from_digit(digit) {
                        self.set_filter(chip);
                    }
                    return;
                }
            }
        }
        // Floating search box Tab semantics (SS): the launcher owns Tab for
        // type switching — the box has no other Tab-highlightable spots, so a
        // plain Tab cycles the five type chips forward and Shift+Tab goes
        // backward (Spotlight-style). Full Search keeps egui's normal Tab
        // traversal because it is a regular decorated window.
        if self.workspace == Workspace::Launcher && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
            let shift = ui.input(|i| i.modifiers.shift);
            let mods = if shift {
                egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::NONE
            };
            ui.input_mut(|i| i.consume_key(mods, egui::Key::Tab));
            self.set_filter(if shift {
                self.filters.prev()
            } else {
                self.filters.next()
            });
            return;
        }

        // Find-Similar session keyboard (§62): the breadcrumb list replaces
        // the results column, so arrows/Enter act on it while it is active;
        // Esc returns to the untouched original results (Backspace stays a
        // text-edit key in the search box).
        if self.similar.is_some() {
            if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                self.active.note_key_select();
                self.similar_next();
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                self.active.note_key_select();
                self.similar_prev();
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.similar_selected().is_some() {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                self.open_similar_selected();
                return;
            }
            if ctrl
                && ui.input(|i| i.key_pressed(egui::Key::C))
                && let Some(index) = self.similar_selected()
                && let Some(hit) = self.similar_hit(index)
            {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::C));
                ui.ctx().copy_text(hit.path.clone());
                self.status_text = "已复制路径".into();
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                self.exit_similar();
                return;
            }
        }

        // Scenario G harness: the WinAPI harness cannot click the tray's
        // "打开完整搜索" nor the launcher's expand hint without moving the
        // user's pointer (FRAMEWORK_NOTES #8), so the opt-in harness drives
        // the workspace switch with F10/F11 - the same `set_workspace` the
        // tray menu and the hint invoke. `smoke_mode` is false unless the
        // harness env is set, so a normal run never sees this branch.
        if self.smoke_mode {
            if ui.input(|i| i.key_pressed(egui::Key::F10)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F10));
                if self.workspace != Workspace::FullSearch {
                    self.set_workspace(Workspace::FullSearch);
                }
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::F11)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F11));
                if self.workspace != Workspace::Launcher {
                    self.set_workspace(Workspace::Launcher);
                }
                return;
            }
            // Scenario GL harness: mirrors the 画廊/列表 click handler (the
            // harness cannot click the toggle without a real pointer,
            // FRAMEWORK_NOTES #8), so the smoke-mode F12 flips the gallery
            // exactly the way the selectable_label would.
            if ui.input(|i| i.key_pressed(egui::Key::F12)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F12));
                self.gallery = !self.gallery;
                let changed = self.window_state.set_gallery(self.gallery);
                self.window_state_dirty |= changed;
                self.scroll_target_row = None;
                self.egui_ctx.request_repaint();
                return;
            }
            // Scenario SI harness: Find-Similar (doc §17.4/§63) is entered
            // through the Inspector's 找相似 button or a file drop - neither
            // can be driven by the harness without a real pointer
            // (FRAMEWORK_NOTES #8) - so the smoke-mode F7 runs the same
            // `start_similar` on the Active Result.
            if ui.input(|i| i.key_pressed(egui::Key::F7)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F7));
                if let Some(hit) = self.selected_hit().cloned() {
                    self.start_similar(&preview_item_from_hit(&hit));
                }
                return;
            }
        }

        // Result navigation (Spotlight model: arrows stay out of the text
        // caret while results exist; modifiers still select text).
        if !self.runner.is_empty() {
            if self.gallery {
                // Gallery grid (doc §23.2): Right/Down step forward, Left/Up
                // step back; vertical arrows move a full row. The step must
                // match the *rendered* grid: `gallery_rows` lays the cells out
                // in the left results column, while `ui.available_width()` here
                // is the whole window - recomputing from it produced a 6-cell
                // row step on a 3-column grid (caught by smoke scenario GL).
                let cols = self.gallery_cols.max(1);
                if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
                    self.active.note_key_select();
                    self.gallery_select_by(1);
                    return;
                }
                if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                    self.active.note_key_select();
                    self.gallery_select_by(cols as i64);
                    return;
                }
                if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
                    self.active.note_key_select();
                    self.gallery_select_by(-1);
                    return;
                }
                if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                    self.active.note_key_select();
                    self.gallery_select_by(-(cols as i64));
                    return;
                }
            } else {
                if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
                    self.active.note_key_select();
                    if let Some(idx) = self.runner.select_next() {
                        self.scroll_target_row = Some(idx);
                    }
                    return;
                }
                if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
                    self.active.note_key_select();
                    if let Some(idx) = self.runner.select_prev() {
                        self.scroll_target_row = Some(idx);
                    }
                    return;
                }
            }
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && self.selected_hit().is_some() {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                self.open_selected();
                return;
            }
            // Scenario S harness: a live Ctrl modifier cannot be synthesized
            // through PostMessage (winit reads the real key state), so the
            // opt-in WinAPI harness drives Reveal with an otherwise unbound
            // function key. `smoke_mode` is false unless the harness env is
            // set, so a normal run never sees this branch.
            if self.smoke_mode && ui.input(|i| i.key_pressed(egui::Key::F9)) {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F9));
                self.reveal_selected();
                return;
            }
            // Right Arrow: manually pin-expand the selected group if it has
            // duplicates (SS13.3/SS21.1); Left Arrow collapses it again.
            if ui.input(|i| i.key_pressed(egui::Key::ArrowRight))
                && let Some(hit) = self.selected_hit()
                && hit.duplicates > 0
            {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight));
                self.dupgate.toggle_pinned(hit.object_id);
                self.egui_ctx.request_repaint();
                return;
            }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft))
                && let Some(hit) = self.selected_hit()
            {
                ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft));
                self.dupgate.collapse(hit.object_id);
                self.egui_ctx.request_repaint();
                return;
            }
            // Space = Quick Look only when the query is settled (§20): a draft
            // still being coalesced counts as composing text, and so does a
            // stream whose frames have not all landed (the selection may still
            // be about to move). While composing a space is a literal character.
            if ui.input(|i| i.key_pressed(egui::Key::Space))
                && self.selected_hit().is_some()
                && !self.search_dirty
                && self.search_inflight.is_none()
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
            } else if self.similar.is_some() {
                self.exit_similar();
            } else {
                self.hide_window();
            }
        }
    }

    // ---------- render: shared header ----------

    fn search_bar(&mut self, ui: &mut egui::Ui) {
        // The launcher has one outer surface: the DWM-rounded window owns the
        // corners and the TextEdit body owns the compact launcher. Full Search
        // keeps a rounded 56 dp input; egui's focus ring remains off in both
        // cases. Shrinking the row by 8 dp on both sides made the input feel
        // like a narrow 40 dp strip even though the outer search box was the
        // documented 56 dp.
        let compact_launcher = self.workspace == Workspace::Launcher && !self.launcher_has_tabs();
        let (rect, search_row) = ui.allocate_exact_size(
            egui::vec2(
                ui.available_width(),
                launcher_search_height(ui.available_height(), compact_launcher),
            ),
            egui::Sense::click(),
        );
        self.record_zone("search", rect);
        let inner = rect;
        // The TextEdit body owns the whole search row so no window/panel fill
        // can show through beside it, even in the dark theme. The magnifier and
        // clear control are overlays; the edit margins reserve their hit space.
        let edit_width = inner.width();
        let launcher_surface = self.workspace == Workspace::Launcher;
        let field_radius = if launcher_surface {
            egui::CornerRadius::same(0)
        } else {
            egui::CornerRadius::same(SEARCH_BOX_RADIUS)
        };
        ui.painter().rect_filled(
            inner,
            field_radius,
            crate::theme::search_field_fill(ui.visuals()),
        );
        if !launcher_surface {
            ui.painter().rect_stroke(
                inner,
                field_radius,
                egui::Stroke::new(1.0, crate::theme::search_field_stroke(ui.visuals())),
                egui::StrokeKind::Inside,
            );
        }
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                {
                    let edit = egui::TextEdit::singleline(&mut self.query_draft)
                        .hint_text("搜索电脑上的任何内容…")
                        .font(egui::FontId::proportional(SEARCH_QUERY_FONT_SIZE))
                        .vertical_align(egui::Align::Center)
                        .desired_width(edit_width)
                        // A custom frame is the only way in egui 0.36 to stop
                        // TextEdit painting its bright selection-coloured focus
                        // ring: with `frame.is_some()` egui leaves the frame we
                        // chose alone, so the box keeps one 1 px low-contrast
                        // border in both focus states (§31.2).
                        .frame(
                            egui::Frame::NONE
                                .fill(egui::Color32::TRANSPARENT)
                                .corner_radius(egui::CornerRadius::same(if launcher_surface {
                                    0
                                } else {
                                    SEARCH_BOX_RADIUS
                                }))
                                .inner_margin(egui::Margin {
                                    left: (views::SEARCH_ICON_SIZE + ui.spacing().item_spacing.x)
                                        .round() as i8,
                                    right: views::SEARCH_CLEAR_TARGET as i8,
                                    top: 0,
                                    bottom: 0,
                                })
                                .stroke(egui::Stroke::NONE),
                        );
                    let resp = ui.add_sized(egui::vec2(edit_width, inner.height()), edit);
                    if resp.has_focus() {
                        ui.painter().rect_stroke(
                            inner,
                            field_radius,
                            crate::theme::search_field_focus_stroke(ui.visuals()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let icon_rect = egui::Rect::from_min_size(
                        inner.min,
                        egui::vec2(views::SEARCH_ICON_SIZE, inner.height()),
                    );
                    let mut icon_ui =
                        ui.new_child(egui::UiBuilder::new().max_rect(icon_rect).layout(
                            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
                        ));
                    views::search_icon(&mut icon_ui);
                    if search_row.clicked() {
                        resp.request_focus();
                    }
                    if self.workspace == Workspace::Launcher {
                        // The launcher reserves Tab for type switching, so egui
                        // focus traversal must never move focus out of the box
                        // (SS: no extra Tab-highlightable spots). egui 0.36's
                        // arrow-key focus navigation would otherwise move the
                        // keyboard focus to the result row under the cursor the
                        // moment the user pressed Down to navigate the list, and
                        // subsequent typing would stop reaching the box; the
                        // arrows (and Tab) stay owned by the app's own list
                        // navigation (Spotlight model).
                        ui.memory_mut(|mem| {
                            mem.set_focus_lock_filter(
                                resp.id,
                                egui::EventFilter {
                                    tab: true,
                                    horizontal_arrows: true,
                                    vertical_arrows: true,
                                    ..Default::default()
                                },
                            )
                        });
                    }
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
                    if !self.query_draft.is_empty() {
                        let clear_rect = egui::Rect::from_min_size(
                            egui::pos2(
                                inner.right() - views::SEARCH_CLEAR_TARGET,
                                inner.center().y - views::SEARCH_CLEAR_TARGET / 2.0,
                            ),
                            egui::vec2(views::SEARCH_CLEAR_TARGET, views::SEARCH_CLEAR_TARGET),
                        );
                        let mut clear_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(clear_rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        let clear = views::clear_button(&mut clear_ui);
                        if clear.clicked {
                            self.query_draft.clear();
                            self.mark_search_dirty(true);
                        }
                    }
                }
            },
        );
    }

    /// Records a smoke-mode click zone: the last rendered rect of one named
    /// widget. A no-op outside smoke runs, so production pays nothing.
    fn record_zone(&mut self, zone: &'static str, rect: egui::Rect) {
        if self.smoke_mode {
            self.smoke_zones.insert(zone, rect);
        }
    }

    /// Zone name of a type chip for the smoke harness (scenario CL).
    fn chip_zone(chip: filters::TypeFilter) -> &'static str {
        match chip {
            filters::TypeFilter::All => "chip-all",
            filters::TypeFilter::Documents => "chip-doc",
            filters::TypeFilter::Images => "chip-img",
            filters::TypeFilter::Videos => "chip-vid",
            filters::TypeFilter::Audio => "chip-aud",
        }
    }

    fn filter_chips(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for chip in filters::TYPE_FILTERS {
                let selected = self.filters == chip;
                // Chips are plain clickable labels, not focusable widgets: the
                // floating search box must have nothing Tab can highlight
                // (SS Tab semantics). The selected pill keeps the visual of
                // the old SelectableLabel without entering focus traversal.
                // Fixed 30 dp pill (§31.2 tab height 30 / radius 8): painted by
                // views::chip so the strip is exactly launcher::TABS_H tall for
                // any font. Still a clickable rect, never a focusable widget --
                // the floating box has nothing Tab can highlight.
                let outcome = views::chip(ui, chip.label(), selected, launcher::TAB_ITEM_H);
                self.record_zone(Self::chip_zone(chip), outcome.rect);
                if outcome.clicked {
                    self.set_filter(chip);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // doc §15.2: the "更多筛选" toggle opens the floating panel
                // (time / source / extension / size). The label shows a
                // summary once a meta filter is active, like the type chips
                // it is a plain clickable label — nothing Tab-focusable.
                let meta_active = self.meta_filter.is_active();
                let meta_label = if meta_active {
                    let mut summary = self.meta_filter.summary();
                    // Resolve the abstract "指定来源" marker to the real root
                    // label (doc §17.1 crumbs set this filter from Related).
                    if let Some(root) = self
                        .roots
                        .iter()
                        .find(|root| u64::try_from(root.id).ok() == self.meta_filter.root_id)
                    {
                        if summary.contains("指定来源") {
                            summary = summary.replacen("指定来源", &root.label, 1);
                        } else if !summary.is_empty() {
                            summary = format!("{} · {summary}", root.label);
                        }
                    }
                    if summary.is_empty() {
                        "筛选".to_owned()
                    } else {
                        format!("筛选: {summary}")
                    }
                } else {
                    "筛选".to_owned()
                };
                let meta_opened = egui::Frame::NONE
                    .fill(if meta_active {
                        crate::theme::active_fill(ui.visuals())
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        let response = ui
                            .add(
                                egui::Label::new(meta_label)
                                    .selectable(false)
                                    .sense(egui::Sense::CLICK),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        self.record_zone("chip-meta", response.rect);
                        response.clicked()
                    })
                    .inner;
                if meta_opened {
                    self.set_overlay(OverlayPanel::MetaFilter);
                }
                let builder_opened = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(if self.overlay_is_open(OverlayPanel::QueryBuilder) {
                                "Builder".to_owned()
                            } else {
                                "+ Builder".to_owned()
                            })
                            .selectable(false)
                            .sense(egui::Sense::CLICK),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    })
                    .inner;
                if builder_opened {
                    self.set_overlay(OverlayPanel::QueryBuilder);
                }
                let opened = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new("来源")
                                .selectable(false)
                                .sense(egui::Sense::CLICK),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    })
                    .inner;
                if opened {
                    self.set_overlay(OverlayPanel::Sources);
                }
                let collections_opened = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new("收藏")
                                .selectable(false)
                                .sense(egui::Sense::CLICK),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    })
                    .inner;
                if collections_opened {
                    self.set_overlay(OverlayPanel::Collections);
                }
                let schedules_opened = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new("日程")
                                .selectable(false)
                                .sense(egui::Sense::CLICK),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    })
                    .inner;
                if schedules_opened {
                    self.set_overlay(OverlayPanel::Schedules);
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

    /// Draws the virtualized result list (SS30.4). Only the lines inside the
    /// viewport plus [`views::OVERSCAN_LINES`] get a widget tree, and the plan
    /// itself is capped at `MAX_PARENT_LINES * (1 + MAX_CHILD_LINES)`, so a
    /// 200-hit response can never build 200 row trees.
    ///
    /// This is also the single place where the pointer is observed: hover feeds
    /// the duplicate dwell (SS13.4), pointer motion arbitrates the Active
    /// Result (SS21.2) and every row click is collected and replayed after the
    /// closure, so no `&mut self` state machine ever runs inside a paint pass.
    fn results_rows(&mut self, ui: &mut egui::Ui) {
        if self.runner.is_empty() {
            return;
        }
        let now_ms = self.now_ms();
        // The duplicate dwell and the collapse grace advance here and nowhere
        // else: one clock, one advance per painted frame (SS30.1).
        let groups = self.group_plan(now_ms);
        let plan = views::plan_lines(&groups);
        let offsets = views::line_offsets(&plan);
        let total_h = views::total_height(&plan);
        let viewport_h = ui.available_height().max(1.0);
        let max_offset = (total_h - viewport_h).max(0.0);
        // One-shot navigation scroll: arrow keys arm `scroll_target_row` and
        // this frame consumes it, so a selected row on its own never asks for
        // another repaint (SS30.1).
        let scroll_target = self.scroll_target_row.take();
        // Minimal reveal (doc: once the user navigates, the visible region is
        // locked): an arrow key may only move the list when the newly selected
        // row has actually left the viewport, never jump it to the top edge.
        let scroll_area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        let scroll_area = match scroll_target {
            Some(0) => scroll_area.vertical_scroll_offset(0.0),
            Some(row) => {
                let target = views::parent_line_offset(&offsets, &plan, row)
                    .zip(Some(views::parent_block_height(&plan, row)));
                match target {
                    Some((row_top, row_h)) => {
                        scroll_area.vertical_scroll_offset(views::reveal_offset(
                            self.scroll_offset_px,
                            row_top,
                            row_h,
                            viewport_h,
                            max_offset,
                        ))
                    }
                    None => scroll_area,
                }
            }
            None => scroll_area,
        };
        let selected = self.runner.selected_index();
        let active_child = self.selected_child;
        let hits = self.runner.hits();
        // Bounded scratch: at most one entry per *rendered* line, and the
        // rendered set is the visible range of a capped plan.
        let mut actions: Vec<(usize, Option<usize>, views::RowAction)> = Vec::new();
        let mut hovered_parent: Option<usize> = None;
        let mut hovered_child: Option<(usize, usize)> = None;
        let output = scroll_area.show_viewport(ui, |ui, viewport| {
            if !viewport.is_positive() {
                return;
            }
            // The offset maths assumes a gapless stack of fixed-height lines;
            // inherited item spacing would silently invalidate it.
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.set_height(total_h);
            let top = if viewport.min.y.is_finite() {
                viewport.min.y.max(0.0)
            } else {
                0.0
            };
            let height = if viewport.max.y.is_finite() {
                (viewport.max.y - top).max(1.0)
            } else {
                viewport_h
            };
            let range = views::visible_range(&offsets, top, height);
            // Harness scenario SC observes this frame; in-process on purpose.
            note_frame_lines(range.len(), range.start, plan.len());
            let content_top = ui.max_rect().top();
            let rect = egui::Rect::from_x_y_ranges(
                ui.max_rect().x_range(),
                (content_top + offsets[range.start])..=(content_top + offsets[range.end]),
            );
            ui.scope_builder(
                egui::UiBuilder::new()
                    .id_salt("omni-result-lines")
                    .max_rect(rect),
                |ui| {
                    for index in range {
                        match plan[index] {
                            views::Line::Parent(parent) => {
                                let Some(hit) = hits.get(parent) else {
                                    continue;
                                };
                                let group = groups.get(parent).copied().flatten();
                                let stale = query::indexed_file_is_stale(
                                    hit,
                                    self.sortmeta.get(hit.object_id),
                                );
                                let outcome = views::result_row(
                                    ui,
                                    hit,
                                    self.thumb_textures.get(&hit.object_id),
                                    selected == Some(parent),
                                    group.as_ref(),
                                    self.settings.duplicate_badge,
                                    stale,
                                );
                                if outcome.hovered {
                                    hovered_parent = Some(parent);
                                }
                                if let Some(action) = outcome.action {
                                    actions.push((parent, None, action));
                                }
                            }
                            views::Line::Child { parent, child } => {
                                let Some(sample) = hits
                                    .get(parent)
                                    .and_then(|hit| hit.duplicate_sample.get(child))
                                else {
                                    continue;
                                };
                                let outcome = views::child_row(
                                    ui,
                                    sample,
                                    active_child == Some(sample.object_id),
                                );
                                if outcome.hovered {
                                    hovered_child = Some((parent, child));
                                }
                                if let Some(action) = outcome.action {
                                    actions.push((parent, Some(child), action));
                                }
                            }
                        }
                    }
                },
            );
        });
        self.scroll_offset_px = output.state.offset.y;
        // SS13.4: wheel, a pressed button or a lost window cancels the dwell at
        // once; hover only ever *arms* it.
        let cancelled = ui.input(|i| {
            i.smooth_scroll_delta != egui::Vec2::ZERO
                || i.pointer.any_pressed()
                || i.pointer.any_down()
                || !i.focused
        });
        let hover_id = hovered_parent
            .and_then(|row| hits.get(row))
            .map(|hit| hit.object_id);
        let hover_has_duplicates = hovered_parent
            .and_then(|row| hits.get(row))
            .is_some_and(|hit| hit.duplicates > 0);
        if cancelled {
            self.dupgate.cancel_dwell(now_ms);
        } else {
            self.dupgate
                .note_hover(hover_id, hover_has_duplicates, now_ms);
        }
        self.hover_row = hovered_parent;
        self.hover_child = hovered_child;
        // A child selection only exists while the pointer is still inside the
        // sub-list; once it leaves, the parent row is the target again (SS13.3).
        if self.hover_child.is_none() {
            self.selected_child = None;
        }
        // SS21.2 last-input-wins: a pointer that actually moved takes the Active
        // Result over exactly once; a resting cursor never steals it back.
        let pointer = ui.ctx().pointer_hover_pos();
        if let Some(pos) = pointer {
            if self.active.note_pointer_motion(pos.x, pos.y)
                && let Some(row) = hovered_parent
            {
                self.runner.select_index(row);
            }
        } else {
            // Cursor outside the window: forget the reference so re-entry only
            // anchors instead of teleporting the Active Result (§21.2).
            self.active.reset_anchor();
        }
        for (parent, child, action) in actions {
            match action {
                views::RowAction::Select => {
                    self.active.note_click();
                    self.runner.select_index(parent);
                }
                views::RowAction::Open => {
                    self.active.note_click();
                    self.runner.select_index(parent);
                    self.open_selected();
                }
                views::RowAction::ToggleGroup => {
                    let Some(id) = self.row_object_id(parent, None) else {
                        continue;
                    };
                    self.active.note_click();
                    self.dupgate.toggle_pinned(id);
                }
                views::RowAction::Context | views::RowAction::ChildContext => {
                    let target = self.row_target(parent, child);
                    let origin = pointer.unwrap_or(self.menu_pos);
                    if let Some((path, name)) = target {
                        self.open_menu_at(origin, Some(path), Some(name));
                    }
                }
                views::RowAction::DragOut => {
                    self.active.note_click();
                    if let Some((path, _)) = self.row_target(parent, child) {
                        #[cfg(windows)]
                        self.drag_out_row(ui, &path);
                        #[cfg(not(windows))]
                        {
                            let _ = path;
                            Self::end_drag_out(ui.ctx());
                        }
                    }
                }
                views::RowAction::ChildSelect | views::RowAction::ChildOpen => {
                    let Some(id) = self.row_object_id(parent, child) else {
                        continue;
                    };
                    let target = self.row_target(parent, child);
                    self.active.note_click();
                    self.runner.select_index(parent);
                    self.selected_child = Some(id);
                    if action == views::RowAction::ChildOpen
                        && let Some((path, name)) = target
                    {
                        self.open_target(&path, &name);
                    }
                }
            }
        }
    }

    // ---------- gallery view (doc §23.2) ----------

    /// Moves the runner selection by `delta` grid cells (clamped, no wrap),
    /// arming the one-shot scroll reveal for the newly selected cell.
    fn gallery_select_by(&mut self, delta: i64) {
        let count = self.runner.hits().len();
        if count == 0 {
            return;
        }
        let current = self.runner.selected_index().unwrap_or(0) as i64;
        let target = (current + delta).clamp(0, (count - 1) as i64) as usize;
        if let Some(index) = self.runner.select_index(target) {
            self.scroll_target_row = Some(index);
        }
    }

    /// Renders Full Search results as a virtualized rules grid (doc §23.2):
    /// fixed cell size, no waterfall; only visible cells are laid out and
    /// their thumbnails come from the shared row-thumb service, so switching
    /// list/gallery reuses already-decoded textures.
    fn gallery_rows(&mut self, ui: &mut egui::Ui) {
        let hits = self.runner.hits();
        if hits.is_empty() {
            return;
        }
        let cols = gallery_cols_for(ui.available_width());
        self.gallery_cols = cols;
        let cell_w = (ui.available_width() - GALLERY_GAP * (cols as f32 - 1.0)) / cols as f32;
        let cell_h = GALLERY_IMG_H + GALLERY_TEXT_H;
        let stride = cell_h + GALLERY_GAP;
        let rows = hits.len().div_ceil(cols);
        let total_h = rows as f32 * stride;
        let viewport_h = ui.available_height().max(1.0);
        let max_offset = (total_h - viewport_h).max(0.0);
        let selected = self.runner.selected_index();
        let scroll_target = self.scroll_target_row.take();
        let mut scroll_area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if let Some(index) = scroll_target {
            let row = (index / cols) as f32;
            scroll_area = scroll_area.vertical_scroll_offset((row * stride).min(max_offset));
        }
        let mut actions: Vec<(usize, views::RowAction)> = Vec::new();
        let mut visible = 0usize;
        scroll_area.show_viewport(ui, |ui, viewport| {
            if !viewport.is_positive() {
                return;
            }
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.set_height(total_h);
            let top = viewport.min.y.max(0.0);
            let height = (viewport.max.y - top).max(1.0);
            let first_row = (top / stride).floor() as usize;
            let last_row = (((top + height) / stride).ceil() as usize).min(rows);
            let content_top = ui.max_rect().top();
            let left = ui.max_rect().left();
            for row in first_row..last_row {
                for col in 0..cols {
                    let index = row * cols + col;
                    let Some(hit) = hits.get(index) else {
                        break;
                    };
                    let stale = self
                        .sortmeta
                        .get(hit.object_id)
                        .is_some_and(|meta| query::indexed_file_is_stale(hit, Some(meta)));
                    visible += 1;
                    let rect = egui::Rect::from_min_size(
                        egui::pos2(
                            left + col as f32 * (cell_w + GALLERY_GAP),
                            content_top + row as f32 * stride,
                        ),
                        egui::vec2(cell_w, cell_h),
                    );
                    let img_rect =
                        egui::Rect::from_min_size(rect.min, egui::vec2(cell_w, GALLERY_IMG_H));
                    let painter = ui.painter();
                    if selected == Some(index) {
                        painter.rect_filled(
                            rect,
                            egui::CornerRadius::same(8),
                            crate::theme::active_fill(ui.visuals()),
                        );
                    }
                    match self.thumb_textures.get(&hit.object_id) {
                        Some(texture) => {
                            painter.image(
                                texture.id(),
                                img_rect,
                                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                                egui::Color32::WHITE,
                            );
                        }
                        None => {
                            painter.rect_filled(
                                img_rect,
                                egui::CornerRadius::same(8),
                                ui.visuals().extreme_bg_color,
                            );
                            painter.text(
                                img_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                views::kind_glyph(&hit.kind, &hit.path),
                                egui::FontId::proportional(30.0),
                                egui::Color32::from_rgb(150, 160, 175),
                            );
                        }
                    }
                    if selected == Some(index) {
                        painter.rect_stroke(
                            rect,
                            egui::CornerRadius::same(8),
                            egui::Stroke::new(1.0, crate::theme::active_stroke(ui.visuals())),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let text_rect = egui::Rect::from_min_size(
                        egui::pos2(rect.left() + 6.0, img_rect.bottom() + 4.0),
                        egui::vec2(cell_w - 12.0, GALLERY_TEXT_H - 8.0),
                    );
                    let clipped = painter.with_clip_rect(text_rect);
                    clipped.text(
                        text_rect.left_top(),
                        egui::Align2::LEFT_TOP,
                        &hit.name,
                        egui::FontId::proportional(12.5),
                        ui.visuals().strong_text_color(),
                    );
                    clipped.text(
                        egui::pos2(text_rect.left(), text_rect.top() + 18.0),
                        egui::Align2::LEFT_TOP,
                        views::stale_badge(&hit.kind, &hit.path, stale),
                        egui::FontId::proportional(10.5),
                        if stale {
                            crate::views::STALE_COLOR
                        } else {
                            ui.visuals().weak_text_color()
                        },
                    );
                    let response = ui.interact(
                        rect,
                        ui.id().with(("gallery", hit.object_id)),
                        egui::Sense::click(),
                    );
                    if response.double_clicked() {
                        actions.push((index, views::RowAction::Open));
                    } else if response.clicked() {
                        actions.push((index, views::RowAction::Select));
                    } else if response.secondary_clicked() {
                        actions.push((index, views::RowAction::Context));
                    }
                }
            }
        });
        // Feed the row-thumb budget with what the grid actually showed plus a
        // small overscan, so scrolling the gallery keeps thumbs ahead (§30.2).
        self.visible_rows_budget = visible.saturating_add(6).max(1);
        for (index, action) in actions {
            match action {
                views::RowAction::Select => {
                    self.active.note_click();
                    self.runner.select_index(index);
                }
                views::RowAction::Open => {
                    self.active.note_click();
                    self.runner.select_index(index);
                    self.open_selected();
                }
                views::RowAction::Context => {
                    if let Some(hit) = self.runner.hits().get(index) {
                        let origin = ui.ctx().pointer_hover_pos().unwrap_or(self.menu_pos);
                        self.open_menu_at(origin, Some(hit.path.clone()), Some(hit.name.clone()));
                    }
                }
                _ => {}
            }
        }
    }

    fn results_area(&mut self, ui: &mut egui::Ui) {
        // A Find-Similar session owns the results column: breadcrumb + Back
        // + the relation answer rows (§62/§63). The runner underneath keeps
        // the original query and selection untouched.
        if self.similar.is_some() {
            self.similar_area(ui);
            return;
        }
        if self.runner.is_empty() {
            ui.add_space(20.0);
            // Doc SS34: an empty Launcher always says why, in user terms.
            let text = empty_state_text(self.empty_state_context());
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(text)
                        .size(13.0)
                        .color(ui.visuals().weak_text_color()),
                );
            });
            return;
        }
        if self.details {
            self.details_table(ui);
        } else {
            let row_h = views::row_height();
            self.visible_rows_budget = (ui.available_height() / row_h).ceil().max(1.0) as usize;
            self.results_rows(ui);
        }
    }

    /// Full Search Details/Table (doc §57.2): a sticky metadata header plus
    /// virtualized fixed-height rows. Actions are collected and replayed after
    /// the ScrollArea closes, matching the list/gallery state machine.
    fn details_table(&mut self, ui: &mut egui::Ui) {
        if self.runner.is_empty() {
            return;
        }
        views::table_header(ui);
        let selected = self.runner.selected_index();
        let hits = self.runner.hits();
        let mut actions: Vec<(usize, views::RowAction)> = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, views::TABLE_ROW_HEIGHT, hits.len(), |ui, row_range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in row_range {
                    let Some(hit) = hits.get(index) else {
                        continue;
                    };
                    let meta = self.sortmeta.get(hit.object_id);
                    let stale = query::indexed_file_is_stale(hit, meta);
                    let outcome = views::table_row(ui, hit, meta, selected == Some(index), stale);
                    if let Some(action) = outcome.action {
                        actions.push((index, action));
                    }
                }
            });
        for (index, action) in actions {
            match action {
                views::RowAction::Select => {
                    self.active.note_click();
                    self.runner.select_index(index);
                    self.selected_child = None;
                    self.egui_ctx.request_repaint();
                }
                views::RowAction::Open => {
                    self.active.note_click();
                    self.runner.select_index(index);
                    self.selected_child = None;
                    if let Some((path, name)) = self.row_target(index, None) {
                        self.open_target(&path, &name);
                    }
                }
                views::RowAction::Context => {
                    if let Some(hit) = self.runner.hits().get(index) {
                        let origin = ui.ctx().pointer_hover_pos().unwrap_or(self.menu_pos);
                        self.open_menu_at(origin, Some(hit.path.clone()), Some(hit.name.clone()));
                    }
                }
                views::RowAction::DragOut => {
                    if let Some(path) = self.runner.hits().get(index).map(|hit| hit.path.clone()) {
                        #[cfg(windows)]
                        self.drag_out_row(ui, &path);
                        #[cfg(not(windows))]
                        Self::end_drag_out(ui.ctx());
                    }
                }
                views::RowAction::ChildOpen
                | views::RowAction::ToggleGroup
                | views::RowAction::ChildSelect
                | views::RowAction::ChildContext => {}
            }
        }
    }

    /// Full Search Timeline (doc §52): a bounded grouping over the active
    /// result stream. It reuses the shared table rows, selection model and
    /// action replay machinery, with no second query or result authority.
    fn timeline_view(&mut self, ui: &mut egui::Ui) {
        if self.runner.is_empty() {
            return;
        }
        let hits = self.runner.hits();
        let metas: Vec<_> = hits
            .iter()
            .take(timeline::MAX_LINES)
            .map(|hit| self.sortmeta.get(hit.object_id))
            .collect();
        let lines = timeline::timeline_lines(hits, &self.sortmeta);
        let selected = self.runner.selected_index();
        let mut actions: Vec<(usize, views::RowAction)> = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, timeline::HEADER_HEIGHT, lines.len(), |ui, row_range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for index in row_range {
                    match lines.get(index) {
                        Some(timeline::TimelineLine::Header(label)) => {
                            let width = ui.available_width();
                            let (rect, _response) = ui.allocate_exact_size(
                                egui::vec2(width, timeline::HEADER_HEIGHT),
                                egui::Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                rect,
                                egui::CornerRadius::same(4),
                                ui.visuals().faint_bg_color,
                            );
                            ui.painter().text(
                                egui::pos2(rect.left() + 10.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                label,
                                egui::FontId::proportional(11.5),
                                ui.visuals().weak_text_color(),
                            );
                        }
                        Some(timeline::TimelineLine::Row(result_index)) => {
                            let Some(hit) = hits.get(*result_index) else {
                                continue;
                            };
                            let meta = metas.get(*result_index).copied().flatten();
                            let stale = query::indexed_file_is_stale(hit, meta);
                            let outcome = views::table_row(
                                ui,
                                hit,
                                meta,
                                selected == Some(*result_index),
                                stale,
                            );
                            if let Some(action) = outcome.action {
                                actions.push((*result_index, action));
                            }
                        }
                        None => continue,
                    }
                }
            });
        for (index, action) in actions {
            match action {
                views::RowAction::Select => {
                    self.active.note_click();
                    self.runner.select_index(index);
                    self.egui_ctx.request_repaint();
                }
                views::RowAction::Open => {
                    self.active.note_click();
                    self.runner.select_index(index);
                    if let Some((path, name)) = self.row_target(index, None) {
                        self.open_target(&path, &name);
                    }
                }
                views::RowAction::Context => {
                    if let Some(hit) = self.runner.hits().get(index) {
                        let origin = ui.ctx().pointer_hover_pos().unwrap_or(self.menu_pos);
                        self.open_menu_at(origin, Some(hit.path.clone()), Some(hit.name.clone()));
                    }
                }
                views::RowAction::DragOut => {
                    if let Some(path) = self.runner.hits().get(index).map(|hit| hit.path.clone()) {
                        #[cfg(windows)]
                        self.drag_out_row(ui, &path);
                        #[cfg(not(windows))]
                        Self::end_drag_out(ui.ctx());
                    }
                }
                views::RowAction::ChildOpen
                | views::RowAction::ToggleGroup
                | views::RowAction::ChildSelect
                | views::RowAction::ChildContext => {}
            }
        }
    }

    /// Renders the Find-Similar session (doc §62/§63): a breadcrumb line
    /// with Back, then loading / empty / answer rows. Rows reuse the standard
    /// `result_row` visual language; actions are replayed after the paint
    /// pass so no `&mut self` state machine runs inside the ScrollArea.
    fn similar_area(&mut self, ui: &mut egui::Ui) {
        let mut exit = false;
        ui.horizontal(|ui| {
            let back = egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new("← 返回结果")
                            .selectable(false)
                            .sense(egui::Sense::CLICK),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                })
                .inner;
            if back {
                exit = true;
            }
            if let Some(sim) = &self.similar {
                ui.label(
                    egui::RichText::new(format!("「{}」· {}", sim.source.name, sim.dimension))
                        .size(12.0)
                        .color(ui.visuals().weak_text_color()),
                );
            }
        });
        if exit {
            self.exit_similar();
            return;
        }
        let (rows, selected) = match &self.similar {
            Some(sim) if !sim.loading => (sim.rows.as_slice(), sim.selected),
            _ => {
                ui.add_space(14.0);
                let text = if self.similar.as_ref().is_some_and(|s| s.loading) {
                    "正在查找相似项…"
                } else {
                    "没有找到相似项（该对象尚未索引，或没有相似内容）"
                };
                ui.label(
                    egui::RichText::new(text)
                        .size(13.0)
                        .color(ui.visuals().weak_text_color()),
                );
                return;
            }
        };
        if rows.is_empty() {
            ui.add_space(14.0);
            ui.label(
                egui::RichText::new("没有找到相似项（该对象尚未索引，或没有相似内容）")
                    .size(13.0)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        }
        let mut actions: Vec<(usize, views::RowAction)> = Vec::new();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (index, hit) in rows.iter().enumerate() {
                    let stale = self
                        .sortmeta
                        .get(hit.object_id)
                        .is_some_and(|meta| query::indexed_file_is_stale(hit, Some(meta)));
                    let outcome = views::result_row(
                        ui,
                        hit,
                        None,
                        selected == Some(index),
                        None,
                        self.settings.duplicate_badge,
                        stale,
                    );
                    if let Some(action) = outcome.action {
                        actions.push((index, action));
                    }
                }
            });
        for (index, action) in actions {
            match action {
                views::RowAction::Select => self.similar_select(index),
                views::RowAction::Open => {
                    self.similar_select(index);
                    self.open_similar_selected();
                }
                views::RowAction::Context => {
                    // The four-slot menu acts on the row under the pointer,
                    // exactly like the main result list (§20).
                    if let Some(hit) = self.similar_hit(index) {
                        let origin = ui.ctx().pointer_hover_pos().unwrap_or(self.menu_pos);
                        self.open_menu_at(origin, Some(hit.path.clone()), Some(hit.name.clone()));
                    }
                }
                views::RowAction::DragOut => {
                    if let Some(path) = self.similar_hit(index).map(|hit| hit.path.clone()) {
                        #[cfg(windows)]
                        self.drag_out_row(ui, &path);
                        #[cfg(not(windows))]
                        Self::end_drag_out(ui.ctx());
                    }
                }
                _ => {}
            }
        }
    }

    /// The SS34 context for this paint pass.
    fn empty_state_context(&self) -> EmptyStateContext {
        empty_state_context_for(
            self.backend_down,
            self.query_in_flight(),
            self.index_status.as_ref(),
        )
    }

    fn query_in_flight(&self) -> bool {
        self.pending
            .values()
            .any(|p| matches!(p, Pending::Search { .. }))
    }

    // ---------- render: launcher ----------

    fn render_launcher(&mut self, ui: &mut egui::Ui) {
        let settings = ui.style().clone();
        let mut frame = egui::Frame::central_panel(&settings).inner_margin(egui::Margin::ZERO);
        // v1.2 §7.1/§50.3: 零输入（及 FIRST BATCH 前）Launcher 只显示搜索框。
        let box_only = !self.launcher_has_tabs();
        // The launcher is one outer surface in both box-only and expanded
        // states. Even with results visible, no black panel fill may show
        // beside the full-width search field.
        frame.fill = launcher_panel_fill(ui.visuals());
        egui::CentralPanel::default()
            .frame(frame)
            .show(ui, |ui| {
                self.search_bar(ui);
                if !box_only {
                    ui.add_space(launcher::BLOCK_GAP);
                    // §31.2: everything inside the outer surface carries 10~12
                    // dp of horizontal inner padding; the search box above is
                    // that outer surface and deliberately stays edge to edge.
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(launcher::PAD_X_DP, 0))
                        .show(ui, |ui| {
                    self.filter_chips(ui);
                    ui.add_space(launcher::BLOCK_GAP);
                    self.results_area(ui);
                    ui.add_space(launcher::BLOCK_GAP);
                    // Fixed-height footer: launcher::HINT_H is exactly what the
                    // window height math counts, so the hint row is neither
                    // clipped by the borderless viewport nor free to stretch it.
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), launcher::HINT_H),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                        let mut hint =
                            "↑↓ 选择 · Enter 打开 · Ctrl+Enter 显示位置 · Space 预览 · 右键菜单 · Esc 隐藏"
                                .to_owned();
                        // Plain clickable label: the floating box has no
                        // focusable extras (SS Tab semantics).
                        let expanded = egui::Frame::NONE
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new("展开为 Full Search")
                                        .selectable(false)
                                        .sense(egui::Sense::CLICK),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            })
                            .inner;
                        if expanded {
                            self.set_workspace(Workspace::FullSearch);
                        }
                        if self.runner.frozen() && self.runner.phase() == RankState::Fused {
                            hint.push_str(" · 已锁定本轮排序");
                        }
                        views::hint_label(ui, &hint, true);
                        },
                    );
                        });
                }
                self.overlays(ui);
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
                    // Same focus-lock as the launcher: egui 0.36 moves keyboard
                    // focus on plain arrow keys, which would tear the caret out
                    // of the box while the user navigates the result list.
                    ui.memory_mut(|mem| {
                        mem.set_focus_lock_filter(
                            resp.id,
                            egui::EventFilter {
                                horizontal_arrows: true,
                                vertical_arrows: true,
                                ..Default::default()
                            },
                        )
                    });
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
                ui.add_space(4.0);
                self.search_session_bar(ui);
                ui.add_space(4.0);
                self.saved_search_bar(ui);
                ui.add_space(4.0);
                self.file_buffer_bar(ui);
                ui.add_space(4.0);
                self.filter_chips(ui);
                ui.separator();
                ui.columns(2, |cols| {
                    let ui = &mut cols[0];
                    ui.horizontal(|ui| {
                        ui.strong("结果");
                        // doc §23.2/冻结决策 #10: List 默认，视觉内容可切
                        // Gallery。切换只是视图；排序/选择模型不变。
                        // doc §16: Full Search 可切换排序；Quick Search 不提供复杂
                        // Sort 控件。排序是视图层选择，候选仍由语义分数决定。
                        if self.similar.is_none() {
                            self.sort_popup_open = false;
                            let sort_response = egui::ComboBox::from_id_salt("full-sort-mode")
                                .selected_text(self.sort_mode.label())
                                .width(80.0)
                                .show_ui(ui, |ui| {
                                    self.sort_popup_open = true;
                                    const SORT_ZONES: [&str; 5] =
                                        ["sort-0", "sort-1", "sort-2", "sort-3", "sort-4"];
                                    for (index, mode) in query::SortMode::ALL.iter().enumerate() {
                                        let response = ui.selectable_label(
                                            self.sort_mode == *mode,
                                            mode.label(),
                                        );
                                        self.record_zone(SORT_ZONES[index], response.rect);
                                        if response.clicked() {
                                            self.set_sort_mode(*mode);
                                        }
                                    }
                                });
                            self.record_zone("sort", sort_response.response.rect);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let details = ui.selectable_label(self.details, "表格");
                            let timeline = ui.selectable_label(self.timeline, "时间");
                            let list = ui.selectable_label(
                                !self.gallery && !self.timeline && !self.details,
                                "列表",
                            );
                            let gallery = ui.selectable_label(self.gallery, "画廊");
                            self.record_zone("tab", details.rect);
                            self.record_zone("timeline", timeline.rect);
                            self.record_zone("list", list.rect);
                            self.record_zone("gal", gallery.rect);
                            if timeline.clicked() {
                                self.set_result_view_with_timeline(false, false, true);
                            }
                            if gallery.clicked() {
                                self.set_result_view_with_timeline(true, false, false);
                            }
                            if list.clicked() {
                                self.set_result_view_with_timeline(false, false, false);
                            }
                            if details.clicked() {
                                self.set_result_view_with_timeline(false, true, false);
                            }
                        });
                    });
                    ui.add_space(4.0);
                    if self.similar.is_some() {
                        self.similar_area(ui);
                    } else if !self.runner.query().is_empty() && !self.runner.is_empty() {
                        if self.timeline {
                            self.timeline_view(ui);
                        } else if self.gallery {
                            self.gallery_rows(ui);
                        } else if self.details {
                            self.details_table(ui);
                        } else {
                            self.visible_rows_budget = (ui.available_height() / views::row_height())
                                .ceil()
                                .max(1.0)
                                as usize;
                            self.results_rows(ui);
                        }
                    } else {
                        ui.label("输入关键词开始搜索");
                    }
                    let ui = &mut cols[1];
                    self.inspector_panel(ui);
                });
                self.overlays(ui);
            });
    }

    /// Saved Search row (doc §56): save the current query, list saved
    /// entries, re-run a saved query, or delete it. All writes go through
    /// the bounded `SavedStore` and persist atomically to the data dir.
    fn saved_search_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let can_save = !self.query_draft.trim().is_empty();
            let save_resp = ui.add_enabled(
                can_save,
                egui::Button::new(if self.save_open {
                    "✎ 名称"
                } else {
                    "☆ 保存"
                }),
            );
            if save_resp.clicked() {
                self.save_open = !self.save_open;
                if self.save_open {
                    self.save_name_draft = self.query_draft.trim().to_owned();
                }
            }
            if self.save_open {
                let edit = egui::TextEdit::singleline(&mut self.save_name_draft)
                    .hint_text("保存名称（默认取当前查询）")
                    .desired_width(ui.available_width().clamp(120.0, 320.0));
                let name_resp = ui.add(edit);
                if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.commit_saved_search();
                }
                if ui.button("保存").clicked() {
                    self.commit_saved_search();
                }
                if ui.button("取消").clicked() {
                    self.save_open = false;
                }
            }
            ui.separator();
            let selected_name = self.saved_applied.clone().unwrap_or_default();
            let combo = egui::ComboBox::from_id_salt("saved-searches")
                .selected_text(if selected_name.is_empty() {
                    "已保存搜索".to_owned()
                } else {
                    selected_name.clone()
                })
                .width(180.0);
            combo.show_ui(ui, |ui| {
                if self.saved_store.searches.is_empty() {
                    ui.label("（暂无已保存搜索）");
                }
                for search in self.saved_store.searches.clone() {
                    if ui
                        .selectable_label(
                            self.saved_applied.as_deref() == Some(search.name.as_str()),
                            &search.name,
                        )
                        .clicked()
                    {
                        self.apply_saved_search(search.name.clone());
                    }
                }
            });
            if self.saved_applied.is_some() && ui.button("删除已保存").clicked() {
                self.delete_applied_saved();
            }
        });
        if let Some(status) = &self.saved_status {
            ui.label(
                egui::RichText::new(status)
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
        self.snippet_search_bar(ui);
    }

    /// Query Snippet row (doc §56): save the current metadata filter as a
    /// reusable fragment, apply one fragment to the live search, or delete
    /// it. This intentionally does not capture the query, view, or scope.
    fn snippet_search_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let can_save = self.meta_filter.is_active();
            let save_resp = ui.add_enabled(
                can_save,
                egui::Button::new(if self.snippet_open {
                    "✎ 名称"
                } else {
                    "◈ 片段"
                }),
            );
            if save_resp.clicked() {
                self.snippet_open = !self.snippet_open;
                if self.snippet_open {
                    self.snippet_name_draft.clear();
                }
            }
            if self.snippet_open {
                let edit = egui::TextEdit::singleline(&mut self.snippet_name_draft)
                    .hint_text("片段名称（例如：工作文档）")
                    .desired_width(ui.available_width().clamp(120.0, 320.0));
                let name_resp = ui.add(edit);
                if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.commit_snippet();
                }
                if ui.button("保存").clicked() {
                    self.commit_snippet();
                }
                if ui.button("取消").clicked() {
                    self.snippet_open = false;
                }
            }
            ui.separator();
            let selected_name = self.snippet_applied.clone().unwrap_or_default();
            let combo = egui::ComboBox::from_id_salt("query-snippets")
                .selected_text(if selected_name.is_empty() {
                    "查询片段".to_owned()
                } else {
                    selected_name.clone()
                })
                .width(150.0);
            combo.show_ui(ui, |ui| {
                if self.snippet_store.snippets.is_empty() {
                    ui.label("（暂无查询片段）");
                }
                for snippet in self.snippet_store.snippets.clone() {
                    if ui
                        .selectable_label(
                            self.snippet_applied.as_deref() == Some(snippet.name.as_str()),
                            &snippet.name,
                        )
                        .clicked()
                    {
                        self.apply_snippet(snippet.name.clone());
                    }
                }
            });
            if self.snippet_applied.is_some() && ui.button("清除/删除片段").clicked() {
                self.clear_applied_snippet();
            }
        });
        if let Some(status) = &self.snippet_status {
            ui.label(
                egui::RichText::new(status)
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
        self.template_search_bar(ui);
        self.smart_collection_search_bar(ui);
    }

    fn commit_snippet(&mut self) {
        let name = self.snippet_name_draft.trim().to_owned();
        let now_ms = i64::try_from(clock_micros() / 1_000).unwrap_or(i64::MAX);
        match self
            .snippet_store
            .upsert(&name, self.meta_filter.clone(), now_ms)
        {
            Ok(()) => {
                self.snippet_status = Some(format!("已保存片段「{name}」"));
                self.snippet_open = false;
                self.snippet_applied = Some(name.clone());
                self.persist_snippets();
            }
            Err(message) => self.snippet_status = Some(message),
        }
    }

    fn apply_snippet(&mut self, name: String) {
        let Some(snippet) = self.snippet_store.by_name(&name).cloned() else {
            self.snippet_status = Some("查询片段不存在".to_owned());
            return;
        };
        self.snippet_applied = Some(name);
        self.set_meta_filter(snippet.filter);
        self.mark_search_dirty(false);
        self.snippet_status = Some(format!("已应用「{}」", snippet.name));
    }

    fn clear_applied_snippet(&mut self) {
        if let Some(name) = self.snippet_applied.clone() {
            if self.snippet_store.remove(&name) {
                self.snippet_status = Some(format!("已删除「{name}」"));
                self.persist_snippets();
            }
            self.snippet_applied = None;
            self.set_meta_filter(filters::MetaFilter::default());
            self.mark_search_dirty(false);
        }
    }

    /// Persists after a successful snippet mutation; a write failure is
    /// surfaced as a status line but never panics (AGENTS.md §30).
    fn persist_snippets(&mut self) {
        if let Err(message) = self.snippet_store.save(&self.data_dir) {
            self.snippet_status = Some(format!("保存失败: {message}"));
        }
    }

    /// Query Template row (doc §56): save the current query as a bounded
    /// `{placeholder}` structure, prompt for each distinct field, then expand
    /// and execute one live query.
    fn template_search_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let can_save = templates::valid_template_count(&self.query_draft);
            let save_resp = ui.add_enabled(
                can_save,
                egui::Button::new(if self.template_open {
                    "✎ 名称"
                } else {
                    "◐ 模板"
                }),
            );
            if save_resp.clicked() {
                self.template_open = !self.template_open;
                if self.template_open {
                    self.template_name_draft = self.query_draft.trim().to_owned();
                }
            }
            if self.template_open {
                let edit = egui::TextEdit::singleline(&mut self.template_name_draft)
                    .hint_text("模板名称（查询需含 {占位符}）")
                    .desired_width(ui.available_width().clamp(120.0, 320.0));
                let name_resp = ui.add(edit);
                if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.commit_template();
                }
                if ui.button("保存").clicked() {
                    self.commit_template();
                }
                if ui.button("取消").clicked() {
                    self.template_open = false;
                }
            }
            ui.separator();
            let selected_name = self.template_selected.clone().unwrap_or_default();
            let combo = egui::ComboBox::from_id_salt("query-templates")
                .selected_text(if selected_name.is_empty() {
                    "查询模板".to_owned()
                } else {
                    selected_name.clone()
                })
                .width(150.0);
            combo.show_ui(ui, |ui| {
                if self.template_store.templates.is_empty() {
                    ui.label("（暂无查询模板）");
                }
                for template in self.template_store.templates.clone() {
                    if ui
                        .selectable_label(
                            self.template_selected.as_deref() == Some(template.name.as_str()),
                            &template.name,
                        )
                        .clicked()
                    {
                        self.select_template(template.name.clone());
                    }
                }
            });
            if self.template_selected.is_some() && ui.button("执行模板").clicked() {
                self.execute_template();
            }
            if self.template_selected.is_some() && ui.button("删除模板").clicked() {
                self.delete_selected_template();
            }
        });
        if self.template_selected.is_some() && !self.template_values.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for index in 0..self.template_values.len() {
                    let label = self.template_values[index].0.clone();
                    let mut value = self.template_values[index].1.clone();
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut value)
                            .hint_text(label.clone())
                            .desired_width(120.0),
                    );
                    if response.changed() {
                        self.template_values[index].1 = value;
                    }
                }
            });
        }
        if let Some(status) = &self.template_status {
            ui.label(
                egui::RichText::new(status)
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
    }

    fn select_template(&mut self, name: String) {
        let Some(template) = self.template_store.by_name(&name).cloned() else {
            self.template_status = Some("查询模板不存在".to_owned());
            return;
        };
        self.template_selected = Some(name);
        self.template_values = templates::placeholders(&template.query)
            .into_iter()
            .map(|placeholder| (placeholder, String::new()))
            .collect();
        self.template_status = Some(format!("已选择「{}」", template.name));
    }

    fn commit_template(&mut self) {
        let name = self.template_name_draft.trim().to_owned();
        let now_ms = i64::try_from(clock_micros() / 1_000).unwrap_or(i64::MAX);
        let view = if self.gallery {
            "gallery"
        } else if self.details {
            "details"
        } else if self.timeline {
            "timeline"
        } else {
            "list"
        };
        match self.template_store.upsert_full(
            &name,
            &self.query_draft,
            view,
            templates::TemplateState {
                filter: Some(self.meta_filter.clone()),
                type_filter: self.filters,
                builder: Some(self.query_builder.bounded()),
                builder_expr: self.builder_expr_applied.clone(),
            },
            now_ms,
        ) {
            Ok(()) => {
                self.template_status = Some(format!("已保存模板「{name}」"));
                self.template_open = false;
                self.select_template(name.clone());
                self.persist_templates();
            }
            Err(message) => self.template_status = Some(message),
        }
    }

    fn execute_template(&mut self) {
        let Some(selected) = self.template_selected.clone() else {
            self.template_status = Some("未选择查询模板".to_owned());
            return;
        };
        let Some(template) = self.template_store.by_name(&selected).cloned() else {
            self.template_status = Some("查询模板不存在".to_owned());
            return;
        };
        self.query_draft = templates::fill_template(&template.query, &self.template_values);
        self.filters = template.type_filter;
        self.set_meta_filter(template.filter.clone().unwrap_or_default());
        self.query_builder = template.builder.clone().unwrap_or_default();
        self.builder_expr_applied = template.builder_expr.clone();
        self.set_result_view_with_timeline(
            template.view == "gallery",
            template.view == "details",
            template.view == "timeline",
        );
        self.mark_search_dirty(false);
        self.focus_search = true;
        self.template_selected = None;
        self.template_values.clear();
        self.template_status = Some(format!("已执行「{}」", template.name));
    }

    fn delete_selected_template(&mut self) {
        if let Some(name) = self.template_selected.clone() {
            if self.template_store.remove(&name) {
                self.template_status = Some(format!("已删除「{name}」"));
                self.persist_templates();
            }
            self.template_selected = None;
            self.template_values.clear();
        }
    }

    /// Persists after a successful template mutation; a write failure is
    /// surfaced as a status line but never panics (AGENTS.md §30).
    fn persist_templates(&mut self) {
        if let Err(message) = self.template_store.save(&self.data_dir) {
            self.template_status = Some(format!("保存失败: {message}"));
        }
    }

    /// Smart Collection row (doc §56): persist the current live query and
    /// re-execute it later. This is deliberately backend-backed so multiple
    /// sessions see the same dynamic definitions.
    fn smart_collection_search_bar(&mut self, ui: &mut egui::Ui) {
        let save_resp = ui.add(egui::Button::new(if self.smart_open {
            "✎ 动态"
        } else {
            "◈ 动态集合"
        }));
        if save_resp.clicked() {
            self.smart_open = !self.smart_open;
            if self.smart_open && self.smart_collections.is_empty() {
                self.refresh_smart_collections();
            }
            if self.smart_open {
                self.smart_name_draft = self.query_draft.trim().to_owned();
            }
        }
        if self.smart_open {
            let edit = egui::TextEdit::singleline(&mut self.smart_name_draft)
                .hint_text("动态集合名称")
                .desired_width(ui.available_width().clamp(120.0, 320.0));
            let name_resp = ui.add(edit);
            if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.commit_smart_collection();
            }
            if ui.button("保存").clicked() {
                self.commit_smart_collection();
            }
            if ui.button("取消").clicked() {
                self.smart_open = false;
            }
        }
        ui.separator();
        let selected = self
            .smart_collections
            .iter()
            .find(|collection| Some(collection.id) == self.smart_selected)
            .cloned();
        let combo = egui::ComboBox::from_id_salt("smart-collections")
            .selected_text(
                selected.map_or_else(|| "动态集合".to_owned(), |collection| collection.title),
            )
            .width(150.0);
        combo.show_ui(ui, |ui| {
            if self.smart_collections_loading && self.smart_collections.is_empty() {
                ui.label("（加载中…）");
            } else if self.smart_collections.is_empty() {
                ui.label("（暂无动态集合）");
            }
            for collection in self.smart_collections.clone() {
                if ui
                    .selectable_label(
                        self.smart_selected == Some(collection.id),
                        &collection.title,
                    )
                    .clicked()
                {
                    self.smart_selected = Some(collection.id);
                    self.smart_status = Some(format!("已选择「{}」", collection.title));
                }
            }
        });
        if self.smart_selected.is_some() && ui.button("执行").clicked() {
            self.execute_smart_collection();
        }
        if self.smart_selected.is_some()
            && ui.button("删除").clicked()
            && let Some(id) = self.smart_selected
        {
            self.send_aux(
                Pending::DeleteSmartCollection { id },
                Request::DeleteSmartCollection { id },
            );
        }
        if let Some(status) = &self.smart_status {
            ui.label(
                egui::RichText::new(status)
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
    }

    fn refresh_smart_collections(&mut self) {
        if !self.smart_collections_loading {
            self.smart_collections_loading =
                self.send_aux(Pending::ListSmartCollections, Request::ListSmartCollections);
        }
    }

    fn commit_smart_collection(&mut self) {
        let title = self.smart_name_draft.trim().to_owned();
        let query = self.query_draft.trim().to_owned();
        if title.is_empty() || query.is_empty() {
            self.smart_status = Some("名称和查询不能为空".to_owned());
            return;
        }
        let filter = if self.meta_filter.is_active() {
            match serde_json::to_string(&self.meta_filter) {
                Ok(filter) => Some(filter),
                Err(_) => {
                    self.smart_status = Some("过滤器无法序列化".to_owned());
                    return;
                }
            }
        } else {
            None
        };
        let type_filter = if self.filters == filters::TypeFilter::default() {
            None
        } else {
            match serde_json::to_string(&self.filters) {
                Ok(filter) => Some(filter),
                Err(_) => {
                    self.smart_status = Some("类型过滤器无法序列化".to_owned());
                    return;
                }
            }
        };
        let builder = if self.query_builder == query_builder::Builder::default() {
            None
        } else {
            match serde_json::to_string(&self.query_builder.bounded()) {
                Ok(builder) => Some(builder),
                Err(_) => {
                    self.smart_status = Some("查询构建器无法序列化".to_owned());
                    return;
                }
            }
        };
        let builder_expr = match self
            .builder_expr_applied
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
        {
            Ok(expr) => expr,
            Err(_) => {
                self.smart_status = Some("过滤表达式无法序列化".to_owned());
                return;
            }
        };
        let view = Self::smart_view_tag(self.gallery, self.details, self.timeline);
        self.send_aux(
            Pending::PutSmartCollection,
            Request::PutSmartCollection {
                title,
                query,
                filter,
                view: Some(view.to_owned()),
                type_filter,
                builder,
                builder_expr,
            },
        );
    }

    fn smart_view_tag(gallery: bool, details: bool, timeline: bool) -> &'static str {
        if gallery {
            "gallery"
        } else if details {
            "details"
        } else if timeline {
            "timeline"
        } else {
            "list"
        }
    }

    fn execute_smart_collection(&mut self) {
        let Some(id) = self.smart_selected else {
            self.smart_status = Some("未选择动态集合".to_owned());
            return;
        };
        let Some(collection) = self
            .smart_collections
            .iter()
            .find(|collection| collection.id == id)
            .cloned()
        else {
            self.smart_status = Some("动态集合不存在".to_owned());
            return;
        };
        let type_filter = match &collection.type_filter {
            Some(raw) => match serde_json::from_str(raw) {
                Ok(filter) => filter,
                Err(_) => {
                    self.smart_status =
                        Some(format!("动态集合「{}」类型过滤器无效", collection.title));
                    return;
                }
            },
            None => filters::TypeFilter::default(),
        };
        let builder = match &collection.builder {
            Some(raw) => match serde_json::from_str(raw) {
                Ok(builder) => builder,
                Err(_) => {
                    self.smart_status =
                        Some(format!("动态集合「{}」查询构建器无效", collection.title));
                    return;
                }
            },
            None => query_builder::Builder::default(),
        };
        let builder_expr = match &collection.builder_expr {
            Some(raw) => match serde_json::from_str(raw) {
                Ok(expr) => Some(expr),
                Err(_) => {
                    self.smart_status =
                        Some(format!("动态集合「{}」过滤表达式无效", collection.title));
                    return;
                }
            },
            None => None,
        };
        let filter = match &collection.filter {
            Some(raw) => match serde_json::from_str(raw) {
                Ok(filter) => filter,
                Err(_) => {
                    self.smart_status = Some(format!("动态集合「{}」过滤器无效", collection.title));
                    return;
                }
            },
            None => filters::MetaFilter::default(),
        };
        self.query_draft = collection.query;
        self.filters = type_filter;
        self.set_meta_filter(filter);
        self.query_builder = builder;
        self.builder_expr_applied = builder_expr;
        let view = collection.view.as_deref().unwrap_or("list");
        match view {
            "gallery" | "details" | "timeline" | "list" => {
                self.set_result_view_with_timeline(
                    view == "gallery",
                    view == "details",
                    view == "timeline",
                );
            }
            _ => {
                self.smart_status = Some(format!("动态集合「{}」视图无效", collection.title));
                return;
            }
        }
        self.mark_search_dirty(false);
        self.focus_search = true;
        self.smart_status = Some(format!("已执行「{}」", collection.title));
    }

    fn commit_saved_search(&mut self) {
        let name = self.save_name_draft.trim().to_owned();
        let now_ms = i64::try_from(clock_micros() / 1_000).unwrap_or(i64::MAX);
        let view = if self.gallery {
            "gallery"
        } else if self.details {
            "details"
        } else if self.timeline {
            "timeline"
        } else {
            "list"
        };
        match self.saved_store.upsert_full(
            &name,
            &self.query_draft,
            view,
            saved::SavedState {
                filter: Some(self.meta_filter.clone()),
                type_filter: self.filters,
                builder: Some(self.query_builder.bounded()),
                builder_expr: self.builder_expr_applied.clone(),
            },
            now_ms,
        ) {
            Ok(()) => {
                self.saved_status = Some(format!(
                    "已保存搜索「{}」",
                    self.saved_store.by_name(&name).unwrap().name
                ));
                self.save_open = false;
                self.saved_applied = Some(name.clone());
                self.persist_saved();
            }
            Err(message) => self.saved_status = Some(message),
        }
    }

    fn apply_saved_search(&mut self, name: String) {
        let Some(search) = self.saved_store.by_name(&name).cloned() else {
            self.saved_status = Some("已保存搜索不存在".to_owned());
            return;
        };
        self.saved_applied = Some(name);
        self.query_draft = search.query;
        self.filters = search.type_filter;
        self.set_meta_filter(search.filter.clone().unwrap_or_default());
        self.query_builder = search.builder.clone().unwrap_or_default();
        self.builder_expr_applied = search.builder_expr.clone();
        self.set_result_view_with_timeline(
            search.view == "gallery",
            search.view == "details",
            search.view == "timeline",
        );
        self.mark_search_dirty(false);
        self.focus_search = true;
        self.saved_status = Some(format!("已应用「{}」", search.name));
    }

    fn delete_applied_saved(&mut self) {
        if let Some(name) = self.saved_applied.clone() {
            if self.saved_store.remove(&name) {
                self.saved_status = Some(format!("已删除「{name}」"));
                self.persist_saved();
            }
            self.saved_applied = None;
        }
    }

    /// Persists after a successful mutation; a write failure is surfaced as
    /// a status line but never panics (AGENTS.md §30).
    fn persist_saved(&mut self) {
        if let Err(message) = self.saved_store.save(&self.data_dir) {
            self.saved_status = Some(format!("保存失败: {message}"));
        }
    }

    /// Persists recent history after a mutation; a write failure is
    /// surfaced as a status line but never panics (AGENTS.md §30).
    fn persist_recent(&mut self) {
        if let Err(message) = self.recent.save(&self.data_dir) {
            self.status_text = format!("最近记录保存失败: {message}");
        }
    }

    fn persist_file_buffer(&mut self) {
        if let Err(message) = FileBufferStore::save(&self.data_dir, &self.file_buffer) {
            self.error_line = Some(format!("文件缓冲保存失败: {message}"));
        }
    }

    /// Persists window-state changes. Without `force`, at most one write per
    /// second (doc §30.1: no continuous disk work); `force` (hide/quit)
    /// flushes immediately. Failures degrade to a log line — the state file
    /// is disposable and rebuilt from the live window on the next change.
    fn flush_window_state(&mut self, force: bool) {
        if !self.window_state_dirty {
            return;
        }
        let due = force
            || self
                .window_state_saved_at
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1));
        if !due {
            return;
        }
        self.window_state_saved_at = Some(Instant::now());
        self.window_state_dirty = false;
        if let Err(message) = self.window_state.save(&self.data_dir) {
            eprintln!("ps-gui: 窗口状态保存失败: {message}");
        }
    }

    /// §22 MUST drag-in: a file dropped anywhere in the GUI becomes a
    /// find-similar entry. The daemon only knows indexed objects, so first
    /// resolve the dropped path to its indexed hit (exact-path search, top-k
    /// bounded), then start the same Find-Similar session the Inspector
    /// uses. One resolution in flight at a time.
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect()
        });
        let Some(path) = dropped.into_iter().next() else {
            return;
        };
        let path_str = trim_path_cap(&path);
        if path_str.is_empty() || self.drop_similar.is_some() {
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.drop_similar = Some(path_str.clone());
        self.status_text = format!("正在查找与 {name} 相似的项…");
        self.send_aux(
            Pending::DropSimilar {
                path: path_str.clone(),
            },
            Request::Search {
                query: path_str,
                top_k: 8,
            },
        );
    }

    /// §22 MUST drag-out: runs the OLE drag for one row's file on the UI
    /// thread. `DoDragDrop` blocks the frame but pumps its own message loop,
    /// so the window stays alive; on return the OS consumed the mouse-up
    /// that egui never saw, so the pointer state is reset explicitly to
    /// avoid a stuck drag on the next frame.
    #[cfg(windows)]
    fn drag_out_row(&mut self, ui: &egui::Ui, path: &str) {
        let owner = winapi::own_hwnd_isize();
        let result = winapi::start_file_drag_out(std::path::Path::new(path), owner);
        Self::end_drag_out(ui.ctx());
        if let Err(err) = result {
            self.error_line = Some(format!("拖出失败: {err}"));
        }
    }

    /// Starts one bounded OLE drag for one or more File Buffer references.
    #[cfg(windows)]
    fn drag_out_paths(&mut self, ui: &mut egui::Ui, paths: &[PathBuf]) {
        let owner = winapi::own_hwnd_isize();
        let result = winapi::start_file_drag_out_many(paths, owner);
        Self::end_drag_out(ui.ctx());
        match result {
            Ok(()) => self.status_text = format!("已拖出 {} 个文件", paths.len()),
            Err(err) => self.error_line = Some(format!("拖出失败: {err}")),
        }
    }

    /// Resets egui's pointer state after an OS drag stole the mouse-up (the
    /// OLE modal loop consumed it, so egui would otherwise think the button
    /// is still down and keep the row "dragged" forever). Platform-neutral.
    fn end_drag_out(ctx: &egui::Context) {
        ctx.input_mut(|i| i.pointer = egui::PointerState::default());
    }

    /// Four-tab Inspector (doc §59): Preview / Matches / Info / Related
    /// share the selected object; each tab requests its own data.
    fn inspector_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, label) in InspectorTab::all() {
                if ui
                    .selectable_label(self.inspector_tab == tab, label)
                    .clicked()
                {
                    self.inspector_tab = tab;
                }
            }
        });
        ui.add_space(4.0);
        match self.inspector_tab {
            InspectorTab::Preview => self.inspector_preview(ui),
            InspectorTab::Matches => self.inspector_matches(ui),
            InspectorTab::Info => self.inspector_info(ui),
            InspectorTab::Related => self.inspector_related(ui),
        }
    }

    fn inspector_preview(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.preview_item.clone() else {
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
        // doc §18.3: the hit page/section + bounded snippet (with the PDF
        // page anchor) rides the preview header so a document hit explains
        // itself before the actions/note sections.
        if let Some(evidence) = &item.evidence {
            let line = views::evidence_line(evidence, 220);
            if !line.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(&line)
                        .size(12.0)
                        .color(ui.visuals().strong_text_color().gamma_multiply(0.9)),
                );
            }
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
        } else {
            ui.label(
                egui::RichText::new("暂无预览（按需加载，选中稳定后请求）")
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
        ui.add_space(8.0);
        self.inspector_actions(ui);
        // doc §25.3: the 备注 section is file-only (notes/bookmarks/folders
        // have their own identities and no physical file to attach to).
        if item.kind == "file" {
            ui.add_space(10.0);
            ui.separator();
            self.inspector_note(ui);
            self.inspector_collections(ui);
        }
    }

    /// doc §25.3 Inspector 备注: shows the note attached to the selected
    /// file, with inline editing (添加/编辑/保存/删除). The note is fetched
    /// once per settled selection by `refresh_file_note_for_selection`.
    fn inspector_note(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("备注").strong().size(12.5));
        if self.file_note_loading {
            ui.label(
                egui::RichText::new("加载备注…")
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        }
        if self.file_note_editing {
            ui.label(
                egui::RichText::new("标题")
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.file_note_title_draft)
                    .desired_width(f32::INFINITY),
            );
            ui.label(
                egui::RichText::new("内容")
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.file_note_body_draft)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.file_note_saving, egui::Button::new("保存"))
                    .clicked()
                {
                    self.save_file_note();
                }
                if ui.button("取消").clicked() {
                    self.file_note_editing = false;
                }
            });
            return;
        }
        match &self.file_note {
            Some(note) => {
                let title = note.title.clone();
                let body = note.body.clone();
                ui.label(egui::RichText::new(&title).strong().size(12.0));
                if !body.is_empty() {
                    ui.label(
                        egui::RichText::new(&body)
                            .size(12.0)
                            .color(ui.visuals().weak_text_color()),
                    );
                }
                ui.horizontal(|ui| {
                    if ui.button("编辑").clicked() {
                        self.file_note_title_draft = title;
                        self.file_note_body_draft = body;
                        self.file_note_editing = true;
                    }
                    if ui.button("删除").clicked() {
                        self.delete_file_note();
                    }
                });
            }
            None => {
                ui.label(
                    egui::RichText::new("暂无备注")
                        .size(11.5)
                        .color(ui.visuals().weak_text_color()),
                );
                if ui.button("添加备注").clicked() {
                    self.file_note_title_draft = self
                        .file_note_path
                        .as_deref()
                        .map(default_note_title)
                        .unwrap_or_default();
                    self.file_note_body_draft.clear();
                    self.file_note_editing = true;
                }
            }
        }
    }

    /// Sends the edited note to the daemon (doc §25.3 upsert). The title
    /// cannot be empty; the body is bounded by the IPC layer.
    fn save_file_note(&mut self) {
        let Some(path) = self.file_note_path.clone() else {
            return;
        };
        let title = self.file_note_title_draft.trim().to_owned();
        if title.is_empty() {
            self.error_line = Some("备注标题不能为空".to_owned());
            return;
        }
        let body = std::mem::take(&mut self.file_note_body_draft);
        self.file_note_saving = true;
        self.send_aux(
            Pending::PutFileNote { path: path.clone() },
            Request::PutFileNote { path, title, body },
        );
    }

    /// Removes the note attached to the tracked file (doc §25.3).
    fn delete_file_note(&mut self) {
        let Some(path) = self.file_note_path.clone() else {
            return;
        };
        self.send_aux(Pending::DeleteFileNote, Request::DeleteFileNote { path });
    }

    /// doc §25.2 Inspector 收藏: the collections referencing the selected
    /// file, with add/remove. The collection list for the combo is loaded
    /// lazily; "新建收藏…" creates from the shared drafts and chains the add.
    fn inspector_collections(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.separator();
        ui.label(egui::RichText::new("收藏").strong().size(12.5));
        if self.collections.is_empty() && !self.collections_loading {
            self.refresh_collections();
        }
        if self.file_collections_loading {
            ui.label(
                egui::RichText::new("加载收藏…")
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        }
        if self.file_collections.is_empty() {
            ui.label(
                egui::RichText::new("尚未加入任何收藏")
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
        } else {
            let mut remove: Option<(i64, String)> = None;
            for coll in &self.file_collections {
                ui.horizontal(|ui| {
                    let title = coll.title.clone();
                    ui.label(egui::RichText::new(title).strong().size(12.0));
                    if ui.small_button("移除").clicked()
                        && let Some(path) = self.file_collections_path.clone()
                    {
                        remove = Some((coll.id, path));
                    }
                });
            }
            if let Some((collection_id, path)) = remove {
                self.send_aux(
                    Pending::RemoveFileFromCollection {
                        collection_id,
                        path: path.clone(),
                    },
                    Request::RemoveFileFromCollection {
                        collection_id,
                        path,
                    },
                );
            }
        }
        // Add row: pick an existing collection or draft a new one.
        ui.horizontal(|ui| {
            let mut pick = self.file_collection_pick;
            let selected_text = match pick {
                Some(id) => self
                    .collections
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| "新建收藏…".to_owned()),
                None => "新建收藏…".to_owned(),
            };
            egui::ComboBox::from_id_salt("inspector-collection-pick")
                .width(150.0)
                .selected_text(selected_text)
                .show_ui(ui, |ui| {
                    if ui.selectable_label(pick.is_none(), "新建收藏…").clicked() {
                        pick = None;
                    }
                    for coll in &self.collections {
                        let title = coll.title.clone();
                        if ui.selectable_label(pick == Some(coll.id), title).clicked() {
                            pick = Some(coll.id);
                        }
                    }
                });
            self.file_collection_pick = pick;
            if ui
                .add_enabled(!self.collection_creating, egui::Button::new("加入收藏"))
                .clicked()
            {
                self.add_selected_to_collection();
            }
        });
        if self.file_collection_pick.is_none() {
            ui.label(
                egui::RichText::new("新收藏标题 / 描述")
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.collection_draft_title)
                        .hint_text("标题")
                        .desired_width(140.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.collection_draft_description)
                        .hint_text("描述（可选）")
                        .desired_width(180.0),
                );
            });
        }
    }

    /// doc §25.2: adds the tracked file to the picked collection, or
    /// creates a new one from the drafts and chains the add on its reply.
    fn add_selected_to_collection(&mut self) {
        let Some(path) = self.file_collections_path.clone() else {
            return;
        };
        if let Some(collection_id) = self.file_collection_pick {
            self.send_aux(
                Pending::AddFileToCollection {
                    collection_id,
                    path: path.clone(),
                },
                Request::AddFileToCollection {
                    collection_id,
                    path,
                },
            );
            return;
        }
        let title = self.collection_draft_title.trim().to_owned();
        if title.is_empty() {
            self.error_line = Some("新收藏标题不能为空".to_owned());
            return;
        }
        self.pending_add_to_new = Some(path);
        self.collection_creating = true;
        let description = std::mem::take(&mut self.collection_draft_description);
        self.send_aux(
            Pending::CreateCollection,
            Request::CreateCollection { title, description },
        );
    }

    /// Matches tab (doc §59.2): the strongest matched field + snippet + the
    /// "另有 N 处匹配" count the engine shipped with the row. Per-page hit
    /// positions (正文 p.17 …) need backend match-position wiring and land
    /// in a later increment; the tab states that honestly when absent.
    fn inspector_matches(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.preview_item.clone() else {
            ui.label(
                egui::RichText::new("选择一条结果查看命中依据")
                    .size(12.0)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        };
        ui.add_space(4.0);
        ui.label(egui::RichText::new(&item.name).strong().size(14.0));
        ui.add_space(6.0);
        match &item.evidence {
            Some(evidence) => {
                let line = views::evidence_line(evidence, 160);
                ui.label(egui::RichText::new(&line).size(13.0));
                if evidence.extra_matches > 0 {
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "同一文件正文中还有 {} 处匹配",
                            evidence.extra_matches
                        ))
                        .size(11.5)
                        .color(ui.visuals().weak_text_color()),
                    );
                }
                // doc §40.2/§40.3: a timed video hit lists its matched
                // scenes (the row aggregate only shows the count) and can
                // jump straight to the best-match timestamp.
                if !evidence.scenes.is_empty() {
                    ui.add_space(6.0);
                    if let Some(best) = evidence.best_ts_secs {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("最佳命中 {}", views::format_ts(best)))
                                    .strong()
                                    .size(12.5),
                            );
                            if ui
                                .button(format!("▶ 跳转到 {}", views::format_ts(best)))
                                .clicked()
                            {
                                self.open_target_at(&item.path, &item.name, best);
                            }
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("{} 个相关场景", evidence.scenes.len()))
                            .size(12.0)
                            .color(ui.visuals().strong_text_color()),
                    );
                    for scene in evidence.scenes.iter() {
                        let mut scene_line = views::format_ts(scene.start_s);
                        if !scene.label.is_empty() {
                            scene_line.push_str(&format!(" · {}", scene.label));
                        }
                        if !scene.text.is_empty() {
                            scene_line.push_str(&format!(
                                " — {}",
                                views::truncate_ellipsis(&scene.text, 60)
                            ));
                        }
                        ui.label(
                            egui::RichText::new(scene_line)
                                .size(11.5)
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                }
            }
            None => {
                ui.label(
                    egui::RichText::new("该结果没有正文级命中依据（仅名称/路径/语义召回）")
                        .size(11.5)
                        .color(ui.visuals().weak_text_color()),
                );
            }
        }
        if item.duplicates > 0 {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("另有 {} 个重复副本", item.duplicates))
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
        }
        // doc §18.3 page anchor: the "第 N 页" line rides the evidence
        // line above when the PDF page lane shipped one. Pre-reindex
        // indexes (unstored section) honestly note the missing anchor.
        if item
            .evidence
            .as_ref()
            .is_some_and(|e| e.page_no.is_none() && is_text_evidence_kind(&e.kind))
        {
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("该正文命中暂无页码锚点（PDF 重新索引后提供逐页导航）")
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        }
    }

    /// Info tab (doc §59.3): high-value metadata rows for the selected
    /// object. Value→filter actions (Camera=… / Modified=…) are deferred;
    /// the actionable primitives (copy path / reveal) stay live.
    fn inspector_info(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.preview_item.clone() else {
            ui.label(
                egui::RichText::new("选择一条结果查看信息")
                    .size(12.0)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        };
        ui.add_space(4.0);
        if let Some(notice) = stale_file_notice(&item) {
            ui.label(
                egui::RichText::new(notice)
                    .size(11.5)
                    .color(ui.visuals().error_fg_color),
            );
        }
        let rows = info_rows(&item);
        for (key, value) in rows {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(key.to_string())
                        .size(11.5)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.label(egui::RichText::new(value).size(12.0));
            });
        }
        ui.add_space(8.0);
        self.inspector_actions(ui);
    }

    /// Related tab (doc §59.4): duplicates and same-folder rows computable
    /// from the current result stream; un-wired relation kinds state their
    /// absence explicitly instead of hiding behind an empty panel.
    fn inspector_related(&mut self, ui: &mut egui::Ui) {
        let Some(item) = self.preview_item.clone() else {
            ui.label(
                egui::RichText::new("选择一条结果查看相关项")
                    .size(12.0)
                    .color(ui.visuals().weak_text_color()),
            );
            return;
        };
        ui.add_space(4.0);
        // doc §17.1 所在位置: a clickable breadcrumb. The root crumb maps
        // to a real RootId filter and every subdirectory crumb to a real
        // PathPrefix filter (engine-backed, surfaced in the chips row and
        // removable there / via 清除).
        let crumbs = location_crumbs(&self.roots, &item.path);
        ui.add_space(2.0);
        ui.label(egui::RichText::new("所在位置").size(12.5).strong());
        ui.horizontal_wrapped(|ui| {
            for (i, crumb) in crumbs.iter().enumerate() {
                if i > 0 {
                    ui.label(
                        egui::RichText::new("›")
                            .size(11.0)
                            .color(ui.visuals().weak_text_color()),
                    );
                }
                if let Some(root_id) = crumb.root_id {
                    let active = self.meta_filter.root_id == Some(root_id);
                    let label = if active {
                        format!("[{}]", crumb.label)
                    } else {
                        crumb.label.clone()
                    };
                    if ui
                        .add(
                            egui::Label::new(egui::RichText::new(label).size(12.0).color(
                                if active {
                                    crate::theme::accent_text(ui.visuals())
                                } else {
                                    ui.visuals().hyperlink_color
                                },
                            ))
                            .selectable(false)
                            .sense(egui::Sense::CLICK),
                        )
                        .on_hover_text("按此来源筛选（chips 中可撤销）")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        // Toggle: clicking the active root clears the filter,
                        // and any directory prefix from a sibling crumb too
                        // (a stale prefix under another root would AND to
                        // nothing).
                        self.meta_filter.path_prefix = None;
                        self.meta_filter.root_id = if active { None } else { Some(root_id) };
                        self.mark_search_dirty(true);
                    }
                } else if crumb.filterable {
                    // doc §17.1 所在位置: a subdirectory crumb maps to a real
                    // PathPrefix filter (engine-backed, chips row + 清除 can
                    // remove it).
                    let active =
                        self.meta_filter.path_prefix.as_deref() == Some(crumb.prefix.as_str());
                    let label = if active {
                        format!("[{}]", crumb.label)
                    } else {
                        crumb.label.clone()
                    };
                    if ui
                        .add(
                            egui::Label::new(egui::RichText::new(label).size(12.0).color(
                                if active {
                                    crate::theme::accent_text(ui.visuals())
                                } else {
                                    ui.visuals().hyperlink_color
                                },
                            ))
                            .selectable(false)
                            .sense(egui::Sense::CLICK),
                        )
                        .on_hover_text("按此目录过滤（chips 中可撤销）")
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        // Toggle; a stale root filter is dropped so the
                        // prefix is the sole location lane (AND semantics
                        // stay intuitive: one location filter at a time).
                        self.meta_filter.root_id = None;
                        self.meta_filter.path_prefix = if active {
                            None
                        } else {
                            Some(crumb.prefix.clone())
                        };
                        self.mark_search_dirty(true);
                    }
                } else {
                    ui.label(
                        egui::RichText::new(&crumb.label)
                            .size(12.0)
                            .color(ui.visuals().text_color()),
                    )
                    .on_hover_text(&crumb.prefix);
                }
            }
        });
        ui.add_space(8.0);
        if item.duplicates > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "{} 个重复副本（ContentIdentity 同组）",
                    item.duplicates
                ))
                .size(12.5),
            );
            if let Some(token) = &self
                .runner
                .hits()
                .iter()
                .find(|h| h.object_id == item.object_id)
                .and_then(|h| h.group_token)
            {
                let short: String = token[..8.min(token.len())]
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
                ui.label(
                    egui::RichText::new(format!("组标记 {short}…"))
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
            }
        }
        let same_folder = same_folder_count(self.runner.hits(), &item.path, item.object_id);
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!("同一目录下还有 {same_folder} 条结果"))
                .size(12.0)
                .color(if same_folder == 0 {
                    ui.visuals().weak_text_color()
                } else {
                    ui.visuals().text_color()
                }),
        );
        ui.add_space(10.0);
        // Usage Lens (doc §62): derive a lightweight working set from the
        // local open history. It contains only files the user explicitly
        // opened; GUI history stays bounded and holds no business authority.
        ui.label(egui::RichText::new("最近一起打开").size(12.5).strong());
        let usage_rows = self.recent.usage_neighbors(&item.path, RELATION_ROWS_MAX);
        if usage_rows.is_empty() {
            ui.label(
                egui::RichText::new("该文件没有同一小时内的打开历史")
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        } else {
            let now = i64::try_from(self.now_ms()).unwrap_or(i64::MAX);
            for row in &usage_rows {
                let label = format!(
                    "{} · {}",
                    row.name,
                    recent::RecentStore::format_open_age(row.opened_ms, now)
                );
                if ui
                    .selectable_label(false, label)
                    .on_hover_text(&row.path)
                    .clicked()
                {
                    self.open_target(&row.path, &row.name);
                }
            }
        }
        ui.add_space(10.0);
        // 相似内容 (doc §17.4/§63): one honest dimension per object kind.
        // The daemon relation planes (SimHash / pHash / scene keyframes) are
        // wired; favorites live in the 收藏 section below (doc §25.2).
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("相似内容").size(12.5).strong());
            let dimension = similar_dimension_for(&item.kind, &item.path);
            if ui.button(format!("找{dimension}")).clicked() {
                self.start_similar(&item);
            }
        });
        ui.add_space(10.0);
        // 同时间附近 (doc §17.3/§59.4): backend query over the indexed state
        // plane, so neighbours are not limited to the current result stream.
        // Window changes and object changes issue a new bounded request.
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("同时间附近").size(12.5).strong());
            for (i, w) in TimeWindow::ALL.iter().enumerate() {
                let selected = i == self.rel_window.index();
                let label = if selected {
                    format!("[{}]", w.label())
                } else {
                    w.label().to_owned()
                };
                if ui.selectable_label(selected, label).clicked() {
                    self.rel_window = TimeWindow::from_index(i);
                }
            }
        });
        self.ensure_time_neighbors(&item);
        let neighbors = self
            .time_neighbors
            .as_ref()
            .filter(|state| state.object_id == item.object_id && state.window == self.rel_window)
            .map(|state| state.rows.clone())
            .unwrap_or_default();
        let neighbor_status = self
            .time_neighbors
            .as_ref()
            .filter(|state| state.object_id == item.object_id && state.window == self.rel_window)
            .map(|state| {
                if state.loading {
                    Some("正在从后台索引查找…".to_owned())
                } else {
                    state.error.clone()
                }
            })
            .unwrap_or_else(|| Some("正在准备时间邻接查询…".to_owned()));
        if let Some(status) = neighbor_status {
            ui.label(
                egui::RichText::new(status)
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        } else if neighbors.is_empty() {
            ui.label(
                egui::RichText::new("该时间窗口内没有其他索引对象")
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        } else {
            for row in &neighbors {
                self.relation_row_button(ui, row);
            }
        }
        ui.add_space(10.0);
        // 版本 / 相关内容 (doc §13.2/§13.3): same-directory name-derived
        // grouping; honest about being stream-scoped and name-based.
        ui.label(egui::RichText::new("相关版本").size(12.5).strong());
        let versions = version_rows(
            self.runner.hits(),
            &item.path,
            item.object_id,
            RELATION_ROWS_MAX,
        );
        if versions.is_empty() {
            ui.label(
                egui::RichText::new("当前结果流中未发现同名/同源版本（仅比较文件名与同目录）")
                    .size(11.0)
                    .color(ui.visuals().weak_text_color()),
            );
        } else {
            for row in &versions {
                self.relation_row_button(ui, row);
            }
        }
        // doc §25.2: collections referencing the selected file — the same
        // favorite source of truth as the Preview tab, surfaced here as
        // the "belongs to" related dimension (doc §17/§25). Notes are
        // edited in the Preview tab (doc §25.3); there is no separate tag
        // entity in the authority doc.
        if item.kind == "file" {
            self.inspector_collections(ui);
        }
    }

    /// One clickable Related row: pivots the runner selection to the row's
    /// object and reveals it, so the Inspector follows like every other
    /// explicit selection (doc §59.4).
    fn relation_row_button(&mut self, ui: &mut egui::Ui, row: &RelationRow) {
        let text = if row.canonical {
            format!("{}（当前） · {}", row.name, row.label)
        } else {
            format!("{} · {}", row.name, row.label)
        };
        if ui.selectable_label(false, text).clicked() {
            let changed = self.runner.selected_id() != Some(row.object_id);
            if self.runner.select_by_id(row.object_id).is_some() {
                self.recompute_preview();
                self.preview_gate
                    .on_change(Some(row.object_id), self.now_ms());
                self.scroll_target_row = Some(0);
                if changed {
                    self.egui_ctx.request_repaint();
                }
            } else {
                self.open_target(&row.path, &row.name);
            }
        }
    }

    fn inspector_actions(&mut self, ui: &mut egui::Ui) {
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
            // doc §25.1 Favorite: one-click pin for recent history.
            if let Some(item) = &self.preview_item {
                let pinned = self.recent.is_pinned(&item.path);
                let label = if pinned { "取消固定" } else { "固定" };
                if ui.button(label).clicked() {
                    self.recent.toggle_pin(&item.path, &item.name, &item.kind);
                    self.persist_recent();
                    self.egui_ctx.request_repaint();
                }
            }
        });
    }

    // ---------- overlays ----------

    fn overlays(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.close_overlay_if_os_requested();
        // Overlays re-measure themselves every frame; the geometry driver
        // consumes the previous frame's demand (one frame of lag, absorbed by
        // the reveal easing).
        self.overlay_demand_h = 0.0;
        if self.menu_open {
            self.render_menu(&ctx);
        }
        if self.overlay_is_open(OverlayPanel::Sources) {
            self.render_sources(ui);
        }
        if self.overlay_is_open(OverlayPanel::Collections) {
            self.render_collections(ui);
        }
        if self.overlay_is_open(OverlayPanel::Schedules) {
            self.render_schedules(ui);
        }
        if self.file_buffer_open {
            self.render_file_buffer(&ctx);
        }
        if self.action_panel {
            self.render_action_panel(&ctx);
        }
        if self.tag_prompt {
            self.render_tag_prompt(&ctx);
        }
        if self.quick_look {
            self.render_quick_look(&ctx);
        }
        if self.overlay_is_open(OverlayPanel::MetaFilter) {
            self.render_meta_filter_panel(ui);
        }
        if self.overlay_is_open(OverlayPanel::QueryBuilder) {
            self.render_query_builder(ui);
        }
        if let Some(err) = self.error_line.clone() {
            let shown = egui::Window::new("注意")
                .id(egui::Id::new("error-banner"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -8.0))
                .show(&ctx, |ui| {
                    ui.label(&err);
                    if ui.button("知道了").clicked() {
                        self.error_line = None;
                    }
                });
            if let Some(shown) = shown {
                self.note_overlay_demand(shown.response.rect.height());
            }
        }
    }

    /// Renders the four-slot Quick Search context menu (SS20). The menu is a
    /// small anchored popover over the results list; hover/click select, and
    /// `activate_menu_slot` runs the action. The Shell slot is omitted when
    /// the platform has no native menu (SS20/SS82 capability condition).
    fn render_menu(&mut self, ctx: &egui::Context) {
        let items = self.menu_nav.items().to_vec();
        let cursor = self.menu_nav.cursor();
        let mut chosen: Option<menu::Slot> = None;
        let mut cursor_at: Option<usize> = None;
        egui::Area::new(egui::Id::new("quick-menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(self.menu_pos)
            .constrain(true)
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style());
                frame.show(ui, |ui| {
                    let row_h = 34.0f32;
                    for (index, item) in items.iter().enumerate() {
                        match item {
                            menu::Item::Separator => {
                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);
                            }
                            menu::Item::Action(slot) => {
                                let selected = cursor == Some(index);
                                // Stable per-slot ids: the four rows are
                                // shape-identical, so auto-ids would collide
                                // whenever a slot is hidden (§80 capability).
                                let row = ui.push_id(slot.tag(), |ui| {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(220.0, row_h),
                                        egui::Sense::click(),
                                    );
                                    let fill = if selected {
                                        crate::theme::active_fill(ui.visuals())
                                    } else if response.hovered() {
                                        crate::theme::hover_fill(ui.visuals())
                                    } else {
                                        egui::Color32::TRANSPARENT
                                    };
                                    ui.painter().rect_filled(
                                        rect,
                                        egui::CornerRadius::same(6),
                                        fill,
                                    );
                                    ui.painter().text(
                                        egui::pos2(rect.left() + 10.0, rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        slot.label(),
                                        egui::FontId::proportional(13.5),
                                        ui.visuals().text_color(),
                                    );
                                    response
                                });
                                if row.response.hovered() {
                                    cursor_at = Some(index);
                                }
                                if row.response.clicked() {
                                    chosen = Some(*slot);
                                }
                            }
                        }
                    }
                });
            });
        if let Some(index) = cursor_at
            && Some(index) != self.menu_nav.cursor()
        {
            self.menu_nav.set_cursor(index);
            self.egui_ctx.request_repaint();
        }
        if let Some(slot) = chosen {
            self.activate_menu_slot(slot);
        }
    }

    /// Doc §55 floating Builder. Edits are drafts; 应用 atomically maps every
    /// enabled row into the same text/filter state used by normal search.
    fn render_query_builder(&mut self, ui: &mut egui::Ui) {
        let mut dirty = false;
        let ctx = ui.ctx().clone();
        self
            .drawer_window(ui, OverlayPanel::QueryBuilder, 420.0, 520.0)
            .show(&ctx, |ui| {
                self.drawer_header(ui, OverlayPanel::QueryBuilder);
                    let builder_chips = self.query_builder.chips();
                    if !builder_chips.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for chip in &builder_chips {
                                views::chip(ui, chip, true, 24.0);
                            }
                        });
                    }
                    for group in query_builder::Group::ALL {
                        ui.separator();
                        ui.label(
                            egui::RichText::new(group.label())
                                .strong()
                                .small()
                        );
                        for field in query_builder::Field::ALL {
                            let index = self
                                .query_builder
                                .conditions
                                .iter()
                                .position(|condition| {
                                    condition.group == group && condition.field == field
                                });
                            ui.horizontal(|ui| {
                                let label = if index.is_some() {
                                    field.label().to_owned()
                                } else {
                                    format!("+ {}", field.label())
                                };
                                if ui
                                    .small_button(label)
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.query_builder.ensure(group, field);
                                    dirty = true;
                                }
                                if let Some(index) = index {
                                    let mut enabled = self.query_builder.conditions[index].enabled;
                                    if ui.checkbox(&mut enabled, "").changed() {
                                        self.query_builder.conditions[index].enabled = enabled;
                                        dirty = true;
                                    }
                                    let edit = egui::TextEdit::singleline(
                                        &mut self.query_builder.conditions[index].value,
                                    )
                                    .hint_text(field.hint())
                                    .desired_width(ui.available_width() - 30.0);
                                    let response = ui.add(edit);
                                    if response.changed() {
                                        let value =
                                            self.query_builder.conditions[index].value.clone();
                                        self.query_builder.conditions[index].set_value(value);
                                        self.query_builder.errors.clear();
                                    }
                                    if ui.button("×").clicked() {
                                        self.query_builder.conditions.remove(index);
                                        dirty = true;
                                    }
                                }
                            });
                        }
                    }
                    ui.add_space(8.0);
                    for error in &self.query_builder.errors {
                        views::hint_label(ui, error, true);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("应用").clicked() {
                            let previous_name = self.builder_name_applied.take();
                            let base_query = previous_name
                                .filter(|previous| self.query_draft.contains(previous.as_str()))
                                .map(|previous| self.query_draft.replacen(previous.as_str(), "", 1))
                                .unwrap_or_else(|| self.query_draft.clone());
                            let now = i64::try_from(self.now_ms()).unwrap_or(i64::MAX);
                            let (query, meta_filter) = self.query_builder.commit(&base_query, now);
                            self.builder_expr_applied = self.query_builder.filter_expr();
                            let unsupported = self.query_builder.unsupported_group_leaves();
                            if !unsupported.is_empty() {
                                let labels = unsupported
                                    .iter()
                                    .map(|field| field.label())
                                    .collect::<Vec<_>>()
                                    .join("、");
                                self.query_builder.errors.push(format!(
                                    "{labels} 在 ANY/NOT 组暂不生效，已按全局 AND 应用"
                                ));
                            }
                            let name = self
                                .query_builder
                                .conditions
                                .iter()
                            .find(|condition| {
                                condition.group == query_builder::Group::All
                                    && condition.field == query_builder::Field::Name
                            })
                                .map(|condition| condition.value.trim().to_owned())
                                .filter(|value| !value.is_empty());
                            self.builder_name_applied = name;
                            self.query_draft = query;
                            self.set_meta_filter(meta_filter);
                            dirty = true;
                        }
                        if ui.button("清除").clicked() {
                            if let Some(previous_name) = self.builder_name_applied.take()
                                && self.query_draft.contains(previous_name.as_str())
                            {
                                self.query_draft =
                                    self.query_draft.replacen(previous_name.as_str(), "", 1);
                            }
                            self.query_builder.conditions.clear();
                            self.builder_expr_applied = None;
                            self.set_meta_filter(filters::MetaFilter::default());
                            self.filter_time_start.clear();
                            self.filter_time_end.clear();
                            self.filter_size_min_mb.clear();
                            self.filter_size_max_mb.clear();
                            dirty = true;
                        }
                    });
                    ui.add_space(2.0);
                    views::hint_label(ui, "顶层 AND；ANY 组内 OR；NOT 组逐条取反；类型内多扩展名为 OR；时间/大小仍全局 AND", false);
            });
        if dirty {
            self.mark_search_dirty(true);
        }
    }

    /// doc §15.2 floating "更多筛选" panel: time preset, indexed root,
    /// extension list and size range. Time/root apply instantly (each click
    /// re-runs the query through `mark_search_dirty`); the extension and
    /// size drafts commit on 应用 so typing never churns the stream.
    fn render_meta_filter_panel(&mut self, ui: &mut egui::Ui) {
        let mut dirty = false;
        let ctx = ui.ctx().clone();
        self.drawer_window(ui, OverlayPanel::MetaFilter, 340.0, 480.0)
            .show(&ctx, |ui| {
                self.drawer_header(ui, OverlayPanel::MetaFilter);
                ui.label(
                    egui::RichText::new("时间")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.horizontal(|ui| {
                    for preset in filters::TIME_PRESETS {
                        let selected = self.meta_filter.time == preset;
                        let label = if selected {
                            format!("[{}]", preset.label())
                        } else {
                            preset.label().to_owned()
                        };
                        if ui.selectable_label(selected, label).clicked() {
                            self.meta_filter.time = preset;
                            dirty = true;
                        }
                    }
                });
                // doc §15.2 时间·自定义: an explicit YYYY-MM-DD window
                // (engine MTimeStart/MTimeEnd). Typing either date and
                // pressing 应用 switches the time dimension to 自定义.
                if self.meta_filter.time == filters::TimePreset::Custom {
                    ui.horizontal(|ui| {
                        ui.label("从");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.filter_time_start)
                                .hint_text("2026-09-01")
                                .desired_width(112.0),
                        );
                        ui.label("到");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.filter_time_end)
                                .hint_text("2026-09-30")
                                .desired_width(112.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        for (label, days) in [("最近7天", 7u32), ("最近30天", 30)] {
                            if ui.small_button(label).clicked() {
                                let now = i64::try_from(self.now_ms()).unwrap_or(i64::MAX);
                                let start = now.saturating_sub(i64::from(days) * 86_400_000);
                                self.meta_filter.time_start_ms = Some(start);
                                self.meta_filter.time_end_ms = Some(now);
                                self.filter_time_start.clear();
                                self.filter_time_end.clear();
                                dirty = true;
                            }
                        }
                    });
                }
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("来源")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                let mut pick = self.meta_filter.root_id;
                let selected_text = match pick {
                    Some(id) => self
                        .roots
                        .iter()
                        .find(|root| u64::try_from(root.id).ok() == Some(id))
                        .map(|root| root.label.clone())
                        .unwrap_or_else(|| "指定来源".to_owned()),
                    None => "全部来源".to_owned(),
                };
                let root_pick_changed = egui::ComboBox::from_id_salt("meta-filter-root")
                    .width(320.0)
                    .selected_text(selected_text)
                    .show_ui(ui, |ui| {
                        let mut changed = false;
                        if ui.selectable_label(pick.is_none(), "全部来源").clicked() {
                            pick = None;
                            changed = true;
                        }
                        for root in &self.roots {
                            let id = u64::try_from(root.id).ok();
                            let label = format!("{} · {}", root.label, root.path);
                            if ui.selectable_label(pick == id, label).clicked() {
                                pick = id;
                                changed = true;
                            }
                        }
                        changed
                    })
                    .inner;
                if root_pick_changed == Some(true) {
                    self.meta_filter.root_id = pick;
                    dirty = true;
                }
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("扩展名（逗号分隔）")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.meta_filter.extension)
                        .hint_text("pdf, docx")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("大小范围（MB）")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.horizontal(|ui| {
                    ui.label("从");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter_size_min_mb)
                            .desired_width(110.0),
                    );
                    ui.label("到");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter_size_max_mb)
                            .desired_width(110.0),
                    );
                });
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("\u{5bf9}\u{8c61}\u{7c7b}\u{578b}")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.horizontal_wrapped(|ui| {
                    for (kind, label) in filters::KIND_FILTERS {
                        let mut enabled = self.meta_filter.kind_enabled(kind);
                        if ui.checkbox(&mut enabled, label).changed() {
                            self.meta_filter.set_kind(kind, enabled);
                            dirty = true;
                        }
                    }
                });
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("内容来源")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.horizontal_wrapped(|ui| {
                    let mut has_ocr = self.meta_filter.has_ocr;
                    if ui.checkbox(&mut has_ocr, "OCR").changed() {
                        self.meta_filter.has_ocr = has_ocr;
                        dirty = true;
                    }
                    let mut has_asr = self.meta_filter.has_asr;
                    if ui.checkbox(&mut has_asr, "ASR").changed() {
                        self.meta_filter.has_asr = has_asr;
                        dirty = true;
                    }
                    let mut has_image_semantic = self.meta_filter.has_image_semantic;
                    if ui.checkbox(&mut has_image_semantic, "图像语义").changed() {
                        self.meta_filter.has_image_semantic = has_image_semantic;
                        dirty = true;
                    }
                });
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("关系")
                        .size(11.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.horizontal_wrapped(|ui| {
                    let mut duplicates = self.meta_filter.has_duplicates;
                    if ui.checkbox(&mut duplicates, "有重复").changed() {
                        self.meta_filter.has_duplicates = duplicates;
                        dirty = true;
                    }
                    let mut notes = self.meta_filter.has_notes;
                    if ui.checkbox(&mut notes, "有笔记").changed() {
                        self.meta_filter.has_notes = notes;
                        dirty = true;
                    }
                    let mut collected = self.meta_filter.in_any_collection;
                    if ui.checkbox(&mut collected, "在收藏").changed() {
                        self.meta_filter.in_any_collection = collected;
                        dirty = true;
                    }
                });
                views::hint_label(ui, "有版本 —— 后端暂无对应过滤", true);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("应用").clicked() {
                        self.apply_meta_filter_drafts();
                        dirty = true;
                    }
                    if ui.button("清除").clicked() {
                        self.set_meta_filter(filters::MetaFilter::default());
                        self.filter_size_min_mb.clear();
                        self.filter_size_max_mb.clear();
                        self.filter_time_start.clear();
                        self.filter_time_end.clear();
                        dirty = true;
                    }
                });
                ui.add_space(2.0);
                views::hint_label(ui, "筛选与类型 chips 叠加（AND）", false);
            });
        if dirty {
            self.mark_search_dirty(true);
        }
    }

    /// Commits the size-range MB and custom date drafts into the active meta
    /// filter. A parseable date draft also switches the time dimension to
    /// 自定义 so the typed range is never silently ignored.
    fn apply_meta_filter_drafts(&mut self) {
        self.meta_filter.size_min =
            parse_size_mb(&self.filter_size_min_mb).map(|mb| mb.saturating_mul(1024 * 1024));
        self.meta_filter.size_max =
            parse_size_mb(&self.filter_size_max_mb).map(|mb| mb.saturating_mul(1024 * 1024));
        self.meta_filter.time_start_ms = filters::parse_date_ms(&self.filter_time_start, false);
        self.meta_filter.time_end_ms = filters::parse_date_ms(&self.filter_time_end, true);
        if self.meta_filter.time_start_ms.is_some() || self.meta_filter.time_end_ms.is_some() {
            self.meta_filter.time = filters::TimePreset::Custom;
        }
    }

    /// First-run onboarding (doc §28): welcome -> choose search locations ->
    /// privacy note -> start. Rendered as a centered floating window over the
    /// launcher on the very first launch while no sources exist; the preset
    /// folders were resolved once at startup (doc §28 default suggestion:
    /// Documents/Desktop/Downloads/Pictures checked, Videos optional).
    fn render_onboarding(&mut self, ctx: &egui::Context) {
        let mut start = false;
        let mut skip = false;
        let shown = egui::Window::new("欢迎使用 OmniRepere")
            .id(egui::Id::new("onboarding"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new("所有数据仅在本地处理，不上传任何内容。")
                        .size(13.0)
                        .color(ui.visuals().weak_text_color()),
                );
                ui.separator();
                ui.label(egui::RichText::new("选择搜索位置").strong());
                let labels = onboarding_preset_labels();
                for (i, path) in self.onboarding_paths.iter().enumerate() {
                    let display = match path {
                        Some(resolved) => resolved.to_string_lossy().into_owned(),
                        None => "无法解析".to_owned(),
                    };
                    ui.checkbox(
                        &mut self.onboarding_presets[i],
                        format!("{}  ·  {display}", labels[i]),
                    );
                }
                ui.separator();
                ui.label("文件名搜索已可用，正在后台加入文档内容…");
                ui.label("图片和视频理解稍后逐步完善。");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("开始搜索").clicked() {
                        start = true;
                    }
                    if ui.button("跳过").clicked() {
                        skip = true;
                    }
                });
            });
        if let Some(shown) = shown {
            self.note_overlay_demand(shown.response.rect.height());
        }
        if skip {
            self.settings.onboarding_done = true;
            self.persist_settings();
            self.onboarding = false;
            return;
        }
        if start {
            // Collect the checked roots first: `send_aux` needs `&mut self`
            // while the preset arrays are only borrowed.
            let mut roots: Vec<(String, String)> = Vec::new();
            for (i, checked) in self.onboarding_presets.iter().enumerate() {
                if *checked && let Some(path) = &self.onboarding_paths[i] {
                    let root = path.to_string_lossy().into_owned();
                    let label = picker::leaf_label(path);
                    roots.push((root, label));
                }
            }
            let added = roots.len();
            for (root, label) in roots {
                self.send_aux(Pending::AddRoot, Request::AddRoot { root, label });
            }
            self.settings.onboarding_done = true;
            self.persist_settings();
            self.onboarding = false;
            if added > 0 {
                // doc §28: filename search is usable immediately; content and
                // vision features finish in the background. The per-root Ack
                // updates status_text again once the daemon replies.
                self.status_text = format!("已添加 {added} 个搜索位置，正在后台建立索引…");
            }
        }
    }

    fn render_sources(&mut self, ui: &mut egui::Ui) {
        let mut remove: Option<i64> = None;
        let mut toggle: Option<(i64, bool)> = None;
        let mut control: Option<IndexAction> = None;
        let mut pick_purpose: Option<picker::Purpose> = None;
        let ctx = ui.ctx().clone();
        self.drawer_window(ui, OverlayPanel::Sources, 420.0, 520.0)
            .show(&ctx, |ui| {
                self.drawer_header(ui, OverlayPanel::Sources);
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
                                    if let Some(st) =
                                        self.index_status.as_ref().and_then(|status| {
                                            status.roots.iter().find(|r| r.id == root.id)
                                        })
                                    {
                                        let color = if st.offline {
                                            ui.visuals().warn_fg_color
                                        } else {
                                            ui.visuals().weak_text_color()
                                        };
                                        ui.label(
                                            egui::RichText::new(source_status_line(st))
                                                .size(11.0)
                                                .color(color),
                                        );
                                        for detail in source_status_details(st) {
                                            ui.label(
                                                egui::RichText::new(detail)
                                                    .size(10.5)
                                                    .color(ui.visuals().weak_text_color()),
                                            );
                                        }
                                    }
                                });
                                if ui.small_button("移除").clicked() {
                                    remove = Some(root.id);
                                }
                            });
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label("\u{6dfb}\u{52a0}\u{6765}\u{6e90}:");
                    let edit = egui::TextEdit::singleline(&mut self.add_root_input)
                        .hint_text("E:\\path\\to\\folder")
                        .desired_width(200.0);
                    let resp = ui.add(edit);
                    let submit = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button("\u{6dfb}\u{52a0}").clicked() || submit {
                        let root = self.add_root_input.trim().to_owned();
                        if !root.is_empty() {
                            let label = picker::leaf_label(std::path::Path::new(&root));
                            self.send_aux(Pending::AddRoot, Request::AddRoot { root, label });
                            self.add_root_input.clear();
                        }
                    }
                    let pick = ui.add_enabled(
                        !self.folder_picker.is_busy(),
                        egui::Button::new(PICK_BUTTON),
                    );
                    if pick.clicked() {
                        pick_purpose = Some(picker::Purpose::ScanRoot);
                    }
                });
                if !picker::Picker::supported() {
                    views::hint_label(ui, PICK_UNSUPPORTED_HINT, false);
                }
                if self.picker_note_for == Some(picker::Purpose::ScanRoot)
                    && !self.picker_note.is_empty()
                {
                    views::hint_label(ui, &self.picker_note, true);
                }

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
        // SS26: the native picker is modal, so it starts only after the
        // sources closure released its borrow of `self`.
        if let Some(purpose) = pick_purpose {
            self.start_pick(purpose);
        }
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
                Pending::IndexControl {
                    action: action.clone(),
                },
                Request::IndexControl { action },
            );
        }
    }

    /// doc §25.2: the Collections window — create, delete, and inspect the
    /// member file list of one collection. Lightweight references only; the
    /// list always reflects the daemon's business DB.
    fn render_collections(&mut self, ui: &mut egui::Ui) {
        let mut create = false;
        let mut delete: Option<i64> = None;
        let mut view: Option<i64> = None;
        let mut close_members = false;
        let ctx = ui.ctx().clone();
        self.drawer_window(ui, OverlayPanel::Collections, 420.0, 520.0)
            .show(&ctx, |ui| {
                self.drawer_header(ui, OverlayPanel::Collections);
                if self.collections_loading {
                    ui.label(
                        egui::RichText::new("加载收藏…")
                            .size(11.5)
                            .color(ui.visuals().weak_text_color()),
                    );
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(200.0)
                    .show(ui, |ui| {
                        if self.collections.is_empty() && !self.collections_loading {
                            ui.label("还没有收藏，在下方创建一个");
                        }
                        for coll in &self.collections {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    let title = coll.title.clone();
                                    ui.label(egui::RichText::new(title).strong());
                                    if !coll.description.is_empty() {
                                        let description = coll.description.clone();
                                        ui.label(
                                            egui::RichText::new(description)
                                                .size(11.0)
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                    }
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} 个文件",
                                            coll.member_count
                                        ))
                                        .size(10.5)
                                        .color(ui.visuals().weak_text_color()),
                                    );
                                });
                                if ui.small_button("成员").clicked() {
                                    view = Some(coll.id);
                                }
                                if ui.small_button("删除").clicked() {
                                    delete = Some(coll.id);
                                }
                            });
                        }
                    });
                if let Some(id) = self.collection_viewing {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("收藏 #{id} 的文件"))
                                .strong()
                                .size(11.5),
                        );
                        if ui.small_button("关闭成员列表").clicked() {
                            close_members = true;
                        }
                    });
                    if self.collection_files_loading {
                        ui.label(
                            egui::RichText::new("加载成员…")
                                .size(11.0)
                                .color(ui.visuals().weak_text_color()),
                        );
                    } else if self.collection_files.is_empty() {
                        ui.label(
                            egui::RichText::new("（空集合）")
                                .size(11.0)
                                .color(ui.visuals().weak_text_color()),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .max_height(120.0)
                            .show(ui, |ui| {
                                for file in &self.collection_files {
                                    ui.label(file);
                                }
                            });
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("新建：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.collection_draft_title)
                            .hint_text("标题")
                            .desired_width(110.0),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.collection_draft_description)
                            .hint_text("描述（可选）")
                            .desired_width(170.0),
                    );
                    if ui
                        .add_enabled(!self.collection_creating, egui::Button::new("创建"))
                        .clicked()
                    {
                        create = true;
                    }
                });
                views::hint_label(ui, "收藏只保存文件引用，不复制文件", true);
            });
        if close_members {
            self.collection_viewing = None;
            self.collection_files.clear();
        }
        if create {
            let title = self.collection_draft_title.trim().to_owned();
            if title.is_empty() {
                self.error_line = Some("收藏标题不能为空".to_owned());
            } else {
                self.collection_creating = true;
                let description = std::mem::take(&mut self.collection_draft_description);
                self.send_aux(
                    Pending::CreateCollection,
                    Request::CreateCollection { title, description },
                );
            }
        }
        if let Some(id) = delete {
            self.send_aux(
                Pending::DeleteCollection { id },
                Request::DeleteCollection { id },
            );
        }
        if let Some(id) = view
            && self.collection_viewing != Some(id)
        {
            self.collection_viewing = Some(id);
            self.collection_files.clear();
            self.collection_files_loading = true;
            self.send_aux(
                Pending::ListCollectionFiles { collection_id: id },
                Request::ListCollectionFiles { collection_id: id },
            );
        }
    }

    /// doc §25.2: the schedule management window. Start/end use local time;
    /// rows come from the bounded backend list and are never authority state.
    fn render_schedules(&mut self, ui: &mut egui::Ui) {
        let mut create = false;
        let mut delete: Option<i64> = None;
        let ctx = ui.ctx().clone();
        self.drawer_window(ui, OverlayPanel::Schedules, 420.0, 520.0)
            .show(&ctx, |ui| {
                self.drawer_header(ui, OverlayPanel::Schedules);
                if self.schedules_loading {
                    ui.label(
                        egui::RichText::new("加载日程…")
                            .size(11.5)
                            .color(ui.visuals().weak_text_color()),
                    );
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(200.0)
                    .show(ui, |ui| {
                        if self.schedules.is_empty() && !self.schedules_loading {
                            ui.label("还没有日程，在下方创建一个");
                        }
                        for entry in &self.schedules {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    let title = entry.title.clone();
                                    ui.label(egui::RichText::new(title).strong());
                                    let mut time = views::format_datetime_ms(entry.starts_at_ms);
                                    if let Some(end) = entry.ends_at_ms {
                                        time.push_str(" → ");
                                        time.push_str(&views::format_datetime_ms(end));
                                    }
                                    ui.label(
                                        egui::RichText::new(time)
                                            .size(11.0)
                                            .color(ui.visuals().weak_text_color()),
                                    );
                                    if !entry.note.is_empty() {
                                        let note = entry.note.clone();
                                        ui.label(
                                            egui::RichText::new(note)
                                                .size(11.0)
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                    }
                                });
                                if ui.small_button("删除").clicked() {
                                    delete = Some(entry.id);
                                }
                            });
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("新建：");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.schedule_title_draft)
                            .hint_text("标题")
                            .desired_width(110.0)
                            .char_limit(ps_ipc::messages::MAX_LABEL_LEN),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.schedule_start_draft)
                            .hint_text("开始 YYYY-MM-DD HH:MM")
                            .desired_width(160.0)
                            .char_limit(32),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut self.schedule_end_draft)
                            .hint_text("结束（可选）")
                            .desired_width(120.0)
                            .char_limit(32),
                    );
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.schedule_note_draft)
                            .hint_text("备注（可选）")
                            .desired_width(330.0)
                            .char_limit(ps_ipc::messages::MAX_BUSINESS_TEXT_LEN),
                    );
                    if ui
                        .add_enabled(!self.schedule_creating, egui::Button::new("创建"))
                        .clicked()
                    {
                        create = true;
                    }
                });
                views::hint_label(ui, "开始时间必填；结束时间需晚于或等于开始时间", true);
            });
        if create {
            let title = self.schedule_title_draft.trim().to_owned();
            let start = views::parse_datetime_ms(&self.schedule_start_draft);
            let end = if self.schedule_end_draft.trim().is_empty() {
                Some(None)
            } else {
                views::parse_datetime_ms(&self.schedule_end_draft).map(Some)
            };
            if title.is_empty() {
                self.error_line = Some("日程标题不能为空".to_owned());
            } else if start.is_none() {
                self.error_line = Some("开始时间格式应为 YYYY-MM-DD HH:MM".to_owned());
            } else if end == Some(None) {
                self.error_line = Some("结束时间格式应为 YYYY-MM-DD HH:MM".to_owned());
            } else if start
                .zip(end.unwrap_or_default())
                .is_some_and(|(start, end)| end < start)
            {
                self.error_line = Some("结束时间不能早于开始时间".to_owned());
            } else {
                self.schedule_creating = true;
                let note = self.schedule_note_draft.trim().to_owned();
                let queued = self.send_aux(
                    Pending::PutSchedule,
                    Request::PutSchedule {
                        title,
                        starts_at_ms: start.unwrap_or_default(),
                        ends_at_ms: end.unwrap_or_default(),
                        note,
                    },
                );
                if !queued {
                    self.schedule_creating = false;
                }
            }
        }
        if let Some(id) = delete {
            self.send_aux(
                Pending::DeleteSchedule { id },
                Request::DeleteSchedule { id },
            );
        }
    }

    fn render_action_panel(&mut self, ctx: &egui::Context) {
        let Some(hit) = self.selected_hit().cloned() else {
            egui::Window::new("操作")
                .id(egui::Id::new("actions"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label("先选择一条结果");
                });
            return;
        };
        let rows = action_panel::rows(
            &hit.kind,
            hit.evidence
                .as_ref()
                .is_some_and(|evidence| !evidence.snippet.is_empty()),
            hit.indexed_mtime_ms.is_some(),
            cfg!(windows),
        );
        let mut filtered = action_panel::filtered(&rows, &self.action_panel_state.draft);
        self.action_panel_state.normalize(filtered.len());
        let mut moved: Option<i32> = None;
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
            moved = Some(1);
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
            moved = Some(-1);
        }
        let mut chosen: Option<action_panel::ActionId> = None;
        egui::Window::new("操作")
            .id(egui::Id::new("actions"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let mut draft = self.action_panel_state.draft.clone();
                let response = ui.add(
                    egui::TextEdit::singleline(&mut draft)
                        .hint_text("筛选动作…")
                        .desired_width(300.0)
                        .char_limit(action_panel::MAX_FILTER_CHARS),
                );
                if draft != self.action_panel_state.draft {
                    self.action_panel_state.set_filter(draft);
                    filtered = action_panel::filtered(&rows, &self.action_panel_state.draft);
                    self.action_panel_state.normalize(filtered.len());
                    ctx.request_repaint();
                }
                response.request_focus();
                ui.add_space(4.0);
                if filtered.is_empty() {
                    ui.label(
                        egui::RichText::new("没有匹配的动作")
                            .size(12.0)
                            .color(ui.visuals().weak_text_color()),
                    );
                    return;
                }
                let cursor = self.action_panel_state.cursor.unwrap_or(0);
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        for (index, row) in filtered.iter().enumerate() {
                            let selected = index == cursor;
                            let action = ui.add(egui::Button::selectable(selected, row.label()));
                            if selected {
                                action.scroll_to_me(Some(egui::Align::Center));
                            }
                            if action.clicked() {
                                chosen = Some(row.id);
                            }
                            if action.hovered() && !selected {
                                self.action_panel_state.cursor = Some(index);
                                ctx.request_repaint();
                            }
                            if selected {
                                action.highlight();
                            }
                        }
                    });
            });
        if let Some(delta) = moved {
            self.action_panel_state.cursor =
                action_panel::moved_cursor(self.action_panel_state.cursor, filtered.len(), delta);
            ctx.request_repaint();
        }
        if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            chosen = self
                .action_panel_state
                .cursor
                .and_then(|index| filtered.get(index))
                .map(|row| row.id);
        }
        let Some(action_id) = chosen else {
            return;
        };
        self.action_panel = false;
        match action_id {
            action_panel::ActionId::Open => self.open_selected(),
            action_panel::ActionId::OpenWith => {
                #[cfg(windows)]
                self.open_with_selected();
                #[cfg(not(windows))]
                {
                    self.error_line = Some("当前平台不支持打开方式".to_owned());
                }
            }
            action_panel::ActionId::Reveal => self.reveal_selected(),
            action_panel::ActionId::QuickLook => self.quick_look = true,
            action_panel::ActionId::CopyPath => self.copy_selected_path(ctx),
            action_panel::ActionId::CopyName => self.copy_selected_name(ctx),
            action_panel::ActionId::CopyMatch => self.copy_selected_match(ctx),
            action_panel::ActionId::CopyFile => {
                #[cfg(windows)]
                self.copy_selected_file();
                #[cfg(not(windows))]
                {
                    self.error_line = Some("当前平台不支持复制文件".to_owned());
                }
            }
            action_panel::ActionId::Buffer => self.toggle_selected_file_buffer(),
            action_panel::ActionId::Favorite => self.toggle_favorite_selected(),
            action_panel::ActionId::Tag => self.open_tag_prompt(),
            action_panel::ActionId::Collection => {
                self.inspector_tab = InspectorTab::Preview;
                self.refresh_collections();
                self.refresh_file_collections_for_selection();
            }
            action_panel::ActionId::Similar => {
                self.recompute_preview();
                if let Some(item) = self.preview_item.clone() {
                    self.start_similar(&item);
                }
            }
            action_panel::ActionId::SearchFolder => self.search_selected_folder(),
            action_panel::ActionId::SearchSameDate => self.search_selected_same_date(),
            action_panel::ActionId::Related => self.inspector_tab = InspectorTab::Related,
            action_panel::ActionId::Exclude => self.exclude_selected(),
        }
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
                    // doc §19: non-image Quick Look renders the bounded
                    // match evidence — PDF hit page/snippet, video best
                    // timestamp + scenes, audio transcript snippet — instead
                    // of a bare "no rich preview" line. Absent evidence
                    // honestly degrades to the metadata-only note.
                    match &item.evidence {
                        Some(evidence) => {
                            let line = views::evidence_line(evidence, 240);
                            if !line.is_empty() {
                                ui.label(egui::RichText::new(&line).size(12.5));
                            }
                            if let Some(best) = evidence.best_ts_secs {
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "最佳命中 {}",
                                            views::format_ts(best)
                                        ))
                                        .strong()
                                        .size(12.5),
                                    );
                                    if ui
                                        .button(format!("▶ 跳转到 {}", views::format_ts(best)))
                                        .clicked()
                                    {
                                        self.open_target_at(&item.path, &item.name, best);
                                    }
                                });
                            }
                            for scene in &evidence.scenes {
                                let mut scene_line = views::format_ts(scene.start_s);
                                if !scene.label.is_empty() {
                                    scene_line.push_str(&format!(" · {}", scene.label));
                                }
                                if !scene.text.is_empty() {
                                    scene_line.push_str(&format!(
                                        " — {}",
                                        views::truncate_ellipsis(&scene.text, 80)
                                    ));
                                }
                                ui.label(
                                    egui::RichText::new(scene_line)
                                        .size(11.5)
                                        .color(ui.visuals().weak_text_color()),
                                );
                            }
                            if line.is_empty()
                                && evidence.scenes.is_empty()
                                && evidence.best_ts_secs.is_none()
                            {
                                ui.label(
                                    egui::RichText::new("该类型暂无富预览（基础元数据预览）")
                                        .size(11.0)
                                        .color(ui.visuals().weak_text_color()),
                                );
                            }
                        }
                        None => {
                            ui.label(
                                egui::RichText::new("该类型暂无富预览（基础元数据预览）")
                                    .size(11.0)
                                    .color(ui.visuals().weak_text_color()),
                            );
                        }
                    }
                }
                ui.add_space(6.0);
                views::hint_label(ui, "Space / Esc 关闭", true);
            });
    }
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        launcher_clear_color(self.workspace, visuals).to_normalized_gamma_f32()
    }

    /// Feeds the WinAPI harness's synthetic pointer moves into the frame.
    ///
    /// The only hook that runs before egui consumes the input. Injecting an
    /// egui event (instead of a posted `WM_MOUSEMOVE`) is what lets the
    /// harness hover rows without touching the real cursor; while the window
    /// is hidden we stay out of the way entirely, so the harness can never
    /// make an invisible window repaint.
    #[cfg(windows)]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.is_hidden(ctx) {
            return;
        }
        winapi::inject_pointer_events(ctx, raw_input);
        // Scenario CL: drain one armed named click at the recorded widget
        // rect, so the click lands on the widget egui actually renders.
        if self.smoke_mode {
            for (zone, rect) in &self.smoke_zones {
                if winapi::drain_named_click(zone, *rect, ctx, raw_input) {
                    break;
                }
            }
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Timing only exists for the harness: an uninstrumented build must not
        // pay two `Instant::now()` per pass in the hot path (AGENTS.md section 33).
        if !self.smoke_mode {
            self.logic_inner(ctx, frame);
            return;
        }
        if let Some(gap_us) = paint_gap_charge(UI_EXIT_US.load(Ordering::Relaxed), clock_micros()) {
            PAINT_GAP_LAST_US.store(gap_us, Ordering::Relaxed);
        }
        let started = Instant::now();
        self.logic_inner(ctx, frame);
        let elapsed = started.elapsed().as_millis();
        let elapsed = usize::try_from(elapsed).unwrap_or(usize::MAX);
        if elapsed > self.pass_worst_ms {
            self.pass_worst_ms = elapsed;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // The Settings dialog is a second, independent OS window (SS two
        // windows). Register it on EVERY pass while open — also on hidden
        // passes — because eframe removes a child viewport that a pass never
        // marked used (egui context.rs end_pass "never used this pass").
        if self
            .settings_panel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_open()
        {
            let panel = Arc::clone(&self.settings_panel);
            let mut settings_builder = egui::ViewportBuilder::default()
                .with_title("Personal Search 设置")
                .with_inner_size([620.0, 680.0])
                .with_resizable(true);
            // The Settings dialog is its own OS window (SS two windows) and
            // defaults to the middle of the PRIMARY monitor, in that monitor's
            // logical points (mixed-DPI safe: the child viewport's own scale is
            // the one egui multiplies, and the primary scale equals it once the
            // window sits on the primary monitor).
            if let Some([x, y]) = self.settings_window_position() {
                settings_builder = settings_builder.with_position([x, y]);
            }
            self.egui_ctx.show_viewport_deferred(
                *settings_panel::VIEWPORT_ID,
                settings_builder,
                move |ui, _class| {
                    let mut panel = panel
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    panel.show(ui);
                },
            );
        }
        // 场景 T (doc §86): a hidden launcher must not run the UI at all.
        // eframe 0.36 does not know that: `ViewportInfo::visible()` only folds
        // `minimized`/`occluded`, never our own `ViewportCommand::Visible(false)`,
        // so eframe's "skip the pass while invisible" branch never fires and it
        // keeps handing us a full pass at its 100 ms invisible-window cadence
        // (FRAMEWORK_NOTES.md). The guard therefore has to live here: build
        // nothing and above all request no further repaint - that is what lets
        // the event loop go back to sleep.
        // The root window is created hidden so the first CPU raster can land
        // before it is shown. That synthetic "invisible" state must not hit
        // the hidden-launcher guard: if it did, the app would return before
        // painting, and `post_rendering` would never have a first frame to
        // show. Exactly one boot pass is exempt.
        let initial_boot_frame = UI_PASS_FRAMES.load(Ordering::Relaxed) == 0;
        if self.is_hidden(ui.ctx()) && !initial_boot_frame {
            UI_HIDDEN_PASSES.fetch_add(1, Ordering::Relaxed);
            // Scenario T wants the cause and not only the count: whatever woke a
            // hidden window leaves one bounded trace before the pass is dropped
            // on the floor.
            #[cfg(windows)]
            {
                let app_armed = take_pending_arm();
                ui.input(|input| winapi::note_hidden_pass_wake(&input.events, app_armed));
            }
            return;
        }
        // §22 drag-in: dropped files only matter on a visible window.
        self.handle_dropped_files(ui.ctx());
        // One pass per painted frame (scenario T asserts this stays frozen
        // while hidden) is counted in UI_PASS_FRAMES, not in the title:
        // "no repaint loop" (doc 场景 T / 决策 20).
        UI_PASS_FRAMES.fetch_add(1, Ordering::Relaxed);
        let built_at = self.smoke_mode.then(clock_micros);
        // The rows stage has to be the painted frame and not the frame that
        // received the batch: doc 4 budgets what the user can actually see, and
        // a late repaint only shows up here. Every condition in
        // [`rows_mark_armed`] is one way this stage could otherwise answer for a
        // different keystroke than the one under test.
        note_latency_first(
            &LAT_ROWS,
            rows_mark_armed(
                self.smoke_mode,
                self.runner.generation(),
                !self.runner.is_empty(),
                LAT_DISPATCH.load(Ordering::Relaxed),
                LAT_GENERATION.load(Ordering::Relaxed),
                LAT_TRACK.load(Ordering::Relaxed),
            ),
        );
        // Publish the focus gate on the band: doc 13.4 cancels the hover dwell
        // while the window is unfocused, so a harness run that never got the
        // real focus must be able to say so instead of blaming the timer.
        self.window_focused = ui.input(|input| input.focused);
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
        // §28 first-run onboarding: shown over the launcher while the very
        // first launch has no sources. If sources already exist (configured
        // earlier / another instance) the flow is moot: mark it done so it
        // never reappears, without showing anything.
        if self.onboarding {
            if self.roots.is_empty() {
                self.render_onboarding(ui.ctx());
            } else {
                self.settings.onboarding_done = true;
                self.persist_settings();
                self.onboarding = false;
            }
        }
        self.maybe_dispatch_search();
        self.update_title();
        if let Some(built_at) = built_at {
            let (build_us, exit_us) = ui_build_charge(built_at, clock_micros());
            UI_BUILD_LAST_US.store(build_us, Ordering::Relaxed);
            UI_EXIT_US.store(exit_us, Ordering::Relaxed);
        }
    }
}

/// Compact launcher's input fills every visible pixel of the client surface.
///
/// DPI rounding and native client-edge rounding can leave the window a pixel
/// taller than the nominal 58 dp row. Using the nominal value there would
/// expose background below the input; the compact launcher therefore treats the
/// whole available surface as the input while expanded mode keeps its fixed
/// header row.
#[must_use]
fn launcher_search_height(available_height: f32, compact_launcher: bool) -> f32 {
    if compact_launcher {
        available_height.max(launcher::SEARCH_BOX_H)
    } else {
        launcher::SEARCH_BOX_H
    }
}

/// Chooses the opaque clear colour from the workspace's outer surface.
///
/// A window can briefly expose pixels before/between egui's painted rect and
/// the launcher's rounded OS client edges. Those pixels must be the same
/// surface as the full-width search field, not egui's dark panel background.
#[must_use]
fn launcher_clear_color(workspace: Workspace, visuals: &egui::Visuals) -> egui::Color32 {
    if workspace == Workspace::Launcher {
        theme::search_field_fill(visuals)
    } else {
        visuals.panel_fill
    }
}

/// The opaque launcher panel surface behind the full-width search field.
///
/// Both the compact and expanded launcher share this surface: results live in
/// their own controls, while the window itself remains one coherent field.
#[must_use]
fn launcher_panel_fill(visuals: &egui::Visuals) -> egui::Color32 {
    theme::search_field_fill(visuals)
}

#[cfg(test)]
mod tests {
    use crate::file_buffer::FILE_BUFFER_MAX_ITEMS;

    #[test]
    fn compact_launcher_input_uses_the_whole_client_surface() {
        let nominal = crate::launcher::SEARCH_BOX_H;
        assert_eq!(super::launcher_search_height(nominal, true), nominal);
        assert_eq!(
            super::launcher_search_height(nominal + 0.5, true),
            nominal + 0.5
        );
        assert_eq!(super::launcher_search_height(0.0, true), nominal);
        assert_eq!(super::launcher_search_height(nominal + 0.5, false), nominal);
    }

    #[test]
    fn launcher_clear_matches_the_full_width_search_field_in_both_themes() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let clear = super::launcher_clear_color(super::Workspace::Launcher, &visuals);
            assert_eq!(clear, crate::theme::search_field_fill(&visuals));
            assert_ne!(clear, visuals.extreme_bg_color);
            assert_eq!(
                super::launcher_clear_color(super::Workspace::FullSearch, &visuals),
                visuals.panel_fill
            );
        }
    }

    #[test]
    fn launcher_panel_never_exposes_the_dark_result_background() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            assert_eq!(
                super::launcher_panel_fill(&visuals),
                crate::theme::search_field_fill(&visuals)
            );
            assert_ne!(
                super::launcher_panel_fill(&visuals),
                visuals.extreme_bg_color
            );
        }
    }

    #[test]
    fn file_buffer_empty_has_no_references() {
        let buffer = super::FileBuffer::default();
        assert!(buffer.is_empty());
        assert_eq!(buffer.len(), 0);
        assert!(buffer.paths().is_empty());
        assert!(buffer.names().is_empty());
    }

    #[test]
    fn file_buffer_toggle_adds_and_removes_by_object_id() {
        let mut buffer = super::FileBuffer::default();
        assert_eq!(
            buffer
                .toggle(7, "note.md".to_owned(), "D:/notes/note.md".to_owned())
                .ok(),
            Some(super::FileBufferChange::Added)
        );
        assert_eq!(buffer.paths(), ["D:/notes/note.md"]);
        assert_eq!(buffer.names(), ["note.md"]);
        assert_eq!(
            buffer
                .toggle(7, "renamed.md".to_owned(), "D:/new.md".to_owned())
                .ok(),
            Some(super::FileBufferChange::Removed)
        );
        assert!(buffer.is_empty());
    }

    #[test]
    fn file_buffer_remove_missing_returns_false_and_clear_drops_all() {
        let mut buffer = super::FileBuffer::default();
        assert!(!buffer.remove(1));
        buffer.toggle(1, "a".to_owned(), "D:/a".to_owned()).unwrap();
        buffer.toggle(2, "b".to_owned(), "D:/b".to_owned()).unwrap();
        buffer.clear();
        assert!(buffer.is_empty());
    }

    #[test]
    fn file_buffer_rejects_above_hard_capacity() {
        let mut buffer = super::FileBuffer::default();
        for object_id in 0..u64::try_from(FILE_BUFFER_MAX_ITEMS - 1).unwrap() {
            let path = format!("D:/files/{object_id}");
            buffer
                .toggle(object_id, object_id.to_string(), path)
                .unwrap();
        }
        buffer
            .toggle(64, "64".to_owned(), "D:/files/64".to_owned())
            .unwrap();
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
        assert!(
            buffer
                .toggle(65, "65".to_owned(), "D:/files/65".to_owned())
                .is_err()
        );
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
        assert!(buffer.remove(64));
        buffer
            .toggle(65, "65".to_owned(), "D:/files/65".to_owned())
            .unwrap();
        assert_eq!(buffer.len(), FILE_BUFFER_MAX_ITEMS);
    }

    #[test]
    fn file_buffer_full_error_names_the_limit() {
        assert_eq!(
            crate::file_buffer::FileBufferFull.to_string(),
            "文件缓冲已满（最多 64 项）"
        );
    }

    #[test]
    fn drawer_viewports_have_unique_ids_and_positive_sizes() {
        let panels = [
            super::OverlayPanel::MetaFilter,
            super::OverlayPanel::QueryBuilder,
            super::OverlayPanel::Sources,
            super::OverlayPanel::Collections,
            super::OverlayPanel::Schedules,
        ];
        for (index, panel) in panels.iter().enumerate() {
            for later in &panels[index + 1..] {
                assert_ne!(panel.viewport_id(), later.viewport_id());
            }
            let size = panel.size();
            assert!(size.x.is_finite() && size.x > 0.0);
            assert!(size.y.is_finite() && size.y > 0.0);
        }
    }

    #[test]
    fn stale_file_open_failure_is_not_recorded_as_recent() {
        let mut recent = crate::recent::RecentStore::default();
        assert!(!super::App::record_recent_open(
            &mut recent,
            false,
            true,
            "D:/deleted/indexed.txt",
            "indexed.txt"
        ));
        assert!(recent.recent_files.is_empty());
        assert!(super::App::record_recent_open(
            &mut recent,
            true,
            true,
            "D:/opened/indexed.txt",
            "indexed.txt"
        ));
        assert_eq!(recent.recent_files.len(), 1);
    }

    #[test]
    fn disabled_local_history_is_not_recorded_as_recent() {
        let mut recent = crate::recent::RecentStore::default();
        assert!(!super::App::record_recent_open(
            &mut recent,
            true,
            false,
            "D:/opened/indexed.txt",
            "indexed.txt"
        ));
        assert!(recent.recent_files.is_empty());
    }

    /// A resolved known folder is not necessarily there (SS28: users relocate
    /// Documents/Pictures to another disk and remove the local one), so the
    /// preset list must only ever contain existing directories.
    #[test]
    fn onboarding_presets_only_offer_existing_directories() {
        use super::onboarding_preset_paths;
        for path in onboarding_preset_paths().into_iter().flatten() {
            assert!(path.is_dir(), "preset {} must exist", path.display());
        }
    }
    use super::{
        EmptyStateContext, GALLERY_CELL_W, GALLERY_GAP, GALLERY_MAX_COLS, IndexStatus, PreviewItem,
        default_note_title, empty_state_context_for, empty_state_text, format_time_distance,
        gallery_cols_for, info_rows, location_crumbs, normalize_path_key, preview_item_from_hit,
        root_id_for_path, same_folder_count, similar_dimension_for, source_status_details,
        source_status_line, stale_file_notice, version_key, version_rows, zip_evidence,
    };

    use super::{
        LAT_GENERATION, PAINT_GAP_LAST_US, UI_BUILD_LAST_US, UI_EXIT_US, dispatch_generation,
        paint_gap_charge, same_file_path, trim_path_cap, ui_build_charge, window_state,
    };
    #[cfg(windows)]
    use super::{clear_pending_arms, note_repaint_arm, take_pending_arm};
    use super::{
        coalesce_deadline, next_settings_status_refresh_ms, settings, settings_status_delay_ms,
    };
    #[cfg(windows)]
    use super::{micros_to_ms, paint_gap_last_ms, ui_build_last_ms};

    #[test]
    #[cfg(windows)]
    fn micros_to_ms_keeps_zero_reserved_for_unmeasured() {
        assert_eq!(micros_to_ms(0), None);
        assert_eq!(micros_to_ms(999), Some(0));
        assert_eq!(micros_to_ms(1_000), Some(1));
        assert_eq!(micros_to_ms(u64::MAX), Some(u64::MAX as u128 / 1_000));
    }

    #[test]
    fn same_file_path_is_case_insensitive_on_windows_and_exact_elsewhere() {
        let a = "E:\\Pictures\\中\\1-1.jpg";
        let b = "e:\\pictures\\中\\1-1.JPG";
        if cfg!(windows) {
            assert!(same_file_path(a, b));
            assert!(!same_file_path(a, "D:\\other.jpg"));
        } else {
            assert!(!same_file_path(a, b));
        }
        assert!(same_file_path(a, a));
        assert!(!same_file_path("", a));
    }

    #[test]
    fn trim_path_cap_never_cuts_a_code_point_and_keeps_short_paths() {
        let short = std::path::Path::new("E:\\x\\y.txt");
        assert_eq!(trim_path_cap(short), "E:\\x\\y.txt");
        let long_path = format!("E:\\{}", "€".repeat(3_000));
        let long = std::path::Path::new(&long_path);
        let capped = trim_path_cap(long);
        assert_eq!(capped.chars().count(), window_state::MAX_PATH_CHARS);
        assert!(capped.ends_with("€"));
    }

    #[test]
    fn default_note_title_uses_stem_then_name_then_path() {
        assert_eq!(default_note_title(r"E:\docs\策略.txt"), "策略");
        assert_eq!(default_note_title("E:\\noext"), "noext");
        // A trailing separator has no name component: the path stands in.
        let dir = default_note_title(r"E:\docs\");
        assert!(!dir.is_empty());
        assert_eq!(default_note_title(""), "");
    }

    #[test]
    fn preview_item_marks_missing_file_and_non_file_paths_omit_notice() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("workspace root")
            .join("_tmp/tests/ps-gui/stale-preview");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.txt");
        std::fs::write(&live, b"ok").unwrap();

        let missing_hit = ps_ipc::SearchHit {
            object_id: 1,
            path: dir.join("missing.txt").to_string_lossy().into_owned(),
            name: "missing.txt".into(),
            kind: "file".into(),
            ..ps_ipc::SearchHit::default()
        };
        let missing = preview_item_from_hit(&missing_hit);
        assert_eq!(missing.stale_reason, Some(crate::StaleReason::Unavailable));
        assert_eq!(
            stale_file_notice(&missing),
            Some("索引记录可能已过期；文件无法读取，可能已删除、移动或所在存储离线。")
        );

        let live_hit = ps_ipc::SearchHit {
            object_id: 2,
            path: live.to_string_lossy().into_owned(),
            name: "live.txt".into(),
            kind: "file".into(),
            ..ps_ipc::SearchHit::default()
        };
        let live_item = preview_item_from_hit(&live_hit);
        assert_eq!(live_item.stale_reason, None);
        assert_eq!(stale_file_notice(&live_item), None);

        let changed_hit = ps_ipc::SearchHit {
            object_id: 4,
            path: live.to_string_lossy().into_owned(),
            name: "live.txt".into(),
            kind: "file".into(),
            indexed_size: Some(999),
            ..ps_ipc::SearchHit::default()
        };
        let changed = preview_item_from_hit(&changed_hit);
        assert_eq!(changed.stale_reason, Some(crate::StaleReason::Changed));
        assert_eq!(
            stale_file_notice(&changed),
            Some("索引记录可能已过期；文件内容或元数据在索引后发生变化。")
        );

        let note = PreviewItem {
            object_id: 3,
            name: "note".into(),
            kind: "note".into(),
            path: dir.join("missing-note").to_string_lossy().into_owned(),
            size: None,
            mtime_ms: None,
            stale_reason: Some(crate::StaleReason::Unavailable),
            evidence: None,
            duplicates: 0,
            score: 0.0,
        };
        assert_eq!(stale_file_notice(&note), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn info_rows_stable_order_and_all_fields() {
        let item = PreviewItem {
            object_id: 7,
            name: "报告.docx".into(),
            kind: "file".into(),
            path: "D:/docs/报告.docx".into(),
            size: Some(2048),
            mtime_ms: Some(1_600_000_000_000),
            stale_reason: None,
            evidence: None,
            duplicates: 3,
            score: 0.1234,
        };
        let rows = info_rows(&item);
        let keys: Vec<&str> = rows.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            keys,
            vec!["名称", "类型", "路径", "大小", "修改", "相关度", "重复"]
        );
        assert_eq!(rows[0].1, "报告.docx");
        assert_eq!(rows[3].1, "2.0 KB");
        assert_eq!(rows[5].1, "0.1234");
        assert_eq!(rows[6].1, "3");
        // No-size variant drops the size row but keeps the order stable.
        let mut no_size = item;
        no_size.size = None;
        no_size.mtime_ms = None;
        let keys: Vec<&str> = info_rows(&no_size).iter().map(|(k, _)| *k).collect();
        assert_eq!(keys, vec!["名称", "类型", "路径", "相关度", "重复"]);
    }

    #[test]
    fn same_folder_counts_siblings_excluding_self_and_other_dirs() {
        fn hit(id: u64, path: &str) -> ps_ipc::SearchHit {
            ps_ipc::SearchHit {
                object_id: id,
                path: path.into(),
                ..ps_ipc::SearchHit::default()
            }
        }
        let hits = vec![
            hit(1, "D:/docs/a.docx"),
            hit(2, "D:/docs/b.docx"),
            hit(3, "D:/docs/sub/c.docx"),
            hit(4, "E:/other/d.docx"),
        ];
        assert_eq!(same_folder_count(&hits, "D:/docs/a.docx", 1), 1);
        // Case-insensitive on Windows only (doc §26); exact elsewhere.
        #[cfg(windows)]
        assert_eq!(same_folder_count(&hits, "d:/DOCS/a.docx", 1), 1);
        assert_eq!(same_folder_count(&hits, "D:/docs/sub/c.docx", 3), 0);
        // Unknown/relative path without a parent counts zero.
        assert_eq!(same_folder_count(&hits, "orphan", 1), 0);
        assert_eq!(same_folder_count(&hits, "D:/docs/a.docx", 999), 2);
    }

    #[test]
    fn root_id_for_path_prefers_the_longest_enabled_prefix() {
        fn root(id: i64, path: &str, enabled: bool) -> ps_ipc::RootInfo {
            ps_ipc::RootInfo {
                id,
                path: path.into(),
                label: String::new(),
                enabled,
            }
        }
        let roots = vec![
            root(1, "D:/Pictures", true),
            root(2, "D:/Pictures/上海野生动物园", true),
            root(3, "D:/OneDrive", false),
        ];
        // Longest matching prefix wins.
        assert_eq!(
            root_id_for_path(&roots, "D:/Pictures/上海野生动物园/a.jpg"),
            Some(2)
        );
        assert_eq!(root_id_for_path(&roots, "D:/Pictures/other/b.jpg"), Some(1));
        // Disabled roots never own a path.
        assert_eq!(root_id_for_path(&roots, "D:/OneDrive/求职/简历.pdf"), None);
        // A sibling directory of a root is NOT inside it.
        assert_eq!(root_id_for_path(&roots, "D:/Pictures2/fake.jpg"), None);
        // No covering root.
        assert_eq!(root_id_for_path(&roots, "E:/unrelated/c.txt"), None);
        // A trailing separator in the root path still matches its children.
        let trailing = vec![root(9, "D:/Trailing/", true)];
        assert_eq!(
            root_id_for_path(&trailing, "D:/Trailing/child/x.png"),
            Some(9)
        );
        assert_eq!(root_id_for_path(&trailing, "D:/Trailing"), Some(9));
        // Windows path comparison is case-insensitive (doc §26).
        #[cfg(windows)]
        assert_eq!(
            root_id_for_path(&roots, "d:/pictures/上海野生动物园/a.jpg"),
            Some(2)
        );
    }

    #[test]
    fn normalize_path_key_collapses_dot_dot_segments() {
        // A root stored as `crates\ps-uat\..\..\_tmp\x` must compare equal to
        // the canonical hit `...\_tmp\x\file.txt` (smoke scenario SI).
        #[cfg(windows)]
        {
            let root = normalize_path_key(std::path::Path::new(
                r"D:\workspace\github\personal_search\crates\ps-uat\..\..\_tmp\e2e\corpus",
            ));
            let hit = normalize_path_key(std::path::Path::new(
                r"D:\workspace\github\personal_search\_tmp\e2e\corpus\1-1-002.txt",
            ));
            assert!(hit.starts_with(&root));
            assert!(hit.as_bytes().get(root.len()).is_some_and(|b| *b == b'\\'));
        }
        #[cfg(not(windows))]
        {
            let root = normalize_path_key(std::path::Path::new("/a/b/c/../..//d"));
            let hit = normalize_path_key(std::path::Path::new("/a/d/file.txt"));
            assert!(hit.starts_with(&root));
        }
    }

    #[test]
    fn normalize_path_key_drops_device_prefix_and_keeps_roots() {
        #[cfg(windows)]
        {
            assert_eq!(
                normalize_path_key(std::path::Path::new(r"\\?\D:\docs\a\b")),
                r"d:\docs\a\b"
            );
            assert_eq!(
                normalize_path_key(std::path::Path::new(r"\\?\UNC\server\share\x")),
                r"\\server\share\x"
            );
            assert_eq!(
                normalize_path_key(std::path::Path::new(r"D:\..\docs")),
                r"d:\docs"
            );
            assert_eq!(normalize_path_key(std::path::Path::new(r"D:\")), r"d:\");
        }
        #[cfg(not(windows))]
        {
            assert_eq!(
                normalize_path_key(std::path::Path::new("/a/b/../c")),
                "/a/c"
            );
            assert_eq!(normalize_path_key(std::path::Path::new("/")), "/");
        }
    }

    #[test]
    fn location_crumbs_lead_with_the_owning_root_then_directory_chain() {
        fn root(id: i64, path: &str, enabled: bool) -> ps_ipc::RootInfo {
            ps_ipc::RootInfo {
                id,
                path: path.into(),
                label: String::new(),
                enabled,
            }
        }
        let roots = vec![root(1, "D:/Pictures", true), root(3, "D:/OneDrive", false)];
        let crumbs = location_crumbs(&roots, "D:/Pictures/上海野生动物园/1-1.jpg");
        let plain: Vec<(String, bool, Option<u64>)> = crumbs
            .iter()
            .map(|c| (c.label.clone(), c.filterable, c.root_id))
            .collect();
        assert_eq!(
            plain,
            vec![
                ("D:/Pictures".to_owned(), true, Some(1)),
                // doc §17.1: subdirectories are PathPrefix-filterable now.
                ("上海野生动物园".to_owned(), true, None),
                ("1-1.jpg".to_owned(), false, None),
            ]
        );
        assert_eq!(crumbs[0].prefix, "D:/Pictures");
        // Deeper prefixes accumulate the full path up to that segment.
        assert_eq!(
            crumbs[1].prefix,
            format!(
                "D:/Pictures{}{}",
                std::path::MAIN_SEPARATOR,
                "上海野生动物园"
            )
        );
        // A disabled root is not credited: the chain shows the raw path
        // segments with no filterable crumb (D: / OneDrive / 求职 / 简历.pdf).
        let fallback = location_crumbs(&roots, "D:/OneDrive/求职/简历.pdf");
        assert!(
            fallback.len() >= 3,
            "unexpected fallback crumbs: {fallback:?}"
        );
        assert!(fallback.iter().all(|c| !c.filterable));
        assert_eq!(fallback.last().map(|c| c.label.as_str()), Some("简历.pdf"));
        // The path itself being the root yields a single filterable crumb.
        let exact = location_crumbs(&roots, "D:/Pictures");
        assert_eq!(exact.len(), 1);
        assert!(exact[0].filterable);
        assert_eq!(exact[0].root_id, Some(1));
        // A two-level directory chain: every directory crumb filterable,
        // only the terminal file name is not.
        let nested = location_crumbs(&roots, "D:/Pictures/上海野生动物园/内层/1-1.jpg");
        let nested_plain: Vec<(String, bool)> = nested
            .iter()
            .map(|c| (c.label.clone(), c.filterable))
            .collect();
        assert_eq!(
            nested_plain,
            vec![
                ("D:/Pictures".to_owned(), true),
                ("上海野生动物园".to_owned(), true),
                ("内层".to_owned(), true),
                ("1-1.jpg".to_owned(), false),
            ]
        );
        // Directory prefixes accumulate the full path up to that segment.
        assert_eq!(
            nested[2].prefix,
            format!(
                "D:/Pictures{}{}{}{}",
                std::path::MAIN_SEPARATOR,
                "上海野生动物园",
                std::path::MAIN_SEPARATOR,
                "内层"
            )
        );
        // Business rows (no covering root) never offer a filter crumb.
        let note = location_crumbs(&roots, "note:42");
        assert_eq!(note.len(), 1);
        assert!(!note[0].filterable);
    }

    #[test]
    fn search_dispatch_keeps_meta_filters_out_of_the_streaming_path() {
        use crate::filters::TypeFilter;
        // No type chip and no meta filter: pure stream, as before.
        assert!(!crate::App::search_needs_filtered_path(
            TypeFilter::All,
            false
        ));
        // A type chip forces the filtered one-shot path.
        assert!(crate::App::search_needs_filtered_path(
            TypeFilter::Images,
            false
        ));
        // Any active meta lane (time / root / size / directory prefix /
        // extension box) forces it too — StreamSearch has no filter lanes.
        assert!(crate::App::search_needs_filtered_path(
            TypeFilter::All,
            true
        ));
    }

    #[test]
    fn offline_display_filter_forces_filtered_path_only_with_status() {
        use crate::filters::TypeFilter;
        assert!(!crate::App::needs_filtered_path(
            TypeFilter::All,
            false,
            true,
            false
        ));
        assert!(crate::App::needs_filtered_path(
            TypeFilter::All,
            false,
            true,
            true
        ));
        assert!(!crate::App::needs_filtered_path(
            TypeFilter::All,
            false,
            false,
            true
        ));
    }

    #[test]
    fn smart_collection_snapshots_round_trip_view_and_filter() {
        let filter = crate::filters::MetaFilter {
            root_id: Some(2),
            extension: "png,JPG".to_owned(),
            has_ocr: true,
            ..Default::default()
        };
        let raw = serde_json::to_string(&filter).unwrap();
        assert_eq!(
            serde_json::from_str::<crate::filters::MetaFilter>(&raw).unwrap(),
            filter
        );
        assert_eq!(crate::App::smart_view_tag(true, true, true), "gallery");
        assert_eq!(crate::App::smart_view_tag(false, true, true), "details");
        assert_eq!(crate::App::smart_view_tag(false, false, true), "timeline");
        assert_eq!(crate::App::smart_view_tag(false, false, false), "list");
    }

    #[test]
    fn offline_display_filter_bounds_scope_to_online_roots() {
        fn status(id: i64, offline: bool, enabled: bool) -> ps_ipc::RootStatus {
            ps_ipc::RootStatus {
                enabled,
                ..root_status(id, offline)
            }
        }
        let statuses = vec![
            status(1, false, true),
            status(2, true, true),
            status(3, false, false),
            status(0, false, true),
        ];
        assert!(crate::App::offline_root_filters_for(false, None, Some(&statuses), 16).is_empty());
        assert!(
            crate::App::offline_root_filters_for(true, None, None, 16).is_empty(),
            "unknown liveness must not hide every result"
        );
        assert!(
            crate::App::offline_root_filters_for(true, None, Some(&statuses), 0).is_empty(),
            "zero lanes must not manufacture an empty-result sentinel"
        );
        assert_eq!(
            crate::App::offline_root_filters_for(true, None, Some(&statuses), 16),
            vec![ps_ipc::SearchFilter::RootId(1)]
        );
        let many_online = vec![status(1, false, true), status(4, false, true)];
        assert!(
            crate::App::offline_root_filters_for(true, None, Some(&many_online), 1).is_empty(),
            "over-budget lanes must not silently drop online roots"
        );
        assert_eq!(
            crate::App::offline_root_filters_for(true, None, Some(&many_online), 2),
            vec![
                ps_ipc::SearchFilter::RootId(1),
                ps_ipc::SearchFilter::RootId(4)
            ]
        );
        assert_eq!(
            crate::App::offline_root_filters_for(true, None, Some(&[]), 16),
            vec![ps_ipc::SearchFilter::Extension("\u{1}offline".to_owned())]
        );
        assert_eq!(
            crate::App::offline_root_filters_for(true, Some(1), Some(&statuses), 16),
            vec![ps_ipc::SearchFilter::RootId(1)]
        );
        assert_eq!(
            crate::App::offline_root_filters_for(true, Some(2), Some(&statuses), 16),
            vec![ps_ipc::SearchFilter::Extension("\u{1}offline".to_owned())]
        );
        assert_eq!(
            crate::App::offline_root_filters_for(true, Some(99), Some(&statuses), 16),
            vec![ps_ipc::SearchFilter::RootId(1)],
            "a stale default must fall back to the current online allowlist"
        );
    }

    #[test]
    fn effective_root_scope_prefers_explicit_filter_over_default() {
        let none = crate::App::effective_root_id_for(None, None);
        let default_only = crate::App::effective_root_id_for(None, Some(2));
        let explicit_wins = crate::App::effective_root_id_for(Some(7), Some(2));
        let explicit_matches_default = crate::App::effective_root_id_for(Some(2), Some(2));

        assert_eq!(none, None);
        assert_eq!(default_only, Some(2));
        assert_eq!(explicit_wins, Some(7));
        assert_eq!(explicit_matches_default, Some(2));
    }

    #[test]
    fn stale_default_root_scope_falls_back_to_all_locations() {
        fn root(id: i64) -> ps_ipc::RootInfo {
            ps_ipc::RootInfo {
                id,
                path: String::new(),
                label: String::new(),
                enabled: true,
            }
        }
        let roots = vec![root(2), root(3)];
        assert_eq!(
            crate::App::configured_default_root_id_for(Some(2), &roots),
            Some(2)
        );
        assert_eq!(
            crate::App::configured_default_root_id_for(Some(99), &roots),
            None
        );
        assert_eq!(
            crate::App::configured_default_root_id_for(None, &roots),
            None
        );
    }

    #[test]
    fn friendly_backend_message_translates_the_reindex_requirement() {
        // doc §17.1: the pre-path_raw index answers loudly; the GUI must
        // surface it as a user-facing hint, never as a silent empty stream.
        let raw = "directory-prefix filter needs the `path_raw` index field — reindex required";
        let friendly = crate::App::friendly_backend_message(raw);
        assert!(friendly.contains("重新索引"), "{friendly}");
        assert!(friendly.contains("目录过滤"), "{friendly}");
        // Unrelated backend messages pass through untouched.
        let other = "too many active searches (max 8)";
        assert_eq!(crate::App::friendly_backend_message(other), other);
    }

    #[test]
    fn friendly_backend_message_maps_transport_errors_to_reconnect_state() {
        let raw = "io error: ... (os error 2)";
        let friendly = crate::App::friendly_backend_message(raw);
        assert!(friendly.contains("后台搜索连接不可用"));
        assert!(friendly.contains("自动重连"));
        assert!(friendly.contains(raw));
        assert_eq!(
            crate::App::friendly_backend_message("connection closed by peer"),
            "后台搜索连接不可用，正在自动重连（connection closed by peer）"
        );
    }

    #[test]
    fn similar_dimension_maps_media_by_path_and_other_by_text() {
        // Images compare visually, videos by scene keyframes.
        assert_eq!(similar_dimension_for("file", "D:/p/IMG_1.jpg"), "相似画面");
        assert_eq!(similar_dimension_for("file", "W:/movie/片.mkv"), "相似场景");
        assert_eq!(
            similar_dimension_for("video", "W:/movie/片.mkv"),
            "相似场景"
        );
        // Everything else is text SimHash, including business notes.
        assert_eq!(
            similar_dimension_for("file", "D:/docs/报告.pdf"),
            "相似文本"
        );
        assert_eq!(
            similar_dimension_for("note", "D:/notes/idea.md"),
            "相似文本"
        );
    }

    #[test]
    fn gallery_cols_fit_the_width_and_never_divide_by_zero() {
        assert_eq!(gallery_cols_for(0.0), 1);
        assert_eq!(gallery_cols_for(-10.0), 1);
        assert_eq!(gallery_cols_for(f32::NAN), 1);
        assert_eq!(gallery_cols_for(f32::INFINITY), GALLERY_MAX_COLS);
        // One cell + gap fits exactly.
        assert_eq!(gallery_cols_for(GALLERY_CELL_W + GALLERY_GAP), 1);
        // Two cells + one gap.
        assert_eq!(
            gallery_cols_for(GALLERY_CELL_W * 2.0 + GALLERY_GAP * 2.0),
            2
        );
        // Wide windows clamp to the hard max.
        assert_eq!(gallery_cols_for(10_000.0), GALLERY_MAX_COLS);
    }

    #[test]
    fn source_status_line_reports_online_watcher_and_indexed() {
        let root = root_status(1, false);
        let line = source_status_line(&root);
        assert!(line.starts_with("在线 · 监视中 · 已索引 1"), "{line}");
        assert!(!line.contains("待重扫"), "{line}");
    }

    #[test]
    fn source_status_line_offline_outranks_watcher_and_indexed() {
        let mut root = root_status(2, true);
        root.watcher_alive = true;
        let line = source_status_line(&root);
        assert!(line.starts_with("离线 · "), "{line}");
        assert!(line.contains("已索引 1"), "{line}");
        assert!(!line.contains("监视中"), "{line}");
    }

    #[test]
    fn source_status_line_reconcile_outranks_watcher() {
        let mut root = root_status(3, false);
        root.needs_reconcile = true;
        root.watcher_alive = true;
        let line = source_status_line(&root);
        assert!(line.contains("待重扫"), "{line}");
        assert!(!line.contains("监视中"), "{line}");
    }

    #[test]
    fn source_status_line_zero_indexed_still_counts() {
        let mut root = root_status(4, false);
        root.indexed_files = 0;
        assert!(source_status_line(&root).contains("已索引 0"));
    }

    #[test]
    fn source_status_details_empty_for_a_healthy_root() {
        let root = root_status(5, false);
        assert!(source_status_details(&root).is_empty());
    }

    #[test]
    fn source_status_details_reports_permission_denied_skips() {
        let mut root = root_status(6, false);
        root.permission_denied_skipped = 7;
        let details = source_status_details(&root);
        assert_eq!(details.len(), 1);
        assert!(
            details[0].contains("7 个文件因权限被跳过"),
            "{}",
            details[0]
        );
    }

    #[test]
    fn source_status_details_reports_session_hash_stats() {
        let mut root = root_status(7, false);
        root.hash_computes = 9;
        root.hash_reuses = 3;
        let details = source_status_details(&root);
        assert_eq!(details.len(), 1);
        assert!(details[0].contains("计算 9"), "{}", details[0]);
        assert!(details[0].contains("复用 3"), "{}", details[0]);
    }

    #[test]
    fn source_status_details_caps_at_two_lines_when_both_apply() {
        let mut root = root_status(8, true);
        root.permission_denied_skipped = 1;
        root.hash_computes = 2;
        let details = source_status_details(&root);
        assert_eq!(details.len(), 2);
    }

    #[test]
    fn zip_evidence_tolerates_misaligned_sidecar_lengths() {
        fn hit(id: u64) -> ps_ipc::SearchHit {
            ps_ipc::SearchHit {
                object_id: id,
                ..ps_ipc::SearchHit::default()
            }
        }
        fn evidence(kind: &str) -> Option<ps_ipc::MatchEvidence> {
            Some(ps_ipc::MatchEvidence {
                kind: kind.into(),
                snippet: String::new(),
                extra_matches: 0,
                ..Default::default()
            })
        }
        // Longer sidecar (new daemon) than hits: extra evidence ignored.
        let joined = zip_evidence(vec![hit(1)], vec![evidence("name"), evidence("path")]);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].evidence.as_ref().unwrap().kind, "name");
        // Missing sidecar entries (old daemon): tail hits stay evidence-free.
        let joined = zip_evidence(vec![hit(1), hit(2)], vec![evidence("name")]);
        assert_eq!(joined.len(), 2);
        assert_eq!(joined[0].evidence.as_ref().unwrap().kind, "name");
        assert!(joined[1].evidence.is_none(), "tail hit has no evidence");
        // Empty sidecar entirely: nothing crashes, all hits evidence-free.
        let joined = zip_evidence(vec![hit(1)], vec![]);
        assert_eq!(joined.len(), 1);
        assert!(joined[0].evidence.is_none());
    }

    #[test]
    fn dispatch_generation_reports_the_last_stamped_query() {
        // `0` is the sentinel for "no dispatch since the process started", and
        // query generations start at 1, so a stale band can never look settled.
        let seen = dispatch_generation();
        LAT_GENERATION.store(4_243, Ordering::Relaxed);
        assert_eq!(dispatch_generation(), 4_243);
        LAT_GENERATION.store(seen, Ordering::Relaxed);
    }

    #[test]
    fn ui_build_charge_never_runs_backwards() {
        assert_eq!(ui_build_charge(10, 45), (35, 45));
        // A clock that cannot go backwards is an invariant of `clock_micros`,
        // but the charge is the one place a stale stamp could underflow.
        assert_eq!(ui_build_charge(50, 20), (0, 20));
    }

    #[test]
    fn paint_gap_charge_needs_a_previous_ui_exit() {
        assert_eq!(paint_gap_charge(0, 500), None);
        assert_eq!(paint_gap_charge(400, 500), Some(100));
        assert_eq!(paint_gap_charge(600, 500), Some(0));
    }

    #[test]
    #[cfg(windows)]
    fn frame_phase_readers_report_the_stored_counters() {
        UI_BUILD_LAST_US.store(2_500, Ordering::Relaxed);
        UI_EXIT_US.store(9_000, Ordering::Relaxed);
        PAINT_GAP_LAST_US.store(0, Ordering::Relaxed);
        assert_eq!(ui_build_last_ms(), Some(2));
        assert_eq!(paint_gap_last_ms(), None);
        UI_BUILD_LAST_US.store(0, Ordering::Relaxed);
        UI_EXIT_US.store(0, Ordering::Relaxed);
    }

    #[test]
    #[cfg(windows)]
    fn take_pending_arm_consumes_one_token_per_hidden_pass() {
        clear_pending_arms();
        assert!(
            !take_pending_arm(),
            "an idle app must not claim a hidden pass"
        );
        note_repaint_arm();
        assert!(take_pending_arm(), "the arm the app just made is its own");
        assert!(!take_pending_arm(), "one hidden pass claims one token");
        note_repaint_arm();
        note_repaint_arm();
        clear_pending_arms();
        assert!(
            !take_pending_arm(),
            "a measurement window starts with no arm debt"
        );
    }

    #[test]
    fn coalesce_deadline_without_a_window_arms_the_full_budget() {
        let now = std::time::Instant::now();
        assert_eq!(coalesce_deadline(now, None, 0), now);
        assert_eq!(
            coalesce_deadline(now, None, settings::MAX_COALESCE_MS),
            now + std::time::Duration::from_millis(settings::MAX_COALESCE_MS)
        );
    }

    #[test]
    fn coalesce_deadline_keeps_a_live_window_so_typing_cannot_starve_it() {
        // The whole point of arming at the first dirty mark: a keystroke inside
        // the window must not extend it, or a fast typist would never dispatch.
        let now = std::time::Instant::now();
        let armed = now + std::time::Duration::from_millis(5);
        let later = now + std::time::Duration::from_millis(1);
        assert_eq!(coalesce_deadline(later, Some(armed), 200), armed);
    }

    #[test]
    fn settings_status_refresh_bounds_are_saturating_and_non_starving() {
        assert_eq!(next_settings_status_refresh_ms(1234), 6234);
        assert_eq!(next_settings_status_refresh_ms(u64::MAX), u64::MAX);
        assert_eq!(settings_status_delay_ms(1234, 6234), 5000);
        assert_eq!(settings_status_delay_ms(6000, 6234), 234);
        assert_eq!(settings_status_delay_ms(7000, 6234), 0);
        assert_eq!(settings_status_delay_ms(u64::MAX, u64::MAX), 0);
    }

    #[test]
    fn coalesce_deadline_at_the_exact_boundary_starts_a_fresh_window() {
        // Boundary point: `until == now` is already dispatchable, so the next
        // keystroke gets a whole budget instead of a zero-length window.
        let now = std::time::Instant::now();
        assert_eq!(
            coalesce_deadline(now, Some(now), 5),
            now + std::time::Duration::from_millis(5)
        );
    }

    #[test]
    fn coalesce_deadline_after_an_expired_window_starts_a_fresh_budget() {
        let now = std::time::Instant::now();
        let stale = now - std::time::Duration::from_millis(5);
        assert_eq!(
            coalesce_deadline(now, Some(stale), 5),
            now + std::time::Duration::from_millis(5)
        );
    }

    fn root_status(id: i64, offline: bool) -> ps_ipc::RootStatus {
        ps_ipc::RootStatus {
            id,
            path: format!("R:\\{id}"),
            enabled: true,
            needs_reconcile: false,
            indexed_files: 1,
            watcher_alive: true,
            permission_denied_skipped: 0,
            hash_reuses: 0,
            hash_computes: 0,
            offline,
            offline_since_ms: if offline { 4_000 } else { 0 },
        }
    }

    fn index_status(roots: Vec<ps_ipc::RootStatus>, paused: bool, pending: u64) -> IndexStatus {
        IndexStatus {
            roots,
            object_docs: 10,
            content_docs: 4,
            pending_changes: pending,
            paused,
            heavy_pending: 0,
            include_hidden: false,
            exclude_dirs: Vec::new(),
            index_mode: ps_ipc::IndexMode::Auto,
            object_generation: 1,
            content_generation: 1,
            l2: true,
            l2_clip: true,
            video_frames: true,
            video_asr_seconds: 600,
            concepts: true,
            on_battery: None,
            user_uninterruptible: None,
        }
    }

    #[test]
    fn empty_launcher_names_the_backend_restart_first() {
        let ctx = EmptyStateContext {
            backend_down: true,
            in_flight: true,
            offline_roots: 3,
            paused: true,
            warming: true,
        };
        assert_eq!(empty_state_text(ctx), "搜索后端正在重启，请稍候");
    }

    #[test]
    fn empty_launcher_reports_an_in_flight_search_before_diagnoses() {
        let ctx = EmptyStateContext {
            in_flight: true,
            offline_roots: 2,
            paused: true,
            warming: true,
            ..EmptyStateContext::default()
        };
        assert_eq!(empty_state_text(ctx), "正在搜索…");
    }

    #[test]
    fn empty_launcher_blames_an_offline_source_before_the_index() {
        let ctx = EmptyStateContext {
            offline_roots: 1,
            paused: true,
            warming: true,
            ..EmptyStateContext::default()
        };
        assert_eq!(empty_state_text(ctx), "来源当前不可用，结果可能不完整");
    }

    #[test]
    fn paused_index_reads_differently_from_a_warming_index() {
        let paused = empty_state_text(EmptyStateContext {
            paused: true,
            ..EmptyStateContext::default()
        });
        let warming = empty_state_text(EmptyStateContext {
            warming: true,
            ..EmptyStateContext::default()
        });
        assert_eq!(paused, "索引已暂停，结果可能不完整");
        assert_eq!(warming, "索引仍在完善，结果可能不完整");
        assert_ne!(paused, warming);
    }

    #[test]
    fn only_a_settled_online_query_may_say_no_match() {
        assert_eq!(
            empty_state_text(EmptyStateContext::default()),
            "没有匹配内容"
        );
    }

    #[test]
    fn missing_index_status_is_not_reported_as_warming() {
        let ctx = empty_state_context_for(false, false, None);
        assert_eq!(
            ctx,
            EmptyStateContext {
                backend_down: false,
                in_flight: false,
                ..EmptyStateContext::default()
            }
        );
        assert!(
            empty_state_context_for(true, true, None).backend_down,
            "a dead backend must stay the headline even with no status"
        );
    }

    #[test]
    fn offline_roots_are_counted_and_heavy_work_counts_as_warming() {
        let one_offline = index_status(vec![root_status(1, true), root_status(2, false)], false, 0);
        let ctx = empty_state_context_for(false, false, Some(&one_offline));
        assert_eq!(
            (ctx.offline_roots, ctx.warming, ctx.paused),
            (1, false, false)
        );

        let heavy = IndexStatus {
            heavy_pending: 7,
            ..one_offline.clone()
        };
        let ctx = empty_state_context_for(false, false, Some(&heavy));
        assert!(ctx.warming, "a full heavy queue means incomplete results");

        let paused_pending = index_status(vec![root_status(1, false)], true, 9);
        let ctx = empty_state_context_for(false, false, Some(&paused_pending));
        assert!(ctx.paused);
        assert!(
            !ctx.warming,
            "a paused index must not be reported as still warming"
        );

        let pending = index_status(vec![], false, 3);
        assert!(empty_state_context_for(false, false, Some(&pending)).warming);
    }

    use super::{
        Ordering, UI_HIDDEN_PASSES, UI_PASS_FRAMES, WAKE_BRIDGE_PINGS, frame_plan, frame_rows,
        frame_top, note_frame_lines, ui_hidden_passes, ui_pass_frames, wake_bridge_pings,
    };
    use super::{driver_labels, drv};

    #[test]
    fn harness_probes_see_every_tick_the_gui_makes() {
        // The scenarios read these counters inside the process; they are the
        // replacement for the frame slots that used to live in the window title,
        // so the accessors have to observe each tick.
        let frames = UI_PASS_FRAMES.fetch_add(1, Ordering::Relaxed);
        assert_eq!(ui_pass_frames(), frames + 1);
        let hidden = UI_HIDDEN_PASSES.fetch_add(1, Ordering::Relaxed);
        assert_eq!(ui_hidden_passes(), hidden + 1);
        let pings = WAKE_BRIDGE_PINGS.fetch_add(1, Ordering::Relaxed);
        assert_eq!(wake_bridge_pings(), pings + 1);
    }
    #[test]
    fn frame_line_probe_records_the_last_virtualized_frame() {
        // Scenario SC compares these across posted wheel messages, so a store
        // has to be visible to a reader on another thread immediately.
        note_frame_lines(7, 41, 128);
        assert_eq!(frame_rows(), 7);
        assert_eq!(frame_top(), 41);
        assert_eq!(frame_plan(), 128);
        note_frame_lines(0, 0, 0);
        assert_eq!((frame_rows(), frame_top(), frame_plan()), (0, 0, 0));
    }

    use super::note_latency_first;
    use super::rows_mark_armed;
    use super::{
        AtomicU64, LatencyMarks, clock_micros, latency_marks, latency_reset, note_latency,
    };
    use super::{LAT_DISPATCH, LAT_ROWS};

    #[test]
    fn clock_micros_never_runs_backwards() {
        // Both ends of a latency measurement read this one clock, so a backwards
        // read would surface as a negative stage and be silently dropped as
        // stale - the harness would then under-report instead of fail.
        let mut previous = clock_micros();
        for _ in 0..64 {
            let now = clock_micros();
            assert!(now >= previous, "clock went backwards: {previous} -> {now}");
            previous = now;
        }
    }

    #[test]
    fn note_latency_stamps_only_in_smoke_mode() {
        // The production path pays one branch and nothing else: no clock read,
        // no store (AGENTS.md section 33).
        let slot = AtomicU64::new(0);
        note_latency(&slot, false);
        assert_eq!(slot.load(Ordering::Relaxed), 0);
        note_latency(&slot, true);
        assert!(slot.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn note_latency_first_keeps_the_earliest_stamp_only() {
        // A stage that a later publish could overwrite stops being the moment the
        // harness waited for, and outside smoke mode nothing is written at all.
        let slot = AtomicU64::new(0);
        note_latency_first(&slot, false);
        assert_eq!(slot.load(Ordering::Relaxed), 0);
        note_latency_first(&slot, true);
        let first = slot.load(Ordering::Relaxed);
        assert!(first > 0);
        note_latency_first(&slot, true);
        assert_eq!(slot.load(Ordering::Relaxed), first);
    }

    #[test]
    fn latency_clock_round_trips_and_resets() {
        // The harness order is reset, anchor, dispatch, paint, read. A stage that
        // survived the reset would be read as part of this sample and reported as
        // an impossibly fast stage, so reset has to clear all four.
        latency_reset(0);
        assert_eq!(
            latency_marks(),
            LatencyMarks {
                key_input: 0,
                dispatch: 0,
                first_frame: 0,
                rows: 0,
                title: 0,
            }
        );
        note_latency(&LAT_DISPATCH, true);
        note_latency(&LAT_ROWS, true);
        let marks = latency_marks();
        assert!(marks.dispatch > 0);
        assert!(marks.rows >= marks.dispatch);
        // Untouched stages stay zero: zero is the "not reached" sentinel the
        // harness turns into None rather than a millisecond figure.
        assert_eq!((marks.first_frame, marks.title), (0, 0));
        latency_reset(0);
        assert_eq!(
            latency_marks(),
            LatencyMarks {
                key_input: 0,
                dispatch: 0,
                first_frame: 0,
                rows: 0,
                title: 0,
            }
        );
    }

    #[test]
    fn rows_mark_needs_an_open_clock_and_rows_on_screen() {
        // The four cheap gates first: outside smoke mode nothing is written, an
        // empty answer is not a batch, and a closed clock or an undispatched
        // query cannot own a stage.
        assert!(!rows_mark_armed(false, 7, true, 9, 7, 0));
        assert!(!rows_mark_armed(true, 7, false, 9, 7, 0));
        assert!(!rows_mark_armed(true, 7, true, 0, 7, 0));
        assert!(!rows_mark_armed(true, 7, true, 9, 0, 0));
        assert!(rows_mark_armed(true, 7, true, 9, 7, 0));
    }

    #[test]
    fn rows_mark_refuses_a_generation_that_is_not_the_one_on_screen() {
        // A batch from an older generation is dropped by contract (doc 9.4), but
        // the fused repaint of a *prefix* still belongs to the prefix: it must not
        // claim the settled query's stage, so the shown generation has to equal the
        // published one.
        assert!(!rows_mark_armed(true, 6, true, 9, 7, 0));
        assert!(rows_mark_armed(true, 7, true, 9, 7, 0));
    }

    #[test]
    fn rows_mark_refuses_a_generation_the_harness_already_saw_answered() {
        // This is the exact contamination #19 found: the clock is armed after the
        // prefix has answered (tracked == prefix generation), and the prefix's
        // second painted pass lands behind the arm. Only a strictly newer dispatch
        // may claim the stage, otherwise the batch stage reports a keystroke that
        // has not even been dispatched yet.
        assert!(!rows_mark_armed(true, 7, true, 9, 7, 7));
        assert!(!rows_mark_armed(true, 7, true, 9, 7, 8));
        assert!(rows_mark_armed(true, 8, true, 9, 8, 7));
    }

    #[test]
    fn no_driver_bits_decodes_to_no_labels() {
        assert!(driver_labels(0).is_empty());
    }

    #[test]
    fn every_driver_bit_has_its_own_label_and_bits_are_distinct() {
        let bits = [
            drv::DUP_DUE,
            drv::DUP_TIMER,
            drv::SHELL_BUSY,
            drv::VERBS_PENDING,
            drv::PICKER_BUSY,
            drv::QUERY_IN_FLIGHT,
            drv::THUMBS_BUSY,
            drv::BACKEND_DOWN,
            drv::REVEAL,
        ];
        let mut seen: Vec<&str> = Vec::new();
        for bit in bits {
            assert_eq!(bit.count_ones(), 1, "a driver bit must be a single bit");
            let labels = driver_labels(bit);
            assert_eq!(labels.len(), 1, "each bit needs exactly one label");
            assert!(!labels[0].is_empty(), "labels cannot be empty");
            assert!(
                !seen.contains(&labels[0]),
                "label {} collides with another driver",
                labels[0]
            );
            seen.push(labels[0]);
            assert_eq!(drv::ALL & bit, bit, "ALL must cover every driver bit");
        }
        assert_eq!(seen.len(), 9);
    }

    #[test]
    fn combined_bits_decode_in_bit_order() {
        let combined = drv::DUP_DUE | drv::THUMBS_BUSY | drv::BACKEND_DOWN;
        assert_eq!(
            driver_labels(combined),
            vec!["dup-due", "thumbs", "reconnect"]
        );
    }

    #[test]
    fn unknown_bits_collapse_to_one_question_mark() {
        // A mask that was never filled in must not read as "no driver".
        assert_eq!(driver_labels(!drv::ALL), vec!["?"]);
        assert_eq!(
            driver_labels(drv::THUMBS_BUSY | (1 << 30)),
            vec!["thumbs", "?"]
        );
    }

    #[test]
    fn version_key_normalizes_version_suffixes() {
        assert_eq!(version_key("年度报告最终版.docx"), "年度报告");
        assert_eq!(version_key("年度报告 v2.docx"), "年度报告");
        assert_eq!(version_key("年度报告(1).docx"), "年度报告");
        assert_eq!(version_key("年度报告(2).docx"), "年度报告");
        assert_eq!(version_key("old v12.txt"), "old");
        assert_eq!(version_key("report_final.pdf"), "report");
        assert_eq!(version_key("report - 2024.docx"), "report");
        // Different extensions share one stem => same key.
        assert_eq!(version_key("report.pdf"), version_key("report.docx"));
        // Unrelated names never fuse.
        assert_ne!(version_key("年度报告.docx"), version_key("月报.docx"));
        // Case-insensitive (Windows convention, doc §26).
        assert_eq!(version_key("REPORT V2.DOCX"), version_key("report.docx"));
        // Empty / extension-less inputs stay stable.
        assert_eq!(version_key(""), "");
        assert_eq!(version_key("plain"), "plain");
    }

    #[test]
    fn version_rows_finds_same_dir_same_source_and_format_variants() {
        fn hit(id: u64, path: &str) -> ps_ipc::SearchHit {
            ps_ipc::SearchHit {
                object_id: id,
                path: path.into(),
                name: std::path::Path::new(path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                ..ps_ipc::SearchHit::default()
            }
        }
        let hits = vec![
            hit(1, "D:/docs/年度报告最终版.docx"),
            hit(2, "D:/docs/年度报告 v2.docx"),
            hit(3, "D:/docs/年度报告.pdf"),
            hit(4, "D:/docs/其他文件.docx"),
            hit(5, "D:/elsewhere/年度报告最终版.docx"),
            hit(6, "D:/docs/年度报告.docx"),
        ];
        let rows = version_rows(&hits, "D:/docs/年度报告最终版.docx", 1, 10);
        let ids: Vec<u64> = rows.iter().map(|r| r.object_id).collect();
        // Base name (6) is the canonical/primary version; v2 (2) and pdf (3)
        // are related versions. id 4 unrelated; id 5 other dir.
        assert_eq!(ids, vec![6, 2, 3]);
        assert_eq!(rows[0].label, "同源");
        assert!(rows[0].canonical);
        assert_eq!(
            rows.iter()
                .find(|r| r.object_id == 2)
                .map(|r| r.label.as_str()),
            Some("相关版本")
        );
        assert_eq!(
            rows.iter()
                .find(|r| r.object_id == 3)
                .map(|r| r.label.as_str()),
            Some("格式版本")
        );
        assert_eq!(rows.iter().filter(|r| r.canonical).count(), 1);
        // Selecting the base row marks it canonical; the versioned rows are related.
        let versioned = version_rows(&hits, "D:/docs/年度报告.docx", 6, 10);
        assert_eq!(versioned.iter().filter(|r| !r.canonical).count(), 3);
        // The selected row itself never appears in its own version list.
        assert!(!versioned.iter().any(|r| r.object_id == 6));
        // Selected row itself is excluded; bounded.
        let bounded = version_rows(&hits, "D:/docs/年度报告最终版.docx", 1, 1);
        assert_eq!(bounded.len(), 1);
    }

    #[test]
    fn format_time_distance_labels_by_magnitude() {
        let center = 1_600_000_000_000_i64;
        assert_eq!(format_time_distance(center + 90_000, center), "1 分钟");
        assert_eq!(format_time_distance(center + 3_600_000, center), "1 小时");
        assert_eq!(format_time_distance(center - 86_400_000, center), "1 天");
        assert_eq!(format_time_distance(center, center), "1 分钟"); // 0 delta maps to the smallest bucket.
    }

    #[test]
    fn combo_popup_option_clicks_after_layout_settle() {
        let ctx = egui::Context::default();
        let mut selected = 0_usize;
        let combo_rect = std::cell::RefCell::new(None::<egui::Rect>);
        let option_rect = std::cell::RefCell::new(None::<egui::Rect>);
        let mut run = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 300.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |root| {
                let response = egui::ComboBox::from_id_salt("synthetic-combo")
                    .selected_text(selected.to_string())
                    .show_ui(root, |ui| {
                        for index in 0..5 {
                            let option = ui.selectable_label(selected == index, index.to_string());
                            if index == 3 {
                                *option_rect.borrow_mut() = Some(option.rect);
                            }
                            if option.clicked() {
                                selected = index;
                            }
                        }
                    });
                *combo_rect.borrow_mut() = Some(response.response.rect);
            });
            output.textures_delta.clear();
        };
        run(Vec::new());
        let combo = combo_rect
            .borrow()
            .expect("first pass renders combo")
            .center();
        run(vec![
            egui::Event::PointerMoved(combo),
            egui::Event::PointerButton {
                pos: combo,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        run(vec![egui::Event::PointerButton {
            pos: combo,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        run(Vec::new());
        let option = option_rect
            .borrow()
            .expect("popup renders options")
            .center();
        run(vec![
            egui::Event::PointerMoved(option),
            egui::Event::PointerButton {
                pos: option,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        run(vec![egui::Event::PointerButton {
            pos: option,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(selected, 3);
    }
}
