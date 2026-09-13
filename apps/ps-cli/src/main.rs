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
        /// Number of results to fetch.
        #[arg(long, default_value_t = 20)]
        top_k: usize,
    },
    /// Scan a directory tree into the ObjectIndex.
    Index { root: String },
    /// Add a business note (title body…).
    Note {
        title: String,
        #[arg(allow_hyphen_values = true, trailing_var_arg = true)]
        body: Option<String>,
    },
    /// Manage indexed source roots.
    Roots {
        #[command(subcommand)]
        action: RootsAction,
    },
    /// Report per-root incremental index status (files, reconcile flags,
    /// watcher liveness, doc counts, pending queue).
    IndexStatus,
    /// Force a full rescan of every root (drops cached per-file state so
    /// the whole extraction pipeline re-runs; test/diag lever).
    Reindex,
    /// List confirmed duplicate files of one indexed object (BLAKE3 identity).
    Duplicates {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// List near-duplicate texts of one indexed object (SimHash 64-bit).
    SimilarTo {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// List visually similar photos of one indexed object (pHash 64-bit).
    PhotoSimilar {
        root_id: u64,
        object_id: ObjectKey,
        /// Row cap; defaults to a modest 100.
        top_k: Option<usize>,
    },
    /// List all visually-similar photo pairs of one root plane
    /// (pHash 64-bit, distance ascending; pair score as [score] column).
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
    /// Invalidate all scratch/index planes and reconcile from scratch.
    Pause,
    /// Resume background indexing after a pause.
    Resume,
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
            Response::Bye => Ok("daemon stopping".into()),
            _ => bail!("unexpected response to stop"),
        },
        Command::Search { query, top_k } => {
            let joined = query.join(" ");
            if joined.is_empty() {
                bail!("empty query");
            }
            match conn.request(Request::Search {
                query: joined,
                top_k,
            })? {
                Response::SearchFound { generation, hits } => {
                    let mut out = format!("generation={generation} n={}\n", hits.len());
                    for hit in hits {
                        out.push_str(&format!(
                            "[{}] #{:x} {:>8.4} {}\n      {}\n",
                            hit.kind,
                            hit.object_id,
                            hit.score,
                            hit.name.replace('\n', " "),
                            hit.path.replace('\n', " "),
                        ));
                    }
                    Ok(out)
                }
                Response::Error { message } => bail!("search rejected: {message}"),
                _ => bail!("unexpected response to search"),
            }
        }
        Command::Index { root } => match conn.request(Request::ScanRoot { root: root.clone() })? {
            Response::ScanDone { files, root } => Ok(format!("indexed {files} files under {root}")),
            Response::Error { message } => bail!("scan rejected: {message}"),
            _ => bail!("unexpected response to index"),
        },
        Command::Note { title, body } => {
            match conn.request(Request::PutNote {
                title,
                body: body.unwrap_or_default(),
            })? {
                Response::NoteStored { id } => Ok(format!("note #{id} stored")),
                Response::Error { message } => bail!("note rejected: {message}"),
                _ => bail!("unexpected response to note"),
            }
        }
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
        Command::SimilarTo {
            root_id,
            object_id,
            top_k,
        } => match conn.request(Request::SimilarTo {
            root_id,
            object_id: object_id.value(),
            top_k: top_k.unwrap_or(100),
        })? {
            Response::SimilarList { hits, .. } => Ok(format_duplicates(&hits, "similar")),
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
            Response::PhotoSimilarList { hits, .. } => {
                Ok(format_duplicates(&hits, "photo-similar"))
            }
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
            Response::VideoSimilarList { hits, .. } => {
                Ok(format_duplicates(&hits, "video-similar"))
            }
            Response::Error { message } => bail!("video-similar rejected: {message}"),
            _ => bail!("unexpected response to video-similar"),
        },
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

fn format_index_status(status: &ps_ipc::IndexStatus) -> String {
    let mut out = format!(
        "index paused={} object_docs={} content_docs={} pending={}\n",
        status.paused, status.object_docs, status.content_docs, status.pending_changes
    );
    let total_denied: u64 = status
        .roots
        .iter()
        .map(|root| root.permission_denied_skipped)
        .sum();
    for root in &status.roots {
        out.push_str(&format!(
            "#{} \u{21bb}{} \u{1F916}{} files={} denied={} hashes={}c/{}r path={}\n",
            root.id,
            if root.needs_reconcile { "yes" } else { "no" },
            if root.watcher_alive { "up" } else { "--" },
            root.indexed_files,
            root.permission_denied_skipped,
            root.hash_computes,
            root.hash_reuses,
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

fn format_duplicates(hits: &[ps_ipc::SearchHit], label: &str) -> String {
    if hits.is_empty() {
        return format!("no confirmed {label}\n");
    }
    let mut out = format!("{label} n={}\n", hits.len());
    for hit in hits {
        out.push_str(&format!(
            "obj={} name={} path={}\n",
            hit.object_id, hit.name, hit.path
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
            }],
            object_docs: 41_997,
            content_docs: 100_000,
            pending_changes: 12,
            paused: true,
        };
        let text = format_index_status(&status);
        assert!(text.contains("paused=true"), "{text}");
        assert!(text.contains("pending=12"), "{text}");
        assert!(
            text.contains(
                "#3 \u{21bb}yes \u{1F916}-- files=41997 denied=7 hashes=34c/12r path=/sync/tax"
            ),
            "{text}"
        );
        assert!(text.contains("denied=7"), "{text}");
        assert!(text.contains("permission: 7 entries skipped"), "{text}");
        assert!(text.contains(permission_fix_hint()), "{text}");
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
            }],
            object_docs: 5,
            content_docs: 5,
            pending_changes: 0,
            paused: false,
        };
        let text = format_index_status(&status);
        assert!(text.contains("denied=0"), "{text}");
        assert!(!text.contains("permission:"), "{text}");
    }

    #[test]
    fn format_duplicates_lists_twin_paths() {
        let hits = vec![ps_ipc::SearchHit {
            object_id: 99,
            score: 0.0,
            kind: "duplicate".into(),
            name: "dup-b.txt".into(),
            path: "/data/dup-b.txt".into(),
        }];
        let text = format_duplicates(&hits, "duplicates");
        assert!(text.contains("duplicates n=1"), "{text}");
        assert!(text.contains("obj=99 name=dup-b.txt"), "{text}");
        // empty answer is an explicit sentence, not silence
        assert_eq!(
            format_duplicates(&[], "duplicates"),
            "no confirmed duplicates\n"
        );
        assert_eq!(format_duplicates(&[], "similar"), "no confirmed similar\n");
    }

    #[test]
    fn format_photo_dupes_pairs_and_flattened_halves() {
        let hit = |id: u64, score: f64, name: &str, path: &str| ps_ipc::SearchHit {
            object_id: id,
            score,
            kind: "photo-dupes".into(),
            name: name.into(),
            path: path.into(),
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
}
