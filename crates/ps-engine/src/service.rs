//! Batch 1A/1C bridge services.
//!
//! `IndexIngestVisitor`: streaming scanner → backend batches (used by
//! `Engine::scan_root`). `IndexService`: the daemon-side maintenance plane
//! driving per-root watchers and incremental indexing (Batch 1B/1C, doc
//! §11/§12/§52): one loop thread reconciles business-truth roots with the
//! engine registry, then ticks every live indexer via `process_pending`
//! (which routes through `reconcile` whenever a reconcile source is set).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::Engine;
use ps_fs::{ScanVisitor, ScannedFile, WatchMode};
use ps_search::backend::{IndexOp, LexicalField, SearchBackend, SearchDoc};

const INGEST_CHUNK: usize = 2_000;
/// Bounded commit retry policy (ADR-SEARCH-002): the upstream Windows race
/// fails ~1/20 commits; exponential backoff 250ms*2^k over 4 attempts ≈ 3.75s
/// then the batch is skipped (warn + continue) so one busy window never
/// stalls the scan. A later rescan heals the gap.
const RETRY_ATTEMPTS: u32 = 4;
const RETRY_BACKOFF_BASE_MS: u64 = 250;

pub struct IndexIngestVisitor<'a, B: SearchBackend> {
    backend: &'a B,
    pending: Vec<IndexOp>,
    files_seen: u64,
    /// Root cause of the last failed flush, if any (ADR-SEARCH-002).
    error: Option<String>,
    /// Files whose batch was skipped after commit failures.
    skipped_files: u64,
}

impl<'a, B: SearchBackend> IndexIngestVisitor<'a, B> {
    pub fn new(backend: &'a B) -> Self {
        Self {
            backend,
            pending: Vec::with_capacity(INGEST_CHUNK),
            files_seen: 0,
            error: None,
            skipped_files: 0,
        }
    }

    /// Flushes the pending batch with bounded retry (ADR-SEARCH-002): the
    /// upstream Windows commit race fails ~1/20 commits; failing batches are
    /// skipped (warn + continue) and healed by the next rescan.
    pub fn flush(&mut self) -> Result<(), String> {
        if let Some(err) = self.error.clone() {
            return Err(err);
        }
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut last_err: Option<String> = None;
        for attempt in 0..=RETRY_ATTEMPTS {
            match self.backend.apply_batch(&self.pending) {
                Ok(_token) => {
                    self.pending.clear();
                    return Ok(());
                }
                Err(e) => {
                    last_err = Some(e.to_string());
                    if attempt < RETRY_ATTEMPTS {
                        std::thread::sleep(Duration::from_millis(RETRY_BACKOFF_BASE_MS << attempt));
                    }
                }
            }
        }
        let msg = last_err.unwrap_or_else(|| "ingest failed with no error detail".to_owned());
        self.error = Some(msg.clone());
        Err(msg)
    }

    /// Root-cause failure recorded by the last failed flush, if any.
    pub fn error(&self) -> Option<&String> {
        self.error.as_ref()
    }

    /// Files whose batch was skipped after commit failures (warn policy).
    pub fn skipped_files(&self) -> u64 {
        self.skipped_files
    }

    /// Drops the failed batch: warn + continue. A refused writer lock must
    /// not stall the whole scan; a later rescan heals the gap.
    fn skip_pending(&mut self) {
        let bad = std::mem::take(&mut self.pending);
        self.skipped_files += bad.len() as u64;
        self.error = None;
        tracing::warn!(
            skipped = bad.len() as u64,
            "ingest batch skipped after repeated commit failures; rescan will heal the gap"
        );
    }
}

