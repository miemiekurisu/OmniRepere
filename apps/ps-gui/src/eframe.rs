//! GPU-free eframe-compatible host (authority doc v1.3 §4.1).
//!
//! ps-gui used to run on `eframe`/wgpu. The v1.3 spec mandates a CPU-only
//! front end: this process must never create a GPU context/device/surface.
//! This module is a minimal, local `eframe`-shaped compatibility layer over:
//!
//! - `winit` for the event loop, windows and OS input;
//! - `egui-winit` to translate winit input into `egui::RawInput` and to apply
//!   egui viewport commands to real windows;
//! - `egui` itself for layout/widgets/tessellation;
//! - `crate::raster` plus presenter
//!
//! Only the eframe surface ps-gui actually uses is provided: `egui` re-export,
//! `NativeOptions{viewport}`, `Frame`, `App` (logic/ui/raw_input_hook/on_exit),
//! `CreationContext` and `run_native`. The event loop replicates eframe
//! 0.36.1's `run.rs` semantics, including the OMNIREPERE fork's hidden-window
//! repaint throttle (20 ms leaky bucket) that FRAMEWORK_NOTES.md #14 relies on.

pub use egui;

use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(not(windows))]
use std::num::NonZeroU32;
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use raw_window_handle::{DisplayHandle, HasDisplayHandle, RawDisplayHandle};
use raw_window_handle::{HandleError, HasWindowHandle, WindowHandle};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

use egui::{
    Context, ImmediateViewport, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId,
    ViewportIdPair,
};
use egui_winit::ActionRequested;
use egui_winit::State as EguiWinitState;

use crate::raster::{
    DamagePlan, DamageSnapshot, FrameBuffer, TextureStore, damage_plan, pixel_bounds,
};
#[cfg(windows)]
use windows_sys::Win32::Foundation::RECT;

/// Hard cap for egui's max texture side, matching the rasterizer's own cap.
const MAX_TEXTURE_SIDE: usize = 16_384;

/// Opt-in diagnostics for the GPU-free render path (`PS_GUI_TRACE=1`).
///
/// The CPU stack has several silent early-return gates (hidden window, zero
/// size, missing surface, logic-only pass). "Window is black" is ambiguous
/// between "nothing was painted" and "nothing was presented", so every pass /
/// present decision is traceable without a debugger or a GPU overlay.
fn trace_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("PS_GUI_TRACE").is_ok_and(|value| value == "1"))
}

macro_rules! trace {
    ($($arg:tt)*) => {
        if trace_enabled() {
            eprintln!($($arg)*);
        }
    };
}

/// Error returned by [`run_native`] and friends.
#[derive(Debug)]
pub struct Error {
    message: String,
}

impl Error {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<winit::error::OsError> for Error {
    fn from(e: winit::error::OsError) -> Self {
        Self::new(format!("os error: {e}"))
    }
}

impl From<winit::error::EventLoopError> for Error {
    fn from(e: winit::error::EventLoopError) -> Self {
        Self::new(format!("event loop error: {e}"))
    }
}

#[cfg(not(windows))]
impl From<softbuffer::SoftBufferError> for Error {
    fn from(e: softbuffer::SoftBufferError) -> Self {
        Self::new(format!("softbuffer error: {e}"))
    }
}

/// Convenience alias mirroring `eframe::Result`.
pub type Result<T = (), E = Error> = std::result::Result<T, E>;

type DynError = Box<dyn std::error::Error + Send + Sync>;

/// How the app is created. Mirrors `eframe::AppCreator`.
pub type AppCreator<'app> =
    Box<dyn 'app + FnOnce(&CreationContext) -> Result<Box<dyn 'app + App>, DynError>>;

/// Options controlling the root native window.
///
/// ps-gui only ever sets `viewport`; the rest of `eframe::NativeOptions` is
/// deliberately not modelled (no persistence, no renderer choice).
#[derive(Default)]
pub struct NativeOptions {
    /// Window attributes for the root viewport.
    pub viewport: ViewportBuilder,
}

/// Opaque frame handle handed to [`App::logic`] / [`App::ui`].
///
/// ps-gui does not inspect it; it exists to keep the eframe-shaped signature.
#[derive(Default)]
pub struct Frame;

/// Data passed to the [`AppCreator`].
pub struct CreationContext {
    /// The egui context (fonts, visuals, input can be primed here).
    pub egui_ctx: Context,
    /// The root OS window.
    window: Arc<Window>,
}

impl HasWindowHandle for CreationContext {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.window.window_handle()
    }
}

/// The application object; mirrors the eframe `App` trait surface ps-gui uses.
pub trait App {
    /// Called once per pass, including hidden passes (`run_logic`), before `ui`.
    fn logic(&mut self, ctx: &Context, frame: &mut Frame) {
        _ = (ctx, frame);
    }

    /// Called once per painted frame with the root viewport's `Ui`.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame);

    /// Called once on shutdown.
    fn on_exit(&mut self) {}

    /// Hook to manipulate/filter raw input before egui processes it.
    fn raw_input_hook(&mut self, _ctx: &Context, _raw_input: &mut egui::RawInput) {}

    /// Background clear color (sRGB gamma space, straight alpha). The window
    /// is opaque, so the alpha is forced to 255 at present time.
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        // The softbuffer window is opaque, so a pixel the app never paints is a
        // visible void: it must be the panel the app paints on, never a fixed
        // translucent placeholder (that made the whole launcher read as black).
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    /// Per-viewport clear color. Auxiliary windows may have a different
    /// opaque surface from the launcher's full-width search field.
    fn clear_color_for_viewport(
        &self,
        viewport_id: ViewportId,
        visuals: &egui::Visuals,
    ) -> [f32; 4] {
        _ = viewport_id;
        self.clear_color(visuals)
    }
}

/// Runs the app to completion on the calling thread.
pub fn run_native<'app>(
    _app_name: &str,
    native_options: NativeOptions,
    app_creator: AppCreator<'app>,
) -> Result<()> {
    let mut event_loop = EventLoop::<UserEvent>::with_user_event().build()?;
    #[cfg(windows)]
    event_loop.listen_device_events(winit::event_loop::DeviceEvents::Never);
    let proxy = event_loop.create_proxy();

    let host = HostApp::new(native_options, app_creator, proxy);
    let mut wrapper = Wrapper::new(host);

    use winit::platform::run_on_demand::EventLoopExtRunOnDemand as _;
    event_loop.run_app_on_demand(&mut wrapper)?;

    wrapper.into_result()
}

/// Provides the thread-local winit loop to synchronous egui callbacks.
///
/// This mirrors eframe's `event_loop_context`: the loop cannot be captured in a
/// `'static` renderer callback, but every immediate-viewport UI call happens on
/// this same thread while the loop borrow is alive.
mod event_loop_context {
    use std::cell::Cell;
    use winit::event_loop::ActiveEventLoop;

    thread_local! {
        static CURRENT: Cell<Option<*const ActiveEventLoop>> = const { Cell::new(None) };
    }

    pub fn with_event_loop_context<R>(event_loop: &ActiveEventLoop, run: impl FnOnce() -> R) -> R {
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                CURRENT.with(Cell::take);
            }
        }

        CURRENT.with(|current| {
            assert!(current.get().is_none(), "event loop context re-entered");
            current.set(Some(std::ptr::from_ref(event_loop)));
        });
        let _guard = Guard;
        run()
    }

    #[expect(unsafe_code)]
    pub fn with_current_event_loop<R>(run: impl FnOnce(&ActiveEventLoop) -> R) -> Option<R> {
        CURRENT.with(|current| {
            let pointer = current.get()?;
            // SAFETY: the pointer is valid for the whole guarded application
            // callback; the guard clears it before the loop borrow can end.
            Some(run(unsafe { &*pointer }))
        })
    }
}

// ---------------------------------------------------------------------------
// Internal machinery
// ---------------------------------------------------------------------------

/// Custom event used to wake the winit event loop from any thread.
#[derive(Debug)]
enum UserEvent {
    RequestRepaint {
        viewport_id: ViewportId,
        when: Instant,
        cumulative_pass_nr: u64,
    },
}

#[cfg(not(windows))]
/// Owns a raw display handle for softbuffer.
///
/// softbuffer's `Context<D>` stores `D` itself; winit only hands out
/// `&ActiveEventLoop` (not owned/cloneable), so we snapshot the raw handle.
/// On Windows winit's display handle carries a null HDC and softbuffer's
/// Win32 backend never reads it after construction; keeping the raw handle
/// owned is both sufficient and lifetime-free.
struct DisplayOwner {
    raw: RawDisplayHandle,
}

#[cfg(not(windows))]
impl HasDisplayHandle for DisplayOwner {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        // SAFETY: the raw handle is owned by `self` and stays valid for the
        // returned borrow; on Windows it is a null HDC that softbuffer ignores.
        unsafe { Ok(DisplayHandle::borrow_raw(self.raw)) }
    }
}

/// Platform presentation context, created once from the event loop's display
/// handle.
///
/// softbuffer needs one to build per-window surfaces; GDI needs nothing of the
/// sort, so on Windows the type carries no fields at all. Keeping it a struct
/// on both platforms is what lets Running hold it without a single #[cfg].
struct DisplayContext {
    #[cfg(not(windows))]
    soft: softbuffer::Context<DisplayOwner>,
}

impl DisplayContext {
    /// Snapshot the event loop's display handle and build softbuffer's context.
    #[cfg(not(windows))]
    fn new(event_loop: &ActiveEventLoop) -> Result<Self> {
        use raw_window_handle::HasDisplayHandle;

        let raw = event_loop
            .display_handle()
            .map(|handle| handle.as_raw())
            .map_err(|err| Error::new(format!("display handle unavailable: {err}")))?;
        Ok(Self {
            soft: softbuffer::Context::new(DisplayOwner { raw })?,
        })
    }

    /// There is no display object to own when presenting through a window DC,
    /// so on Windows there is nothing to look up.
    #[cfg(windows)]
    fn new(_event_loop: &ActiveEventLoop) -> Result<Self> {
        Ok(Self {})
    }
}

/// One window's presentation target.
///
/// Off Windows this is softbuffer's surface. On Windows it is the HWND, and the
/// pixels live in crate::painter's per-window DIB: softbuffer's own present
/// BitBlts only its surface rectangle and then validates the whole client area,
/// which is exactly how a client area that grew after the frame was rasterized
/// ends up shown as a black band (FRAMEWORK_NOTES.md #26).
struct Presenter {
    #[cfg(not(windows))]
    surface: softbuffer::Surface<DisplayOwner, Arc<Window>>,
    #[cfg(windows)]
    hwnd: isize,
}

