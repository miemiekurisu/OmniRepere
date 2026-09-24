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

## Patch direction
Windows-UAT findings (missing typing->search wiring, wild-pointer in the smoke
probe) were fixed in ps-gui code, not by changing the framework. No major
architecture defect found that would justify a GUI-lib switch.
