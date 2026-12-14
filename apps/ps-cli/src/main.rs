use anyhow::{Context, bail};
use clap::{Parser, Subcommand};

use ps_engine::Engine;
use ps_ipc::{Request, Response};

/// Hex or decimal object id (`0x…`, `#…`, or decimal), matching the
/// `#hex` ids the search output prints.
#[derive(Copy, Clone, Debug)]
struct ObjectKey(u64);

#[derive(Debug)]
struct ObjectKeyParse(String);

impl std::fmt::Display for ObjectKeyParse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for ObjectKeyParse {}

impl std::str::FromStr for ObjectKey {
    type Err = ObjectKeyParse;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text).map_err(ObjectKeyParse)
    }
}

impl ObjectKey {
    fn parse(text: &str) -> Result<Self, String> {
        let trimmed = text.trim();
        let hex_digits = trimmed
            .trim_start_matches("0x")
            .trim_start_matches("0X")
            .trim_start_matches('#');
        if hex_digits.len() != trimmed.len() {
            u64::from_str_radix(hex_digits, 16)
                .map(Self)
                .map_err(|e| format!("invalid object id {text:?}: {e}"))
        } else {
            trimmed
                .parse::<u64>()
                .map(Self)
                .map_err(|e| format!("invalid object id {text:?}: {e}"))
        }
    }

    fn value(&self) -> u64 {
        self.0
    }
}

#[derive(Parser)]
#[command(name = "ps", about = "Personal Search CLI", version)]
struct Cli {
    /// Config file path; defaults are used when absent.
    config: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check daemon liveness.
    Ping,
    /// Show daemon status.
    Status,
    /// Ask the daemon to shut down gracefully.
    Stop,
    /// Lexical Top-K search (files + business notes).
    Search {
        query: Vec<String>,
        /// Restrict to one file extension (repeat for OR).
        #[arg(long = "ext", value_name = "EXT")]
        extensions: Vec<String>,
        /// Indexed-source-root restriction, files only (repeat for OR).
        #[arg(long = "root-id", value_name = "ID")]
        root_ids: Vec<u64>,
        /// Object-kind restriction (file/note/bookmark/...; repeat for OR).
        #[arg(long = "kind", value_name = "KIND")]
        kinds: Vec<String>,
        /// Inclusive mtime window start (epoch milliseconds).
        #[arg(long = "mtime-start", value_name = "MS")]
        mtime_start: Option<i64>,
        /// Inclusive mtime window end (epoch milliseconds).
        #[arg(long = "mtime-end", value_name = "MS")]
        mtime_end: Option<i64>,
        /// Inclusive size window start (bytes).
        #[arg(long = "size-min", value_name = "BYTES")]
        size_min: Option<u64>,
        /// Inclusive size window end (bytes).
        #[arg(long = "size-max", value_name = "BYTES")]
        size_max: Option<u64>,
        /// Number of results to fetch.
        #[arg(long, default_value_t = 20)]
        top_k: usize,
    },
    /// Scan a directory tree into the ObjectIndex.
    Index { root: String },
    /// Add a business note (title body…).
    Note {
        title: String,
        #[arg(
            allow_hyphen_values = true,
            num_args = 0..,
            trailing_var_arg = true
        )]
        body: Option<Vec<String>>,
    },
    /// Manage business collections through the search projector.
    Collection {
        #[command(subcommand)]
        action: CollectionAction,
    },
    /// Manage schedule entries through the search projector.
    Schedule {
        #[command(subcommand)]
        action: ScheduleAction,
    },
    /// Manage searchable settings through the search projector.
    Setting {
        #[command(subcommand)]
        action: SettingAction,
    },
    /// Manage indexed source roots.
    Roots {
        #[command(subcommand)]
        action: RootsAction,
    },
    /// Report per-root incremental index status (files, reconcile flags,
    /// watcher liveness, doc counts, pending queue).
    IndexStatus,
    /// Report model lane availability (text-embed/OCR/PicoDet/CLIP/VLM/ASR).
    Models,
    /// Force a full rescan of every root (drops cached per-file state so
    /// the whole extraction pipeline re-runs; test/diag lever).
    Reindex,
    /// List confirmed duplicate files of one indexed object (full BLAKE3
    /// under the hash cap, else the oversized head/tail sample identity).
    ///
    /// root_id: 0 is the object-only form: the daemon resolves the owning
    /// live root, because the search wire carries no root id.
    Duplicates {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// Report the heavy-lane state of one indexed object (KI-2026-11-01-08).
    ///
    /// `analysis=unknown` means the object carries neither a pending row nor
    /// a durable completion marker: it may have been analysed before the v23
    /// markers existed, so it must not be read as "never analysed".
    Object { root_id: u64, object_id: ObjectKey },
    /// Re-extract one already-indexed object in place (PR-5.0).
    ///
    /// The request is queued durably and drained by the background maintenance
    /// lane; it never blocks search or ingest. Repeating it while pending is
    /// idempotent; repeating a finished one re-arms it.
    Reanalyze { root_id: u64, object_id: ObjectKey },
    /// Read-only re-analysis snapshot for one object (KI-2026-11-18-01).
    ///
    /// Same reply as the reanalyze command, but this path never queues and
    /// never re-arms a row, so polling "did my request finish?" costs one
    /// state read and no extraction work.
    ReanalyzeStatus { root_id: u64, object_id: ObjectKey },
    /// Enumerate durable parse-failure rows of one root (KI-DOC-OBS-1).
    ///
    /// Read-only: one root prefix, at most limit rows per page, ordered by
    /// object id. cursor is the last object id a previous page printed, so a
    /// caller walks the plane page by page without materialising it.
    ParseFailures {
        root_id: u64,
        /// Last object id already delivered; omit to start at the prefix.
        #[arg(long)]
        cursor: Option<u64>,
        /// Page size clamp (1..=256); defaults to the protocol maximum.
        #[arg(long, default_value_t = ps_ipc::PARSE_FAIL_PAGE_MAX)]
        limit: u32,
    },
    /// List near-duplicate texts of one indexed object (SimHash 64-bit;
    /// hamming distance as the score column).
    SimilarTo {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// List visually similar photos of one indexed object (pHash 64-bit;
    /// pair distance as the score column).
    PhotoSimilar {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// List all visually-similar photo pairs of one root plane
    /// (pHash 64-bit, distance ascending; each pair prints its distance as `d=`).
    PhotoDupes {
        root_id: u64,
        /// Pair cap; defaults to a modest 200.
        top_k: Option<usize>,
    },
    /// List videos sharing scene-keyframe pHashes with one indexed object
    /// (best keyframe-pair hamming distance as the score column).
    VideoSimilar {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// Render a bounded photo preview from the ingest preview cache.
    Preview { path: String },
    /// Time one bounded document text preview for an already-indexed path
    /// (PR-2 acceptance probe: `preview_text_p95` plus the wall time a caller
    /// waits between a search row and real text).
    ///
    /// The path is resolved to its indexed `SearchHit` first so the identity
    /// guard (`object_id`/`size`/`mtime`) is exactly the one the GUI forwards;
    /// the path itself is never treated as an authority.
    DocPreview {
        /// Indexed file path, as printed by `search`.
        path: String,
        /// Text budget in bytes (`1..=MAX_PREVIEW_CHARS`); defaults to the
        /// protocol maximum.
        #[arg(long, default_value_t = ps_ipc::MAX_PREVIEW_CHARS)]
        max_chars: usize,
        /// Where the caller believes the hit lives: `none`, `page:N`,
        /// `slide:N`, or `section:TEXT`.
        #[arg(long, default_value = "none")]
        locator: String,
        /// Timed rounds (1..=10000); defaults to 1 single probe.
        #[arg(long, default_value_t = 1)]
        rounds: usize,
        /// Untimed warmup rounds (0..=10000); defaults to 0.
        #[arg(long, default_value_t = 0)]
        warmup: usize,
        /// Cross-process cancel probe: send `CancelDocumentPreview` for this
        /// exact preview id after N ms (1..=5000). Requires `--rounds 1` and
        /// no warmup. The daemon logs the real cancel -> worker-release
        /// latency, which is the number the UAT record must quote.
        #[arg(long)]
        cancel_after_ms: Option<u64>,
    },
    /// Search photo identity metadata by capture time and/or GPS radius.
    Photos {
        root_id: u64,
        #[arg(long)]
        after_ms: Option<i64>,
        #[arg(long)]
        before_ms: Option<i64>,
        /// GPS centre as `lat_e7,lon_e7` integers.
        #[arg(long)]
        gps: Option<String>,
        /// GPS radius in metres; required with `--gps`.
        #[arg(long)]
        radius_m: Option<u32>,
        /// Inclusive sharpness band start (L0 0..=100, 0 = unknown).
        #[arg(long)]
        sharpness_min: Option<u8>,
        /// Inclusive sharpness band end.
        #[arg(long)]
        sharpness_max: Option<u8>,
        /// Inclusive exposure band start (luma 0..=255, 0 = unknown).
        #[arg(long)]
        exposure_min: Option<u8>,
        /// Inclusive exposure band end.
        #[arg(long)]
        exposure_max: Option<u8>,
        /// Top-k; defaults to 50.
        top_k: Option<usize>,
    },
    /// Run a bounded query-latency benchmark through the daemon path.
    Benchmark {
        query: String,
        /// Timed rounds (1..=10000); defaults to 20.
        #[arg(long)]
        rounds: Option<usize>,
        /// Untimed warmup rounds (0..=10000); defaults to 3.
        #[arg(long)]
        warmup: Option<usize>,
        /// Top-k per timed search; defaults to 20.
        #[arg(long, default_value_t = 20)]
        top_k: usize,
    },
    /// Report daemon protocol, indexing backlog, watcher, and ACL health.
    Doctor,
    /// Write a consistent business snapshot (VACUUM INTO) to PATH.
    Backup { path: String },
    /// Replace the live business DB with a snapshot; search projections
    /// are rebuilt. Defaults to not deleting the source snapshot.
    Restore { path: String },
    /// List protocol capabilities the running daemon advertises.
    Capabilities,
    /// Cancel a still-running search issued under frame request-id ID
    /// (§8.3.1). Use the id printed by the search it was sent on.
    Cancel { request_id: u64 },
    /// Expand a folded duplicate search row using the ContentIdentity token
    /// printed as `group=<64-hex>`. The full group is still row-bounded.
    Group {
        token: String,
        /// Row cap; defaults to the group-row member cap (64).
        top_k: Option<usize>,
    },
    /// One page of a paged search (§7A.2). `--cursor` starts deeper;
    /// the reply's `next_cursor` feeds the next call.
    Page {
        query: Vec<String>,
        /// Hard extension filter, repeatable (OR semantics).
        #[arg(long = "ext", value_name = "EXT")]
        extensions: Vec<String>,
        /// Page size (1..=10000); defaults to 20.
        #[arg(long, default_value_t = 20)]
        top_k: usize,
        /// Zero-based offset into the current ranking; defaults to 0.
        #[arg(long, default_value_t = 0)]
        cursor: u64,
    },
    /// Streamed search (§7A.3): prints the fusion-free lexical batch first,
    /// then the fused batch once the semantic lanes fold in. Same ranking
    /// contract as `search`, but the first useful rows land earlier.
    Stream {
        query: Vec<String>,
        /// Total rows requested across the batches.
        #[arg(long, default_value_t = 20)]
        top_k: usize,
    },
    /// Directory-level view of a query (Batch 4C-v1): which folders hold
    /// the strongest evidence. Rows are ordered by the best hit inside
    /// each directory, so the answer to "where is it" comes before "what
    /// is the file".
    Hierarchy {
        query: Vec<String>,
        /// Directory row cap (1..=10000); defaults to 10.
        #[arg(long, default_value_t = 10)]
        top_k: usize,
    },
    /// Invalidate all scratch/index planes and reconcile from scratch.
    Pause,
    /// Resume background indexing after a pause.
    Resume,
    /// Show or change the shared analysis-lane policy (VLM captions, CLIP
    /// vectors, video frames/ASR, and concept-store writes). With no flags it
    /// prints the live policy; each flag changes only that lane.
    Lanes {
        /// VLM caption lane (`on`/`off`).
        #[arg(long, value_name = "on|off", value_parser = parse_on_off)]
        l2: Option<bool>,
        /// CLIP image-vector lane (`on`/`off`).
        #[arg(long, value_name = "on|off", value_parser = parse_on_off)]
        clip: Option<bool>,
        /// Video keyframe lane (`on`/`off`).
        #[arg(long, value_name = "on|off", value_parser = parse_on_off)]
        frames: Option<bool>,
        /// Video ASR budget in seconds; 0 disables it.
        #[arg(long = "asr-seconds", value_name = "SECONDS")]
        asr_seconds: Option<u64>,
        /// Concept-store lane (`on`/`off`).
        #[arg(long, value_name = "on|off", value_parser = parse_on_off)]
        concepts: Option<bool>,
    },
}

#[derive(Subcommand)]
enum CollectionAction {
    Add {
        title: String,
        #[arg(
            allow_hyphen_values = true,
            num_args = 0..,
            trailing_var_arg = true
        )]
        description: Option<Vec<String>>,
    },
    Delete {
        id: i64,
    },
}

#[derive(Subcommand)]
enum ScheduleAction {
    Add {
        title: String,
        starts_at_ms: i64,
        #[arg(long)]
        ends_at_ms: Option<i64>,
        #[arg(
            allow_hyphen_values = true,
            num_args = 0..,
            trailing_var_arg = true
        )]
        note: Option<Vec<String>>,
    },
    Delete {
        id: i64,
    },
}

#[derive(Subcommand)]
enum SettingAction {
    Set { key: String, value: String },
    Delete { key: String },
}

#[derive(Subcommand)]
enum RootsAction {
    /// Register a recursive source root for background indexing.
    Add {
        root: String,
        /// Optional human label; defaults to the last path component.
        label: Option<String>,
    },
    /// List registered roots with their reconciliation state.
    List,
    /// Unregister a root and purge every indexed artifact of it.
    Remove { id: i64 },
    /// Enable (true) or disable (false) an existing root.
    Set { id: i64, enabled: bool },
}

fn endpoint_from_cli(config_path: Option<&str>) -> anyhow::Result<String> {
    let path = config_path.map(std::path::PathBuf::from);
    let config = ps_config::Config::load(path.as_deref()).context("load config")?;
    Ok(config.ipc.endpoint_name)
}

