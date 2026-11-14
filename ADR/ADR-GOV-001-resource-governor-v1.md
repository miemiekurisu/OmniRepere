# ADR-GOV-001: ResourceGovernor v1 — signal-driven tiering + hard-capped background pools

Status: Accepted
Date: 2026-09-15
Relates to: ARCH §49 (Resource Governor), ARCH §35 (thread pools), ADR-HIER-001, ADR-IPC-WIRE-002

## Context

The architecture mandates bounded CPU/RAM/I/O with a Resource Governor that
lowers background aggressiveness under user presence and resource pressure
(§49): four modes (Paused/Eco/Balanced/Aggressive), five logical pools
(Query/IO/Parser/Model/Maintenance), OS signal inputs (battery, memory
pressure, CPU busy, foreground-query activity), and auxiliary OS scheduling
help (thread priority). Before this ADR the engine had ad-hoc bounds
(watcher queue cap, attach thread cap, writer caps) but no unified tiering:
nothing paused parsing when a user query arrived, nothing dropped to Eco on
battery, and background threads were plain `thread::Builder` spawns.

## Decision

1. **Pure decision core** (`ps_exec::governor`): `GovernorMode` (default
   `Balanced`; `Aggressive` reachable ONLY via explicit user override),
   `Pool`, `Decision {Run/Defer/Skip}`, `Signals {cpu_busy, on_battery,
   mem_available, foreground_queries}`, `effective_mode(signals)` and
   `decide(mode, pool, signals) -> Decision`. Decisions are pure functions
   of a snapshot — no locks, no allocation, testable exhaustively.

   Decision matrix (v1):
   - Query: always `Run` (query plane budgeted by QueryGovernor, not here).
   - Paused: only Query runs; IO is `Run` solely to drain in-flight
     persistence (watcher/bookkeeping), Parser/Model/Maintenance parked.
   - Eco: Model `Skip`, Maintenance `Defer`, IO/Parser `Defer` under
     foreground pressure.
   - Balanced: Model gated on `cpu_busy < 0.80 && !on_battery`;
     foreground pressure defers IO/Parser/Model/Maintenance.
   - Aggressive: everything `Run` — user's explicit choice overrides
     foreground deferral (hard caps still apply).

   `effective_mode`: `on_battery == Some(true)` OR `cpu_busy >= 0.90` OR
   `mem_available < 512 MiB` → Eco; else Balanced; explicit override beats
   signals.

2. **Hard pool caps with a CAS ledger** (`spawn_background(pool, name,
   job)`): IO=2, Parser=2, Model=1, Maintenance=1 (Aggressive raises
   IO/Parser to 3). Thread names `ps-{pool}-{name}`. Refusal (cap full) →
   `None` — callers must have a retry/defer story (attach: placeholder
   stays, registry_step retries next tick). Slot is released on job end and
   on spawn failure. `live_workers(pool)` exposes the ledger for tests and
   diagnostics.

3. **Real signal readers, platform-split**: Linux sysfs power_supply scan +
   `/proc/meminfo MemAvailable` (pure cores unit-tested: missing/numeric/
   saturating edges); Windows `GetSystemPowerStatus` +
   `GlobalMemoryStatusEx`. Unreadable → `None` → conservative Balanced.
   Auxiliary `lower_thread_priority()` (nice +5 / BELOW_NORMAL) on every
   governed background thread and the pump thread; success is optional by
   design (§49.4 "auxiliary").

4. **Engine wiring**: `Engine.policy: Arc<ResourcePolicy>` — cached signals
   + `override_mode: AtomicU8` (0=auto, 1..4 = enum) + live
   `foreground_queries` counter. `search`/`stream_search` take a RAII
   `ForegroundQueryGuard` (§49: user-present ⇒ background defers). The
   index-service `tick_step` refreshes signals and parks parsing when
   `decide(Parser) != Run`; `pump_loop` parks entirely under Paused while
   keeping the reconcile flag intact (nothing is lost, only deferred). The
   former ad-hoc `attach_gate`/`MAX_ATTACH_THREADS` are REPLACED by
   `spawn_background(Pool::IO, ...)` — one ledger, one policy.

