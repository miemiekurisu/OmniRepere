//! Tantivy-backed SearchBackend — Candidate A of the Batch 0E bake-off.
//!
//! Field layout (authority doc §20.2):
//! - `name`/`path`: simple word tokenizer (phrase-capable), stored
//! - `name_n`/`path_n`: ngram(1..=8) tokenizer (prefix/substring-capable)
//! - `extension`: raw single-term filter field, stored
//! - `body`: simple word tokenizer, index-only (large text lives in TextStore)
//!
//! Query routing:
//! - single token → Should(term(simple), term(ngram)) per field
//! - latin multi-token → PhraseQuery over simple fields (contiguous words)
//! - non-ASCII (CJK/cyrillic) in query → concatenated substring TermQuery
//!   over ngram fields (loose match; locked in ADR-SEARCH-001)
//! - filters always AND onto the main query
//! - top_k == 0 or empty query → empty result without touching the engine

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, BoostQuery, Occur, PhraseQuery, Query, TermQuery};
use tantivy::schema::{
    IndexRecordOption, NumericOptions, Schema, SchemaBuilder, TextFieldIndexing, TextOptions,
    Value as _,
};
use tantivy::tokenizer::{
    LowerCaser, NgramTokenizer, RemoveLongFilter, SimpleTokenizer, TextAnalyzer,
};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Term};

use crate::backend::{
    CommitToken, CompactBudget, IndexOp, LexicalError, LexicalField, LexicalHit, LexicalRequest,
    LexicalResult, LexicalTopK, MAX_BATCH_OPS, MAX_TOP_K, SearchBackend, SearchDoc, SearchStats,
};
use crate::memory_backend::tokenize;
use crate::{ObjectId, SegmentId};

fn engine_error(err: impl std::fmt::Display) -> LexicalError {
    LexicalError::Backend(err.to_string())
}

fn simple_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(SimpleTokenizer::default())
        .filter(RemoveLongFilter::limit(64))
        .filter(LowerCaser)
        .build()
}

/// Body tokenizer: literally the reference contract (`memory_backend::
/// tokenize_spans`) — ASCII word runs + one token per CJK char. CJK runs
/// must index per-char or phrase queries over zh content can never match
/// (`zebra 斑马 0.87` → tokens [zebra][斑][马][0][87]).
#[derive(Clone, Default)]
struct ListNodeTokenizer;

struct ListNodeTokenStream {
    tokens: Vec<(String, usize, usize)>,
    position: usize,
    index: usize,
    token: tantivy::tokenizer::Token,
}

impl tantivy::tokenizer::Tokenizer for ListNodeTokenizer {
    type TokenStream<'a> = ListNodeTokenStream;
    fn token_stream<'a>(&mut self, text: &'a str) -> Self::TokenStream<'a> {
        ListNodeTokenStream {
            tokens: crate::memory_backend::tokenize_spans(text),
            position: 0,
            index: 0,
            token: tantivy::tokenizer::Token::default(),
        }
    }
}

impl tantivy::tokenizer::TokenStream for ListNodeTokenStream {
    fn advance(&mut self) -> bool {
        if self.index >= self.tokens.len() {
            return false;
        }
        let (text, from, to) = &self.tokens[self.index];
        self.token.position = self.position;
        self.position += 1;
        self.token.offset_from = *from;
        self.token.offset_to = *to;
        self.token.text.clear();
        self.token.text.push_str(text);
        self.index += 1;
        true
    }

    fn token(&self) -> &tantivy::tokenizer::Token {
        &self.token
    }

    fn token_mut(&mut self) -> &mut tantivy::tokenizer::Token {
        &mut self.token
    }
}

fn register_tokenizers(index: &Index) {
    index.tokenizers().register("ps_simple", simple_analyzer());
    index.tokenizers().register(
        "ps_body",
        TextAnalyzer::builder(ListNodeTokenizer)
            .filter(RemoveLongFilter::limit(64))
            .build(),
    );
    // all_ngrams errs only when min > max; 1 <= 8 is a compile-time fact.
    // LowerCaser matches the query-side tokenize() contract: mixed-case
    // names ("TV26") must be found by lowercase substring queries.
    if let Ok(ngrams) = NgramTokenizer::all_ngrams(1, 8) {
        index.tokenizers().register(
            "ps_ngram",
            TextAnalyzer::builder(ngrams).filter(LowerCaser).build(),
        );
    }
}

