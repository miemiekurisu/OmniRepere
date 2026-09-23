use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_ENDPOINT_NAME: &str = "personal-searchd.sock";
pub const MAX_ENDPOINT_NAME_LEN: usize = 200;

/// Index-plane bounds (single source of truth; daemon/CLI map onto these).
pub const MIN_QUEUE_CAP: usize = 64;
pub const MAX_QUEUE_CAP: usize = 1_048_576;
pub const MIN_TICK_MS: u64 = 20;
pub const MAX_TICK_MS: u64 = 5_000;
pub const MIN_POLL_INTERVAL_SECS: u64 = 1;
pub const MAX_POLL_INTERVAL_SECS: u64 = 86_400;
pub const MIN_DEBOUNCE_QUIET_MS: u64 = 50;
pub const MAX_DEBOUNCE_QUIET_MS: u64 = 600_000;
pub const MIN_DEBOUNCE_MAX_MS: u64 = 100;
pub const MAX_DEBOUNCE_MAX_MS: u64 = 3_600_000;
pub const MIN_RECONCILE_CADENCE_SECS: u64 = 60;
pub const MAX_RECONCILE_CADENCE_SECS: u64 = 86_400;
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub ipc: IpcConfig,
    pub data: DataConfig,
    pub index: IndexConfig,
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
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            watch: WatchPolicy::Auto,
            poll_interval_secs: 600,
            queue_cap: 8_192,
            tick_ms: 200,
            debounce_quiet_ms: 3_000,
            debounce_max_ms: 30_000,
            reconcile_cadence_secs: 3_600,
            l2: false,
            l2_clip: false,
            video_frames: true,
            video_asr_seconds: 600,
            concepts: true,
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
        Ok(Self {
            ipc: IpcConfig { endpoint_name },
            data: DataConfig { data_dir },
            index,
        })
    }

    /// Parse + clamp the [index] section. Values outside bounds are clamped
    /// (never rejected): a hot-swap of daily-use configs should degrade to
    /// bounded behavior, not refuse to boot; unknown extremes are config
    /// mistakes, not user data errors.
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
    fn parse_video_frames_flag_defaults_on_and_off() {
        assert!(defaults().index.video_frames, "video frames default on");
        let cfg = Config::parse("[index]\nvideo_frames = false\n").unwrap();
        assert!(!cfg.index.video_frames);
        let cfg = Config::parse("[index]\nvideo_frames = true\n").unwrap();
        assert!(cfg.index.video_frames);
    }

    #[test]
    fn parse_concepts_flag_defaults_on_and_off() {
        assert!(defaults().index.concepts, "concept store default on");
        let cfg = Config::parse("[index]\nconcepts = false\n").unwrap();
        assert!(!cfg.index.concepts);
        let cfg = Config::parse("[index]\nconcepts = true\n").unwrap();
        assert!(cfg.index.concepts);
    }

    #[test]
    fn parse_video_asr_seconds_defaults_caps_and_off() {
        assert_eq!(defaults().index.video_asr_seconds, 600);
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
            "tick_ms = 0\n",                    // below min → min
            "reconcile_cadence_secs = 1\n",     // below min → min
        );
        let cfg = Config::parse(raw).unwrap().index;
        assert_eq!(cfg.poll_interval_secs, MAX_POLL_INTERVAL_SECS);
        assert_eq!(cfg.queue_cap, MIN_QUEUE_CAP);
        assert_eq!(cfg.tick_ms, MIN_TICK_MS);
        assert_eq!(cfg.reconcile_cadence_secs, MIN_RECONCILE_CADENCE_SECS);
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
}