impl<B: SearchBackend> ScanVisitor for IndexIngestVisitor<'_, B> {
    fn visit(&mut self, file: &ScannedFile) -> bool {
        let mut fields = HashMap::with_capacity(4);
        fields.insert(LexicalField::Name, file.file_name.clone());
        // single truth: the full physical path as display projection (doc §34)
        fields.insert(LexicalField::Path, file.path.to_string_lossy().into_owned());
        fields.insert(LexicalField::Extension, file.extension.clone());
        fields.insert(
            LexicalField::Body,
            String::new(), // content search lands with ContentIndex (1D)
        );
        let doc = SearchDoc {
            object_id: ps_search::ObjectId(crate::path_object_id(&file.path)),
            parent_object_id: None,
            fields,
        };
        self.pending.push(IndexOp::Upsert(doc));
        self.files_seen += 1;
        if self.pending.len() >= INGEST_CHUNK && self.flush().is_err() {
            self.skip_pending();
        }
        true
    }
}

/// Knobs for the maintenance loop. All bounded (doc §6/§52).
#[derive(Debug, Clone)]
pub struct IndexServiceConfig {
    /// Maintenance loop period: registry reconciliation + indexer ticks.
    pub tick: Duration,
    /// Watch strategy handed to every registered root.
    pub watch: WatchMode,
    /// Per-root watcher queue cap (drop-new + reconcile on overflow).
    pub queue_cap: usize,
    /// Per-root indexer policy (debounce windows, reconcile cadence,
    /// scan/content budgets).
    pub indexer: crate::indexer::IndexerConfig,
}

impl Default for IndexServiceConfig {
    fn default() -> Self {
        Self {
            tick: Duration::from_millis(200),
            watch: WatchMode::Native,
            queue_cap: 8_192,
            indexer: crate::indexer::IndexerConfig::default(),
        }
    }
}

/// Runs the daemon-side indexing loop on one dedicated thread.
pub struct IndexService {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl IndexService {
    /// Starts with defaults (200 ms tick, native watcher, 8k queue cap).
    pub fn start(engine: Arc<Engine>) -> Self {
        Self::start_with(engine, IndexServiceConfig::default())
    }

    pub fn start_with(engine: Arc<Engine>, config: IndexServiceConfig) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = Arc::clone(&stop);
            match std::thread::Builder::new()
                .name("ps-index-service".into())
                .spawn(move || maintenance_loop(engine, config, stop))
            {
                Ok(handle) => Some(handle),
                // engine stays functional without the loop: callers handle
                // a None thread same as a stopped service
                Err(e) => {
                    tracing::error!(error = %e, "index service thread spawn failed");
                    None
                }
            }
        };
        Self { stop, thread }
    }

    /// Stops the loop thread. Does NOT unregister roots: shutdown paths call
    /// `Engine::shutdown_indexers` explicitly after the loop is joined.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn maintenance_loop(engine: Arc<crate::Engine>, config: IndexServiceConfig, stop: Arc<AtomicBool>) {
    loop {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        if !engine.is_paused() {
            registry_step(&engine, &config);
            tick_step(&engine);
        }
        std::thread::sleep(config.tick);
    }
}

/// Brings business truth (enabled roots) and the engine registry in line:
/// register missing enabled roots, unregister those gone or disabled.
/// Registration failures are bounded retries (next tick), never panics.
fn registry_step(engine: &Arc<crate::Engine>, config: &IndexServiceConfig) {
    let roots = match engine.list_roots() {
        Ok(roots) => roots,
        Err(e) => {
            // transient (store lock/IO): skip this tick, retry with backoff
            tracing::warn!(error = %e, "business roots unavailable; skipping registry step");
            return;
        }
    };
    let mut wanted: std::collections::HashMap<u64, String> = HashMap::with_capacity(roots.len());
    for root in roots {
        if !root.enabled {
            continue;
        }
        let root_id = u64::try_from(root.id).unwrap_or(u64::MAX);
        wanted.insert(root_id, root.path.clone());
    }
    for root_id in engine.registered_roots().unwrap_or_default() {
        if !wanted.contains_key(&root_id)
            && let Err(e) = engine.unregister_root(root_id)
        {
            tracing::warn!(root = root_id, error = %e, "unregister failed");
        }
    }
    for (root_id, path) in wanted {
        if let Err(e) = engine.register_root(
            root_id,
            std::path::PathBuf::from(&path),
            config.watch,
            config.queue_cap,
            config.indexer.clone(),
        ) {
            tracing::warn!(root = root_id, path = %path, error = %e, "root registration deferred");
        }
    }
}