fn run(cli: Cli) -> anyhow::Result<String> {
    let endpoint = endpoint_from_cli(cli.config.as_deref())?;
    let mut conn = ps_ipc::Connection::connect(&endpoint)
        .with_context(|| format!("connect to daemon at '{endpoint}'"))?;
    match cli.command {
        Command::Ping => match conn
            .request(Request::Ping {
                client_version: Engine::version().to_owned(),
            })
            .context("ping request")?
        {
            Response::Pong {
                server_version,
                protocol_major,
                protocol_minor,
            } => Ok(format!(
                "pong server={server_version} protocol={protocol_major}.{protocol_minor}"
            )),
            _ => bail!("unexpected response to ping"),
        },
        Command::Status => match conn.request(Request::Status)? {
            Response::Status {
                server_version,
                uptime_ms,
            } => Ok(format!(
                "status server={server_version} uptime_ms={uptime_ms}"
            )),
            _ => bail!("unexpected response to status"),
        },
        Command::Stop => match conn.request(Request::Shutdown)? {
            Response::Bye => {
                // KI-2026-11-22-01: a Bye only means the daemon *accepted*
                // the shutdown; the three processes may still be draining.
                // Close our connection and wait (bounded) until the endpoint
                // stops accepting connections, so `ps stop` cannot report
                // success while the daemons are still alive.
                drop(conn);
                wait_for_daemon_exit(
                    || daemon_accepting(&endpoint),
                    std::thread::sleep,
                    STOP_TIMEOUT,
                    STOP_POLL,
                )
                .map_err(|e| anyhow::anyhow!(e))?;
                Ok("daemon stopped".into())
            }
            _ => bail!("unexpected response to stop"),
        },
        Command::Search {
            query,
            extensions,
            root_ids,
            kinds,
            mtime_start,
            mtime_end,
            size_min,
            size_max,
            top_k,
        } => {
            let joined = query.join(" ");
            if joined.is_empty() {
                bail!("empty query");
            }
            let mut filters: Vec<ps_ipc::SearchFilter> = extensions
                .iter()
                .map(|ext| ps_ipc::SearchFilter::Extension(ext.to_ascii_lowercase()))
                .collect();
            filters.extend(root_ids.iter().map(|id| ps_ipc::SearchFilter::RootId(*id)));
            filters.extend(
                kinds
                    .iter()
                    .map(|kind| ps_ipc::SearchFilter::Kind(kind.clone())),
            );
            if let Some(ms) = mtime_start {
                filters.push(ps_ipc::SearchFilter::MTimeStart(ms));
            }
            if let Some(ms) = mtime_end {
                filters.push(ps_ipc::SearchFilter::MTimeEnd(ms));
            }
            if let Some(bytes) = size_min {
                filters.push(ps_ipc::SearchFilter::SizeMin(bytes));
            }
            if let Some(bytes) = size_max {
                filters.push(ps_ipc::SearchFilter::SizeMax(bytes));
            }
            let request = if filters.is_empty() {
                Request::Search {
                    query: joined,
                    top_k,
                }
            } else {
                Request::SearchFiltered {
                    query: joined,
                    top_k,
                    filters,
                }
            };
            match conn.request(request)? {
                Response::SearchFound {
                    generation,
                    hits,
                    evidence,
                } => {
                    let mut out = format!("generation={generation} n={}\n", hits.len());
                    for (hit, evidence) in hits.into_iter().zip(evidence) {
                        let duplicate_suffix = format_duplicate_suffix(&hit);
                        out.push_str(&format!(
                            "[{}] #{:x} {:>8.4} {}{}\n      {}\n",
                            hit.kind,
                            hit.object_id,
                            hit.score,
                            hit.name.replace('\n', " "),
                            duplicate_suffix,
                            hit.path.replace('\n', " "),
                        ));
                        out.push_str(&format_evidence_line(evidence));
                    }
                    Ok(out)
                }
                Response::Error { message } => bail!("search rejected: {message}"),
                _ => bail!("unexpected response to search"),
            }
        }
        Command::Page {
            query,
            extensions,
            top_k,
            cursor,
        } => {
            let joined = query.join(" ");
            if joined.is_empty() {
                bail!("empty query");
            }
            let request = Request::SearchPage {
                query: joined,
                top_k,
                filters: extensions
                    .into_iter()
                    .map(|ext| ps_ipc::SearchFilter::Extension(ext.to_ascii_lowercase()))
                    .collect(),
                cursor,
            };
            match conn.request(request)? {
                Response::SearchPageFound {
                    generation,
                    hits,
                    next_cursor,
                    evidence,
                    total,
                } => {
                    let mut out = format!(
                        "generation={generation} n={} total={total} next_cursor={}\n",
                        hits.len(),
                        next_cursor
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "-".into())
                    );
                    for (hit, evidence) in hits.into_iter().zip(evidence) {
                        let duplicate_suffix = format_duplicate_suffix(&hit);
                        out.push_str(&format!(
                            "[{}] #{:x} {:>8.4} {}{}\n      {}\n",
                            hit.kind,
                            hit.object_id,
                            hit.score,
                            hit.name.replace('\n', " "),
                            duplicate_suffix,
                            hit.path.replace('\n', " "),
                        ));
                        out.push_str(&format_evidence_line(evidence));
                    }
                    Ok(out)
                }
                Response::Error { message } => bail!("page rejected: {message}"),
                _ => bail!("unexpected response to page"),
            }
        }
        Command::Hierarchy { query, top_k } => {
            let joined = query.join(" ");
            if joined.is_empty() {
                bail!("empty query");
            }
            match conn.request(Request::HierarchyDirs {
                query: joined,
                top_k,
            })? {
                Response::HierarchyDirList {
                    generation,
                    query: echoed,
                    dirs,
                } => Ok(format_hierarchy_dirs(generation, &echoed, &dirs)),
                Response::Error { message } => bail!("hierarchy rejected: {message}"),
                _ => bail!("unexpected response to hierarchy"),
            }
        }
        Command::Stream { query, top_k } => {
            let joined = query.join(" ");
            if joined.is_empty() {
                bail!("empty query");
            }
            let batches = conn.request_stream(Request::StreamSearch {
                query: joined,
                top_k,
            })?;
            let mut out = String::new();
            for batch in batches {
                match batch {
                    Response::StreamBatch {
                        seq,
                        phase,
                        generation,
                        hits,
                        evidence,
                    } => {
                        out.push_str(&format!(
                            "phase {phase:?} seq={seq} generation={generation} n={}\n",
                            hits.len()
                        ));
                        for (hit, evidence) in hits.into_iter().zip(evidence) {
                            let duplicate_suffix = format_duplicate_suffix(&hit);
                            out.push_str(&format!(
                                "[{}] #{:x} {:>8.4} {}{}\n      {}\n",
                                hit.kind,
                                hit.object_id,
                                hit.score,
                                hit.name.replace('\n', " "),
                                duplicate_suffix,
                                hit.path.replace('\n', " "),
                            ));
                            out.push_str(&format_evidence_line(evidence));
                        }
                    }
                    Response::Error { message } => bail!("stream rejected: {message}"),
                    _ => bail!("unexpected response in stream"),
                }
            }
            Ok(out)
        }
        Command::Index { root } => match conn.request(Request::ScanRoot { root: root.clone() })? {
            Response::ScanDone { files, root } => Ok(format!("indexed {files} files under {root}")),
            Response::Error { message } => bail!("scan rejected: {message}"),
            _ => bail!("unexpected response to index"),
        },
        Command::Note { title, body } => {
            match conn.request(Request::PutNote {
                title,
                body: body.map(|parts| parts.join(" ")).unwrap_or_default(),
            })? {
                Response::NoteStored { id } => Ok(format!("note #{id} stored")),
                Response::Error { message } => bail!("note rejected: {message}"),
                _ => bail!("unexpected response to note"),
            }
        }
        Command::Collection { action } => match action {
            CollectionAction::Add { title, description } => {
                let response = conn.request(Request::PutCollection {
                    title,
                    description: description.map(|parts| parts.join(" ")).unwrap_or_default(),
                })?;
                ack_text(response, "collection add")
            }
            CollectionAction::Delete { id } => ack_text(
                conn.request(Request::DeleteCollection { id })?,
                "collection delete",
            ),
        },
        Command::Schedule { action } => match action {
            ScheduleAction::Add {
                title,
                starts_at_ms,
                ends_at_ms,
                note,
            } => {
                let response = conn.request(Request::PutSchedule {
                    title,
                    starts_at_ms,
                    ends_at_ms,
                    note: note.map(|parts| parts.join(" ")).unwrap_or_default(),
                })?;
                ack_text(response, "schedule add")
            }
            ScheduleAction::Delete { id } => ack_text(
                conn.request(Request::DeleteSchedule { id })?,
                "schedule delete",
            ),
        },
        Command::Setting { action } => match action {
            SettingAction::Set { key, value } => ack_text(
                conn.request(Request::PutSetting { key, value })?,
                "setting set",
            ),
            SettingAction::Delete { key } => ack_text(
                conn.request(Request::DeleteSetting { key })?,
                "setting delete",
            ),
        },
        Command::Roots { action } => match action {
            RootsAction::Add { root, label } => {
                let label = label.unwrap_or_else(|| {
                    std::path::Path::new(&root)
                        .file_name()
                        .map_or_else(|| root.clone(), |n| n.to_string_lossy().into_owned())
                });
                match conn.request(Request::AddRoot {
                    root: root.clone(),
                    label,
                })? {
                    Response::Ack { message } => Ok(message),
                    Response::Error { message } => bail!("add-root rejected: {message}"),
                    _ => bail!("unexpected response to add-root"),
                }
            }
            RootsAction::List => match conn.request(Request::ListRoots)? {
                Response::RootList { roots } => Ok(format_roots(&roots)),
                _ => bail!("unexpected response to list-roots"),
            },
            RootsAction::Remove { id } => match conn.request(Request::RemoveRoot { id })? {
                Response::Ack { message } => Ok(message),
                Response::Error { message } => bail!("remove-root rejected: {message}"),
                _ => bail!("unexpected response to remove-root"),
            },
            RootsAction::Set { id, enabled } => {
                match conn.request(Request::SetRoot { id, enabled })? {
                    Response::Ack { message } => Ok(message),
                    Response::Error { message } => bail!("set-root rejected: {message}"),
                    _ => bail!("unexpected response to set-root"),
                }
            }
        },
        Command::IndexStatus => match conn.request(Request::IndexStatus)? {
            Response::IndexInfo { status } => Ok(format_index_status(&status)),
            _ => bail!("unexpected response to index-status"),
        },
        Command::Models => match conn.request(Request::ModelStatus)? {
            Response::ModelStatus { status } => Ok(format_model_status(&status)),
            Response::Error { message } => bail!("model-status rejected: {message}"),
            _ => bail!("unexpected response to model-status"),
        },
        Command::Reindex => match conn.request(Request::IndexControl {
            action: ps_ipc::IndexAction::RescanAll,
        })? {
            Response::Ack { message } => Ok(message),
            Response::Error { message } => bail!("reindex rejected: {message}"),
            _ => bail!("unexpected response to reindex"),
        },
        Command::Duplicates {
            root_id,
            object_id,
            top_k,
        } => match conn.request(Request::Duplicates {
            root_id,
            object_id: object_id.value(),
            top_k: top_k.unwrap_or(100),
        })? {
            Response::DuplicateList { hits, .. } => Ok(format_duplicates(&hits, "duplicates")),
            Response::Error { message } => bail!("duplicates rejected: {message}"),
            _ => bail!("unexpected response to duplicates"),
        },
        Command::Object { root_id, object_id } => match conn.request(Request::ObjectStatus {
            root_id,
            object_id: object_id.value(),
        })? {
            Response::ObjectStatus { status } => Ok(format_object_status(&status)),
            Response::Error { message } => bail!("object-status rejected: {message}"),
            _ => bail!("unexpected response to object-status"),
        },
        Command::Reanalyze { root_id, object_id } => {
            match conn.request(Request::ReanalyzeObject {
                root_id,
                object_id: object_id.value(),
            })? {
                Response::ReanalyzeStatus { status } => Ok(format_reanalyze_status(&status)),
                Response::Error { message } => bail!("reanalyze rejected: {message}"),
                _ => bail!("unexpected response to reanalyze"),
            }
        }
        Command::ReanalyzeStatus { root_id, object_id } => {
            match conn.request(Request::ReanalyzeStatusQuery {
                root_id,
                object_id: object_id.value(),
            })? {
                Response::ReanalyzeStatus { status } => Ok(format_reanalyze_status(&status)),
                Response::Error { message } => bail!("reanalyze-status rejected: {message}"),
                _ => bail!("unexpected response to reanalyze-status"),
            }
        }
        Command::ParseFailures {
            root_id,
            cursor,
            limit,
        } => match conn.request(Request::ParseFailures {
            root_id,
            cursor,
            limit,
        })? {
            Response::ParseFailureList {
                generation,
                rows,
                next_cursor,
            } => Ok(format_parse_failures(generation, &rows, next_cursor)),
            Response::Error { message } => bail!("parse-failures rejected: {message}"),
            _ => bail!("unexpected response to parse-failures"),
        },
        Command::SimilarTo {
            root_id,
            object_id,
            top_k,
        } => match conn.request(Request::SimilarTo {
            root_id,
            object_id: object_id.value(),
            top_k: top_k.unwrap_or(100),
        })? {
            Response::SimilarList { hits, .. } => Ok(format_similar(&hits, "similar")),
            Response::Error { message } => bail!("similar-to rejected: {message}"),
            _ => bail!("unexpected response to similar-to"),
        },
        Command::PhotoSimilar {
            root_id,
            object_id,
            top_k,
        } => match conn.request(Request::PhotoSimilar {
            root_id,
            object_id: object_id.value(),
            top_k: top_k.unwrap_or(100),
        })? {
            Response::PhotoSimilarList { hits, .. } => Ok(format_similar(&hits, "photo-similar")),
            Response::Error { message } => bail!("photo-similar rejected: {message}"),
            _ => bail!("unexpected response to photo-similar"),
        },
        Command::PhotoDupes { root_id, top_k } => {
            match conn.request(Request::PhotoDupes {
                root_id,
                top_k: top_k.unwrap_or(200),
            })? {
                Response::PhotoDupesList { hits, .. } => Ok(format_photo_dupes(&hits)),
                Response::Error { message } => bail!("photo-dupes rejected: {message}"),
                _ => bail!("unexpected response to photo-dupes"),
            }
        }
        Command::VideoSimilar {
            root_id,
            object_id,
            top_k,
        } => match conn.request(Request::VideoSimilar {
            root_id,
            object_id: object_id.value(),
            top_k: top_k.unwrap_or(100),
        })? {
            Response::VideoSimilarList { hits, .. } => Ok(format_similar(&hits, "video-similar")),
            Response::Error { message } => bail!("video-similar rejected: {message}"),
            _ => bail!("unexpected response to video-similar"),
        },
        Command::Preview { path } => match conn.request(Request::PhotoPreview { path })? {
            Response::PreviewPath { path } => Ok(format!("preview: {path}")),
            Response::Error { message } => bail!("preview rejected: {message}"),
            _ => bail!("unexpected response to preview"),
        },
        Command::DocPreview {
            path,
            max_chars,
            locator,
            rounds,
            warmup,
            cancel_after_ms,
        } => {
            let locator = parse_preview_locator(&locator)?;
            if max_chars == 0 || max_chars > ps_ipc::MAX_PREVIEW_CHARS {
                bail!(
                    "doc-preview max_chars must be 1..={}",
                    ps_ipc::MAX_PREVIEW_CHARS
                );
            }
            validate_benchmark_requests("doc-preview rounds", rounds)?;
            validate_benchmark_requests("doc-preview warmup", warmup)?;
            if rounds == 0 {
                bail!("doc-preview rounds must be at least 1");
            }
            let target = resolve_preview_hit(&mut conn, &path)?;
            if let Some(cancel_after_ms) = cancel_after_ms {
                if rounds != 1 || warmup != 0 {
                    bail!("--cancel-after-ms is a single-shot probe: use --rounds 1 --warmup 0");
                }
                if !(1..=5_000).contains(&cancel_after_ms) {
                    bail!("--cancel-after-ms must be 1..=5000");
                }
                return run_doc_preview_cancel_probe(
                    cli.config.as_deref(),
                    &path,
                    &target,
                    &locator,
                    max_chars,
                    cancel_after_ms,
                );
            }
            for _ in 0..warmup {
                run_doc_preview_round(&mut conn, &target, &locator, max_chars)?;
            }
            let mut samples = Vec::with_capacity(rounds);
            let mut last = None;
            for _ in 0..rounds {
                let (elapsed, content) =
                    run_doc_preview_round(&mut conn, &target, &locator, max_chars)?;
                samples.push(elapsed);
                last = Some(content);
            }
            let Some(content) = last else {
                bail!("doc-preview produced no sample");
            };
            Ok(format_doc_preview(&path, &target.hit, &samples, &content))
        }
        Command::Photos {
            root_id,
            after_ms,
            before_ms,
            gps,
            radius_m,
            sharpness_min,
            sharpness_max,
            exposure_min,
            exposure_max,
            top_k,
        } => {
            let (gps_lat_e7, gps_lon_e7) = parse_gps_e7(gps.as_deref())?;
            match conn.request(Request::PhotoMetadataSearch {
                root_id,
                capture_start_ms: after_ms,
                capture_end_ms: before_ms,
                gps_lat_e7,
                gps_lon_e7,
                radius_m,
                sharpness_min,
                sharpness_max,
                exposure_min,
                exposure_max,
                top_k: top_k.unwrap_or(50),
            })? {
                Response::PhotoMetadataList { hits, .. } => Ok(format_photo_metadata(&hits)),
                Response::Error { message } => bail!("photo metadata search rejected: {message}"),
                _ => bail!("unexpected response to photo metadata search"),
            }
        }
        Command::Benchmark {
            query,
            rounds,
            warmup,
            top_k,
        } => {
            if query.is_empty() {
                bail!("empty query");
            }
            let rounds = rounds.unwrap_or(BENCHMARK_DEFAULT_ROUNDS);
            let warmup = warmup.unwrap_or(BENCHMARK_DEFAULT_WARMUP);
            validate_benchmark_requests("benchmark rounds", rounds)?;
            validate_benchmark_requests("benchmark warmup", warmup)?;
            if rounds == 0 {
                bail!("benchmark rounds must be at least 1");
            }
            if top_k == 0 || top_k > ps_ipc::MAX_TOP_K {
                bail!("benchmark top_k must be 1..={}", ps_ipc::MAX_TOP_K);
            }
            for _ in 0..warmup {
                run_benchmark_round(&mut conn, &query, top_k)?;
            }
            let mut samples = Vec::with_capacity(rounds);
            let mut generation = 0;
            let mut last_hits = 0;
            for _ in 0..rounds {
                let (elapsed, response_generation, response_hits) =
                    run_benchmark_round(&mut conn, &query, top_k)?;
                samples.push(elapsed);
                generation = response_generation;
                last_hits = response_hits;
            }
            Ok(format_benchmark(
                sanitize_cli_text(&query),
                &samples,
                generation,
                last_hits,
            ))
        }
        Command::Doctor => {
            let ping = conn.request(Request::Ping {
                client_version: Engine::version().to_owned(),
            })?;
            let ping_text = match ping {
                Response::Pong {
                    server_version,
                    protocol_major,
                    protocol_minor,
                } => format!(
                    "daemon ok server={server_version} protocol={protocol_major}.{protocol_minor}"
                ),
                Response::Error { message } => bail!("doctor ping rejected: {message}"),
                _ => bail!("unexpected response to doctor ping"),
            };
            let status_text = match conn.request(Request::Status)? {
                Response::Status {
                    server_version,
                    uptime_ms,
                } => format!("status server={server_version} uptime_ms={uptime_ms}"),
                Response::Error { message } => bail!("doctor status rejected: {message}"),
                _ => bail!("unexpected response to doctor status"),
            };
            let roots_text = match conn.request(Request::ListRoots)? {
                Response::RootList { roots } => format_roots(&roots),
                Response::Error { message } => bail!("doctor roots rejected: {message}"),
                _ => bail!("unexpected response to doctor roots"),
            };
            let index_status = match conn.request(Request::IndexStatus)? {
                Response::IndexInfo { status } => status,
                Response::Error { message } => bail!("doctor index status rejected: {message}"),
                _ => bail!("unexpected response to doctor index status"),
            };
            let problems = doctor_problems(&index_status);
            let summary = if problems.is_empty() {
                "doctor ok".to_owned()
            } else {
                format!("doctor warn {}", problems.join(","))
            };
            let index_text = format_index_status(&index_status);
            Ok(format!(
                "{summary}\n{ping_text}\n{status_text}\n{roots_text}{index_text}"
            ))
        }
        Command::Backup { path } => {
            ack_text(conn.request(Request::BackupBusiness { path })?, "backup")
        }
        Command::Restore { path } => {
            ack_text(conn.request(Request::RestoreBusiness { path })?, "restore")
        }
        Command::Capabilities => match conn.request(Request::Capabilities)? {
            Response::CapabilitiesList { capabilities } => {
                Ok(format!("capabilities: {}\n", capabilities.join(", ")))
            }
            _ => bail!("unexpected response to capabilities"),
        },
        Command::Cancel { request_id } => ack_text(
            conn.request(Request::CancelSearch { request_id })?,
            "cancel",
        ),
        Command::Group { token, top_k } => {
            let token = parse_group_token(&token)?;
            match conn.request(Request::ContentGroup {
                token,
                top_k: top_k.unwrap_or(64),
            })? {
                Response::ContentGroupList { hits, .. } => {
                    Ok(format_duplicates(&hits, "content-group"))
                }
                Response::Error { message } => bail!("content group rejected: {message}"),
                _ => bail!("unexpected response to content group"),
            }
        }
        Command::Pause => match conn.request(Request::IndexControl {
            action: ps_ipc::IndexAction::Pause,
        })? {
            Response::Ack { message } => Ok(message),
            Response::Error { message } => bail!("pause rejected: {message}"),
            _ => bail!("unexpected response to pause"),
        },
        Command::Resume => match conn.request(Request::IndexControl {
            action: ps_ipc::IndexAction::Resume,
        })? {
            Response::Ack { message } => Ok(message),
            Response::Error { message } => bail!("resume rejected: {message}"),
            _ => bail!("unexpected response to resume"),
        },
        Command::Lanes {
            l2,
            clip,
            frames,
            asr_seconds,
            concepts,
        } => {
            let current = current_index_status(&mut conn)?;
            if l2.is_none()
                && clip.is_none()
                && frames.is_none()
                && asr_seconds.is_none()
                && concepts.is_none()
            {
                return Ok(format_analysis_lanes(&current));
            }
            let (l2, l2_clip, video_frames, video_asr_seconds, concepts) =
                merge_analysis_lanes(&current, l2, clip, frames, asr_seconds, concepts)?;
            match conn.request(Request::IndexControl {
                action: ps_ipc::IndexAction::SetAnalysisLanes {
                    l2,
                    l2_clip,
                    video_frames,
                    video_asr_seconds,
                    concepts,
                },
            })? {
                Response::Ack { message } => {
                    let updated = current_index_status(&mut conn)?;
                    Ok(format!("{message}\n{}", format_analysis_lanes(&updated)))
                }
                Response::Error { message } => bail!("lanes rejected: {message}"),
                _ => bail!("unexpected response to lanes"),
            }
        }
    }
}

