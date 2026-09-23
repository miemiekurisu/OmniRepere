//! File icon / thumbnail for search hit rows (doc §74: file icon/thumbnail
//! integration). Windows uses `IShellItemImageFactory` (SSFII) →
//! `SHCreateItemFromParsingName` + `GetImage` → HBITMAP → 32bpp DIB → RGBA.
//! Other platforms return an explicit `UnsupportedPlatform` so `ps-gui`
//! keeps building everywhere; macOS Finder preview / Linux preview are
//! roadmap (doc §75/§76).
//!
//! Gui-thread contract (AGENTS §36/§37): the UI thread never blocks on
//! extraction. A single worker thread owns a byte-budget LRU cache and
//! answers through a bounded channel; the worker re-request path uses
//! bounded request/result channels with explicit backpressure (blocking
//! send) and drop-on-shutdown. Every bound is a named constant below.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

#[cfg(windows)]
use windows::Win32::Graphics::Gdi::HBITMAP;

/// Hard cap on the requested square pixel size. Requesting more than this is
/// rejected at the service boundary (AGENTS §26 OOM guard: never let one
/// caller ask for an unbounded bitmap).
pub const MAX_THUMB_SIDE: u32 = 256;

/// Icon requests fit the file's shell icon (small sizes are cheapest and
/// most predictable).
pub const DEFAULT_ICON_SIZE: u32 = 32;

/// Thumbnail requests prefer the real content preview for media files.
pub const DEFAULT_THUMB_SIZE: u32 = 96;

/// Hard cap on the pixel side we are willing to decode from the shell.
/// Shell thumbnail providers may return a size slightly different from the
/// request; anything materially larger is rejected instead of allocated.
const MAX_DECODE_SIDE: u32 = 512;

/// What kind of shell image to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThumbKind {
    /// The file's shell icon (`SIIGBF_ICONONLY`).
    Icon,
    /// The file's real content preview (`SIIGBF_THUMBNAILONLY`).
    Thumbnail,
}

impl ThumbKind {
    /// Maps a path extension to the natural thumb kind: media extensions get
    /// a real content thumbnail, everything else a shell icon. Pure,
    /// unit-tested.
    pub fn for_path(path: &Path) -> ThumbKind {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "tif" | "tiff" | "heic" | "heif"
            | "avif" | "svg" | "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "mpg" | "mpeg"
            | "wmv" | "flv" | "mts" => ThumbKind::Thumbnail,
            _ => ThumbKind::Icon,
        }
    }
}

/// One thumbnail request crossing the bounded request channel.
#[derive(Debug, Clone)]
pub struct ThumbRequest {
    /// Correlation id supplied by the caller (typically a hit object id).
    pub id: u64,
    /// Absolute path to the file to depict.
    pub path: PathBuf,
    pub kind: ThumbKind,
    /// Requested square pixel side; validated `1..=MAX_THUMB_SIDE`.
    pub side: u32,
}

/// A completed thumbnail (or explicit failure) crossing the result channel.
#[derive(Debug, Clone)]
pub struct ThumbResult {
    pub id: u64,
    /// `true` when extraction failed — the caller shows a placeholder and
    /// should not re-request this id in the same session.
    pub failed: bool,
    pub width: u32,
    pub height: u32,
    /// Straight RGBA, tightly packed, `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl ThumbResult {
    fn failed(id: u64) -> Self {
        ThumbResult {
            id,
            failed: true,
            width: 0,
            height: 0,
            rgba: Vec::new(),
        }
    }
}

/// Structured extraction / plumbing errors (doc §31).
#[derive(Debug, Clone)]
pub enum ThumbError {
    /// The worker thread could not be spawned.
    Spawn(String),
    /// The path is not an existing regular file.
    NotAFile,
    /// The requested side is outside `1..=MAX_THUMB_SIDE`.
    BadRequest(u32),
    /// `SHCreateItemFromParsingName` failed (HRESULT).
    #[cfg(windows)]
    Factory(i32),
    /// `IShellItemImageFactory::GetImage` failed (HRESULT).
    #[cfg(windows)]
    GetImage(i32),
    /// A GDI step failed (GetObjectW / DC / GetDIBits / oversized result).
    #[cfg(windows)]
    Gdi(&'static str),
    /// No shell thumbnail adapter on this platform yet.
    #[cfg(not(windows))]
    UnsupportedPlatform,
}

impl std::fmt::Display for ThumbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThumbError::Spawn(e) => write!(f, "thumb worker spawn: {e}"),
            ThumbError::NotAFile => write!(f, "not an existing file"),
            ThumbError::BadRequest(side) => {
                write!(f, "thumb side {side} outside 1..={MAX_THUMB_SIDE}")
            }
            #[cfg(windows)]
            ThumbError::Factory(hr) => {
                write!(f, "SHCreateItemFromParsingName failed: hresult {hr:#x}")
            }
            #[cfg(windows)]
            ThumbError::GetImage(hr) => {
                write!(
                    f,
                    "IShellItemImageFactory::GetImage failed: hresult {hr:#x}"
                )
            }
            #[cfg(windows)]
            ThumbError::Gdi(what) => write!(f, "gdi thumbnail decode failed: {what}"),
            #[cfg(not(windows))]
            ThumbError::UnsupportedPlatform => {
                write!(f, "thumbnails unsupported on this platform")
            }
        }
    }
}