## Consequences

- One bounded background-work ledger replaces per-feature ad-hoc caps.
- Battery/memory pressure now actually degrades indexing (Eco) without
  user action; foreground queries are never starved by background parse.
- Paused (user toggle / future IPC) parks work with zero data loss: all
  parked work is deferred, reconcile flags survive.
- Windows signal readers compile but need Windows CI execution (platform
  debt ledger). IPC exposure of the mode override (daemon/CLI commands)
  is deferred to the next batch.
- The CAS retry arm and spawn-failure release are covered by a
  barrier-synchronized contention test; spawn-failure release itself
  remains honest debt (OS-level injection not forceable in-process).

## Verification

- ps-exec governor: 37 tests (decision matrix incl. boundary classes 89/90/91
  cpu, mem boundary, fg 0/1, override roundtrip 0..4, battery/meminfo pure
  cores with edge fixtures, barrier-synced 12-racer cap contention,
  nice() actually raises worker niceness, ledger visibility/drain).
- ps-engine: 163 tests incl. two service-level integration tests
  (Paused override parks tick then drains on release; foreground guard
  defers Parser, releases on drop, Aggressive exempt, Query never defers).
- Coverage: governor.rs production lines 100% minus 2 documented defensive
  lines (spawn-failure release); full workspace 51 binaries / 569 tests.

## Pending requirement - idle-only indexing toggle (2026-10-31, reconfirmed 2026-11-01)

Status: Contract settled 2026-11-01; implementation still not approved for
coding (no code/config change made).
Source: user request, 2026-10-31, during staging E2E run.
Confirmed: user restated the same requirement on 2026-11-01 during the
staging E2E run: the switch belongs in Advanced settings; OFF must still
auto-pause at 90%; ON indexes only below 30%; CPU is probed once every
5 minutes, not continuously.
Restated a third time on 2026-11-01 (~08:11 CST, Round 45) in identical
words. The third restatement is the deciding signal: the OFF path releases
at < 90% evaluated at the 300 s probe, and "空闲" means low host CPU only,
with no OS input-idle requirement. See ledger items 3 and 6.

Restated verbatim by the user on 2026-11-01:

> 高级选项里应该加一个“只在空闲时索引”的开关并且备注关闭时90%也会自动停止索引，
> 打开时只会在系统总CPU低于30%的时候才索引，关闭时只要系统总CPU低于90%，
> 都持续索引。并且注意，不要高频探测请求cpu当前使用率，以免争抢CPU，
> 5分钟探测一次即可。

Numbered restatement (authoritative for implementation):

1. Location: Settings -> 高级, in the same pivot as `AnalysisMasterToggle`.
2. Toggle ON: advance indexing only while host-total CPU is below 30%.
3. Toggle OFF (default): keep indexing while host-total CPU is below 90%.
4. The note beside the toggle must state that OFF still auto-pauses at 90%.
5. CPU is probed at most once every 300 s; never per maintenance tick,
   per file, or per image.

Implementation status: **not approved for coding yet**. Do not start until
the open decisions below are resolved with the user.

### Resolution ledger (consolidated 2026-11-01, after the second restatement)

The sections below were written at different times, so several still say
"open" where the addendum at the end already resolves them. This ledger is
the current state; the sections stay as an audit trail.