fn ack_text(response: Response, command: &str) -> anyhow::Result<String> {
    match response {
        Response::Ack { message } => Ok(message),
        Response::Error { message } => bail!("{command} rejected: {message}"),
        _ => bail!("unexpected response to {command}"),
    }
}

/// Upper bound for `ps stop` to observe the daemon endpoints going away.
const STOP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(40);
/// Delay between liveness probes while waiting for shutdown.
const STOP_POLL: std::time::Duration = std::time::Duration::from_millis(100);
/// Per-probe connect deadline; keeps a wedged listener from parking us.
const STOP_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

/// True while something still accepts connections at `endpoint`.
fn daemon_accepting(endpoint: &str) -> bool {
    ps_ipc::connect_within(endpoint, STOP_PROBE_TIMEOUT).is_ok()
}

/// Polls `alive` until it reports the daemon gone or `timeout` elapses.
///
/// `alive` returns `true` while the endpoint still answers. `sleep` is the
/// wait between probes (injectable so tests stay instant).
fn wait_for_daemon_exit<F, S>(
    mut alive: F,
    mut sleep: S,
    timeout: std::time::Duration,
    poll: std::time::Duration,
) -> Result<(), String>
where
    F: FnMut() -> bool,
    S: FnMut(std::time::Duration),
{
    let started = std::time::Instant::now();
    loop {
        if !alive() {
            return Ok(());
        }
        if started.elapsed() >= timeout {
            return Err(format!(
                "daemon still accepting connections after {} s; stop timed out",
                timeout.as_secs()
            ));
        }
        sleep(poll);
    }
}

fn format_roots(roots: &[ps_ipc::RootInfo]) -> String {
    let mut out = format!("roots n={}\n", roots.len());
    for root in roots {
        out.push_str(&format!(
            "#{} enabled={} path={} label={}\n",
            root.id,
            if root.enabled { "yes" } else { "no" },
            root.path,
            root.label
        ));
    }
    out
}

fn doctor_problems(status: &ps_ipc::IndexStatus) -> Vec<&'static str> {
    let mut problems = Vec::new();
    if status.paused {
        problems.push("paused");
    }
    if status.pending_changes > 0 {
        problems.push("pending");
    }
    if status.heavy_pending > 0 {
        problems.push("heavy-pending");
    }
    if status.heavy_pending_saturated {
        problems.push("heavy-pending-saturated");
    }
    if status.heavy_pending > 0 && !status.heavy_enabled {
        problems.push("heavy-disabled-backlog");
    }
    if status.sample_backfill_pending_roots > 0 {
        problems.push("sample-backfill");
    }
    if status.heavy_backfill_pending_roots > 0 {
        problems.push("heavy-backfill");
    }
    if status.parse_failures > 0 {
        problems.push("parse-failures");
    }
    if status.parse_failures_saturated {
        problems.push("parse-failures-saturated");
    }
    if status.roots.iter().any(|root| root.needs_reconcile) {
        problems.push("reconcile");
    }
    if status.roots.iter().any(|root| !root.watcher_alive) {
        problems.push("watcher-down");
    }
    if status
        .roots
        .iter()
        .any(|root| root.permission_denied_skipped > 0)
    {
        problems.push("permission-denied");
    }
    if status.roots.iter().any(|root| root.offline) {
        problems.push("offline");
    }
    problems
}

fn format_index_status(status: &ps_ipc::IndexStatus) -> String {
    // KI-2026-11-08-01: `total == 0` means the daemon has no attached root
    // runtime (or predates v36), so "0 of 0" must not read as complete.
    let sample_backfill = if status.sample_backfill_roots_total == 0 {
        "unknown".to_owned()
    } else if status.sample_backfill_pending_roots == 0 {
        "done".to_owned()
    } else {
        format!(
            "pending {}/{}",
            status.sample_backfill_pending_roots, status.sample_backfill_roots_total
        )
    };
    // Same three-state contract for the heavy-lane sweep.
    let heavy_backfill = if status.heavy_backfill_roots_total == 0 {
        "unknown".to_owned()
    } else if status.heavy_backfill_pending_roots == 0 {
        "done".to_owned()
    } else {
        format!(
            "pending {}/{}",
            status.heavy_backfill_pending_roots, status.heavy_backfill_roots_total
        )
    };
    let mut out = format!(
        "index paused={} object_docs={} content_docs={} pending={} heavy={} heavy_in_flight={} heavy_saturated={} heavy_done={} heavy_done_saturated={} heavy_enabled={} census_settled={} parse_failures={} parse_failures_saturated={} extract_errors_session={} heavy_dropped_oldest={} sample_backfill={} heavy_backfill={}\n",
        status.paused,
        status.object_docs,
        status.content_docs,
        status.pending_changes,
        status.heavy_pending,
        status.heavy_in_flight,
        status.heavy_pending_saturated,
        status.heavy_done,
        status.heavy_done_saturated,
        status.heavy_enabled,
        status.census_settled,
        status.parse_failures,
        status.parse_failures_saturated,
        status.extract_errors_session,
        status.heavy_dropped_oldest,
        sample_backfill,
        heavy_backfill,
    );
    out.push_str(&format!(
        "generations object={} content={}\n",
        status.object_generation, status.content_generation
    ));
    // Plain sums over the root list: nested roots are counted once per
    // root here, so this is a debug total, not the deduped GUI figure.
    let skipped_total: u64 = status.roots.iter().map(|r| r.skipped_files).sum();
    // `expected_files == 0` means the root has not published a complete census
    // yet (unknown, truncated, denied, deferred, or not attached). Summing such
    // roots as zero produced the KI-2026-11-02-16 "files=0 / expected=0" lie
    // while a scan was demonstrably still running, so surface it as unsettled
    // instead of a clean denominator.
    let unknown_roots = status
        .roots
        .iter()
        .filter(|root| root.expected_files == 0 && !root.offline)
        .count();
    if unknown_roots == 0 {
        let expected_total: u64 = status.roots.iter().map(|r| r.expected_files).sum();
        out.push_str(&format!(
            "scan expected_total={} skipped_total={} (roots may nest)\n",
            expected_total, skipped_total
        ));
    } else {
        out.push_str(&format!(
            "scan expected_total=unsettled unknown_roots={} skipped_total={} (roots may nest)\n",
            unknown_roots, skipped_total
        ));
    }
    let total_denied: u64 = status
        .roots
        .iter()
        .map(|root| root.permission_denied_skipped)
        .sum();
    for root in &status.roots {
        out.push_str(&format!(
            "#{} \u{21bb}{} \u{1F916}{} files={} expected={} skipped={} denied={} hashes={}c/{}r/{}s/{}f offline={} path={}\n",
            root.id,
            if root.needs_reconcile { "yes" } else { "no" },
            if root.watcher_alive { "up" } else { "--" },
            root.indexed_files,
            if root.expected_files == 0 && !root.offline {
                "unknown".to_string()
            } else {
                root.expected_files.to_string()
            },
            root.skipped_files,
            root.permission_denied_skipped,
            root.hash_computes,
            root.hash_reuses,
            root.hash_samples,
            root.hash_failures,
            if root.offline { "yes" } else { "no" },
            root.path
        ));
    }
    if total_denied > 0 {
        out.push_str(&format!(
            "permission: {total_denied} entries skipped (session total).\n\
             \u{26D4} {fix_hint}\n",
            fix_hint = permission_fix_hint()
        ));
    }
    out
}

/// `on`/`off` is friendlier than bare booleans on a CLI and keeps the
/// settings vocabulary identical to the GUI checkboxes.
fn parse_on_off(text: &str) -> Result<bool, String> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" => Ok(true),
        "off" | "false" | "0" | "no" => Ok(false),
        other => Err(format!("expected on/off, got '{other}'")),
    }
}

fn current_index_status(conn: &mut ps_ipc::Connection) -> anyhow::Result<ps_ipc::IndexStatus> {
    match conn.request(Request::IndexStatus)? {
        Response::IndexInfo { status } => Ok(status),
        Response::Error { message } => bail!("index-status rejected: {message}"),
        _ => bail!("unexpected response to index-status"),
    }
}

/// Applies only the flags the operator passed, so a partial update never
/// silently disables a lane the user left alone. ASR seconds are validated
/// here as well as in the daemon: an out-of-range value must not reach the
/// wire at all.
fn merge_analysis_lanes(
    status: &ps_ipc::IndexStatus,
    l2: Option<bool>,
    clip: Option<bool>,
    frames: Option<bool>,
    asr_seconds: Option<u64>,
    concepts: Option<bool>,
) -> anyhow::Result<(bool, bool, bool, u64, bool)> {
    let video_asr_seconds = asr_seconds.unwrap_or(status.video_asr_seconds);
    if video_asr_seconds > ps_engine::MAX_VIDEO_ASR_SECONDS {
        bail!(
            "video ASR seconds {video_asr_seconds} exceeds the {}s ceiling",
            ps_engine::MAX_VIDEO_ASR_SECONDS
        );
    }
    Ok((
        l2.unwrap_or(status.l2),
        clip.unwrap_or(status.l2_clip),
        frames.unwrap_or(status.video_frames),
        video_asr_seconds,
        concepts.unwrap_or(status.concepts),
    ))
}

fn format_analysis_lanes(status: &ps_ipc::IndexStatus) -> String {
    let flag = |value: bool| if value { "on" } else { "off" };
    format!(
        "lanes l2={} clip={} frames={} asr_seconds={} concepts={}\n",
        flag(status.l2),
        flag(status.l2_clip),
        flag(status.video_frames),
        status.video_asr_seconds,
        flag(status.concepts)
    )
}

/// Render the fixed six-lane model roster, one aligned row per lane.
fn format_model_status(status: &ps_ipc::ModelStatus) -> String {
    let lanes = [
        ("bge", &status.bge),
        ("ocr", &status.ocr),
        ("picodet", &status.det),
        ("clip", &status.clip),
        ("vlm", &status.vlm),
        ("asr", &status.asr),
    ];
    let ready = lanes.iter().filter(|(_, lane)| lane.ready).count();
    let disabled = lanes.iter().filter(|(_, lane)| !lane.enabled).count();
    // "未启用" is a policy choice, not a missing artifact; spelling it out
    // keeps `models ready 4/6` from reading like two broken lanes.
    let mut out = if disabled == 0 {
        format!("models ready {ready}/{}\n", lanes.len())
    } else {
        format!(
            "models ready {ready}/{}（未启用 {disabled}）\n",
            lanes.len()
        )
    };
    for (name, lane) in lanes {
        let state = if lane.ready {
            "READY"
        } else if lane.enabled {
            "off"
        } else {
            "disabled"
        };
        out.push_str(&format!("{state:<8} {name:<8} {}\n", lane.detail));
    }
    out
}

/// Per-platform privilege advice (DevNotes_PermissionDenied.md).
fn permission_fix_hint() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "需要管理员权限:请以管理员身份重新运行 personal-searchd, \
         或在资源管理器中为目标目录授予读/写 ACL。"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "当前用户无权访问这些目录:chown/chmod 授权或检查挂载权限后重试。"
    }
}

fn format_group_token(token: &[u8; 32]) -> String {
    token
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>()
}

fn parse_group_token(text: &str) -> anyhow::Result<[u8; 32]> {
    let trimmed = text
        .trim()
        .trim_start_matches("0x")
        .trim_start_matches("0X");
    let digits = trimmed.as_bytes();
    if digits.len() != 64 {
        anyhow::bail!("content group token must be 64 hexadecimal digits");
    }
    let mut token = [0u8; 32];
    for (slot, pair) in token.iter_mut().zip(digits.as_chunks::<2>().0) {
        let pair = std::str::from_utf8(pair)?;
        *slot = u8::from_str_radix(pair, 16)?;
    }
    Ok(token)
}

/// Renders one match-evidence line (doc §11.2/§32): a labeled snippet
/// plus the "另有 N 处匹配" count when the object matched more than once.
fn format_evidence_line(evidence: Option<ps_ipc::MatchEvidence>) -> String {
    let Some(evidence) = evidence else {
        return String::new();
    };
    let label = match evidence.kind.as_str() {
        ps_ipc::evidence_kind::NAME => "文件名",
        ps_ipc::evidence_kind::PATH => "路径",
        ps_ipc::evidence_kind::EXTENSION => "扩展名",
        ps_ipc::evidence_kind::BODY => "正文",
        ps_ipc::evidence_kind::SECTION => "章节",
        ps_ipc::evidence_kind::OCR => "OCR",
        ps_ipc::evidence_kind::SEMANTIC => "语义相关",
        ps_ipc::evidence_kind::FOLDER => "文件夹匹配",
        other => other,
    };
    let mut out = format!("      [{label}]");
    if !evidence.snippet.is_empty() {
        out.push_str(&format!(" \"{}\"", sanitize_cli_text(&evidence.snippet)));
    }
    // Typed locators first, then the free-form label (v30 section label:
    // EPUB chapter / heading lane). The engine strips the `page-N` /
    // `slide-N` anchors out of `section`, so one hit never prints its
    // position twice, and a CLI caller sees the identical locator the GUI
    // forwards to the preview pane.
    if let Some(page) = evidence.page_no.filter(|page| *page > 0) {
        out.push_str(&format!(" 第 {page} 页"));
    } else if let Some(slide) = evidence.slide_no.filter(|slide| *slide > 0) {
        out.push_str(&format!(" 第 {slide} 张幻灯片"));
    } else if let Some(section) = evidence.section.as_deref() {
        out.push_str(&format!(" 章节 {}", sanitize_cli_text(section)));
    }
    if evidence.extra_matches > 0 {
        out.push_str(&format!(" 另有 {} 处匹配", evidence.extra_matches));
    }
    out.push('\n');
    out
}

fn format_duplicate_suffix(hit: &ps_ipc::SearchHit) -> String {
    // The CLI doubles as the UAT probe, so every promise a row can carry has
    // to be visible here.  Without `samples` and `similar` a row that claims
    // "expand for more" but names no copy cannot be told apart from a healthy
    // aggregate, which is exactly the shape that used to draw a phantom
    // overflow line in the GUI.  `samples` counts the copies this reply can
    // name right now; `similar` is the neighbour-plane census, whose rows
    // arrive only through a separate request.
    if hit.duplicates == 0 && hit.similar == 0 && hit.group_token.is_none() {
        return String::new();
    }
    let mut out = format!(
        " duplicates={} samples={} similar={}",
        hit.duplicates,
        hit.duplicate_sample.len(),
        hit.similar,
    );
    if let Some(token) = hit.group_token {
        out.push_str(&format!(" group={}", format_group_token(&token)));
    }
    for sample in &hit.duplicate_sample {
        out.push_str(&format!(
            " also={}@{}",
            sanitize_cli_text(&sample.name),
            sanitize_cli_text(&sample.path)
        ));
    }
    out
}

/// One-line, grep-friendly heavy-lane report. `analysis` collapses the lane
/// flags into the only question a user asks: is this object analysed?
///
/// `unknown` is deliberate: the durable completion markers only exist from
/// protocol v23 on, so an object that has neither a pending row nor a marker
/// may still have been analysed by an older daemon. Reporting it as "not
/// analysed" would be a false negative.
fn format_object_status(status: &ps_ipc::ObjectHeavyStatus) -> String {
    let has_pending = status.durable_pending
        || status.pending_photo
        || status.pending_video
        || status.in_flight_photo
        || status.in_flight_video;
    let analysis = if !status.indexed {
        "none"
    } else if has_pending {
        "pending"
    } else if status.done_photo || status.done_video {
        "done"
    } else {
        "unknown"
    };
    format!(
        "object root={} id={} indexed={} pending={} pending_photo={} pending_video={} in_flight_photo={} in_flight_video={} done_photo={} done_video={} analysis={}\n",
        status.root_id,
        status.object_id,
        status.indexed,
        status.durable_pending,
        status.pending_photo,
        status.pending_video,
        status.in_flight_photo,
        status.in_flight_video,
        status.done_photo,
        status.done_video,
        analysis,
    )
}

