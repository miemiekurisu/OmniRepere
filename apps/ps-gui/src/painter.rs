//! Windows-only GDI presentation path for the CPU shell (FRAMEWORK_NOTES.md #26).
//!
//! Why this exists: the content-driven launcher changes its own height from
//! inside an egui pass, so the OS client rectangle is routinely bigger than the
//! rectangle the current frame was rasterized for. Two verified upstream facts
//! turn that gap into a black band:
//!
//! - winit 0.30 registers its window class with `hbrBackground: 0`
//!   (`platform_impl/windows/event_loop.rs::register_window_classes`), so
//!   `DefWindowProc` cannot erase newly exposed client pixels;
//! - softbuffer 0.4 `present_with_damage` (backends/win32.rs) BitBlts only its
//!   own surface rectangle and then calls `ValidateRect(hwnd, NULL)`, marking
//!   the whole window clean - including the pixels it never painted - which
//!   also suppresses the `WM_PAINT` that could have fixed them.
//!
//! So this module does not present a surface. It owns a DIB section per window
//! that always covers the whole client rectangle, presents it with one
//! `BitBlt`, and repaints it from a `WM_PAINT` subclass. Every client pixel
//! therefore comes from something we drew: the current frame, or the panel
//! colour the frame is padded with. CPU only - no GPU, no surface, no swapchain.
//!
//! Off Windows the shell keeps `softbuffer` (see `eframe.rs`); none of this is
//! compiled for other platforms.

use std::collections::HashMap;
use std::ffi::c_void;
use std::slice;
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, FillRect, GetDC, HBITMAP, HBRUSH,
    HDC, MONITOR_DEFAULTTONULL, MonitorFromRect, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GWLP_WNDPROC, GetClientRect, GetWindowLongPtrW,
    SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_DPICHANGED, WM_NCDESTROY,
    WM_PAINT, WM_SIZE,
};

use crate::raster::{FrameBuffer, write_xrgb_padded};

/// How many windows may own a painter at once. The shell has two (launcher and
/// Settings); anything past that is a bug, and a bounded registry turns it into
/// "not presented" instead of unbounded GDI allocation.
const MAX_PAINTERS: usize = 8;
/// Hard bound for one painted surface: 4096x4096 px at 4 bytes = 64 MiB of DIB.
const MAX_PAINT_PIXELS: usize = 16_777_216;

/// Opt-in diagnostics for the GDI presenter (`PS_GUI_TRACE=1`, same switch as
/// `eframe::trace`). A black client band is ambiguous between "never painted"
/// and "painted then covered", so every subclass repaint is traceable.
fn diag_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("PS_GUI_TRACE").is_ok_and(|value| value == "1"))
}

/// Classic window-proc pointer, same shape `winapi.rs` subclasses with.
type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// Is `width` x `height` a size we are willing to allocate a DIB for?
///
/// Rejects zero and anything whose pixel count is unrepresentable or exceeds
/// [`MAX_PAINT_PIXELS`]; the multiply is checked so a huge declared size from a
/// broken `GetClientRect` cannot wrap into a small, allowed product.
#[must_use]
fn size_allowed(width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .is_some_and(|pixels| pixels <= MAX_PAINT_PIXELS)
}

/// Map a DIB pixel `0x00RRGGBB` onto a GDI `COLORREF` (`0x00BBGGRR`).
#[must_use]
const fn colorref_from_xrgb(pixel: u32) -> u32 {
    let red = (pixel >> 16) & 0x00FF;
    let green = (pixel >> 8) & 0x00FF;
    let blue = pixel & 0x00FF;
    (blue << 16) | (green << 8) | red
}

/// The two pad bands a `dst_width` x `dst_height` client shows when the painted
/// surface is only `painted_width` x `painted_height`: the right band and the
/// bottom band. `None` means "no band on that axis".
#[must_use]
fn pad_bands(painted: (u32, u32), dst: (u32, u32)) -> (Option<RECT>, Option<RECT>) {
    let (pw, ph) = (painted.0.min(dst.0), painted.1.min(dst.1));
    let right = if pw < dst.0 {
        Some(RECT {
            left: pw as i32,
            top: 0,
            right: dst.0 as i32,
            bottom: dst.1 as i32,
        })
    } else {
        None
    };
    let bottom = if ph < dst.1 {
        Some(RECT {
            left: 0,
            top: ph as i32,
            right: dst.0 as i32,
            bottom: dst.1 as i32,
        })
    } else {
        None
    };
    (right, bottom)
}