struct SchemaHolder {
    object_id: tantivy::schema::Field,
    parent_id: tantivy::schema::Field,
    name: tantivy::schema::Field,
    name_n: tantivy::schema::Field,
    path: tantivy::schema::Field,
    path_n: tantivy::schema::Field,
    extension: tantivy::schema::Field,
    body: tantivy::schema::Field,
    section: tantivy::schema::Field,
}

fn build_schema() -> (Schema, SchemaHolder) {
    let word_indexing = TextFieldIndexing::default()
        .set_tokenizer("ps_simple")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let ngram_indexing = TextFieldIndexing::default()
        .set_tokenizer("ps_ngram")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let raw_indexing = TextFieldIndexing::default()
        .set_tokenizer("raw")
        .set_index_option(IndexRecordOption::Basic);
    let body_indexing = TextFieldIndexing::default()
        .set_tokenizer("ps_body")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let numeric: NumericOptions = NumericOptions::default().set_indexed().set_stored();
    let stored_text: TextOptions = TextOptions::default()
        .set_stored()
        .set_indexing_options(word_indexing.clone());
    let body_text: TextOptions = TextOptions::default().set_indexing_options(body_indexing.clone());
    let ngram_text: TextOptions = TextOptions::default().set_indexing_options(ngram_indexing);
    let string_stored: TextOptions = TextOptions::default()
        .set_stored()
        .set_indexing_options(raw_indexing);
    let mut builder = SchemaBuilder::default();
    let object_id = builder.add_u64_field("object_id", numeric.clone());
    // parent_id: owning object for content-segment docs; stored for hit
    // folding, indexed only for completeness of delete-free semantics.
    let parent_id = builder.add_u64_field("parent_id", numeric.clone());
    let name = builder.add_text_field("name", stored_text.clone());
    let name_n = builder.add_text_field("name_n", ngram_text.clone());
    let path = builder.add_text_field("path", stored_text.clone());
    let path_n = builder.add_text_field("path_n", ngram_text);
    let extension = builder.add_text_field("extension", string_stored);
    let body = builder.add_text_field("body", body_text.clone());
    // 4C section label (doc §71 "Book → Chapter", "Movie → Scene"):
    // `chapter-2:初雪` / `scene-3` — word-tokenized, indexed, UNSTORED
    // (labels are derivable; only hits need them at query time).
    let section = builder.add_text_field("section", body_text.clone());
    (
        builder.build(),
        SchemaHolder {
            object_id,
            parent_id,
            name,
            name_n,
            path,
            path_n,
            extension,
            body,
            section,
        },
    )
}

/// Open guard (doc §35 ContentIndex schema evolution): Index::open keeps
/// the STORED meta.json schema while our holder ids come from THIS
/// build — a mismatch would silently write documents into misaligned
/// fields. Every holder field must resolve to its own name in the
/// stored schema (positional schema means identical field order +
/// count; a pre-4C index lacks `section` and fails this check with a
/// typed message).
fn ensure_schema_matches(stored: &Schema, holder: &SchemaHolder) -> LexicalResult<()> {
    let expectations: [(tantivy::schema::Field, &str); 9] = [
        (holder.object_id, "object_id"),
        (holder.parent_id, "parent_id"),
        (holder.name, "name"),
        (holder.name_n, "name_n"),
        (holder.path, "path"),
        (holder.path_n, "path_n"),
        (holder.extension, "extension"),
        (holder.body, "body"),
        (holder.section, "section"),
    ];
    for (field, expected) in expectations {
        // this tantivy release returns `&str` (panics on unknown field —
        // holder ids come from THIS build, so the slot always exists)
        if stored.get_field_name(field) != expected {
            return Err(LexicalError::Backend(format!(
                "stored index schema incompatible with this build (expected field `{expected}` at its slot; likely an older search-schema without the 4C `section` field) — rebuild/reindex required"
            )));
        }
    }
    Ok(())
}