impl Presenter {
    /// Prepare window for presentation, subclassing its window procedure on
    /// Windows so freshly exposed client pixels are always repainted by us.
    #[cfg(windows)]
    fn new(window: &Arc<Window>, _display: &DisplayContext) -> Option<Self> {
        let hwnd = hwnd_of(window)?;
        crate::painter::install(hwnd);
        if trace_enabled() {
            eprintln!(
                "ps-gui trace: presenter new hwnd={hwnd:#x} id={:?} \
                 backtrace={:?}",
                window.id(),
                std::backtrace::Backtrace::force_capture()
            );
        }
        Some(Self { hwnd })
    }

    /// Create softbuffer's surface for window.
    #[cfg(not(windows))]
    fn new(window: &Arc<Window>, display: &DisplayContext) -> Option<Self> {
        let surface = softbuffer::Surface::new(&display.soft, Arc::clone(window))
            .inspect_err(|err| {
                eprintln!("ps-gui: softbuffer surface creation failed: {err}");
            })
            .ok()?;
        Some(Self { surface })
    }
}

/// What one egui pass asked the integration to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventResult {
    Wait,
    /// Repaint synchronously inside the current event handler (Windows resize).
    RepaintNow(WindowId),
    /// Queue a repaint for the next redraw cycle.
    RepaintNext(WindowId),
    /// Repaint no earlier than the given instant.
    RepaintAt(WindowId, Instant),
    /// The root window asked to close; run shutdown (windows dropped) and
    /// then wait for `Destroyed` to produce [`EventResult::Exit`].
    CloseRequested,
    /// Exit the event loop.
    Exit,
}

/// One native OS window (an egui "viewport").
struct Viewport {
    ids: ViewportIdPair,
    class: ViewportClass,
    builder: ViewportBuilder,
    deferred_commands: Vec<ViewportCommand>,
    info: egui::ViewportInfo,
    actions_requested: Vec<ActionRequested>,
    viewport_ui_cb: Option<Arc<egui::DeferredViewportUiCallback>>,
    window: Option<Arc<Window>>,
    egui_winit: Option<EguiWinitState>,
    ui_context: Option<Context>,
    presenter: Option<Presenter>,
    /// Cached CPU framebuffer; reallocated only when the window size changes.
    frame: Option<FrameBuffer>,
    /// Stable input identity for the cached framebuffer. This enables damage
    /// rectangles while forcing a full repaint whenever any raster input,
    /// texture delta or clear colour changes.
    paint_state: Option<PaintState>,
    /// Physical size of the surface the last present covered, with the clear
    /// colour it used, so a client area that grew afterwards can be padded
    /// with the panel colour instead of showing softbuffer's black DIB.
    ///
    /// Windows does not need this: crate::painter sizes its own surface to the
    /// client rectangle and repaints it from the window procedure.
    #[cfg(not(windows))]
    presented: Option<(u32, u32)>,
    #[cfg(not(windows))]
    clear: egui::Color32,
}

/// The previous frame's primitive identity and background colour.
struct PaintState {
    snapshot: DamageSnapshot,
    clear: egui::Color32,
}

impl Viewport {
    fn new(
        ids: ViewportIdPair,
        class: ViewportClass,
        builder: ViewportBuilder,
        viewport_ui_cb: Option<Arc<egui::DeferredViewportUiCallback>>,
    ) -> Self {
        Self {
            ids,
            class,
            builder,
            deferred_commands: Vec::new(),
            info: egui::ViewportInfo::default(),
            actions_requested: Vec::new(),
            viewport_ui_cb,
            window: None,
            egui_winit: None,
            ui_context: None,
            presenter: None,
            frame: None,
            paint_state: None,
            #[cfg(not(windows))]
            presented: None,
            #[cfg(not(windows))]
            clear: egui::Color32::BLACK,
        }
    }

    /// Apply viewport commands now, or defer them until the window exists.
    fn process_commands(&mut self, egui_ctx: &Context, mut commands: Vec<ViewportCommand>) {
        self.deferred_commands.append(&mut commands);
        if let Some(window) = self.window.as_ref() {
            let mut remaining = Vec::with_capacity(self.deferred_commands.len());
            for command in std::mem::take(&mut self.deferred_commands) {
                trace!("viewport command: {command:?}");
                match command {
                    // egui-winit treats this position as logical points and
                    // multiplies it by the current window's DPI. Global virtual
                    // desktop coordinates have no such per-monitor origin, so
                    // launcher placement sends physical pixels and must bypass
                    // that conversion. All other commands keep egui-winit's
                    // normal semantics.
                    ViewportCommand::OuterPosition(pos) => {
                        if pos.x.is_finite() && pos.y.is_finite() {
                            let position =
                                PhysicalPosition::new(pos.x.round() as i32, pos.y.round() as i32);
                            trace!("viewport position: input={pos:?} os={position:?}");
                            window.set_outer_position(position);
                        }
                    }
                    command => remaining.push(command),
                }
            }
            egui_winit::process_viewport_commands(
                egui_ctx,
                &mut self.info,
                remaining,
                window,
                &mut self.actions_requested,
            );
        }
    }

    /// Create the OS window (and its presenter) if missing.
    fn initialize_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        egui_ctx: &Context,
        windows_id: &mut HashMap<WindowId, ViewportId>,
        display: &DisplayContext,
    ) {
        if self.window.is_some() {
            return;
        }
        // egui-winit treats `ViewportBuilder::position` as logical points and
        // multiplies it by the initial monitor's scale factor. Our positions are
        // global virtual-desktop pixels, so the builder must not carry them into
        // `create_window`; otherwise mixed-DPI monitors place the window before
        // its first paint/input pass sees the intended monitor.
        let mut builder = self.builder.clone();
        let initial_position = builder.position.take();
        if self.class == ViewportClass::Immediate && self.ui_context.is_none() {
            self.ui_context = Some(create_immediate_context(egui_ctx, self.ids.this));
        }
        let viewport_egui_ctx = self.ui_context.as_ref().unwrap_or(egui_ctx);
        let window = match egui_winit::create_window(egui_ctx, event_loop, &builder) {
            Ok(window) => window,
            Err(err) => {
                eprintln!(
                    "ps-gui: failed to create window for viewport {:?}: {err}",
                    self.ids.this
                );
                return;
            }
        };
        windows_id.insert(window.id(), self.ids.this);
        let window = Arc::new(window);
        if let Some(position) = initial_position
            && position.x.is_finite()
            && position.y.is_finite()
        {
            window.set_outer_position(PhysicalPosition::new(
                position.x.round() as i32,
                position.y.round() as i32,
            ));
        }

        let presenter = Presenter::new(&window, display);

        self.egui_winit = Some(EguiWinitState::new(
            viewport_egui_ctx.clone(),
            self.ids.this,
            event_loop,
            Some(window.scale_factor() as f32),
            event_loop.system_theme(),
            Some(MAX_TEXTURE_SIDE),
        ));
        egui_winit::update_viewport_info(&mut self.info, viewport_egui_ctx, &window, true);
        self.window = Some(window);
        self.presenter = presenter;
    }
}

/// Per-app integration state (the CPU counterpart of eframe's EpiIntegration).
struct Integration {
    egui_ctx: Context,
    frame: Frame,
    close: bool,
    is_first_frame: bool,
    pending_raw_input: egui::RawInput,
    beginning: Instant,
}

impl Integration {
    fn new(egui_ctx: Context) -> Self {
        Self {
            egui_ctx,
            frame: Frame,
            close: false,
            is_first_frame: true,
            pending_raw_input: egui::RawInput::default(),
            beginning: Instant::now(),
        }
    }

    fn should_close(&self) -> bool {
        self.close
    }

    fn initial_hidden_pending(&self) -> bool {
        self.is_first_frame
    }

    /// Prepend input that a previous hidden pass could not deliver, set the
    /// time and let the app hook inspect/filter it.
    fn prepare_raw_input(
        &mut self,
        app: &mut dyn App,
        new_input: egui::RawInput,
    ) -> egui::RawInput {
        let mut raw_input = std::mem::take(&mut self.pending_raw_input);
        raw_input.append(new_input);
        raw_input.time = Some(self.beginning.elapsed().as_secs_f64());
        app.raw_input_hook(&self.egui_ctx, &mut raw_input);
        raw_input
    }

    /// Run the full pass (`App::logic` + `App::ui` for the root viewport, the
    /// deferred callback for a child viewport).
    fn update(
        &mut self,
        app: &mut dyn App,
        viewport_ui_cb: Option<&egui::DeferredViewportUiCallback>,
        raw_input: egui::RawInput,
    ) -> egui::FullOutput {
        let raw_input = self.prepare_raw_input(app, raw_input);
        let close_requested = raw_input.viewport().close_requested();
        let is_root_viewport = viewport_ui_cb.is_none();

        let full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            if let Some(viewport_ui_cb) = viewport_ui_cb {
                viewport_ui_cb(ui);
            } else {
                app.logic(ui.ctx(), &mut self.frame);
                app.ui(ui, &mut self.frame);
            }
        });

        if is_root_viewport && close_requested {
            let canceled = full_output.viewport_output[&ViewportId::ROOT]
                .commands
                .contains(&ViewportCommand::CancelClose);
            self.handle_close_request(canceled);
        }
        full_output
    }

    /// Run only `App::logic` while the window is hidden (no egui pass runs,
    /// so no widget state is disturbed).
    fn update_logic_only(
        &mut self,
        app: &mut dyn App,
        raw_input: egui::RawInput,
    ) -> egui::LogicOutput {
        let raw_input = self.prepare_raw_input(app, raw_input);
        let close_requested = raw_input.viewport().close_requested();

        let logic_output = self.egui_ctx.run_logic(&raw_input, |ctx| {
            app.logic(ctx, &mut self.frame);
        });

        // No pass consumed the input, so save it for the next one:
        self.pending_raw_input = raw_input;

        if close_requested {
            let canceled = logic_output
                .viewport_commands
                .get(&ViewportId::ROOT)
                .is_some_and(|commands| commands.contains(&ViewportCommand::CancelClose));
            self.handle_close_request(canceled);
        }
        logic_output
    }

    fn handle_close_request(&mut self, canceled: bool) {
        if canceled {
            eprintln!("ps-gui: closing of root viewport canceled");
        } else {
            eprintln!("ps-gui: closing root viewport");
            self.close = true;
        }
    }

    fn on_window_event(
        &mut self,
        window: &Window,
        egui_winit: &mut EguiWinitState,
        event: &WindowEvent,
    ) -> egui_winit::EventResponse {
        egui_winit.on_window_event(window, event)
    }

    /// Show the window after the first frame has been painted (white-flash fix).
    fn post_rendering(&mut self, window: &Window) {
        let diagnostic_hidden = std::env::var_os("PS_GUI_DIAGNOSTIC_HIDDEN").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        if std::mem::take(&mut self.is_first_frame) && !diagnostic_hidden {
            window.set_visible(true);
        }
    }
}

