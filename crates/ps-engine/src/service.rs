//! Scan → ObjectIndex ingestion (Batch 1A/1C bridge).
//!
//! Streams scanner output into `apply_batch` chunks so memory stays bounded
//! for 1M-file roots (no O(n) doc buffering).

use std::collections::HashMap;

use ps_fs::{ScanVisitor, ScannedFile};
use ps_search::backend::{IndexOp, LexicalField, SearchBackend, SearchDoc};

const INGEST_CHUNK: usize = 2_000;

pub struct IndexIngestVisitor<'a, B: SearchBackend> {
    backend: &'a B,
    pending: Vec<IndexOp>,
    files_seen: u64,
}

impl<'a, B: SearchBackend> IndexIngestVisitor<'a, B> {
    pub fn new(backend: &'a B) -> Self {
        Self {
            backend,
            pending: Vec::with_capacity(INGEST_CHUNK),
            files_seen: 0,
        }
    }

    pub fn flush(&mut self) -> Result<(), ps_search::backend::LexicalError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.backend.apply_batch(&self.pending)?;
        self.pending.clear();
        Ok(())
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
        self.pending.push(IndexOp::Upsert(SearchDoc {
            object_id: ps_search::ObjectId(crate::path_object_id(&file.path)),
            fields,
        }));
        self.files_seen += 1;
        if self.pending.len() >= INGEST_CHUNK {
            self.flush().is_ok()
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, path_object_id};
    use ps_ipc::{Request, Response};
    use std::fs;
    use std::path::PathBuf;

    fn tmp_engine(name: &str) -> (Engine, PathBuf) {
        let data = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-engine")
            .join(format!(
                "{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        fs::create_dir_all(&data).unwrap();
        let engine = Engine::open(&data).unwrap();
        (engine, data)
    }

    #[test]
    fn scan_then_search_files_and_notes() {
        let (engine, _dir) = tmp_engine("scan-search");
        let corpus = data_tmp();
        fs::write(corpus.join("报表摩托车.xlsx"), b"x").unwrap();
        fs::create_dir_all(corpus.join("sub 电梯")).unwrap();
        fs::write(corpus.join("sub 电梯").join("readme.md"), b"x").unwrap();

        let response = engine.handle(Request::ScanRoot {
            root: corpus.to_string_lossy().into_owned(),
        });
        let files = match response {
            Response::ScanDone { files, .. } => files,
            other => panic!("{other:?}"),
        };
        assert_eq!(files, 2);

        let note = engine.handle(Request::PutNote {
            title: "摩托车比赛笔记".into(),
            body: "关于摩托车比赛的记录".into(),
        });
        let Response::NoteStored { id: 1 } = note else {
            panic!("{note:?}")
        };

        // numeric: hit note + indexed file
        let hits = expect_hits(engine.handle(Request::Search {
            query: "摩托车".into(),
            top_k: 10,
        }));
        assert!(hits.iter().any(|h| h.kind == "note"));
        assert!(hits.iter().any(|h| h.name.contains("报表摩托车.xlsx")));

        // path phrase: subfolder file reachable
        let hits = expect_hits(engine.handle(Request::Search {
            query: "readme".into(),
            top_k: 5,
        }));
        assert!(hits.iter().any(|h| h.name == "readme.md"));

        // empty/invalid requests rejected through the wire surface
        let empty = engine.handle(Request::Search {
            query: String::new(),
            top_k: 5,
        });
        assert!(matches!(empty, Response::Error { .. }));
    }

    #[test]
    fn stable_ids_across_rescan() {
        let (engine, _dir) = tmp_engine("stable-ids");
        let corpus = data_tmp();
        fs::write(corpus.join("alpha.txt"), b"a").unwrap();
        let _scanned = engine.handle(Request::ScanRoot {
            root: corpus.to_string_lossy().into_owned(),
        });
        let first = expect_hits(engine.handle(Request::Search {
            query: "alpha".into(),
            top_k: 5,
        }));
        let id_first = first[0].object_id;
        assert_eq!(id_first, path_object_id(&corpus.join("alpha.txt")));
        // rescan: same path → upsert with same id, no duplicates
        let _scanned = engine.handle(Request::ScanRoot {
            root: corpus.to_string_lossy().into_owned(),
        });
        let second = expect_hits(engine.handle(Request::Search {
            query: "alpha".into(),
            top_k: 5,
        }));
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].object_id, id_first);
    }

    fn expect_hits(response: Response) -> Vec<ps_ipc::SearchHit> {
        match response {
            Response::SearchFound { hits, .. } => hits,
            other => panic!("expected hits, got {other:?}"),
        }
    }

    fn data_tmp() -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-engine-corpus")
            .join(format!(
                "{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