pub struct TantivyBackend {
    schema: SchemaHolder,
    index: Index,
    writer: Option<Mutex<IndexWriter>>,
    reader: IndexReader,
    generation: AtomicU64,
    /// Set when a commit failed: the writer's worker threads are unreliable
    /// afterwards (later add_document calls may be silently dropped), so
    /// every apply_batch recreates the writer once before queueing.
    poisoned: AtomicBool,
}

/// Memory budget for the tantivy writer and for writer resurrections.
const WRITER_BUDGET: usize = 24 * 1024 * 1024;
/// 2 writer threads: upstream reports Windows commit PermissionDenied races
/// (quickwit-oss/tantivy#587, #2647, #2847) kick in between 4 and 8 threads;
/// 2 stays green in sustained multi-commit runs and keeps ingest fast.
const WRITER_THREADS: usize = 2;
/// Bounded resurrection schedule: attempts with exponential backoff
/// 250ms*2^k over 8 retries ≈ 63.75s worst case before surfacing an error.
const WRITER_REBUILD_ATTEMPTS: u32 = 8;
const WRITER_REBACKOFF_BASE_MS: u64 = 250;

impl SchemaHolder {
    /// (word field, ngram flank field) for a contract field.
    fn pair(&self, field: LexicalField) -> (tantivy::schema::Field, tantivy::schema::Field) {
        match field {
            LexicalField::Name => (self.name, self.name_n),
            LexicalField::Path => (self.path, self.path_n),
            LexicalField::Extension => (self.extension, self.extension),
            LexicalField::Body => (self.body, self.body),
            LexicalField::Section => (self.section, self.section),
        }
    }
}

fn term_of(field: tantivy::schema::Field, text: &str) -> Term {
    Term::from_field_text(field, text)
}

fn term_query(field: tantivy::schema::Field, text: &str) -> Box<dyn Query> {
    Box::new(TermQuery::new(
        term_of(field, text),
        IndexRecordOption::WithFreqs,
    ))
}

fn phrase_query(field: tantivy::schema::Field, tokens: &[String]) -> Box<dyn Query> {
    Box::new(PhraseQuery::new(
        tokens.iter().map(|tk| term_of(field, tk)).collect(),
    ))
}

fn has_non_ascii(tokens: &[String]) -> bool {
    tokens.iter().any(|tk| !tk.is_ascii())
}

/// Per-field OR clause with the caller's boost folded in. Clause respects
/// per-field capabilities: Extension is a raw single-term filter (no
/// phrase/positions); Body is word-level only; Name/Path have dual simple
/// (phrase-capable) + ngram (substring/prefix) fields.
fn field_clause(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    field: LexicalField,
    tokens: &[String],
) -> Option<(Occur, Box<dyn Query>)> {
    let (word_field, ngram_field) = schema.pair(field);
    let boost = request.boosts.get(&field).copied().unwrap_or(1.0);
    let inner: Box<dyn Query> = match tokens.len() {
        1 => match field {
            LexicalField::Extension => term_query(word_field, &tokens[0]),
            LexicalField::Body | LexicalField::Section => term_query(word_field, &tokens[0]),
            LexicalField::Name | LexicalField::Path => Box::new(BooleanQuery::new(vec![
                (Occur::Should, term_query(word_field, &tokens[0])),
                (Occur::Should, term_query(ngram_field, &tokens[0])),
            ]
                as Vec<(Occur, Box<dyn Query>)>)),
        },
        _ if has_non_ascii(tokens) => {
            // Loose substring rule (ADR-SEARCH-001): concatenated tokens
            // over the ngram flank; body indexes per-CJK-char tokens, so
            // the phrase keeps char adjacency and matches substrings the
            // way the reference contract does.
            match field {
                LexicalField::Extension => return None, // raw field, no CJK words
                LexicalField::Body | LexicalField::Section => phrase_query(word_field, tokens),
                LexicalField::Name | LexicalField::Path => {
                    let concat = tokens.concat();
                    Box::new(BooleanQuery::new(vec![
                        (Occur::Should, term_query(ngram_field, &concat)),
                        (Occur::Should, term_query(word_field, &concat)),
                    ]
                        as Vec<(Occur, Box<dyn Query>)>))
                }
            }
        }
        _ => match field {
            // contiguous word phrase only on phrase-capable fields
            LexicalField::Extension => return None,
            LexicalField::Name
            | LexicalField::Path
            | LexicalField::Body
            | LexicalField::Section => phrase_query(word_field, tokens),
        },
    };
    Some((
        Occur::Should,
        Box::new(BoostQuery::new(inner, boost as f32)),
    ))
}