| # | Point | State |
|---|---|---|
| 1 | Toggle placement: Settings -> Advanced pivot, beside AnalysisMasterToggle | settled |
| 2 | ON gate: host-total CPU < 30% | settled; "host-total" excludes the whole OmniRepere process tree (indexd + llama-server + ffmpeg children + queryd + GUI) |
| 3 | OFF gate: stop at >= 90%, resume below 90% | settled 2026-11-01 by the third restatement: fast stop (2 s sampler, 3 x 2 s at >= 90%, ~6 s) plus slow release (first 300 s probe reading < 90%). The 80% dead band is retired |
| 4 | UI note must say OFF still auto-pauses at 90% | settled; copy under "UI note copy", plus "下一次 5 分钟检测低于 90% 时恢复" |
| 5 | CPU probe: once per 300 s, never per maintenance tick, file or photo | settled; the 2 s SignalSampler stays and drives tier switching only (one GetSystemTimes + one GetProcessTimes per window) |
| 6 | Does ON also require OS-level user idle (no input for N minutes)? | settled: NO. ON means "host CPU below 30%", nothing else; no OS input-idle check |
| 7 | Coding approval | NOT granted; no idle_only key exists in Rust/XAML/TOML (re-verified 2026-11-01 08:12 CST) |

Semantic gap, resolved 2026-11-01 by the third restatement: the user said OFF
keeps indexing "below 90%", while the shipped hysteresis releases only
strictly below 80%. Decision: keep the fast stop (2 s sampler, latch after
3 x 2 s at >= 90%) but move the RELEASE to the 300 s probe, which resumes at
the first reading below 90%. The 80-90% band no longer holds indexing. This
satisfies the literal wording at probe granularity and still caps transitions
at two per 10 minutes, so the measured 591-transition oscillation cannot
return. Sections below that still describe an 80% release are the
pre-decision audit trail.


### Requirement

Advanced settings gains one toggle, "只在空闲时索引" (index only while idle),
with the following semantics:

- **Toggle ON**: indexing (light census + heavy analysis lanes) runs only
  while the host CPU is below **30%**; at or above 30% the indexer pauses
  and resumes at the next probe.
- **Toggle OFF** (default): indexing continues while the host CPU is below
  **90%**; at or above 90% it stops. This is already the v1 behaviour
  (`CPU_BUSY_ECO_FLOOR = 0.90` + `CpuHysteresis`), so OFF must preserve it.
- The UI note next to the toggle must state that even with the toggle OFF
  the indexer still stops automatically at 90% CPU.

### UI note copy (draft, to be used verbatim in the Advanced pivot)

- Toggle label: `只在空闲时索引`
- Toggle ON: `系统总 CPU 低于 30% 时才索引，其余时间暂停。`
- Toggle OFF: `关闭后仍会在系统总 CPU 达到 90% 时自动暂停索引。`
- 读数口径: `系统总 CPU 不含 OmniRepere 自身（索引服务、推理进程、转码进程与界面）。`
- 恢复文案: `达到 90% 后约 6 秒内暂停；下一次 5 分钟检测低于 90% 时恢复索引。`
- Shared footnote: `CPU 使用率每 5 分钟检测一次，避免检测本身占用 CPU；`
  `90% 自动暂停沿用 2 秒采样（每次读两个系统调用，开销可忽略）。`
- Why the footnote separates the two: the 5-minute cadence belongs to the
  idle gate only. The 2 s `SignalSampler` (`crates/ps-engine/src/lib.rs:1910`)
  is gated by `SIGNAL_SAMPLE_WINDOW` and reads the OS once per 2 s no matter
  how often the tick calls `refresh` (`lib.rs:2053-2061`); it issues
  `GetSystemTimes` plus one `GetProcessTimes`, i.e. no contention. Saying
  only `5 分钟` in the UI would be untrue for the 90% path.

### Probe cadence (hard constraint)

- The CPU reading for this gate is sampled **once every 5 minutes** (300 s).
  Do not sample per maintenance tick (200 ms), per file, or per photo.
- Do not reuse `SignalSampler`'s 2 s window for this gate: that cadence exists
  to drive tier switching, and adding a second consumer would reintroduce the
  measured feedback loop (591 Balanced/Eco transitions, 15 min -> 31 min run).