/// True for a window that is hidden or minimized; such windows get no
/// `RedrawRequested` on Windows and must be painted directly.
fn is_invisible_or_minimized(window: &Window) -> bool {
    window.is_visible() == Some(false) || window.is_minimized() == Some(true)
}

/// After painting a hidden/minimized window, nap briefly so the throttled
/// direct-paint path cannot spin (matches eframe's winit_integration).
fn sleep_if_invisible_or_minimized(window: Option<&Window>) {
    if window.is_some_and(is_invisible_or_minimized) {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The `HWND` behind a winit window, as the integer key the painter registry
/// uses. `None` when the window is not a Win32 window or has no handle any more
/// (windows-sys models `HWND` as a bare `*mut c_void`).
#[cfg(windows)]
fn hwnd_of(window: &Window) -> Option<isize> {
    let handle = window.window_handle().ok()?;
    let raw_window_handle::RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    let hwnd = win32.hwnd.get() as *mut core::ffi::c_void;
    if hwnd.is_null() {
        return None;
    }
    Some(hwnd as isize)
}

/// Applies the app-owned launcher size to winit's synchronous DPI handoff.
///
/// Winit 0.30 recomputes the destination client size from the source logical
/// size when Windows sends `WM_DPICHANGED`, while the launcher's own Win32
/// resize authority can settle at a slightly different physical height. This
/// race leaves stale paint padding on mixed-DPI monitors. Feeding the exact
/// requested physical size back through `InnerSizeWriter` makes the OS
/// suggested window rect and winit's eventual `Resized` event agree.
#[cfg(windows)]
fn settle_launcher_scale_event(event: &WindowEvent) {
    let WindowEvent::ScaleFactorChanged {
        scale_factor,
        inner_size_writer,
    } = event
    else {
        return;
    };
    if let Some((width, height)) = crate::winapi::launcher_physical_size_for_scale(*scale_factor) {
        if trace_enabled() {
            eprintln!(
                "geometry trace: dpi event scale={scale_factor:.4} requested={width}x{height}"
            );
        }
        let mut inner_size_writer = inner_size_writer.clone();
        let _ = inner_size_writer.request_inner_size(winit::dpi::PhysicalSize::new(width, height));
    }
}

/// The window client area in physical pixels, or `None` when it cannot be
/// determined (non-Windows, destroyed window, zero-size).
///
/// `Window::inner_size()` alone is not a safe surface size: winit caches it,
/// so that cache lags an OS-driven resize and runs ahead of a resize the app
/// requested itself. `paint()` combines the two.
#[cfg(windows)]
fn client_pixels(window: &Window) -> Option<(u32, u32)> {
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;

    let hwnd = hwnd_of(window)? as HWND;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `hwnd` comes from a live winit window, so it is a valid `HWND` for
    // the duration of this call, and `rect` is a writable `RECT` that outlives
    // the call. `GetClientRect` only writes through the pointer.
    let ok = unsafe { GetClientRect(hwnd, &mut rect) };
    if ok == 0 {
        return None;
    }
    let width = rect
        .right
        .checked_sub(rect.left)
        .and_then(|px| u32::try_from(px).ok());
    let height = rect
        .bottom
        .checked_sub(rect.top)
        .and_then(|px| u32::try_from(px).ok());
    Some((width?, height?))
}

/// No client-rectangle query exists off Windows; `Window::inner_size()` is the
/// only source there and the software backends do not validate undamaged
/// pixels the way the Win32 backend does.
#[cfg(not(windows))]
fn client_pixels(_window: &Window) -> Option<(u32, u32)> {
    None
}

/// Replace egui-winit's cached window size with the live Win32 client size.
///
/// Mixed-DPI monitors can leave `Window::inner_size()` stale while the launcher
/// is shown on another monitor. egui then lays out the old width while GDI
/// presents the real width, producing an unpainted right-hand band.
#[cfg(windows)]
fn normalize_screen_rect(window: &Window, egui_ctx: &Context, raw_input: &mut egui::RawInput) {
    let Some((width, height)) = client_pixels(window) else {
        return;
    };
    let live_scale = hwnd_of(window).and_then(crate::winapi::window_scale);
    let pixels_per_point = match live_scale {
        Some(live_scale) if live_scale.is_finite() && live_scale > 0.0 => {
            let native = if let Some(viewport) = raw_input.viewports.get_mut(&raw_input.viewport_id)
            {
                viewport.native_pixels_per_point = Some(live_scale);
                live_scale
            } else {
                egui_winit::pixels_per_point(egui_ctx, window).max(0.1)
            };
            egui_ctx.zoom_factor() * native
        }
        _ => egui_winit::pixels_per_point(egui_ctx, window).max(0.1),
    };
    raw_input.screen_rect = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(
            width as f32 / pixels_per_point,
            height as f32 / pixels_per_point,
        ),
    ));
}

/// The live Win32 cursor translated into this window's client pixels.
///
/// Winit's `CursorMoved` can be stale after mixed-DPI repositioning because
/// Windows does not re-post `WM_MOUSEMOVE` for a stationary cursor. Reading
/// the cursor at click time gives egui the same physical coordinate space the
/// user is aiming in.
#[cfg(windows)]
fn cursor_position_in_window(window: &Window) -> Option<PhysicalPosition<f64>> {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos};

    let hwnd = hwnd_of(window)? as HWND;
    let mut cursor = POINT { x: 0, y: 0 };
    // SAFETY: `hwnd` is a live winit window and `cursor` is a writable `POINT`.
    if unsafe { GetCursorPos(&mut cursor) } == 0 {
        return None;
    }
    // SAFETY: `hwnd` remains live for this synchronous conversion.
    if unsafe { ScreenToClient(hwnd, &mut cursor) } == 0 {
        return None;
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `hwnd` is a live winit window and `rect` is a writable `RECT`.
    if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    if cursor.x < rect.left
        || cursor.x >= rect.right
        || cursor.y < rect.top
        || cursor.y >= rect.bottom
    {
        return None;
    }
    Some(PhysicalPosition::new(
        f64::from(cursor.x),
        f64::from(cursor.y),
    ))
}

/// Rewrites a `CursorMoved` event into the coordinate space egui-winit expects.
///
/// egui-winit divides client pixels by `window.scale_factor()`. That winit
/// cache can lag `GetDpiForWindow` on a mixed-DPI monitor transition, so the
/// same physical mouse point is interpreted at the wrong scale. Scaling the
/// physical input by the ratio of the two scales makes the final logical point
/// agree with the authoritative Win32 scale used for layout.
#[cfg(windows)]
fn cursor_event_for_egui_winit(window: &Window, event: &WindowEvent) -> Option<WindowEvent> {
    let WindowEvent::CursorMoved {
        device_id,
        position,
        ..
    } = event
    else {
        return None;
    };
    let hwnd = hwnd_of(window)?;
    let live_scale = crate::winapi::window_scale(hwnd)?;
    let winit_scale = window.scale_factor();
    if !live_scale.is_finite()
        || live_scale <= 0.0
        || !winit_scale.is_finite()
        || winit_scale <= 0.0
        || (live_scale - winit_scale as f32).abs() <= f32::EPSILON
    {
        return None;
    }
    let ratio = winit_scale / f64::from(live_scale);
    Some(WindowEvent::CursorMoved {
        device_id: *device_id,
        position: PhysicalPosition::new(position.x * ratio, position.y * ratio),
    })
}

#[cfg(not(windows))]
fn cursor_event_for_egui_winit(_window: &Window, _event: &WindowEvent) -> Option<WindowEvent> {
    None
}

/// Is this viewport, or any of its (transitive) descendants, visible?
fn is_viewport_or_descendant_visible(
    viewports: &HashMap<ViewportId, Viewport>,
    viewport_id: ViewportId,
) -> bool {
    let Some(viewport) = viewports.get(&viewport_id) else {
        return false;
    };
    if viewport.info.visible().unwrap_or(true) {
        return true;
    }
    viewports.values().any(|child| {
        child.ids.parent == viewport_id
            && child.ids.this != viewport_id
            && is_viewport_or_descendant_visible(viewports, child.ids.this)
    })
}

/// Build the exact `CursorMoved` event needed before a mouse click on Windows.
#[cfg(windows)]
fn refreshed_cursor_event(
    event: &WindowEvent,
    viewport_id: Option<ViewportId>,
    viewports: &HashMap<ViewportId, Viewport>,
) -> Option<WindowEvent> {
    let (device_id, refresh_on_scale_change) = match event {
        WindowEvent::CursorMoved { device_id, .. } | WindowEvent::MouseInput { device_id, .. } => {
            (*device_id, false)
        }
        WindowEvent::ScaleFactorChanged { .. }
        | WindowEvent::Resized(_)
        | WindowEvent::Focused(true) => (winit::event::DeviceId::dummy(), true),
        _ => return None,
    };
    let viewport = viewport_id.and_then(|viewport_id| viewports.get(&viewport_id))?;
    let window = viewport.window.as_ref()?;
    if !refresh_on_scale_change {
        cursor_position_in_window(window).map(|position| WindowEvent::CursorMoved {
            device_id,
            position,
        })
    } else {
        cursor_position_in_window(window).map(|position| WindowEvent::CursorMoved {
            device_id: winit::event::DeviceId::dummy(),
            position,
        })
    }
}

#[cfg(not(windows))]
fn refreshed_cursor_event(
    _event: &WindowEvent,
    _viewport_id: Option<ViewportId>,
    _viewports: &HashMap<ViewportId, Viewport>,
) -> Option<WindowEvent> {
    None
}

/// The live application: egui context + app + all viewports + CPU painter.
struct Running<'app> {
    integration: Integration,
    app: Option<Box<dyn 'app + App>>,
    viewports: HashMap<ViewportId, Viewport>,
    viewport_from_window: HashMap<WindowId, ViewportId>,
    immediate_host: Rc<RefCell<ImmediateHost>>,
    textures: TextureStore,
    display: DisplayContext,
}

/// Synchronous viewports rendered as their own native windows.
///
/// egui calls this host from the middle of a root UI pass. It cannot borrow
/// `Running`, so it owns the window/input/paint state for immediate viewports
/// independently, while `Running` still keeps viewport metadata for egui's
/// pass bookkeeping.
struct ImmediateHost {
    viewports: HashMap<ViewportId, Viewport>,
    viewport_from_window: HashMap<WindowId, ViewportId>,
    display: DisplayContext,
    immediate_textures: HashMap<ViewportId, TextureStore>,
    beginning: Instant,
}