/// (main OR-clause) AND (filters)
fn root_query(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    tokens: &[String],
) -> Option<Box<dyn Query>> {
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for field in [
        LexicalField::Name,
        LexicalField::Path,
        LexicalField::Extension,
        LexicalField::Body,
        LexicalField::Section,
    ] {
        if let Some(clause) = field_clause(schema, request, field, tokens) {
            clauses.push(clause);
        }
    }
    if clauses.is_empty() {
        return None;
    }
    let main = BooleanQuery::new(clauses);
    let mut root: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, Box::new(main))];
    for filter in &request.filters {
        let (field, _) = schema.pair(filter.field);
        root.push((Occur::Must, term_query(field, &filter.value)));
    }
    Some(Box::new(BooleanQuery::new(root)))
}

fn build_document(schema: &SchemaHolder, doc_data: &SearchDoc) -> tantivy::TantivyDocument {
    let mut document = tantivy::TantivyDocument::default();
    document.add_u64(schema.object_id, doc_data.object_id.0);
    if let Some(parent) = doc_data.parent_object_id {
        document.add_u64(schema.parent_id, parent.0);
    }
    for (field, value) in &doc_data.fields {
        match field {
            LexicalField::Name => {
                document.add_text(schema.name, value);
                document.add_text(schema.name_n, value);
            }
            LexicalField::Path => {
                document.add_text(schema.path, value);
                document.add_text(schema.path_n, value);
            }
            LexicalField::Extension => {
                document.add_text(schema.extension, value);
            }
            LexicalField::Body => {
                document.add_text(schema.body, value);
            }
            LexicalField::Section => {
                document.add_text(schema.section, value);
            }
        }
    }
    document
}

impl TantivyBackend {
    /// RAM-backed variant for tests/probes and failure isolation: identical
    /// query/index logic, RAM directory can't hit AV file locks.
    pub fn open_in_memory() -> LexicalResult<Self> {
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let writer = index
            .writer_with_num_threads(WRITER_THREADS, WRITER_BUDGET * WRITER_THREADS)
            .map_err(engine_error)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(engine_error)?;
        Ok(Self {
            schema: holder,
            index,
            writer: Some(Mutex::new(writer)),
            reader,
            generation: AtomicU64::new(1),
            poisoned: AtomicBool::new(false),
        })
    }

    /// Cross-process read mirror (ADR-EXEC-002): opens the index WITHOUT a
    /// writer — no meta.lock contention with the ingest process. Search
    /// and get already reload the reader per call, so snapshots follow the
    /// ingest process's commits; dirty/stale reads are the accepted
    /// semantics. Fails on schema mismatch like a normal open.
    pub fn open_read_only(dir: &Path) -> LexicalResult<Self> {
        let (_schema, holder) = build_schema();
        let index =
            Index::open(tantivy::directory::MmapDirectory::open(dir).map_err(engine_error)?)
                .map_err(engine_error)?;
        ensure_schema_matches(&index.schema(), &holder)?;
        register_tokenizers(&index);
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(engine_error)?;
        Ok(Self {
            schema: holder,
            index,
            writer: None,
            reader,
            generation: AtomicU64::new(1),
            poisoned: AtomicBool::new(false),
        })
    }

    /// Query-plane open with dirty-read fallback (ADR-EXEC-002 §2): a
    /// mirror dir the ingest process has not created yet must NOT kill the
    /// query daemon — fall back to an in-memory empty index with the same
    /// schema so queries answer "nothing indexed yet". The filesystem is
    /// never written from the query side (ownership stays with ingest).
    pub fn open_read_only_or_empty(dir: &Path) -> LexicalResult<Self> {
        match Self::open_read_only(dir) {
            Ok(backend) => Ok(backend),
            Err(_) => Self::open_empty_in_memory(),
        }
    }