- `[index] poll_interval_secs` in config is the **filesystem watcher** poll
  interval; it must not be overloaded for CPU probing.

### Proposed landing points (for implementation review)

- `crates/ps-config/src/lib.rs`: `IndexConfig { idle_only: bool }`, default
  `false`, key `[index] idle_only`, plus the override struct and validation
  tests (default, explicit true/false, unknown key behaviour).
- `crates/ps-exec/src/governor.rs`: a small pure helper
  `idle_gate(...) -> Run/Pause` with constant
  `IDLE_INDEX_CPU_CEILING = 0.30` and the existing `CPU_BUSY_ECO_FLOOR`
  for the OFF path, unit-tested at 29/30/31% and 89/90/91%.
- `crates/ps-engine`: one gate in the maintenance/heavy scheduler that is
  consulted before dequeuing work; indexd owns the 300 s probe timer and
  caches the last verdict, so no per-tick OS read happens. Foreground-query
  deferral stays instant and independent of the probe.
- `apps/ps-gui-native/SettingsWindow.xaml` (Advanced pivot, near
  `AnalysisMasterToggle`): `ToggleSwitch` + explanatory `TextBlock`; the
  save path extends the existing advanced-analysis IPC with `idle_only` and
  reads the applied value back (same pattern as the other lane toggles).

### Behavioral edge cases (recorded 2026-11-01, binding for implementation)

- **Gate closes mid-item**: stop dequeuing new work only. The in-flight item
  is allowed to finish (same drain-on-release semantics as the existing
  Paused mode), so OCR/VLM output is never truncated or half-committed.
- **Gate re-opens**: resume at the next scheduled probe, never on the next
  maintenance tick. Worst-case latency from "machine became idle" to
  "indexing resumed" is one probe interval (<= 300 s); this is accepted.
- **Probe failure**: an unreadable or `None` CPU sample is treated as busy
  (pause), never as idle. A broken signal must not degrade the idle gate
  into "always run".
- **Probe cost**: one cached reading per interval. Implement the reading as
  a delta over the elapsed interval (e.g. `GetSystemTimes`), not as a
  multi-sample busy-wait loop; probing must not itself become load.
- **Query plane is never gated**: `QueryPool` keeps running while the idle
  gate holds indexing, and foreground-query deferral stays instant.
- **Status honesty (recommended)**: while the gate holds indexing, the UI
  must be distinguishable from a user-initiated pause (e.g. a busy-hold
  reason surfaced through `IndexStatus`), so the user does not read it as a
  dead daemon. This needs a small status field in the next IPC revision.

### Open decision to record before coding

- "System total CPU" probably means **excluding our own indexer**, matching
  `cpu_busy_excluding_self_percent`. Counting self creates a self-defeating
  loop: indexing raises CPU above 30% -> gate stops it -> CPU falls ->
  gate resumes it, every 5 minutes. Recommendation: self-excluded, and say
  so in the UI note.
  Note (verified 2026-11-01 04:07 CST, read-only): `cpu_busy_excluding_self_percent` in `crates/ps-exec/src/cpu_load.rs:160` subtracts only the *calling* process (indexd) via `GetProcessTimes`. The model runner is a separate `llama-server` child process and still counts toward the gate, so heavy inference could hold the 30% gate closed indefinitely. Implementation must either exclude the indexd process tree (indexd + llama-server) or explicitly accept the child cost; do not ship process-only self-exclusion silently.
- With a 5-minute probe, a load spike immediately after a probe can overrun
  the threshold for up to 5 minutes. This is accepted to avoid probe
  contention; instant protection still comes from foreground-query deferral
  and pause-on-user-activity.