impl ImmediateHost {
    fn new(event_loop: &ActiveEventLoop, beginning: Instant) -> Result<Self> {
        Ok(Self {
            viewports: HashMap::new(),
            viewport_from_window: HashMap::new(),
            display: DisplayContext::new(event_loop)?,
            immediate_textures: HashMap::new(),
            beginning,
        })
    }

    fn owns_window(&self, window_id: WindowId) -> bool {
        self.viewport_from_window.contains_key(&window_id)
    }

    fn viewport_ids(&self) -> Vec<ViewportId> {
        self.viewports.keys().copied().collect()
    }

    fn parent_viewport_id(&self, viewport_id: ViewportId) -> Option<ViewportId> {
        self.viewports.get(&viewport_id).map(|vp| vp.ids.parent)
    }

    fn render(&mut self, egui_ctx: &Context, immediate_viewport: ImmediateViewport<'_>) {
        let ImmediateViewport {
            ids,
            builder,
            mut viewport_ui_cb,
        } = immediate_viewport;
        let viewport_id = ids.this;

        initialize_or_update_viewport(
            &mut self.viewports,
            ids,
            ViewportClass::Immediate,
            builder,
            None,
        );

        let initialized = event_loop_context::with_current_event_loop(|event_loop| {
            let display = &self.display;
            let viewport = self.viewports.get_mut(&viewport_id)?;
            let mut windows = HashMap::new();
            viewport.initialize_window(event_loop, egui_ctx, &mut windows, display);
            windows.into_iter().next().map(|(window_id, _)| window_id)
        });
        let Some(initialized) = initialized else {
            return;
        };
        let created_window_id = initialized;
        let window = self
            .viewports
            .get(&viewport_id)
            .and_then(|vp| vp.window.clone());
        let window_id = created_window_id.or_else(|| window.as_ref().map(|w| w.id()));
        let presenter_ready = self
            .viewports
            .get(&viewport_id)
            .is_some_and(|vp| vp.window.is_some() && vp.presenter.is_some());
        trace!(
            "ps-gui trace: immediate render id={viewport_id:?} window={window_id:?} \
             created={created_window_id:?} presenter={presenter_ready} \
             host_windows={} parent={:?}",
            self.viewports.len(),
            ids.parent
        );
        trace!(
            "ps-gui trace: immediate initialized id={viewport_id:?} window={window_id:?} \
             created={}",
            created_window_id.is_some()
        );
        if let Some(window_id) = created_window_id {
            self.viewport_from_window.insert(window_id, viewport_id);
        }
        #[cfg(windows)]
        if let Some(viewport) = self.viewports.get(&viewport_id)
            && let Some(window) = viewport.window.as_ref()
            && let Some(hwnd) = hwnd_of(window)
        {
            crate::window_context::set_frame_hwnd(hwnd);
        }

        let Some(input) = self.take_input(egui_ctx, viewport_id) else {
            return;
        };
        let viewport_egui_ctx = self
            .viewports
            .get(&viewport_id)
            .and_then(|viewport| viewport.ui_context.clone())
            .unwrap_or_else(|| egui_ctx.clone());
        let mut full_output = viewport_egui_ctx.run_ui(input, |ui| {
            viewport_ui_cb(ui);
        });

        // The immediate pass owns this viewport's commands. Root and deferred
        // viewports remain owned by `Running`; processing them here would move
        // state while the root pass is still in progress.
        if let Some(output) = full_output.viewport_output.remove(&viewport_id)
            && let Some(viewport) = self.viewports.get_mut(&viewport_id)
        {
            viewport.process_commands(&viewport_egui_ctx, output.commands);
        }

        self.immediate_textures
            .entry(viewport_id)
            .or_default()
            .apply(full_output.textures_delta);
        let clipped_primitives =
            viewport_egui_ctx.tessellate(full_output.shapes, full_output.pixels_per_point);
        self.paint(&viewport_egui_ctx, viewport_id, &clipped_primitives);

        let platform_output = full_output.platform_output;
        event_loop_context::with_current_event_loop(|event_loop| {
            let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
                return;
            };
            viewport.info.events.clear();
            if let (Some(egui_winit), Some(window)) =
                (&mut viewport.egui_winit, viewport.window.as_ref())
            {
                egui_winit.handle_platform_output_with_event_loop(
                    window,
                    event_loop,
                    platform_output,
                );
            }
        });
    }

    fn take_input(
        &mut self,
        egui_ctx: &Context,
        viewport_id: ViewportId,
    ) -> Option<egui::RawInput> {
        let viewport = self.viewports.get_mut(&viewport_id)?;
        let window = viewport.window.as_ref()?;
        let viewport_egui_ctx = viewport.ui_context.as_ref().unwrap_or(egui_ctx);
        egui_winit::update_viewport_info(&mut viewport.info, viewport_egui_ctx, window, false);
        let egui_winit = viewport.egui_winit.as_mut()?;
        let mut raw_input = egui_winit.take_egui_input(window);
        normalize_screen_rect(window, viewport_egui_ctx, &mut raw_input);
        raw_input.time = Some(self.beginning.elapsed().as_secs_f64());
        raw_input.viewports = self
            .viewports
            .iter()
            .map(|(id, viewport)| (*id, viewport.info.clone()))
            .collect();
        if viewport_id != ViewportId::ROOT
            && let Some(root) =
                egui_ctx.input(|input| input.raw.viewports.get(&ViewportId::ROOT).cloned())
        {
            raw_input.viewports.insert(ViewportId::ROOT, root);
        }
        Some(raw_input)
    }

    fn paint(
        &mut self,
        egui_ctx: &Context,
        viewport_id: ViewportId,
        primitives: &[egui::epaint::ClippedPrimitive],
    ) {
        let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
            return;
        };
        let viewport_egui_ctx = viewport.ui_context.as_ref().unwrap_or(egui_ctx);
        let clear = viewport_egui_ctx.global_style().visuals.panel_fill;
        let Some(window) = viewport.window.as_ref() else {
            return;
        };
        #[cfg(windows)]
        if let Some(hwnd) = hwnd_of(window) {
            crate::window_context::set_frame_hwnd(hwnd);
        }
        let inner = window.inner_size();
        let (cw, ch) = client_pixels(window).unwrap_or((inner.width, inner.height));
        #[cfg(windows)]
        let (width, height) = (cw, ch);
        #[cfg(not(windows))]
        let (width, height) = (inner.width, inner.height);
        if width == 0 || height == 0 {
            return;
        }
        #[cfg(windows)]
        let Some(presenter) = viewport.presenter.as_ref() else {
            return;
        };
        #[cfg(not(windows))]
        let Some(presenter) = viewport.presenter.as_mut() else {
            return;
        };
        #[cfg(windows)]
        let hwnd = presenter.hwnd;
        #[cfg(not(windows))]
        {
            let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) else {
                return;
            };
            presenter.surface.resize(w, h);
        }
        let Some(mut frame) = FrameBuffer::new(width as usize, height as usize) else {
            return;
        };
        frame.clear_rect(egui::Rect::EVERYTHING, clear);
        let Some(textures) = self.immediate_textures.get(&viewport_id) else {
            return;
        };
        frame.draw_primitives_intersecting(primitives, textures, egui::Rect::EVERYTHING);
        #[cfg(windows)]
        {
            let pad = crate::raster::xrgb_pixel(clear.r(), clear.g(), clear.b());
            let _ = crate::painter::present(
                hwnd,
                &frame,
                (cw, ch),
                pad,
                &[RECT {
                    left: 0,
                    top: 0,
                    right: i32::try_from(width).unwrap_or(i32::MAX),
                    bottom: i32::try_from(height).unwrap_or(i32::MAX),
                }],
            );
        }
        #[cfg(not(windows))]
        {
            if let Ok(mut buffer) = presenter.surface.buffer_mut() {
                frame.write_xrgb(&mut buffer);
                let _ = buffer.present();
            }
        }
    }

    fn on_window_event(&mut self, window_id: WindowId, event: &WindowEvent) -> bool {
        let Some(viewport_id) = self.viewport_from_window.get(&window_id).copied() else {
            return false;
        };
        let refreshed_cursor = refreshed_cursor_event(event, Some(viewport_id), &self.viewports)
            .and_then(|refreshed_cursor| {
                let window = self.viewports.get(&viewport_id)?.window.as_ref()?;
                cursor_event_for_egui_winit(window, &refreshed_cursor).or(Some(refreshed_cursor))
            });
        let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
            return false;
        };
        let Some(window) = viewport.window.clone() else {
            return false;
        };
        let Some(egui_winit) = viewport.egui_winit.as_mut() else {
            return false;
        };
        if matches!(event, WindowEvent::CloseRequested) {
            viewport.info.events.push(egui::ViewportEvent::Close);
        }
        if let Some(refreshed_cursor) = refreshed_cursor.as_ref() {
            let _ = egui_winit.on_window_event(&window, refreshed_cursor);
        }
        let egui_event = cursor_event_for_egui_winit(&window, event);
        let response = egui_winit.on_window_event(&window, egui_event.as_ref().unwrap_or(event));
        response.repaint
    }

    fn clear(&mut self) {
        self.viewports.clear();
        self.viewport_from_window.clear();
        self.immediate_textures = HashMap::new();
    }
}

impl<'app> Running<'app> {
    fn new(
        egui_ctx: Context,
        event_loop: &ActiveEventLoop,
        builder: ViewportBuilder,
        window: Window,
        display: DisplayContext,
        app_creator: AppCreator<'app>,
        immediate_host: Rc<RefCell<ImmediateHost>>,
    ) -> Result<Self> {
        let window = Arc::new(window);
        let mut viewport_from_window = HashMap::new();
        viewport_from_window.insert(window.id(), ViewportId::ROOT);

        let mut viewports = HashMap::new();
        let mut root = Viewport::new(ViewportIdPair::ROOT, ViewportClass::Root, builder, None);
        root.egui_winit = Some(EguiWinitState::new(
            egui_ctx.clone(),
            ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            event_loop.system_theme(),
            Some(MAX_TEXTURE_SIDE),
        ));
        egui_winit::update_viewport_info(&mut root.info, &egui_ctx, &window, true);
        root.presenter = Presenter::new(&window, &display);
        root.window = Some(Arc::clone(&window));
        viewports.insert(ViewportId::ROOT, root);

        // Tell egui right away about the root viewport so `App::new` can read
        // scale/monitor info during creation (matches eframe init_run_state).
        let pixels_per_point = egui_winit::pixels_per_point(&egui_ctx, &window);
        egui_ctx.input_mut(|i| {
            i.raw
                .viewports
                .insert(ViewportId::ROOT, viewports[&ViewportId::ROOT].info.clone());
            i.pixels_per_point = pixels_per_point;
        });

        let cc = CreationContext {
            egui_ctx: egui_ctx.clone(),
            window: Arc::clone(&window),
        };
        trace!("ps-gui trace: app_creator: begin");
        let app = app_creator(&cc).map_err(|e| Error::new(format!("app creation failed: {e}")))?;
        trace!("ps-gui trace: app_creator: done");

        let integration = Integration::new(egui_ctx);

        Ok(Self {
            integration,
            app: Some(app),
            viewports,
            viewport_from_window,
            immediate_host,
            textures: TextureStore::new(),
            display,
        })
    }