    /// Empty in-memory mirror: same schema/tokenizers, zero segments.
    /// Used when the on-disk mirror does not exist yet; once the ingest
    /// process commits and the mirror dir appears, a daemon restart picks
    /// it up (the reload policy below also follows commits on live dirs).
    pub fn open_empty_in_memory() -> LexicalResult<Self> {
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        ensure_schema_matches(&index.schema(), &holder)?;
        register_tokenizers(&index);
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(engine_error)?;
        Ok(Self {
            schema: holder,
            index,
            writer: None,
            reader,
            generation: AtomicU64::new(1),
            poisoned: AtomicBool::new(false),
        })
    }

    /// Full-rebuild lever (`rescan_all`): purges every doc atomically
    /// (delete-all + commit) so eras of removed roots/paths can't survive
    /// a reindex as ghosts. Read-only mirrors reject, mirroring apply_batch.
    pub fn delete_all_documents(&self) -> LexicalResult<CommitToken> {
        let guard = self
            .writer
            .as_ref()
            .ok_or_else(|| LexicalError::Backend("read-only backend cannot delete all".into()))?;
        self.try_recreate_writer()?;
        let mut writer = guard
            .lock()
            .map_err(|_| LexicalError::Backend("tantivy writer lock poisoned".into()))?;
        writer.delete_all_documents().map_err(engine_error)?;
        writer.commit().map_err(|e| {
            self.poisoned.store(true, Ordering::Release);
            engine_error(e)
        })?;
        Ok(CommitToken::new(
            self.generation
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1),
        ))
    }

    /// Creates a fresh IndexWriter when the previous one failed. Deferred to
    /// the NEXT apply_batch call (not inline) so the old writer's killed
    /// worker threads have time to release the one-writer lock; before that,
    /// recreation can fail spuriously and every retry adds a wait window.
    ///
    /// Eviction first: the dead writer still holds the on-disk lockfile, so
    /// it is swapped out with an in-RAM placeholder and dropped (this kills
    /// its threads and releases the lock) before the real writer is rebuilt.
    fn try_recreate_writer(&self) -> LexicalResult<()> {
        if !self.poisoned.load(Ordering::Acquire) {
            return Ok(());
        }
        let mut guard = self
            .writer
            .as_ref()
            .ok_or_else(|| LexicalError::Backend("read-only backend has no writer".into()))?
            .lock()
            .map_err(|_| LexicalError::Backend("tantivy writer lock poisoned".into()))?;
        let placeholder = Self::placeholder_writer()?;
        let dead = std::mem::replace(&mut *guard, placeholder);
        drop(dead);
        let mut last_err: Option<LexicalError> = None;
        for attempt in 0..=WRITER_REBUILD_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(WRITER_REBACKOFF_BASE_MS << attempt));
            }
            match self
                .index
                .writer_with_num_threads(WRITER_THREADS, WRITER_BUDGET * WRITER_THREADS)
                .map_err(engine_error)
            {
                Ok(reborn) => {
                    *guard = reborn;
                    self.poisoned.store(false, Ordering::Release);
                    return Ok(());
                }
                Err(e) => {
                    last_err = Some(e);
                }
            }
        }
        let wrapped = LexicalError::Backend(format!(
            "writer resurrection failed after {} attempts: {}",
            WRITER_REBUILD_ATTEMPTS + 1,
            last_err.unwrap_or_else(|| LexicalError::Backend("no detail".into()))
        ));
        Err(wrapped)
    }

    /// Minimal RAM-backed writer used solely as an evictable placeholder.
    fn placeholder_writer() -> LexicalResult<IndexWriter> {
        let (schema, _) = build_schema();
        let index = Index::create_in_ram(schema);
        index
            .writer_with_num_threads(1, WRITER_BUDGET)
            .map_err(engine_error)
    }
}

/// Queues one index operation on the writer. `add_document` errors are
/// surfaced immediately; delete_terms are deferred until commit.
fn queue_op(writer: &mut IndexWriter, schema: &SchemaHolder, op: &IndexOp) -> LexicalResult<()> {
    match op {
        IndexOp::Upsert(doc_data) => {
            writer.delete_term(Term::from_field_u64(schema.object_id, doc_data.object_id.0));
            writer
                .add_document(build_document(schema, doc_data))
                .map_err(engine_error)?;
        }
        IndexOp::Delete(object_id) => {
            writer.delete_term(Term::from_field_u64(schema.object_id, object_id.0));
        }
    }
    Ok(())
}

