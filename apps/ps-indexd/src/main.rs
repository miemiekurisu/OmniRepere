use std::sync::Arc;

use anyhow::Context;
use tracing::{info, warn};

use ps_engine::indexer::IndexerConfig;
use ps_engine::service::IndexServiceConfig;
use ps_engine::{Engine, IndexService};
use ps_ipc::{Response, ServerShutdown, serve_until};

use ps_config::{IndexConfig, WatchPolicy};
use ps_fs::WatchMode;
use ps_log::RollingLogWriter;

/// Config loading, fail-closed on an explicit-but-missing config path:
/// silently falling back to the default config would materialize a
/// relative `data/` index tree in the CWD (repo pollution, UAT spill
/// class of bug). Tests always pass an absolute path that exists.
fn engine_config() -> anyhow::Result<ps_config::Config> {
    engine_config_from(std::env::args_os().skip(1))
}

fn engine_config_from<P, I>(mut args: I) -> anyhow::Result<ps_config::Config>
where
    P: AsRef<std::path::Path>,
    I: Iterator<Item = P>,
{
    let path = args
        .next()
        .map(|path| std::path::PathBuf::from(path.as_ref()));
    if let Some(path) = &path
        && !path.try_exists().unwrap_or(false)
    {
        anyhow::bail!(
            "config file not found: {} (config paths must exist; engine refuses to fall back to a CWD-relative data dir)",
            path.display()
        );
    }
    ps_config::Config::load(path.as_deref()).context("load config")
}

fn init_tracing(config: &ps_config::Config) {
    let filter = ps_log::env_filter_from_env();
    let writer =
        RollingLogWriter::open(ps_log::log_file_path(&config.data.data_dir, "indexd"), true);
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .init();
}

/// Config → engine policy mapping. Same mapping as ps-daemon: clamps are
/// already applied by ps-config; this is the single ingest-policy place.
fn index_service_config(index: &IndexConfig) -> IndexServiceConfig {
    let watch = match index.watch {
        WatchPolicy::Auto => {
            WatchMode::JournalWith(std::time::Duration::from_secs(index.poll_interval_secs))
        }
        WatchPolicy::Poll => {
            WatchMode::PollWith(std::time::Duration::from_secs(index.poll_interval_secs))
        }
        WatchPolicy::Slow => {
            WatchMode::PollSlow(std::time::Duration::from_secs(index.poll_interval_secs))
        }
        WatchPolicy::Journal => {
            WatchMode::JournalWith(std::time::Duration::from_secs(index.poll_interval_secs))
        }
    };
    IndexServiceConfig {
        tick: std::time::Duration::from_millis(index.tick_ms),
        watch,
        queue_cap: index.queue_cap,
        root_workers: index.root_workers,
        indexer: IndexerConfig {
            debounce_quiet: std::time::Duration::from_millis(index.debounce_quiet_ms),
            debounce_max: std::time::Duration::from_millis(index.debounce_max_ms),
            reconcile_cadence: std::time::Duration::from_secs(index.reconcile_cadence_secs),
            l2: l2_enabled(index.l2),
            l2_clip: l2_clip_enabled(index.l2_clip),
            video_frames: index.video_frames,
            video_asr_seconds: index.video_asr_seconds,
            concepts: index.concepts,
            ..IndexerConfig::default()
        },
    }
}

/// L2 lever composition (ADR-MODEL-005 §70A): config flag OR the process
/// env (`PS_L2=1`). The VLM engine stays lazy either way — artifacts and
/// the plane's spawn-once contract gate the actual subprocess.
fn l2_enabled(config_flag: bool) -> bool {
    l2_enabled_with(config_flag, std::env::var(ps_engine::L2_GATE_ENV).ok())
}

fn l2_enabled_with(config_flag: bool, env: Option<String>) -> bool {
    match env.as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => config_flag,
    }
}

/// L2-CLIP lever (ADR-MODEL-005 §1a elected M-CLIP): config flag OR the
/// process env (`PS_L2_CLIP=1`); `PS_L2_CLIP=0` on the engine open path
/// still fails closed (artifacts gate stays the second wall).
fn l2_clip_enabled(config_flag: bool) -> bool {
    l2_clip_enabled_with(config_flag, std::env::var(ps_engine::L2_CLIP_GATE_ENV).ok())
}