    fn save_and_destroy(&mut self) {
        if let Some(app) = self.app.as_mut() {
            app.on_exit();
        }
        self.app = None;
        self.viewports.clear();
        self.viewport_from_window.clear();
    }

    /// Create a window for every viewport that lacks one (new deferred
    /// viewports land here on the next event).
    fn initialized_all_windows(&mut self, event_loop: &ActiveEventLoop) {
        let egui_ctx = &self.integration.egui_ctx;
        let display = &self.display;
        let immediate_viewports = self.immediate_host.borrow().viewport_ids();
        for viewport in self.viewports.values_mut() {
            // Immediate viewports have a dedicated `ImmediateHost`; creating a
            // second window here would put two OS surfaces behind one viewport.
            if viewport.class == ViewportClass::Immediate
                || immediate_viewports.contains(&viewport.ids.this)
            {
                continue;
            }
            viewport.initialize_window(
                event_loop,
                egui_ctx,
                &mut self.viewport_from_window,
                display,
            );
        }
    }

    /// The core of every frame: prepare input, run egui, rasterize on CPU,
    /// present via softbuffer, then reconcile viewport output.
    fn run_ui_and_paint(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
    ) -> Result<EventResult> {
        let Some(viewport_id) = self.viewport_from_window.get(&window_id).copied() else {
            return Ok(EventResult::Wait);
        };

        let (viewport_ui_cb, raw_input, is_visible, show_ui) = {
            if viewport_id != ViewportId::ROOT {
                let Some(viewport) = self.viewports.get(&viewport_id) else {
                    return Ok(EventResult::Wait);
                };
                if viewport.viewport_ui_cb.is_none() {
                    // Immediate viewport: render inline with its parent instead.
                    if let Some(viewport) = self.viewports.get(&viewport.ids.parent)
                        && let Some(window) = viewport.window.as_ref()
                    {
                        return Ok(EventResult::RepaintNext(window.id()));
                    }
                    return Ok(EventResult::Wait);
                }
            }

            let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
                return Ok(EventResult::Wait);
            };
            let viewport_ui_cb = viewport.viewport_ui_cb.clone();
            let Some(window) = viewport.window.clone() else {
                return Ok(EventResult::Wait);
            };
            egui_winit::update_viewport_info(
                &mut viewport.info,
                &self.integration.egui_ctx,
                &window,
                false,
            );

            // A window hidden via `ViewportCommand::Visible(false)` is neither
            // minimized nor occluded; treat it as non-visible so the cheap
            // logic-only pass runs and nothing is presented to a hidden
            // surface (authority doc §30.1). The first frame is exempt so
            // `post_rendering` can show the window after the first paint.
            let is_visible =
                window.is_visible().unwrap_or(true) || self.integration.initial_hidden_pending();

            let Some(egui_winit) = viewport.egui_winit.as_mut() else {
                return Ok(EventResult::Wait);
            };
            let mut raw_input = egui_winit.take_egui_input(&window);
            normalize_screen_rect(&window, &self.integration.egui_ctx, &mut raw_input);

            #[cfg(windows)]
            if let Some(hwnd) = hwnd_of(&window) {
                crate::window_context::set_frame_hwnd(hwnd);
            }

            let show_ui =
                is_visible || is_viewport_or_descendant_visible(&self.viewports, viewport_id);

            raw_input.time = Some(self.integration.beginning.elapsed().as_secs_f64());
            raw_input.viewports = self
                .viewports
                .iter()
                .map(|(id, viewport)| (*id, viewport.info.clone()))
                .collect();

            (viewport_ui_cb, raw_input, is_visible, show_ui)
        };

        let app = self.app.as_deref_mut().expect("app exists while running");

        if !show_ui {
            trace!("ps-gui trace: hidden pass viewport={viewport_id:?}: logic only");
            // Hidden pass: run logic only, then apply any viewport commands it
            // produced (e.g. `Visible(true)` from the hotkey summon).
            let logic_output = self.integration.update_logic_only(app, raw_input);
            for (id, commands) in logic_output.viewport_commands {
                if let Some(viewport) = self.viewports.get_mut(&id) {
                    viewport.process_commands(&self.integration.egui_ctx, commands);
                }
            }
            return Ok(if self.integration.should_close() {
                EventResult::CloseRequested
            } else {
                EventResult::Wait
            });
        }

        let update_started = trace_enabled().then(Instant::now);
        let full_output = self
            .integration
            .update(app, viewport_ui_cb.as_deref(), raw_input);
        let egui_ms =
            update_started.map_or(0.0, |started| started.elapsed().as_secs_f64() * 1000.0);

        trace!(
            "ps-gui trace: pass viewport={viewport_id:?} show_ui=true shapes={} tex_sets={} ppp={}",
            full_output.shapes.len(),
            full_output.textures_delta.set.len(),
            full_output.pixels_per_point,
        );

        // Remove viewports the app no longer used this pass.
        let active: Vec<ViewportId> = full_output.viewport_output.keys().copied().collect();
        self.viewports.retain(|id, _| active.contains(id));
        self.viewport_from_window
            .retain(|_, id| active.contains(id));
        if viewport_id == ViewportId::ROOT
            && let Ok(mut host) = self.immediate_host.try_borrow_mut()
        {
            host.viewports.retain(|id, _| active.contains(id));
            host.viewport_from_window
                .retain(|_, id| active.contains(id));
        }

        // Everything that needs the viewport's mutable state happens inside
        // this scope so the borrow ends before `self.paint` (which touches the
        // whole viewport map) runs.
        let visible_window = {
            let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
                return Ok(EventResult::Wait);
            };
            viewport.info.events.clear();
            let (Some(egui_winit), Some(window)) =
                (&mut viewport.egui_winit, viewport.window.clone())
            else {
                return Ok(EventResult::Wait);
            };
            egui_winit.handle_platform_output_with_event_loop(
                &window,
                event_loop,
                full_output.platform_output,
            );