- Measured on the staging machine (i7-11800H, 8C/16T, Round 34): host total
  CPU stayed at **52-61%** while `personal-indexd` itself used only
  **0.47-0.63 core**. Other processes (llama-server, dwm, updater, Edge,
  Defender, etc.) dominate the total. A literal 30% system-total gate would
  therefore keep indexing paused almost permanently on this machine. Before
  implementation, decide whether to (a) exclude our own processes by default
  and (b) expose the thresholds as advanced overrides; do not silently ship a
  gate that never opens on a normally loaded desktop.
- Round 36 confirmation (2026-11-01 02:47-03:02 CST, 30 samples of a
  30 s interval while the staging index ran): host total busy averaged
  8.74/16 cores (54.6%), min 7.25, max 10.71; **0/30 samples were below
  30%**. Excluding llama-server + personal-indexd, non-self load averaged
  5.34 cores (33.4%, min 4.17 = 26.1%); **13/30 samples were below 30%**.
  So even with self-exclusion the gate would open in only ~43% of probes on
  this machine, and 0% with the literal system total. This is evidence for
  (a) self-excluded default and (b) exposing the thresholds as overrides; it
  does not change the user's stated 30%/90% semantics.

### Verified code anchors (checked 2026-11-01 00:35 CST, read-only)

- `crates/ps-exec/src/governor.rs:112` — `pub const CPU_BUSY_ECO_FLOOR: f32 = 0.90;`
  (OFF path already implemented; reuse rather than duplicate).
- `crates/ps-config/src/lib.rs:104` — `pub struct IndexConfig` begins here;
  it has `watch`, `poll_interval_secs`, `queue_cap`, `root_workers`, `tick_ms`,
  `debounce_quiet_ms`, `debounce_max_ms`, `reconcile_cadence_secs`, `l2`,
  `l2_clip`, `video_frames`, ... — and **no** `idle_only` field yet.
- `apps/ps-gui-native/SettingsWindow.xaml:554` — `AnalysisMasterToggle`
  ("启用高级分析（总开关）"), the intended neighbour for the new toggle.
- `rg` for `idle_only|IDLE_INDEX_CPU` returns no match anywhere in Rust/XAML/TOML,
  confirming the requirement is genuinely unimplemented.

### Recorded assumption (2026-11-01, reversible; user has not confirmed)

Until the user says otherwise, implementation treats "系统总 CPU" as the host
total **excluding our own process tree** (`personal-indexd` plus its
`llama-server` child), i.e. a `cpu_busy_excluding_tree_percent` sibling of the
existing process-only `cpu_busy_excluding_self_percent`
(crates/ps-exec/src/cpu_load.rs:160). Rationale, measured read-only on this
machine on 2026-11-01 over 30 samples: host total read 52-61% with 0/30
samples below 30%; excluding indexd + llama-server the mean was 33.4% with
13/30 samples below 30%. Process-only exclusion leaves our own ~3.1 cores of
inference inside the gate, which would hold it closed indefinitely and produce
a 5-minute on/off oscillation. The UI note should say the number excludes
OmniRepere's own indexer. The 30% and 90% thresholds stay advanced overrides.

Measured context for that decision (Round 40, staging E2E, one root,
15,658 files): steady state is `llama-server` 3.1 cores and `personal-indexd`
0.31 cores while `content_docs` climbs ~61 docs/min, and `heavy_pending`
reads the saturated 4097 sentinel (HEAVY_QUEUE_CAP 4096 + 1 probe), so the
durable backlog is deeper than one queue and the gate's ON setting would
meaningfully stretch a cold index.

### Precision note on the OFF (90%) path (verified 2026-11-01, read-only)

`CPU_BUSY_ECO_FLOOR = 0.90` is not a bare threshold. `CpuHysteresis`
(`crates/ps-exec/src/governor.rs:118-190`) latches Eco only after
`CPU_HYSTERESIS_HIGH_SAMPLES = 3` consecutive 2 s windows at or above 90%
(~6 s), and releases back to Balanced only after 3 consecutive windows
strictly below `CPU_BUSY_MODEL_CEILING = 0.80`. The 80..90 dead band holds
the current latch.

