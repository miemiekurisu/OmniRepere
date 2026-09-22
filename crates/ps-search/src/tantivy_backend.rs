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
use tantivy::index::{SegmentId as TantivySegmentId, SegmentMeta};
use tantivy::indexer::{MergeCandidate, MergePolicy};
use tantivy::query::{
    BooleanQuery, BoostQuery, FuzzyTermQuery, Occur, PhraseQuery, Query, TermQuery,
};
use tantivy::schema::{
    IndexRecordOption, NumericOptions, Schema, SchemaBuilder, TextFieldIndexing, TextOptions,
    Value as _,
};
use tantivy::tokenizer::{
    LowerCaser, NgramTokenizer, RemoveLongFilter, SimpleTokenizer, TextAnalyzer,
};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Term};

use crate::backend::{
    AND_TERMS_PHRASE_BOOST, CJK_BIGRAM_BONUS, CommitToken, CompactBudget, IndexOp, LexicalError,
    LexicalField, LexicalHit, LexicalRequest, LexicalResult, LexicalTopK, MAX_BATCH_OPS, MAX_TOP_K,
    SearchBackend, SearchDoc, SearchStats,
};
use crate::memory_backend::{MIN_NGRAM, query_bigrams, tokenize};

use crate::{ObjectId, SegmentId};

fn engine_error(err: impl std::fmt::Display) -> LexicalError {
    LexicalError::Backend(err.to_string())
}

/// Maps index-open failures into the error taxonomy used by cross-process
/// mirrors. Only proven absence may be treated as "not indexed yet"; corrupt
/// and incompatible indexes must remain visible to the caller.
fn open_failure_error(err: tantivy::TantivyError) -> LexicalError {
    use tantivy::directory::error::{OpenDirectoryError, OpenReadError};

    match &err {
        tantivy::TantivyError::OpenDirectoryError(OpenDirectoryError::DoesNotExist(path)) => {
            LexicalError::NotFound(path.display().to_string())
        }
        tantivy::TantivyError::OpenDirectoryError(OpenDirectoryError::IoError {
            io_error,
            directory_path,
        }) if io_error.kind() == std::io::ErrorKind::NotFound => {
            LexicalError::NotFound(directory_path.display().to_string())
        }
        tantivy::TantivyError::OpenReadError(OpenReadError::FileDoesNotExist(path)) => {
            LexicalError::NotFound(path.display().to_string())
        }
        tantivy::TantivyError::OpenReadError(OpenReadError::IoError { io_error, filepath })
            if io_error.kind() == std::io::ErrorKind::NotFound =>
        {
            LexicalError::NotFound(filepath.display().to_string())
        }
        tantivy::TantivyError::IoError(io_error)
            if io_error.kind() == std::io::ErrorKind::NotFound =>
        {
            LexicalError::NotFound(io_error.to_string())
        }
        tantivy::TantivyError::DataCorruption(_) => LexicalError::Corrupt(err.to_string()),
        tantivy::TantivyError::IncompatibleIndex(_)
        | tantivy::TantivyError::OpenReadError(OpenReadError::IncompatibleIndex(_)) => {
            LexicalError::VersionMismatch(err.to_string())
        }
        _ => engine_error(err),
    }
}

const MERGE_MIN_SEGMENTS: usize = 4;
const MERGE_MAX_CANDIDATE_SEGMENTS: usize = 8;
const MERGE_MAX_CANDIDATE_DOCS: u32 = 50_000;
const MERGE_CANDIDATE_TOTAL_DOCS: u32 = 100_000;

/// Deterministic backend-local merge governor (doc §38C). It keeps a bounded
/// segment fan-out without cascading into a single huge segment: only small
/// or delete-heavy segments are merged, at most `max_candidate_segments` at a
/// time, the merged live-document estimate stays bounded, and — the
/// write-amplification guard (UAT 2026-09-20) — a segment is only merged with
/// segments of comparable size, so a large segment is never rewritten again
/// and again just to absorb a few tiny newcomers.
#[derive(Debug, Clone, Copy)]
struct MergePolicyConfig {
    min_segments: usize,
    max_candidate_segments: usize,
    max_candidate_docs: u32,
    max_candidate_total_docs: u32,
}