            if is_visible {
                for action in viewport.actions_requested.drain(..) {
                    match action {
                        ActionRequested::Cut => {
                            egui_winit.egui_input_mut().events.push(egui::Event::Cut);
                        }
                        ActionRequested::Copy => {
                            egui_winit.egui_input_mut().events.push(egui::Event::Copy);
                        }
                        ActionRequested::Paste => {
                            if let Some(contents) = egui_winit.clipboard_text() {
                                let contents = contents.replace("\r\n", "\n");
                                if !contents.is_empty() {
                                    egui_winit
                                        .egui_input_mut()
                                        .events
                                        .push(egui::Event::Paste(contents));
                                }
                            }
                        }
                        ActionRequested::Screenshot(_) => {
                            // ps-gui never requests screenshots.
                        }
                    }
                }
                Some(window)
            } else {
                None
            }
        };

        // Apply texture deltas unconditionally: epaint's TexturesDelta
        // asserts (debug builds) that every delta was handled before drop,
        // and the CPU texture store is shared by all viewports.
        let textures_changed = !full_output.textures_delta.set.is_empty()
            || !full_output.textures_delta.free.is_empty();
        self.textures.apply(full_output.textures_delta);

        if let Some(window) = visible_window {
            let tessellate_started = trace_enabled().then(Instant::now);
            let clipped_primitives = self
                .integration
                .egui_ctx
                .tessellate(full_output.shapes, full_output.pixels_per_point);
            let tessellate_ms =
                tessellate_started.map_or(0.0, |started| started.elapsed().as_secs_f64() * 1000.0);

            let clear = {
                let [r, g, b, _] = app.clear_color_for_viewport(
                    viewport_id,
                    &self.integration.egui_ctx.global_style().visuals,
                );
                let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
                egui::Color32::from_rgba_unmultiplied(to_u8(r), to_u8(g), to_u8(b), 255)
            };
            let paint_started = trace_enabled().then(Instant::now);
            self.paint(&window, &clipped_primitives, clear, textures_changed)?;
            let paint_ms =
                paint_started.map_or(0.0, |started| started.elapsed().as_secs_f64() * 1000.0);
            trace!(
                "ps-gui trace: stage egui={egui_ms:.3}ms tessellate={tessellate_ms:.3}ms paint={paint_ms:.3}ms"
            );

            self.integration.post_rendering(&window);
        }

        // Create/update root and deferred viewports (the Settings window)
        // and apply their commands. Immediate viewports are owned and painted
        // by ImmediateHost during the root pass; registering them here too
        // would create a second native window behind the same viewport id.
        let viewport_output = full_output.viewport_output;
        for (id, output) in viewport_output.iter() {
            if output.class == ViewportClass::Immediate {
                continue;
            }
            let ids = ViewportIdPair::from_self_and_parent(*id, output.parent);
            let viewport = initialize_or_update_viewport(
                &mut self.viewports,
                ids,
                output.class,
                output.builder.clone(),
                output.viewport_ui_cb.clone(),
            );
            viewport.process_commands(&self.integration.egui_ctx, output.commands.clone());
        }
        let active: Vec<ViewportId> = viewport_output
            .iter()
            .filter_map(|(id, output)| (output.class != ViewportClass::Immediate).then_some(*id))
            .collect();
        self.viewports.retain(|id, _| active.contains(id));
        self.viewport_from_window
            .retain(|_, id| active.contains(id));

        // Viewport commands were just applied, and the content-driven launcher
        // height is one of them, so the client area may now be bigger than what
        // this pass painted. Cover that gap before anything can observe it.
        if is_visible {
            self.cover_client_growth(window_id)?;
        }

        sleep_if_invisible_or_minimized(
            self.viewports
                .get(&viewport_id)
                .and_then(|viewport| viewport.window.as_deref()),
        );

        Ok(if self.integration.should_close() {
            EventResult::CloseRequested
        } else {
            EventResult::Wait
        })
    }

    /// Rasterize `primitives` on the CPU and present via softbuffer.
    fn paint(
        &mut self,
        window: &Window,
        primitives: &[egui::epaint::ClippedPrimitive],
        clear: egui::Color32,
        textures_changed: bool,
    ) -> Result<()> {
        let inner = window.inner_size();
        #[cfg(windows)]
        if let Some(hwnd) = hwnd_of(window) {
            crate::window_context::set_frame_hwnd(hwnd);
        }
        // winit's cached size can lag *or* lead the OS client rectangle: an
        // OS-driven resize leaves the cache behind until the next `WM_SIZE`,
        // while a size the app asked for itself (the content-driven launcher
        // height) is reported optimistically before the client area grows.
        // On Windows the client rectangle is the presentation surface. Using a
        // mixed-DPI union can be wider than the real client and then presents a
        // black pad on the right; `cover_client_growth` handles genuine growth.
        let (cw, ch) = client_pixels(window).unwrap_or((inner.width, inner.height));
        #[cfg(windows)]
        let (width, height) = (cw, ch);
        #[cfg(not(windows))]
        let (width, height) = (inner.width, inner.height);
        if width == 0 || height == 0 {
            trace!("ps-gui trace: paint skipped, window client size {width}x{height}");
            return Ok(());
        }
        let Some(viewport_id) = self.viewport_from_window.get(&window.id()).copied() else {
            return Ok(());
        };
        let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
            return Ok(());
        };
        // The Windows presenter is an `HWND` (the pixels live in painter's
        // registry), so an immutable borrow is enough and it stays disjoint from
        // the `viewport.frame` borrow below. Off Windows softbuffer needs the
        // surface mutably - still a different field, so the same holds.
        #[cfg(windows)]
        let Some(presenter) = viewport.presenter.as_ref() else {
            trace!("ps-gui trace: paint skipped, viewport {viewport_id:?} has no presenter");
            return Ok(());
        };
        #[cfg(not(windows))]
        let Some(presenter) = viewport.presenter.as_mut() else {
            trace!("ps-gui trace: paint skipped, viewport {viewport_id:?} has no presenter");
            return Ok(());
        };
        #[cfg(windows)]
        let hwnd = presenter.hwnd;

        // softbuffer must be resized to exactly the buffer it is about to hand
        // out; the Windows painter resizes its own DIB inside `present`.
        #[cfg(not(windows))]
        {
            let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) else {
                return Ok(());
            };
            presenter.surface.resize(w, h)?;
        }
        if (cw, ch) != (inner.width, inner.height) {
            trace!(
                "ps-gui trace: client {cw}x{ch} != inner {}x{}",
                inner.width, inner.height
            );
        }

        let (w, h) = (width as usize, height as usize);
        // Reuse the cached framebuffer when the size is unchanged. Any resize
        // invalidates both the pixels and the previous damage identity.
        let reused = matches!(
            viewport.frame.as_ref(),
            Some(frame) if frame.width == w && frame.height == h
        );
        if !reused {
            let Some(frame) = FrameBuffer::new(w, h) else {
                return Ok(());
            };
            viewport.frame = Some(frame);
            viewport.paint_state = None;
        };
        let previous_clear = viewport.paint_state.as_ref().map(|state| state.clear);
        let plan = if textures_changed || previous_clear != Some(clear) {
            let primitives_snapshot = DamageSnapshot {
                signatures: Vec::new(),
                rects: Vec::new(),
            };
            DamagePlan {
                unchanged: false,
                snapshot: primitives_snapshot,
                rects: vec![egui::Rect::EVERYTHING],
            }
        } else {
            let previous = viewport.paint_state.as_ref().map(|state| &state.snapshot);
            damage_plan(previous, primitives)
        };
        if plan.unchanged {
            trace!(
                "ps-gui trace: paint skipped unchanged prims={} textures_changed={textures_changed}",
                primitives.len(),
            );
            return Ok(());
        }
        let frame = viewport
            .frame
            .as_mut()
            .expect("frame exists after allocation");
        let raster_started = trace_enabled().then(Instant::now);
        for damage in &plan.rects {
            frame.clear_rect(*damage, clear);
            frame.draw_primitives_intersecting(primitives, &self.textures, *damage);
        }
        let raster_ms =
            raster_started.map_or(0.0, |started| started.elapsed().as_secs_f64() * 1000.0);
        #[cfg(windows)]
        {
            // The painter pads to the client rectangle itself, so a client area
            // larger than this frame shows the panel colour instead of the black
            // of freshly allocated DIB memory (FRAMEWORK_NOTES.md #26).
            let pad = crate::raster::xrgb_pixel(clear.r(), clear.g(), clear.b());
            let damage = plan
                .rects
                .iter()
                .filter_map(|rect| pixel_bounds(*rect, w, h))
                .filter_map(|(x0, y0, x1, y1)| {
                    Some(RECT {
                        left: i32::try_from(x0).ok()?,
                        top: i32::try_from(y0).ok()?,
                        right: i32::try_from(x1).ok()?,
                        bottom: i32::try_from(y1).ok()?,
                    })
                })
                .collect::<Vec<_>>();
            let damage = if damage.is_empty() {
                vec![RECT {
                    left: 0,
                    top: 0,
                    right: i32::try_from(w).unwrap_or(i32::MAX),
                    bottom: i32::try_from(h).unwrap_or(i32::MAX),
                }]
            } else {
                damage
            };
            match crate::painter::present(hwnd, frame, (cw, ch), pad, &damage) {
                Some((covered_w, covered_h)) => trace!(
                    "ps-gui trace: presented {covered_w}x{covered_h} prims={} raster={raster_ms:.3}ms clear={clear:?} painters={}",
                    primitives.len(),
                    crate::painter::registered(),
                ),
                None => {
                    trace!("ps-gui trace: present refused for {width}x{height}");
                    return Ok(());
                }
            }
        }
        #[cfg(not(windows))]
        {
            let mut buffer = presenter.surface.buffer_mut()?;
            frame.write_xrgb(&mut buffer);
            buffer.present()?;
            viewport.presented = Some((width, height));
            viewport.clear = clear;
            trace!(
                "ps-gui trace: presented {width}x{height} prims={} raster={raster_ms:.3}ms clear={clear:?}",
                primitives.len(),
            );
        }
        viewport.paint_state = Some(PaintState {
            snapshot: plan.snapshot,
            clear,
        });
        Ok(())
    }

    /// Cover a client area that grew *after* the last present (Windows).
    ///
    /// `crate::painter` already owns a surface sized to the client rectangle and
    /// repaints it from the window procedure, so all that is left for us is the
    /// case where the client grew past that surface and nothing has repainted
    /// since: one size comparison, then at most one `BitBlt` plus two
    /// `FillRect`s. Unlike an extra repaint this adds no egui pass, so it cannot
    /// coalesce two synthetic `WM_KEYDOWN` posts into one move (harness
    /// scenario G).
    #[cfg(windows)]
    fn cover_client_growth(&mut self, window_id: WindowId) -> Result<bool> {
        let Some(viewport_id) = self.viewport_from_window.get(&window_id).copied() else {
            return Ok(false);
        };
        let hwnd = self
            .viewports
            .get(&viewport_id)
            .and_then(|viewport| viewport.presenter.as_ref())
            .map(|presenter| presenter.hwnd);
        let covered = hwnd.is_some_and(crate::painter::cover_growth);
        if covered {
            trace!("ps-gui trace: padded present over grown client area");
        }
        Ok(covered)
    }

    #[cfg(not(windows))]
    /// Cover a client area that grew *after* the last present (off Windows).
    ///
    /// The content-driven launcher height reaches the OS through
    /// `egui_winit::process_viewport_commands`, which runs after [`Self::paint`],
    /// so for one frame the client rectangle is taller (or wider) than the region
    /// the last BitBlt covered. softbuffer's Win32 backend BitBlts its own
    /// rectangle and then validates the whole client area, so those rows keep the
    /// black of a freshly allocated DIB and read as a black band under the
    /// launcher while it reveals.
    ///
    /// Re-presenting a padded surface costs a couple of memsets, one row copy and
    /// one BitBlt. Unlike an extra repaint it adds no egui pass, so it cannot
    /// coalesce two synthetic `WM_KEYDOWN` posts into one move (harness scenario
    /// G) or otherwise move input handling. Returns whether it presented.
    fn cover_client_growth(&mut self, window_id: WindowId) -> Result<bool> {
        let Some(viewport_id) = self.viewport_from_window.get(&window_id).copied() else {
            return Ok(false);
        };
        let Some(viewport) = self.viewports.get_mut(&viewport_id) else {
            return Ok(false);
        };
        let Some((painted_w, painted_h)) = viewport.presented else {
            return Ok(false);
        };
        let Some(window) = viewport.window.as_ref() else {
            return Ok(false);
        };
        let Some((cw, ch)) = client_pixels(window) else {
            return Ok(false);
        };
        if cw <= painted_w && ch <= painted_h {
            return Ok(false);
        }
        let (Some(width), Some(height)) = (
            NonZeroU32::new(cw.max(painted_w)),
            NonZeroU32::new(ch.max(painted_h)),
        ) else {
            return Ok(false);
        };
        let clear = viewport.clear;
        let pad = crate::raster::xrgb_pixel(clear.r(), clear.g(), clear.b());
        let Some(presenter) = viewport.presenter.as_mut() else {
            return Ok(false);
        };
        presenter.surface.resize(width, height)?;
        let Some(frame) = viewport.frame.as_ref() else {
            return Ok(false);
        };
        let mut buffer = presenter.surface.buffer_mut()?;
        crate::raster::write_xrgb_padded(
            frame,
            &mut buffer,
            width.get() as usize,
            height.get() as usize,
            pad,
        );
        buffer.present()?;
        viewport.presented = Some((width.get(), height.get()));
        trace!(
            "ps-gui trace: padded present {width}x{height} over painted {painted_w}x{painted_h}",
        );
        Ok(true)
    }

    fn on_window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: &WindowEvent,
    ) -> Result<EventResult> {
        let viewport_id = self.viewport_from_window.get(&window_id).copied();

        #[cfg(windows)]
        if let Some(hwnd) = viewport_id
            .and_then(|viewport_id| self.viewports.get(&viewport_id))
            .and_then(|viewport| viewport.window.as_ref())
            .and_then(|window| hwnd_of(window))
            && crate::winapi::is_launcher_hwnd(hwnd)
        {
            settle_launcher_scale_event(event);
        }

        if let WindowEvent::KeyboardInput {
            event,
            is_synthetic,
            ..
        } = event
        {
            crate::note_key_input_latency(!*is_synthetic && event.state.is_pressed());
        }

        match event {
            WindowEvent::Occluded(is_occluded) => {
                if let Some(viewport_id) = viewport_id
                    && let Some(viewport) = self.viewports.get_mut(&viewport_id)
                {
                    viewport.info.occluded = Some(*is_occluded);
                }
            }
            WindowEvent::CloseRequested => {
                if viewport_id == Some(ViewportId::ROOT) && self.integration.should_close() {
                    return Ok(EventResult::CloseRequested);
                }
                if let Some(viewport_id) = viewport_id
                    && let Some(viewport) = self.viewports.get_mut(&viewport_id)
                {
                    viewport.info.events.push(egui::ViewportEvent::Close);
                    // Repaint us and our parent to notice and enforce the close.
                    self.integration.egui_ctx.request_repaint_of(viewport_id);
                    self.integration
                        .egui_ctx
                        .request_repaint_of(viewport.ids.parent);
                }
            }
            _ => {}
        }

        // On mixed-DPI Windows desktops, a launcher can be summoned under a
        // stationary cursor after `WM_DPICHANGED`/repositioning. Windows sends
        // no new `WM_MOUSEMOVE`, so egui-winit can hand the subsequent click
        // the stale pointer position. Refreshing the pointer from the current
        // Win32 cursor exactly before mouse input fixes that without touching
        // the synthetic pointer path used by the UAT harness.
        let refreshed_cursor = refreshed_cursor_event(event, viewport_id, &self.viewports)
            .and_then(|refreshed_cursor| {
                let window = self.viewports.get(&viewport_id?)?.window.as_ref()?;
                cursor_event_for_egui_winit(window, &refreshed_cursor).or(Some(refreshed_cursor))
            });

        let event_response = viewport_id
            .and_then(|viewport_id| {
                let viewport = self.viewports.get_mut(&viewport_id)?;
                let window = viewport.window.as_ref()?;
                let egui_winit = viewport.egui_winit.as_mut()?;
                // The refreshed cursor must enter egui before the click that
                // depends on it. Feeding it afterward only corrects hover and
                // leaves the original stale-coordinate click decision intact.
                if let Some(refreshed_cursor) = refreshed_cursor.as_ref() {
                    let _ = egui_winit.on_window_event(window, refreshed_cursor);
                }
                let egui_event = cursor_event_for_egui_winit(window, event);
                let response = self.integration.on_window_event(
                    window,
                    egui_winit,
                    egui_event.as_ref().unwrap_or(event),
                );
                Some(response)
            })
            .unwrap_or_default();

        if self.integration.should_close() {
            Ok(EventResult::CloseRequested)
        } else if event_response.repaint {
            Ok(EventResult::RepaintNext(window_id))
        } else {
            Ok(EventResult::Wait)
        }
    }
}

