# ps-gui Framework Notes (eframe/egui)

**Frozen decision (user instruction):** keep `eframe/egui 0.36.1` and `winit 0.30.13`.
No GUI-lib switch unless a major architecture problem appears. Deficiencies found
during Windows UAT are recorded here; prefer fixing/patching in place.

**Renderer decision (2026-10-01, authority doc v1.3 §4.1):** the widget/layout framework is
unchanged (`egui 0.36` + `egui-winit 0.36` + `winit 0.30.13`) and the GUI library has
not been switched. Only eframe's *presentation layer* was replaced, because both of its
backends (`wgpu`, `glow`) require a GPU device and this project has no GPU route at all:
ps-gui now presents through the local `src/eframe.rs` CPU shell (`crate::raster` +
`softbuffer`/GDI BitBlt). `third_party/eframe-0.36.1`, the vendored copy behind #4, #12,
#14 and #15, is deleted; each of those four patches is re-implemented in the shell, so no
finding was lost, only relocated.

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
   - **Correction (2026-09-26, scenario T).** That patch only landed in
     `wgpu_integration.rs`, and ps-gui builds the **glow** renderer, so the
     running binary never had it. Scenario T measured a real repaint loop
     while hidden (`frames 314->448` in ~13s, i.e. eframe's
     `INVISIBLE_WINDOW_REPAINT_INTERVAL` = 100 ms) plus continuous read IO.
   - Second framework gap: `ViewportInfo::visible()` folds only *minimized*
     and *occluded*. A window hidden by our own `ViewportCommand::Visible(false)`
     is neither, so it stays `None` and eframe keeps treating the invisible
     surface as visible. `run.rs` even force-paints invisible windows
     ("Paint invisible windows directly") to keep `Visible(true)` responsive,
     which is what turns any pending repaint into a 10 Hz loop.
   - Fix: ported the same `initial_hidden_pending()` gate to
     `src/native/glow_integration.rs` (`is_visible` now also requires
     `window.is_visible()`, first frame exempt), and gated `App::ui` itself in
     ps-gui so a hidden window generates no repaint request at all.
   - Verified live (T, 45 s hidden): `frames 300->300`, hidden-`App::ui`
     entries `0->0`, process CPU 31 ms (budget 450 ms), read ops/bytes 0/0,
     hotkey summon 121 ms.
   - Re-verified 2026-09-26 after the full O-T rerun (T, 2 s hidden):
     `frames 1135->1135`, `wakes 0->0`, process CPU 0 ms (budget 25 ms),
     read ops/bytes 0/0, hotkey summon 122 ms.
   - Superseded 2026-10-01: the vendored eframe copy no longer exists. The same
     first-frame-while-hidden rule is implemented in `src/eframe.rs`
     (`initial_hidden_pending`), and the ps-gui-side gate that keeps a hidden window out
     of `App::ui` is unchanged, so the measured zero-frame idle still holds.

5. **egui thumbnail/preview ids are plain `u64`; no free high-bit namespace.**
   Our old `PREVIEW_HIGH = 1<<63` tag for preview requests collided with real
   object ids that legitimately use bit 63, producing a 75 Hz re-request loop
   in the Drive (video) scenario. Application-side (not a framework defect),
   but the durable lesson: never reserve id bits inside a caller-supplied `u64`
   correlation id. The service now carries the decode `side` on `ThumbResult`
   and the GUI routes preview (256) vs row (96/32) by `side`.

6. **Synthetic pointer input needs the physical cursor inside the window
   (winit 0.30.13, harness-side constraint, not a render defect).**
   The WinAPI harness injects `WM_MOUSEMOVE` with `PostMessageW` so the user's
   pointer never moves. winit turns the first such message into
   `CursorEntered` and immediately calls `TrackMouseEvent(TME_LEAVE)`; when the
   *physical* cursor is outside the window Windows posts `WM_MOUSELEAVE` right
   away, egui receives `PointerMoved` + `PointerGone` in the same pass, so
   `pointer.hover_pos()` collapses to `None` and no result row can ever be
   hovered. Measured trace: `moves=1 gone=1 hover=None` for every probe.
   - Fix (harness only): park the *window* under the stationary physical cursor
     (`winapi::park_cursor_inside`) before injecting moves; no global input, no
     foreground steal.
   - Consequence for tests: in a restricted/sandboxed desktop session
     `GetCursorPos` fails with `ERROR_ACCESS_DENIED`, parking is impossible, and
     the pointer scenarios (Q/R) print `SKIP` with that reason instead of a
     misleading `FAIL`. Run the harness in a normal desktop session to exercise
     them; the ownership logic itself is covered by `active.rs` unit tests.
   - Upstream wish: winit could skip `TrackMouseEvent` for injected messages, or
     expose the `IN_WINDOW` flag. Minor; no lib switch implied.

