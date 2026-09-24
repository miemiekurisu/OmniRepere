# ps-gui Framework Notes (eframe/egui)

**Frozen decision (user instruction):** keep `eframe/egui 0.36.1` and `winit 0.30.13`.
No GUI-lib switch unless a major architecture problem appears. Deficiencies found
during Windows UAT are recorded here; prefer fixing/patching in place.

## Observed deficiencies & workarounds

1. **winit 0.30.13 doubles synthetic text input.**
   Posting both `WM_KEYDOWN` and `WM_CHAR` for the same character makes winit's
   `KeyEventBuilder` emit TWO egui text events per key (the layout `to_text()`
   form and the `WM_CHAR` utf16 part), e.g. `M4H` -> `Mm44Hh`. This matters only
   for programmatic injection (never real typing).
   - Workaround: `winapi.rs type_into` posts `WM_KEYDOWN` only (single insert,
     lowercase ASCII; the search is case-insensitive so `m4h` still matches).
   - Real keyboard input is unaffected (verified via live smoke).

2. **eframe 0.36 `App::ui(&mut Ui, &mut Frame)` root panel model.**
   The root `CentralPanel` is provided by eframe; the launcher/full-search views
   open their own `CentralPanel` inside `self.ui(...)`. This compiles and runs,
   but the panel nesting should be audited against egui 0.36 panel semantics
   before shipping polish.

3. **egui 0.36 API adjustments** (already in code, noted here for the record):
   - `Painter::rect_stroke` requires `egui::StrokeKind` as the 4th argument.
   - `Painter::with_clip_rect` returns a new painter (not a closure).
   - `TextEdit::load_state(ctx, id)` returns `Option<TextEditState>`; full
     re-select must be restored via `egui::text::{CCursor, CCursorRange}`.
   - `hotkey::GlobalHotkey::register` takes a `SyncSender<()>` (not a `Receiver`).

4. **Hidden-at-startup window never paints (patched in the vendored copy).**
   eframe 0.36 creates the window hidden to avoid a white flash and lifts it in
   `post_rendering` *after* the first paint. Our visible/hidden idle gate
   skipped the paint path for an invisible window, so the hidden-created first
   frame would never render and the window could stay black. Fixed in
   `third_party/eframe-0.36.1`:
   - `src/native/epi_integration.rs`: added public `initial_hidden_pending()`
     (true until the first frame is rendered and shown).
   - `src/native/wgpu_integration.rs`: `is_visible` now also returns true while
     `initial_hidden_pending()`, so the very first frame takes the full paint
     path and `post_rendering` gets to show the window.
   Verified live: hidden-to-tray idle is 0.00% CPU, window still appears.

5. **egui thumbnail/preview ids are plain `u64`; no free high-bit namespace.**
   Our old `PREVIEW_HIGH = 1<<63` tag for preview requests collided with real
   object ids that legitimately use bit 63, producing a 75 Hz re-request loop
   in the Drive (video) scenario. Application-side (not a framework defect),
   but the durable lesson: never reserve id bits inside a caller-supplied `u64`
   correlation id. The service now carries the decode `side` on `ThumbResult`
   and the GUI routes preview (256) vs row (96/32) by `side`.

## Patch direction
Windows-UAT findings (missing typing->search wiring, wild-pointer in the smoke
probe, hidden-start first-frame gate) were fixed in ps-gui code plus the two
surgical eframe patches listed in #4 (kept in the vendored copy;
`[patch.crates-io]` points at `third_party/eframe-0.36.1`). No major
architecture defect found that would justify a GUI-lib switch.
