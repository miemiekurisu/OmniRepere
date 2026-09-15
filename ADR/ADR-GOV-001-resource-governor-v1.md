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