7. **The launcher window cannot be resized from outside.**
   `App::drive_launcher_geometry` sends `ViewportCommand::InnerSize` every
   frame, so any external `SetWindowPos` size (e.g. a test that tries to cover
   the screen so the cursor is guaranteed inside) is undone on the next frame.
   Window *position* survives once the reveal animation settles, which is what
   the harness parking relies on. Content-driven height is the product
   requirement (v1.2 SS7.2), so this is correct app behaviour, not a defect.

8. **winit 0.30.13 captures the *user's* mouse for a posted right-button message.**
   `WM_RBUTTONDOWN` goes through `event_loop`'s `capture_mouse`, so a harness that
   posts a synthetic right-button down would redirect the real pointer to our
   window until the matching release - the one disturbance the WinAPI harness must
   never cause. Scenario V therefore feeds `egui::Event::PointerButton { Secondary }`
   in-process from `App::raw_input_hook` and reports OS mode as `SKIP`, so every
   V verdict is labelled `synth` in the scoreboard rather than pretending to be a
   device-level click.
   - Upstream wish: capture only on left/middle button, or expose a no-capture
     path for injected messages.

9. **egui 0.36 `Response::enabled` is a getter, not a setter.**
   There is no `Response::set_enabled`; enabled-ness is a property of the `Ui`, so
   a conditional row must go through `ui.add_enabled(flag, widget)`. API friction
   only, recorded so the next reader does not hunt for a setter.

10. **Borderless launcher chrome is clean at 100 % scaling, unproven elsewhere.**
    The launcher window is decoration-free and content-sized; live measurement at
    dpi 96 gives `client=760x72 outer=760x72 chrome=0x0`, i.e. no reserved
    `WS_CAPTION` band. Non-100 % scaling has not been re-measured since the
    borderless rework, so treat per-DPI chrome as open verification work, not as a
    framework defect.

11. **`ViewportCommand::Title` costs a window message, so a per-frame title slot
    *is* a repaint loop.** The smoke band used to live entirely in the window
    title and one slot, `frames{N}`, ticked on every painted frame. Each
    `ViewportCommand::Title` is a `SetWindowTextW`, that invalidates the window,
    winit turns the resulting paint message into `RedrawRequested`, egui runs a
    full pass, the slot moves again - a self-sustaining loop with no input in it.
    Harness scenario W measured it as 150 frames / 235 ms CPU per 2 s while every
    app-side attribution read clean (`drv=0x0`, no wake-bridge pings, no thumb
    backlog), which is exactly what an instrument-induced loop looks like. A/B on
    the *same* binary with only the frame slot frozen: 0 frames / 15 ms; with the
    slot removed for real: 0 frames / 0 ms. Recorded so nobody puts a frame
    counter back into a title, a window text, or any other setter that the OS
    implements as an invalidating call. Production is unaffected (the real title
    is a constant string, and `update_title` only sends on change).
  - Upstream wish: eframe should skip `set_title` when the string is unchanged
    *and* document that a changing title is a redraw source; whether an identical
    `SetWindowTextW` also invalidates is untested here and not claimed.