/// A DIB section big enough for the last known client rectangle.
struct Painter {
    bitmap: HBITMAP,
    pixels: *mut u32,
    width: u32,
    height: u32,
    /// Panel colour the surface is padded with, as a DIB pixel `0x00RRGGBB`.
    clear: u32,
}

// SAFETY: `Painter` owns only a DIB-section handle plus the pixel pointer GDI
// handed out for it, and that section stays valid for any caller until
// `DeleteObject`. No device context is stored: the memory DC a blit needs is
// created and destroyed inside one call, and every registry access runs under
// the registry mutex, so two threads can never select the bitmap at once. In
// practice all calls come from the UI thread; `Send` exists so the registry can
// live in a `Mutex`.
unsafe impl Send for Painter {}

impl Painter {
    /// Allocate a `width` x `height` DIB section filled with `clear`.
    ///
    /// Returns `None` without allocating for a zero or over-bound size, so a
    /// bogus size can never drive a huge allocation.
    fn new(width: u32, height: u32, clear: u32) -> Option<Self> {
        if !size_allowed(width, height) {
            return None;
        }
        let pixels = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: i32::try_from(width).ok()?,
                // Negative height = top-down rows, i.e. row 0 is the top of the
                // window, which is what the rasterizer produces.
                biHeight: -i32::try_from(height).ok()?,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                // Uncompressed 32 bpp needs no palette, no size hint and no
                // resolution, so the remaining header fields stay zero.
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = core::ptr::null_mut();
        // SAFETY: `info` is a fully initialized BITMAPINFO and `bits` is a
        // writable out-parameter that outlives the call; GDI only writes
        // through both pointers.
        let bitmap = unsafe {
            CreateDIBSection(
                core::ptr::null_mut(),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                core::ptr::null_mut(),
                0,
            )
        };
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                // SAFETY: `bitmap` is the handle GDI just returned.
                unsafe {
                    DeleteObject(bitmap);
                }
            }
            return None;
        }
        let ptr = bits.cast::<u32>();
        // SAFETY: GDI backs an uncompressed 32 bpp section of these dimensions
        // with exactly `pixels` 32-bit values.
        let surface = unsafe { slice::from_raw_parts_mut(ptr, pixels) };
        surface.fill(clear);
        Some(Self {
            bitmap,
            pixels: ptr,
            width,
            height,
            clear,
        })
    }

    /// The painted pixels, or `None` when the stored size does not match the
    /// allocation bound it was created under.
    fn surface(&mut self) -> Option<&mut [u32]> {
        let count = usize::try_from(self.width)
            .ok()?
            .checked_mul(usize::try_from(self.height).ok()?)?;
        if count > MAX_PAINT_PIXELS {
            return None;
        }
        // SAFETY: `pixels` owns `width * height` u32 values (see `new`) and
        // `self` is mutably borrowed, so this slice is the only live alias.
        Some(unsafe { slice::from_raw_parts_mut(self.pixels, count) })
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateDIBSection` and is deleted once,
        // because a `Painter` is owned by the registry and removed from it
        // before dropping. The pixel pointer belongs to the section, not to us.
        unsafe {
            DeleteObject(self.bitmap);
        }
    }
}

/// Bounded per-window registry, keyed by `HWND` as an integer.
#[derive(Default)]
struct Registry {
    painters: HashMap<isize, Painter>,
    old_procs: HashMap<isize, WndProc>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

/// Lock the registry, tolerating a poisoned mutex: one panicking paint path
/// must not take the whole UI down on the next message.
fn locked() -> MutexGuard<'static, Registry> {
    registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---------------------------------------------------------------------------
// presentation
// ---------------------------------------------------------------------------

/// The client rectangle of `hwnd` in physical pixels, or `None` when it cannot
/// be read or is empty.
unsafe fn client_rect(hwnd: HWND) -> Option<(u32, u32)> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rect` is a writable `RECT` that outlives the call and `hwnd` is
    // live for the duration (both callers hold it from a window procedure or a
    // freshly created window). `GetClientRect` only writes through the pointer.
    if unsafe { GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let width = u32::try_from(rect.right.saturating_sub(rect.left)).ok()?;
    let height = u32::try_from(rect.bottom.saturating_sub(rect.top)).ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// Blit the whole painted surface into `hdc` and fill every band `dst` shows
/// beyond that surface with the pad colour.
///
/// `hdc` must address a client area (a `GetDC` DC, or a memory DC a test
/// selected its own DIB into), which is why the blit starts at (0, 0) and why
/// no `dst` offset exists. The memory DC holding the DIB lives only for this
/// call: caching one would pin a device handle across the window procedure for
/// no measurable gain.
unsafe fn blit_client(hdc: HDC, painter: &Painter, dst: (u32, u32)) -> bool {
    // `copied` is a component-wise minimum, so the blit never reads past the
    // DIB and GDI clips whatever exceeds the destination.
    let copied = (painter.width.min(dst.0), painter.height.min(dst.1));
    let (Ok(bw), Ok(bh)) = (i32::try_from(copied.0), i32::try_from(copied.1)) else {
        return false;
    };
    // SAFETY: `hdc` is live for the duration of this call (caller contract);
    // `CreateCompatibleDC` only inspects the device that DC refers to.
    let mem = unsafe { CreateCompatibleDC(hdc) };
    if mem.is_null() {
        return false;
    }
    // SAFETY: `mem` is a fresh memory DC and `painter.bitmap` a live bitmap
    // handle owned by the registry. The object GDI selected into `mem` is
    // selected back before `DeleteDC`, which is what GDI requires.
    let previous = unsafe { SelectObject(mem, painter.bitmap) };
    // SAFETY: both DCs are live, the source rectangle lies inside the DIB
    // (`copied` bounds it), and `SRCCOPY` consults no palette.
    let blitted = unsafe { BitBlt(hdc, 0, 0, bw, bh, mem, 0, 0, SRCCOPY) };
    // SAFETY: `previous` is exactly what `SelectObject` returned for `mem`.
    unsafe {
        SelectObject(mem, previous);
        DeleteDC(mem);
    }
    if blitted == 0 {
        return false;
    }
    let (right, bottom) = pad_bands(copied, dst);
    let mut ok = true;
    for band in right.into_iter().chain(bottom) {
        // SAFETY: `hdc` is live; the brush is created and deleted inside this
        // iteration and `band` is only read by `FillRect`.
        unsafe {
            let brush: HBRUSH = CreateSolidBrush(colorref_from_xrgb(painter.clear));
            if brush.is_null() {
                ok = false;
            } else {
                let filled = FillRect(hdc, &band, brush);
                DeleteObject(brush);
                if filled == 0 {
                    ok = false;
                }
            }
        }
    }
    ok
}

/// Blit one or more already-painted rectangles from the DIB to a client DC.
/// An empty list means the caller did not have damage metadata and repaints
/// everything. No padding is done: damage rectangles always intersect the
/// rasterized frame, and `present` only stores pixels it actually wrote.
unsafe fn blit_damage(hdc: HDC, painter: &Painter, dst: (u32, u32), damage: &[RECT]) -> bool {
    if damage.is_empty() {
        // SAFETY: only argument forwarding; see `blit_client`.
        return unsafe { blit_client(hdc, painter, dst) };
    }
    // SAFETY: `hdc` is live for the duration of this call (caller contract);
    // the memory DC and bitmap selection are restored before this returns.
    let mem = unsafe { CreateCompatibleDC(hdc) };
    if mem.is_null() {
        return false;
    }
    // SAFETY: `mem` is a fresh memory DC and `painter.bitmap` is live.
    let previous = unsafe { SelectObject(mem, painter.bitmap) };
    let mut ok = true;
    for rect in damage {
        let left = rect.left.max(0);
        let top = rect.top.max(0);
        let width = rect.right.saturating_sub(left);
        let height = rect.bottom.saturating_sub(top);
        if width == 0 || height == 0 {
            continue;
        }
        let right = left
            .saturating_add(width)
            .min(painter.width as i32)
            .min(dst.0 as i32);
        let bottom = left
            .saturating_add(height)
            .min(painter.height as i32)
            .min(dst.1 as i32);
        let width = right - left;
        let height = bottom - top;
        if width == 0 || height == 0 {
            continue;
        }
        // GDI clips the destination, but this check also keeps the source
        // rectangle inside the DIB before handing coordinates to BitBlt.
        if left >= painter.width as i32
            || top >= painter.height as i32
            || left >= dst.0 as i32
            || top >= dst.1 as i32
        {
            continue;
        }
        // SAFETY: both DCs are live and the source rectangle is bounded by the
        // DIB dimensions checked above.
        if unsafe { BitBlt(hdc, left, top, width, height, mem, left, top, SRCCOPY) } == 0 {
            ok = false;
        }
    }
    // SAFETY: `previous` is exactly what `SelectObject` returned for `mem`.
    unsafe {
        SelectObject(mem, previous);
        DeleteDC(mem);
    }
    ok
}

/// Paint one frame into `hwnd`'s client area.
///
/// The surface covers `max(frame, client)`: winit's cached size can lag the OS
/// client rectangle, and the client can also be larger than the frame when the
/// content-driven launcher height is applied after the egui pass. Either way
/// every client pixel ends up painted by us - with frame content, or with the
/// panel colour the frame is padded with.
///
/// Returns the rectangle now covered, or `None` when nothing was painted (null
/// handle, a size outside [`MAX_PAINT_PIXELS`], or a full registry).
pub fn present(
    hwnd: isize,
    frame: &FrameBuffer,
    client: (u32, u32),
    clear: u32,
    damage: &[RECT],
) -> Option<(u32, u32)> {
    if hwnd == 0 {
        return None;
    }
    let (Ok(frame_w), Ok(frame_h)) = (u32::try_from(frame.width), u32::try_from(frame.height))
    else {
        return None;
    };
    let target = (frame_w.max(client.0), frame_h.max(client.1));
    if !size_allowed(target.0, target.1) {
        return None;
    }
    let mut reg = locked();
    if !reg.painters.contains_key(&hwnd) && reg.painters.len() >= MAX_PAINTERS {
        return None;
    }
    let stale = reg
        .painters
        .get(&hwnd)
        .is_none_or(|painter| painter.width != target.0 || painter.height != target.1);
    if stale {
        // Inserting replaces the old entry, and the replacement drops the
        // previous DIB section exactly once.
        reg.painters
            .insert(hwnd, Painter::new(target.0, target.1, clear)?);
    }
    let painted = {
        let painter = reg.painters.get_mut(&hwnd)?;
        let size = (painter.width, painter.height);
        let surface = painter.surface()?;
        let (Ok(w), Ok(h)) = (usize::try_from(size.0), usize::try_from(size.1)) else {
            return None;
        };
        let damage_written = !damage.is_empty()
            && damage.iter().all(|rect| {
                let left = usize::try_from(rect.left.max(0)).unwrap_or(usize::MAX);
                let top = usize::try_from(rect.top.max(0)).unwrap_or(usize::MAX);
                let right = usize::try_from(rect.right.max(0)).unwrap_or(usize::MAX);
                let bottom = usize::try_from(rect.bottom.max(0)).unwrap_or(usize::MAX);
                frame.write_xrgb_rect(surface, w, (left, top, right, bottom))
            });
        if !damage_written {
            if size == (frame_w, frame_h) {
                // The usual case: the surface is exactly the frame, so the tight
                // swizzle loop writes every pixel and no padding pass is needed.
                frame.write_xrgb(surface);
            } else {
                write_xrgb_padded(frame, surface, w, h, clear);
            }
        }
        painter.clear = clear;
        size
    };
    let Some(painter) = reg.painters.get(&hwnd) else {
        return Some(painted);
    };
    // SAFETY: `hwnd` is a window handle owned by the caller and the DC is
    // released on every path; the blit only borrows the bitmap handle.
    unsafe {
        let dc = GetDC(hwnd as HWND);
        if !dc.is_null() {
            blit_damage(dc, painter, painted, damage);
            ReleaseDC(hwnd as HWND, dc);
        }
    }
    Some(painted)
}

/// Repaint `hwnd`'s whole client area from the surface already in the registry,
/// padding whatever the surface does not reach.
///
/// Deliberately allocation-free and egui-free: one `GetClientRect`, one `GetDC`,
/// one `BitBlt` and at most two `FillRect`s. It runs from the window procedure,
/// where running another layout pass would be both wrong and re-entrant.
unsafe fn repaint_client(hwnd: HWND) -> bool {
    // SAFETY: `hwnd` is live for the duration of this call, which is the whole
    // contract `client_rect` needs.
    let Some(dst) = (unsafe { client_rect(hwnd) }) else {
        return false;
    };
    let reg = locked();
    let Some(painter) = reg.painters.get(&(hwnd as isize)) else {
        if diag_on() {
            eprintln!(
                "painter trace: repaint hwnd={:#x} client={dst:?} NO PAINTER",
                hwnd as isize
            );
        }
        return false;
    };
    if diag_on() {
        eprintln!(
            "painter trace: repaint hwnd={:#x} client={}x{} surface={}x{} clear={:#010x}",
            hwnd as isize, dst.0, dst.1, painter.width, painter.height, painter.clear
        );
    }
    // SAFETY: `hwnd` is live (this is only ever called from inside the window's
    // own message handling); the DC is released on every path.
    unsafe {
        let dc = GetDC(hwnd);
        if dc.is_null() {
            return false;
        }
        let ok = blit_client(dc, painter, dst);
        ReleaseDC(hwnd, dc);
        ok
    }
}

/// Cover a client area that grew *after* the last [`present`].
///
/// The content-driven launcher height reaches the OS through
/// `egui_winit::process_viewport_commands`, which runs after the paint pass, so
/// for one frame the client rectangle is taller than the region the last blit
/// covered. Cheap enough to call every frame; a no-op when the surface already
/// covers the client area.
#[must_use]
pub fn cover_growth(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: `hwnd` comes from a live winit window; `client_rect` only reads
    // through a stack `RECT`.
    let Some(client) = (unsafe { client_rect(hwnd as HWND) }) else {
        return false;
    };
    let grew = {
        let reg = locked();
        reg.painters
            .get(&hwnd)
            .is_some_and(|painter| painter.width < client.0 || painter.height < client.1)
    };
    if !grew {
        return false;
    }
    // SAFETY: see `repaint_client`.
    unsafe { repaint_client(hwnd as HWND) }
}

/// How many windows the painter currently owns. Diagnostics only.
#[must_use]
pub fn registered() -> usize {
    locked().painters.len()
}
// ---------------------------------------------------------------------------
// window-proc subclass
// ---------------------------------------------------------------------------

/// Subclass `hwnd` so exposed client pixels are always repainted by us.
///
/// Idempotent, and bounded to [`MAX_PAINTERS`] windows: the shell has two
/// (launcher and Settings), so anything else means a leaked window.
pub fn install(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let mut reg = locked();
    if reg.old_procs.contains_key(&hwnd) || reg.old_procs.len() >= MAX_PAINTERS {
        return;
    }
    let previous = unsafe { GetWindowLongPtrW(hwnd as HWND, GWLP_WNDPROC) };
    if previous == 0 {
        // Either the window has no window proc we may chain, or the call failed.
        // A function pointer is never null, so transmuting 0 into one would be
        // instant UB - refuse to subclass and let softbuffer-less presentation
        // degrade to "no repaint on WM_PAINT" instead.
        return;
    }
    // SAFETY: `hwnd` is a window this process just created, `previous` is a
    // nonzero window-proc address that came out of the window itself, and
    // `isize` and `WndProc` have the same size. The entry lives no longer than
    // the window because `WM_NCDESTROY` removes it.
    let old = unsafe { std::mem::transmute::<isize, WndProc>(previous) };
    reg.old_procs.insert(hwnd, old);
    // SAFETY: `subclass` is a top-level `extern "system"` fn with a stable
    // address; the window belongs to this process and was created on this very
    // thread (subclassing another thread's window is the unsupported case); and
    // the previous proc is stored above and forwarded for every message.
    unsafe {
        SetWindowLongPtrW(hwnd as HWND, GWLP_WNDPROC, subclass as *const () as isize);
    }
    if diag_on() {
        eprintln!("painter trace: subclass installed on hwnd={:#x}", hwnd);
    }
}

/// Drop everything we hold for a window that is going away.
///
/// The window proc is deliberately *not* restored. At `WM_NCDESTROY` another
/// subclass may already be chained on top of ours
/// (`winapi::install_launcher_no_drag` lives on the same root window), so
/// writing our stored proc back would uninstall that one and re-point the
/// window at a proc nobody owns any more. Nothing can reach the proc after this
/// message, so releasing the GDI memory is all that is left to do.
fn forget(hwnd: isize) {
    let mut reg = locked();
    reg.painters.remove(&hwnd);
    reg.old_procs.remove(&hwnd);
}

/// The subclass itself (classic `SetWindowLongPtrW` chain, the same pattern
/// `winapi::no_drag_subclass` uses on this window).
unsafe extern "system" fn subclass(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Look the previous proc up under a lock we release immediately: forwarding
    // runs winit's handler, which dispatches `RedrawRequested` re-entrantly and
    // that path paints (and therefore locks the registry). The guard must be
    // gone before we forward.
    let old = locked().old_procs.get(&(hwnd as isize)).copied();
    let suggested_rect = if msg == WM_DPICHANGED && lparam != 0 {
        // SAFETY: Windows passes `WM_DPICHANGED` a pointer to a caller-owned
        //        `RECT` that remains valid for this synchronous message.
        Some(unsafe { *(lparam as *const RECT) })
    } else {
        None
    };
    let result = match old {
        // SAFETY: `old` is the proc that was installed when `install` ran for
        // this window; we are inside one of that window's messages, so both the
        // window and its previous proc are still live.
        Some(old) => unsafe { CallWindowProcW(Some(old), hwnd, msg, wparam, lparam) },
        // Unreachable in practice (the registry is the only installer). Without
        // the chain the least damaging answer is the default handler, not a
        // made-up result, because swallowing `WM_PAINT` would wedge the window.
        None => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };
    if let Some(suggested_rect) = suggested_rect {
        // winit 0.30 recomputes the destination and can nudge the window back
        // toward the source monitor before its own `SetWindowPos`. MSDN makes
        // the `lParam` rect authoritative, so apply it once the winit handler
        // has consumed the scale change. Reapplying the same rect is harmless
        // when the move has already landed.
        let new_dpi = (wparam & 0xffff) as u32;
        // SAFETY: `hwnd` is a live window and `GetDpiForWindow` only reads it.
        if new_dpi > 0 && unsafe { GetDpiForWindow(hwnd) } == new_dpi {
            let monitor = unsafe { MonitorFromRect(&suggested_rect, MONITOR_DEFAULTTONULL) };
            if !monitor.is_null() {
                // SAFETY: `hwnd` is live and `suggested_rect` is the OS-provided
                //        authoritative rect for this DPI transition.
                unsafe {
                    SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        suggested_rect.left,
                        suggested_rect.top,
                        suggested_rect
                            .right
                            .saturating_sub(suggested_rect.left)
                            .max(1),
                        suggested_rect
                            .bottom
                            .saturating_sub(suggested_rect.top)
                            .max(1),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }
    match msg {
        // After the forward the update region is already validated, which is
        // exactly why the repaint uses `GetDC`: a `BeginPaint` here would hand
        // back an empty rectangle. `WM_SIZE` is the reliable notification for
        // the content-driven height change - the enlarged client area can be
        // shown to the user without a `WM_PAINT` we would ever get to act on.
        WM_SIZE if diag_on() => {
            eprintln!("painter trace: WM_SIZE hwnd={:#x}", hwnd as isize);
            unsafe {
                repaint_client(hwnd);
            }
        }
        WM_PAINT | WM_SIZE => {
            // SAFETY: we are inside this window's own message handling, so
            // `hwnd` is a live window for the whole repaint.
            unsafe {
                repaint_client(hwnd);
            }
        }
        WM_NCDESTROY => forget(hwnd as isize),
        _ => {}
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The registry is process-global, so the tests that touch it run one at a
    /// time. Poison is tolerated: a failing assertion must not cascade.
    fn serial() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A 2x2 frame with four distinct, recognizable pixels.
    fn frame_2x2() -> FrameBuffer {
        FrameBuffer {
            width: 2,
            height: 2,
            data: vec![
                0xFF, 0x00, 0x00, 0xFF, // red
                0x00, 0xFF, 0x00, 0xFF, // green
                0x00, 0x00, 0xFF, 0xFF, // blue
                0x12, 0x34, 0x56, 0xFF, // mixed
            ],
        }
    }

    #[test]
    fn colorref_from_xrgb_swaps_bytes_and_drops_high() {
        assert_eq!(colorref_from_xrgb(0x0012_3456), 0x0056_3412);
        assert_eq!(colorref_from_xrgb(0xAABB_CCDD), 0x00DD_CCBB);
        assert_eq!(colorref_from_xrgb(0x00FF_0000), 0x0000_00FF);
        assert_eq!(colorref_from_xrgb(0), 0);
    }

    #[test]
    fn size_allowed_rejects_zero_sides() {
        assert!(!size_allowed(0, 0));
        assert!(!size_allowed(0, 64));
        assert!(!size_allowed(64, 0));
    }

    #[test]
    fn size_allowed_accepts_smallest_and_bound() {
        assert!(size_allowed(1, 1));
        assert!(size_allowed(4096, 4096));
        assert!(size_allowed(1, 4096));
    }

    #[test]
    fn size_allowed_rejects_just_past_bound() {
        assert!(!size_allowed(4096, 4097));
        assert!(!size_allowed(4097, 4096));
    }

    #[test]
    fn size_allowed_does_not_wrap_on_huge_sides() {
        // 1 x u32::MAX would be ~4e9 pixels if the multiply wrapped into a
        // `u32`; the checked `usize` multiply must see the real number.
        assert!(!size_allowed(1, u32::MAX));
        assert!(!size_allowed(u32::MAX, 1));
        assert!(!size_allowed(u32::MAX, u32::MAX));
    }
    /// A top-down 32 bpp `BITMAPINFO` for a destination DIB of `w` x `-h`.
    fn dib_info(w: i32, h: i32) -> BITMAPINFO {
        BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// windows-sys `RECT` implements neither `Debug` nor `PartialEq`, so bands
    /// are compared as plain tuples.
    fn band(rect: Option<RECT>) -> Option<(i32, i32, i32, i32)> {
        rect.map(|r| (r.left, r.top, r.right, r.bottom))
    }

    #[test]
    fn pad_bands_reports_no_band_for_exact_fit() {
        assert_eq!(band(pad_bands((64, 32), (64, 32)).0), None);
        assert_eq!(band(pad_bands((64, 32), (64, 32)).1), None);
        assert_eq!(band(pad_bands((64, 32), (32, 16)).0), None);
        assert_eq!(band(pad_bands((64, 32), (32, 16)).1), None);
    }

    #[test]
    fn pad_bands_reports_right_and_bottom_separately() {
        let (right, bottom) = pad_bands((10, 4), (16, 4));
        assert_eq!(band(right), Some((10, 0, 16, 4)));
        assert_eq!(band(bottom), None);

        let (right, bottom) = pad_bands((10, 4), (10, 9));
        assert_eq!(band(right), None);
        assert_eq!(band(bottom), Some((0, 4, 10, 9)));
    }

    #[test]
    fn pad_bands_clips_painted_to_dst() {
        // A surface bigger than the destination must not invent a band with
        // negative or inverted coordinates.
        let (right, bottom) = pad_bands((100, 100), (10, 20));
        assert_eq!(band(right), None);
        assert_eq!(band(bottom), None);
    }

    #[test]
    fn painter_new_rejects_sizes_it_may_not_allocate() {
        assert!(Painter::new(0, 0, 0).is_none());
        assert!(Painter::new(0, 8, 0).is_none());
        assert!(Painter::new(8, 0, 0).is_none());
        assert!(Painter::new(1, u32::MAX, 0).is_none());
        assert!(Painter::new(u32::MAX, u32::MAX, 0).is_none());
    }

    #[test]
    fn painter_new_fills_surface_with_clear() {
        let clear = 0x0021_4365;
        let mut painter = Painter::new(4, 3, clear).expect("4x3 is inside the bound");
        assert_eq!((painter.width, painter.height), (4, 3));
        let surface = painter.surface().expect("size matches the allocation");
        assert_eq!(surface.len(), 12);
        assert!(surface.iter().all(|&px| px == clear));
    }

    #[test]
    fn painter_surface_refuses_size_beyond_bound() {
        let mut painter = Painter::new(2, 2, 0).expect("2x2");
        // A stored size that no longer matches any allowed allocation must make
        // `surface()` refuse rather than hand out an out-of-range slice.
        painter.width = 4096;
        painter.height = 4097;
        assert!(painter.surface().is_none());
    }

    #[test]
    fn present_rejects_null_hwnd_without_touching_registry() {
        let _serial = serial();
        let before = registered();
        assert_eq!(present(0, &frame_2x2(), (8, 8), 0, &[]), None);
        assert_eq!(registered(), before);
    }

    #[test]
    fn present_rejects_oversize_target() {
        let _serial = serial();
        let frame = FrameBuffer {
            width: 1,
            height: usize::try_from(u32::MAX).unwrap_or(usize::MAX),
            data: Vec::new(),
        };
        assert_eq!(present(1, &frame, (1, 1), 0, &[]), None);
    }

    #[test]
    fn present_and_cover_growth_tolerate_a_dead_handle() {
        let _serial = serial();
        // `1` is never a valid HWND: `GetDC` must fail and nothing may panic or
        // leak. The registry entry is released again at the end of the test.
        assert_eq!(
            present(1, &frame_2x2(), (4, 4), 0x00FF_00FF, &[]),
            Some((4, 4))
        );
        assert_eq!(registered(), 1);
        assert!(!cover_growth(1));
        assert!(!cover_growth(0));
        forget(1);
        assert_eq!(registered(), 0);
    }

    #[test]
    fn refresh_paths_for_unknown_windows_are_no_ops() {
        let _serial = serial();
        let before = registered();
        forget(-1);
        install(0);
        assert_eq!(registered(), before);
    }

    #[test]
    fn install_rejects_a_bogus_handle_without_growing_the_registry() {
        let _serial = serial();
        let before = registered();
        // Not a window in this process: `GetWindowLongPtrW` fails or returns a
        // proc we must not chain, so nothing may be registered.
        install(-7);
        assert_eq!(registered(), before);
        assert_eq!(locked().old_procs.get(&-7), None);
    }

    #[test]
    fn blit_client_copies_frame_and_fills_both_bands() {
        // A destination DIB we own stands in for the window: same 32 bpp GDI
        // path, no window, no event loop, no risk to the user's desktop.
        let clear = 0x0020_4060;
        // Distinct from `painter.clear` so pixels padded by the rasterizer can
        // never be mistaken for pixels filled by GDI.
        let surface_pad = 0x0011_2233;
        let info = dib_info(6, -4);
        let mut bits: *mut c_void = core::ptr::null_mut();
        // SAFETY: `info` is initialized and `bits` is a writable out-parameter
        // that outlives the call.
        let dest = unsafe {
            CreateDIBSection(
                core::ptr::null_mut(),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                core::ptr::null_mut(),
                0,
            )
        };
        assert!(!dest.is_null() && !bits.is_null());
        // SAFETY: a null DC means "the default screen device", which is what a
        // device-independent DIB is compatible with; `mem` is deleted below and
        // the stock bitmap is selected back first.
        let mem = unsafe { CreateCompatibleDC(core::ptr::null_mut()) };
        assert!(!mem.is_null());
        let stock = unsafe { SelectObject(mem, dest) };
        assert!(!stock.is_null());

        let mut painter = Painter::new(4, 2, clear).expect("4x2");
        let frame = frame_2x2();
        {
            let surface = painter.surface().expect("4x2 surface");
            write_xrgb_padded(&frame, surface, 4, 2, surface_pad);
        }
        // SAFETY: `mem` is live, `painter` owns a valid bitmap, and the
        // destination is 6x4 so the 4x2 surface leaves one right band and one
        // bottom band to fill.
        let ok = unsafe { blit_client(mem, &painter, (6, 4)) };
        assert!(ok);

        // SAFETY: GDI backs a 6x4 32 bpp section with 24 u32 values.
        let px = unsafe { slice::from_raw_parts(bits.cast::<u32>(), 24) };
        // A BI_RGB 32 bpp DIB holds one pixel as the word `0x00RRGGBB`: stored
        // little-endian that is the B,G,R byte order GDI expects. The mixed pixel
        // is the only one that can tell that round trip from a byte swap.
        assert_eq!(px[0], 0x00FF_0000);
        assert_eq!(px[1], 0x0000_FF00);
        // Row 1 of the frame lands on destination row 1, i.e. index 6 + x.
        assert_eq!(px[6], 0x0000_00FF);
        assert_eq!(px[7], 0x0012_3456);
        // The frame is only 2x2, so columns 2..4 of the surface carry the
        // rasterizer's own pad - not frame content, and not the GDI fill either.
        assert_eq!(px[2], surface_pad);
        assert_eq!(px[3], surface_pad);
        assert_eq!(px[8], surface_pad);
        assert_eq!(px[9], surface_pad);
        // Right band: destination columns 4..6 of every row, filled by
        // `FillRect` from `painter.clear`.
        assert_eq!(px[4], clear);
        assert_eq!(px[5], clear);
        assert_eq!(px[10], clear);
        // The one COLORREF round trip in the module: without the swap in
        // `colorref_from_xrgb` the band would read 0x0060_4020.
        assert_ne!(px[4], 0x0060_4020);
        // Bottom band: rows 2..4 are all `clear`, including the columns the
        // surface was wide enough to reach.
        assert!(px[12..].iter().all(|&v| v == clear));
        // And nothing in the destination may be the black of fresh memory.
        assert!(!px.contains(&0));

        // SAFETY: `stock` is the object originally selected into `mem`; both
        // handles were created by this test.
        unsafe {
            SelectObject(mem, stock);
            DeleteDC(mem);
            DeleteObject(dest);
        }
    }

    #[test]
    fn blit_client_exact_fit_fills_nothing_extra() {
        let info = dib_info(2, -2);
        let mut bits: *mut c_void = core::ptr::null_mut();
        // SAFETY: as above - initialized `info`, writable `bits`.
        let dest = unsafe {
            CreateDIBSection(
                core::ptr::null_mut(),
                &info,
                DIB_RGB_COLORS,
                &mut bits,
                core::ptr::null_mut(),
                0,
            )
        };
        assert!(!dest.is_null() && !bits.is_null());
        // SAFETY: `mem` is deleted at the end and the stock bitmap restored.
        let mem = unsafe { CreateCompatibleDC(core::ptr::null_mut()) };
        let stock = unsafe { SelectObject(mem, dest) };

        let mut painter = Painter::new(2, 2, 0x00AA_BBCC).expect("2x2");
        {
            let surface = painter.surface().expect("2x2 surface");
            write_xrgb_padded(&frame_2x2(), surface, 2, 2, 0x00AA_BBCC);
        }
        // SAFETY: exact 2x2 fit, so `pad_bands` must produce no band at all.
        let ok = unsafe { blit_client(mem, &painter, (2, 2)) };
        assert!(ok);
        // SAFETY: 2x2 32 bpp = 4 pixels.
        let px = unsafe { slice::from_raw_parts(bits.cast::<u32>(), 4) };
        assert_eq!(px, [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0x0012_3456]);

        // SAFETY: `stock` belongs to `mem`; both handles are ours.
        unsafe {
            SelectObject(mem, stock);
            DeleteDC(mem);
            DeleteObject(dest);
        }
    }
}