/// One-line, grep-friendly re-analysis queue report: per-object verdict plus
/// the per-root queue counters, so a caller can tell "not queued" from
/// "queued, draining" and "finished".
fn format_reanalyze_status(status: &ps_ipc::ReanalyzeJobStatus) -> String {
    let state = match status.state {
        ps_ipc::ReanalyzeJobState::Absent => "absent",
        ps_ipc::ReanalyzeJobState::Pending => "pending",
        ps_ipc::ReanalyzeJobState::Done => "done",
        ps_ipc::ReanalyzeJobState::Failed => "failed",
    };
    format!(
        "reanalyze root={} id={} queued={} state={} error_code={} root_pending={} root_done={} root_failed={}\n",
        status.root_id,
        status.object_id,
        status.queued,
        state,
        status.error_code,
        status.root_pending,
        status.root_done,
        status.root_failed,
    )
}

/// Page of durable parse-failure rows: one header line plus one line per row.
/// class prints the wire code and, when known, its name, so an operator can
/// triage without decoding the enum by hand.
fn format_parse_failures(
    generation: u64,
    rows: &[ps_ipc::ParseFailureRow],
    next_cursor: Option<u64>,
) -> String {
    let next = match next_cursor {
        Some(cursor) => cursor.to_string(),
        None => "none".to_string(),
    };
    let mut out = format!(
        "parse-failures generation={generation} n={} next={next}\n",
        rows.len()
    );
    for row in rows {
        let class = match row.class {
            0 => "retryable".to_string(),
            1 => "permanent".to_string(),
            2 => "config".to_string(),
            other => format!("code{other}"),
        };
        let path = row.path.as_deref().unwrap_or("-");
        out.push_str(&format!(
            "root={} id={} parser_ver={} class_code={} class={} attempts={} retry_after_ms={} stale={} present={} path={}\n",
            row.root_id,
            row.object_id,
            row.parser_ver,
            row.class,
            class,
            row.attempt_count,
            row.retry_after_ms,
            row.stale,
            row.file_present,
            path,
        ));
    }
    out
}

fn format_duplicates(hits: &[ps_ipc::SearchHit], label: &str) -> String {
    if hits.is_empty() {
        return format!("no confirmed {label}\n");
    }
    let mut out = format!("{label} n={}\n", hits.len());
    for hit in hits {
        out.push_str(&format!(
            "obj={} name={} path={}{}\n",
            hit.object_id,
            hit.name,
            hit.path,
            format_duplicate_suffix(hit)
        ));
    }
    out
}

/// Similarity channels (`similar`, `photo-similar`, `video-similar`) fill
/// `score` with the admitting distance, unlike `duplicates`/`content-group`
/// which leave it at zero. Printing it is the only way a caller can tell an
/// exact twin (distance 0) from a borderline false positive at the gate.
fn format_similar(hits: &[ps_ipc::SearchHit], label: &str) -> String {
    if hits.is_empty() {
        return format!("no confirmed {label}\n");
    }
    let mut out = format!("{label} n={}\n", hits.len());
    for hit in hits {
        out.push_str(&format!(
            "score={:.0} obj={} name={} path={}\n",
            hit.score, hit.object_id, hit.name, hit.path
        ));
    }
    out
}

/// Photo metadata rows arrive sorted by the request filter's natural order
/// (capture time or GPS distance); `score` carries that ordering value.
fn format_photo_metadata(hits: &[ps_ipc::SearchHit]) -> String {
    if hits.is_empty() {
        return "no photos matching metadata filters\n".to_owned();
    }
    let mut out = format!("photo-metadata n={}\n", hits.len());
    for hit in hits {
        out.push_str(&format!(
            "score={:.0} obj={} name={} path={}\n",
            hit.score, hit.object_id, hit.name, hit.path
        ));
    }
    out
}

/// Batch 4C-v1 directory rows: strongest evidence per folder, ordered by
/// the engine. CR/LF inside a path are flattened so one row stays exactly
/// one line — a bare CR would otherwise let server-supplied path text
/// overwrite the row it is printed on. An empty parent projection renders
/// as `.` — the strongest hit in that bucket has no parent directory
/// (volume / walk root).
fn format_hierarchy_dirs(generation: u64, query: &str, dirs: &[ps_ipc::HierarchyDir]) -> String {
    let mut out = format!(
        "generation={generation} query={query:?} dirs={}\n",
        dirs.len()
    );
    for (index, dir) in dirs.iter().enumerate() {
        let shown = if dir.path.is_empty() {
            "."
        } else {
            dir.path.as_str()
        };
        out.push_str(&format!(
            "[{}] {:>8.4} hits={:<4} {}\n",
            index + 1,
            dir.max_score,
            dir.hits,
            shown.replace(['\n', '\r'], " ")
        ));
    }
    out
}

/// Pair hits arrive flattened (score = pair distance): one line per half,
/// grouped so a pair reads as A/B on consecutive lines.
fn format_photo_dupes(hits: &[ps_ipc::SearchHit]) -> String {
    let pairs = hits.len() / 2;
    if pairs == 0 {
        return "no suspected photo duplicates\n".to_owned();
    }
    let mut out = format!("photo-dupes pairs={pairs}\n");
    for chunk in hits.chunks(2) {
        if let [a, b] = chunk {
            out.push_str(&format!(
                "d={:.0} {}  <->  {}\n      {}  <->  {}\n",
                a.score, a.name, b.name, a.path, b.path
            ));
        }
    }
    out
}

const BENCHMARK_DEFAULT_ROUNDS: usize = 20;
const BENCHMARK_DEFAULT_WARMUP: usize = 3;
const BENCHMARK_MAX_REQUESTS: usize = 10_000;

fn validate_benchmark_requests(label: &str, value: usize) -> anyhow::Result<()> {
    if value > BENCHMARK_MAX_REQUESTS {
        bail!("{label} must be 0..={BENCHMARK_MAX_REQUESTS}");
    }
    Ok(())
}

fn run_benchmark_round(
    conn: &mut ps_ipc::Connection,
    query: &str,
    top_k: usize,
) -> anyhow::Result<(std::time::Duration, u64, usize)> {
    let started = std::time::Instant::now();
    match conn.request(Request::Search {
        query: query.to_owned(),
        top_k,
    })? {
        Response::SearchFound {
            generation, hits, ..
        } => Ok((started.elapsed(), generation, hits.len())),
        Response::Error { message } => bail!("benchmark search rejected: {message}"),
        _ => bail!("unexpected response to benchmark search"),
    }
}

/// Search page size used to resolve a path to its indexed row. The lookup is
/// name-derived, so the row has to appear in that lexical page; 200 sits far
/// above what one file name can legitimately return.
const DOC_PREVIEW_LOOKUP_TOP_K: usize = 200;

/// Characters of each preview segment echoed back in the probe report.
const DOC_PREVIEW_SNIPPET_CHARS: usize = 160;

/// Parse the `--locator` spec of `doc-preview`.
fn parse_preview_locator(spec: &str) -> anyhow::Result<ps_ipc::PreviewLocator> {
    let spec = spec.trim();
    if spec.is_empty() || spec.eq_ignore_ascii_case("none") {
        return Ok(ps_ipc::PreviewLocator::None);
    }
    let Some((kind, value)) = spec.split_once(':') else {
        bail!("locator must be none, page:N, slide:N, or section:TEXT (got {spec:?})");
    };
    match kind.trim().to_ascii_lowercase().as_str() {
        "page" => Ok(ps_ipc::PreviewLocator::Page(parse_preview_index(
            "page", value,
        )?)),
        "slide" => Ok(ps_ipc::PreviewLocator::Slide(parse_preview_index(
            "slide", value,
        )?)),
        "section" => {
            let label = value.trim();
            if label.is_empty() {
                bail!("section locator needs a non-empty label");
            }
            if label.len() > ps_ipc::MAX_PREVIEW_SECTION_LEN {
                bail!(
                    "section locator is {} bytes; the protocol caps it at {}",
                    label.len(),
                    ps_ipc::MAX_PREVIEW_SECTION_LEN
                );
            }
            Ok(ps_ipc::PreviewLocator::Section(label.to_owned()))
        }
        other => {
            bail!("unknown locator kind {other:?}; use none, page:N, slide:N, or section:TEXT")
        }
    }
}

fn parse_preview_index(label: &str, value: &str) -> anyhow::Result<u32> {
    let number = value
        .trim()
        .parse::<u32>()
        .with_context(|| format!("invalid {label} locator {value:?}"))?;
    if number == 0 {
        bail!("{label} locator is 1-based");
    }
    Ok(number)
}

/// The lexical query that should surface the indexed row for `path`.
///
/// Identity is decided by `object_id`, so this query never chooses which row is
/// previewed; it only has to make that row reachable. A leading dot is kept
/// (`.gitignore` stays whole), and a separator-only path yields an empty query
/// that callers reject instead of broadcasting.
fn preview_lookup_query(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let name = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    let stem = match name.rsplit_once('.') {
        Some((stem, _ext)) if !stem.is_empty() => stem,
        _ => name,
    };
    stem.trim().to_owned()
}

/// Separator-insensitive, case-preserving form used to compare display paths.
fn normalize_preview_path(path: &str) -> String {
    path.trim_end_matches(['\\', '/']).replace('\\', "/")
}

fn preview_paths_match(hit_path: &str, wanted: &str) -> bool {
    let hit = normalize_preview_path(hit_path);
    let wanted = normalize_preview_path(wanted);
    !hit.is_empty() && !wanted.is_empty() && hit.eq_ignore_ascii_case(&wanted)
}

/// The indexed row that owns the file the caller named, plus its display path.
///
/// A folded duplicate group ships one representative row plus a bounded
/// `duplicate_sample`, and the caller may name any copy. Every copy is a
/// separately indexed physical file with its own `object_id`, and the daemon
/// re-derives the object id from the path before it re-parses, so
/// `hit.object_id` must always be the id of `path` - never the
/// representative's.
struct PreviewTarget {
    hit: ps_ipc::SearchHit,
    path: String,
}

fn representative_preview_target(hit: &ps_ipc::SearchHit) -> PreviewTarget {
    PreviewTarget {
        hit: hit.clone(),
        path: hit.path.clone(),
    }
}

/// A sampled copy is its own indexed object. Confirmed twins are
/// byte-identical, so the representative's indexed size still pins the copy's
/// bytes, but mtime differs per file and must stay unpinned.
fn sample_preview_target(
    representative: &ps_ipc::SearchHit,
    sample: &ps_ipc::GroupSample,
) -> PreviewTarget {
    let mut hit = representative.clone();
    hit.object_id = sample.object_id;
    hit.name = sample.name.clone();
    hit.path = sample.path.clone();
    hit.indexed_mtime_ms = None;
    hit.duplicate_sample = Vec::new();
    PreviewTarget {
        hit,
        path: sample.path.clone(),
    }
}

/// Pick the row whose display path - or one of its sampled copies - is the
/// file the caller named. Exact (separator-normalised) equality wins; only
/// then does ASCII case folding get a say, so two rows that differ by case can
/// never be silently swapped. Representative rows beat sampled copies at the
/// same strictness level, and every exact level beats every folded level.
fn find_preview_copy(hits: &[ps_ipc::SearchHit], path: &str) -> Option<PreviewTarget> {
    let wanted = normalize_preview_path(path);
    if wanted.is_empty() {
        return None;
    }
    if let Some(hit) = hits
        .iter()
        .find(|hit| normalize_preview_path(&hit.path) == wanted)
    {
        return Some(representative_preview_target(hit));
    }
    if let Some(target) = hits.iter().find_map(|hit| {
        hit.duplicate_sample
            .iter()
            .find(|sample| sample.object_id != 0 && normalize_preview_path(&sample.path) == wanted)
            .map(|sample| sample_preview_target(hit, sample))
    }) {
        return Some(target);
    }
    if let Some(hit) = hits
        .iter()
        .find(|hit| preview_paths_match(&hit.path, &wanted))
    {
        return Some(representative_preview_target(hit));
    }
    hits.iter().find_map(|hit| {
        hit.duplicate_sample
            .iter()
            .find(|sample| sample.object_id != 0 && preview_paths_match(&sample.path, &wanted))
            .map(|sample| sample_preview_target(hit, sample))
    })
}

/// Duplicate groups expanded when the named copy is not on the lookup page and
/// not inside its representative's bounded three-sample window.
const MAX_PREVIEW_GROUP_LOOKUPS: usize = 8;

/// Copies fetched per group. The engine clamps `top_k` to 10_000; a preview
/// probe only needs enough rows to reach the path the caller named.
const DOC_PREVIEW_DUPLICATES_TOP_K: usize = 256;

/// Last path component. Used only to order group expansion, never to decide
/// identity.
fn preview_file_name(path: &str) -> &str {
    path.trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .trim()
}

/// Rows worth expanding into their full duplicate group, most promising first:
/// rows carrying the caller's file name, then any row that advertises a group.
/// The cap keeps a pathological page from turning one probe into a request
/// storm, and every id appears at most once.
fn duplicate_lookup_candidates(hits: &[ps_ipc::SearchHit], path: &str) -> Vec<u64> {
    let wanted_name = preview_file_name(path);
    let advertises_group =
        |hit: &ps_ipc::SearchHit| hit.duplicates > 0 || hit.group_token.is_some();
    let mut candidates: Vec<u64> = Vec::new();
    let push = |object_id: u64, candidates: &mut Vec<u64>| {
        if object_id != 0
            && candidates.len() < MAX_PREVIEW_GROUP_LOOKUPS
            && !candidates.contains(&object_id)
        {
            candidates.push(object_id);
        }
    };
    if !wanted_name.is_empty() {
        for hit in hits {
            if !hit.name.is_empty()
                && hit.name.eq_ignore_ascii_case(wanted_name)
                && advertises_group(hit)
            {
                push(hit.object_id, &mut candidates);
            }
        }
    }
    for hit in hits {
        if advertises_group(hit) {
            push(hit.object_id, &mut candidates);
        }
    }
    candidates
}

/// Group tokens worth expanding, most promising first: rows carrying the
/// caller's file name, then any row that advertises a token. A token names the
/// group independently of which copy the page sampled, so it reaches copies
/// outside the bounded three-sample window. Same cap and dedupe as above.
fn group_lookup_tokens(hits: &[ps_ipc::SearchHit], path: &str) -> Vec<[u8; 32]> {
    let wanted_name = preview_file_name(path);
    let mut tokens: Vec<[u8; 32]> = Vec::new();
    let push = |token: [u8; 32], tokens: &mut Vec<[u8; 32]>| {
        if tokens.len() < MAX_PREVIEW_GROUP_LOOKUPS && !tokens.contains(&token) {
            tokens.push(token);
        }
    };
    if !wanted_name.is_empty() {
        for hit in hits {
            if let Some(token) = hit.group_token
                && hit.name.eq_ignore_ascii_case(wanted_name)
            {
                push(token, &mut tokens);
            }
        }
    }
    for hit in hits {
        if let Some(token) = hit.group_token {
            push(token, &mut tokens);
        }
    }
    tokens
}

/// Turn one fetched group row into a preview target. The row is the copy's own
/// identity row, so its object id and path already agree; group rows carry no
/// size or mtime, so a caller-supplied size pins the bytes and mtime stays
/// unpinned.
fn group_row_preview_target(row: &ps_ipc::SearchHit, size_fallback: Option<u64>) -> PreviewTarget {
    let mut hit = row.clone();
    hit.indexed_size = hit.indexed_size.or(size_fallback);
    hit.indexed_mtime_ms = None;
    hit.duplicate_sample = Vec::new();
    PreviewTarget {
        hit,
        path: row.path.clone(),
    }
}

/// Locate the caller's path inside one fetched group. Exact (separator-
/// normalised) equality wins, then ASCII case folding gets a say.
fn find_group_copy(
    group: &[ps_ipc::SearchHit],
    path: &str,
    size_fallback: Option<u64>,
) -> Option<PreviewTarget> {
    let wanted = normalize_preview_path(path);
    if wanted.is_empty() {
        return None;
    }
    let exact = group
        .iter()
        .find(|hit| hit.object_id != 0 && normalize_preview_path(&hit.path) == wanted);
    let folded = group
        .iter()
        .find(|hit| hit.object_id != 0 && preview_paths_match(&hit.path, &wanted));
    exact
        .or(folded)
        .map(|row| group_row_preview_target(row, size_fallback))
}

/// Locate the caller's path inside a fetched duplicate group. `Request::Duplicates`
/// never returns the representative itself, so only the other copies are
/// searched; the match keeps that copy's own object id and unpins mtime.
fn find_duplicate_copy(
    group: &[ps_ipc::SearchHit],
    representative: &ps_ipc::SearchHit,
    path: &str,
) -> Option<PreviewTarget> {
    find_group_copy(group, path, representative.indexed_size)
}

/// Upper bound on lookup tokens derived from one file name: a diagnostic probe
/// must never turn a pathological name into an unbounded query.
const MAX_PREVIEW_LOOKUP_TOKENS: usize = 8;