fn l2_clip_enabled_with(config_flag: bool, env: Option<String>) -> bool {
    match env.as_deref() {
        Some("0") => false,
        Some("1") => true,
        _ => config_flag,
    }
}

fn main() -> anyhow::Result<()> {
    let config = engine_config()?;
    init_tracing(&config);
    // Adopt the ingest scheduling class before any worker, watcher or
    // model lane exists: the process class is inherited by every thread
    // spawned afterwards and, on Windows, a thread's I/O priority is
    // derived from it, so one call yields both the core and the disk
    // queue (AGENTS 1/35). A plane that cannot reclass itself is still a
    // working plane, so a refusal is logged, never fatal.
    match ps_exec::priority::apply_token(
        config.index.priority,
        ps_exec::priority::ProcessPriority::BelowNormal,
    ) {
        Ok(class) => info!(
            priority = class.token(),
            in_force = ?ps_exec::priority::current().map(|force| force.token()),
            "ingest scheduling class adopted"
        ),
        Err(error) => warn!(error = %error, "keeping the inherited scheduling class"),
    }
    // Full writer engine: tantivy writers, EngineState single-writer,
    // model planes for the ingest lanes (ADR-EXEC-002).
    let engine = std::sync::Arc::new(
        Engine::open(&config.data.data_dir)
            .map_err(|e| anyhow::anyhow!("open engine planes: {e}"))
            .context("open engine planes")?,
    );
    // KI-2026-11-14-01: seed the idle-only gate before any worker, watcher
    // or maintenance tick can decide. The interval is clamped by the engine
    // to [300, 3600] s, so a bad config value can never create a CPU poll.
    let idle_probe_interval_secs = engine.set_idle_policy(
        config.index.idle_only,
        config.index.idle_probe_interval_secs,
    );
    info!(
        idle_only = config.index.idle_only,
        idle_probe_interval_secs, "idle-only indexing policy seeded"
    );
    // KI-2026-11-08-03: bind the ingest endpoint that belongs to this
    // instance's query endpoint instead of the historical shared constant.
    let ingest_endpoint = ps_engine::indexd_endpoint_or(&config.ipc.endpoint_name);
    let shutdown = Arc::new(ServerShutdown::for_endpoint(&ingest_endpoint));
    info!(
        version = Engine::version(),
        endpoint = %ingest_endpoint,
        data_dir = %config.data.data_dir.display(),
        "personal-indexd starting (ingest process per ADR-EXEC-002)"
    );
    let mut service =
        IndexService::start_with(Arc::clone(&engine), index_service_config(&config.index));
    let shutdown_for_handler = Arc::clone(&shutdown);
    let engine_for_handler = Arc::clone(&engine);
    let result = serve_until(
        &ingest_endpoint,
        move |request, request_id| {
            // The request-id gateway returns the bounded Start→Lexical→Fused
            // burst for StreamSearch (§7A.3/§38D.1) and a single response
            // for every other family; both are cancel-aware (§8.3.1).
            let responses = engine_for_handler.handle_with_request_id(request, request_id);
            for response in &responses {
                if matches!(response, Response::Bye) {
                    info!("shutdown request accepted; draining ingest ipc server");
                    shutdown_for_handler.stop();
                }
            }
            responses
        },
        &shutdown,
    );
    service.stop();
    if let Err(e) = engine.shutdown_indexers() {
        warn!(
            error = %e,
            "indexer teardown finished with errors; state flags stay persisted"
        );
    }
    match result {
        Ok(()) => {
            info!("personal-indexd stopped");
            Ok(())
        }
        Err(e) => anyhow::bail!("ipc server failed: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_service_config_maps_watch_and_timing_policies() {
        let config = IndexConfig {
            watch: WatchPolicy::Poll,
            poll_interval_secs: 7,
            queue_cap: 1234,
            root_workers: 3,
            tick_ms: 90,
            debounce_quiet_ms: 40,
            debounce_max_ms: 300,
            reconcile_cadence_secs: 60,
            l2: true,
            l2_clip: true,
            video_frames: false,
            video_asr_seconds: 11,
            concepts: false,
            priority: "above_normal",
            idle_only: true,
            idle_probe_interval_secs: 600,
        };

        let mapped = index_service_config(&config);
        assert_eq!(mapped.root_workers, 3);
        assert_eq!(
            mapped.watch,
            WatchMode::PollWith(std::time::Duration::from_secs(7))
        );
        assert_eq!(mapped.tick, std::time::Duration::from_millis(90));
        assert_eq!(mapped.queue_cap, 1234);
        assert_eq!(
            mapped.indexer.debounce_quiet,
            std::time::Duration::from_millis(40)
        );
        assert_eq!(
            mapped.indexer.debounce_max,
            std::time::Duration::from_millis(300)
        );
        assert_eq!(
            mapped.indexer.reconcile_cadence,
            std::time::Duration::from_secs(60)
        );
        assert!(mapped.indexer.l2);
        assert!(mapped.indexer.l2_clip);
        assert!(!mapped.indexer.video_frames);
        assert_eq!(mapped.indexer.video_asr_seconds, 11);
        assert!(!mapped.indexer.concepts);
        assert_eq!(config.priority, "above_normal");
    }

    #[test]
    fn watch_policy_mapping_covers_auto_and_slow_modes() {
        let auto = IndexConfig {
            watch: WatchPolicy::Auto,
            poll_interval_secs: 5,
            ..IndexConfig::default()
        };
        assert_eq!(
            index_service_config(&auto).watch,
            WatchMode::JournalWith(std::time::Duration::from_secs(5))
        );

        let journal = IndexConfig {
            watch: WatchPolicy::Journal,
            poll_interval_secs: 5,
            ..IndexConfig::default()
        };
        assert_eq!(
            index_service_config(&journal).watch,
            WatchMode::JournalWith(std::time::Duration::from_secs(5))
        );

        let slow = IndexConfig {
            watch: WatchPolicy::Slow,
            poll_interval_secs: 30,
            ..IndexConfig::default()
        };
        assert_eq!(
            index_service_config(&slow).watch,
            WatchMode::PollSlow(std::time::Duration::from_secs(30))
        );
    }

    #[test]
    fn l2_levers_follow_config_or_exact_env_one() {
        assert!(l2_enabled_with(true, None));
        assert!(l2_enabled_with(false, Some("1".into())));
        assert!(!l2_enabled_with(false, None));
        assert!(!l2_enabled_with(false, Some("0".into())));
        assert!(!l2_enabled_with(false, Some("true".into())));
        // A config opt-in must never defeat an explicit operator kill; the
        // env lever used to be OR-only, so PS_L2=0 could not fail closed.
        assert!(!l2_enabled_with(true, Some("0".into())));
        assert!(l2_enabled_with(true, Some("1".into())));
        assert!(l2_enabled_with(true, Some("true".into())));

        assert!(l2_clip_enabled_with(true, None));
        assert!(l2_clip_enabled_with(false, Some("1".into())));
        assert!(!l2_clip_enabled_with(false, None));
        assert!(!l2_clip_enabled_with(false, Some("0".into())));
        assert!(!l2_clip_enabled_with(true, Some("0".into())));
        assert!(l2_clip_enabled_with(true, Some("1".into())));
    }

    fn tmp_dir(name: &str) -> std::path::PathBuf {
        let run = format!(
            "{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-indexd")
            .join(run);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn engine_config_without_path_uses_default_data_dir() {
        let config = engine_config_from(std::iter::empty::<std::path::PathBuf>()).unwrap();
        assert_eq!(config.data.data_dir, std::path::Path::new("data"));
    }

    #[test]
    fn engine_config_explicit_missing_path_is_fail_closed() {
        let missing = tmp_dir("missing").join("absent.toml");
        let err = engine_config_from(std::iter::once(missing.clone())).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("config file not found"));
        assert!(message.contains(&missing.display().to_string()));
    }

    #[test]
    fn engine_config_existing_empty_file_uses_defaults() {
        let dir = tmp_dir("empty");
        let path = dir.join("empty.toml");
        std::fs::write(&path, "").unwrap();
        let config = engine_config_from(std::iter::once(path)).unwrap();
        assert_eq!(config.data.data_dir, std::path::Path::new("data"));
    }

    #[test]
    fn engine_config_existing_directory_is_not_silently_defaulted() {
        let dir = tmp_dir("directory");
        let err = engine_config_from(std::iter::once(dir)).unwrap_err();
        assert!(err.to_string().contains("load config"));
    }
}