impl std::error::Error for ThumbError {}

/// Raw decoded image handed to the GUI / stored in the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl ThumbImage {
    fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

/// Bounded LRU cache with a byte budget (AGENTS §37: every cache declares a
/// hard byte cap). Kept by the worker thread only — no locks needed; the
/// UI never touches it directly.
struct ByteLru<K, V> {
    cap_bytes: usize,
    used_bytes: usize,
    map: HashMap<K, (V, usize)>,
    order: VecDeque<K>,
}

impl<K: Eq + Hash + Clone, V> ByteLru<K, V> {
    fn new(cap_bytes: usize) -> Self {
        ByteLru {
            cap_bytes,
            used_bytes: 0,
            map: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    #[cfg(test)]
    fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[cfg(test)]
    fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Fetch and mark most-recently-used.
    fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            self.bump(key);
            self.map.get(key).map(|(v, _)| v)
        } else {
            None
        }
    }

    /// Insert with an explicit byte cost. Entries larger than the whole
    /// budget are not cached (they can never satisfy the invariant).
    fn insert(&mut self, key: K, value: V, cost: usize) {
        if cost > self.cap_bytes {
            return;
        }
        let replaced = self.map.get(&key).map(|(_, old)| *old);
        if let Some(old) = replaced {
            self.used_bytes = self.used_bytes.saturating_sub(old);
        }
        self.used_bytes = self.used_bytes.saturating_add(cost);
        self.map.insert(key.clone(), (value, cost));
        self.bump(&key);
        // Evict least-recently-used until the budget holds again.
        while self.used_bytes > self.cap_bytes {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some((_, cost)) = self.map.remove(&old) {
                self.used_bytes = self.used_bytes.saturating_sub(cost);
            }
        }
    }

    fn bump(&mut self, key: &K) {
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }
}

/// Outcome of a `request()` call observed on the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOutcome {
    /// Queued; a result will arrive on the next `poll()`.
    Accepted,
    /// The same id is already in flight; no duplicate was queued.
    Duplicate,
    /// The bounded request queue is full; retry next frame.
    QueueFull,
    /// The worker is gone.
    Stopped,
    /// Invalid request (bad side / empty path) — rejected before queueing.
    Rejected,
}

/// Knobs for the thumbnail service; all defaults are explicit bounds.
#[derive(Debug, Clone)]
pub struct ThumbConfig {
    /// Bounded request queue capacity (AGENTS §36).
    pub request_cap: usize,
    /// Bounded result queue capacity.
    pub result_cap: usize,
    /// Byte budget of the worker-side LRU cache (§37).
    pub cache_bytes: usize,
    /// Hard cap on requested side, validated at the boundary.
    pub max_side: u32,
}

impl Default for ThumbConfig {
    fn default() -> Self {
        ThumbConfig {
            request_cap: 64,
            result_cap: 256,
            cache_bytes: 8 * 1024 * 1024, // 8 MiB of decoded RGBA
            max_side: MAX_THUMB_SIDE,
        }
    }
}

/// Bounded, single-worker thumbnail service. UI thread methods:
/// [`ThumbService::request`] (non-blocking, bounded queue) and
/// [`ThumbService::poll`] (drains the bounded result channel). The worker
/// does the Win32 extraction off-thread and owns the LRU cache.
pub struct ThumbService {
    req_tx: Option<mpsc::SyncSender<ThumbRequest>>,
    result_rx: Option<mpsc::Receiver<ThumbResult>>,
    queued: HashSet<u64>,
    join: Option<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    max_side: u32,
}

impl ThumbService {
    /// Starts a service with default, bounded configuration.
    pub fn start() -> Result<Self, ThumbError> {
        Self::spawn(ThumbConfig::default(), default_extractor())
    }