/// One bounded pass over every live indexer. `process_pending` routes into
/// a full reconcile whenever any reconcile source (overflow, watcher loss,
/// persisted flag) is set, so this single call is enough per root.
fn tick_step(engine: &Arc<crate::Engine>) {
    // §49: refresh the governor's signal snapshot (cheap cached reads) at
    // the tick cadence; decisions below come from this snapshot.
    engine.policy.refresh();
    // ADR-HEAVY-001: refill only when the bounded in-memory queue has drained.
    // A longer durable backlog is armed for reconcile by the capped scan.
    if let Err(e) = engine.refill_heavy_backlog() {
        tracing::warn!(error = %e, "heavy backlog refill failed");
    }
    // Paused parks the parse/index tick entirely (work stays pending in
    // the bounded queues; Eco still ticks — metadata incremental).
    if engine.policy.decide(ps_exec::governor::Pool::Parser) != ps_exec::governor::Decision::Run {
        return;
    }
    for (root_id, indexer) in match engine.runtime_snapshot() {
        Ok(fetched) => fetched,
        Err(e) => {
            tracing::warn!(error = %e, "indexer snapshot failed");
            return;
        }
    } {
        if let Err(e) = indexer.process_pending() {
            // A failed pass may have skipped batches (commit races, io
            // errors). Marking reconcile turns the NEXT tick into a full
            // rescan so a skipped modify can never leave the index stale
            // until the cadence timer fires (doc §24 recovery).
            indexer.mark_needs_reconcile();
            tracing::warn!(root = root_id, error = %e, "indexer pass failed; reconcile re-armed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::tmp_dir;
    use crate::timed_test;
    use ps_ipc::{Request, Response, RootStatus, SearchHit};
    use std::time::Instant;

    fn make_engine(name: &str) -> Arc<Engine> {
        let dir = tmp_dir("ps-engine", name);
        Arc::new(Engine::open(&dir).expect("engine opens"))
    }

    fn make_config(watch: WatchMode) -> IndexServiceConfig {
        IndexServiceConfig {
            tick: Duration::from_millis(40),
            watch,
            queue_cap: 1_024,
            // tight debounce windows keep the convergence waits short and
            // deterministic inside the watchdog budget (timed_test 8s cap)
            indexer: crate::indexer::IndexerConfig {
                debounce_quiet: Duration::from_millis(120),
                debounce_max: Duration::from_millis(300),
                reconcile_cadence: Duration::from_secs(65),
                ..crate::indexer::IndexerConfig::default()
            },
        }
    }

    fn poll_until<T>(label: &str, secs: u64, mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            if let Some(value) = probe() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "condition not reached before deadline: {label}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn add_root(engine: &Engine, corpus: &std::path::Path, label: &str) -> i64 {
        let ack = engine.handle(Request::AddRoot {
            root: corpus.to_string_lossy().into_owned(),
            label: label.to_owned(),
        });
        match ack {
            Response::Ack { message } => message
                .split_whitespace()
                .nth(1)
                .and_then(|word| word.parse::<i64>().ok())
                .unwrap_or_else(|| panic!("no root id in {message:?}")),
            other => panic!("{other:?}"),
        }
    }

    fn search_hits(engine: &Engine, query: &str) -> Vec<SearchHit> {
        match engine.handle(Request::Search {
            query: query.to_owned(),
            top_k: 10,
        }) {
            Response::SearchFound { hits, .. } => hits,
            other => panic!("search failed: {other:?}"),
        }
    }

    fn root_status(engine: &Engine, id: i64) -> Option<RootStatus> {
        match engine.handle(Request::IndexStatus) {
            Response::IndexInfo { status } => status.roots.into_iter().find(|root| root.id == id),
            other => panic!("{other:?}"),
        }
    }

    fn wait_status(
        label: &str,
        engine: &Engine,
        root_id: i64,
        secs: u64,
        cond: impl Fn(&RootStatus) -> bool,
    ) -> RootStatus {
        poll_until(label, secs, || {
            root_status(engine, root_id).filter(|status| cond(status))
        })
    }

    #[derive(Debug)]
    struct AlwaysFailBackend;

    impl SearchBackend for AlwaysFailBackend {
        fn open(_dir: &std::path::Path) -> ps_search::backend::LexicalResult<Self> {
            Ok(Self)
        }

        fn apply_batch(
            &self,
            _ops: &[IndexOp],
        ) -> ps_search::backend::LexicalResult<ps_search::backend::CommitToken> {
            Err(ps_search::backend::LexicalError::Backend(
                "commit race".to_owned(),
            ))
        }

        fn search(
            &self,
            _request: &ps_search::backend::LexicalRequest,
        ) -> ps_search::backend::LexicalResult<ps_search::backend::LexicalTopK> {
            Ok(ps_search::backend::LexicalTopK {
                generation_id: 0,
                hits: Vec::new(),
            })
        }

        fn get(
            &self,
            _object_id: ps_search::ObjectId,
        ) -> ps_search::backend::LexicalResult<Option<SearchDoc>> {
            Ok(None)
        }

        fn reload(&self) -> ps_search::backend::LexicalResult<()> {
            Ok(())
        }

        fn compact(
            &self,
            _budget: ps_search::backend::CompactBudget,
        ) -> ps_search::backend::LexicalResult<()> {
            Ok(())
        }

        fn stats(&self) -> ps_search::backend::LexicalResult<ps_search::backend::SearchStats> {
            Ok(ps_search::backend::SearchStats {
                doc_count: 0,
                segment_count: 0,
                segments: Vec::new(),
                generation_id: 0,
            })
        }
    }

    timed_test!(
        index_ingest_visitor_skips_batch_after_repeated_commit_failures,
        30,
        {
            let backend = AlwaysFailBackend;
            let root = tmp_dir("ps-engine", "visitor-fail");
            let mut visitor = IndexIngestVisitor::new(&backend);

            for i in 0..INGEST_CHUNK {
                let path = root.join(format!("file-{i}.txt"));
                visitor.visit(&ScannedFile {
                    file_name: format!("file-{i}.txt"),
                    extension: "txt".to_owned(),
                    path,
                    size: 1,
                    modified: None,
                });
            }

            assert!(
                visitor.pending.is_empty(),
                "failed batch is skipped instead of retried forever"
            );
            assert_eq!(
                visitor.skipped_files(),
                u64::try_from(INGEST_CHUNK).expect("chunk fits u64")
            );
            assert!(
                visitor.error().is_none(),
                "skip clears the sticky commit error for later chunks"
            );
            assert!(visitor.flush().is_ok(), "empty flush succeeds");
        }
    );

    timed_test!(service_registers_and_indexes_enabled_root, 30, {
        let engine = make_engine("service-basic");
        let corpus = tmp_dir("ps-engine", "service-basic-corpus");
        std::fs::write(corpus.join("hello.txt"), "greetings body words").unwrap();
        let root_id = add_root(&engine, &corpus, "basic");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(80))),
        );
        let status = wait_status(
            "initial reconcile indexes 1 file",
            &engine,
            root_id,
            20,
            |status| status.indexed_files == 1,
        );
        assert!(status.watcher_alive, "{status:?}");
        // needs_reconcile may legitimately re-arm at any moment from
        // watcher-side io-error events; settle within a bounded window
        // instead of racing the flag release exactly once
        let settled = wait_status(
            "reconcile flag clears after clean pass",
            &engine,
            root_id,
            5,
            |status| !status.needs_reconcile,
        );
        assert!(!settled.needs_reconcile);
        service.stop();
    });

    timed_test!(create_modify_delete_converge_through_service, 60, {
        let engine = make_engine("service-cmd");
        let corpus = tmp_dir("ps-engine", "service-cmd-corpus");
        std::fs::write(corpus.join("alpha.txt"), "seed text".as_bytes()).unwrap();
        let root_id = add_root(&engine, &corpus, "cmd");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(80))),
        );
        wait_status(
            "initial reconcile indexes 1 file",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );

        // create
        std::fs::write(corpus.join("novel.txt"), "brandnew word".as_bytes()).unwrap();
        wait_status(
            "create converges indexed_files == 2",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 2,
        );
        let indexed = poll_until("brandnew becomes searchable", 30, || {
            let hits = search_hits(&engine, "brandnew");
            (!hits.is_empty()).then_some(hits)
        });
        assert!(
            indexed.iter().any(|hit| hit.name.contains("novel")),
            "create became searchable: {indexed:?}"
        );

        // modify: the old body token disappears, the new one appears.
        // The rewrite deliberately lands fast (well under one second of the
        // create event): regressions to second-resolution change detection
        // must be caught here, not only in ps-fs watcher unit tests.
        std::fs::write(corpus.join("novel.txt"), "replaced text".as_bytes()).unwrap();
        poll_until("brandnew disappears after modify", 30, || {
            let hits = search_hits(&engine, "brandnew");
            hits.is_empty().then_some(())
        });
        let replaced = poll_until("replaced becomes searchable", 30, || {
            let hits = search_hits(&engine, "replaced");
            (!hits.is_empty()).then_some(hits)
        });
        assert!(
            replaced.iter().any(|hit| hit.name.contains("novel")),
            "modify became searchable: {replaced:?}"
        );

        // delete (Gone)
        std::fs::remove_file(corpus.join("novel.txt")).unwrap();
        wait_status(
            "delete converges indexed_files == 1",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );
        service.stop();
    });

    // ---- §49 ResourceGovernor wiring ------------------------------------

    timed_test!(governor_paused_override_parks_tick_and_resume_drains, 60, {
        let engine = make_engine("governor-park");
        let corpus = tmp_dir("ps-engine", "governor-park-corpus");
        let root_id = add_root(&engine, &corpus, "governor");

        // Override Paused (§49.2: user may park background work). The
        // registry step keeps running — the root still attaches; the
        // PARSE tick is what parks.
        engine
            .policy
            .set_mode_override(Some(ps_exec::governor::GovernorMode::Paused));
        assert_eq!(
            engine.policy.current_mode(),
            ps_exec::governor::GovernorMode::Paused
        );

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        std::fs::write(corpus.join("parked.txt"), "parked body text".as_bytes()).unwrap();
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(150));
            assert!(
                root_status(&engine, root_id).unwrap().indexed_files == 0,
                "governor Paused parks the parse tick"
            );
        }

        // Release to the signal-driven auto tier: the parked work drains.
        engine.policy.set_mode_override(None);
        let status = wait_status(
            "governor resume drains parked files",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );
        assert_eq!(status.indexed_files, 1);
        service.stop();
    });

    timed_test!(governor_foreground_query_defers_background_tick, 30, {
        let engine = make_engine("governor-fg");
        // The auto tier is Balanced on a signal-less desktop; a live
        // foreground query must flip background pools to Defer (§49).
        engine.policy.refresh();
        assert_eq!(
            engine.policy.decide(ps_exec::governor::Pool::Parser),
            ps_exec::governor::Decision::Run,
            "no foreground query: background may run"
        );
        {
            let _guard = crate::enter_foreground_query(&engine.policy);
            engine.policy.refresh();
            assert_eq!(
                engine.policy.decide(ps_exec::governor::Pool::Parser),
                ps_exec::governor::Decision::Defer,
                "live foreground query defers background pools"
            );
            // the query pool itself NEVER defers
            assert_eq!(
                engine.policy.decide(ps_exec::governor::Pool::Query),
                ps_exec::governor::Decision::Run
            );
        }
        engine.policy.refresh();
        assert_eq!(
            engine.policy.decide(ps_exec::governor::Pool::Parser),
            ps_exec::governor::Decision::Run,
            "guard drop releases the deferral"
        );
        // aggressive ignores foreground pressure (user's explicit choice)
        engine
            .policy
            .set_mode_override(Some(ps_exec::governor::GovernorMode::Aggressive));
        {
            let _guard = crate::enter_foreground_query(&engine.policy);
            engine.policy.refresh();
            assert_eq!(
                engine.policy.decide(ps_exec::governor::Pool::Parser),
                ps_exec::governor::Decision::Run,
                "aggressive overrides foreground deferral"
            );
        }
        engine.policy.set_mode_override(None);
    });

    timed_test!(pause_freezes_and_resume_drains, 60, {
        let engine = make_engine("service-pause");
        let corpus = tmp_dir("ps-engine", "service-pause-corpus");
        let _corpus = std::fs::create_dir_all(&corpus);
        let root_id = add_root(&engine, &corpus, "pause");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        // settle: the empty root converges once
        wait_status(
            "empty root reconciles once",
            &engine,
            root_id,
            20,
            |status| !status.needs_reconcile,
        );

        let _ = engine.handle(Request::IndexControl {
            action: ps_ipc::IndexAction::Pause,
        });

        std::fs::write(corpus.join("frozen.txt"), "hold body".as_bytes()).unwrap();
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(150));
            assert!(
                root_status(&engine, root_id).unwrap().indexed_files == 0,
                "paused service must not index"
            );
        }

        let _ = engine.handle(Request::IndexControl {
            action: ps_ipc::IndexAction::Resume,
        });
        // Load-sensitive: the service thread shares the scheduler with
        // every other parallel test process; the condition itself is a
        // poll-tick away, only scheduling latency varies.
        wait_status(
            "resume drains paused create",
            &engine,
            root_id,
            90,
            |status| status.indexed_files == 1,
        );
        service.stop();
    });

    timed_test!(remove_root_purges_docs_state_and_registry, 60, {
        let engine = make_engine("service-remove");
        let corpus = tmp_dir("ps-engine", "service-remove-corpus");
        std::fs::write(corpus.join("victim.txt"), "doomed body".as_bytes()).unwrap();
        let root_id = add_root(&engine, &corpus, "remove");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        wait_status("victim indexed", &engine, root_id, 30, |status| {
            status.indexed_files == 1
        });
        assert!(!search_hits(&engine, "doomed").is_empty());

        let _ = engine.handle(Request::RemoveRoot { id: root_id });
        poll_until("doomed purged from search", 30, || {
            search_hits(&engine, "doomed").is_empty().then_some(())
        });
        match engine.handle(Request::ListRoots) {
            Response::RootList { roots } => assert!(roots.is_empty(), "{roots:?}"),
            other => panic!("{other:?}"),
        }
        service.stop();
    });

    timed_test!(disabled_root_unregisters_but_keeps_data, 60, {
        let engine = make_engine("service-disable");
        let corpus = tmp_dir("ps-engine", "service-disable-corpus");
        std::fs::write(corpus.join("kept.txt"), "persist body".as_bytes()).unwrap();
        let root_id = add_root(&engine, &corpus, "disable");

        let mut service = IndexService::start_with(
            Arc::clone(&engine),
            make_config(WatchMode::PollWith(Duration::from_millis(60))),
        );
        wait_status(
            "kept indexed before disable",
            &engine,
            root_id,
            30,
            |status| status.indexed_files == 1,
        );

        let _ = engine.handle(Request::SetRoot {
            id: root_id,
            enabled: false,
        });
        let status = wait_status(
            "watcher torn down after disable",
            &engine,
            root_id,
            20,
            |status| !status.watcher_alive,
        );
        assert!(!status.watcher_alive);
        assert!(
            !search_hits(&engine, "persist").is_empty(),
            "unregister keeps indexed data"
        );
        service.stop();
    });

    timed_test!(legacy_scanroot_still_streams_object_plane, 60, {
        let engine = make_engine("legacy-scan");
        let corpus = tmp_dir("ps-engine", "legacy-scan-corpus");
        std::fs::write(corpus.join("报表摩托车.xlsx"), b"x").unwrap();
        let response = engine.handle(Request::ScanRoot {
            root: corpus.to_string_lossy().into_owned(),
        });
        assert!(
            matches!(response, Response::ScanDone { files: 1, .. }),
            "{response:?}"
        );
    });
}