/// Split a file stem into the word-ish tokens a lexical backend can match.
///
/// `合同--续保模型` and `三化子项目-XX项目进展模板` are ordinary real names, but
/// the query grammar reads the punctuation-laden stem as a single term and
/// returns nothing. Splitting on every non-alphanumeric run (CJK counts as
/// alphanumeric) yields terms the index actually holds.
fn preview_lookup_tokens(stem: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    for token in stem.split(|c: char| !c.is_alphanumeric()) {
        if token.is_empty() || tokens.iter().any(|seen| seen == token) {
            continue;
        }
        if tokens.len() >= MAX_PREVIEW_LOOKUP_TOKENS {
            break;
        }
        tokens.push(token.to_owned());
    }
    tokens
}

fn push_preview_query(queries: &mut Vec<String>, candidate: &str) {
    if !candidate.is_empty() && !queries.iter().any(|seen| seen == candidate) {
        queries.push(candidate.to_owned());
    }
}

/// Ordered fallbacks that make the indexed row for `path` reachable.
///
/// Identity is still decided by `object_id`; these queries only have to surface
/// the row. The raw stem comes first (it is the most precise), then the
/// token-joined form (space means AND, which narrows a 200-row page), then the
/// single longest token as a last resort.
fn preview_lookup_queries(path: &str) -> Vec<String> {
    let stem = preview_lookup_query(path);
    let tokens = preview_lookup_tokens(&stem);
    let mut queries: Vec<String> = Vec::new();
    if stem.chars().any(char::is_alphanumeric) {
        push_preview_query(&mut queries, &stem);
    }
    match tokens.len() {
        0 => {}
        1 => push_preview_query(&mut queries, &tokens[0]),
        _ => {
            push_preview_query(&mut queries, &tokens.join(" "));
            let mut longest = 0usize;
            for (index, token) in tokens.iter().enumerate() {
                if token.chars().count() > tokens[longest].chars().count() {
                    longest = index;
                }
            }
            push_preview_query(&mut queries, &tokens[longest]);
        }
    }
    queries
}

fn resolve_preview_hit(conn: &mut ps_ipc::Connection, path: &str) -> anyhow::Result<PreviewTarget> {
    let queries = preview_lookup_queries(path);
    if queries.is_empty() {
        bail!("doc-preview could not derive a lexical lookup from {path:?}");
    }
    let mut rejected: Option<String> = None;
    let mut group_rejected: Option<String> = None;
    let mut page: Vec<ps_ipc::SearchHit> = Vec::new();
    for query in &queries {
        match conn.request(Request::Search {
            query: query.clone(),
            top_k: DOC_PREVIEW_LOOKUP_TOP_K,
        })? {
            Response::SearchFound { hits, .. } => {
                if let Some(target) = find_preview_copy(&hits, path) {
                    return Ok(target);
                }
                // Keep the widest page: a narrower fallback query may drop the
                // folded row whose group actually holds the named copy.
                if hits.len() > page.len() {
                    page = hits;
                }
            }
            Response::Error { message } => rejected = Some(message),
            _ => bail!("unexpected response to doc-preview lookup"),
        }
    }
    // A copy outside the representative's three-sample window is only reachable
    // through its full group. The token names that group independently of which
    // copy the page happened to sample, so it is tried first; the object-id
    // expansion below is the fallback for rows that advertise a duplicate count
    // without carrying a token. Both are bounded by `MAX_PREVIEW_GROUP_LOOKUPS`
    // and only run after every lexical query failed.
    let mut expanded = 0usize;
    for token in group_lookup_tokens(&page, path) {
        expanded += 1;
        match conn.request(Request::ContentGroup {
            token,
            top_k: DOC_PREVIEW_DUPLICATES_TOP_K,
        })? {
            Response::ContentGroupList { hits, .. } => {
                let size_fallback = page
                    .iter()
                    .find(|hit| hit.group_token == Some(token))
                    .and_then(|hit| hit.indexed_size);
                if let Some(target) = find_group_copy(&hits, path, size_fallback) {
                    return Ok(target);
                }
            }
            Response::Error { message } => group_rejected = Some(message),
            _ => bail!("unexpected response to doc-preview content group"),
        }
    }
    let candidates = duplicate_lookup_candidates(&page, path);
    for object_id in &candidates {
        if expanded >= MAX_PREVIEW_GROUP_LOOKUPS {
            break;
        }
        expanded += 1;
        let Some(representative) = page.iter().find(|hit| hit.object_id == *object_id) else {
            continue;
        };
        // Object-only form: the search wire carries no root id, so the
        // daemon resolves the owning live root for this object (PR-2 family).
        match conn.request(Request::Duplicates {
            root_id: 0,
            object_id: *object_id,
            top_k: DOC_PREVIEW_DUPLICATES_TOP_K,
        })? {
            Response::DuplicateList { hits, .. } => {
                if let Some(target) = find_duplicate_copy(&hits, representative, path) {
                    return Ok(target);
                }
            }
            Response::Error { message } => group_rejected = Some(message),
            _ => bail!("unexpected response to doc-preview duplicate expansion"),
        }
    }
    match rejected {
        Some(message) => bail!("doc-preview lookup rejected: {message}"),
        None if expanded == 0 => {
            bail!("no indexed row matches {path:?} (lookup queries {queries:?})")
        }
        None => {
            let detail = match group_rejected {
                Some(message) => {
                    format!("{expanded} duplicate group(s) expanded, last rejected: {message}")
                }
                None => format!("{expanded} duplicate group(s) expanded without a match"),
            };
            bail!("no indexed row matches {path:?} (lookup queries {queries:?}; {detail})")
        }
    }
}

fn document_preview_request(
    hit: &ps_ipc::SearchHit,
    display_path: &str,
    locator: &ps_ipc::PreviewLocator,
    max_chars: usize,
) -> anyhow::Result<Request> {
    let max_chars = u32::try_from(max_chars).context("doc-preview max_chars exceeds u32")?;
    Ok(Request::DocumentPreview {
        // Zero asks the daemon to resolve the owning root from the object,
        // exactly as the GUI does: the search wire carries no root id.
        root_id: 0,
        object_id: hit.object_id,
        // `hit` is the indexed row of the file named by `display_path` - a copy
        // resolved from a duplicate group carries its own object id - so the
        // daemon's path-to-object re-derivation agrees with this pair.
        path: display_path.to_owned(),
        expected_size: hit.indexed_size,
        expected_mtime_ms: hit.indexed_mtime_ms.and_then(|ms| i64::try_from(ms).ok()),
        segment_id: None,
        locator: locator.clone(),
        mode: ps_ipc::PreviewMode::TextContext,
        max_chars,
    })
}

fn run_doc_preview_round(
    conn: &mut ps_ipc::Connection,
    target: &PreviewTarget,
    locator: &ps_ipc::PreviewLocator,
    max_chars: usize,
) -> anyhow::Result<(std::time::Duration, ps_ipc::DocumentPreviewContent)> {
    let request = document_preview_request(&target.hit, &target.path, locator, max_chars)?;
    let started = std::time::Instant::now();
    match conn.request(request)? {
        Response::DocumentPreviewContent { content } => Ok((started.elapsed(), content)),
        Response::Error { message } => bail!("doc-preview rejected: {message}"),
        _ => bail!("unexpected response to doc-preview"),
    }
}

/// Cross-process cancel probe (KI-2026-11-14-05).
///
/// Sends the preview on the caller connection under an id we choose, then a
/// *second* connection issues `CancelDocumentPreview { request_id }` for that
/// same id after `cancel_after_ms`. This exercises the real GUI shape
/// (queryd forwards the frame id to indexd; indexd keys the cancel token by
/// it). The daemon log line
/// `document preview cancel released its worker token` carries the only
/// trustworthy cancel -> worker-release latency; this probe reports the ack
/// and the preview's own wall time so both can be cross-checked.
fn run_doc_preview_cancel_probe(
    config_path: Option<&str>,
    path: &str,
    target: &PreviewTarget,
    locator: &ps_ipc::PreviewLocator,
    max_chars: usize,
    cancel_after_ms: u64,
) -> anyhow::Result<String> {
    let endpoint = endpoint_from_cli(config_path)?;
    let request = document_preview_request(&target.hit, &target.path, locator, max_chars)?;
    let request_id = ps_ipc::next_request_id();
    let cancel_endpoint = endpoint.clone();
    let cancel_handle =
        std::thread::spawn(move || -> anyhow::Result<(Response, std::time::Duration)> {
            std::thread::sleep(std::time::Duration::from_millis(cancel_after_ms));
            let mut cancel_conn = ps_ipc::Connection::connect(&cancel_endpoint)
                .with_context(|| format!("connect cancel connection to '{cancel_endpoint}'"))?;
            let started = std::time::Instant::now();
            let response = cancel_conn.request(Request::CancelDocumentPreview { request_id })?;
            Ok((response, started.elapsed()))
        });

    let mut conn = ps_ipc::Connection::connect(&endpoint)
        .with_context(|| format!("connect to daemon at '{endpoint}'"))?;
    let started = std::time::Instant::now();
    let preview = conn.request_with_id(request, request_id);
    let preview_elapsed = started.elapsed();
    let (cancel_response, cancel_elapsed) = cancel_handle
        .join()
        .map_err(|_| anyhow::anyhow!("cancel thread panicked"))??;
    let preview = preview?;

    let (status, source, segments) = match preview {
        Response::DocumentPreviewContent { content } => (
            format!("{:?}", content.status),
            content
                .source
                .map_or_else(|| "-".to_owned(), |s| format!("{s:?}")),
            content.segments.len(),
        ),
        Response::Error { message } => (format!("error:{message}"), "-".to_owned(), 0),
        other => bail!("unexpected response to cancelled preview: {other:?}"),
    };
    let ack = match cancel_response {
        Response::Ack { message } => message,
        Response::Error { message } => format!("error:{message}"),
        other => bail!("unexpected response to CancelDocumentPreview: {other:?}"),
    };
    Ok(format!(
        "doc-preview-cancel path=\"{}\" object=#{:x} request_id={} cancel_after_ms={} preview_ms={:.3} status={} source={} segments={} ack=\"{}\" ack_ms={:.3}\n",
        sanitize_cli_text(path),
        target.hit.object_id,
        request_id,
        cancel_after_ms,
        preview_elapsed.as_secs_f64() * 1_000.0,
        status,
        source,
        segments,
        sanitize_cli_text(&ack),
        cancel_elapsed.as_secs_f64() * 1_000.0,
    ))
}

fn format_preview_locator(locator: &ps_ipc::PreviewLocator) -> String {
    match locator {
        ps_ipc::PreviewLocator::Page(page) => format!("page-{page}"),
        ps_ipc::PreviewLocator::Slide(slide) => format!("slide-{slide}"),
        ps_ipc::PreviewLocator::Section(label) => format!("section:{label}"),
        ps_ipc::PreviewLocator::None => "body".to_owned(),
    }
}

fn format_doc_preview(
    path: &str,
    hit: &ps_ipc::SearchHit,
    samples: &[std::time::Duration],
    content: &ps_ipc::DocumentPreviewContent,
) -> String {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let source = match content.source {
        Some(source) => format!("{source:?}"),
        None => "-".to_owned(),
    };
    let mut out = format!(
        "doc-preview path=\"{}\" object=#{:x} n={} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} status={:?} source={} segments={} more={}\n",
        sanitize_cli_text(path),
        hit.object_id,
        sorted.len(),
        percentile_ms(&sorted, 50),
        percentile_ms(&sorted, 95),
        percentile_ms(&sorted, 99),
        content.status,
        source,
        content.segments.len(),
        content.more_segments,
    );
    for segment in &content.segments {
        let snippet: String = segment
            .text
            .chars()
            .take(DOC_PREVIEW_SNIPPET_CHARS)
            .collect();
        out.push_str(&format!(
            "  [{}] {} bytes \"{}\"\n",
            format_preview_locator(&segment.locator),
            segment.text.len(),
            sanitize_cli_text(&snippet),
        ));
    }
    out
}

fn sanitize_cli_text(value: &str) -> String {
    value
        .chars()
        .map(|ch| match ch {
            '\n' | '\r' | '\t' => ' ',
            '"' => '″',
            _ if ch.is_control() => ' ',
            other => other,
        })
        .collect()
}

fn format_benchmark(
    query: String,
    samples: &[std::time::Duration],
    generation: u64,
    last_hits: usize,
) -> String {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    format!(
        "benchmark query=\"{query}\" n={} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} generation={generation} last_hits={last_hits}\n",
        sorted.len(),
        percentile_ms(&sorted, 50),
        percentile_ms(&sorted, 95),
        percentile_ms(&sorted, 99),
    )
}

fn percentile_ms(sorted: &[std::time::Duration], percentile: usize) -> f64 {
    let Some(index) = percentile_index(sorted.len(), percentile) else {
        return 0.0;
    };
    sorted[index].as_secs_f64() * 1000.0
}

fn percentile_index(len: usize, percentile: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let rank = percentile
        .saturating_mul(len)
        .saturating_add(99)
        .saturating_div(100);
    Some(rank.saturating_sub(1).min(len.saturating_sub(1)))
}

fn parse_gps_e7(value: Option<&str>) -> anyhow::Result<(Option<i32>, Option<i32>)> {
    let Some(value) = value else {
        return Ok((None, None));
    };
    let mut parts = value.split(',');
    let lat = parts
        .next()
        .filter(|v| !v.is_empty())
        .context("gps needs lat_e7,lon_e7")?
        .parse::<i32>()
        .with_context(|| format!("invalid gps latitude e7: {value}"))?;
    let lon = parts
        .next()
        .filter(|v| !v.is_empty())
        .context("gps needs lat_e7,lon_e7")?
        .parse::<i32>()
        .with_context(|| format!("invalid gps longitude e7: {value}"))?;
    if parts.next().is_some() {
        bail!("gps must be lat_e7,lon_e7");
    }
    Ok((Some(lat), Some(lon)))
}