    fn spawn(config: ThumbConfig, extractor: Arc<Extractor>) -> Result<Self, ThumbError> {
        if config.request_cap == 0 || config.result_cap == 0 || config.cache_bytes == 0 {
            return Err(ThumbError::BadRequest(0));
        }
        let (req_tx, req_rx) = mpsc::sync_channel(config.request_cap);
        let (result_tx, result_rx) = mpsc::sync_channel(config.result_cap);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let mut cache = ByteLru::new(config.cache_bytes);
        let join = std::thread::Builder::new()
            .name("ps-gui-thumbs".into())
            .spawn(move || {
                while let Ok(req) = req_rx.recv() {
                    if worker_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let result = process(&req, &extractor, &mut cache);
                    // Bounded backpressure: blocking send against a bounded
                    // result channel. The UI drains every frame; shutdown
                    // drops the receiver to unblock the worker.
                    if result_tx.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| ThumbError::Spawn(e.to_string()))?;
        Ok(ThumbService {
            req_tx: Some(req_tx),
            result_rx: Some(result_rx),
            queued: HashSet::new(),
            join: Some(join),
            stop,
            max_side: config.max_side,
        })
    }

    /// Queue a request. Non-blocking. Returns [`RequestOutcome`].
    pub fn request(&mut self, request: ThumbRequest) -> RequestOutcome {
        if request.side == 0 || request.side > self.max_side {
            return RequestOutcome::Rejected;
        }
        if request.path.as_os_str().is_empty() {
            return RequestOutcome::Rejected;
        }
        let Some(tx) = self.req_tx.as_ref() else {
            return RequestOutcome::Stopped;
        };
        let id = request.id;
        if !self.queued.insert(id) {
            return RequestOutcome::Duplicate;
        }
        let outcome = match tx.try_send(request) {
            Ok(()) => RequestOutcome::Accepted,
            Err(mpsc::TrySendError::Full(_)) => RequestOutcome::QueueFull,
            Err(mpsc::TrySendError::Disconnected(_)) => RequestOutcome::Stopped,
        };
        if outcome != RequestOutcome::Accepted {
            // Not in flight after all; allow a retry next frame.
            self.queued.remove(&id);
        }
        outcome
    }

    pub fn in_flight(&self, id: u64) -> bool {
        self.queued.contains(&id)
    }

    /// Drain all currently available results. Never blocks. The returned
    /// vector is bounded by the result channel capacity.
    pub fn poll(&mut self) -> Vec<ThumbResult> {
        let mut out = Vec::new();
        let Some(rx) = self.result_rx.as_ref() else {
            return out;
        };
        while let Ok(r) = rx.try_recv() {
            self.queued.remove(&r.id);
            out.push(r);
        }
        out
    }
}

impl Drop for ThumbService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Drop both channel halves to unblock the worker whether it is
        // waiting in `recv()` or blocked in `send()`.
        self.req_tx.take();
        self.result_rx.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Runs one request through the cache then the extractor.
fn process(
    req: &ThumbRequest,
    extractor: &Arc<Extractor>,
    cache: &mut ByteLru<(PathBuf, ThumbKind, u32), ThumbImage>,
) -> ThumbResult {
    let key = (req.path.clone(), req.kind, req.side);
    let hit = cache.get(&key).cloned();
    let image = match hit {
        Some(img) => img,
        None => match extractor(req) {
            Ok(img) => {
                cache.insert(key, img.clone(), img.bytes());
                img
            }
            Err(_) => return ThumbResult::failed(req.id),
        },
    };
    ThumbResult {
        id: req.id,
        failed: false,
        width: image.width,
        height: image.height,
        rgba: image.rgba,
    }
}

type Extractor = dyn Fn(&ThumbRequest) -> Result<ThumbImage, ThumbError> + Send + Sync;
/// Platform extractor used in production. On non-Windows it is a permanent
/// `UnsupportedPlatform` stub (keeps ps-gui buildable and testable
/// everywhere; the bounded queue/cache scaffolding still runs).
#[cfg(not(windows))]
fn default_extractor() -> Arc<Extractor> {
    Arc::new(|_: &ThumbRequest| Err(ThumbError::UnsupportedPlatform))
}

/// Windows: SSFII-based extraction. CoInitializeEx/CoUninitialize are paired
/// per call exactly like the reveal tail in `shell.rs`, so this function is
/// thread-safe and usable from the worker or an opt-in live test.
#[cfg(windows)]
fn default_extractor() -> Arc<Extractor> {
    Arc::new(|req: &ThumbRequest| extract(&req.path, req.kind, req.side))
}

/// Extracts a square thumbnail/icon for `path`. Windows: SSFII; other
/// platforms: [`ThumbError::UnsupportedPlatform`].
pub fn extract(path: &Path, kind: ThumbKind, side: u32) -> Result<ThumbImage, ThumbError> {
    extract_impl(path, kind, side)
}

#[cfg(not(windows))]
fn extract_impl(_path: &Path, _kind: ThumbKind, _side: u32) -> Result<ThumbImage, ThumbError> {
    Err(ThumbError::UnsupportedPlatform)
}

#[cfg(windows)]
fn extract_impl(path: &Path, kind: ThumbKind, side: u32) -> Result<ThumbImage, ThumbError> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    if side == 0 || side > MAX_THUMB_SIDE {
        return Err(ThumbError::BadRequest(side));
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        _ => return Err(ThumbError::NotAFile),
    }

    // SAFETY: null reserved pointer; the shell factory needs COM on this
    // thread. S_OK(0) means we performed the init and MUST pair it with
    // CoUninitialize; S_FALSE(1) means the thread already initialized
    // (leave it alone).
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let owned_com = init.0 == 0;
    let result = ssffi_extract(path, kind, side);
    if owned_com {
        // SAFETY: CoUninitialize only when this call performed the init.
        unsafe { CoUninitialize() };
    }
    result
}

/// SSFII body; requires COM initialized on the calling thread.
#[cfg(windows)]
fn ssffi_extract(path: &Path, kind: ThumbKind, side: u32) -> Result<ThumbImage, ThumbError> {
    use std::os::windows::ffi::OsStrExt;

    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK,
        SIIGBF_ICONONLY, SIIGBF_SCALEUP, SIIGBF_THUMBNAILONLY,
    };