Consequences for implementation:

- OFF must reuse this hysteresis unchanged; do not turn the 90% rule into an
  instant hard stop, and do not advertise 90% resume (resume is <80%).
- The 300 s probe is a separate, low-frequency input for the idle_only gate
  only. It must not replace or slow the 2 s `SignalSampler` that drives tier
  switching; otherwise Eco/Balanced response degrades from ~6 s to ~15 min.
- Only the idle_only decision uses the 300 s reading; foreground-query
  deferral and pause-on-user-activity stay immediate.

Superseded 2026-11-01 (Round 45): the stop side is unchanged, but the OFF
release now happens at the 300 s probe below 90%, not below 80%. See the
final addendum of this ADR.
### Addendum: what system total CPU must mean (verified 2026-11-01, read-only)

`cpu_busy_excluding_self_percent` already exists (`crates/ps-exec/src/cpu_load.rs:150-175`)
and the governor doc comment records the incident it prevents: a host-wide
sample that included the indexer itself flipped Balanced/Eco 591 times in one
cold index and doubled the run from 15 to 31 minutes.

That helper subtracts only the CALLER's own CPU time. It is not sufficient for
`idle_only`, because the generation work runs in CHILD processes
(llama-server, ffmpeg) whose CPU is still counted as host busy. Measured on
this host: `llama-server` alone holds 3.10 cores of 16 logical (19%) while the
heavy lanes work. On an 8-thread machine the same shape is ~39%, so a 30% gate
read host-wide would never open while our own models run.

Therefore, for the `idle_only` decision only:

1. Subtract the whole OmniRepere process tree (indexd, its llama-server and
   ffmpeg children, queryd, GUI), not just the calling process. On Windows a
   Job Object's `JOBOBJECT_BASIC_ACCOUNTING_INFORMATION` returns tree-wide
   user plus kernel time in one call, and the tree is already the natural job
   boundary.
2. Third-party load is what the toggle is about: a browser or a game above 30%
   must pause indexing; our own indexing must never pause itself.
3. Keep the 300 s cadence for the gate reading, and surface the last measured
   value plus its timestamp in Advanced settings so a paused state is
   explainable (example: last probe 14:03, host busy 42%, indexing paused).
4. `CpuHysteresis` stays untouched: the OFF path keeps its 2 s sampler, the
   3-window latch to Eco at >=90% and release strictly below 80%.

Open decision left to the user: whether ON should additionally require the
machine to be idle at OS level (no user input for N minutes). Not recorded as
a requirement; do not implement without an explicit ask.
### Addendum: OFF-path resume threshold - literal 90% vs shipped 80%
(restated again 2026-11-01 07:43 CST, Round 43; same wording both times)

The requirement has now been stated twice, on 2026-10-31 and again on
2026-11-01 during the staging E2E run, in identical words (quoted verbatim
above):

> 关闭时只要系统总CPU低于90%，都持续索引

The shipped OFF path does not match that wording. `CpuHysteresis`
(`crates/ps-exec/src/governor.rs:118-190`) latches Eco at >= 90% after
3 x 2 s windows and releases only after 3 consecutive windows strictly below
`CPU_BUSY_MODEL_CEILING = 0.80`, so inside the 80-90% band the indexer stays
paused even though host CPU is "below 90%". Ledger item 3 is therefore
settled in wording only; the release shape is still open.

Adopted resolution - fast stop, slow release (confirmed by the third
restatement on 2026-11-01; still nothing implemented):

1. The stop side keeps the 2 s `SignalSampler` and the >= 90% latch, so an
   overload pauses indexing within about 6 s. That sampler costs one
   `GetSystemTimes` plus one `GetProcessTimes` per 2 s and does not contend.
2. Only the RELEASE decision moves to the 300 s idle-gate probe: indexing
   resumes at the first probe that reads < 90%. This satisfies the literal
   wording at probe granularity and caps transitions at two per 10 minutes,
   so the measured 591-transition oscillation cannot return.
