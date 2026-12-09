use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_ENDPOINT_NAME: &str = "personal-searchd.sock";
pub const MAX_ENDPOINT_NAME_LEN: usize = 200;

/// Historical ingest-plane endpoint (ADR-EXEC-002).
pub const DEFAULT_INDEXD_ENDPOINT: &str = "personal-indexd";
/// Suffix that turns a renamed query endpoint into its ingest endpoint.
pub const INDEXD_ENDPOINT_SUFFIX: &str = "-indexd";

/// Ingest endpoint paired with `query_endpoint`.
///
/// KI-2026-11-08-03: the ingest endpoint used to be a compile-time constant,
/// so two daemons that differed only in `ipc.endpoint_name` still shared one
/// indexd, and the second instance wrote into the first instance's data dir.
/// Deriving the name keeps the historical default
/// (`personal-searchd.sock` -> `personal-indexd`) and gives every renamed
/// instance its own single writer. The result is bounded by
/// [`MAX_ENDPOINT_NAME_LEN`] so a path-backed socket on Unix never exceeds the
/// platform name limit; over-long names are truncated with a stable digest.
#[must_use]
pub fn indexd_endpoint_for(query_endpoint: &str) -> String {
    let trimmed = query_endpoint.trim();
    if trimmed.is_empty() {
        return DEFAULT_INDEXD_ENDPOINT.to_owned();
    }
    let stem = trimmed
        .strip_suffix(".sock")
        .filter(|stem| !stem.is_empty())
        .unwrap_or(trimmed);
    if stem == "personal-searchd" {
        return DEFAULT_INDEXD_ENDPOINT.to_owned();
    }
    if stem.len() + INDEXD_ENDPOINT_SUFFIX.len() <= MAX_ENDPOINT_NAME_LEN {
        return format!("{stem}{INDEXD_ENDPOINT_SUFFIX}");
    }
    let keep = MAX_ENDPOINT_NAME_LEN.saturating_sub(INDEXD_ENDPOINT_SUFFIX.len() + 1 + 8);
    let mut head = String::with_capacity(keep);
    for ch in stem.chars() {
        if head.len() + ch.len_utf8() > keep {
            break;
        }
        head.push(ch);
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(stem, &mut hasher);
    let digest = std::hash::Hasher::finish(&hasher) as u32;
    format!("{head}-{digest:08x}{INDEXD_ENDPOINT_SUFFIX}")
}
/// Ranking bounds keep pathological configs from disabling fusion or
/// admitting every semantic row. `k=60` remains the v1 default.
pub const MIN_RRF_K: f64 = 1.0;
pub const MAX_RRF_K: f64 = 1_000.0;
pub const MIN_VECTOR_MIN_SIMILARITY: f32 = 0.0;
pub const MAX_VECTOR_MIN_SIMILARITY: f32 = 1.0;
pub const MIN_CLIP_MIN_SIMILARITY: f32 = 0.0;
pub const MAX_CLIP_MIN_SIMILARITY: f32 = 1.0;
pub const MIN_FIELD_BOOST: f64 = 0.0;
pub const MAX_FIELD_BOOST: f64 = 100.0;
pub const MIN_FOLD_FETCH_MULTIPLIER: usize = 1;
pub const MAX_FOLD_FETCH_MULTIPLIER: usize = 8;

/// Process scheduling classes `[index].priority` accepts, in ascending
/// urgency. This is the same list `ps_exec::priority` acts on, and that
/// crate carries a test asserting the two lists stay identical: a token
/// must never load here and mean something else at the OS boundary.
pub const PROCESS_PRIORITY_TOKENS: [&str; 4] =
    ["background", "below_normal", "normal", "above_normal"];
/// Ingest-plane default. Indexing has no interactive deadline, and at the
/// OS default its backlog starves the launcher UI thread (measured: 47 ms
/// median posted-work wait on a host that was 75 % idle).
pub const DEFAULT_INDEX_PRIORITY: &str = "below_normal";

/// Index-plane bounds (single source of truth; daemon/CLI map onto these).
pub const MIN_QUEUE_CAP: usize = 64;
pub const MAX_QUEUE_CAP: usize = 1_048_576;
pub const MIN_TICK_MS: u64 = 20;
pub const MAX_TICK_MS: u64 = 5_000;
/// Root-maintenance worker bounds. One root scan runs for minutes on a cold
/// corpus, so the default keeps two lanes alive; the cap matches the engine's
/// `ROOT_WORKERS_MAX` thread budget (AGENTS.md §1: bounded threads).
pub const MIN_ROOT_WORKERS: usize = 1;
pub const MAX_ROOT_WORKERS: usize = 4;
pub const DEFAULT_ROOT_WORKERS: usize = 2;
pub const MIN_POLL_INTERVAL_SECS: u64 = 1;
pub const MAX_POLL_INTERVAL_SECS: u64 = 86_400;
pub const MIN_DEBOUNCE_QUIET_MS: u64 = 50;
pub const MAX_DEBOUNCE_QUIET_MS: u64 = 600_000;
pub const MIN_DEBOUNCE_MAX_MS: u64 = 100;
pub const MAX_DEBOUNCE_MAX_MS: u64 = 3_600_000;
pub const MIN_RECONCILE_CADENCE_SECS: u64 = 60;
pub const MAX_RECONCILE_CADENCE_SECS: u64 = 86_400;
/// Idle-only indexing probe cadence. The floor is a hard 5 minutes: probing
/// system CPU faster competes with the foreground and with indexing itself
/// (KI-2026-11-14-01). The ceiling keeps a latched sample from going stale
/// for more than an hour.
pub const MIN_IDLE_PROBE_INTERVAL_SECS: u64 = 300;
pub const MAX_IDLE_PROBE_INTERVAL_SECS: u64 = 3_600;
pub const DEFAULT_IDLE_PROBE_INTERVAL_SECS: u64 = 300;
/// Host CPU busy fraction at or above which idle-only indexing parks.
pub const IDLE_ONLY_CPU_CEILING: f32 = 0.30;
/// 4B-4 track ASR ceiling (aligns with the engine clamp: 1 h).
pub const MAX_VIDEO_ASR_SECONDS: u64 = 3_600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WatchPolicy {
    /// Platform native watcher (inotify/FSEvents/USJ); falls back to
    /// reconcile-only when the OS budget forbids it.
    #[default]
    Auto,
    /// Local-fast polling with per-scan content hashing (small trees).
    Poll,
    /// Network/slow mounts: stats only, no per-scan hashing; the periodic
    /// reconcile sweep covers second-resolution mtime collisions.
    Slow,
    /// Windows NTFS USN journal (doc §12.1): durable change log polled with
    /// a restartable cursor; falls back to the native watcher (with a forced
    /// reconcile) where no journal exists. Off-Windows this degrades the same
    /// way (journal-unsupported). Default poll interval comes from
    /// `poll_interval_secs`.
    Journal,
}

impl std::fmt::Display for WatchPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WatchPolicy::Auto => f.write_str("auto"),
            WatchPolicy::Poll => f.write_str("poll"),
            WatchPolicy::Slow => f.write_str("slow"),
            WatchPolicy::Journal => f.write_str("journal"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub ipc: IpcConfig,
    pub data: DataConfig,
    pub index: IndexConfig,
    pub search: SearchConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcConfig {
    /// Local socket name: named pipe on Windows, unix socket path on Unix.
    pub endpoint_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataConfig {
    pub data_dir: PathBuf,
}

/// Index-plane policy (authority doc §6/§27: bounded everything).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexConfig {
    /// Watch strategy for every root.
    pub watch: WatchPolicy,
    /// Poll interval for Poll/Slow policies.
    pub poll_interval_secs: u64,
    /// Per-root watcher event-queue bound.
    pub queue_cap: usize,
    /// Fixed root-maintenance worker count (1..=4). One root's cold scan must
    /// not starve every other root behind it.
    pub root_workers: usize,
    /// Index maintenance tick period.
    pub tick_ms: u64,
    /// Per-file quiet window before re-indexing.
    pub debounce_quiet_ms: u64,
    /// Starvation bound for continuously-changing files.
    pub debounce_max_ms: u64,
    /// Periodic full reconcile cadence.
    pub reconcile_cadence_secs: u64,
    /// 3F L2 DeepVision caption plane on/off (ADR-MODEL-005 §70A). The
    /// default run state is L0+L1: L2 stays off unless this flag (or the
    /// `PS_L2` env lever) enables it, and artifacts gate at the engine.
    pub l2: bool,
    /// 3F L2-CLIP image embedding lane on/off (ADR-MODEL-005 §1a elected
    /// M-CLIP). Default off: the lane writes to its own aligned vector
    /// store but the similarity gate needs real-corpus calibration before
    /// running at scale; artifacts + `PS_L2_CLIP` gate at the engine.
    pub l2_clip: bool,
    /// 4B-2 video keyframe lane on/off. Default on — the lane still
    /// requires live models + the dynamic ffmpeg binary to actually run.
    pub video_frames: bool,
    /// 4B-4 video-track ASR head budget (seconds), 0 = route off.
    /// 24-min episodes keep their first 10 minutes by default.
    pub video_asr_seconds: u64,
    /// 70A §5.1 concept document store on/off (ObjectInformation/IDF
    /// ledger in `data_dir/concepts.sqlite`). Passive bookkeeping by
    /// default: the store records photo concept hits; the query-side
    /// boost lever is separately off until calibration.
    pub concepts: bool,
    /// KI-2026-11-14-01 idle-only indexing. `false` (default) runs every
    /// lane while host CPU stays below 90 %; `true` only while below 30 %.
    pub idle_only: bool,
    /// CPU sample cadence for the idle gate, clamped to
    /// `[MIN_IDLE_PROBE_INTERVAL_SECS, MAX_IDLE_PROBE_INTERVAL_SECS]`.
    /// The engine reuses the cached sample between probes.
    pub idle_probe_interval_secs: u64,
    /// Scheduling class for the ingest process; see
    /// [`PROCESS_PRIORITY_TOKENS`]. `parse_index` rejects every other
    /// spelling, so the value is always one of that static table and can
    /// be borrowed rather than owned (keeps `IndexConfig` `Copy`).
    pub priority: &'static str,
}

/// Query ranking policy (authority doc appendix B.2). The defaults are the
/// calibrated v1 constants; queryd passes this profile to the engine.
/// Semantic floors tightened 2026-11-07 after the UAT report that semantic
/// rows were too numerous: BGE 0.45 -> 0.50 -> 0.60, CLIP 0.25 -> 0.30. The
/// engine still applies max(floor, 0.90 * best) on top, so the effective
/// admission interval is `max(floor, 0.90 * top1) ..= 1.0`: a row must clear
/// the absolute floor AND reach 90% of the best similarity for that query.
///
/// Historical BGE-small-zh-v1.5 INT8 cosines (2026-11-07, instruction-prefixed
/// query, document text = `title\nbody`). Kept for reference only; the
/// deployed text encoder is now multilingual-e5-small int8, whose cosines sit
/// on a different scale (see below).
/// - `我要找一本讲打败恶魔的故事` vs
///   `少年冒险记\n主角历经磨难击败了魔王，拯救了村庄。` = 0.5307 — rejected.
/// - `帮我找一张海边日落风景的旅游照片` vs
///   `旅行日记\n旅行时拍下的黄昏海岸风光照` = 0.6303 — admitted.
/// - `我想看海边黄昏的风景照` vs the same document = 0.6295 — admitted.
///
/// 2026-11-21 lowered the floor to 0.55 because single-hanzi queries (`猫`,
/// `狗`) were gated wholesale under BGE-scale cosines. 2026-11-23 restores
/// 0.60 with multilingual-e5-small: e5 passages embed with a `passage:` prefix
/// and queries with `query: `, and its unrelated-pair cosine plateau is lower
/// than BGE-zh's, so a 0.55 floor admits noticeably more noise. Width is
/// still bounded by the tightened 0.90 relative term and the plane's 20-row
/// cap. This value is provisional: re-calibrate from E2E measured cosines
/// before shipping a different encoder again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchConfig {
    /// Reciprocal Rank Fusion rank divisor (doc A.5.2).
    pub rrf_k: f64,
    /// Semantic admission floor for normalized text-embed similarities.
    pub vector_min_similarity: f32,
    /// CLIP admission floor before calibrated image-query gating.
    pub clip_min_similarity: f32,
    /// Object-plane name and path ranking boosts.
    pub object_name_boost: f64,
    pub object_path_boost: f64,
    /// Content-plane name and OCR ranking boosts. Body stays governed by
    /// the concept lever; a static Body boost would double-apply it.
    pub content_name_boost: f64,
    pub content_ocr_boost: f64,
    /// AND-of-terms contiguous phrase boost multiplier (doc A.5.3).
    pub and_terms_phrase_boost: f64,
    /// CJK overlapping-bigram precision bonus (doc A.5.4).
    pub cjk_bigram_bonus: f64,
    /// Fetch-window multiplier used before parent/content folding.
    pub fold_fetch_multiplier: usize,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            rrf_k: 60.0,
            vector_min_similarity: 0.60,
            clip_min_similarity: 0.30,
            object_name_boost: 5.0,
            object_path_boost: 2.0,
            content_name_boost: 1.0,
            content_ocr_boost: 1.0,
            and_terms_phrase_boost: 2.0,
            cjk_bigram_bonus: 0.5,
            fold_fetch_multiplier: 4,
        }
    }
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            watch: WatchPolicy::Auto,
            poll_interval_secs: 600,
            queue_cap: 8_192,
            root_workers: DEFAULT_ROOT_WORKERS,
            tick_ms: 200,
            debounce_quiet_ms: 3_000,
            debounce_max_ms: 30_000,
            reconcile_cadence_secs: 3_600,
            l2: false,
            l2_clip: false,
            // KI-2026-12-09-01: optional analysis lanes are opt-in.  The
            // seed below only fills keys the user never saved, so a fresh
            // install must not start video keyframes, ASR, or the concept
            // ledger on its own.
            video_frames: false,
            video_asr_seconds: 0,
            concepts: false,
            idle_only: false,
            idle_probe_interval_secs: DEFAULT_IDLE_PROBE_INTERVAL_SECS,
            priority: DEFAULT_INDEX_PRIORITY,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ipc: IpcConfig {
                endpoint_name: DEFAULT_ENDPOINT_NAME.to_owned(),
            },
            data: DataConfig {
                data_dir: PathBuf::from("data"),
            },
            index: IndexConfig::default(),
            search: SearchConfig::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("config parse error: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("config validation error: {0}")]
    Validation(String),
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default)]
    ipc: FileIpc,
    #[serde(default)]
    data: FileData,
    #[serde(default)]
    index: FileIndex,
    #[serde(default)]
    search: FileSearch,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIpc {
    endpoint_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileData {
    data_dir: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileIndex {
    watch: Option<String>,
    poll_interval_secs: Option<u64>,
    queue_cap: Option<u64>,
    root_workers: Option<u64>,
    tick_ms: Option<u64>,
    debounce_quiet_ms: Option<u64>,
    debounce_max_ms: Option<u64>,
    reconcile_cadence_secs: Option<u64>,
    /// L2 DeepVision caption plane (ADR-MODEL-005 §70A); artifacts still
    /// gate at the engine (absent → lane off regardless).
    l2: Option<bool>,
    /// 3F L2-CLIP image embedding lane (ADR-MODEL-005 §1a elected
    /// M-CLIP); artifacts still gate at the engine.
    l2_clip: Option<bool>,
    /// 4B-2 keyframe lane (doc §72): video files get bounded keyframe
    /// samples fed through the photo pipeline. Artifacts (ffmpeg) still
    /// gate at the engine.
    video_frames: Option<bool>,
    /// 4B-4 video-track ASR head budget (seconds). 0 disables the route.
    video_asr_seconds: Option<u64>,
    /// 70A §5.1 concept store ledger writes on/off.
    concepts: Option<bool>,
    /// Idle-only indexing gate (KI-2026-11-14-01).
    idle_only: Option<bool>,
    /// Idle gate CPU probe cadence; clamped to 300..=3600 seconds.
    idle_probe_interval_secs: Option<u64>,
    /// Ingest process scheduling class (one of PROCESS_PRIORITY_TOKENS).
    priority: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileSearch {
    rrf_k: Option<f64>,
    vector_min_similarity: Option<f64>,
    clip_min_similarity: Option<f64>,
    object_name_boost: Option<f64>,
    object_path_boost: Option<f64>,
    content_name_boost: Option<f64>,
    content_ocr_boost: Option<f64>,
    and_terms_phrase_boost: Option<f64>,
    cjk_bigram_bonus: Option<f64>,
    fold_fetch_multiplier: Option<u64>,
}

impl Config {
    /// Load config from `file`. A missing/None path yields defaults.
    pub fn load(file: Option<&Path>) -> Result<Self, ConfigError> {
        let Some(file) = file else {
            return Ok(Self::default());
        };
        let raw = match std::fs::read_to_string(file) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        Self::parse(&raw)
    }

    pub fn parse(raw: &str) -> Result<Self, ConfigError> {
        let file: FileConfig = toml::from_str(raw)?;
        let endpoint_name = match file.ipc.endpoint_name {
            None => DEFAULT_ENDPOINT_NAME.to_owned(),
            Some(name) if name.is_empty() => {
                return Err(ConfigError::Validation(
                    "ipc.endpoint_name must not be empty".into(),
                ));
            }
            Some(name) if name.len() > MAX_ENDPOINT_NAME_LEN => {
                return Err(ConfigError::Validation(format!(
                    "ipc.endpoint_name longer than {MAX_ENDPOINT_NAME_LEN} bytes"
                )));
            }
            Some(name) => name,
        };
        let data_dir = match &file.data.data_dir {
            None => PathBuf::from("data"),
            Some(dir) if dir.is_empty() => {
                return Err(ConfigError::Validation(
                    "data.data_dir must not be empty".into(),
                ));
            }
            Some(dir) => PathBuf::from(dir),
        };
        let index = Self::parse_index(file.index)?;
        let search = Self::parse_search(file.search);
        Ok(Self {
            ipc: IpcConfig { endpoint_name },
            data: DataConfig { data_dir },
            index,
            search,
        })
    }

    /// Parse + clamp the [search] section. Like index knobs, invalid values
    /// degrade to bounded defaults instead of preventing daemon startup.
    #[must_use]
    fn parse_search(file: FileSearch) -> SearchConfig {
        let mut cfg = SearchConfig::default();
        if let Some(rrf_k) = file.rrf_k.filter(|value| value.is_finite()) {
            cfg.rrf_k = rrf_k.clamp(MIN_RRF_K, MAX_RRF_K);
        }
        if let Some(similarity) = file.vector_min_similarity.filter(|value| value.is_finite()) {
            cfg.vector_min_similarity =
                (similarity as f32).clamp(MIN_VECTOR_MIN_SIMILARITY, MAX_VECTOR_MIN_SIMILARITY);
        }
        if let Some(similarity) = file.clip_min_similarity.filter(|value| value.is_finite()) {
            cfg.clip_min_similarity =
                (similarity as f32).clamp(MIN_CLIP_MIN_SIMILARITY, MAX_CLIP_MIN_SIMILARITY);
        }
        if let Some(boost) = file.object_name_boost.filter(|value| value.is_finite()) {
            cfg.object_name_boost = boost.clamp(MIN_FIELD_BOOST, MAX_FIELD_BOOST);
        }
        if let Some(boost) = file.object_path_boost.filter(|value| value.is_finite()) {
            cfg.object_path_boost = boost.clamp(MIN_FIELD_BOOST, MAX_FIELD_BOOST);
        }
        if let Some(boost) = file.content_name_boost.filter(|value| value.is_finite()) {
            cfg.content_name_boost = boost.clamp(MIN_FIELD_BOOST, MAX_FIELD_BOOST);
        }
        if let Some(boost) = file.content_ocr_boost.filter(|value| value.is_finite()) {
            cfg.content_ocr_boost = boost.clamp(MIN_FIELD_BOOST, MAX_FIELD_BOOST);
        }
        if let Some(boost) = file
            .and_terms_phrase_boost
            .filter(|value| value.is_finite())
        {
            cfg.and_terms_phrase_boost = boost.clamp(MIN_FIELD_BOOST, MAX_FIELD_BOOST);
        }
        if let Some(boost) = file.cjk_bigram_bonus.filter(|value| value.is_finite()) {
            cfg.cjk_bigram_bonus = boost.clamp(MIN_FIELD_BOOST, MAX_FIELD_BOOST);
        }
        let fold_fetch_multiplier = file
            .fold_fetch_multiplier
            .unwrap_or(cfg.fold_fetch_multiplier as u64)
            .clamp(
                MIN_FOLD_FETCH_MULTIPLIER as u64,
                MAX_FOLD_FETCH_MULTIPLIER as u64,
            );
        cfg.fold_fetch_multiplier =
            usize::try_from(fold_fetch_multiplier).unwrap_or(cfg.fold_fetch_multiplier);
        cfg
    }

    /// Parse + clamp the [index] section. Values outside bounds are clamped
    /// (never rejected): a hot-swap of daily-use configs should degrade to
    /// bounded behavior, not refuse to boot; unknown extremes are config
    /// mistakes, not user data errors. The two enum-valued keys (`watch`,
    /// `priority`) are the exception: clamping a misspelled class to a
    /// neighbouring one would silently change which process yields.
    fn parse_index(file: FileIndex) -> Result<IndexConfig, ConfigError> {
        let mut cfg = IndexConfig::default();
        if let Some(watch) = &file.watch {
            cfg.watch = match watch.as_str() {
                "auto" | "native" => WatchPolicy::Auto,
                "poll" => WatchPolicy::Poll,
                "slow" => WatchPolicy::Slow,
                "journal" | "usn" => WatchPolicy::Journal,
                other => {
                    return Err(ConfigError::Validation(format!(
                        "index.watch must be auto|poll|slow|journal, got '{other}'"
                    )));
                }
            };
        }
        if let Some(priority) = &file.priority {
            cfg.priority = PROCESS_PRIORITY_TOKENS
                .into_iter()
                .find(|token| *token == priority.as_str())
                .ok_or_else(|| {
                    ConfigError::Validation(format!(
                        "index.priority must be one of {}, got '{priority}'",
                        PROCESS_PRIORITY_TOKENS.join("|"),
                    ))
                })?;
        }
        let interval = file
            .poll_interval_secs
            .unwrap_or(cfg.poll_interval_secs)
            .clamp(MIN_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS);
        cfg.poll_interval_secs = interval;
        cfg.queue_cap = usize::try_from(
            file.queue_cap
                .unwrap_or(cfg.queue_cap as u64)
                .clamp(MIN_QUEUE_CAP as u64, MAX_QUEUE_CAP as u64),
        )
        .unwrap_or(cfg.queue_cap);
        cfg.root_workers = usize::try_from(
            file.root_workers
                .unwrap_or(cfg.root_workers as u64)
                .clamp(MIN_ROOT_WORKERS as u64, MAX_ROOT_WORKERS as u64),
        )
        .unwrap_or(cfg.root_workers);
        cfg.tick_ms = file
            .tick_ms
            .unwrap_or(cfg.tick_ms)
            .clamp(MIN_TICK_MS, MAX_TICK_MS);
        cfg.debounce_quiet_ms = file
            .debounce_quiet_ms
            .unwrap_or(cfg.debounce_quiet_ms)
            .clamp(MIN_DEBOUNCE_QUIET_MS, MAX_DEBOUNCE_QUIET_MS);
        let slack_floor = cfg.debounce_quiet_ms.max(MIN_DEBOUNCE_MAX_MS);
        // Starvation bound: raise to at least the quiet window (an over-
        // clamped default would turn every quiet lapse into a max-trigger);
        // never force it *down* to quiet — the default 30 s stays 30 s.
        cfg.debounce_max_ms = file
            .debounce_max_ms
            .unwrap_or(cfg.debounce_max_ms)
            .clamp(slack_floor, MAX_DEBOUNCE_MAX_MS.max(slack_floor));
        cfg.reconcile_cadence_secs = file
            .reconcile_cadence_secs
            .unwrap_or(cfg.reconcile_cadence_secs)
            .clamp(MIN_RECONCILE_CADENCE_SECS, MAX_RECONCILE_CADENCE_SECS);
        cfg.l2 = file.l2.unwrap_or(cfg.l2);
        cfg.l2_clip = file.l2_clip.unwrap_or(cfg.l2_clip);
        cfg.video_frames = file.video_frames.unwrap_or(cfg.video_frames);
        cfg.video_asr_seconds = file
            .video_asr_seconds
            .unwrap_or(cfg.video_asr_seconds)
            .clamp(0, MAX_VIDEO_ASR_SECONDS);
        cfg.concepts = file.concepts.unwrap_or(cfg.concepts);
        cfg.idle_only = file.idle_only.unwrap_or(cfg.idle_only);
        cfg.idle_probe_interval_secs = file
            .idle_probe_interval_secs
            .unwrap_or(cfg.idle_probe_interval_secs)
            .clamp(MIN_IDLE_PROBE_INTERVAL_SECS, MAX_IDLE_PROBE_INTERVAL_SECS);
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Config {
        Config::default()
    }

    #[test]
    fn load_none_yields_defaults() {
        assert_eq!(Config::load(None).unwrap(), defaults());
    }

    #[test]
    fn load_missing_file_yields_defaults() {
        let path = Path::new("_nonexistent-config.toml");
        assert_eq!(Config::load(Some(path)).unwrap(), defaults());
    }

    #[test]
    fn watch_policy_display_round_trips_through_the_parser() {
        // `Display` feeds the persisted config and the status line; every arm
        // must round-trip through the slugs `parse_index` accepts.
        for (policy, token) in [
            (WatchPolicy::Auto, "auto"),
            (WatchPolicy::Poll, "poll"),
            (WatchPolicy::Slow, "slow"),
            (WatchPolicy::Journal, "journal"),
        ] {
            assert_eq!(policy.to_string(), token);
            let parsed =
                Config::parse(&format!("[index]\nwatch = \"{token}\"\n")).expect("token accepted");
            assert_eq!(parsed.index.watch, policy);
        }
    }

    #[test]
    fn parse_defaults_when_empty() {
        assert_eq!(Config::parse("").unwrap(), defaults());
    }

    #[test]
    fn parse_overrides() {
        let cfg = Config::parse("[ipc]\nendpoint_name = \"foo\"\n[data]\ndata_dir = \"D:/idx\"\n")
            .unwrap();
        assert_eq!(cfg.ipc.endpoint_name, "foo");
        assert_eq!(cfg.data.data_dir, PathBuf::from("D:/idx"));
    }

    #[test]
    fn parse_search_defaults_and_overrides() {
        assert_eq!(defaults().search, SearchConfig::default());
        let cfg = Config::parse(
            "[search]\nrrf_k = 20\nvector_min_similarity = 0.6\n\
             clip_min_similarity = 0.2\n\
             object_name_boost = 8\nobject_path_boost = 3\n\
             content_name_boost = 2\ncontent_ocr_boost = 1\n\
             and_terms_phrase_boost = 3\ncjk_bigram_bonus = 0.75\n\
             fold_fetch_multiplier = 6\n",
        )
        .unwrap();
        assert_eq!(
            cfg.search,
            SearchConfig {
                rrf_k: 20.0,
                vector_min_similarity: 0.6,
                clip_min_similarity: 0.2,
                object_name_boost: 8.0,
                object_path_boost: 3.0,
                content_name_boost: 2.0,
                content_ocr_boost: 1.0,
                and_terms_phrase_boost: 3.0,
                cjk_bigram_bonus: 0.75,
                fold_fetch_multiplier: 6,
            }
        );
    }

    #[test]
    fn parse_search_clamps_invalid_extremes() {
        let below = Config::parse(
            "[search]\nrrf_k = 0\nvector_min_similarity = -1\n\
             clip_min_similarity = -1\n\
             object_name_boost = -1\nobject_path_boost = -1\n\
             content_name_boost = -1\ncontent_ocr_boost = -1\n\
             and_terms_phrase_boost = -1\ncjk_bigram_bonus = -1\n\
             fold_fetch_multiplier = 0\n",
        )
        .unwrap();
        assert_eq!(below.search.rrf_k, MIN_RRF_K);
        assert_eq!(
            below.search.vector_min_similarity,
            MIN_VECTOR_MIN_SIMILARITY
        );
        assert_eq!(below.search.clip_min_similarity, MIN_CLIP_MIN_SIMILARITY);
        assert_eq!(below.search.object_name_boost, MIN_FIELD_BOOST);
        assert_eq!(below.search.object_path_boost, MIN_FIELD_BOOST);
        assert_eq!(below.search.content_name_boost, MIN_FIELD_BOOST);
        assert_eq!(below.search.content_ocr_boost, MIN_FIELD_BOOST);
        assert_eq!(below.search.and_terms_phrase_boost, MIN_FIELD_BOOST);
        assert_eq!(below.search.cjk_bigram_bonus, MIN_FIELD_BOOST);
        assert_eq!(
            below.search.fold_fetch_multiplier,
            MIN_FOLD_FETCH_MULTIPLIER
        );
        let above = Config::parse(
            "[search]\nrrf_k = 1001\nvector_min_similarity = 2\n\
             clip_min_similarity = 2\n\
             object_name_boost = 101\nobject_path_boost = 101\n\
             content_name_boost = 101\ncontent_ocr_boost = 101\n\
             and_terms_phrase_boost = 101\ncjk_bigram_bonus = 101\n\
             fold_fetch_multiplier = 9\n",
        )
        .unwrap();
        assert_eq!(above.search.rrf_k, MAX_RRF_K);
        assert_eq!(
            above.search.vector_min_similarity,
            MAX_VECTOR_MIN_SIMILARITY
        );
        assert_eq!(above.search.clip_min_similarity, MAX_CLIP_MIN_SIMILARITY);
        assert_eq!(above.search.object_name_boost, MAX_FIELD_BOOST);
        assert_eq!(above.search.object_path_boost, MAX_FIELD_BOOST);
        assert_eq!(above.search.content_name_boost, MAX_FIELD_BOOST);
        assert_eq!(above.search.content_ocr_boost, MAX_FIELD_BOOST);
        assert_eq!(above.search.and_terms_phrase_boost, MAX_FIELD_BOOST);
        assert_eq!(above.search.cjk_bigram_bonus, MAX_FIELD_BOOST);
        assert_eq!(
            above.search.fold_fetch_multiplier,
            MAX_FOLD_FETCH_MULTIPLIER
        );
    }

    #[test]
    fn parse_search_replaces_non_finite_values_with_defaults() {
        let cfg = Config::parse(
            "[search]\nrrf_k = nan\nvector_min_similarity = nan\n\
             clip_min_similarity = nan\n\
             object_name_boost = nan\nobject_path_boost = nan\n\
             content_name_boost = nan\ncontent_ocr_boost = nan\n\
             and_terms_phrase_boost = nan\ncjk_bigram_bonus = nan\n",
        )
        .unwrap();
        assert_eq!(cfg.search, SearchConfig::default());
    }

    #[test]
    fn parse_l2_flag_absent_defaults_off() {
        let cfg = Config::parse("[data]\ndata_dir = \"D:/idx\"\n").unwrap();
        assert!(!cfg.index.l2);
    }

    #[test]
    fn parse_l2_flag_true_and_false() {
        let cfg = Config::parse("[index]\nl2 = true\n").unwrap();
        assert!(cfg.index.l2);
        let cfg = Config::parse("[index]\nl2 = false\n").unwrap();
        assert!(!cfg.index.l2);
    }

    #[test]
    fn parse_video_frames_flag_defaults_off_and_on() {
        assert!(!defaults().index.video_frames, "video frames default off");
        let cfg = Config::parse("[index]\nvideo_frames = false\n").unwrap();
        assert!(!cfg.index.video_frames);
        let cfg = Config::parse("[index]\nvideo_frames = true\n").unwrap();
        assert!(cfg.index.video_frames);
    }

    #[test]
    fn parse_concepts_flag_defaults_off_and_on() {
        assert!(!defaults().index.concepts, "concept store default off");
        let cfg = Config::parse("[index]\nconcepts = false\n").unwrap();
        assert!(!cfg.index.concepts);
        let cfg = Config::parse("[index]\nconcepts = true\n").unwrap();
        assert!(cfg.index.concepts);
    }

    #[test]
    fn parse_video_asr_seconds_defaults_caps_and_off() {
        assert_eq!(defaults().index.video_asr_seconds, 0);
        let cfg = Config::parse("[index]\nvideo_asr_seconds = 30\n").unwrap();
        assert_eq!(cfg.index.video_asr_seconds, 30);
        let cfg = Config::parse("[index]\nvideo_asr_seconds = 0\n").unwrap();
        assert_eq!(cfg.index.video_asr_seconds, 0, "0 disables the route");
        let cfg = Config::parse("[index]\nvideo_asr_seconds = 999_999\n").unwrap();
        assert_eq!(
            cfg.index.video_asr_seconds, 3_600,
            "config above ceiling clamps down"
        );
    }

    #[test]
    fn parse_empty_endpoint_rejected() {
        assert!(matches!(
            Config::parse("[ipc]\nendpoint_name = \"\"\n"),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn parse_too_long_endpoint_rejected() {
        let name = "x".repeat(MAX_ENDPOINT_NAME_LEN + 1);
        let raw = format!("[ipc]\nendpoint_name = \"{name}\"\n");
        assert!(matches!(
            Config::parse(&raw),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn parse_max_length_endpoint_accepted() {
        let name = "x".repeat(MAX_ENDPOINT_NAME_LEN);
        let raw = format!("[ipc]\nendpoint_name = \"{name}\"\n");
        assert_eq!(Config::parse(&raw).unwrap().ipc.endpoint_name, name);
    }

    #[test]
    fn parse_empty_data_dir_rejected() {
        assert!(matches!(
            Config::parse("[data]\ndata_dir = \"\"\n"),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn parse_invalid_toml_rejected() {
        assert!(matches!(
            Config::parse("not [valid toml"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn parse_unknown_field_rejected() {
        assert!(matches!(
            Config::parse("[ipc]\nbogus = 1\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn parse_min_and_max_endpoint_boundary() {
        let one = "[ipc]\nendpoint_name = \"a\"\n";
        assert_eq!(Config::parse(one).unwrap().ipc.endpoint_name, "a");
    }

    #[test]
    fn index_defaults_match_policy() {
        let cfg = Config::parse("").unwrap().index;
        let default = IndexConfig::default();
        assert_eq!(cfg, default);
    }

    #[test]
    fn index_overrides_and_watch_mapping() {
        let raw = concat!(
            "[index]\n",
            "watch = \"slow\"\n",
            "poll_interval_secs = 300\n",
            "queue_cap = 65536\n",
            "tick_ms = 100\n",
            "debounce_quiet_ms = 1000\n",
            "debounce_max_ms = 5000\n",
            "reconcile_cadence_secs = 7200\n",
        );
        let cfg = Config::parse(raw).unwrap().index;
        assert_eq!(cfg.watch, WatchPolicy::Slow);
        assert_eq!(cfg.poll_interval_secs, 300);
        assert_eq!(cfg.queue_cap, 65_536);
        assert_eq!(cfg.tick_ms, 100);
        assert_eq!(cfg.debounce_quiet_ms, 1_000);
        assert_eq!(cfg.debounce_max_ms, 5_000);
        assert_eq!(cfg.reconcile_cadence_secs, 7_200);
    }

    #[test]
    fn index_priority_accepts_the_whole_vocabulary() {
        for token in PROCESS_PRIORITY_TOKENS {
            let raw = format!("[index]\npriority = \"{token}\"\n");
            assert_eq!(Config::parse(&raw).unwrap().index.priority, token);
        }
    }

    #[test]
    fn index_priority_defaults_below_normal() {
        assert_eq!(IndexConfig::default().priority, DEFAULT_INDEX_PRIORITY);
        assert_eq!(DEFAULT_INDEX_PRIORITY, "below_normal");
    }

    #[test]
    fn index_priority_rejects_a_class_outside_the_vocabulary() {
        for token in ["", "high", "below-normal", "Background", "realtime"] {
            let raw = format!("[index]\npriority = \"{token}\"\n");
            assert!(
                matches!(Config::parse(&raw), Err(ConfigError::Validation(_))),
                "{token:?} must be rejected"
            );
        }
    }

    #[test]
    fn index_invalid_watch_rejected() {
        assert!(matches!(
            Config::parse("[index]\nwatch = \"x\"\n"),
            Err(ConfigError::Validation(_))
        ));
    }

    #[test]
    fn index_journal_watch_accepted() {
        for raw in [
            "[index]\nwatch = \"journal\"\n",
            "[index]\nwatch = \"usn\"\n",
        ] {
            let cfg = Config::parse(raw).unwrap().index;
            assert_eq!(cfg.watch, WatchPolicy::Journal);
            assert_eq!(cfg.watch.to_string(), "journal");
        }
    }

    #[test]
    fn index_out_of_range_values_clamped() {
        let raw = concat!(
            "[index]\n",
            "poll_interval_secs = 999999999\n", // above max → max
            "queue_cap = 1\n",                  // below min → min
            "root_workers = 0\n",               // below min → min
            "tick_ms = 0\n",                    // below min → min
            "reconcile_cadence_secs = 1\n",     // below min → min
        );
        let cfg = Config::parse(raw).unwrap().index;
        assert_eq!(cfg.poll_interval_secs, MAX_POLL_INTERVAL_SECS);
        assert_eq!(cfg.queue_cap, MIN_QUEUE_CAP);
        assert_eq!(cfg.root_workers, MIN_ROOT_WORKERS);
        assert_eq!(cfg.tick_ms, MIN_TICK_MS);
        assert_eq!(cfg.reconcile_cadence_secs, MIN_RECONCILE_CADENCE_SECS);
    }

    #[test]
    fn index_root_workers_default_and_upper_clamp() {
        assert_eq!(
            Config::parse("").unwrap().index.root_workers,
            DEFAULT_ROOT_WORKERS
        );
        let cfg = Config::parse("[index]\nroot_workers = 999\n")
            .unwrap()
            .index;
        assert_eq!(cfg.root_workers, MAX_ROOT_WORKERS);
        let cfg = Config::parse("[index]\nroot_workers = 1\n").unwrap().index;
        assert_eq!(cfg.root_workers, 1);
    }

    #[test]
    fn index_debounce_max_below_quiet_is_raised() {
        let raw = "[index]\ndebounce_quiet_ms = 6000\ndebounce_max_ms = 500\n";
        let cfg = Config::parse(raw).unwrap().index;
        assert_eq!(cfg.debounce_max_ms, 6_000);
    }

    #[test]
    fn index_debounce_default_survives_quiet_tweak() {
        // default 30 s must not be clamped down to a small quiet window
        let cfg = Config::parse("[index]\ndebounce_quiet_ms = 200\n")
            .unwrap()
            .index;
        assert_eq!(cfg.debounce_quiet_ms, 200);
        assert_eq!(cfg.debounce_max_ms, 30_000);
    }

    #[test]
    fn index_unknown_field_rejected() {
        assert!(matches!(
            Config::parse("[index]\nbogus = 1\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn index_idle_only_defaults_off_and_probe_defaults_to_floor() {
        let cfg = IndexConfig::default();
        assert!(!cfg.idle_only);
        assert_eq!(cfg.idle_probe_interval_secs, 300);
        assert_eq!(cfg.idle_probe_interval_secs, MIN_IDLE_PROBE_INTERVAL_SECS);
        assert_eq!(
            cfg.idle_probe_interval_secs,
            DEFAULT_IDLE_PROBE_INTERVAL_SECS
        );
    }

    #[test]
    fn index_idle_only_round_trips_and_rejects_unknown_fields() {
        let raw = "[index]\nidle_only = true\nidle_probe_interval_secs = 600\n";
        let first = Config::parse(raw).unwrap();
        assert!(first.index.idle_only);
        assert_eq!(first.index.idle_probe_interval_secs, 600);
        // Persistence round-trip: re-parsing the same persisted text yields
        // the same in-memory value (no hidden normalization drift).
        let second = Config::parse(raw).unwrap();
        assert_eq!(first.index, second.index);
        assert!(matches!(
            Config::parse("[index]\nidle_onlyy = true\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn index_idle_probe_interval_boundary_and_out_of_range_clamped() {
        for (raw, want) in [
            (299_u64, MIN_IDLE_PROBE_INTERVAL_SECS),
            (300, 300),
            (301, 301),
            (3_600, 3_600),
            (3_601, MAX_IDLE_PROBE_INTERVAL_SECS),
        ] {
            let text = format!("[index]\nidle_probe_interval_secs = {raw}\n");
            let cfg = Config::parse(&text).unwrap().index;
            assert_eq!(cfg.idle_probe_interval_secs, want, "input {raw}");
        }
    }

    #[test]
    fn indexd_endpoint_keeps_historical_default() {
        assert_eq!(
            indexd_endpoint_for("personal-searchd.sock"),
            DEFAULT_INDEXD_ENDPOINT
        );
        assert_eq!(
            indexd_endpoint_for(" personal-searchd.sock "),
            DEFAULT_INDEXD_ENDPOINT
        );
        assert_eq!(indexd_endpoint_for(""), DEFAULT_INDEXD_ENDPOINT);
        assert_eq!(indexd_endpoint_for("   "), DEFAULT_INDEXD_ENDPOINT);
        assert_eq!(indexd_endpoint_for(".sock"), ".sock-indexd");
    }

    #[test]
    fn indexd_endpoint_derives_from_renamed_query_endpoint() {
        assert_eq!(
            indexd_endpoint_for("personal-searchd-dedupe"),
            "personal-searchd-dedupe-indexd"
        );
        assert_eq!(
            indexd_endpoint_for("personal-searchd-dedupe.sock"),
            "personal-searchd-dedupe-indexd"
        );
        assert_eq!(indexd_endpoint_for("uat-A"), "uat-A-indexd");
    }

    #[test]
    fn indexd_endpoint_is_stable_and_distinct_per_name() {
        let a = indexd_endpoint_for("personal-searchd-a");
        let b = indexd_endpoint_for("personal-searchd-b");
        assert_eq!(a, indexd_endpoint_for("personal-searchd-a"));
        assert_ne!(a, b);
        assert_ne!(a, DEFAULT_INDEXD_ENDPOINT);
        assert_ne!(b, DEFAULT_INDEXD_ENDPOINT);
    }

    #[test]
    fn indexd_endpoint_bounded_for_max_length_names() {
        let long = "x".repeat(MAX_ENDPOINT_NAME_LEN);
        let derived = indexd_endpoint_for(&long);
        assert!(
            derived.len() <= MAX_ENDPOINT_NAME_LEN,
            "len {}",
            derived.len()
        );
        assert!(derived.ends_with(INDEXD_ENDPOINT_SUFFIX));
        assert_eq!(derived, indexd_endpoint_for(&long));

        let other = format!("{}{}", "x".repeat(MAX_ENDPOINT_NAME_LEN - 1), "y");
        assert_ne!(derived, indexd_endpoint_for(&other));

        let unicode = "目录".repeat(MAX_ENDPOINT_NAME_LEN);
        let derived = indexd_endpoint_for(&unicode);
        assert!(derived.len() <= MAX_ENDPOINT_NAME_LEN);
        assert!(derived.ends_with(INDEXD_ENDPOINT_SUFFIX));
    }

    #[test]
    fn indexd_endpoint_boundary_lengths() {
        let fits = "y".repeat(MAX_ENDPOINT_NAME_LEN - INDEXD_ENDPOINT_SUFFIX.len());
        let derived = indexd_endpoint_for(&fits);
        assert_eq!(derived.len(), MAX_ENDPOINT_NAME_LEN);
        assert_eq!(derived, format!("{fits}{INDEXD_ENDPOINT_SUFFIX}"));

        let over = "y".repeat(MAX_ENDPOINT_NAME_LEN - INDEXD_ENDPOINT_SUFFIX.len() + 1);
        let derived = indexd_endpoint_for(&over);
        assert!(derived.len() <= MAX_ENDPOINT_NAME_LEN);
        assert!(derived.ends_with(INDEXD_ENDPOINT_SUFFIX));
    }
    #[test]
    fn index_idle_only_absent_keeps_default_and_explicit_false() {
        assert!(
            !Config::parse("[index]\ntick_ms = 100\n")
                .unwrap()
                .index
                .idle_only
        );
        assert!(
            !Config::parse("[index]\nidle_only = false\n")
                .unwrap()
                .index
                .idle_only
        );
    }
}