/// Insert a new viewport or patch an existing one from this pass's output.
fn initialize_or_update_viewport(
    viewports: &mut HashMap<ViewportId, Viewport>,
    ids: ViewportIdPair,
    class: ViewportClass,
    mut builder: ViewportBuilder,
    viewport_ui_cb: Option<Arc<egui::DeferredViewportUiCallback>>,
) -> &mut Viewport {
    use std::collections::hash_map::Entry;

    if builder.icon.is_none() {
        builder.icon = viewports
            .get(&ids.parent)
            .and_then(|vp| vp.builder.icon.clone());
    }

    match viewports.entry(ids.this) {
        Entry::Vacant(entry) => entry.insert(Viewport::new(ids, class, builder, viewport_ui_cb)),
        Entry::Occupied(mut entry) => {
            let viewport = entry.get_mut();
            viewport.class = class;
            viewport.ids.parent = ids.parent;
            viewport.viewport_ui_cb = viewport_ui_cb;

            let (mut delta_commands, recreate) = viewport.builder.patch(builder);
            if recreate {
                viewport.window = None;
                viewport.egui_winit = None;
                viewport.presenter = None;
                viewport.frame = None;
            }
            viewport.deferred_commands.append(&mut delta_commands);
            entry.into_mut()
        }
    }
}

/// Minimum interval between repaints of invisible windows.
///
/// Windows sends no `RedrawRequested` to invisible windows, so pending
/// viewport commands (e.g. `Visible(true)` from the hotkey summon) must be
/// processed by painting directly. 20 ms caps that at ~50 cheap logic-only
/// passes/s while an idle hidden app has nothing pending and stays asleep
/// (OMNIREPERE fork patch, FRAMEWORK_NOTES.md #14).
const INVISIBLE_WINDOW_REPAINT_INTERVAL: Duration = Duration::from_millis(20);
/// How many invisible-window repaints may run back-to-back before throttling.
const INVISIBLE_WINDOW_REPAINT_BURST: f64 = 2.0;

/// The winit application: owns the app, the windows and the repaint schedule.
struct HostApp<'app> {
    native_options: NativeOptions,
    app_creator: Option<AppCreator<'app>>,
    repaint_proxy: EventLoopProxy<UserEvent>,
    running: Option<Running<'app>>,
    immediate_host: Option<Rc<RefCell<ImmediateHost>>>,
    next_repaint_times: HashMap<WindowId, Instant>,
    invisible_credit: HashMap<WindowId, (f64, Instant)>,
    return_result: Result<()>,
}

impl<'app> HostApp<'app> {
    fn new(
        native_options: NativeOptions,
        app_creator: AppCreator<'app>,
        repaint_proxy: EventLoopProxy<UserEvent>,
    ) -> Self {
        Self {
            native_options,
            app_creator: Some(app_creator),
            repaint_proxy,
            running: None,
            immediate_host: None,
            next_repaint_times: HashMap::new(),
            invisible_credit: HashMap::new(),
            return_result: Ok(()),
        }
    }

    fn egui_ctx(&self) -> Option<&Context> {
        self.running.as_ref().map(|r| &r.integration.egui_ctx)
    }

    fn window(&self, window_id: WindowId) -> Option<Arc<Window>> {
        self.running.as_ref().and_then(|r| {
            r.viewport_from_window
                .get(&window_id)
                .and_then(|viewport_id| r.viewports.get(viewport_id))
                .and_then(|viewport| viewport.window.clone())
        })
    }

    fn window_id_from_viewport_id(&self, viewport_id: ViewportId) -> Option<WindowId> {
        if viewport_id != ViewportId::ROOT
            && let Some(host) = self.immediate_host.as_ref()
            && host.borrow().parent_viewport_id(viewport_id).is_some()
            && let Some(root) = self
                .running
                .as_ref()
                .and_then(|running| running.viewports.get(&ViewportId::ROOT))
                .and_then(|viewport| viewport.window.as_ref())
        {
            return Some(root.id());
        }
        self.running
            .as_ref()
            .and_then(|r| r.viewports.get(&viewport_id))
            .and_then(|viewport| viewport.window.as_ref())
            .map(|window| window.id())
    }

    /// Earliest instant at which an invisible window may repaint again
    /// (leaky-bucket rate limit, OMNIREPERE fork patch).
    fn invisible_repaint_gate(&mut self, window_id: WindowId) -> Instant {
        let now = Instant::now();
        self.refill_invisible_credit(window_id);
        if self
            .invisible_credit
            .get(&window_id)
            .is_some_and(|credit| credit.0 >= 1.0)
        {
            return now;
        }
        now.checked_add(INVISIBLE_WINDOW_REPAINT_INTERVAL)
            .unwrap_or(now)
    }

    fn refill_invisible_credit(&mut self, window_id: WindowId) {
        let interval = INVISIBLE_WINDOW_REPAINT_INTERVAL.as_secs_f64();
        if interval <= 0.0 {
            return;
        }
        let now = Instant::now();
        let credit = self
            .invisible_credit
            .entry(window_id)
            .or_insert((INVISIBLE_WINDOW_REPAINT_BURST, now));
        let elapsed = credit.1.saturating_duration_since(now).as_secs_f64();
        credit.0 = (credit.0 + elapsed / interval).clamp(0.0, INVISIBLE_WINDOW_REPAINT_BURST);
        credit.1 = now;
    }

    fn charge_invisible_paint(&mut self, window_id: WindowId) {
        self.refill_invisible_credit(window_id);
        if let Some(credit) = self.invisible_credit.get_mut(&window_id) {
            credit.0 = (credit.0 - 1.0).max(0.0);
        }
    }

    fn handle_event_result(
        &mut self,
        event_loop: &ActiveEventLoop,
        event_result: Result<EventResult>,
    ) {
        let mut exit = false;

        let mut event_result = event_result;

        if cfg!(target_os = "windows")
            && let Ok(EventResult::RepaintNow(window_id)) = event_result
        {
            self.next_repaint_times.insert(window_id, Instant::now());
            // Fix flickering on Windows: repaint synchronously while handling
            // the event that requested it.
            if let Some(running) = self.running.as_mut() {
                event_result = running.run_ui_and_paint(event_loop, window_id);
            }
        }

        let combined_result = event_result.map(|event_result| match event_result {
            EventResult::Wait => {
                event_loop.set_control_flow(ControlFlow::Wait);
                event_result
            }
            EventResult::RepaintNow(window_id) | EventResult::RepaintNext(window_id) => {
                self.next_repaint_times.insert(window_id, Instant::now());
                event_result
            }
            EventResult::RepaintAt(window_id, repaint_time) => {
                self.next_repaint_times.insert(
                    window_id,
                    self.next_repaint_times
                        .get(&window_id)
                        .map_or(repaint_time, |last| (*last).min(repaint_time)),
                );
                event_result
            }
            EventResult::CloseRequested => {
                // Drop the windows while the loop is still running for proper
                // cleanup; the resulting `Destroyed` event produces Exit.
                if let Some(running) = self.running.as_mut() {
                    running.save_and_destroy();
                }
                event_result
            }
            EventResult::Exit => {
                exit = true;
                event_result
            }
        });

        if let Err(err) = combined_result {
            eprintln!("ps-gui: exiting because of error: {err}");
            exit = true;
            self.return_result = Err(err);
        }

        if exit {
            event_loop.exit();
        }

        self.check_redraw_requests(event_loop);
    }