12. **eframe throttles every repaint of a hidden window by a fixed interval, so
    the hotkey summon inherits that delay.** `run.rs` clamps each
    `UserEvent::RequestRepaint` for an invisible/minimized window to
    `now + INVISIBLE_WINDOW_REPAINT_INTERVAL` (100 ms upstream) and paints such
    windows by polling instead of by event, because Windows never delivers
    `RedrawRequested` to an invisible window (emilk/egui#5229) while an
    unthrottled direct paint turns into a busy loop (emilk/egui#7776). Our
    summon path is exactly the poked-after-hidden case: the hotkey bridge calls
    `Context::request_repaint`, which was only ever served by the next poll tick.
    Harness scenario Y measured 75 ms median / 97 ms worst against a 35/80 ms
    budget, and T needed 121 ms to show the window.
  - Patch applied in the vendored copy (3 hunks in `native/run.rs`, on top of the
    two from #4): the clamp became a leaky bucket. Credit refills at one repaint
    per interval, allows a burst of two, is clamped to `[0, burst]` so throttling
    can never accumulate debt, and the interval is 20 ms instead of 100 ms. An
    idle-hidden window is therefore painted on the wake that was caused by the
    poke, while a window that repaints continuously is still capped (50 cheap
    paints/s). A first version that let the credit go negative delayed each
    following cycle by another ~100 ms (Y samples climbed 79 -> 954 ms); the
    non-negative clamp is what keeps the worst case at one interval.
  - Measured after the patch: Y median 12 ms / worst 30 ms (PASS), T summon 40 ms
    with `cpu=0ms` over 2 s hidden, W still `frames +0` and event-driven while
    visible. Upstream wish: make the interval a `NativeOptions` knob and drive
    invisible-window repaints from the event loop rather than a poll.

13. **winit 0.30.13 discards a `WM_CHAR` that has no pending key event.**
    `platform_impl/windows/keyboard.rs:168-176` only forwards `WM_CHAR` when
    `event_info` is still outstanding from a `WM_KEYDOWN`; otherwise the message
    is dropped with the trace "The message is probably IME". Consequence for us:
    a programmatic text injector cannot type CJK by posting UTF-16 code units,
    and a test that does so measures a path production never takes (this is why
    scoreboard scenario I used to FAIL). Real IME input is unaffected because a
    genuine commit arrives as `WM_IME_COMPOSITION` with `GCS_RESULTSTR`, which
    winit turns into `WindowEvent::Ime(Ime::Commit)` (event_loop.rs:1527-1559)
    and egui-winit forwards as `egui::Event::Ime(Ime::Commit)`.
    - Workaround: `winapi.rs post_ime_commit` drives the real path instead -
      `ImmGetContext` + `ImmSetCompositionStringW(SPS_RESULT)` + the
      START/COMPOSITION/END message triple. It reports SKIP with the imm32 reason
      when the desktop session has no IME, so the gate cannot be satisfied by a
      fabricated pass.
    - Second-order note: any remote-desktop / accessibility tool that injects
      bare `WM_CHAR` will appear to type nothing into the Launcher. That is an
      upstream winit behaviour, not ours; the framework stays egui/eframe.
    - Upstream wish: forward an unmatched `WM_CHAR` as a text event (or expose a
      knob), and export `SPS_RESULT` from windows-sys (pinned locally in
      `winapi.rs` against winuser.h).

14. **eframe throws away a repaint it was asked to schedule later, which silently
    un-arms every `request_repaint_after` timer.** `native/run.rs::user_event`
    treated `UserEvent::RequestRepaint { when, cumulative_pass_nr }` as outdated
    whenever two or more newer passes had already happened. That reasoning is
    sound for an immediate repaint and wrong for a delayed one: the callback in
    `native/glow_integration.rs:304` builds `when = Instant::now() + info.delay`,
    so a timer is only a repaint with a future deadline, and discarding the event
    deletes the timer. The loop then sits in `ControlFlow::Wait` until some
    unrelated message wakes it.
  - How we found it: scenario Z measured 139-188 ms for the first batch while the
    in-process stage clock said the GUI had done its part in 65 ms, `passes` per
    sample was only 2-8, and the band reported a coalesce wait (`cq`) of 25-62 ms
    against a 20 ms window. Only the four in-app stages
    (`dispatch`/`first_frame`/`rows`/`title`) made the gap visible, because the
    title channel had been the only instrument before.
  - Patch applied in the vendored copy (one condition in `native/run.rs`): a
    deadline that has not passed yet is never outdated; an expired one still
    follows the upstream logic. This is a semantic fix for delayed repaints, not
    a relaxation - an immediate `request_repaint()` has `when <= now` and keeps
    the upstream behaviour.
  - Measured after the patch: Z `first_batch` median 161 -> 72 ms, `passes` per
    sample unchanged, `rows` stage median 65 -> 24 ms, Z FAIL -> PASS with all
    seven checks held. The 1 ms tick from the timer boost in #8-#12 is not the
    cause: scenario T still reports `clock=false` (the boost belongs to a visible
    window) while Z now passes.
  - Upstream wish: split `RequestRepaint` into an immediate intent and a deadline
    and apply the outdated filter only to the first; document that
    `request_repaint_after` is the only timer an eframe app has.

15. **A queued `ViewportCommand::Title` is applied on a later pass, so a title
    band reports a batch long after the frame that painted it.** The smoke band
    publishes through `send_viewport_cmd(Title(..))`, which is a queue, not a
    call. When the query has finished the app asks for no further repaint, so the
    pass that would apply the queued command only happens when an unrelated
    message wakes the loop: scenario Z read the band 18-103 ms after the pass that
    had already painted those rows, and the whole first-batch budget failure
    looked like a product defect.
  - Fix in ps-gui, observer side only: while a latency sample is open, publishing
    the band arms one repaint 8 ms later (`TITLE_ARM_POLL`). Outside a sample the
    app still requests nothing, so the idle-window checks (W, T) are unaffected -
    W still reports `frames +0` and `cpu=0ms`.
  - Second-order trap found while fixing it: the title stage used last-write-wins
    stamping, so the fields that keep moving after the batch (`ff`, `wake`,
    reveal) overwrote it and a 61 ms batch reported a 197 ms title stage. Both
    batch-carrying stages are first-write-wins now.
  - Third trap, found when the fix above was already in: a band read identifies
    itself by *query text*, and text alone cannot say which keystroke it answers.
    Scenario Z types the same query (`1-1`) in every sample, so the previous
    sample's settled rows - still on screen because the title arrives one pass
    late - answered for a fresh keystroke, and a ~75 ms round trip was reported
    as 14 ms. A first-batch budget gate passed on data that was not its own.
  - Fix in ps-gui, harness side: the app publishes `LAT_GENERATION` for the
    generation it actually dispatched, and a band read may only start a clock when
    `band.generation == dispatch` (`SettleTrace::observe`). Stale reads are still
    recorded as timeline steps, because what the band was doing instead is the
    diagnostic. Corrected first batch: 32 ms (false) -> 43 ms (true).
  - Production impact for us is nil (outside smoke mode the title is a constant),
    but any app that publishes state through the title can lag arbitrarily while
    idle.
  - Upstream wish: apply `ViewportCommand::Title` when it is received instead of
    on the next pass - it is a window message, not a paint - or at least wake the
    event loop when a command is queued.

16. **eframe still hands a hidden window to `App::ui`, and the wake has three very
    different causes.** `ViewportInfo::visible()` folds `minimized` and
    `occluded` but never our own `ViewportCommand::Visible(false)`, and upstream
    paints invisible windows by polling because Windows sends them no
    `RedrawRequested` (emilk/egui#5229). The guard in `App::ui` therefore has to
    stay in ps-gui, and the passes still arrive: over 3 s hidden we measured
    `frames +0`, `cpu=0ms`, `read_ops=0`, but up to 14 hidden `App::ui` entries.
  - `events.is_empty()` cannot separate an app-authored repaint from the
    framework's invisible-window poll: `request_repaint` also leaves an empty
    queue. So every `request_repaint` that is reachable while hidden
    (`pump_sys`/`pump_ipc` is all `App::logic` does there, which leaves exactly
    six sites: the three wake bridges, the batch-arrived path, `show_window`,
    Settings) leaves one token in `PENDING_ARMS`, and a hidden pass claims at
    most one token. Scenario T now reports three causes and charges only the
    first: `wakes_app` (a product bug - doc 20 forbids it), `wakes_framework`
    (this defect, WARN) and `wakes_external` (desktop focus/modifier churn, WARN).
  - Deliberate change of gate semantics, recorded because it loosens a check: a
    hidden pass the app did not arm is no longer a FAIL on its own. It cannot be
    refused from user code, and every such pass was measured to paint nothing
    (`frames +0`, `cpu=0ms`, `read_ops=0`), so charging it made the gate report
    the framework as a product defect. The hard gates on the hidden window stay:
    painted frames, CPU, disk read ops, and `wakes_app == 0`.
  - Measured: 3 s hidden gave `wakes_app=0` in every run; `wakes_framework` was
    12 on a busy desktop and 0 on a quiet one, `wakes_external` 9 and 0, with the
    first event of each wake named in `wake_detail` (`WindowFocused`,
    `ModifiersChanged`, `no-events`).
  - Upstream wish: fold app-requested invisibility into `ViewportInfo::visible()`
    and expose a `NativeOptions` knob to opt out of invisible-window repaints
    entirely, so an app that hides instead of closing can be fully event-driven.

17. **The GL renderer plus the display-driver ICD owns a private-bytes floor far
    above the doc SS4 memory target.** A process that has drawn nothing but a
    text band already sits at 454.7-456.9 MiB of private bytes before the first
    query, and `pre_init` (measured before the renderer exists) is 1.8 MiB, so the
    floor is the renderer and the ICD, not our allocations.
  - Consequence for the gate: scenario X enforces the doc SS4 ceiling on the
    attributable part (`attributable=16.8 MiB`, `growth=0.0 MiB` over five
    repeated batches) and reports the floor separately as a WARN instead of
    pretending a 40 MiB target is reachable with a GPU context alive.
  - Upstream wish: let an app choose a lower-memory presentation path (or a
    software rasterizer) without giving up the rest of eframe, and document the
    realistic floor per backend.

18. **A frame is not over when `App::ui` returns, so the presentation leg is
    invisible to any stage clock inside the app.** `ViewportCommand::Title` is applied
    by `handle_viewport_output`, which eframe calls *after* `swap_buffers` (vendored
    `native/glow_integration.rs:864` then `:877`, and `:1716` then `:1724` for the
    other redraw path). Everything between "the app decided what to show" and "a
    harness can read it off the title" - immediate-mode tree build, glow paint,
    present, and the wake that follows - happens outside `App::logic`, which is the
    only thing the smoke band priced (`pw`). Scenario Z therefore carried a ~100 ms
    difference between its in-process stages and the observed band that no instrument
    could own.
  - Instrumented as stages instead of a gap: `build` is one finished `App::ui`,
    `paint_gap` is the round trip from the end of the last `App::ui` to the start of
    the next `App::logic`, and Z prints both per sample plus a per-observation
    timeline of `TraceStep{ms, generation, rows, frames}`.
  - Measured (5 first-batch samples, query `1-1`, 8 rows): `build=0ms` in every
    sample, so the list build is *not* the cost; `paint_gap=9-51ms` (median 33 ms) is
    the presentation leg, and the steady-state frames right behind the batch read
    `tail_gap=3-10ms`. With the generation gate (#15) the band's first-batch median
    is 43 ms against an in-app rows stage of 49 ms - the two clocks now agree within
    one pass instead of disagreeing by ~100 ms.
  - Consequence for the budget: the app's own stages meet doc SS4 (`dispatch` 14 ms,
    then the queryd round trip), but any user-visible number carries the present leg
    on top, so 100 ms is the honest first-batch ceiling until the renderer's present
    latency is addressed. Same renderer that owns the memory floor in #17.
  - Upstream wish: report when a frame was actually presented (a callback or a
    `Frame` accessor for `swap_buffers` completion), so latency work has a real
    end-of-frame timestamp instead of a proxy.

19. **`GetWindowTextW` is a blocking cross-thread `SendMessage`, so the smoke
    observer was measuring its own read.** Scenario Z derived the first-batch wait
    from "when did the band last report N rows", and reading another thread's
    window title is a round trip into that thread's message queue: on a loaded
    box the observer arrived 134-150 ms after the keystroke however fast the app
    had painted, so the 100 ms budget (doc SS4) failed on observer latency while
    every in-app stage read `None`. `None` came from a second bug of ours:
    `latency_reset` ran *after* the burst and wiped the stages the settled
    dispatch had already written, so the gate silently scored a set of size zero
    and only the title channel was left to fail.
  - Fixed on both ends. The harness now types everything but the last character,
    waits for that prefix to be the box's query, reads `dispatch_generation()`,
    arms the clock with it, anchors, and only then posts the final key, so the
    keystroke under test is the only one that can own the clock. `trace_settle`
    reads the in-process marks *before* the title and keeps a separate
    `painted_ms`; the tail anchors on whichever clock saw the batch first.
  - The scored clock is the app's own. `first-batch-painted-within-budget`
    charges the `rows` stamp written by the UI thread on the same clock as the
    keystroke, and `first-batch-clock-armed` fails loudly when a sample has no
    stage instead of scoring an empty one. `rows_mark_armed` is why that stamp is
    attributable: a prefix's second painted pass used to claim the settled
    query's batch, the same generation-confusion #15 exposed on the band side.
    Band/paint disagreement is WARN-only now.
  - Measured (query `1-1`, 5 samples, dogfood index of 170 object docs):
    `rows_n=5/5`, `rows` median 57 ms against the 100 ms budget, band median
    30 ms, `publish_lag` median 1 ms - the two clocks agree within one pass
    instead of disagreeing by ~100 ms, and Z reports 8 held checks
    (`pass=12 fail=0 skip=1 synth=4`).
  - Instrumentation tests: `rows_mark_armed_*` (each conjunct below/at/above),
    `settle_trace_*` (first-write-wins on both clocks, tail anchoring),
    `split_last_char_*`, `unattributed_keys_*`, `vk_for_*`,
    `coalescing_allowance_*`, `latency_ms_drops_missing_and_stale_marks`.
  - Upstream wish: a way for a test harness to read application state without a
    blocking window message (a shared-memory band, or a documented read-only
    accessor), so observation cannot become the measured cost.

20. **eframe 0.36 has no non-GPU presentation path, so its renderer layer was
    replaced in-tree (framework kept).** `eframe::run_native` builds either a `wgpu`
    device or a `glow` context; there is no software backend to select, and #17 already
    measured what that costs: 454.7-456.9 MiB of private bytes owned by the renderer and
    the display-driver ICD before the first query. v1.3 §4.1 forbids a GPU context in
    this process at all, so the renderer is now ours:
  - `apps/ps-gui/src/eframe.rs` re-implements only the eframe surface ps-gui uses
    (`NativeOptions`/`ViewportClass`, `Frame`, `App` with `logic`/`ui`/`raw_input_hook`/
    `on_exit`, `CreationContext`, `run_native`) over `egui-winit` + `crate::raster` +
    `softbuffer`. Input, viewport commands, IME and window management still come from
    `egui-winit`/`winit`, so egui is used exactly as upstream intends and a future
    upstream egui bump stays plausible. It replicates eframe 0.36.1 event-loop semantics,
    including the hidden-window repaint throttle #14 relies on.
  - The four vendored patches (#4 first frame while hidden, #12/#14 deferred-repaint
    scheduling, #15 title ordering) live in the shell now; `[patch.crates-io]` keeps only
    the tantivy entry.
  - Measured after the migration (release build, launcher settled, 12 s idle):
    private bytes **52.3 MiB**, working set 71.0 MiB, growth 0.0 MiB, CPU delta 0.00 s.
    Against #17 that is the 455 MiB floor gone, and doc §4's memory target stops
    needing a floor exemption in scenario X.

21. **egui 0.36 merged the default white texture into the font atlas, so solid fills
    go through a filtered atlas - and a custom sampler must clamp.** `TextureManager`
    registers `TextureId::Managed(0)` as one 2048x32 atlas whose white pixel shares the
    texture with glyph coverage, with `TextureOptions::default().magnification == Linear`.
    Naive bilinear at `uv = 0` needs the texel at index `-0.5`; extrapolating with the
    negative weight instead of clamping reads a neighbour under repeat/wrap semantics, so
    fills came back tinted by whatever glyph texel sat next to the white pixel.
  - Fix: `sample_bilinear` clamps its taps to the edge (CLAMP_TO_EDGE) and maps NaN or
    out-of-range uv onto the clamped texel.
  - Regression: `raster::tests::bilinear_clamps_at_the_edge_instead_of_extrapolating`.

22. **`ecolor::Color32` is premultiplied internally in 0.36 and no longer implements
    `Display`.** The tessellator emits premultiplied vertex colors and the font atlas is
    premultiplied, so a CPU pipeline has to interpolate and composite in premultiplied
    space or antialiased glyph edges pick up dark fringes. Textures and the framebuffer are
    therefore premultiplied RGBA8 (`blend_pixel` is premultiplied SrcOver) and
    `write_xrgb` drops alpha only on the last step into softbuffer's XRGB8888 surface.
    Minor API note for traces: no `Display`/`hex()` on `Color32` in 0.36, so the four
    bytes are formatted by hand.

23. **egui's tessellator does not promise triangle winding, and normalizing it wrong
    produced the "whole UI is black" report.** `draw_triangle` normalized winding by
    swapping `v1`/`v2` *after* computing `area2 = cross(v0.pos, v1.pos, v2.pos)`, so
    `inv_area = 1/area2` kept the negative sign. Every clockwise triangle then interpolated
    with barycentric weights that sum to **-1**. The observed arithmetic matched to the
    byte: egui's selection blue (0,92,128) over the 27,27,27 panel came out as (54,0,0),
    i.e. luminance plausible and hue destroyed - which is why the first visual report was
    "one black blob" while the layout was actually correct.
  - Fix: take the absolute area after the swap (`area2 = |cross|`, early-out on 0), the
    standard contract for a rasterizer fed by someone else's tessellator.
  - Lesson for anything that consumes tessellated meshes: winding is not a contract, and a
    signed `inv_area` is a hue bug that tests on symmetric triangles will not catch.
  - Regression: `raster::tests::winding_does_not_change_the_composited_color` (same quad,
    both windings, must composite to the identical color and keep a pure fill pure).

24. **egui has no overlay surface outside the app window, so on a borderless launcher an
    `egui::Window` is clipped by its own host window.** The launcher is deliberately
    borderless and content-height (v1.3 §6.1) while the §28 onboarding card and the error
    banner are ordinary `egui::Window`s laid out in the same viewport. At 760x72 a ~267 dp
    card showed ~40 dp of itself, and the bottom-anchored banner can lose its top on a
    single repaint.
  - App-side fix: measure the overlay that was actually shown (`Window::show` returns the
    final rect, from `area.end`) and size the launcher as
    `max(content height, launcher::height_for_overlay(demand))`, with `OVERLAY_MARGIN` 8 dp
    per side. The measurement never depends on the window height, so the loop cannot
    oscillate, and a closed overlay stops holding the window open one frame later.
  - Verified with window-only capture: the first-run card now renders 760x283 with title,
    privacy line, all five presets, both status lines and both buttons visible.
  - Upstream wish: a per-overlay viewport API that can be positioned and animated without
    each overlay becoming a second OS window with its own focus story.

25. **No per-pixel alpha means two §31.2 numbers are approximated, not implemented.**
    `softbuffer` presents an opaque XRGB8888 surface through GDI, so the doc's 16 dp outer
    radius and 18~24 blur shadow cannot be honest: inside an opaque window a shadow is just
    a dark halo and a corner radius is a lie outside the client area. Current compromise -
    square window corners, radius applied to the content, 1 px border, no painted shadow.
    `DWMWA_WINDOW_CORNER_PREFERENCE` would give real rounded corners on Win11 for free, but
    it is a compositor-policy choice rather than a rendering one, so it waits for an
    explicit decision.

26. **softbuffer 0.4.8 leaves freshly exposed client pixels unpainted (black band), and winit 0.30
    cannot repair them - replaced on Windows by the in-house GDI painter (`src/painter.rs`).**
    Symptom: the bottom of the launcher rendered as a solid dark band right after the reveal, i.e.
    exactly when the window is tallest, on the CPU path where "black" is the colour of freshly
    allocated DIB memory rather than a GPU failure. Two upstream facts, both verified in the
    registry sources, are required at once:
    - winit 0.30.13 `platform_impl/windows/event_loop.rs::register_window_classes` registers the
      window class with `hbrBackground: 0`. `DefWindowProc` therefore has no brush to erase newly
      exposed client pixels with, so nothing in the platform will ever paint them.
    - softbuffer 0.4.8 `backends/win32.rs::present_with_damage` BitBlts *only* its own surface
      rectangle and then calls `ValidateRect(hwnd, NULL)`. That marks pixels it never wrote as
      clean, and it also cancels the `WM_PAINT` that our code could have used to fix them.
    Trigger: doc 43.4 makes the launcher height content-driven, so `process_viewport_commands`
    grows the client area *after* the paint pass. Window-only capture proof:
    `_tmp/shots/variantD2/frame-35_760x614.png` had 137 fully dark rows from row 477, while
    `frame-01_760x620.png` (before the grow) was correct.
    - Workaround, in `src/painter.rs`: per window, one top-down 32 bpp DIB section sized
      `max(frame, client)`, presented with a single `BitBlt` plus at most two `FillRect` pad bands,
      and a `SetWindowProc` subclass that repaints from that DIB on `WM_PAINT`/`WM_SIZE`. Every
      client pixel is then something we drew. Bounded at 8 windows / 16 777 216 px.
    - Notes found while wiring it: after forwarding `WM_PAINT` the update region is already
      validated, so a repaint must use `GetDC` (`BeginPaint` would return an empty rect); and the
      subclass must *not* restore the previous proc at `WM_NCDESTROY`, because another subclass
      (`winapi::install_launcher_no_drag`) may already be chained above ours.
    - `WM_PRINTCLIENT` is deliberately not implemented: keeping `PrintWindow` on the DWM path
      preserves an honest observation channel for the visual harness.
    - Off Windows the softbuffer path is untouched, so `softbuffer` is now a
      `[target.'cfg(not(windows))'.dependencies]` entry - the Windows dependency graph can no
      longer even link a surface or swapchain.
    - Upstream wishes: softbuffer should BitBlt the whole validated client area or damage-validate
      only what it wrote; winit should register a background brush (or document that a
      softbuffer-fed window must own `WM_ERASEBKGND`/`WM_PAINT` itself).

## Visual audit rule (window-only capture)

Screenshots for ps-gui come from `PrintWindow(hwnd, PW_RENDERFULLCONTENT)` cropped to the
window rect (`_tmp/scripts/snap2.py`, driven by `_tmp/scripts/audit_loop.py`). BitBlt of the
same rect from the screen returns black inside the harness session, and any desktop-level
capture drags in whatever is behind a dark UI - that has already produced one false "the UI
is a black blob" verdict. A full-screen grab is never evidence about ps-gui's appearance.

## Remaining documented gaps (v1.3 §31.2 / §29)

- `launcher.rs` `SEARCH_BOX_H = 48` against §31.2 Search height 56 (§6.1 band 54~58), and
  `TABS_H = 36` against §31.2 Type tab height 30. Both shift the whole reveal curve and the
  harness geometry expectations, so they need their own pass instead of a constant edit.
- §29 standard/compact density toggle: not implemented.
- Outer radius 16 / shadow blur 18~24: see #25.
- AGENTS.md §5 100 % line/region coverage for `active/dupgate/exclude/menu/settings/shellmenu`
  is not yet proven with `cargo llvm-cov`.

## Patch direction
Windows-UAT findings (missing typing->search wiring, wild-pointer in the smoke probe,
hidden-start first-frame gate) were fixed in ps-gui code plus the four surgical eframe
patches listed in #4, #12, #14 and #15. Since 2026-10-01 those four live in the local CPU
shell (`src/eframe.rs`) instead of a vendored eframe copy, because v1.3 §4.1 rules out
eframe's GPU backends; the vendored copy is deleted and `[patch.crates-io]` keeps only the
tantivy entry. No major architecture defect was found in egui or winit that would justify a
GUI-lib switch, and the switch remains out of scope by instruction. Scenario W's 75 fps loop
was ours, not the framework's (#11): a diagnostic that wrote the window title once per
frame, fixed by reading frame counters inside the process.