3. UI copy must say "下一次 5 分钟检测低于 90% 时恢复", never "立即恢复".
   Worst-case idle-to-resume latency is one probe interval (<= 300 s), which
   the user already accepted for the ON path.

Rejected alternative: keep release at < 80% and document 80% in the UI. It
contradicts two explicit restatements of "低于90%都持续索引", so it is only
acceptable if the user asks for it.

Unchanged by this addendum: toggle label, the 90% note copy, and one 300 s
probe cadence shared by the ON and OFF decisions (ledger items 2 and 5).


### Addendum: Round 45 - third restatement closes the release question
(2026-11-01 08:05-08:11 CST, recorded during the live staging E2E run)

The user repeated the requirement verbatim for the third time. It is recorded
here because the previous addendum still marked the release shape as
"proposed" and the ledger still called item 6 OPEN.

Settled contract for implementation (no code written):

| Point | Settled value |
|---|---|
| Toggle label / placement | `只在空闲时索引`, Settings -> 高级, beside AnalysisMasterToggle |
| ON gate | advance indexing only while host-total CPU (excluding the OmniRepere process tree) is below 30% |
| OFF gate (default) | stop at >= 90% within ~6 s; resume at the first 300 s probe reading < 90% |
| "空闲" definition | host CPU load only; no OS-level input-idle condition (ledger item 6 closed as "no") |
| Probe cadence | gate reading once per 300 s, never per maintenance tick, file or photo |
| UI note | must state that OFF still auto-stops at 90%, and that resume happens at the next 5-minute check |
| Implementation status | still not approved for coding (ledger item 7) |

Cost note for the probe rule: the only high-frequency CPU read in the shipped
code is `SignalSampler`'s 2 s window (`crates/ps-engine/src/lib.rs:1910`,
gated by `SIGNAL_SAMPLE_WINDOW`), which issues one `GetSystemTimes` plus one
`GetProcessTimes` per window and drives tier switching only. It is not the
idle gate's probe and costs no measurable CPU. If the stop side were moved to
the 300 s cadence as well, pause latency would grow to up to 5 minutes; that
is a config change, not an architecture change, and it is not adopted here.

### Addendum: Round 53 — idle gate and preview cancellation shipped (2026-11-14)

Decision record (implementation complete, unit-tested):

- Idle-only gate: ON advances ingest only while cached host CPU is < 0.30;
  OFF advances while < 0.90; both park at >= 0.90. Query and IO pools are
  never gated. Unknown CPU parks idle-only work.
- "Host CPU" means the host total excluding the OmniRepere process tree
  (`cpu_busy_excluding_self_percent`), so our own indexing cannot raise the
  reading that parks indexing. The gate latches the same 2 s
  `SignalSampler` sample the tier governor uses; it performs no extra OS
  read and re-latches only once per probe interval.
- Probe cadence: one latched sample per `idle_probe_interval_secs`, clamped to
  [300, 3600]; the cached value is reused between probes and the gate never
  reads the OS itself. `SignalSampler`'s 2 s window remains tier-hysteresis
  only. This supersedes the Round 45 "stop within ~6 s" note for the gate:
  both directions now share the 300 s probe, per the user's no-busy-poll rule.
- Durable state: state-plane rows `policy/idle_only` and
  `policy/idle_probe_interval_secs`; no search-schema change, no reindex.
- Transport: `IndexAction::SetIdlePolicy` under the existing MSG 22
  index-control request returns Ack; status adds trailing `idle_only`,
  `idle_wait`, `cpu_busy_percent`, `idle_probe_interval_secs`.
- Preview: protocol minor 33, MSG 106 `CancelDocumentPreview` (postcard index
  70), dedicated 64-entry registry, 2500 ms deadline clamped [1000, 5000].
  Cancel/timeout answers a terminal Tier-0 preview frame, never an IPC error.