    fn check_redraw_requests(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();

        let mut invisible_window_ids = Vec::new();

        // Collect due windows first so the closure never borrows `self` while
        // `next_repaint_times` is being mutated.
        let due: Vec<WindowId> = self
            .next_repaint_times
            .iter()
            .filter(|(_, repaint_time)| now >= **repaint_time)
            .map(|(window_id, _)| *window_id)
            .collect();
        for window_id in due {
            self.next_repaint_times.remove(&window_id);
            if let Some(window) = self.window(window_id) {
                if is_invisible_or_minimized(&window) {
                    invisible_window_ids.push(window_id);
                } else {
                    event_loop.set_control_flow(ControlFlow::Poll);
                    window.request_redraw();
                }
            }
        }

        // Paint invisible windows directly: Windows gives them no
        // RedrawRequested, so pending commands like Visible(true) would never
        // be processed otherwise.
        for window_id in &invisible_window_ids {
            if let Some(running) = self.running.as_mut() {
                let event_result = running.run_ui_and_paint(event_loop, *window_id);
                self.handle_event_result(event_loop, event_result);
            }
        }
        for window_id in &invisible_window_ids {
            self.charge_invisible_paint(*window_id);
        }

        // Throttle already-scheduled repaints of invisible windows.
        if !invisible_window_ids.is_empty() {
            let next_paint = Instant::now() + INVISIBLE_WINDOW_REPAINT_INTERVAL;
            for window_id in &invisible_window_ids {
                self.next_repaint_times
                    .entry(*window_id)
                    .and_modify(|t| *t = (*t).min(next_paint));
            }
        }

        let next_repaint_time = self.next_repaint_times.values().min().copied();
        // With nothing pending, `Wait` lets the loop sleep; any new repaint
        // request arrives as a UserEvent and wakes it by itself.
        event_loop.set_control_flow(match next_repaint_time {
            Some(next) => ControlFlow::WaitUntil(next),
            None => ControlFlow::Wait,
        });
    }
}

impl ApplicationHandler<UserEvent> for HostApp<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        {
            let result = (|| -> Result<EventResult> {
                if self.running.is_none() {
                    let egui_ctx = create_egui_context();
                    let beginning = Instant::now();
                    let immediate_host =
                        Rc::new(RefCell::new(ImmediateHost::new(event_loop, beginning)?));
                    self.immediate_host = Some(Rc::clone(&immediate_host));

                    // Wake bridge: every `request_repaint` from any thread lands
                    // here and schedules a repaint of the right viewport.
                    let proxy = self.repaint_proxy.clone();
                    egui_ctx.set_request_repaint_callback(move |info| {
                        let when = Instant::now()
                            .checked_add(info.delay)
                            .unwrap_or_else(Instant::now);
                        let _ = proxy.send_event(UserEvent::RequestRepaint {
                            viewport_id: info.viewport_id,
                            when,
                            cumulative_pass_nr: info.current_cumulative_pass_nr,
                        });
                    });

                    let display = DisplayContext::new(event_loop)?;
                    trace!("ps-gui trace: resumed: display context created");

                    // Start hidden to avoid a white flash; `post_rendering` shows
                    // the window after the first paint.
                    let builder = self.native_options.viewport.clone().with_visible(false);
                    let window = egui_winit::create_window(&egui_ctx, event_loop, &builder)?;
                    trace!(
                        "ps-gui trace: resumed: root window created id={:?} visible={:?}",
                        window.id(),
                        window.is_visible(),
                    );

                    let running = Running::new(
                        egui_ctx.clone(),
                        event_loop,
                        builder,
                        window,
                        display,
                        std::mem::take(&mut self.app_creator)
                            .expect("single-use AppCreator taken exactly once"),
                        Rc::clone(&immediate_host),
                    )?;
                    trace!("ps-gui trace: resumed: running state created");
                    self.running = Some(running);

                    egui::Context::set_immediate_viewport_renderer(move |egui_ctx, viewport| {
                        if let Ok(mut host) = immediate_host.try_borrow_mut() {
                            host.render(egui_ctx, viewport);
                        }
                    });
                }

                let window_id = self
                    .running
                    .as_ref()
                    .and_then(|r| r.viewports.get(&ViewportId::ROOT))
                    .and_then(|viewport| viewport.window.as_ref())
                    .map(|window| window.id());
                Ok(window_id.map_or(EventResult::Wait, EventResult::RepaintNow))
            })();
            self.handle_event_result(event_loop, result);
        }
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        {
            self.handle_event_result(event_loop, Ok(EventResult::Wait));
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(running) = self.running.as_mut() {
            running.save_and_destroy();
        }
        if let Some(host) = self.immediate_host.as_ref() {
            host.borrow_mut().clear();
        }
        self.running = None;
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let immediate_window = self
            .immediate_host
            .as_ref()
            .is_some_and(|host| host.borrow().owns_window(window_id));
        if immediate_window {
            let result = if matches!(event, WindowEvent::RedrawRequested) {
                self.window_id_from_viewport_id(ViewportId::ROOT)
                    .map_or(Ok(EventResult::Wait), |root_window_id| {
                        Ok(EventResult::RepaintNext(root_window_id))
                    })
            } else {
                let repaint_parent = self
                    .immediate_host
                    .as_ref()
                    .is_some_and(|host| host.borrow_mut().on_window_event(window_id, &event));
                if repaint_parent {
                    self.window_id_from_viewport_id(ViewportId::ROOT)
                        .map_or(Ok(EventResult::Wait), |root_window_id| {
                            Ok(EventResult::RepaintNext(root_window_id))
                        })
                } else {
                    Ok(EventResult::Wait)
                }
            };
            self.handle_event_result(event_loop, result);
            return;
        }

        // Create windows for viewports that appeared in the last pass.
        if let Some(running) = self.running.as_mut() {
            running.initialized_all_windows(event_loop);
        }
        let result = match event {
            WindowEvent::RedrawRequested => match self.running.as_mut() {
                Some(running) => running.run_ui_and_paint(event_loop, window_id),
                None => Ok(EventResult::Wait),
            },
            _ => match self.running.as_mut() {
                Some(running) => running.on_window_event(event_loop, window_id, &event),
                None => Ok(EventResult::Exit),
            },
        };
        self.handle_event_result(event_loop, result);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let result = match event {
            UserEvent::RequestRepaint {
                when,
                cumulative_pass_nr,
                viewport_id,
            } => {
                let current_pass_nr = self
                    .egui_ctx()
                    .map_or(0, |ctx| ctx.cumulative_pass_nr_for(viewport_id));
                // `when` is a deadline the app asked for; a deadline that has
                // not passed yet is never outdated, only an expired one can be
                // (OMNIREPERE fork patch, FRAMEWORK_NOTES.md #14).
                let immediate = when <= Instant::now();
                if immediate
                    || current_pass_nr == cumulative_pass_nr
                    || current_pass_nr == cumulative_pass_nr + 1
                {
                    if let Some(window_id) = self.window_id_from_viewport_id(viewport_id) {
                        let hidden = self
                            .window(window_id)
                            .is_some_and(|window| is_invisible_or_minimized(&window));
                        let when = if hidden && !immediate {
                            when.max(self.invisible_repaint_gate(window_id))
                        } else {
                            when
                        };
                        Ok(EventResult::RepaintAt(window_id, when))
                    } else {
                        Ok(EventResult::Wait)
                    }
                } else {
                    Ok(EventResult::Wait) // old request - we've already repainted
                }
            }
        };
        self.handle_event_result(event_loop, result);
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        if !matches!(event, winit::event::DeviceEvent::MouseMotion { .. }) {
            return;
        }
        let winit::event::DeviceEvent::MouseMotion { delta } = event else {
            return;
        };
        let mut repaint_next = false;
        if let Some(host) = self.immediate_host.as_ref()
            && let Ok(mut host) = host.try_borrow_mut()
        {
            for viewport in host.viewports.values_mut() {
                let Some(window) = viewport.window.as_ref() else {
                    continue;
                };
                if window.has_focus()
                    && let Some(egui_winit) = viewport.egui_winit.as_mut()
                    && egui_winit.on_mouse_motion(delta)
                {
                    repaint_next = true;
                }
            }
        }
        if let Some(running) = self.running.as_mut() {
            for viewport in running.viewports.values_mut() {
                let Some(window) = viewport.window.as_ref() else {
                    continue;
                };
                if window.has_focus()
                    && let Some(egui_winit) = viewport.egui_winit.as_mut()
                    && egui_winit.on_mouse_motion(delta)
                {
                    repaint_next = true;
                }
            }
        }
        let result = if repaint_next {
            match self
                .running
                .as_ref()
                .and_then(|r| r.viewports.get(&ViewportId::ROOT))
                .and_then(|viewport| viewport.window.as_ref())
                .map(|window| window.id())
            {
                Some(window_id) => Ok(EventResult::RepaintNext(window_id)),
                None => Ok(EventResult::Wait),
            }
        } else {
            Ok(EventResult::Wait)
        };
        self.handle_event_result(event_loop, result);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            // Woke up to check the repaint schedule.
        }
        self.check_redraw_requests(event_loop);
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        // Control flow is decided by check_redraw_requests.
    }
}

/// Create the egui context with desktop (non-embedded) viewport semantics.
fn create_egui_context() -> Context {
    let egui_ctx = Context::default();
    egui_ctx.set_embed_viewports(false);
    egui_ctx.options_mut(|options| {
        // Allow a second pass so grid-size-dependent layouts can settle.
        options.max_passes = NonZeroUsize::new(2).expect("two is non-zero");
    });
    egui_ctx
}

fn create_immediate_context(parent: &Context, viewport_id: ViewportId) -> Context {
    let context = Context::default();
    context.set_embed_viewports(false);
    context.options_mut(|options| {
        options.max_passes = NonZeroUsize::new(2).expect("two is non-zero");
    });
    context.set_fonts(crate::system_cjk_font_definitions());
    context.set_global_style(parent.global_style());
    context.set_zoom_factor(parent.zoom_factor());

    let repaint_context = parent.clone();
    context.set_request_repaint_callback(move |info| {
        if info.delay.is_zero() {
            repaint_context.request_repaint_of(viewport_id);
        } else {
            repaint_context.request_repaint_after(info.delay);
        }
    });
    context
}

/// The wrapper around [`HostApp`] that `run_native` drives.
struct Wrapper<'app> {
    host: HostApp<'app>,
}

impl<'app> Wrapper<'app> {
    fn new(host: HostApp<'app>) -> Self {
        Self { host }
    }

    fn into_result(self) -> Result<()> {
        self.host.return_result
    }
}

impl ApplicationHandler<UserEvent> for Wrapper<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        event_loop_context::with_event_loop_context(event_loop, || {
            self.host.resumed(event_loop);
        });
    }
    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        event_loop_context::with_event_loop_context(event_loop, || {
            self.host.suspended(event_loop);
        });
    }
    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.host.exiting(event_loop);
    }
    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        event_loop_context::with_event_loop_context(event_loop, || {
            self.host.window_event(event_loop, window_id, event);
        });
    }
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        event_loop_context::with_event_loop_context(event_loop, || {
            self.host.user_event(event_loop, event);
        });
    }
    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        event_loop_context::with_event_loop_context(event_loop, || {
            self.host.device_event(event_loop, device_id, event);
        });
    }
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        event_loop_context::with_event_loop_context(event_loop, || {
            self.host.new_events(event_loop, cause);
        });
    }
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.host.about_to_wait(event_loop);
    }
    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        let _ = event_loop;
    }
}