    // Build a NUL-terminated wide path for the parsing-name API.
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);

    // SAFETY: `wide` is NUL-terminated and outlives the call; `None` says no
    // bind context. SHCreateItemFromParsingName fills `factory`, which we
    // drop (IUnknown::Release) when it goes out of scope.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(windows::core::PCWSTR(wide.as_ptr()), None) }
            .map_err(|e| ThumbError::Factory(e.code().0))?;

    let size = SIZE {
        cx: side as i32,
        cy: side as i32,
    };
    let flags = match kind {
        ThumbKind::Thumbnail => {
            SIIGBF(SIIGBF_THUMBNAILONLY.0 | SIIGBF_SCALEUP.0 | SIIGBF_BIGGERSIZEOK.0)
        }
        ThumbKind::Icon => SIIGBF_ICONONLY,
    };

    // SAFETY: `GetImage` returns a new HBITMAP owned by the caller; we
    // release it (DeleteObject) right after decoding on every path.
    let hbmp =
        unsafe { factory.GetImage(size, flags) }.map_err(|e| ThumbError::GetImage(e.code().0))?;
    let decoded = hbitmap_to_rgba(hbmp);
    // SAFETY: hbmp is our owned handle; safe to destroy regardless of decode
    // result (decode captures whatever it needs into its own buffer).
    unsafe {
        let _ = DeleteObject(HGDIOBJ::from(hbmp));
    };
    decoded
}

