//! ps-engine: engine-side orchestration. Owns the ObjectIndex (Tantivy),
//! business notes projection, and the bounded request dispatch surface used
//! by daemon/CLI/GUI (authority doc §33/§34).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ps_ipc::{PROTOCOL_MAJOR, PROTOCOL_MINOR, Request, Response, SearchHit};
use ps_search::backend::{IndexOp, LexicalField, LexicalRequest};
use ps_search::{QueryCoordinator, QueryGovernor, SearchBackend, SearchDoc, TantivyBackend};

pub mod service;

pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Marker disambiguates note object-ids from file object-ids.
const NOTE_ID_PREFIX: u64 = 0x4E65_7465_0000_0000; // "Nete"

/// Stable ObjectId derivation from a physical path (doc §34: identity is the
/// physical path, hashed over raw OsStr bytes — never a lossy display string).
#[must_use]
pub fn path_object_id(path: &Path) -> u64 {
    // OsStr::as_encoded_bytes is an inherent method on all platforms:
    // raw bytes identity is platform-dependent but stable per-platform.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[must_use]
pub fn note_object_id(note_id: i64) -> u64 {
    NOTE_ID_PREFIX | u64::try_from(note_id).unwrap_or(u64::MAX)
}

const fn kind_of(object_id: u64) -> &'static str {
    if object_id & NOTE_ID_PREFIX == NOTE_ID_PREFIX {
        "note"
    } else {
        "file"
    }
}

pub struct Engine {
    started: Instant,
    coordinator: QueryCoordinator<TantivyBackend>,
    business_path: PathBuf,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("version", &ENGINE_VERSION)
            .field("uptime_ms", &self.uptime_ms())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Opens (creating as needed) the engine planes under `data_dir`.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        let index_dir = data_dir.join("object-index");
        let business_path = data_dir.join("business").join("business.db");
        std::fs::create_dir_all(&index_dir).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(data_dir.join("business")).map_err(|e| e.to_string())?;
        let backend = TantivyBackend::open(&index_dir).map_err(|e| e.to_string())?;
        let coordinator = QueryCoordinator::new(backend, QueryGovernor::conservative())?;
        let engine = Self {
            started: Instant::now(),
            coordinator,
            business_path,
        };
        engine.reload_notes()?;
        Ok(engine)
    }

    #[must_use]
    pub const fn version() -> &'static str {
        ENGINE_VERSION
    }

    #[must_use]
    pub fn uptime_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    #[must_use]
    pub fn uptime_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    fn note_doc(note_id: i64, title: &str, body: &str) -> SearchDoc {
        let mut fields = HashMap::with_capacity(4);
        fields.insert(LexicalField::Name, title.to_owned());
        fields.insert(LexicalField::Body, body.to_owned());
        fields.insert(LexicalField::Path, "notes://".to_owned());
        fields.insert(LexicalField::Extension, String::new());
        SearchDoc {
            object_id: ps_search::ObjectId(note_object_id(note_id)),
            fields,
        }
    }

    fn reload_notes(&self) -> Result<(), String> {
        let store =
            ps_business::BusinessStore::open(&self.business_path).map_err(|e| e.to_string())?;
        let notes = store.list_notes().map_err(|e| e.to_string())?;
        let ops: Vec<IndexOp> = notes
            .iter()
            .map(|note| IndexOp::Upsert(Self::note_doc(note.id, &note.title, &note.body)))
            .collect();
        if !ops.is_empty() {
            let chunk = 2_000;
            for batch in ops.chunks(chunk) {
                self.coordinator
                    .backend()
                    .apply_batch(batch)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn scan_root(&self, root: &str) -> Result<u64, String> {
        let root_path = PathBuf::from(root);
        let mut ingest = service::IndexIngestVisitor::new(self.coordinator.backend());
        let summary = ps_fs::scan_tree(&root_path, &ps_fs::ScanLimits::default(), &mut ingest)
            .map_err(|e| e.to_string())?;
        ingest.flush().map_err(|e| e.to_string())?;
        Ok(summary.files_visited)
    }

    fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchHit>, String> {
        let mut boosts = HashMap::new();
        boosts.insert(LexicalField::Name, 5.0f64);
        let request = LexicalRequest {
            query: query.to_owned(),
            top_k,
            boosts,
            filters: Vec::new(),
        };
        let result = self
            .coordinator
            .execute(&request)
            .map_err(|e| e.to_string())?;
        Ok(result
            .hits
            .into_iter()
            .map(|hit| SearchHit {
                object_id: hit.object_id.0,
                score: hit.score,
                kind: kind_of(hit.object_id.0).to_owned(),
                name: hit.name,
                path: hit.path,
            })
            .collect())
    }

    fn put_note(&self, title: &str, body: &str) -> Result<i64, String> {
        let store =
            ps_business::BusinessStore::open(&self.business_path).map_err(|e| e.to_string())?;
        let note_id = store.add_note(title, body).map_err(|e| e.to_string())?;
        self.coordinator
            .backend()
            .apply_batch(&[IndexOp::Upsert(Self::note_doc(note_id, title, body))])
            .map_err(|e| e.to_string())?;
        Ok(note_id)
    }

    #[must_use]
    pub fn handle(&self, request: Request) -> Response {
        if let Err(validation) = request.validate() {
            return Response::Error {
                message: format!("invalid request: {validation:?}"),
            };
        }
        match request {
            Request::Ping { client_version } => {
                tracing::debug!(client_version = %client_version, "ping");
                Response::Pong {
                    server_version: ENGINE_VERSION.to_owned(),
                    protocol_major: PROTOCOL_MAJOR,
                    protocol_minor: PROTOCOL_MINOR,
                }
            }
            Request::Status => Response::Status {
                server_version: ENGINE_VERSION.to_owned(),
                uptime_ms: self.uptime_ms(),
            },
            Request::Shutdown => {
                tracing::debug!("shutdown requested");
                Response::Bye
            }
            Request::Search { query, top_k } => match self.search(&query, top_k) {
                Ok(hits) => Response::SearchFound {
                    generation: self
                        .coordinator
                        .backend()
                        .stats()
                        .map_or(0, |stats| stats.generation_id),
                    hits,
                },
                Err(e) => Response::Error { message: e },
            },
            Request::ScanRoot { root } => match self.scan_root(&root) {
                Ok(files) => Response::ScanDone { files, root },
                Err(e) => Response::Error { message: e },
            },
            Request::PutNote { title, body } => match self.put_note(&title, &body) {
                Ok(id) => Response::NoteStored { id },
                Err(e) => Response::Error { message: e },
            },
        }
    }
}