fn main() {
    let cli = Cli::parse();
    match run(cli) {
        Ok(message) => println!("{message}"),
        Err(e) => {
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ps_ipc::RootStatus;

    #[test]
    fn lanes_command_parses_flags_and_rejects_bad_values() {
        let cli = Cli::try_parse_from([
            "ps",
            "lanes",
            "--l2",
            "on",
            "--clip",
            "off",
            "--frames",
            "true",
            "--asr-seconds",
            "600",
            "--concepts",
            "1",
        ])
        .expect("lanes");
        assert!(matches!(
            cli.command,
            Command::Lanes {
                l2: Some(true),
                clip: Some(false),
                frames: Some(true),
                asr_seconds: Some(600),
                concepts: Some(true),
            }
        ));
        assert!(Cli::try_parse_from(["ps", "lanes", "--l2", "maybe"]).is_err());
        assert!(Cli::try_parse_from(["ps", "lanes", "--asr-seconds", "-1"]).is_err());
        let read_only = Cli::try_parse_from(["ps", "lanes"]).expect("lanes read-only");
        assert!(matches!(
            read_only.command,
            Command::Lanes {
                l2: None,
                clip: None,
                frames: None,
                asr_seconds: None,
                concepts: None,
            }
        ));
    }

    #[test]
    fn merge_analysis_lanes_keeps_untouched_lanes_and_clamps_asr() {
        let status = ps_ipc::IndexStatus {
            l2: true,
            l2_clip: false,
            video_frames: true,
            video_asr_seconds: 600,
            concepts: true,
            ..Default::default()
        };
        let merged =
            merge_analysis_lanes(&status, None, Some(true), None, Some(0), None).expect("merge");
        assert_eq!(merged, (true, true, true, 0, true));
        assert_eq!(
            merge_analysis_lanes(&status, None, None, None, Some(3600), None).expect("ceiling"),
            (true, false, true, 3600, true)
        );
        assert!(
            merge_analysis_lanes(&status, None, None, None, Some(3601), None).is_err(),
            "values above the ceiling must be rejected before the wire"
        );
    }

    #[test]
    fn format_analysis_lanes_is_stable() {
        let status = ps_ipc::IndexStatus {
            l2: false,
            l2_clip: true,
            video_frames: true,
            video_asr_seconds: 600,
            concepts: false,
            ..Default::default()
        };
        assert_eq!(
            format_analysis_lanes(&status),
            "lanes l2=off clip=on frames=on asr_seconds=600 concepts=off\n"
        );
    }

    #[test]
    fn business_cli_commands_parse() {
        let cli = Cli::try_parse_from(["ps", "collection", "add", "movies", "motorcycle", "races"])
            .expect("collection add");
        assert!(matches!(
            cli.command,
            Command::Collection {
                action: CollectionAction::Add {
                    ref title,
                    description: Some(ref description),
                },
            } if title == "movies" && description.join(" ") == "motorcycle races"
        ));
        let cli = Cli::try_parse_from([
            "ps",
            "schedule",
            "add",
            "meeting",
            "100",
            "--ends-at-ms",
            "200",
            "review",
        ])
        .expect("schedule add");
        assert!(matches!(
            cli.command,
            Command::Schedule {
                action: ScheduleAction::Add {
                    starts_at_ms: 100,
                    ends_at_ms: Some(200),
                    note: Some(_),
                    ref title,
                },
            } if title == "meeting"
        ));
        let cli =
            Cli::try_parse_from(["ps", "setting", "delete", "theme"]).expect("setting delete");
        assert!(matches!(
            cli.command,
            Command::Setting {
                action: SettingAction::Delete { ref key },
            } if key == "theme"
        ));
    }

    #[test]
    fn preview_command_parses_path() {
        let cli = Cli::try_parse_from(["ps", "preview", "/photos/摩托车.jpg"]).expect("preview");
        assert!(matches!(
            cli.command,
            Command::Preview { ref path } if path == "/photos/摩托车.jpg"
        ));
    }

    #[test]
    fn cancel_command_parses_request_id() {
        let cli = Cli::try_parse_from(["ps", "cancel", "42"]).expect("cancel");
        assert!(matches!(cli.command, Command::Cancel { request_id: 42 }));
        // Parse-only: value semantics (request_id 0 invalid) live behind the wire.
        assert!(Cli::try_parse_from(["ps", "cancel", "-3"]).is_err());
        assert!(Cli::try_parse_from(["ps", "cancel", "abc"]).is_err());
    }

    #[test]
    fn group_command_parses_token_and_helper_accepts_wire_tokens() {
        let cli_token = "0x".to_owned() + &"ab".repeat(32);
        let cli = Cli::try_parse_from(["ps", "group", &cli_token, "12"]).expect("group");
        let Command::Group { ref token, top_k } = cli.command else {
            panic!("group command expected");
        };
        assert_eq!(token, &cli_token);
        assert_eq!(top_k, Some(12));
        let parsed = parse_group_token(&cli_token).expect("token");
        assert_eq!(parsed, [0xabu8; 32]);
        assert!(parse_group_token("ab").is_err());
        assert!(parse_group_token(&"zz".repeat(32)).is_err());
    }

    #[test]
    fn photos_command_parses_metadata_filters_and_gps_helper() {
        let cli = Cli::try_parse_from([
            "ps",
            "photos",
            "1",
            "--after-ms",
            "100",
            "--before-ms",
            "200",
            "--gps",
            "312300000,1214700000",
            "--radius-m",
            "5000",
            "20",
        ])
        .expect("photos");
        assert!(matches!(
            cli.command,
            Command::Photos {
                root_id: 1,
                after_ms: Some(100),
                before_ms: Some(200),
                gps: Some(ref gps),
                radius_m: Some(5000),
                top_k: Some(20),
                ..
            } if gps == "312300000,1214700000"
        ));
        assert_eq!(
            parse_gps_e7(Some("312300000,1214700000")).expect("gps"),
            (Some(312_300_000), Some(1_214_700_000))
        );
        assert!(parse_gps_e7(Some("312300000")).is_err());
        assert!(parse_gps_e7(Some("x,1")).is_err());
        assert!(parse_gps_e7(Some("1,2,3")).is_err());
    }

    #[test]
    fn object_command_parses_root_and_object_id() {
        let cli = Cli::try_parse_from(["ps", "object", "7", "1234"]).expect("object");
        assert!(matches!(
            cli.command,
            Command::Object {
                root_id: 7,
                object_id: ObjectKey(1234),
            }
        ));
        let cli = Cli::try_parse_from(["ps", "object", "7", "#ff"]).expect("object hex");
        assert!(matches!(
            cli.command,
            Command::Object {
                object_id: ObjectKey(255),
                ..
            }
        ));
        // Wire validation rejects 0; the parser only checks the numeric shape.
        assert!(Cli::try_parse_from(["ps", "object", "7", "0"]).is_ok());
        assert!(Cli::try_parse_from(["ps", "object", "7"]).is_err());
        assert!(Cli::try_parse_from(["ps", "object", "7", "nope"]).is_err());
    }

    #[test]
    fn format_object_status_collapses_lane_flags() {
        let status = |indexed: bool, durable: bool, in_flight_photo: bool, done_photo: bool| {
            ps_ipc::ObjectHeavyStatus {
                root_id: 7,
                object_id: 1234,
                indexed,
                durable_pending: durable,
                pending_photo: false,
                pending_video: false,
                in_flight_photo,
                in_flight_video: false,
                done_photo,
                done_video: false,
            }
        };
        assert_eq!(
            format_object_status(&status(false, false, false, false)),
            "object root=7 id=1234 indexed=false pending=false pending_photo=false \
             pending_video=false in_flight_photo=false in_flight_video=false \
             done_photo=false done_video=false analysis=none\n"
        );
        assert_eq!(
            format_object_status(&status(true, true, false, false)),
            "object root=7 id=1234 indexed=true pending=true pending_photo=false \
             pending_video=false in_flight_photo=false in_flight_video=false \
             done_photo=false done_video=false analysis=pending\n"
        );
        assert_eq!(
            format_object_status(&status(true, false, true, false)),
            "object root=7 id=1234 indexed=true pending=false pending_photo=false \
             pending_video=false in_flight_photo=true in_flight_video=false \
             done_photo=false done_video=false analysis=pending\n"
        );
        assert_eq!(
            format_object_status(&status(true, false, false, true)),
            "object root=7 id=1234 indexed=true pending=false pending_photo=false \
             pending_video=false in_flight_photo=false in_flight_video=false \
             done_photo=true done_video=false analysis=done\n"
        );
        // No pending row and no v23 marker: unknown, never "not analysed".
        assert_eq!(
            format_object_status(&status(true, false, false, false)),
            "object root=7 id=1234 indexed=true pending=false pending_photo=false \
             pending_video=false in_flight_photo=false in_flight_video=false \
             done_photo=false done_video=false analysis=unknown\n"
        );
    }

    #[test]
    fn reanalyze_command_parses_root_and_object_id() {
        let cli = Cli::try_parse_from(["ps", "reanalyze", "7", "1234"]).expect("reanalyze");
        assert!(matches!(
            cli.command,
            Command::Reanalyze {
                root_id: 7,
                object_id: ObjectKey(1234),
            }
        ));
        let cli = Cli::try_parse_from(["ps", "reanalyze", "7", "0x10"]).expect("hex");
        assert!(matches!(
            cli.command,
            Command::Reanalyze {
                object_id: ObjectKey(16),
                ..
            }
        ));
        // Root 0 is the documented "resolve the owning live root" request.
        assert!(Cli::try_parse_from(["ps", "reanalyze", "0", "1"]).is_ok());
        assert!(Cli::try_parse_from(["ps", "reanalyze", "7"]).is_err());
        assert!(Cli::try_parse_from(["ps", "reanalyze", "7", "nope"]).is_err());
    }

    #[test]
    fn format_reanalyze_status_reports_queue_state() {
        let status = |state, queued, error_code| ps_ipc::ReanalyzeJobStatus {
            root_id: 7,
            object_id: 1234,
            queued,
            state,
            error_code,
            root_pending: 2,
            root_done: 3,
            root_failed: 1,
        };
        assert_eq!(
            format_reanalyze_status(&status(ps_ipc::ReanalyzeJobState::Absent, false, 0)),
            "reanalyze root=7 id=1234 queued=false state=absent error_code=0 \
             root_pending=2 root_done=3 root_failed=1\n"
        );
        assert_eq!(
            format_reanalyze_status(&status(ps_ipc::ReanalyzeJobState::Pending, true, 0)),
            "reanalyze root=7 id=1234 queued=true state=pending error_code=0 \
             root_pending=2 root_done=3 root_failed=1\n"
        );
        assert_eq!(
            format_reanalyze_status(&status(ps_ipc::ReanalyzeJobState::Done, true, 0)),
            "reanalyze root=7 id=1234 queued=true state=done error_code=0 \
             root_pending=2 root_done=3 root_failed=1\n"
        );
        assert_eq!(
            format_reanalyze_status(&status(ps_ipc::ReanalyzeJobState::Failed, true, 5)),
            "reanalyze root=7 id=1234 queued=true state=failed error_code=5 \
             root_pending=2 root_done=3 root_failed=1\n"
        );
    }

    #[test]
    fn search_command_parses_extension_filters() {
        let cli = Cli::try_parse_from([
            "ps",
            "search",
            "摩托车",
            "--ext",
            "MP4",
            "--ext",
            "pdf",
            "书",
        ])
        .expect("filtered search");
        let Command::Search {
            ref query,
            ref extensions,
            top_k,
            ..
        } = cli.command
        else {
            panic!("search command expected");
        };
        assert_eq!(query.join(" "), "摩托车 书");
        assert_eq!(extensions, &["MP4".to_owned(), "pdf".to_owned()]);
        assert_eq!(top_k, 20);
    }

    #[test]
    fn search_command_parses_metadata_filters() {
        let cli = Cli::try_parse_from([
            "ps",
            "search",
            "报告",
            "--root-id",
            "2",
            "--root-id",
            "7",
            "--kind",
            "FILE",
            "--mtime-start",
            "1000",
            "--mtime-end",
            "2000",
            "--size-min",
            "1024",
            "--size-max",
            "4096",
        ])
        .expect("metadata filtered search");
        let Command::Search {
            ref root_ids,
            ref kinds,
            mtime_start,
            mtime_end,
            size_min,
            size_max,
            ..
        } = cli.command
        else {
            panic!("search command expected");
        };
        assert_eq!(root_ids, &[2, 7]);
        assert_eq!(kinds, &["FILE".to_owned()]);
        assert_eq!(mtime_start, Some(1000));
        assert_eq!(mtime_end, Some(2000));
        assert_eq!(size_min, Some(1024));
        assert_eq!(size_max, Some(4096));
        assert!(Cli::try_parse_from(["ps", "search", "报告", "--root-id", "0"]).is_ok(),);
    }

    #[test]
    fn stream_command_parses_query_and_top_k() {
        let cli = Cli::try_parse_from(["ps", "stream", "摩托车", "电影", "--top-k", "50"])
            .expect("stream");
        let Command::Stream { ref query, top_k } = cli.command else {
            panic!("stream command expected");
        };
        assert_eq!(query.join(" "), "摩托车 电影");
        assert_eq!(top_k, 50);
        // default top-k matches the search family default.
        let cli = Cli::try_parse_from(["ps", "stream", "zebra"]).expect("stream default");
        let Command::Stream { top_k, .. } = cli.command else {
            panic!("stream command expected");
        };
        assert_eq!(top_k, 20);
    }

    #[test]
    fn page_command_parses_cursor_and_extensions() {
        let cli = Cli::try_parse_from([
            "ps",
            "page",
            "摩托车",
            "--ext",
            "jpg",
            "--top-k",
            "3",
            "--cursor",
            "7",
        ])
        .expect("page");
        let Command::Page {
            ref query,
            ref extensions,
            top_k,
            cursor,
        } = cli.command
        else {
            panic!("page command expected");
        };
        assert_eq!(query.join(" "), "摩托车");
        assert_eq!(extensions, &["jpg"]);
        assert_eq!(top_k, 3);
        assert_eq!(cursor, 7);
        // Cursor 0 is the default first page; top_k must be positive here.
        let cli = Cli::try_parse_from(["ps", "page", "mp4"]).expect("default page");
        let Command::Page { top_k, cursor, .. } = cli.command else {
            panic!("page command expected");
        };
        assert_eq!(top_k, 20);
        assert_eq!(cursor, 0);
    }

    #[test]
    fn benchmark_doctor_commands_parse_and_percentiles_bound() {
        let cli = Cli::try_parse_from([
            "ps",
            "benchmark",
            "摩托车",
            "--rounds",
            "1",
            "--warmup",
            "0",
            "--top-k",
            "3",
        ])
        .expect("benchmark");
        assert!(matches!(
            cli.command,
            Command::Benchmark {
                ref query,
                rounds: Some(1),
                warmup: Some(0),
                top_k: 3,
            } if query == "摩托车"
        ));
        assert!(matches!(
            Cli::try_parse_from(["ps", "doctor"])
                .expect("doctor")
                .command,
            Command::Doctor
        ));
        assert!(validate_benchmark_requests("rounds", 0).is_ok());
        assert!(validate_benchmark_requests("rounds", BENCHMARK_MAX_REQUESTS).is_ok());
        assert!(validate_benchmark_requests("rounds", BENCHMARK_MAX_REQUESTS + 1).is_err());
        assert_eq!(percentile_index(0, 50), None);
        assert_eq!(percentile_index(1, 0), Some(0));
        assert_eq!(percentile_index(100, 1), Some(0));
        assert_eq!(percentile_index(100, 50), Some(49));
        assert_eq!(percentile_index(100, 99), Some(98));
        assert_eq!(percentile_index(100, 100), Some(99));
        let samples = (0..10)
            .map(std::time::Duration::from_millis)
            .collect::<Vec<_>>();
        let text = format_benchmark(sanitize_cli_text("猫\n\"x"), &samples, 42, 7);
        assert!(
            text.contains("benchmark query=\"猫 ″x\" n=10 p50_ms=4.000 p95_ms=9.000 p99_ms=9.000"),
            "{text}"
        );
        assert!(text.contains("generation=42 last_hits=7"), "{text}");
    }

    #[test]
    fn ack_text_maps_responses() {
        assert_eq!(
            ack_text(
                Response::Ack {
                    message: "ok".into()
                },
                "x"
            )
            .expect("ok"),
            "ok"
        );
        assert_eq!(
            ack_text(
                Response::Error {
                    message: "bad".into()
                },
                "x"
            )
            .expect_err("err")
            .to_string(),
            "x rejected: bad"
        );
        assert_eq!(
            ack_text(Response::Bye, "x")
                .expect_err("unexpected")
                .to_string(),
            "unexpected response to x"
        );
    }

    #[test]
    fn wait_for_daemon_exit_returns_when_probe_reports_gone() {
        let mut probes = 0;
        let mut sleeps = 0;
        wait_for_daemon_exit(
            || {
                probes += 1;
                false
            },
            |_| sleeps += 1,
            std::time::Duration::from_secs(1),
            std::time::Duration::from_millis(10),
        )
        .expect("gone immediately");
        assert_eq!(probes, 1);
        assert_eq!(sleeps, 0, "no sleep needed once the endpoint is gone");
    }

    #[test]
    fn wait_for_daemon_exit_polls_until_gone() {
        let mut remaining = 3;
        let mut sleeps = 0;
        wait_for_daemon_exit(
            || {
                remaining -= 1;
                remaining > 0
            },
            |poll| {
                sleeps += 1;
                assert_eq!(poll, std::time::Duration::from_millis(10));
            },
            std::time::Duration::from_secs(30),
            std::time::Duration::from_millis(10),
        )
        .expect("eventually gone");
        assert_eq!(sleeps, 2, "sleeps between the three probes");
    }

    #[test]
    fn wait_for_daemon_exit_times_out_when_still_alive() {
        let mut sleeps = 0;
        let err = wait_for_daemon_exit(
            || true,
            |_| sleeps += 1,
            std::time::Duration::from_secs(0),
            std::time::Duration::from_millis(10),
        )
        .expect_err("must time out");
        assert!(err.contains("stop timed out"), "{err}");
        assert!(err.contains("0 s"), "{err}");
        assert_eq!(sleeps, 0, "zero budget fails before sleeping");
    }

    #[test]
    fn format_roots_lists_every_root() {
        let roots = vec![
            ps_ipc::RootInfo {
                id: 1,
                path: "/data/books".into(),
                label: "books".into(),
                enabled: true,
            },
            ps_ipc::RootInfo {
                id: 2,
                path: String::new(),
                label: String::new(),
                enabled: false,
            },
        ];
        let text = format_roots(&roots);
        assert!(text.contains("roots n=2"), "{text}");
        assert!(
            text.contains("#1 enabled=yes path=/data/books label=books"),
            "{text}"
        );
        assert!(text.contains("#2 enabled=no"), "{text}");
    }

    #[test]
    fn format_roots_empty_is_single_header() {
        assert_eq!(format_roots(&[]), "roots n=0\n");
    }

    #[test]
    fn doctor_problems_reports_healthy_and_degraded_states() {
        let mut status = ps_ipc::IndexStatus {
            roots: vec![RootStatus {
                id: 1,
                path: "/data".into(),
                enabled: true,
                needs_reconcile: false,
                indexed_files: 1,
                watcher_alive: true,
                permission_denied_skipped: 0,
                hash_reuses: 0,
                hash_computes: 1,
                hash_samples: 0,
                hash_failures: 0,
                offline: false,
                offline_since_ms: 0,
                expected_files: 0,
                skipped_files: 0,
                excluded_files: 0,
            }],
            object_docs: 1,
            content_docs: 1,
            pending_changes: 0,
            heavy_pending: 0,
            paused: false,
            object_generation: 12,
            content_generation: 13,
            on_battery: None,
            user_uninterruptible: None,
            ..Default::default()
        };
        assert!(doctor_problems(&status).is_empty());
        status.paused = true;
        status.pending_changes = 1;
        status.heavy_pending = 1;
        status.roots[0].needs_reconcile = true;
        status.roots[0].watcher_alive = false;
        status.roots[0].permission_denied_skipped = 2;
        assert_eq!(
            doctor_problems(&status),
            vec![
                "paused",
                "pending",
                "heavy-pending",
                "reconcile",
                "watcher-down",
                "permission-denied"
            ]
        );
    }

    #[test]
    fn format_index_status_prints_flags_and_counts() {
        let status = ps_ipc::IndexStatus {
            roots: vec![RootStatus {
                id: 3,
                path: "/sync/tax".into(),
                enabled: true,
                needs_reconcile: true,
                indexed_files: 41_997,
                watcher_alive: false,
                permission_denied_skipped: 7,
                hash_reuses: 12,
                hash_computes: 34,
                hash_samples: 5,
                hash_failures: 1,
                offline: false,
                offline_since_ms: 0,
                expected_files: 41_999,
                skipped_files: 2,
                excluded_files: 0,
            }],
            object_docs: 41_997,
            content_docs: 100_000,
            pending_changes: 12,
            heavy_pending: 7,
            paused: true,
            object_generation: 301,
            content_generation: 302,
            on_battery: None,
            user_uninterruptible: None,
            ..Default::default()
        };
        let text = format_index_status(&status);
        assert!(text.contains("paused=true"), "{text}");
        assert!(text.contains("pending=12"), "{text}");
        assert!(text.contains("heavy=7"), "{text}");
        assert!(
            text.contains("generations object=301 content=302"),
            "{text}"
        );
        assert!(
            text.contains(
                "#3 \u{21bb}yes \u{1F916}-- files=41997 expected=41999 skipped=2 denied=7 hashes=34c/12r/5s/1f offline=no path=/sync/tax"
            ),
            "{text}"
        );
        assert!(text.contains("denied=7"), "{text}");
        assert!(text.contains("expected=41999"), "{text}");
        assert!(text.contains("skipped=2"), "{text}");
        assert!(
            text.contains("scan expected_total=41999 skipped_total=2 (roots may nest)"),
            "{text}"
        );
        assert!(text.contains("permission: 7 entries skipped"), "{text}");
        assert!(text.contains(permission_fix_hint()), "{text}");
        assert!(text.contains("sample_backfill=unknown"), "{text}");
    }

    #[test]
    fn format_index_status_sample_backfill_three_states() {
        let mut status = ps_ipc::IndexStatus::default();
        assert!(format_index_status(&status).contains("sample_backfill=unknown"));
        status.sample_backfill_roots_total = 5;
        status.sample_backfill_pending_roots = 0;
        assert!(format_index_status(&status).contains("sample_backfill=done"));
        status.sample_backfill_pending_roots = 2;
        assert!(format_index_status(&status).contains("sample_backfill=pending 2/5"));
        assert_eq!(doctor_problems(&status), vec!["sample-backfill"]);
    }

    #[test]
    fn format_index_status_heavy_backfill_three_states() {
        let mut status = ps_ipc::IndexStatus::default();
        assert!(format_index_status(&status).contains("heavy_backfill=unknown"));
        status.heavy_backfill_roots_total = 2;
        status.heavy_backfill_pending_roots = 1;
        assert!(format_index_status(&status).contains("heavy_backfill=pending 1/2"));
        assert_eq!(doctor_problems(&status), vec!["heavy-backfill"]);
        status.heavy_backfill_pending_roots = 0;
        assert!(format_index_status(&status).contains("heavy_backfill=done"));
        assert!(doctor_problems(&status).is_empty());
    }

    #[test]
    fn format_index_status_zero_denied_has_no_hint() {
        let status = ps_ipc::IndexStatus {
            roots: vec![RootStatus {
                id: 3,
                path: "/sync/tax".into(),
                enabled: true,
                needs_reconcile: false,
                indexed_files: 5,
                watcher_alive: true,
                permission_denied_skipped: 0,
                hash_reuses: 0,
                hash_computes: 0,
                hash_samples: 0,
                hash_failures: 0,
                offline: false,
                offline_since_ms: 0,
                expected_files: 0,
                skipped_files: 0,
                excluded_files: 0,
            }],
            object_docs: 5,
            content_docs: 5,
            pending_changes: 0,
            heavy_pending: 0,
            paused: false,
            object_generation: 1,
            content_generation: 1,
            on_battery: None,
            user_uninterruptible: None,
            ..Default::default()
        };
        let text = format_index_status(&status);
        assert!(text.contains("denied=0"), "{text}");
        assert!(text.contains("expected=unknown skipped=0"), "{text}");
        assert!(
            text.contains(
                "scan expected_total=unsettled unknown_roots=1 skipped_total=0 (roots may nest)"
            ),
            "{text}"
        );
        assert!(!text.contains("permission:"), "{text}");
    }

    #[test]
    fn format_model_status_lists_every_lane() {
        let lane = |detail: &str| ps_ipc::ModelLaneStatus {
            ready: true,
            enabled: true,
            detail: detail.into(),
        };
        let status = ps_ipc::ModelStatus {
            bge: lane("loaded"),
            ocr: lane("artifacts present, lazy load"),
            det: lane("artifacts present, lazy load"),
            clip: lane("loaded"),
            vlm: lane("artifacts present, lazy load"),
            asr: lane("loaded"),
        };
        let text = format_model_status(&status);
        assert!(text.starts_with("models ready 6/6"), "{text}");
        for name in ["bge", "ocr", "picodet", "clip", "vlm", "asr"] {
            assert!(text.contains(name), "{name} missing in {text}");
        }
        assert_eq!(text.matches("READY").count(), 6, "{text}");
        assert!(text.contains("loaded"), "{text}");
        assert!(!text.contains("未启用"), "{text}");
    }

    #[test]
    fn format_model_status_default_reports_no_lanes_ready() {
        let text = format_model_status(&ps_ipc::ModelStatus::default());
        assert!(text.starts_with("models ready 0/6（未启用 6）"), "{text}");
        assert_eq!(text.matches("disabled").count(), 6, "{text}");
        assert!(!text.contains("off"), "{text}");
        assert!(!text.contains("READY"), "{text}");
    }

    #[test]
    fn format_model_status_separates_disabled_from_not_ready() {
        let ready = |enabled: bool, detail: &str| ps_ipc::ModelLaneStatus {
            ready: false,
            enabled,
            detail: detail.into(),
        };
        let status = ps_ipc::ModelStatus {
            bge: ps_ipc::ModelLaneStatus {
                ready: true,
                enabled: true,
                detail: "已装载".into(),
            },
            ocr: ready(false, "未启用（可在设置开启）"),
            det: ready(true, "工件就绪，按需装载"),
            clip: ready(true, "CLIP工件缺失"),
            vlm: ready(false, "未启用（可在设置开启）"),
            asr: ps_ipc::ModelLaneStatus {
                ready: true,
                enabled: true,
                detail: "已装载".into(),
            },
        };
        let text = format_model_status(&status);
        assert!(text.starts_with("models ready 2/6（未启用 2）"), "{text}");
        assert_eq!(text.matches("READY").count(), 2, "{text}");
        assert_eq!(text.matches("disabled").count(), 2, "{text}");
        assert!(text.contains("CLIP工件缺失"), "{text}");
    }

    #[test]
    fn format_duplicates_lists_twin_paths() {
        let hits = vec![ps_ipc::SearchHit {
            object_id: 99,
            score: 0.0,
            kind: "duplicate".into(),
            name: "dup-b.txt".into(),
            path: "/data/dup-b.txt".into(),
            ..ps_ipc::SearchHit::default()
        }];
        let text = format_duplicates(&hits, "duplicates");
        assert!(text.contains("duplicates n=1"), "{text}");
        assert!(text.contains("obj=99 name=dup-b.txt"), "{text}");
        // duplicates carry no distance; a score column there would be noise
        assert!(!text.contains("score="), "{text}");
        // empty answer is an explicit sentence, not silence
        assert_eq!(
            format_duplicates(&[], "duplicates"),
            "no confirmed duplicates\n"
        );
        assert_eq!(format_duplicates(&[], "similar"), "no confirmed similar\n");
    }

    #[test]
    fn format_duplicate_suffix_names_every_promise_a_row_carries() {
        // A plain row carries nothing, so it stays silent.
        assert_eq!(
            format_duplicate_suffix(&ps_ipc::SearchHit::default()),
            String::new()
        );
        // A similar-only row must still print its census: the GUI badge and
        // the expansion both key off it, and a probe cannot see it otherwise.
        let similar_only = ps_ipc::SearchHit {
            similar: 1,
            ..ps_ipc::SearchHit::default()
        };
        assert_eq!(
            format_duplicate_suffix(&similar_only),
            " duplicates=0 samples=0 similar=1"
        );
        let grouped = ps_ipc::SearchHit {
            duplicates: 2,
            group_token: Some([0xAB; 32]),
            duplicate_sample: vec![ps_ipc::GroupSample {
                object_id: 7,
                name: "a.txt".into(),
                path: "/x/a.txt".into(),
            }],
            similar: 1,
            ..ps_ipc::SearchHit::default()
        };
        let text = format_duplicate_suffix(&grouped);
        assert!(text.contains("duplicates=2 samples=1 similar=1"), "{text}");
        assert!(text.contains("group=abab"), "{text}");
        assert!(text.contains("also=a.txt@/x/a.txt"), "{text}");
    }

    #[test]
    fn format_similar_prints_distance_and_empty_sentence() {
        let hits = vec![ps_ipc::SearchHit {
            object_id: 7,
            score: 2.0,
            kind: "video-similar".into(),
            name: "re-encode.mkv".into(),
            path: "/v/re-encode.mkv".into(),
            ..ps_ipc::SearchHit::default()
        }];
        let text = format_similar(&hits, "video-similar");
        assert!(text.contains("video-similar n=1"), "{text}");
        assert!(
            text.contains("score=2 obj=7 name=re-encode.mkv path=/v/re-encode.mkv"),
            "{text}"
        );
        assert_eq!(
            format_similar(&[], "video-similar"),
            "no confirmed video-similar\n"
        );
    }

    #[test]
    fn format_photo_dupes_pairs_and_flattened_halves() {
        let hit = |id: u64, score: f64, name: &str, path: &str| ps_ipc::SearchHit {
            object_id: id,
            score,
            kind: "photo-dupes".into(),
            name: name.into(),
            path: path.into(),
            ..ps_ipc::SearchHit::default()
        };
        let hits = vec![
            hit(1, 0.0, "a.jpg", "/p/a.jpg"),
            hit(2, 0.0, "b.jpg", "/p/b.jpg"),
            hit(3, 4.0, "c.jpg", "/p/c.jpg"),
            hit(4, 4.0, "d.jpg", "/p/d.jpg"),
        ];
        let text = format_photo_dupes(&hits);
        assert!(text.contains("photo-dupes pairs=2"), "{text}");
        assert!(text.contains("d=0 a.jpg  <->  b.jpg"), "{text}");
        assert!(text.contains("d=4 c.jpg  <->  d.jpg"), "{text}");
        assert!(text.contains("/p/c.jpg  <->  /p/d.jpg"), "{text}");
        // odd halves (server contract violation) never panic, stay silent
        let odd = vec![hit(1, 0.0, "a.jpg", "/p/a.jpg")];
        assert_eq!(format_photo_dupes(&odd), "no suspected photo duplicates\n");
    }

    #[test]
    fn format_photo_metadata_prints_score_and_empty_sentence() {
        let hits = vec![ps_ipc::SearchHit {
            object_id: 7,
            score: 42.4,
            kind: "photo-metadata".into(),
            name: "摩托车.jpg".into(),
            path: "/photos/摩托车.jpg".into(),
            ..ps_ipc::SearchHit::default()
        }];
        let text = format_photo_metadata(&hits);
        assert!(text.contains("photo-metadata n=1"), "{text}");
        assert!(text.contains("score=42 obj=7 name=摩托车.jpg"), "{text}");
        assert_eq!(
            format_photo_metadata(&[]),
            "no photos matching metadata filters\n"
        );
    }

    #[test]
    fn hierarchy_command_parses_query_and_row_cap() {
        let cli = Cli::try_parse_from(["ps", "hierarchy", "斑马", "照片"]).expect("hierarchy");
        let Command::Hierarchy { ref query, top_k } = cli.command else {
            panic!("hierarchy command expected");
        };
        assert_eq!(query.join(" "), "斑马 照片");
        assert_eq!(top_k, 10, "row cap defaults to 10");

        let cli = Cli::try_parse_from(["ps", "hierarchy", "摩托车", "--top-k", "10000"])
            .expect("hierarchy row cap");
        let Command::Hierarchy { ref query, top_k } = cli.command else {
            panic!("hierarchy command expected");
        };
        assert_eq!(query.join(" "), "摩托车");
        assert_eq!(top_k, 10_000, "the search-family Top-K ceiling parses");
    }

    #[test]
    fn format_hierarchy_dirs_rows_zero_and_root_projection() {
        // No directories: header-only row, count 0 (never a bare empty reply).
        let empty = format_hierarchy_dirs(3, "不存在", &[]);
        assert_eq!(empty, "generation=3 query=\"不存在\" dirs=0\n");

        let dirs = vec![
            ps_ipc::HierarchyDir {
                path: "/照片/二〇二四".into(),
                max_score: 0.875,
                hits: 3,
            },
            ps_ipc::HierarchyDir {
                path: String::new(),
                max_score: 0.5,
                hits: 1,
            },
            ps_ipc::HierarchyDir {
                path: "/a\nb".into(),
                max_score: 0.25,
                hits: u32::MAX,
            },
            ps_ipc::HierarchyDir {
                path: "/c\rd".into(),
                max_score: 0.125,
                hits: 1,
            },
        ];
        let text = format_hierarchy_dirs(7, "斑马", &dirs);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines.len(),
            5,
            "one control character per path cannot split a row: {text}"
        );
        assert_eq!(lines[0], "generation=7 query=\"斑马\" dirs=4");
        assert_eq!(lines[1], "[1]   0.8750 hits=3    /照片/二〇二四");
        assert_eq!(lines[2], "[2]   0.5000 hits=1    .");
        assert_eq!(lines[3], "[3]   0.2500 hits=4294967295 /a b");
        assert_eq!(lines[4], "[4]   0.1250 hits=1    /c d");
    }

    #[test]
    fn evidence_line_renders_the_v30_section_label_and_omits_it_when_absent() {
        let without = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.to_string(),
            snippet: "第一章".into(),
            ..Default::default()
        };
        assert_eq!(
            format_evidence_line(Some(without)),
            "      [正文] \"第一章\"\n"
        );

        let with = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.to_string(),
            snippet: "第一章".into(),
            section: Some("chapter-2:初".into()),
            extra_matches: 3,
            ..Default::default()
        };
        assert_eq!(
            format_evidence_line(Some(with)),
            "      [正文] \"第一章\" 章节 chapter-2:初 另有 3 处匹配\n"
        );
    }
    #[test]
    fn evidence_line_prefers_typed_page_and_slide_locators_over_section() {
        // Both typed locators present: page wins, and the free-form section
        // label is suppressed so one hit never prints two positions.
        let both = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.to_string(),
            snippet: "第一页".into(),
            page_no: Some(17),
            slide_no: Some(4),
            section: Some("chapter-2:初雪".into()),
            extra_matches: 1,
            ..Default::default()
        };
        assert_eq!(
            format_evidence_line(Some(both)),
            "      [正文] \"第一页\" 第 17 页 另有 1 处匹配\n"
        );

        let slide_only = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.to_string(),
            slide_no: Some(4),
            ..Default::default()
        };
        assert_eq!(
            format_evidence_line(Some(slide_only)),
            "      [正文] 第 4 张幻灯片\n"
        );

        // Zero is not a legal 1-based position; it degrades to "no locator"
        // instead of printing "第 0 页".
        let zero = ps_ipc::MatchEvidence {
            kind: ps_ipc::evidence_kind::BODY.to_string(),
            page_no: Some(0),
            slide_no: Some(0),
            ..Default::default()
        };
        assert_eq!(format_evidence_line(Some(zero)), "      [正文]\n");
    }

    #[test]
    fn parse_preview_locator_accepts_every_wire_form_and_rejects_bad_ones() {
        assert_eq!(
            parse_preview_locator("none").expect("none"),
            ps_ipc::PreviewLocator::None
        );
        assert_eq!(
            parse_preview_locator("   ").expect("blank means none"),
            ps_ipc::PreviewLocator::None
        );
        assert_eq!(
            parse_preview_locator(" NONE ").expect("case-insensitive"),
            ps_ipc::PreviewLocator::None
        );
        assert_eq!(
            parse_preview_locator("page:1").expect("page"),
            ps_ipc::PreviewLocator::Page(1)
        );
        assert_eq!(
            parse_preview_locator("Slide: 2").expect("slide"),
            ps_ipc::PreviewLocator::Slide(2)
        );
        assert_eq!(
            parse_preview_locator("section: 第一章 ").expect("section"),
            ps_ipc::PreviewLocator::Section("第一章".into())
        );
        assert!(parse_preview_locator("page:0").is_err());
        assert!(parse_preview_locator("page:-1").is_err());
        assert!(parse_preview_locator("page:x").is_err());
        assert!(parse_preview_locator("page:").is_err());
        assert!(parse_preview_locator("page").is_err());
        assert!(parse_preview_locator("body:1").is_err());
        assert!(parse_preview_locator("section:").is_err());
        assert!(parse_preview_locator("section:    ").is_err());

        let at_limit = "a".repeat(ps_ipc::MAX_PREVIEW_SECTION_LEN);
        assert_eq!(
            parse_preview_locator(&format!("section:{at_limit}")).expect("limit"),
            ps_ipc::PreviewLocator::Section(at_limit.clone())
        );
        let over_limit = "a".repeat(ps_ipc::MAX_PREVIEW_SECTION_LEN + 1);
        assert!(parse_preview_locator(&format!("section:{over_limit}")).is_err());
    }

    #[test]
    fn preview_lookup_query_keeps_the_stem_and_leading_dot_names() {
        assert_eq!(preview_lookup_query("C:\\a\\b\\report.pdf"), "report");
        assert_eq!(preview_lookup_query("D:/a/b/报告.DOCX"), "报告");
        assert_eq!(preview_lookup_query("/only/.gitignore"), ".gitignore");
        assert_eq!(preview_lookup_query("a.b.c"), "a.b");
        assert_eq!(preview_lookup_query("readme"), "readme");
        assert_eq!(preview_lookup_query("dir\\"), "dir");
        assert_eq!(preview_lookup_query("\\\\"), "");
        assert_eq!(preview_lookup_query(""), "");
    }

    #[test]
    fn preview_lookup_tokens_split_on_punctuation_and_cap_the_count() {
        assert_eq!(preview_lookup_tokens("报告"), vec!["报告".to_owned()]);
        assert_eq!(
            preview_lookup_tokens("合同--续保模型"),
            vec!["合同".to_owned(), "续保模型".to_owned()]
        );
        assert_eq!(
            preview_lookup_tokens("三化子项目-XX项目进展模板"),
            vec!["三化子项目".to_owned(), "XX项目进展模板".to_owned()]
        );
        assert_eq!(preview_lookup_tokens("a__a"), vec!["a".to_owned()]);
        assert!(preview_lookup_tokens("").is_empty());
        assert!(preview_lookup_tokens("---__ ---").is_empty());
        assert_eq!(
            preview_lookup_tokens(".gitignore"),
            vec!["gitignore".to_owned()]
        );
        let many = (0..12)
            .map(|index| format!("t{index}"))
            .collect::<Vec<_>>()
            .join("-");
        assert_eq!(
            preview_lookup_tokens(&many).len(),
            MAX_PREVIEW_LOOKUP_TOKENS
        );
    }

    #[test]
    fn preview_lookup_queries_fall_back_from_stem_to_tokens() {
        assert_eq!(
            preview_lookup_queries("C:\\a\\b\\report.pdf"),
            vec!["report".to_owned()]
        );
        assert_eq!(
            preview_lookup_queries("D:/a/合同--续保模型.docx"),
            vec![
                "合同--续保模型".to_owned(),
                "合同 续保模型".to_owned(),
                "续保模型".to_owned()
            ]
        );
        assert_eq!(
            preview_lookup_queries("/only/.gitignore"),
            vec![".gitignore".to_owned(), "gitignore".to_owned()]
        );
        assert!(preview_lookup_queries("---__.txt").is_empty());
        assert!(preview_lookup_queries("").is_empty());
    }

    #[test]
    fn preview_paths_normalize_separators_and_trim_trailing_ones() {
        assert_eq!(normalize_preview_path("C:\\a\\b\\"), "C:/a/b");
        assert_eq!(normalize_preview_path("C:/a/b"), "C:/a/b");
        assert_eq!(normalize_preview_path("  x  "), "  x  ");
        assert!(preview_paths_match("C:\\a\\b", "c:/A/B"));
        assert!(!preview_paths_match("C:\\a\\b", "C:\\a\\bc"));
        assert!(!preview_paths_match("", ""));
    }

    fn preview_hit(object_id: u64, path: &str) -> ps_ipc::SearchHit {
        ps_ipc::SearchHit {
            object_id,
            score: 0.5,
            kind: "file".into(),
            name: path.rsplit(['\\', '/']).next().unwrap_or(path).into(),
            path: path.into(),
            duplicates: 0,
            group_token: None,
            duplicate_sample: Vec::new(),
            evidence: None,
            indexed_size: Some(42),
            indexed_mtime_ms: Some(7),
            similar: 0,
        }
    }

    #[test]
    fn find_preview_copy_prefers_exact_then_case_folded() {
        let hits = vec![
            preview_hit(1, "C:\\A\\B.txt"),
            preview_hit(2, "C:\\a\\b.txt"),
        ];
        assert_eq!(
            find_preview_copy(&hits, "C:\\a\\b.txt").map(|target| target.hit.object_id),
            Some(2),
            "the exact row must beat its case-folded twin"
        );
        assert_eq!(
            find_preview_copy(&hits, "C:/a/b.txt").map(|target| target.hit.object_id),
            Some(2),
            "separator style is display noise only"
        );
        assert_eq!(
            find_preview_copy(&hits, "C:\\a\\B.txt").map(|target| target.hit.object_id),
            Some(1),
            "without an exact row the first folded row wins"
        );
        assert!(find_preview_copy(&hits, "").is_none());
        assert!(find_preview_copy(&[], "C:\\a\\b.txt").is_none());
    }

    #[test]
    fn find_preview_copy_resolves_a_folded_duplicate_sample() {
        let mut hit = preview_hit(7, "C:\\representative\\report.pdf");
        hit.duplicate_sample = vec![
            ps_ipc::GroupSample {
                object_id: 8,
                name: "report.pdf".into(),
                path: "D:\\copy-one\\report.pdf".into(),
            },
            ps_ipc::GroupSample {
                object_id: 9,
                name: "REPORT.pdf".into(),
                path: "E:\\copy-two\\REPORT.pdf".into(),
            },
        ];
        let hits = vec![hit];

        let exact = find_preview_copy(&hits, "D:\\copy-one\\report.pdf").expect("sample path");
        assert_eq!(
            exact.hit.object_id, 8,
            "the copy carries its own object id, not the representative's"
        );
        assert_eq!(exact.path, "D:\\copy-one\\report.pdf");
        assert_eq!(exact.hit.indexed_size, Some(42));
        assert_eq!(exact.hit.indexed_mtime_ms, None);

        let folded = find_preview_copy(&hits, "e:/copy-two/report.pdf").expect("folded sample");
        assert_eq!(folded.hit.object_id, 9);
        assert_eq!(
            folded.path, "E:\\copy-two\\REPORT.pdf",
            "the request path must be the copy the caller named, not the sample's folded form"
        );

        let representative =
            find_preview_copy(&hits, "C:\\representative\\report.pdf").expect("representative");
        assert_eq!(representative.path, "C:\\representative\\report.pdf");
        assert_eq!(
            representative.hit.object_id, 7,
            "naming the representative keeps the representative identity"
        );

        assert!(find_preview_copy(&hits, "F:\\absent\\report.pdf").is_none());
    }

    #[test]
    fn find_preview_copy_exact_beats_a_folded_representative() {
        let mut representative = preview_hit(3, "C:\\Case\\Report.pdf");
        representative.duplicate_sample = vec![ps_ipc::GroupSample {
            object_id: 4,
            name: "report.pdf".into(),
            path: "D:\\copy\\report.pdf".into(),
        }];
        let hits = vec![representative];

        let target = find_preview_copy(&hits, "D:\\copy\\report.pdf").expect("exact sample");
        assert_eq!(target.hit.object_id, 4);
        assert_eq!(target.path, "D:\\copy\\report.pdf");
    }

    #[test]
    fn find_preview_copy_ignores_a_sample_without_an_object_id() {
        let mut hit = preview_hit(5, "C:\\rep\\report.pdf");
        hit.duplicate_sample = vec![ps_ipc::GroupSample {
            object_id: 0,
            name: "report.pdf".into(),
            path: "D:\\copy\\report.pdf".into(),
        }];
        assert!(
            find_preview_copy(&[hit], "D:\\copy\\report.pdf").is_none(),
            "a sample with no identity cannot be previewed and must fall through"
        );
    }

    #[test]
    fn duplicate_lookup_candidates_prefers_the_named_file_and_caps_the_count() {
        let mut named = preview_hit(10, "C:\\a\\report.pdf");
        named.duplicates = 2;
        let mut other = preview_hit(11, "C:\\a\\notes.txt");
        other.duplicates = 1;
        let plain = preview_hit(12, "C:\\a\\plain.txt");
        let mut unnamed = preview_hit(13, "C:\\a\\report.pdf");
        unnamed.name = String::new();
        let hits = vec![other.clone(), named.clone(), plain, unnamed];

        assert_eq!(
            duplicate_lookup_candidates(&hits, "D:\\copy\\REPORT.pdf"),
            vec![10, 11],
            "the same-name row comes first and rows without a group are skipped"
        );
        assert_eq!(duplicate_lookup_candidates(&hits, ""), vec![11, 10]);
        assert!(duplicate_lookup_candidates(&[], "C:\\a\\report.pdf").is_empty());

        let many: Vec<ps_ipc::SearchHit> = (0..(MAX_PREVIEW_GROUP_LOOKUPS as u64 + 3))
            .map(|index| {
                let mut hit = preview_hit(index + 1, "C:\\a\\other.txt");
                hit.group_token = Some([1u8; 32]);
                hit
            })
            .collect();
        let capped = duplicate_lookup_candidates(&many, "C:\\a\\report.pdf");
        assert_eq!(capped.len(), MAX_PREVIEW_GROUP_LOOKUPS);
        assert_eq!(capped[0], 1);
    }

    #[test]
    fn find_duplicate_copy_keeps_the_copy_identity() {
        let representative = preview_hit(20, "C:\\rep\\report.pdf");
        let mut copy = preview_hit(21, "D:\\copy\\report.pdf");
        copy.indexed_size = None;
        copy.indexed_mtime_ms = None;
        let group = vec![copy];

        let target = find_duplicate_copy(&group, &representative, "d:/copy/REPORT.pdf")
            .expect("folded copy");
        assert_eq!(target.hit.object_id, 21, "the copy owns its own object id");
        assert_eq!(target.path, "D:\\copy\\report.pdf");
        assert_eq!(
            target.hit.indexed_size,
            Some(42),
            "byte-identical twins share the representative's size"
        );
        assert_eq!(
            target.hit.indexed_mtime_ms, None,
            "a copy's mtime is not the representative's"
        );
        assert!(find_duplicate_copy(&group, &representative, "E:\\absent\\report.pdf").is_none());
        assert!(find_duplicate_copy(&group, &representative, "").is_none());
    }

    #[test]
    fn group_lookup_tokens_prefers_the_named_file_and_caps_the_count() {
        let mut named = preview_hit(30, "C:\\a\\report.pdf");
        named.group_token = Some([7u8; 32]);
        let mut other = preview_hit(31, "C:\\a\\notes.txt");
        other.group_token = Some([8u8; 32]);
        let plain = preview_hit(32, "C:\\a\\plain.txt");
        let mut no_name = preview_hit(33, "C:\\a\\report.pdf");
        no_name.name = String::new();
        no_name.group_token = Some([9u8; 32]);
        let hits = vec![other, named, plain, no_name];

        assert_eq!(
            group_lookup_tokens(&hits, "D:\\copy\\REPORT.pdf"),
            vec![[7u8; 32], [8u8; 32], [9u8; 32]],
            "same-name rows come first, tokens dedupe, tokenless rows are skipped"
        );
        assert!(group_lookup_tokens(&[], "C:\\a\\report.pdf").is_empty());

        let many: Vec<ps_ipc::SearchHit> = (0..(MAX_PREVIEW_GROUP_LOOKUPS as u8 + 3))
            .map(|index| {
                let mut hit = preview_hit(u64::from(index) + 1, "C:\\a\\other.txt");
                hit.group_token = Some([index; 32]);
                hit
            })
            .collect();
        let capped = group_lookup_tokens(&many, "C:\\a\\report.pdf");
        assert_eq!(capped.len(), MAX_PREVIEW_GROUP_LOOKUPS);
        assert_eq!(capped[0], [0u8; 32]);
    }

    #[test]
    fn find_group_copy_reaches_a_copy_outside_the_sample_window() {
        let mut representative = preview_hit(40, "C:\\rep\\report.pdf");
        representative.group_token = Some([3u8; 32]);
        let mut copy = preview_hit(44, "D:\\copy\\report.pdf");
        copy.indexed_size = None;
        copy.indexed_mtime_ms = None;
        let group = vec![representative.clone(), copy];

        let target = find_group_copy(&group, "d:/copy/report.pdf", representative.indexed_size)
            .expect("copy outside the sample window");
        assert_eq!(target.hit.object_id, 44, "the copy owns its own object id");
        assert_eq!(target.path, "D:\\copy\\report.pdf");
        assert_eq!(target.hit.indexed_size, Some(42));
        assert_eq!(target.hit.indexed_mtime_ms, None);

        let own = find_group_copy(&group, "C:\\rep\\report.pdf", None).expect("representative");
        assert_eq!(own.hit.object_id, 40);
        assert_eq!(own.path, "C:\\rep\\report.pdf");

        assert!(find_group_copy(&group, "E:\\absent\\report.pdf", None).is_none());
        assert!(find_group_copy(&group, "", None).is_none());

        let mut anonymous = preview_hit(0, "D:\\copy\\report.pdf");
        anonymous.indexed_mtime_ms = None;
        assert!(
            find_group_copy(&[anonymous], "D:\\copy\\report.pdf", None).is_none(),
            "a group row without an identity cannot be previewed"
        );
    }

    #[test]
    fn format_preview_locator_spells_each_variant() {
        assert_eq!(
            format_preview_locator(&ps_ipc::PreviewLocator::None),
            "body"
        );
        assert_eq!(
            format_preview_locator(&ps_ipc::PreviewLocator::Page(3)),
            "page-3"
        );
        assert_eq!(
            format_preview_locator(&ps_ipc::PreviewLocator::Slide(2)),
            "slide-2"
        );
        assert_eq!(
            format_preview_locator(&ps_ipc::PreviewLocator::Section("一".into())),
            "section:一"
        );
    }

    #[test]
    fn format_doc_preview_renders_percentiles_and_clips_the_snippet() {
        let long = "字".repeat(DOC_PREVIEW_SNIPPET_CHARS + 5);
        let content = ps_ipc::DocumentPreviewContent {
            object_id: 0x2a,
            path: "C:\\a\\b.pdf".into(),
            status: ps_ipc::PreviewStatus::Ok,
            source: Some(ps_ipc::PreviewSource::Reparse),
            segments: vec![
                ps_ipc::DocumentPreviewSegment {
                    locator: ps_ipc::PreviewLocator::Page(3),
                    text: long,
                    geometry: None,
                },
                ps_ipc::DocumentPreviewSegment {
                    locator: ps_ipc::PreviewLocator::None,
                    text: "line1\nline2".into(),
                    geometry: None,
                },
            ],
            more_segments: 1,
        };
        let samples = [
            std::time::Duration::from_millis(30),
            std::time::Duration::from_millis(10),
            std::time::Duration::from_millis(20),
        ];
        let text = format_doc_preview(
            "C:/a/b.pdf",
            &preview_hit(0x2a, "C:/a/b.pdf"),
            &samples,
            &content,
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "one header plus one line per segment");
        assert!(lines[0].contains("object=#2a"));
        assert!(lines[0].contains("n=3"));
        assert!(lines[0].contains("p50_ms=20.000"));
        assert!(lines[0].contains("p95_ms=30.000"));
        assert!(lines[0].contains("p99_ms=30.000"));
        assert!(lines[0].contains("status=Ok"));
        assert!(lines[0].contains("source=Reparse"));
        assert!(lines[0].contains("segments=2"));
        assert!(lines[0].contains("more=1"));
        assert!(lines[1].starts_with("  [page-3] 495 bytes \""));
        assert_eq!(
            lines[1].matches('字').count(),
            DOC_PREVIEW_SNIPPET_CHARS,
            "the echoed snippet must stay bounded"
        );
        assert_eq!(lines[2], "  [body] 11 bytes \"line1 line2\"");
    }

    #[test]
    fn format_doc_preview_handles_missing_samples_and_source() {
        let content = ps_ipc::DocumentPreviewContent {
            object_id: 1,
            path: "p".into(),
            status: ps_ipc::PreviewStatus::NoText,
            source: None,
            segments: Vec::new(),
            more_segments: 0,
        };
        let text = format_doc_preview("p", &preview_hit(1, "p"), &[], &content);
        assert!(text.contains("n=0 p50_ms=0.000 p95_ms=0.000 p99_ms=0.000"));
        assert!(text.contains("status=NoText"));
        assert!(text.contains("source=-"));
        assert!(text.contains("segments=0 more=0"));
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn doc_preview_command_parses_defaults_and_overrides() {
        let cli = Cli::try_parse_from(["ps", "doc-preview", "D:/a/b.pdf"]).expect("defaults");
        match cli.command {
            Command::DocPreview {
                path,
                max_chars,
                locator,
                rounds,
                warmup,
                cancel_after_ms,
            } => {
                assert_eq!(path, "D:/a/b.pdf");
                assert_eq!(max_chars, ps_ipc::MAX_PREVIEW_CHARS);
                assert_eq!(locator, "none");
                assert_eq!(rounds, 1);
                assert_eq!(warmup, 0);
                assert_eq!(cancel_after_ms, None);
            }
            _ => panic!("doc-preview must parse into its own command"),
        }

        let cli = Cli::try_parse_from([
            "ps",
            "doc-preview",
            "D:/a/b.pdf",
            "--max-chars",
            "64",
            "--locator",
            "page:3",
            "--rounds",
            "2",
            "--warmup",
            "1",
            "--cancel-after-ms",
            "250",
        ])
        .expect("overrides");
        assert!(matches!(
            cli.command,
            Command::DocPreview {
                max_chars: 64,
                ref locator,
                rounds: 2,
                warmup: 1,
                cancel_after_ms: Some(250),
                ..
            } if locator == "page:3"
        ));
    }

    #[test]
    fn document_preview_request_carries_the_hit_identity_and_budget() {
        let hit = ps_ipc::SearchHit {
            object_id: 0x12,
            score: 1.0,
            kind: "file".into(),
            name: "b.txt".into(),
            path: "D:/a/b.txt".into(),
            duplicates: 0,
            group_token: None,
            duplicate_sample: Vec::new(),
            evidence: None,
            indexed_size: Some(10),
            indexed_mtime_ms: Some(1_700_000_000_000),
            similar: 0,
        };
        let request =
            document_preview_request(&hit, "D:/a/b.txt", &ps_ipc::PreviewLocator::Page(2), 64)
                .expect("request builds");
        match request {
            Request::DocumentPreview {
                root_id,
                object_id,
                expected_size,
                expected_mtime_ms,
                locator,
                mode,
                max_chars,
                ..
            } => {
                assert_eq!(root_id, 0, "the daemon resolves the owning root");
                assert_eq!(object_id, 0x12);
                assert_eq!(expected_size, Some(10));
                assert_eq!(expected_mtime_ms, Some(1_700_000_000_000));
                assert_eq!(locator, ps_ipc::PreviewLocator::Page(2));
                assert_eq!(mode, ps_ipc::PreviewMode::TextContext);
                assert_eq!(max_chars, 64);
            }
            other => panic!("expected DocumentPreview: {other:?}"),
        }
    }

    #[test]
    fn document_preview_request_rejects_an_unrepresentable_budget() {
        let hit = ps_ipc::SearchHit {
            object_id: 1,
            score: 1.0,
            kind: "file".into(),
            name: "b.txt".into(),
            path: "D:/a/b.txt".into(),
            duplicates: 0,
            group_token: None,
            duplicate_sample: Vec::new(),
            evidence: None,
            indexed_size: None,
            indexed_mtime_ms: None,
            similar: 0,
        };
        let too_big = usize::try_from(u64::from(u32::MAX) + 1).expect("usize fits");
        assert!(
            document_preview_request(&hit, "D:/a/b.txt", &ps_ipc::PreviewLocator::None, too_big)
                .is_err(),
            "a budget above u32 must fail instead of truncating"
        );
    }
}