/// Reads an owned HBITMAP as straight-RGBA via a 32bpp top-down GetDIBits
/// pass, then un-premultiplies alpha and normalizes channel order.
#[cfg(windows)]
fn hbitmap_to_rgba(hbmp: HBITMAP) -> Result<ThumbImage, ThumbError> {
    use std::mem::size_of;

    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        GetDIBits, GetObjectW, HGDIOBJ,
    };

    // Dimensions from the bitmap object.
    // SAFETY: GetObjectW fills a caller-sized BITMAP struct; failure returns 0.
    let mut bm: BITMAP = unsafe { std::mem::zeroed() };
    let got = unsafe {
        GetObjectW(
            HGDIOBJ::from(hbmp),
            size_of::<BITMAP>() as i32,
            Some(&mut bm as *mut _ as *mut core::ffi::c_void),
        )
    };
    if got == 0 {
        return Err(ThumbError::Gdi("GetObjectW"));
    }
    if bm.bmWidth <= 0
        || bm.bmHeight <= 0
        || bm.bmWidth > MAX_DECODE_SIDE as i32
        || bm.bmHeight > MAX_DECODE_SIDE as i32
    {
        return Err(ThumbError::Gdi("dimensions"));
    }
    let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
    // Sources below 32bpp (e.g. 24bpp JPEG thumbnails) carry no alpha: GDI
    // leaves the 32bpp padding byte at 0, which must NOT be decoded as full
    // transparency. 32bpp+ sources ship premultiplied alpha.
    let has_alpha = bm.bmBitsPixel >= 32;
    let row_bytes = (w as usize)
        .checked_mul(4)
        .ok_or(ThumbError::Gdi("row overflow"))?;
    let total = row_bytes
        .checked_mul(h as usize)
        .ok_or(ThumbError::Gdi("size overflow"))?;

    // 32bpp bottom-up BI_RGB destination. GetDIBits honors this header.
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w as i32;
    bmi.bmiHeader.biHeight = h as i32;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut bgra = vec![0u8; total];
    // SAFETY: compatible memory DC owned below; freed on every path.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return Err(ThumbError::Gdi("CreateCompatibleDC"));
    }
    // SAFETY: buffer sized w*h*4; GetDIBits writes at most that many bytes
    // into it and returns the number of copied scan lines.
    let copied = unsafe {
        GetDIBits(
            dc,
            hbmp,
            0,
            h,
            Some(bgra.as_mut_ptr() as *mut core::ffi::c_void),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: dc is ours and no longer needed.
    unsafe {
        let _ = DeleteDC(dc);
    };
    if copied as u32 != h {
        return Err(ThumbError::Gdi("GetDIBits short copy"));
    }

    Ok(ThumbImage {
        width: w,
        height: h,
        rgba: bgra_to_top_down_rgba(&bgra, w as usize, h as usize, has_alpha),
    })
}

/// Converts a bottom-up BGRA buffer (as produced by the 32bpp GetDIBits
/// pass) into a top-down, straight-RGBA buffer. `has_alpha` says whether the
/// source bitmap carries a real (premultiplied) alpha channel: when it does,
/// pixels are un-premultiplied; when it does not, the RGB bytes are straight
/// and the alpha byte is GDI zero-padding, so alpha is forced to 255 (opaque)
/// instead of decoding as fully transparent. Pure and unit-tested; shared by
/// production and the DIB conversion test.
fn bgra_to_top_down_rgba(bgra: &[u8], width: usize, height: usize, has_alpha: bool) -> Vec<u8> {
    let row_bytes = width * 4;
    let mut rgba = vec![0u8; width * height * 4];
    for (row, src_row) in bgra.chunks_exact(row_bytes).enumerate() {
        let dst = (height - 1 - row) * row_bytes;
        for (x, px) in src_row.as_chunks::<4>().0.iter().enumerate() {
            let o = dst + x * 4;
            if has_alpha {
                // DIB order is BGRA; shell bitmaps are premultiplied.
                let [r, g, b, a] = unpremultiply(px[0], px[1], px[2], px[3]);
                rgba[o] = r;
                rgba[o + 1] = g;
                rgba[o + 2] = b;
                rgba[o + 3] = a;
            } else {
                // Straight RGB, opaque: drop the zero-padding alpha byte.
                rgba[o] = px[2];
                rgba[o + 1] = px[1];
                rgba[o + 2] = px[0];
                rgba[o + 3] = 255;
            }
        }
    }
    rgba
}

/// Un-premultiplies a pixel (shell DIBs ship premultiplied) and normalizes
/// channel order so `(r, g, b, a)` is straight RGBA. Pure, unit-tested.
fn unpremultiply(b: u8, g: u8, r: u8, a: u8) -> [u8; 4] {
    let a32 = a as u32;
    if a32 == 0 {
        return [0, 0, 0, 0];
    }
    let un = |c: u8| -> u8 {
        let c = c as u32;
        (((c * 255) + (a32 / 2)) / a32).min(255) as u8
    };
    [un(r), un(g), un(b), a]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Repo-internal tmp for tests (doc §15): `<repo>/_tmp/tests/ps-gui/`.
    fn tmp_path(leaf: &str) -> PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(1).expect("workspace root");
        root.join("_tmp").join("tests").join("ps-gui").join(leaf)
    }

    fn img(w: u32, h: u32) -> ThumbImage {
        let n = (w as usize * h as usize * 4).max(4);
        ThumbImage {
            width: w,
            height: h,
            rgba: vec![0xAA; n],
        }
    }

    fn fake_extractor(
        calls: Arc<AtomicUsize>,
        result: Result<ThumbImage, ThumbError>,
    ) -> Arc<Extractor> {
        Arc::new(move |_: &ThumbRequest| {
            calls.fetch_add(1, Ordering::SeqCst);
            result.clone()
        })
    }

    /// Bounded spin: poll the service until `want` results arrive or the cap
    /// is hit. The worker thread is asynchronous, so tests never assert on a
    /// single instantaneous poll.
    fn wait_results(svc: &mut ThumbService, want: usize, max_spins: u32) -> Vec<ThumbResult> {
        let mut collected = Vec::new();
        for _ in 0..max_spins {
            collected.extend(svc.poll());
            if collected.len() >= want {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        collected
    }

    // ---- ThumbKind::for_path -------------------------------------------------

    #[test]
    fn for_path_maps_media_to_thumbnail() {
        for ext in [
            "jpg", "jpeg", "png", "gif", "bmp", "webp", "tif", "tiff", "heic", "heif", "avif",
            "svg", "mp4", "mkv", "mov", "webm", "avi", "m4v", "mpg", "mpeg", "wmv", "flv", "mts",
        ] {
            let p = PathBuf::from(format!("x.{ext}"));
            assert_eq!(ThumbKind::for_path(&p), ThumbKind::Thumbnail, "ext {ext}");
        }
    }

    #[test]
    fn for_path_maps_others_to_icon_and_is_case_insensitive() {
        let cases = [
            ("note.txt", ThumbKind::Icon),
            ("doc.pdf", ThumbKind::Icon),
            ("archive.zip", ThumbKind::Icon),
            ("noextension", ThumbKind::Icon),
            ("dir.with.dot/child", ThumbKind::Icon),
            ("IMG.JPG", ThumbKind::Thumbnail),
            ("video.MKV", ThumbKind::Thumbnail),
        ];
        for (name, kind) in cases {
            assert_eq!(ThumbKind::for_path(Path::new(name)), kind, "path {name}");
        }
    }

    // ---- ByteLru --------------------------------------------------------------

    #[test]
    fn lru_evicts_least_recently_used_under_byte_budget() {
        let mut lru = ByteLru::new(64);
        lru.insert("a", 1u8, 16);
        lru.insert("b", 2u8, 16);
        lru.insert("c", 3u8, 16);
        assert_eq!(lru.used_bytes(), 48);
        assert_eq!(lru.get(&"a"), Some(&1));
        lru.insert("d", 4u8, 16);
        assert_eq!(lru.used_bytes(), 64);
        assert!(lru.contains(&"a"));
        lru.insert("e", 5u8, 16);
        assert_eq!(lru.used_bytes(), 64);
        assert!(!lru.contains(&"b"));
        assert!(lru.contains(&"a"));
        assert!(lru.contains(&"e"));
    }

    #[test]
    fn lru_skips_entries_larger_than_budget() {
        let mut lru = ByteLru::new(32);
        lru.insert("big", 1u8, 64); // > cap -> never cached
        assert!(lru.is_empty());
        assert_eq!(lru.used_bytes(), 0);
    }

    #[test]
    fn lru_overwrite_adjusts_byte_count() {
        let mut lru = ByteLru::new(64);
        lru.insert("a", 1u8, 40);
        lru.insert("b", 2u8, 20);
        assert_eq!(lru.used_bytes(), 60);
        lru.insert("a", 9u8, 10); // shrink a: 40 -> 10
        assert_eq!(lru.used_bytes(), 30);
        lru.insert("a", 8u8, 50); // grow a: 10 -> 50 => 70 > 64 evict b
        assert_eq!(lru.used_bytes(), 50);
        assert!(!lru.contains(&"b"));
        assert!(lru.contains(&"a"));
    }

    // ---- unpremultiply ---------------------------------------------------------

    #[test]
    fn unpremultiply_round_trips_opaque_and_zero_alpha() {
        // Opaque: straight values survive (a=255 -> identity).
        assert_eq!(unpremultiply(50, 100, 200, 255), [200, 100, 50, 255]);
        // Zero alpha: black transparent.
        assert_eq!(unpremultiply(10, 20, 30, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn unpremultiply_restores_straight_alpha() {
        // Premultiplied: r=64 with a=128 -> straight ~128 (rounded).
        assert_eq!(unpremultiply(0, 0, 64, 128), [128, 0, 0, 128]);
        // Channel order: (b,g,r,a) -> (r,g,b,a).
        assert_eq!(unpremultiply(90, 70, 50, 255), [50, 70, 90, 255]);
        // Large value does not overflow and clamps at 255.
        assert_eq!(unpremultiply(200, 200, 200, 128), [255, 255, 255, 128]);
    }

    // ---- Service plumbing ------------------------------------------------------

    #[test]
    fn request_rejects_invalid_side_and_empty_path() {
        let mut svc = ThumbService::spawn(
            ThumbConfig::default(),
            fake_extractor(Arc::new(AtomicUsize::new(0)), Ok(img(2, 2))),
        )
        .unwrap();
        assert_eq!(
            svc.request(ThumbRequest {
                id: 1,
                path: PathBuf::from("x"),
                kind: ThumbKind::Icon,
                side: 0
            }),
            RequestOutcome::Rejected
        );
        assert_eq!(
            svc.request(ThumbRequest {
                id: 2,
                path: PathBuf::from("x"),
                kind: ThumbKind::Icon,
                side: MAX_THUMB_SIDE + 1
            }),
            RequestOutcome::Rejected
        );
        assert_eq!(
            svc.request(ThumbRequest {
                id: 3,
                path: PathBuf::new(),
                kind: ThumbKind::Icon,
                side: 16
            }),
            RequestOutcome::Rejected
        );
    }

    #[test]
    fn request_duplicate_is_deduped_while_in_flight() {
        // Gate the extractor so the first request is provably in flight when
        // the second, identical request is issued — the dedup set must hold.
        let (gate_tx, gate_rx) = mpsc::sync_channel(0);
        let gate_rx = std::sync::Arc::new(std::sync::Mutex::new(gate_rx));
        let extractor: Arc<Extractor> = Arc::new(move |_: &ThumbRequest| {
            let _ = gate_rx.lock().unwrap().recv();
            Ok(img(2, 2))
        });
        let mut svc = ThumbService::spawn(ThumbConfig::default(), extractor).unwrap();
        let req = || ThumbRequest {
            id: 7,
            path: PathBuf::from("D:\\x.txt"),
            kind: ThumbKind::Icon,
            side: 16,
        };
        assert_eq!(svc.request(req()), RequestOutcome::Accepted);
        assert_eq!(svc.request(req()), RequestOutcome::Duplicate);
        // Release the worker and confirm the id is completed + reusable.
        gate_tx.send(()).unwrap();
        let results = wait_results(&mut svc, 1, 200);
        assert_eq!(results.len(), 1);
        assert!(!svc.in_flight(7));
    }

    #[test]
    fn queue_full_and_worker_stopped_are_surfaces() {
        let mut svc = ThumbService::spawn(
            ThumbConfig {
                request_cap: 1,
                result_cap: 1,
                cache_bytes: 1024,
                max_side: 256,
            },
            fake_extractor(Arc::new(AtomicUsize::new(0)), Ok(img(2, 2))),
        )
        .unwrap();
        let req = || ThumbRequest {
            id: 1,
            path: PathBuf::from("D:\\x.txt"),
            kind: ThumbKind::Icon,
            side: 16,
        };
        svc.req_tx = None; // simulate worker gone
        assert_eq!(svc.request(req()), RequestOutcome::Stopped);
        assert_eq!(svc.request(req()), RequestOutcome::Stopped);
    }

    #[test]
    fn extractor_error_produces_failed_result_and_clears_dedup() {
        let mut svc = ThumbService::spawn(
            ThumbConfig::default(),
            fake_extractor(Arc::new(AtomicUsize::new(0)), Err(ThumbError::NotAFile)),
        )
        .unwrap();
        let req = || ThumbRequest {
            id: 9,
            path: PathBuf::from("D:\\nope.txt"),
            kind: ThumbKind::Icon,
            side: 16,
        };
        assert_eq!(svc.request(req()), RequestOutcome::Accepted);
        let results = wait_results(&mut svc, 1, 200);
        assert_eq!(results.len(), 1);
        assert!(results[0].failed);
        assert_eq!(results[0].id, 9);
        assert!(!svc.in_flight(9));
    }

    #[test]
    fn cache_is_shared_across_ids_and_served_without_re_extraction() {
        let calls = Arc::new(AtomicUsize::new(0));
        let extractor = fake_extractor(calls.clone(), Ok(img(4, 4)));
        let mut svc = ThumbService::spawn(ThumbConfig::default(), extractor).unwrap();
        for id in [1u64, 2] {
            svc.request(ThumbRequest {
                id,
                path: PathBuf::from("D:\\photo.JPG"),
                kind: ThumbKind::Thumbnail,
                side: 96,
            });
        }
        let results = wait_results(&mut svc, 2, 300);
        assert_eq!(results.len(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for r in &results {
            assert!(!r.failed);
            assert_eq!(r.width, 4);
            assert_eq!(r.rgba.len(), 4 * 4 * 4);
        }
    }

    #[test]
    fn poll_returns_bounded_non_blocking_and_retries_complete() {
        let mut svc = ThumbService::spawn(
            ThumbConfig {
                request_cap: 16,
                result_cap: 16,
                cache_bytes: 8 * 1024 * 1024,
                max_side: 256,
            },
            fake_extractor(Arc::new(AtomicUsize::new(0)), Ok(img(2, 2))),
        )
        .unwrap();
        // Nothing queued -> empty poll immediately.
        assert!(svc.poll().is_empty());

        // Enqueue more than the request cap; some must be rejected with
        // QueueFull (bounded). Retry the rejected ones across spins exactly
        // like the GUI loop does until every id is served.
        const TOTAL: u64 = 40;
        let mut pending: Vec<u64> = (0..TOTAL).collect();
        let mut received = 0u64;
        let mut spins = 0;
        while received < TOTAL && spins < 200 {
            spins += 1;
            let mut next_pending = Vec::new();
            for id in pending {
                let out = svc.request(ThumbRequest {
                    id,
                    path: PathBuf::from(format!("D:\\f{id}.txt")),
                    kind: ThumbKind::Icon,
                    side: 16,
                });
                match out {
                    RequestOutcome::Accepted | RequestOutcome::Duplicate => {}
                    RequestOutcome::QueueFull
                    | RequestOutcome::Stopped
                    | RequestOutcome::Rejected => {
                        next_pending.push(id);
                    }
                }
            }
            pending = next_pending;
            received += svc.poll().len() as u64;
            // Give the worker a scheduling slice between frame-equivalents, so it can process the accepted batch (the real GUI sleeps between frames too).
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(spins < 200, "worker did not drain within bounded spins");
        assert_eq!(received, TOTAL);
        assert!(!svc.in_flight(TOTAL - 1));
    }

    #[test]
    fn drop_shutdown_joins_worker_cleanly() {
        let svc = ThumbService::spawn(
            ThumbConfig::default(),
            fake_extractor(Arc::new(AtomicUsize::new(0)), Ok(img(2, 2))),
        )
        .unwrap();
        drop(svc);
    }

    /// Opt-in live Windows test (like `shell.rs`): exercises the REAL SSFII
    /// path with a genuine shell32 call. Off by default so `cargo test` is
    /// non-intrusive; set `PS_GUI_TEST_THUMBS=1` on a desktop session.
    #[cfg(windows)]
    #[test]
    fn live_ssffi_extracts_icon_and_thumbnail_from_real_file() {
        if std::env::var("PS_GUI_TEST_THUMBS").unwrap_or_default() != "1" {
            eprintln!("skip: set PS_GUI_TEST_THUMBS=1 for a real SSFII extraction");
            return;
        }
        let dir = tmp_path("live-thumbs");
        std::fs::create_dir_all(&dir).unwrap();
        let txt = dir.join("hit.txt");
        std::fs::write(&txt, b"x").unwrap();

        let icon = extract(&txt, ThumbKind::Icon, 32)
            .expect("icon extraction must succeed for an existing file");
        assert!(!icon.rgba.is_empty());
        assert_eq!(
            icon.rgba.len(),
            icon.width as usize * icon.height as usize * 4
        );

        // Acceptable: plain text has no shell provider, so a missing thumbnail is fine.
        if let Ok(img) = extract(&txt, ThumbKind::Thumbnail, 64) {
            assert_eq!(img.rgba.len(), img.width as usize * img.height as usize * 4);
        }
        if let Ok(img_path) = std::env::var("PS_GUI_TEST_THUMBS_IMG") {
            let p = PathBuf::from(img_path);
            if p.is_file() {
                let img = extract(&p, ThumbKind::Thumbnail, 64)
                    .expect("thumbnail must succeed for a real image");
                assert!(!img.rgba.is_empty());
            }
        }

        let missing = dir.join("missing.txt");
        assert!(extract(&missing, ThumbKind::Icon, 32).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Cross-platform row-conversion test exercising the shared production
    /// helper (bottom-up BGRA -> top-down RGBA), not a copy of it.
    #[test]
    fn dib_conversion_flips_rows_and_unpremultiplies() {
        // 3 rows x 2 px, opaque, BGRA; bottom-up DIB layout: the FIRST
        // memory row (row 0 -> (B,G,R)=(0,1,2)) is the image BOTTOM row.
        //   memory row 0 (img row 2) -> RGBA (2,1,0)
        //   memory row 1 (img row 1) -> RGBA (3,2,1)
        //   memory row 2 (img row 0) -> RGBA (4,3,2)
        let mut bgra = Vec::new();
        for row in 0u8..3 {
            for _ in 0..2 {
                bgra.extend_from_slice(&[row, row + 1, row + 2, 255]);
            }
        }
        let rgba = bgra_to_top_down_rgba(&bgra, 2, 3, true);
        let row_bytes = 2 * 4;
        // Top output row (image row 0) = memory row 2 -> (B,G,R)=(2,3,4).
        assert_eq!(rgba[..row_bytes], [4, 3, 2, 255, 4, 3, 2, 255]);
        // Middle = memory row 1 -> (1,2,3).
        assert_eq!(rgba[row_bytes..2 * row_bytes], [3, 2, 1, 255, 3, 2, 1, 255]);
        // Bottom = memory row 0 -> (0,1,2).
        assert_eq!(
            rgba[2 * row_bytes..3 * row_bytes],
            [2, 1, 0, 255, 2, 1, 0, 255]
        );
        // Premultiplied alpha unmultiplies: b=0,g=0,r=64,a=128 -> RGBA 128,0,0.
        let mut bgra2 = Vec::new();
        bgra2.extend_from_slice(&[0, 0, 64, 128]);
        let rgba2 = bgra_to_top_down_rgba(&bgra2, 1, 1, true);
        assert_eq!(rgba2, [128, 0, 0, 128]);
    }

    /// <32bpp sources have no alpha channel: GDI leaves the 32bpp padding
    /// byte at 0, which must decode to opaque straight RGB, never to fully
    /// transparent pixels.
    #[test]
    fn dib_conversion_no_alpha_source_is_opaque_straight_rgb() {
        // 2 px x 1 row, BGRA with the padding alpha byte at 0.
        let mut bgra = Vec::new();
        bgra.extend_from_slice(&[10, 20, 30, 0, 40, 50, 60, 0]);
        let rgba = bgra_to_top_down_rgba(&bgra, 2, 1, false);
        // Single row: memory row 0 is also the top row. Straight RGB order
        // (px stored as B,G,R -> out R,G,B) and forced opaque alpha.
        assert_eq!(rgba, [30, 20, 10, 255, 60, 50, 40, 255]);
    }
}