impl Default for MergePolicyConfig {
    fn default() -> Self {
        Self {
            min_segments: MERGE_MIN_SEGMENTS,
            max_candidate_segments: MERGE_MAX_CANDIDATE_SEGMENTS,
            max_candidate_docs: MERGE_MAX_CANDIDATE_DOCS,
            max_candidate_total_docs: MERGE_CANDIDATE_TOTAL_DOCS,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct BoundedSegmentMergePolicy {
    config: MergePolicyConfig,
}

fn merge_priority(segment: &SegmentMeta) -> (bool, u32) {
    let max_docs = segment.max_doc();
    let delete_heavy =
        segment.has_deletes() && segment.num_deleted_docs().saturating_mul(4) >= max_docs;
    (!delete_heavy, segment.num_docs())
}

/// Size tier of a segment's live-document count (doc 附录 A.5 / §38C.2):
/// `floor(log2(num_docs))`. Segments in the same tier are comparable in
/// size and safe to merge together without rewriting a large segment just
/// to absorb tiny newcomers.
///
/// This is the corrected guard for the UAT 2026-09-21 regression: the old
/// code compared the running sum (`docs > selected_docs`), which under
/// ascending order always stopped at the second segment — merging was
/// effectively disabled (object/content indexes grew to 192/337 segments
/// with zero merges over a 3h51m run).
fn segment_tier(num_docs: u32) -> u32 {
    // floor(log2): 1 -> 0, 2-3 -> 1, 4-7 -> 2, ... u32::MAX -> 31.
    // saturating_sub keeps a 0-doc segment (shouldn't occur, but the filter
    // admits it) in the smallest tier instead of underflowing.
    (u32::BITS - 1).saturating_sub(num_docs.leading_zeros())
}

fn bounded_merge_candidates(
    segments: &[SegmentMeta],
    config: MergePolicyConfig,
) -> Vec<MergeCandidate> {
    if segments.len() < config.min_segments {
        return Vec::new();
    }
    let mut eligible = segments
        .iter()
        .filter(|segment| segment.num_docs() <= config.max_candidate_docs)
        .collect::<Vec<_>>();
    // Group by size tier first, then delete-heavy before normal (tombstone
    // reclamation), then ascending docs. Grouping by tier as the primary key
    // keeps every same-tier segment contiguous even when a delete-heavy mix
    // would otherwise interleave different tiers under `merge_priority`
    // alone.
    eligible.sort_by_key(|segment| (segment_tier(segment.num_docs()), merge_priority(segment)));
    // Scan size tiers from the smallest upward; merge the first tier that
    // reaches `min_segments` comparable segments. One candidate per call
    // keeps merge write amplification bounded (a single geometric tier is
    // rewritten once, then the merged segment lands in a higher tier).
    let mut i = 0usize;
    while i < eligible.len() {
        let tier_i = segment_tier(eligible[i].num_docs());
        let mut selected: Vec<TantivySegmentId> = Vec::with_capacity(config.max_candidate_segments);
        // u64 accumulator: num_docs() (u32) values summed across a tier can
        // reach past u32::MAX at realistic scales, so widening removes any
        // overflow path (no checked_add branch to miss).
        let mut selected_docs = 0u64;
        while i < eligible.len() && segment_tier(eligible[i].num_docs()) == tier_i {
            let docs = u64::from(eligible[i].num_docs());
            if selected.len() < config.max_candidate_segments {
                let next_docs = selected_docs + docs;
                if next_docs <= u64::from(config.max_candidate_total_docs) {
                    selected.push(eligible[i].id());
                    selected_docs = next_docs;
                }
            }
            i += 1;
        }
        if selected.len() >= config.min_segments {
            return vec![MergeCandidate(selected)];
        }
    }
    Vec::new()
}

impl MergePolicy for BoundedSegmentMergePolicy {
    fn compute_merge_candidates(&self, segments: &[SegmentMeta]) -> Vec<MergeCandidate> {
        bounded_merge_candidates(segments, self.config)
    }
}

fn is_merge_segment_conflict(error: &tantivy::TantivyError) -> bool {
    matches!(
        error,
        tantivy::TantivyError::InvalidArgument(message)
            if message.contains("could not be found in the SegmentManager")
    )
}

fn configure_merge_policy(writer: &mut IndexWriter) {
    writer.set_merge_policy(Box::new(BoundedSegmentMergePolicy::default()));
}

fn simple_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(SimpleTokenizer::default())
        .filter(RemoveLongFilter::limit(64))
        .filter(LowerCaser)
        .build()
}

/// Body tokenizer: the reference contract (`memory_backend::
/// combined_index_spans`) — ASCII word runs + one token per CJK char PLUS
/// overlapping CJK bigrams (doc 附录 A.5.4 combined unigram+bigram). CJK runs
/// index per-char so the unigram phrase still matches substrings, and bigrams
/// add a selective precision signal (stacked positions keep the per-char
/// adjacency intact). `zebra 斑马 0.87` →
/// [zebra][斑][马][0][87] + bigram [斑马].
#[derive(Clone, Default)]
struct ListNodeTokenizer;

struct ListNodeTokenStream {
    tokens: Vec<(String, usize, usize, usize)>,
    index: usize,
    token: tantivy::tokenizer::Token,
}

impl tantivy::tokenizer::Tokenizer for ListNodeTokenizer {
    type TokenStream<'a> = ListNodeTokenStream;
    fn token_stream<'a>(&mut self, text: &'a str) -> Self::TokenStream<'a> {
        ListNodeTokenStream {
            tokens: crate::memory_backend::combined_index_spans(text),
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
        let (text, position, from, to) = &self.tokens[self.index];
        self.token.position = *position;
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
    // min_gram 1→2 (doc 附录 A.5.4): a single character on the name/path
    // substring flank is too noisy (e.g. one hanzi matching every filename),
    // so the smallest indexed n-gram is 2. errs only when min > max; 2 <= 8.
    // LowerCaser matches the query-side tokenize() contract: mixed-case
    // names ("TV26") must be found by lowercase substring queries.
    if let Ok(ngrams) = NgramTokenizer::all_ngrams(MIN_NGRAM, 8) {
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
            return Err(LexicalError::VersionMismatch(format!(
                "stored index schema incompatible with this build (expected field `{expected}` at its slot; likely an older search-schema without the 4C `section` field) — rebuild/reindex required"
            )));
        }
    }
    Ok(())
}

/// On-disk codec marker (doc 附录 A.5.4). The A.5.4 tokenizer change adds CJK
/// bigrams and raises the name/path n-gram floor to 2; an index written before
/// it lacks both, so the ingest process stamps this marker on first create and
/// every open rejects a mismatch as an explicit reindex request instead of
/// silently serving degraded results. Value `1` = pre-A.5.4 (missing here).
const CODEC_MARKER: &str = "ps_codec.version";
const CODEC_VERSION: &str = "2";

fn codec_marker_path(dir: &Path) -> std::path::PathBuf {
    dir.join(CODEC_MARKER)
}

fn write_codec_marker(dir: &Path) -> LexicalResult<()> {
    std::fs::write(codec_marker_path(dir), CODEC_VERSION.as_bytes())
        .map_err(|e| engine_error(format!("write search codec marker: {e}")))
}

/// Validate (or, for a fresh dir, bless) the codec marker. A brand-new dir
/// (no tantivy `meta.json`) is allowed through so the caller can create it;
/// an existing index without a current marker is rejected for reindex.
fn verify_codec(dir: &Path) -> LexicalResult<()> {
    match std::fs::read_to_string(codec_marker_path(dir)) {
        Ok(text) if text.trim() == CODEC_VERSION => Ok(()),
        Ok(text) => Err(LexicalError::VersionMismatch(format!(
            "search codec marker is `{}` but this build requires `{CODEC_VERSION}` — reindex required (A.5.4 CJK bigram + ngram min_gram 1\u{2192}2)",
            text.trim()
        ))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if dir.join("meta.json").exists() {
                Err(LexicalError::VersionMismatch(
                    "search index predates the A.5.4 codec marker — reindex required".into(),
                ))
            } else {
                Ok(())
            }
        }
        Err(err) => Err(engine_error(format!("read search codec marker: {err}"))),
    }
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
/// 48 MiB/thread (raised from 24, doc 附录 A.2): a larger heap flushes fewer
/// segments during bulk ingest. WRITER_THREADS stays 2 (correctness, not
/// perf — see below), so the overall writer heap is 96 MiB.
const WRITER_BUDGET: usize = 48 * 1024 * 1024;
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
        _ if request.and_terms && tokens.iter().all(|t| t.is_ascii()) => {
            // A.5.3 AND-of-terms (doc 附录 A.5.3): every token must match
            // in the field, with the contiguous phrase boosted on top —
            // "annual report" now also hits "annual quarterly report"
            // (recall) while the contiguous form outranks it (precision
            // ladder). AND uses the exact word token per field: the ngram
            // flank is deliberately NOT consulted here, otherwise path
            // segments like `reports/` would satisfy `report` via
            // substring and flood the AND set with near-misses. Extension
            // is a raw single-value field: no term-AND.
            match field {
                LexicalField::Extension => return None,
                LexicalField::Name
                | LexicalField::Path
                | LexicalField::Body
                | LexicalField::Section => {
                    let mut clauses: Vec<(Occur, Box<dyn Query>)> =
                        Vec::with_capacity(tokens.len() + 1);
                    for token in tokens {
                        clauses.push((Occur::Must, term_query(word_field, token)));
                    }
                    clauses.push((
                        Occur::Should,
                        Box::new(BoostQuery::new(
                            phrase_query(word_field, tokens),
                            AND_TERMS_PHRASE_BOOST as f32,
                        )),
                    ));
                    Box::new(BooleanQuery::new(clauses))
                }
            }
        }
        _ if has_non_ascii(tokens) => {
            // Loose substring rule (ADR-SEARCH-001) + A.5.4 combined bigram.
            // Body/Section: the per-char unigram phrase is REQUIRED (exact
            // same recall as before), and overlapping query bigrams ride on
            // top as boosted `Should` clauses so a doc holding the adjacent
            // pairs outranks one that merely contains the loose char set.
            match field {
                LexicalField::Extension => return None, // raw field, no CJK words
                LexicalField::Body | LexicalField::Section => {
                    let bigrams = query_bigrams(&request.query.to_lowercase());
                    if bigrams.is_empty() {
                        phrase_query(word_field, tokens)
                    } else {
                        let mut clauses: Vec<(Occur, Box<dyn Query>)> =
                            Vec::with_capacity(bigrams.len() + 1);
                        clauses.push((Occur::Must, phrase_query(word_field, tokens)));
                        for bg in &bigrams {
                            clauses.push((
                                Occur::Should,
                                Box::new(BoostQuery::new(
                                    term_query(word_field, bg),
                                    CJK_BIGRAM_BONUS as f32,
                                )),
                            ));
                        }
                        Box::new(BooleanQuery::new(clauses))
                    }
                }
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

/// Hard edit-distance ceiling (§37.3). Long tokens may stretch to 2; short
/// tokens stay at 1 so a typo can't match half the dictionary.
const MAX_FUZZY_DISTANCE: u8 = 2;

fn fuzzy_distance(token: &str) -> u8 {
    if token.chars().count() >= 6 {
        MAX_FUZZY_DISTANCE
    } else {
        1
    }
}

/// Fuzzy variant of the root query (§37.3): per-token FuzzyTermQuery on the
/// Name/Path fields only (bounded `fields` limit), OR-ed under the same
/// filter AND-clause so hard filters keep ruling the fallback.
fn root_query_fuzzy(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    tokens: &[String],
) -> Option<Box<dyn Query>> {
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for field in [LexicalField::Name, LexicalField::Path] {
        let (field_id, _) = schema.pair(field);
        let boost = request.boosts.get(&field).copied().unwrap_or(1.0);
        for token in tokens {
            let term = Term::from_field_text(field_id, token);
            let fuzzy = FuzzyTermQuery::new(term, fuzzy_distance(token), false);
            clauses.push((
                Occur::Should,
                Box::new(BoostQuery::new(Box::new(fuzzy), boost as f32)) as Box<dyn Query>,
            ));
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
    fn collect_hits(
        &self,
        searcher: &tantivy::Searcher,
        root: &dyn tantivy::query::Query,
        top_k: usize,
    ) -> LexicalResult<Vec<LexicalHit>> {
        let results = searcher
            .search(root, &TopDocs::with_limit(top_k).order_by_score())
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
        Ok(hits)
    }

    /// RAM-backed variant for tests/probes and failure isolation: identical
    /// query/index logic, RAM directory can't hit AV file locks.
    pub fn open_in_memory() -> LexicalResult<Self> {
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index
            .writer_with_num_threads(WRITER_THREADS, WRITER_BUDGET * WRITER_THREADS)
            .map_err(engine_error)?;
        configure_merge_policy(&mut writer);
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
        verify_codec(dir)?;
        let (_schema, holder) = build_schema();

        let directory = tantivy::directory::MmapDirectory::open(dir)
            .map_err(|e| open_failure_error(tantivy::TantivyError::OpenDirectoryError(e)))?;
        let index = Index::open(directory).map_err(open_failure_error)?;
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
    /// mirror dir or meta file the ingest process has not created yet must
    /// NOT kill the query daemon — fall back to an in-memory empty index with
    /// the same schema so queries answer "nothing indexed yet". Corruption and
    /// version/schema mismatches are NOT hidden by this fallback; they must
    /// surface so the query daemon never reports a stale/empty result as truth.
    pub fn open_read_only_or_empty(dir: &Path) -> LexicalResult<Self> {
        match Self::open_read_only(dir) {
            Ok(backend) => Ok(backend),
            Err(LexicalError::NotFound(_)) => Self::open_empty_in_memory(),
            Err(err) => Err(err),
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
                Ok(mut reborn) => {
                    configure_merge_policy(&mut reborn);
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
        // A.5.4 codec guard BEFORE touching tantivy: a legacy index must be
        // rejected, not opened-then-degraded. A brand-new dir passes so we
        // can create + stamp it.
        let fresh = !dir.join("meta.json").exists();
        verify_codec(dir)?;
        // Stamp BEFORE `open_or_create` materializes meta.json. The query
        // daemon's mirror-open polls for meta.json and opens the instant it
        // appears; if the marker were written after, that poll could observe
        // meta.json-without-marker and misread a brand-new index as a legacy
        // one, aborting queryd startup (a real pair-start race under load).
        // With the stamp first there is never a state where meta.json exists
        // but the marker does not. Idempotent: a concurrent creator may
        // re-stamp.
        if fresh {
            write_codec_marker(dir)?;
        }
        let (schema, holder) = build_schema();
        let directory = tantivy::directory::MmapDirectory::open(dir)
            .map_err(|e| open_failure_error(tantivy::TantivyError::OpenDirectoryError(e)))?;
        let index = Index::open_or_create(directory, schema).map_err(open_failure_error)?;
        ensure_schema_matches(&index.schema(), &holder)?;

        register_tokenizers(&index);
        let mut writer = index
            .writer_with_num_threads(WRITER_THREADS, WRITER_BUDGET * WRITER_THREADS)
            .map_err(engine_error)?;
        configure_merge_policy(&mut writer);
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
        let hits = self.collect_hits(&searcher, &root, request.top_k)?;
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    /// §37.3 bounded fuzzy fallback. The ENGINE is the only caller and only
    /// after a zero-result normal search. Hard limits (doc §37.3): edit
    /// distance bounded from token length, expanded to Name/Path fields
    /// only, Top-K bounded by the request, same deadline discipline as
    /// normal queries (the coordinator wraps both with one deadline).
    fn search_fuzzy(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        request.validate()?;
        let empty = |backend: &Self| LexicalTopK {
            generation_id: backend.generation.load(Ordering::Relaxed),
            hits: Vec::new(),
        };
        if request.top_k == 0 || request.top_k > MAX_TOP_K {
            return Ok(empty(self));
        }
        let tokens = tokenize(&request.query);
        if tokens.is_empty() {
            return Ok(empty(self));
        }
        self.reader.reload().map_err(engine_error)?;
        let searcher = self.reader.searcher();
        let Some(root) = root_query_fuzzy(&self.schema, request, &tokens) else {
            return Ok(empty(self));
        };
        let hits = self.collect_hits(&searcher, &root, request.top_k)?;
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

    fn compact(&self, budget: CompactBudget) -> LexicalResult<()> {
        // §38C: explicit maintenance is bounded by caller budget. The current
        // policy estimates merge size in live docs because Tantivy segment
        // metadata does not expose per-segment byte size; max_merge_bytes is
        // still checked before any merge work is scheduled.
        if budget.max_merge_bytes == 0 {
            return Ok(());
        }
        let guard = self
            .writer
            .as_ref()
            .ok_or_else(|| LexicalError::Backend("read-only backend cannot compact".into()))?;
        self.try_recreate_writer()?;
        let mut writer = guard
            .lock()
            .map_err(|_| LexicalError::Backend("tantivy writer lock poisoned".into()))?;
        writer.commit().map_err(|e| {
            self.poisoned.store(true, Ordering::Release);
            engine_error(e)
        })?;
        for attempt in 0..3usize {
            let metas = self
                .index
                .searchable_segment_metas()
                .map_err(engine_error)?;
            let candidates = bounded_merge_candidates(&metas, MergePolicyConfig::default());
            let mut conflict = false;
            for candidate in candidates {
                if candidate.0.len() < 2 {
                    continue;
                }
                match writer.merge(&candidate.0).wait() {
                    Ok(_) => {
                        writer.commit().map_err(|e| {
                            self.poisoned.store(true, Ordering::Release);
                            engine_error(e)
                        })?;
                    }
                    Err(e) if is_merge_segment_conflict(&e) => {
                        conflict = true;
                        break;
                    }
                    Err(e) => return Err(engine_error(format!("budgeted merge failed: {e}"))),
                }
            }
            if !conflict {
                return Ok(());
            }
            if attempt + 1 == 3 {
                // The policy already scheduled the merge concurrently. Treating
                // the conflict as completion is correct; the work is running.
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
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
            matches!(err, LexicalError::VersionMismatch(_)),
            "schema drift must be typed: {err:?}"
        );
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

#[cfg(test)]
mod merge_policy_tests {
    use super::*;
    use tantivy::TantivyDocument;
    use tantivy::indexer::NoMergePolicy;

    fn test_config(max_segments: usize, max_docs: u32, max_total_docs: u32) -> MergePolicyConfig {
        MergePolicyConfig {
            min_segments: 2,
            max_candidate_segments: max_segments,
            max_candidate_docs: max_docs,
            max_candidate_total_docs: max_total_docs,
        }
    }

    fn add_doc(writer: &mut IndexWriter, holder: &SchemaHolder, id: u64) {
        let mut doc = TantivyDocument::default();
        doc.add_u64(holder.object_id, id);
        doc.add_text(holder.name, "segment merge test");
        writer.add_document(doc).unwrap();
    }

    fn committed_segments(count: u32, delete_last: bool) -> Vec<SegmentMeta> {
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        for id in 0..count {
            add_doc(&mut writer, &holder, u64::from(id));
            writer.commit().unwrap();
        }
        if delete_last {
            add_doc(&mut writer, &holder, u64::from(count));
            add_doc(&mut writer, &holder, u64::from(count + 1));
            writer.commit().unwrap();
            writer.delete_term(Term::from_field_u64(holder.object_id, u64::from(count + 1)));
            writer.commit().unwrap();
        }
        index.searchable_segment_metas().unwrap()
    }

    #[test]
    fn merge_policy_respects_min_segments_and_document_budgets() {
        let few = committed_segments(1, false);
        assert!(bounded_merge_candidates(&few, MergePolicyConfig::default()).is_empty());

        let many = committed_segments(5, false);
        let candidates = bounded_merge_candidates(&many, MergePolicyConfig::default());
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0.len(), 5);

        let capped = bounded_merge_candidates(&many, test_config(3, 50, 100));
        assert_eq!(capped[0].0.len(), 3);
        let total_capped = bounded_merge_candidates(&many, test_config(5, 50, 3));
        assert_eq!(total_capped[0].0.len(), 3);
        let oversized = bounded_merge_candidates(&many, test_config(5, 0, 100));
        assert!(oversized.is_empty());
    }

    #[test]
    fn merge_policy_prioritizes_delete_heavy_segments() {
        let metas = committed_segments(3, true);
        let target = metas
            .iter()
            .find(|segment| segment.has_deletes())
            .expect("delete tombstone segment")
            .id();
        let candidates = bounded_merge_candidates(&metas, test_config(3, 50, 100));
        assert_eq!(candidates[0].0.first(), Some(&target));
    }

    fn mixed_segments(big: u32, tinies: u32) -> Vec<SegmentMeta> {
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        // One big segment: many docs, a single commit.
        for id in 0..big {
            add_doc(&mut writer, &holder, u64::from(id));
        }
        writer.commit().unwrap();
        // Several 1-doc segments (one commit each).
        for t in 0..tinies {
            add_doc(&mut writer, &holder, u64::from(big + t));
            writer.commit().unwrap();
        }
        index.searchable_segment_metas().unwrap()
    }

    #[test]
    fn merge_policy_excludes_oversized_segment_from_small_merges() {
        // The UAT write-amplification defect: a large segment kept being
        // re-merged to absorb tiny newcomers. The balance rule must merge the
        // tiny segments among themselves and leave the big one alone, even
        // though the total docs fit under the budget.
        let metas = mixed_segments(200, 5);
        let big_id = metas
            .iter()
            .max_by_key(|segment| segment.num_docs())
            .expect("big segment")
            .id();
        let candidates = bounded_merge_candidates(&metas, MergePolicyConfig::default());
        assert_eq!(candidates.len(), 1, "the tiny segments still merge");
        assert_eq!(candidates[0].0.len(), 5, "exactly the five tiny segments");
        assert!(
            !candidates[0].0.contains(&big_id),
            "the large segment must not be rewritten to absorb tiny newcomers"
        );
    }

    #[test]
    fn merge_policy_merges_comparable_sized_segments() {
        // Comparable-sized segments MAY still merge (balanced): the guard
        // bounds re-writes without freezing the index into tiny shards.
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        for seg in 0..4u32 {
            for d in 0..50u32 {
                add_doc(&mut writer, &holder, u64::from(seg * 50 + d));
            }
            writer.commit().unwrap();
        }
        let metas = index.searchable_segment_metas().unwrap();
        let candidates = bounded_merge_candidates(&metas, MergePolicyConfig::default());
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].0.len(), 4, "four equal-sized segments merge");
    }

    #[test]
    fn segment_tier_boundaries_are_geometric() {
        // floor(log2): each tier doubles the doc-count range. These exact
        // boundaries drive the merge-comparability guard.
        assert_eq!(segment_tier(1), 0);
        assert_eq!(segment_tier(2), 1);
        assert_eq!(segment_tier(3), 1);
        assert_eq!(segment_tier(4), 2);
        assert_eq!(segment_tier(7), 2);
        assert_eq!(segment_tier(8), 3);
        assert_eq!(segment_tier(63), 5);
        assert_eq!(segment_tier(64), 6);
        assert_eq!(segment_tier(127), 6);
        assert_eq!(segment_tier(128), 7);
        assert_eq!(segment_tier(u32::MAX), 31);
        // 0-doc segment (admitted by the max_candidate_docs filter): saturates
        // to the smallest tier instead of underflowing.
        assert_eq!(segment_tier(0), 0);
    }

    #[test]
    fn merge_policy_same_tier_merge_survives_delete_heavy_interleave() {
        // Audit 2026-09-21: sorting by `merge_priority` alone puts ALL
        // delete-heavy segments before ALL normal ones. With three same-tier
        // (tier 5) normals plus one delete-heavy tier-5 segment, the shared
        // tier gets split across the dh/normal group boundary: a higher-tier
        // delete-heavy segment sitting between them hoists the dh run apart,
        // so neither half reaches `min_segments` and merging silently stops —
        // the same regression class as the original UAT bug. Grouping by tier
        // first keeps the whole tier contiguous (delete-heavy secondary for
        // tombstone reclamation inside the tier).
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        // Delete-heavy tier-5 segment: 40 live docs (60 added, 20 deleted).
        for d in 0..60u32 {
            add_doc(&mut writer, &holder, u64::from(d));
        }
        writer.commit().unwrap();
        for d in 40..60u32 {
            writer.delete_term(Term::from_field_u64(holder.object_id, u64::from(d)));
        }
        writer.commit().unwrap();
        // A HIGHER-tier delete-heavy segment (tier 7: 200 live, 300 added,
        // 100 deleted) — in a merge_priority-only sort this lands between
        // the tier-5 dh segment and the tier-5 normals, splitting the tier.
        for d in 0..300u32 {
            add_doc(&mut writer, &holder, u64::from(10_000 + d));
        }
        writer.commit().unwrap();
        for d in 200..300u32 {
            writer.delete_term(Term::from_field_u64(
                holder.object_id,
                u64::from(10_000 + d),
            ));
        }
        writer.commit().unwrap();
        // Three normal tier-5 segments of 40 docs each.
        for seg in 1..4u32 {
            for d in 0..40u32 {
                add_doc(&mut writer, &holder, u64::from(seg * 1000 + d));
            }
            writer.commit().unwrap();
        }
        let metas = index.searchable_segment_metas().unwrap();
        let tier5_dh = metas
            .iter()
            .find(|segment| segment.has_deletes() && (32..=63).contains(&segment.num_docs()))
            .expect("tier-5 delete-heavy segment");
        let high_dh = metas
            .iter()
            .find(|segment| segment.has_deletes() && segment.num_docs() > 63)
            .expect("higher-tier delete-heavy segment");
        let candidates = bounded_merge_candidates(
            &metas,
            MergePolicyConfig {
                min_segments: 4,
                max_candidate_segments: 5,
                max_candidate_docs: 1_000,
                max_candidate_total_docs: 10_000,
            },
        );
        // min_segments = 4: an old merge_priority-only sort splits tier 5
        // into [dh] and [3 normals], both < 4 → nothing merges. The tier-
        // first grouping keeps all four tier-5 segments contiguous → one
        // merge of four.
        assert_eq!(
            candidates.len(),
            1,
            "same-tier merge must survive the interleave"
        );
        assert_eq!(
            candidates[0].0.len(),
            4,
            "all four tier-5 segments, dh included"
        );
        let ids: std::collections::HashSet<_> = candidates[0].0.iter().copied().collect();
        assert!(
            ids.contains(&tier5_dh.id()),
            "the tier-5 delete-heavy segment must join the tier-5 merge"
        );
        assert!(
            !ids.contains(&high_dh.id()),
            "the higher-tier delete-heavy segment must not join the tier-5 merge"
        );
    }

    #[test]
    fn merge_policy_merges_uneven_but_same_tier_segments() {
        // UAT 2026-09-21 regression: the cumulative-sum guard compared the
        // ascending second segment against the running sum, so a sequence of
        // DIFFERENT-sized small segments (the real ingest pattern) never
        // merged — the index grew to hundreds of segments. Same-tier (same
        // floor(log2)) segments of varying sizes must still combine.
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        // Six segments of distinct sizes that share a size tier (floor(log2)):
        // 64..=127 -> tier 6.
        for (seg, size) in [70u32, 80, 90, 100, 110, 120].into_iter().enumerate() {
            for d in 0..size {
                add_doc(&mut writer, &holder, u64::from(seg as u32 * 1000 + d));
            }
            writer.commit().unwrap();
        }
        let metas = index.searchable_segment_metas().unwrap();
        let candidates = bounded_merge_candidates(&metas, MergePolicyConfig::default());
        assert_eq!(candidates.len(), 1, "same-tier uneven segments merge");
        assert_eq!(candidates[0].0.len(), 6, "all six same-tier segments");
        // Every selected segment is in the same size tier.
        let ids: std::collections::HashSet<_> = candidates[0].0.iter().copied().collect();
        for meta in &metas {
            if ids.contains(&meta.id()) {
                assert!(
                    (64..=127).contains(&meta.num_docs()),
                    "selected segment {} has {} docs, outside tier 6",
                    meta.id(),
                    meta.num_docs()
                );
            }
        }
    }
}

#[cfg(test)]
mod open_failure_tests {
    use super::*;
    use std::io;
    use std::path::PathBuf;
    use std::sync::Arc;
    use tantivy::TantivyError;
    use tantivy::directory::error::{Incompatibility, OpenDirectoryError, OpenReadError};
    use tantivy::error::DataCorruption;

    fn missing_io_error() -> Arc<io::Error> {
        Arc::new(io::Error::new(io::ErrorKind::NotFound, "missing"))
    }

    fn incompatible_index() -> Incompatibility {
        Incompatibility::CompressionMismatch {
            library_compression_format: "lz4".into(),
            index_compression_format: "zstd".into(),
        }
    }

    #[test]
    fn open_failure_error_maps_only_proven_absence_to_not_found() {
        let path = PathBuf::from("/missing/index");
        let cases = [
            TantivyError::from(OpenDirectoryError::DoesNotExist(path.clone())),
            TantivyError::from(OpenDirectoryError::wrap_io_error(
                io::Error::new(io::ErrorKind::NotFound, "missing"),
                path.clone(),
            )),
            TantivyError::from(OpenReadError::FileDoesNotExist(path.clone())),
            TantivyError::from(OpenReadError::wrap_io_error(
                io::Error::new(io::ErrorKind::NotFound, "missing"),
                path.clone(),
            )),
            TantivyError::IoError(missing_io_error()),
        ];
        for case in cases {
            let mapped = open_failure_error(case);
            match mapped {
                LexicalError::NotFound(message) => {
                    assert!(
                        message.contains("missing")
                            || message.contains(&path.display().to_string())
                    );
                }
                other => panic!("absence must map to NotFound, got {other:?}"),
            }
        }
    }

    #[test]
    fn open_failure_error_preserves_corruption_and_incompatibility() {
        let corrupt = open_failure_error(TantivyError::DataCorruption(
            DataCorruption::comment_only("bad meta"),
        ));
        assert!(matches!(corrupt, LexicalError::Corrupt(_)));
        assert!(corrupt.to_string().contains("bad meta"));

        let direct = open_failure_error(TantivyError::IncompatibleIndex(incompatible_index()));
        assert!(matches!(direct, LexicalError::VersionMismatch(_)));

        let read = open_failure_error(TantivyError::from(OpenReadError::IncompatibleIndex(
            incompatible_index(),
        )));
        assert!(matches!(read, LexicalError::VersionMismatch(_)));
    }

    #[test]
    fn open_failure_error_keeps_other_failures_as_backend_errors() {
        let not_a_directory = open_failure_error(TantivyError::from(
            OpenDirectoryError::NotADirectory(PathBuf::from("/tmp/file")),
        ));
        assert!(matches!(not_a_directory, LexicalError::Backend(_)));

        let permission = open_failure_error(TantivyError::from(OpenReadError::wrap_io_error(
            io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
            PathBuf::from("/locked/meta"),
        )));
        assert!(matches!(permission, LexicalError::Backend(_)));
    }
}

#[cfg(test)]
mod codec_and_tokenizer_tests {
    use super::*;
    use std::path::PathBuf;
    use tantivy::tokenizer::TokenStream as _;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-search/codec")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fresh_dir_passes_verify_and_open_stamps_marker() {
        let dir = scratch("fresh");
        verify_codec(&dir).expect("fresh dir blessed");
        let backend = TantivyBackend::open(&dir).expect("open fresh");
        drop(backend);
        let stamped = std::fs::read_to_string(codec_marker_path(&dir)).unwrap();
        assert_eq!(stamped.trim(), CODEC_VERSION);
    }

    #[test]
    fn queryd_poll_never_observes_meta_without_marker() {
        // Regression for a real pair-start race: the query daemon's
        // mirror-open polls for meta.json and opens the instant it appears.
        // If the codec marker were stamped AFTER meta.json materialized, the
        // poll could catch meta.json-without-marker and misread a brand-new
        // index as a legacy one (VersionMismatch), aborting queryd startup.
        // The ingest open must stamp the marker BEFORE meta.json can exist.
        let dir = scratch("pair-race");
        let dir_for_open = dir.clone();
        let opener = std::thread::spawn(move || {
            TantivyBackend::open(&dir_for_open).expect("ingest opens fresh");
        });
        let meta = dir.join("meta.json");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && !meta.exists() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(meta.exists(), "ingest open must materialize meta.json");
        // Critical invariant the moment meta.json appears: the marker is
        // already stamped and verify passes — the queryd startup sequence.
        assert!(
            codec_marker_path(&dir).exists(),
            "marker must be stamped before meta.json appears"
        );
        verify_codec(&dir).expect("queryd verify passes at the poll instant");
        TantivyBackend::open_read_only(&dir).expect("queryd mirror opens");
        opener.join().expect("ingest open completes");
    }

    #[test]
    fn matching_marker_verifies_ok() {
        let dir = scratch("match");
        write_codec_marker(&dir).unwrap();
        assert!(verify_codec(&dir).is_ok());
    }

    #[test]
    fn stale_marker_is_version_mismatch() {
        let dir = scratch("stale");
        std::fs::write(codec_marker_path(&dir), b"1").unwrap();
        assert!(matches!(
            verify_codec(&dir),
            Err(LexicalError::VersionMismatch(_))
        ));
    }

    #[test]
    fn legacy_index_without_marker_is_version_mismatch() {
        let dir = scratch("legacy");
        std::fs::write(dir.join("meta.json"), b"{}").unwrap();
        assert!(matches!(
            verify_codec(&dir),
            Err(LexicalError::VersionMismatch(_))
        ));
    }

    #[test]
    fn unreadable_marker_is_backend_error() {
        let dir = scratch("unreadable");
        // a directory where the marker file should be → non-NotFound read error
        std::fs::create_dir_all(codec_marker_path(&dir)).unwrap();
        assert!(matches!(verify_codec(&dir), Err(LexicalError::Backend(_))));
    }

    #[test]
    fn body_tokenizer_emits_unigram_and_bigram() {
        let mut tokenizer = ListNodeTokenizer;
        let mut stream = tantivy::tokenizer::Tokenizer::token_stream(&mut tokenizer, "北京");
        let mut got: Vec<(String, usize)> = Vec::new();
        while stream.advance() {
            let t = stream.token();
            got.push((t.text.clone(), t.position));
        }
        assert!(got.iter().any(|(t, p)| t == "北" && *p == 0));
        assert!(got.iter().any(|(t, p)| t == "京" && *p == 1));
        assert!(got.iter().any(|(t, p)| t == "北京" && *p == 0));
    }
}