impl SearchBackend for TantivyBackend {
    fn open(dir: &Path) -> LexicalResult<Self> {
        let (schema, holder) = build_schema();
        let index = Index::open_or_create(
            tantivy::directory::MmapDirectory::open(dir).map_err(engine_error)?,
            schema,
        )
        .map_err(engine_error)?;
        ensure_schema_matches(&index.schema(), &holder)?;
        register_tokenizers(&index);
        let writer = index
            .writer_with_num_threads(WRITER_THREADS, WRITER_BUDGET * WRITER_THREADS)
            .map_err(engine_error)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(engine_error)?;
        Ok(Self {
            schema: holder,
            index,
            writer: Some(Mutex::new(writer)),
            reader,
            generation: AtomicU64::new(1),
            poisoned: AtomicBool::new(false),
        })
    }

    fn apply_batch(&self, ops: &[IndexOp]) -> LexicalResult<CommitToken> {
        let guard = self
            .writer
            .as_ref()
            .ok_or_else(|| LexicalError::Backend("read-only backend cannot apply writes".into()))?;
        if ops.len() > MAX_BATCH_OPS {
            return Err(LexicalError::BatchTooLarge(ops.len()));
        }
        self.try_recreate_writer()?;
        let mut writer = guard
            .lock()
            .map_err(|_| LexicalError::Backend("tantivy writer lock poisoned".into()))?;
        for op in ops {
            queue_op(&mut writer, &self.schema, op)?;
        }
        writer.commit().map_err(|e| {
            // Mark the backend poisoned: subsequent batches must recreate the
            // writer first, otherwise their add_document calls may silently
            // vanish into dead worker threads.
            self.poisoned.store(true, Ordering::Release);
            engine_error(e)
        })?;
        Ok(CommitToken::new(
            self.generation
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1),
        ))
    }

    fn search(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        request.validate()?;
        let empty: Vec<LexicalHit> = Vec::new();
        if request.top_k == 0 || request.top_k > MAX_TOP_K {
            // validate() already rejected K > MAX; K == 0 is contract-empty
            return Ok(LexicalTopK {
                generation_id: self.generation.load(Ordering::Relaxed),
                hits: empty,
            });
        }
        let tokens = tokenize(&request.query);
        if tokens.is_empty() {
            return Ok(LexicalTopK {
                generation_id: self.generation.load(Ordering::Relaxed),
                hits: empty,
            });
        }
        self.reader.reload().map_err(engine_error)?;
        let searcher = self.reader.searcher();
        let Some(root) = root_query(&self.schema, request, &tokens) else {
            return Ok(LexicalTopK {
                generation_id: self.generation.load(Ordering::Relaxed),
                hits: empty,
            });
        };
        let results = searcher
            .search(&root, &TopDocs::with_limit(request.top_k).order_by_score())
            .map_err(engine_error)?;
        let hits = results
            .into_iter()
            .map(|(score, address)| {
                let stored = searcher
                    .doc::<tantivy::TantivyDocument>(address)
                    .map_err(engine_error)?;
                let id = stored
                    .get_first(self.schema.object_id)
                    .and_then(|value| value.as_u64())
                    .ok_or_else(|| {
                        LexicalError::Backend("missing object_id in indexed doc".into())
                    })?;
                let name = stored
                    .get_first(self.schema.name)
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string();
                let path = stored
                    .get_first(self.schema.path)
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string();
                let parent = stored
                    .get_first(self.schema.parent_id)
                    .and_then(|value| value.as_u64())
                    .map(ObjectId);
                Ok(LexicalHit {
                    object_id: ObjectId(id),
                    parent,
                    score: f64::from(score),
                    matched: Vec::new(),
                    name,
                    path,
                })
            })
            .collect::<LexicalResult<Vec<LexicalHit>>>()?;
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    fn get(&self, object_id: ObjectId) -> LexicalResult<Option<SearchDoc>> {
        self.reader.reload().map_err(engine_error)?;
        let searcher = self.reader.searcher();
        let term = Term::from_field_u64(self.schema.object_id, object_id.0);
        let query = TermQuery::new(term, IndexRecordOption::Basic);
        let top = searcher
            .search(&query, &TopDocs::with_limit(1).order_by_score())
            .map_err(engine_error)?;
        let Some((_, address)) = top.into_iter().next() else {
            return Ok(None);
        };
        let stored = searcher
            .doc::<tantivy::TantivyDocument>(address)
            .map_err(engine_error)?;
        let field = |id: tantivy::schema::Field| {
            stored
                .get_first(id)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let body = field(self.schema.body);
        Ok(Some(SearchDoc {
            object_id,
            parent_object_id: stored
                .get_first(self.schema.parent_id)
                .and_then(|value| value.as_u64())
                .map(ObjectId),
            fields: [
                (LexicalField::Name, field(self.schema.name)),
                (LexicalField::Path, field(self.schema.path)),
                (
                    LexicalField::Extension,
                    stored
                        .get_first(self.schema.extension)
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_string(),
                ),
                (LexicalField::Body, body),
            ]
            .into_iter()
            .collect(),
        }))
    }

    fn reload(&self) -> LexicalResult<()> {
        self.reader.reload().map_err(engine_error)?;
        Ok(())
    }

    fn compact(&self, _budget: CompactBudget) -> LexicalResult<()> {
        // tantivy runs its default merge policy on background threads after
        // each commit; explicit budgeted merge control is a 0F/Phase-1 task.
        Ok(())
    }

    fn stats(&self) -> LexicalResult<SearchStats> {
        self.reader.reload().map_err(engine_error)?;
        let searcher = self.reader.searcher();
        Ok(SearchStats {
            doc_count: searcher.num_docs(),
            segment_count: u64::try_from(searcher.segment_readers().len()).unwrap_or(u64::MAX),
            segments: (0..searcher.segment_readers().len())
                .map(|ord| SegmentId(u64::try_from(ord).unwrap_or(u64::MAX)))
                .collect(),
            generation_id: self.generation.load(Ordering::Relaxed),
        })
    }
}

#[cfg(test)]
mod schema_guard_tests {
    use super::*;
    use tantivy::schema::{IndexRecordOption, SchemaBuilder, TextFieldIndexing, TextOptions};

    /// Belt-and-suspenders guard has its own proof: a hand-built schema
    /// WITHOUT the 4C `section` field must fail ensure_schema_matches
    /// against this build's holder — tantivy's own open-time check is
    /// NOT what this function verifies (it fires first in real opens).
    #[test]
    fn old_schema_without_section_fails_the_guard_typed() {
        let old = {
            let mut builder = SchemaBuilder::default();
            let word = TextFieldIndexing::default()
                .set_tokenizer("ps_simple")
                .set_index_option(IndexRecordOption::WithFreqsAndPositions);
            let opts = TextOptions::default().set_indexing_options(word);
            for name in ["name", "path", "extension", "body"] {
                builder.add_text_field(name, opts.clone());
            }
            builder.build()
        };
        let (_ours, holder) = build_schema();
        let err = ensure_schema_matches(&old, &holder)
            .expect_err("missing section slot must be rejected");
        assert!(
            err.to_string().contains("schema incompatible"),
            "typed guard message: {err}"
        );
        assert!(err.to_string().contains("section"), "{err}");
        // the current build's own schema passes its own holder trivially
        let (ours, holder) = build_schema();
        ensure_schema_matches(&ours, &holder).expect("build schema matches itself");
        // a SHUFFLED-order schema makes slot ids misalign: guard must catch
        let rotated = {
            let mut builder = SchemaBuilder::default();
            let word = TextFieldIndexing::default()
                .set_tokenizer("ps_simple")
                .set_index_option(IndexRecordOption::WithFreqsAndPositions);
            let opts = TextOptions::default().set_indexing_options(word);
            for name in [
                "path",
                "name",
                "name_n",
                "path_n",
                "extension",
                "body",
                "section",
            ] {
                builder.add_text_field(name, opts.clone());
            }
            builder.build()
        };
        // same fields but `object_id`/`parent_id` numeric slots missing at
        // position 0/1 → positional check fails on the FIRST slot
        let slot_err = ensure_schema_matches(&rotated, &holder)
            .expect_err("misordered numeric slots must be rejected");
        assert!(
            slot_err.to_string().contains("object_id"),
            "first mismatch calls out the expected slot: {slot_err}"
        );
    }
}
