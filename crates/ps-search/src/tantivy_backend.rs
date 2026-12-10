//! Tantivy-backed SearchBackend — Candidate A of the Batch 0E bake-off.
//!
//! Field layout (authority doc §20.2):
//! - `name`/`path`: simple word tokenizer (phrase-capable), stored
//! - `name_n`/`path_n`: ngram(2..=8) tokenizer (prefix/substring-capable)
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

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use std::ops::Bound;
use tantivy::collector::TopDocs;
use tantivy::index::{SegmentId as TantivySegmentId, SegmentMeta};
use tantivy::indexer::{LogMergePolicy, MergeCandidate, MergePolicy, NoMergePolicy};
use tantivy::query::{
    AllQuery, BooleanQuery, BoostQuery, ConstScoreQuery, EmptyQuery, FuzzyTermQuery, Occur,
    PhraseQuery, Query, RangeQuery, RegexQuery, TermQuery,
};
use tantivy::schema::{
    IndexRecordOption, NumericOptions, Schema, SchemaBuilder, TextFieldIndexing, TextOptions,
    Value as _,
};
use tantivy::tokenizer::{RemoveLongFilter, SimpleTokenizer, TextAnalyzer};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Term};

use crate::backend::{
    CommitToken, CompactBudget, FieldFilter, FilterExpr, IndexOp, LexicalError, LexicalField,
    LexicalHit, LexicalRequest, LexicalResult, LexicalTopK, MAX_BATCH_OPS, MAX_TOP_K,
    SearchBackend, SearchDoc, SearchStats, fuzzy_eligible, normalize_raw_path,
};
use crate::memory_backend::{MAX_NGRAM, MIN_NGRAM, is_lone_cjk, query_bigrams, tokenize};
use crate::merge_meter::MergeRun;
use crate::query_expr::{QueryExpr, parse_query};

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
/// `LogMergePolicy` level spacing (tantivy default). Levels are
/// exponentially growing size intervals; 0.75 spaces them slightly finer
/// than whole `log2` octaves.
const MERGE_LEVEL_LOG_SIZE: f64 = 0.75;
/// Minimum level size passed to `LogMergePolicy`. tantivy's default is
/// 10_000, which collapses every sub-10k segment into ONE level — a
/// 200-doc segment would then be merged with a pile of 1-doc newcomers,
/// reintroducing the write-amplification defect this crate's
/// comparable-size contract (§38C.2) forbids. With layer size 1 the levels
/// are `log2`-spaced, matching the previous tier guard.
const MERGE_MIN_LAYER_SIZE: u32 = 1;
/// Delete ratio above which `LogMergePolicy` triggers a merge even for a
/// level with too few segments — the single-segment tombstone expunge path.
/// Matches the old `delete_heavy` rule (`deleted*4 >= max` ⇔ ratio ≥ 0.25).
const MERGE_DEL_DOCS_RATIO: f32 = 0.25;

/// Deterministic backend-local merge governor (doc §38C). Same-size tier
/// selection is delegated to Tantivy's `LogMergePolicy`; Omni only imposes
/// hard bounds on top, so this crate no longer carries a second
/// "are these segments comparable" algorithm:
///
/// - mature-segment exclusion: a segment above `max_candidate_docs` is
///   never rewritten (both `LogMergePolicy.max_docs_before_merge` and a
///   defensive filter in [`bound_candidate`]);
/// - at most `max_candidate_segments` inputs per merge;
/// - at most `max_candidate_total_docs` live docs per merge;
/// - one candidate per call, smallest qualifying level first, so each
///   geometric level is rewritten once and the merged output graduates
///   upward instead of re-entering the same level (bounded fan-out, bounded
///   write amplification, no cascade).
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

/// A segment is delete-heavy when at least a quarter of its max docs are
/// tombstones (doc §38C.2). Such segments are reclaimed promptly, even when
/// they sit alone in their level (single-segment expunge).
fn delete_heavy(segment: &SegmentMeta) -> bool {
    let max_docs = segment.max_doc();
    segment.has_deletes() && segment.num_deleted_docs().saturating_mul(4) >= max_docs
}

fn meta_of(segments: &[SegmentMeta], id: TantivySegmentId) -> Option<&SegmentMeta> {
    segments.iter().find(|meta| meta.id() == id)
}

fn has_delete_heavy(segments: &[SegmentMeta], ids: &[TantivySegmentId]) -> bool {
    ids.iter()
        .filter_map(|id| meta_of(segments, *id))
        .any(delete_heavy)
}

fn candidate_max_docs(segments: &[SegmentMeta], ids: &[TantivySegmentId]) -> u32 {
    ids.iter()
        .filter_map(|id| meta_of(segments, *id))
        .map(|meta| meta.num_docs())
        .max()
        .unwrap_or(0)
}

/// Hard-cap one `LogMergePolicy` level candidate:
///
/// - never rewrite a mature segment (`num_docs > max_candidate_docs`);
/// - never merge more than `max_candidate_segments` inputs;
/// - never exceed `max_candidate_total_docs` live docs in one merge.
///
/// Within the level the LARGEST members are preferred: the merged output is
/// most likely to graduate to a higher level, so the level shrinks fastest
/// per merge while the tiny tail keeps merging among itself (bounded
/// fan-out, bounded write amplification).
fn bound_candidate(
    segments: &[SegmentMeta],
    candidate: &[TantivySegmentId],
    config: MergePolicyConfig,
) -> Vec<TantivySegmentId> {
    let mut pool = candidate
        .iter()
        .filter_map(|id| meta_of(segments, *id))
        .filter(|meta| meta.num_docs() <= config.max_candidate_docs)
        .collect::<Vec<_>>();
    pool.sort_unstable_by_key(|meta| std::cmp::Reverse(meta.num_docs()));
    let mut bounded: Vec<TantivySegmentId> = Vec::with_capacity(config.max_candidate_segments);
    let mut total_docs = 0u64;
    for meta in pool {
        if bounded.len() == config.max_candidate_segments {
            break;
        }
        let docs = u64::from(meta.num_docs());
        if total_docs.saturating_add(docs) > u64::from(config.max_candidate_total_docs) {
            // A whole extra segment no longer fits the budget; later members
            // are smaller, so the break keeps the candidate same-size.
            break;
        }
        bounded.push(meta.id());
        total_docs += docs;
    }
    bounded
}

fn bounded_merge_candidates(
    segments: &[SegmentMeta],
    config: MergePolicyConfig,
) -> Vec<MergeCandidate> {
    if segments.len() < config.min_segments && !segments.iter().any(delete_heavy) {
        return Vec::new();
    }
    // No eligible input (including the `max_candidate_docs == 0` test lever
    // and the sane case of a mature-only index): nothing can be rewritten.
    if segments
        .iter()
        .all(|segment| segment.num_docs() > config.max_candidate_docs)
    {
        return Vec::new();
    }
    // Same-size tier selection → Tantivy `LogMergePolicy` (doc §38C / B0
    // merge 收口). Its log levels group only comparable segments, and its
    // delete ratio unlocks single-segment tombstone expunge.
    let mut policy = LogMergePolicy::default();
    policy.set_min_num_segments(config.min_segments);
    policy.set_max_docs_before_merge(config.max_candidate_docs as usize);
    policy.set_min_layer_size(MERGE_MIN_LAYER_SIZE);
    policy.set_level_log_size(MERGE_LEVEL_LOG_SIZE);
    policy.set_del_docs_ratio_before_merge(MERGE_DEL_DOCS_RATIO);
    let mut levels = policy.compute_merge_candidates(segments);
    // Drain order: delete-heavy levels first (tombstone reclamation is
    // urgent), then by ascending level size (bottom-up; one geometric level
    // rewritten once per call bounds write amplification).
    levels.sort_by_key(|candidate| {
        (
            has_delete_heavy(segments, &candidate.0) as u8,
            candidate_max_docs(segments, &candidate.0),
        )
    });
    for candidate in levels {
        let bounded = bound_candidate(segments, &candidate.0, config);
        if bounded.is_empty() {
            continue;
        }
        let single_expunge = bounded.len() == 1 && has_delete_heavy(segments, &bounded);
        if bounded.len() >= config.min_segments || single_expunge {
            return vec![MergeCandidate(bounded)];
        }
    }
    Vec::new()
}

fn is_merge_segment_conflict(error: &tantivy::TantivyError) -> bool {
    matches!(
        error,
        tantivy::TantivyError::InvalidArgument(message)
            if message.contains("could not be found in the SegmentManager")
    )
}

/// Merge execution is deliberately decoupled from the indexing write path:
/// the writer runs `NoMergePolicy` so tantivy never merges asynchronously or
/// unbudgeted during ingest commits. All merges happen synchronously in
/// `compact()` under the caller's budget plus the Omni hard caps (max
/// candidate segments / docs / mature exclusion), which makes merge write
/// amplification deterministic and measurable. Production must call
/// `compact()` on a maintenance interval to keep segment fan-out bounded.
fn configure_merge_policy(writer: &mut IndexWriter) {
    writer.set_merge_policy(Box::new(NoMergePolicy));
}

/// Whole-token `ps-text::fold` filter. `SimpleTokenizer` emits one token per
/// alphanumeric run, so folding the finished token is exactly the reference
/// `tokenize` alphabet (lowercase + full-width + diacritic + traditional
/// Chinese), and the token byte offsets stay the source offsets.
#[derive(Clone, Default)]
struct FoldFilter;

#[derive(Clone)]
struct FoldFilterTokenizer<T> {
    tokenizer: T,
    buffer: String,
}

pub struct FoldFilterTokenStream<'a, T> {
    tail: T,
    buffer: &'a mut String,
}

impl tantivy::tokenizer::TokenFilter for FoldFilter {
    type Tokenizer<T: tantivy::tokenizer::Tokenizer> = FoldFilterTokenizer<T>;

    fn transform<T: tantivy::tokenizer::Tokenizer>(self, tokenizer: T) -> FoldFilterTokenizer<T> {
        FoldFilterTokenizer {
            tokenizer,
            buffer: String::new(),
        }
    }
}

impl<T: tantivy::tokenizer::Tokenizer> tantivy::tokenizer::Tokenizer for FoldFilterTokenizer<T> {
    type TokenStream<'a> = FoldFilterTokenStream<'a, T::TokenStream<'a>>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        self.buffer.clear();
        FoldFilterTokenStream {
            tail: self.tokenizer.token_stream(text),
            buffer: &mut self.buffer,
        }
    }
}

impl<T: tantivy::tokenizer::TokenStream> tantivy::tokenizer::TokenStream
    for FoldFilterTokenStream<'_, T>
{
    fn advance(&mut self) -> bool {
        if !self.tail.advance() {
            return false;
        }
        self.buffer.clear();
        ps_text::fold_into(self.buffer, &self.tail.token().text);
        std::mem::swap(&mut self.tail.token_mut().text, self.buffer);
        true
    }

    fn token(&self) -> &tantivy::tokenizer::Token {
        self.tail.token()
    }

    fn token_mut(&mut self) -> &mut tantivy::tokenizer::Token {
        self.tail.token_mut()
    }
}

fn simple_analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(SimpleTokenizer::default())
        .filter(RemoveLongFilter::limit(64))
        .filter(FoldFilter)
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

/// Folding n-gram tokenizer: fold the whole field first, then emit every
/// 2..=8 **folded** character n-gram. This is the substring flank the query
/// side mirrors (`memory_backend::name_path_term_match`), so `café`/`cafe`,
/// `Ａ１`/`a1` and traditional/simplified spellings all produce the same
/// grams. Offsets map each gram back to the source byte range of its first
/// and last source character (an expansion such as `ß` -> `ss` shares one
/// source range).
#[derive(Clone)]
struct FoldedNgramTokenizer {
    min_gram: usize,
    max_gram: usize,
}

struct FoldedNgramTokenStream {
    chars: Vec<(char, usize, usize)>,
    start: usize,
    gram_len: usize,
    min_gram: usize,
    max_gram: usize,
    token: tantivy::tokenizer::Token,
}

impl FoldedNgramTokenizer {
    fn new(min_gram: usize, max_gram: usize) -> Self {
        Self { min_gram, max_gram }
    }
}

impl tantivy::tokenizer::Tokenizer for FoldedNgramTokenizer {
    type TokenStream<'a> = FoldedNgramTokenStream;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> Self::TokenStream<'a> {
        FoldedNgramTokenStream {
            chars: ps_text::fold_chars(text),
            start: 0,
            gram_len: self.min_gram,
            min_gram: self.min_gram,
            max_gram: self.max_gram,
            token: tantivy::tokenizer::Token::default(),
        }
    }
}

impl tantivy::tokenizer::TokenStream for FoldedNgramTokenStream {
    fn advance(&mut self) -> bool {
        let total = self.chars.len();
        loop {
            if self.start >= total {
                return false;
            }
            let end = self.start + self.gram_len;
            if end > total {
                self.start += 1;
                self.gram_len = self.min_gram;
                continue;
            }
            self.token.text.clear();
            for (ch, _, _) in &self.chars[self.start..end] {
                self.token.text.push(*ch);
            }
            self.token.offset_from = self.chars[self.start].1;
            self.token.offset_to = self.chars[end - 1].2;
            // NgramTokenizer keeps every gram at position 0; the ngram field
            // is only ever queried by term, never by phrase.
            self.token.position = 0;
            if self.gram_len == self.max_gram {
                self.start += 1;
                self.gram_len = self.min_gram;
            } else {
                self.gram_len += 1;
            }
            return true;
        }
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
    // FoldedNgramTokenizer applies `ps-text::fold` (lowercase + full-width +
    // diacritic + traditional Chinese) so mixed-case or accented names are
    // found by the same folded substring query.
    if MIN_NGRAM > 0 && MIN_NGRAM <= MAX_NGRAM {
        index.tokenizers().register(
            "ps_ngram",
            TextAnalyzer::builder(FoldedNgramTokenizer::new(MIN_NGRAM, MAX_NGRAM)).build(),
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
    /// Dedicated OCR-text field (photo OCR / scanned-PDF OCR,
    /// ADR-MODEL-002). `None` when the on-disk index predates the
    /// field: the backend falls back to `body` so old indexes keep
    /// serving without a forced reindex (their OCR text stays labeled
    /// "正文" until the root is reindexed).
    ocr: Option<tantivy::schema::Field>,
    /// Filter-only source existence tags. Optional for legacy indexes; old
    /// objects answer "no source" rather than pretending the filter is off.
    source_ocr: Option<tantivy::schema::Field>,
    source_asr: Option<tantivy::schema::Field>,
    source_image_semantic: Option<tantivy::schema::Field>,
    /// Raw full-path term dictionary for directory-prefix filters (doc
    /// §17.1). Optional: pre-`path_raw` indexes open with `None` and a
    /// prefix filter fails loudly ("reindex required") instead of silently
    /// matching nothing.
    path_raw: Option<tantivy::schema::Field>,
}

fn build_schema() -> (Schema, SchemaHolder) {
    build_schema_with_ngram_option(IndexRecordOption::WithFreqs)
}

/// Schema factory parameterised on the n-gram record option so a regression
/// test can materialise a pre-optimisation on-disk index (`WithFreqsAndPositions`)
/// and prove it still opens with the current build.
fn build_schema_with_ngram_option(ngram_option: IndexRecordOption) -> (Schema, SchemaHolder) {
    let word_indexing = TextFieldIndexing::default()
        .set_tokenizer("ps_simple")
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    // N-gram fields are only ever matched by whole-term TermQuery/ConstScore
    // clauses; the folded tokenizer puts every gram at position 0, so phrase
    // positions carry no usable information. WithFreqs keeps BM25 term
    // frequencies and fieldnorms intact (ranking unchanged) while dropping
    // the per-position postings - measured at ~47 MiB on the 31k-file
    // content index.
    let ngram_indexing = TextFieldIndexing::default()
        .set_tokenizer("ps_ngram")
        .set_index_option(ngram_option);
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
        .set_indexing_options(raw_indexing.clone());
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
    // 4C section label (doc §71 "Book → Chapter", "Movie → Scene",
    // "PDF → Page"): `chapter-2:初雪` / `scene-3` / `page-17` —
    // word-tokenized, indexed, STORED so a content hit can surface its
    // section (PDF hit-page nav, doc §12.2/§18.3). Older unstored-section
    // indexes still open: stored reads yield `None` and the anchor line is
    // honestly omitted until reindex.
    let section = builder.add_text_field(
        "section",
        TextOptions::default()
            .set_stored()
            .set_indexing_options(body_indexing.clone()),
    );
    // OCR-derived text lane (ADR-MODEL-002): word-tokenized like body,
    // but STORED so the evidence heuristic can check "which lane matched"
    // without re-querying (doc §11.2/§32 "OCR" label). Bounded per
    // segment: photo/scanned-PDF OCR lines are short. Old indexes
    // (no `ocr` slot) open gracefully with `holder.ocr = None`.
    let ocr_text: TextOptions = TextOptions::default()
        .set_stored()
        .set_indexing_options(body_indexing);
    let ocr = builder.add_text_field("ocr", ocr_text);
    let source_tag = TextOptions::default().set_indexing_options(raw_indexing.clone());
    let source_ocr = builder.add_text_field("source_ocr", source_tag.clone());
    let source_asr = builder.add_text_field("source_asr", source_tag.clone());
    let source_image_semantic = builder.add_text_field("source_image_semantic", source_tag);
    // Raw path term (doc §17.1): the whole path as ONE term, normalized
    // (`normalize_raw_path`) and filter-only — never tokenized, never
    // stored, never queried as a lexical clause. RangeQuery over this
    // field implements directory-prefix filtering.
    let path_raw = builder.add_text_field(
        "path_raw",
        TextOptions::default().set_indexing_options(raw_indexing),
    );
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
            ocr: Some(ocr),
            path_raw: Some(path_raw),
            source_ocr: Some(source_ocr),
            source_asr: Some(source_asr),
            source_image_semantic: Some(source_image_semantic),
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
fn ensure_schema_matches(stored: &Schema, holder: &mut SchemaHolder) -> LexicalResult<()> {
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
    // OCR lane is OPTIONAL: a pre-OCR index (no `ocr` slot) opens
    // gracefully — OCR text was written into `body` there, so old
    // roots keep serving (labeled "正文") until reindexed. A present
    // `ocr` slot must sit exactly where this build expects it.
    let ocr_slot = stored
        .fields()
        .find(|(_, entry)| entry.name() == "ocr")
        .map(|(field, _)| field);
    match ocr_slot {
        Some(field) if Some(field) == holder.ocr => {}
        Some(field) => {
            return Err(LexicalError::VersionMismatch(format!(
                "stored index schema has `ocr` at an unexpected slot (expected {:?}, got {field:?}) — rebuild/reindex required",
                holder.ocr
            )));
        }
        None => {
            holder.ocr = None;
        }
    }
    // `path_raw` is likewise optional: a pre-`path_raw` index keeps serving
    // every query; directory-prefix filters on it fail loudly at query
    // time (see `root_query`).
    let path_raw_slot = stored
        .fields()
        .find(|(_, entry)| entry.name() == "path_raw")
        .map(|(field, _)| field);
    match path_raw_slot {
        Some(field) if Some(field) == holder.path_raw => {}
        Some(field) => {
            return Err(LexicalError::VersionMismatch(format!(
                "stored index schema has `path_raw` at an unexpected slot (expected {:?}, got {field:?}) — rebuild/reindex required",
                holder.path_raw
            )));
        }
        None => {
            holder.path_raw = None;
        }
    }
    for (slot, name) in [
        (&mut holder.source_ocr, "source_ocr"),
        (&mut holder.source_asr, "source_asr"),
        (&mut holder.source_image_semantic, "source_image_semantic"),
    ] {
        let stored_slot = stored
            .fields()
            .find(|(_, entry)| entry.name() == name)
            .map(|(field, _)| field);
        match stored_slot {
            Some(field) if Some(field) == *slot => {}
            Some(field) => {
                return Err(LexicalError::VersionMismatch(format!(
                    "stored index schema has `{name}` at an unexpected slot (expected {:?}, got {field:?}) — rebuild/reindex required",
                    slot
                )));
            }
            None => {
                *slot = None;
            }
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
const CODEC_VERSION: &str = "3";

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
            "search codec marker is `{}` but this build requires `{CODEC_VERSION}` — reindex required (A.5.4 CJK bigram + ngram min_gram 1\u{2192}2 + ps-text fold normalization)",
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

/// On-disk generation watermark (doc §74 generation publication, GP-1). The
/// ingest process rewrites this tiny file after every content-changing
/// commit so a SEPARATE query process (queryd) can observe cross-process
/// generations (doc §22.2 upgrade semantics; 附录 A.3.1 freshness token).
/// Value `1` = fresh index that has not committed yet (the in-RAM starting
/// generation); every `apply_batch`/`delete_all_documents` bumps it by one.
/// Unlike the §22.2 `CURRENT` pointer it does not select a generation
/// directory — the flat layout's generations are the commit counter itself.
const GENERATION_MARKER: &str = "ps_generation";

fn generation_marker_path(dir: &Path) -> PathBuf {
    dir.join(GENERATION_MARKER)
}

/// Serializes watermark rewrites. Production runs one ingest writer per
/// data dir (the per-backend writer Mutex already serializes commits), but
/// hard stress or a future multi-writer layout must never tear or lose the
/// tiny pointer file through the shared `.tmp` name; a global lock here is
/// at most one futile file write per commit. Poison cannot wedge the
/// watermark back into silence — recover the guard.
static GENERATION_MARKER_WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Bounded atomic rewrite of the generation watermark: tmp file in the same
/// directory + rename-over. Windows renames over a concurrently-locked
/// target can intermittently fail with ERROR_ACCESS_DENIED when another
/// thread commits on the same directory at the same instant
/// (quickwit-oss/tantivy #2847; see the vendored `atomic_write` fix);
/// retried with short backoff — worst case ~20+40+80ms per write.
fn write_generation_marker(dir: &Path, generation: u64) -> LexicalResult<()> {
    let _guard = GENERATION_MARKER_WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let final_path = generation_marker_path(dir);
    let tmp_path = dir.join(format!("{GENERATION_MARKER}.tmp"));
    std::fs::write(&tmp_path, format!("{generation}\n"))
        .map_err(|e| engine_error(format!("write generation watermark tmp: {e}")))?;
    const RENAME_RETRIES: usize = 3;
    let mut attempts = 0usize;
    loop {
        match std::fs::rename(&tmp_path, &final_path) {
            Ok(()) => return Ok(()),
            Err(err)
                if err.kind() == std::io::ErrorKind::PermissionDenied
                    && attempts < RENAME_RETRIES =>
            {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(20 << attempts));
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(engine_error(format!(
                    "publish generation watermark rename: {err}"
                )));
            }
        }
    }
}

/// Reads the persisted generation watermark. A missing file (fresh index
/// with no commit yet) reads as `1`, the in-RAM starting generation; a
/// non-decimal payload is surfaced as `Corrupt`, never silently the default.
fn read_generation_marker(dir: &Path) -> LexicalResult<u64> {
    match std::fs::read_to_string(generation_marker_path(dir)) {
        Ok(text) => text.trim().parse::<u64>().map_err(|_| {
            LexicalError::Corrupt(format!(
                "generation watermark `{}` is not a decimal id",
                generation_marker_path(dir).display()
            ))
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(1),
        Err(err) => Err(engine_error(format!("read generation watermark: {err}"))),
    }
}

/// Starting in-RAM generation for a disk-backed backend: the persisted
/// watermark when this dir has already published one, else `1` (fresh,
/// pre-first-commit). Read once at open; afterwards the in-RAM counter is
/// monotone for THIS process and the watermark stays the cross-process
/// source of truth. In-RAM backends (no dir) start at 1.
fn initial_generation(dir: &Path) -> LexicalResult<u64> {
    if dir.as_os_str().is_empty() {
        return Ok(1);
    }
    read_generation_marker(dir)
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
    /// Index directory (empty for in-RAM backends): lets the merge meter
    /// measure output-segment bytes so merge write amplification is visible.
    dir: PathBuf,
    /// Cumulative + recent-run merge telemetry (doc §38C.1).
    merge_meter: Mutex<crate::merge_meter::MergeMeter>,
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
            LexicalField::Ocr => {
                let f = self.ocr.unwrap_or(self.body);
                (f, f)
            }
            LexicalField::SourceOcr
            | LexicalField::SourceAsr
            | LexicalField::SourceImageSemantic => (self.body, self.body),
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
    // tantivy 0.26 asserts `terms.len() > 1` inside `PhraseQuery::new`
    // (third_party/tantivy-0.26.1/src/query/phrase_query/phrase_query.rs).
    // Quoted single-word input such as `"activity"` therefore panicked the
    // query worker; the caller only saw an 800 ms deadline expiry. A
    // one-term phrase is by definition a plain term match, and a zero-term
    // phrase must match nothing instead of matching everything.
    match tokens.len() {
        0 => Box::new(EmptyQuery),
        1 => term_query(field, &tokens[0]),
        _ => Box::new(PhraseQuery::new(
            tokens.iter().map(|tk| term_of(field, tk)).collect(),
        )),
    }
}

fn has_non_ascii(tokens: &[String]) -> bool {
    tokens.iter().any(|tk| !tk.is_ascii())
}

/// Single non-ASCII character (one hanzi, kana, hangul syllable ...) matched
/// as a substring of a word field. `ps_simple` keeps a whole CJK run as one
/// token, so a hanzi can never be a token of `猫狗.jpg`, and the substring
/// flank starts at `MIN_NGRAM == 2`. Widening the ngram dictionary would
/// require a full reindex (forbidden by the beta release rules); a regex over
/// the existing word dictionary needs none. Measured on the live 1.29M-doc
/// staging index: 12-22 ms per field versus 117-400 ms for the ngram fields,
/// and the match set is identical for a CJK run, because such a run is one
/// token that contains the character.
///
/// The pattern is built from exactly ONE non-ASCII character, so no regex
/// metacharacter can appear. `None` means "not this shape" (ASCII, or more
/// than one char) and the caller keeps its existing clauses.
fn single_cjk_substring_query(
    field: tantivy::schema::Field,
    token: &str,
) -> Option<Box<dyn Query>> {
    if !is_lone_cjk(token) {
        return None;
    }
    let pattern = format!(".*{token}.*");
    RegexQuery::from_pattern(&pattern, field)
        .ok()
        .map(|query| Box::new(query) as Box<dyn Query>)
}

/// Long all-`is_alphanumeric` needle (more than [`MAX_NGRAM`] characters)
/// matched as a substring of a word field. The n-gram dictionary tops out at
/// `MAX_NGRAM` characters and the word field holds whole runs, so neither
/// exact-term clause can find a longer run: a 12-hanzi fragment would miss a
/// longer file name. One regex scan over the word dictionary fixes that with
/// the same cost class as the lone-hanzi clause (12-22 ms/field, measured on
/// the 1.29M-doc staging index). `tokenize` only emits alphanumeric runs, so
/// the concatenated needle can never contain a regex metacharacter.
fn long_substring_query(field: tantivy::schema::Field, needle: &str) -> Option<Box<dyn Query>> {
    if needle.chars().count() <= MAX_NGRAM {
        return None;
    }
    let pattern = format!(".*{needle}.*");
    RegexQuery::from_pattern(&pattern, field)
        .ok()
        .map(|query| Box::new(query) as Box<dyn Query>)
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
    query_lower: &str,
    and_terms: bool,
) -> Option<(Occur, Box<dyn Query>)> {
    if matches!(
        field,
        LexicalField::SourceOcr | LexicalField::SourceAsr | LexicalField::SourceImageSemantic
    ) {
        return None;
    }
    let (word_field, ngram_field) = schema.pair(field);
    let boost = request.boosts.get(&field).copied().unwrap_or(1.0);
    let inner: Box<dyn Query> = match tokens.len() {
        1 => match field {
            LexicalField::Extension => term_query(word_field, &tokens[0]),
            LexicalField::Body | LexicalField::Section | LexicalField::Ocr => {
                term_query(word_field, &tokens[0])
            }
            LexicalField::Name | LexicalField::Path => {
                // One hanzi has no word-token boundary to hit (the whole CJK
                // run is one token) and sits below the ngram floor, so the
                // regex substring clause is the only clause that can find it
                // (ADR-SEARCH-001 addendum). It is scored as a CONSTANT on
                // purpose: when the same hanzi also happens to be its own
                // token (`國 産 TS系 列 ... 大 秀`) BM25 handed that row a
                // 2-4x boost over a hanzi embedded in a run (`复旦大学`), so
                // rename/OCR debris outranked real names (UAT 2026-11-19).
                // Ordering for this query shape is the rerank's job
                // (`rerank::single_cjk_quality`), not BM25's. The ngram
                // clause cannot match: its floor is MIN_NGRAM >= 2.
                match single_cjk_substring_query(word_field, &tokens[0]) {
                    Some(regex) => Box::new(ConstScoreQuery::new(regex, 1.0)),
                    // A single alphanumeric run longer than MAX_NGRAM has no
                    // ngram term (the dictionary stops at 8 chars) and is not
                    // a word term of a longer name, so both exact clauses
                    // miss it. One word-dictionary scan finds any substring
                    // of a longer run without a reindex: typing
                    // `EkuOMCAUw` must hit `EkuOMCAUwAAIsnp.jpg`.
                    None => match long_substring_query(word_field, &tokens[0]) {
                        Some(regex) => Box::new(ConstScoreQuery::new(regex, 1.0)),
                        None => Box::new(BooleanQuery::new(vec![
                            (Occur::Should, term_query(word_field, &tokens[0])),
                            (Occur::Should, term_query(ngram_field, &tokens[0])),
                        ]
                            as Vec<(Occur, Box<dyn Query>)>)),
                    },
                }
            }
            LexicalField::SourceOcr
            | LexicalField::SourceAsr
            | LexicalField::SourceImageSemantic => return None,
        },
        _ if and_terms && tokens.iter().all(|t| t.is_ascii()) => {
            // A.5.3 AND-of-terms (doc 附录 A.5.3): every token must match
            // in the field, with the contiguous phrase boosted on top —
            // "annual report" now also hits "annual quarterly report"
            // (recall) while the contiguous form outranks it (precision
            // ladder). Extension is a raw single-value field: no term-AND.
            match field {
                LexicalField::Extension => return None,
                LexicalField::Name | LexicalField::Path => {
                    // File name/path keep the substring flank per token, the
                    // same rule the single-token arm uses: typing `IMG_2016`
                    // must still hit `IMG_20160918.jpg`, and `reports`
                    // satisfying `report` is exactly what a launcher substring
                    // search means. AND still spans every token, so this only
                    // widens each clause, never the conjunction.
                    let mut clauses: Vec<(Occur, Box<dyn Query>)> =
                        Vec::with_capacity(tokens.len() + 1);
                    for token in tokens {
                        let token_query: Box<dyn Query> = if token.chars().count() < MIN_NGRAM {
                            term_query(word_field, token)
                        } else {
                            // Same >MAX_NGRAM rule as the single-token arm:
                            // without the word-dictionary scan an AND query
                            // whose token is longer than 8 chars can never be
                            // satisfied, so it would silently drop the row.
                            match long_substring_query(word_field, token) {
                                Some(regex) => Box::new(ConstScoreQuery::new(regex, 1.0)),
                                None => Box::new(BooleanQuery::new(vec![
                                    (Occur::Should, term_query(word_field, token)),
                                    (Occur::Should, term_query(ngram_field, token)),
                                ]
                                    as Vec<(Occur, Box<dyn Query>)>)),
                            }
                        };
                        clauses.push((Occur::Must, token_query));
                    }
                    clauses.push((
                        Occur::Should,
                        Box::new(BoostQuery::new(
                            phrase_query(word_field, tokens),
                            request.and_terms_phrase_boost as f32,
                        )),
                    ));
                    Box::new(BooleanQuery::new(clauses))
                }
                LexicalField::Body | LexicalField::Section | LexicalField::Ocr => {
                    // Content fields have no ngram flank: exact token AND.
                    let mut clauses: Vec<(Occur, Box<dyn Query>)> =
                        Vec::with_capacity(tokens.len() + 1);
                    for token in tokens {
                        clauses.push((Occur::Must, term_query(word_field, token)));
                    }
                    clauses.push((
                        Occur::Should,
                        Box::new(BoostQuery::new(
                            phrase_query(word_field, tokens),
                            request.and_terms_phrase_boost as f32,
                        )),
                    ));
                    Box::new(BooleanQuery::new(clauses))
                }
                LexicalField::SourceOcr
                | LexicalField::SourceAsr
                | LexicalField::SourceImageSemantic => return None,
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
                LexicalField::Body | LexicalField::Section | LexicalField::Ocr => {
                    let bigrams = query_bigrams(query_lower);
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
                                    Box::new(ConstScoreQuery::new(term_query(word_field, bg), 1.0)),
                                    request.cjk_bigram_bonus as f32,
                                )),
                            ));
                        }
                        Box::new(BooleanQuery::new(clauses))
                    }
                }
                LexicalField::Name | LexicalField::Path => {
                    let concat = tokens.concat();
                    match long_substring_query(word_field, &concat) {
                        // Longer than the n-gram dictionary: only one regex
                        // scan can find a substring of a longer run.
                        Some(regex) => Box::new(ConstScoreQuery::new(regex, 1.0)),
                        None => Box::new(BooleanQuery::new(vec![
                            (Occur::Should, term_query(ngram_field, &concat)),
                            (Occur::Should, term_query(word_field, &concat)),
                        ]
                            as Vec<(Occur, Box<dyn Query>)>)),
                    }
                }
                LexicalField::SourceOcr
                | LexicalField::SourceAsr
                | LexicalField::SourceImageSemantic => return None,
            }
        }

        _ => match field {
            // contiguous word phrase only on phrase-capable fields
            LexicalField::Extension => return None,
            LexicalField::Name
            | LexicalField::Path
            | LexicalField::Body
            | LexicalField::Section
            | LexicalField::Ocr => phrase_query(word_field, tokens),
            LexicalField::SourceOcr
            | LexicalField::SourceAsr
            | LexicalField::SourceImageSemantic => return None,
        },
    };
    Some((
        Occur::Should,
        Box::new(BoostQuery::new(inner, boost as f32)),
    ))
}

/// The contract fields a lexical query may match, in boost-evaluation order.
/// Pre-OCR indexes lack the dedicated OCR field (OCR text lives in `body`
/// there), so adding an `ocr` clause would double-match terms.
fn search_fields(schema: &SchemaHolder, request: &LexicalRequest) -> Vec<LexicalField> {
    let mut default = vec![
        LexicalField::Name,
        LexicalField::Path,
        LexicalField::Extension,
        LexicalField::Body,
        LexicalField::Section,
    ];
    if schema.ocr.is_some() {
        default.push(LexicalField::Ocr);
    }
    let Some(allow) = &request.search_fields else {
        return default;
    };
    // Filter-only `Source*` tags and fields this index does not carry are not
    // in `default`, so intersecting with it does both jobs at once. The
    // caller's order wins, duplicates collapse, and `Some(vec![])` stays
    // empty so every caller emits no clause (and thus matches nothing).
    let mut out: Vec<LexicalField> = Vec::with_capacity(allow.len().min(default.len()));
    for field in allow {
        if default.contains(field) && !out.contains(field) {
            out.push(*field);
        }
    }
    out
}

/// Fields the §37.3 typo fallback may touch: Name/Path only, intersected
/// with the request's `search_fields`. Callers must pass the same set here
/// and into `collect_hits` so evidence attribution matches the query.
fn fuzzy_fields(schema: &SchemaHolder, request: &LexicalRequest) -> Vec<LexicalField> {
    let allow = search_fields(schema, request);
    [LexicalField::Name, LexicalField::Path]
        .into_iter()
        .filter(|field| allow.contains(field))
        .collect()
}

/// (main OR-clause) AND (filters)
fn root_query(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    tokens: &[String],
) -> LexicalResult<Option<Box<dyn Query>>> {
    let query_lower = ps_text::fold_str(&request.query);
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for field in search_fields(schema, request) {
        if let Some(clause) = field_clause(
            schema,
            request,
            field,
            tokens,
            &query_lower,
            request.and_terms,
        ) {
            clauses.push(clause);
        }
    }
    if clauses.is_empty() {
        return Ok(None);
    }
    let main = BooleanQuery::new(clauses);
    Ok(Some(finish_root(schema, request, Box::new(main))?))
}

/// Wraps a compiled main query with the hard filters (flat list + expression).
fn finish_root(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    main: Box<dyn Query>,
) -> LexicalResult<Box<dyn Query>> {
    let mut root: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, main)];
    append_filter_clauses(schema, &mut root, &request.filters)?;
    if let Some(expression) = &request.filter_expr {
        root.push((Occur::Must, filter_expr_query(schema, expression)?));
    }
    Ok(Box::new(BooleanQuery::new(root)))
}

/// Global-AND root for the explicit AST: every top-level conjunction term must
/// hold somewhere in the document, and each single term may satisfy any field
/// (name, path, extension, body, section, OCR). That cross-field rule is what
/// makes `annual report` hit a file named `annual.txt` whose body says
/// `report`.
fn root_query_expr(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    expr: &QueryExpr,
) -> LexicalResult<Option<Box<dyn Query>>> {
    let Some(main) = compile_expr(schema, request, expr)? else {
        return Ok(None);
    };
    Ok(Some(finish_root(schema, request, main)?))
}

fn bool_with_min_one(mut clauses: Vec<(Occur, Box<dyn Query>)>) -> Option<Box<dyn Query>> {
    if clauses.is_empty() {
        return None;
    }
    let mut query = BooleanQuery::new(std::mem::take(&mut clauses));
    query.set_minimum_number_should_match(1);
    Some(Box::new(query))
}

/// Compiles one AST node. `None` means "this node cannot match anything in
/// this schema" (for example a multi-token term against the raw `extension`
/// field); callers treat that as a missing conjunct rather than as success.
fn compile_expr(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    expr: &QueryExpr,
) -> LexicalResult<Option<Box<dyn Query>>> {
    match expr {
        QueryExpr::Term(text) => Ok(compile_term(schema, request, text)),
        QueryExpr::Phrase(text) => Ok(compile_phrase(schema, request, text)),
        QueryExpr::And {
            children,
            proximity,
        } => {
            let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(children.len() + 1);
            let mut positive = 0usize;
            for child in children {
                match child {
                    QueryExpr::Not(inner) => {
                        if let Some(query) = compile_expr(schema, request, inner)? {
                            clauses.push((Occur::MustNot, query));
                        }
                    }
                    other => {
                        if let Some(query) = compile_expr(schema, request, other)? {
                            clauses.push((Occur::Must, query));
                            positive += 1;
                        }
                    }
                }
            }
            if positive == 0 {
                return Ok(None);
            }
            if *proximity && let Some(clause) = proximity_clause(schema, request, children) {
                clauses.push(clause);
            }
            Ok(Some(Box::new(BooleanQuery::new(clauses))))
        }
        QueryExpr::Or(children) => {
            let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(children.len());
            for child in children {
                // The parser rejects negation inside an OR, so this arm is
                // defensive only.
                if matches!(child, QueryExpr::Not(_)) {
                    continue;
                }
                if let Some(query) = compile_expr(schema, request, child)? {
                    clauses.push((Occur::Should, query));
                }
            }
            Ok(bool_with_min_one(clauses))
        }
        QueryExpr::Not(_) => Ok(None),
    }
}

/// One whitespace-delimited term. Inside the term every tokenized fragment
/// must hold in the SAME field (a literal `IMG_2016` means `img` AND `2016`),
/// and the term itself may be satisfied by ANY field -- that outer OR is what
/// keeps name+body matches alive across a document-level conjunction.
fn compile_term(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    text: &str,
) -> Option<Box<dyn Query>> {
    let lower = ps_text::fold_str(text);
    let tokens = tokenize(&lower);
    if tokens.is_empty() {
        return None;
    }
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for field in search_fields(schema, request) {
        if let Some((occur, query)) = field_clause(schema, request, field, &tokens, &lower, true) {
            clauses.push((occur, query));
        }
    }
    bool_with_min_one(clauses)
}

/// Quoted phrase: contiguous token sequence on phrase-capable fields only.
/// The raw `extension` field has no positions, so it never participates.
fn compile_phrase(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    text: &str,
) -> Option<Box<dyn Query>> {
    let tokens = tokenize(&ps_text::fold_str(text));
    if tokens.is_empty() {
        return None;
    }
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    // A CJK run is a single word token in the name/path word field
    // (`ps_simple`), so a per-character phrase can never match there and
    // `"季度报告"` would silently return nothing. Contiguity is expressed by
    // the substring n-gram field with the exact concatenated query instead —
    // the same rule the unquoted CJK path uses (ADR-SEARCH-001). A lone
    // hanzi sits below the ngram floor and uses the word-field regex
    // substring clause (ADR-SEARCH-001 addendum) instead of being dropped.
    let cjk_concat = tokens
        .iter()
        .any(|tk| !tk.is_ascii())
        .then(|| tokens.concat());
    for field in search_fields(schema, request) {
        let (word_field, ngram_field) = schema.pair(field);
        let boost = request.boosts.get(&field).copied().unwrap_or(1.0) as f32;
        let inner: Box<dyn Query> = match field {
            LexicalField::Extension
            | LexicalField::SourceOcr
            | LexicalField::SourceAsr
            | LexicalField::SourceImageSemantic => continue,
            LexicalField::Name | LexicalField::Path => match &cjk_concat {
                Some(concat) => {
                    if is_lone_cjk(concat) {
                        match single_cjk_substring_query(word_field, concat) {
                            Some(query) => query,
                            None => continue,
                        }
                    } else if let Some(regex) = long_substring_query(word_field, concat) {
                        // Quoted 9+-hanzi phrase: the n-gram dictionary has no
                        // such token, so fall back to one word-dictionary scan.
                        regex
                    } else {
                        term_query(ngram_field, concat)
                    }
                }
                None => phrase_query(word_field, &tokens),
            },
            LexicalField::Body | LexicalField::Section | LexicalField::Ocr => {
                phrase_query(word_field, &tokens)
            }
        };
        clauses.push((Occur::Should, Box::new(BoostQuery::new(inner, boost))));
    }
    bool_with_min_one(clauses)
}

/// Contiguous-phrase bonus for `a b` (all operands are plain terms). It is a
/// `Should` clause under a `Must`-only boolean, so it moves ranking and can
/// never widen the match set.
fn proximity_clause(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    children: &[QueryExpr],
) -> Option<(Occur, Box<dyn Query>)> {
    let mut tokens: Vec<String> = Vec::new();
    for child in children {
        match child {
            QueryExpr::Term(text) => tokens.extend(tokenize(&ps_text::fold_str(text))),
            _ => return None,
        }
    }
    if tokens.len() < 2 {
        return None;
    }
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    for field in search_fields(schema, request) {
        let (word_field, _) = schema.pair(field);
        match field {
            LexicalField::Extension
            | LexicalField::SourceOcr
            | LexicalField::SourceAsr
            | LexicalField::SourceImageSemantic => continue,
            LexicalField::Name
            | LexicalField::Path
            | LexicalField::Body
            | LexicalField::Section
            | LexicalField::Ocr => {
                let boost = request.boosts.get(&field).copied().unwrap_or(1.0);
                clauses.push((
                    Occur::Should,
                    Box::new(BoostQuery::new(
                        phrase_query(word_field, &tokens),
                        (boost * request.and_terms_phrase_boost) as f32,
                    )),
                ));
            }
        }
    }
    bool_with_min_one(clauses).map(|query| (Occur::Should, query))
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
/// ASCII tokens only ([`fuzzy_eligible`]): a CJK-only query yields no
/// clause, so the fallback returns nothing instead of matching every CJK
/// character in the index.
fn root_query_fuzzy(
    schema: &SchemaHolder,
    request: &LexicalRequest,
    tokens: &[String],
) -> LexicalResult<Option<Box<dyn Query>>> {
    let eligible: Vec<&str> = tokens
        .iter()
        .map(|token| token.as_str())
        .filter(|token| fuzzy_eligible(token))
        .collect();
    if eligible.is_empty() {
        return Ok(None);
    }
    // A.5.3 strict conjunction: CJK tokens are deliberately excluded from the
    // fuzzy envelope (`fuzzy_eligible`), so a mixed multiword query would let
    // the typo pass drop every CJK requirement. That is an implicit OR and
    // must not happen; skip the fallback instead.
    if request.and_terms && tokens.len() > 1 && eligible.len() != tokens.len() {
        return Ok(None);
    }
    // A.5.3: the fallback honours the same AND-of-terms rule as the normal
    // pass, so a single surviving token cannot resurrect a multi-token query
    // the user asked to intersect. Each token keeps its Name-OR-Path clause.
    let conjunctive = request.and_terms && eligible.len() > 1;
    // The fallback may only use the fields the request allows; a plane pinned
    // to `Body` (semantic captions) must not resurrect name/path typos.
    let fields = fuzzy_fields(schema, request);
    if fields.is_empty() {
        return Ok(None);
    }
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(eligible.len());
    for token in eligible.iter().copied() {
        let mut per_token: Vec<(Occur, Box<dyn Query>)> = Vec::with_capacity(fields.len());
        for field in fields.iter().copied() {
            let (field_id, _) = schema.pair(field);
            let boost = request.boosts.get(&field).copied().unwrap_or(1.0);
            let term = Term::from_field_text(field_id, token);
            let fuzzy = FuzzyTermQuery::new(term, fuzzy_distance(token), false);
            per_token.push((
                Occur::Should,
                Box::new(BoostQuery::new(Box::new(fuzzy), boost as f32)) as Box<dyn Query>,
            ));
        }
        let occurrence = if conjunctive {
            Occur::Must
        } else {
            Occur::Should
        };
        clauses.push((
            occurrence,
            Box::new(BooleanQuery::new(per_token)) as Box<dyn Query>,
        ));
    }
    let main = BooleanQuery::new(clauses);
    let mut root: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, Box::new(main))];
    append_filter_clauses(schema, &mut root, &request.filters)?;
    if let Some(expression) = &request.filter_expr {
        root.push((Occur::Must, filter_expr_query(schema, expression)?));
    }
    Ok(Some(Box::new(BooleanQuery::new(root))))
}

/// ANDs the hard filters onto a root query. Prefix filters (doc §17.1
/// directory filtering) use a RangeQuery over the normalized `path_raw`
/// terms; negated prefix filters exclude that range. Every other filter is
/// an exact term AND.
fn leaf_filter_clause(
    schema: &SchemaHolder,
    filter: &FieldFilter,
) -> LexicalResult<(Occur, Box<dyn Query>)> {
    if filter.prefix {
        let raw = schema.path_raw.ok_or_else(|| {
            LexicalError::VersionMismatch(
                "directory-prefix filter needs the `path_raw` index field — reindex required"
                    .into(),
            )
        })?;
        let mut prefix = normalize_raw_path(&filter.value);
        prefix.push(std::path::MAIN_SEPARATOR);
        let range = RangeQuery::new(
            Bound::Included(term_of(raw, &prefix)),
            Bound::Included(term_of(raw, &format!("{prefix}\u{10FFFF}"))),
        );
        Ok((
            if filter.negated {
                Occur::MustNot
            } else {
                Occur::Must
            },
            Box::new(range),
        ))
    } else {
        debug_assert!(!filter.negated, "negation is prefix-only");
        let field = match filter.field {
            LexicalField::SourceOcr => schema.source_ocr.ok_or_else(|| {
                LexicalError::VersionMismatch(
                    "OCR source filter needs the `source_ocr` index field — reindex required".into(),
                )
            })?,
            LexicalField::SourceAsr => schema.source_asr.ok_or_else(|| {
                LexicalError::VersionMismatch(
                    "ASR source filter needs the `source_asr` index field — reindex required".into(),
                )
            })?,
            LexicalField::SourceImageSemantic => schema.source_image_semantic.ok_or_else(|| {
                LexicalError::VersionMismatch(
                    "image semantic source filter needs the `source_image_semantic` index field — reindex required".into(),
                )
            })?,
            field => schema.pair(field).0,
        };
        Ok((Occur::Must, term_query(field, &filter.value)))
    }
}

/// Builds the bounded Boolean filter AST as a Tantivy query. The caller
/// wraps the result in a lexical query's `Must` clause, so a root `Not`
/// cannot broaden the result beyond the text query.
fn filter_expr_query(
    schema: &SchemaHolder,
    expression: &FilterExpr,
) -> LexicalResult<Box<dyn Query>> {
    match expression {
        FilterExpr::Leaf(filter) => {
            let (occur, query) = leaf_filter_clause(schema, filter)?;
            if occur == Occur::MustNot {
                Ok(not_query(query))
            } else {
                Ok(query)
            }
        }
        FilterExpr::All(children) => {
            let clauses = children
                .iter()
                .map(|child| filter_expr_query(schema, child).map(|query| (Occur::Must, query)))
                .collect::<LexicalResult<Vec<_>>>()?;
            Ok(Box::new(BooleanQuery::new(clauses)))
        }
        FilterExpr::Any(children) => {
            let clauses = children
                .iter()
                .map(|child| filter_expr_query(schema, child).map(|query| (Occur::Should, query)))
                .collect::<LexicalResult<Vec<_>>>()?;
            Ok(Box::new(BooleanQuery::new(clauses)))
        }
        FilterExpr::Not(child) => {
            let inner = filter_expr_query(schema, child)?;
            Ok(not_query(inner))
        }
    }
}

/// Tantivy does not treat a lone `MustNot` BooleanQuery as "all except";
/// pair it with `AllQuery` so a negated leaf or subtree remains matchable
/// inside positive Boolean contexts.
fn not_query(excluded: Box<dyn Query>) -> Box<dyn Query> {
    Box::new(BooleanQuery::new(vec![
        (Occur::Must, Box::new(AllQuery) as Box<dyn Query>),
        (Occur::MustNot, excluded),
    ]))
}

/// One built filter clause: its place in the Boolean tree plus the query.
type FilterClause = (Occur, Box<dyn Query>);
/// Exact predicates that share a field, so they OR inside one `Must` group.
type FilterGroup = (LexicalField, Vec<FilterClause>);

fn append_filter_clauses(
    schema: &SchemaHolder,
    root: &mut Vec<FilterClause>,
    filters: &[FieldFilter],
) -> LexicalResult<()> {
    // Filter-list algebra (contract-tested on both backends): predicates on
    // different fields AND together, and several exact predicates on the SAME
    // field OR. OR within a field is what a type filter means -- "jpg OR png OR
    // webp" is a single tab -- while AND across fields keeps an extension
    // restriction and a directory restriction independent. The old per-filter
    // loop pushed every leaf as its own `Must` clause, so two extensions were an
    // impossible conjunction and every multi-extension tab answered with nothing
    // but vector-recall rows. Directory-prefix predicates, and any negated
    // predicate, stay independent clauses (each one has to hold on its own), so
    // they never join a group. Groups keep first-seen field order, which keeps
    // the built query deterministic for a given filter list.
    let mut groups: Vec<FilterGroup> = Vec::new();
    for filter in filters {
        let clause = leaf_filter_clause(schema, filter)?;
        if filter.prefix || filter.negated {
            root.push(clause);
            continue;
        }
        match groups.iter_mut().find(|(field, _)| *field == filter.field) {
            Some((_, group)) => group.push(clause),
            None => groups.push((filter.field, vec![clause])),
        }
    }
    for (_, group) in groups {
        root.push(if group.len() == 1 {
            // A lone predicate keeps its own occur: exactly the clause the
            // per-filter loop used to build, so single-filter queries are
            // unchanged. `len() == 1` guarantees the removal cannot run off the
            // end.
            let mut clauses = group;
            clauses.remove(0)
        } else {
            // Within a field the predicates OR. `leaf_filter_clause` answers
            // `Must` because every leaf is a conjunct on its own, so inside a
            // group each leaf is demoted to `Should` and the group requires at
            // least one match; the group itself then stays a single `Must
            // conjunct of the root query.
            let clauses: Vec<FilterClause> = group
                .into_iter()
                .map(|(_, query)| (Occur::Should, query as Box<dyn Query>))
                .collect();
            let mut union = BooleanQuery::new(clauses);
            union.set_minimum_number_should_match(1);
            (Occur::Must, Box::new(union) as Box<dyn Query>)
        });
    }
    Ok(())
}

/// Derives the matched fields for one stored hit (doc §11.2 evidence).
/// Stored name/path/extension are checked directly against the query
/// tokens (case-insensitive substring); content-segment docs that did not
/// match a stored field must have matched their indexed text. OCR-derived
/// lanes (photo / scanned-PDF) report the "OCR" label when their stored
/// `ocr` text holds a token (doc §11.2/§32); everything else reports the
/// honest "body" label. This is a display heuristic, never identity — the
/// snippet the engine later fetches from TextStore re-validates the match.
fn match_evidence_fields(
    name: &str,
    path: &str,
    extension: &str,
    ocr: &str,
    is_content_segment: bool,
    tokens: &[String],
    allowed: &[LexicalField],
) -> Vec<LexicalField> {
    let mut matched = Vec::with_capacity(4);
    for token in tokens {
        if token.is_empty() {
            continue;
        }
        // The evidence label must describe the fields this REQUEST actually
        // searched. A content-plane request restricted to Body/Ocr/Section
        // still carries copies of the file's name and path in every segment
        // document; attributing its body hit to `Name`/`Path` made a spoken
        // word look like a file-label match and disabled the timed-media
        // demotion (UAT 2026-11-20, `狗`). `search_fields` already compiled
        // the authoritative set, so reuse it instead of re-deriving one.
        if allowed.contains(&LexicalField::Name)
            && !matched.contains(&LexicalField::Name)
            && contains_ci(name, token)
        {
            matched.push(LexicalField::Name);
        }
        if allowed.contains(&LexicalField::Path)
            && !matched.contains(&LexicalField::Path)
            && contains_ci(path, token)
        {
            matched.push(LexicalField::Path);
        }
        if allowed.contains(&LexicalField::Extension)
            && !matched.contains(&LexicalField::Extension)
            && extension.eq_ignore_ascii_case(token)
        {
            matched.push(LexicalField::Extension);
        }
    }
    if matched.is_empty() && is_content_segment && !tokens.is_empty() {
        // The content plane's query covers Body/Section/Ocr; a segment
        // that matched no stored field matched indexed text. OCR lanes are
        // the more specific label: a photo/scanned-PDF segment whose OCR
        // text holds a query token reports "OCR" (doc §11.2/§32).
        if allowed.contains(&LexicalField::Ocr)
            && tokens.iter().any(|t| !t.is_empty() && contains_ci(ocr, t))
        {
            matched.push(LexicalField::Ocr);
        } else if allowed.contains(&LexicalField::Body) {
            matched.push(LexicalField::Body);
        } else if allowed.contains(&LexicalField::Section) {
            matched.push(LexicalField::Section);
        }
    }
    matched
}

#[cfg(test)]
const ALL_EVIDENCE_FIELDS: [LexicalField; 6] = [
    LexicalField::Name,
    LexicalField::Path,
    LexicalField::Extension,
    LexicalField::Body,
    LexicalField::Section,
    LexicalField::Ocr,
];

/// Byte cap for the evidence scan. Names, paths and OCR text are capped by
/// the schema's tokenizer limits; this defensive window keeps the per-hit
/// scan constant-time regardless of stored-string growth.
const EVIDENCE_SCAN_BYTES: usize = 4_096;

/// The first [`EVIDENCE_SCAN_BYTES`] bytes of `haystack`, snapped down to a
/// UTF-8 boundary.
///
/// A plain `&haystack[..4096]` panics when a multi-byte character straddles
/// that offset, and a deep CJK path (3 bytes per character) always does:
/// byte 4096 is not a boundary for 3-byte sequences.
fn evidence_scan_window(haystack: &str) -> &str {
    if haystack.len() <= EVIDENCE_SCAN_BYTES {
        return haystack;
    }
    let mut end = EVIDENCE_SCAN_BYTES;
    while !haystack.is_char_boundary(end) {
        end -= 1;
    }
    &haystack[..end]
}

/// Case-insensitive substring check on [`evidence_scan_window`].
fn contains_ci(haystack: &str, needle: &str) -> bool {
    let haystack = evidence_scan_window(haystack);
    let bytes = haystack.as_bytes();
    let needle_bytes = needle.as_bytes();
    if needle_bytes.is_empty() || needle_bytes.len() > bytes.len() {
        return false;
    }
    let last = bytes.len() - needle_bytes.len();
    for i in 0..=last {
        if bytes[i..i + needle_bytes.len()]
            .iter()
            .zip(needle_bytes)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            return true;
        }
    }
    false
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
                // Directory-prefix term dictionary (doc §17.1); written
                // only when the on-disk index carries the field (old
                // indexes open with `path_raw = None`).
                if let Some(raw) = schema.path_raw {
                    document.add_text(raw, normalize_raw_path(value));
                }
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
            LexicalField::Ocr => {
                // Old indexes lack the dedicated field: OCR text falls back to
                // `body`, preserving today's searchability with the generic label.
                document.add_text(schema.ocr.unwrap_or(schema.body), value);
            }
            LexicalField::SourceOcr => {
                if let Some(field) = schema.source_ocr {
                    document.add_text(field, value);
                }
            }
            LexicalField::SourceAsr => {
                if let Some(field) = schema.source_asr {
                    document.add_text(field, value);
                }
            }
            LexicalField::SourceImageSemantic => {
                if let Some(field) = schema.source_image_semantic {
                    document.add_text(field, value);
                }
            }
        }
    }
    document
}

/// Hard cap for one bulk point lookup ([`TantivyBackend::get_many`]): the
/// union query carries one term per id, so the clause count is the bound and
/// callers chunk below it (doc §25).
pub const MAX_POINT_GET: usize = 1_024;
impl TantivyBackend {
    fn collect_hits(
        &self,
        searcher: &tantivy::Searcher,
        root: &dyn tantivy::query::Query,
        top_k: usize,
        tokens: &[String],
        allowed: &[LexicalField],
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
                let extension = stored
                    .get_first(self.schema.extension)
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string();
                let parent = stored
                    .get_first(self.schema.parent_id)
                    .and_then(|value| value.as_u64())
                    .map(ObjectId);
                let ocr = self
                    .schema
                    .ocr
                    .and_then(|field| stored.get_first(field))
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .to_string();
                let section = stored
                    .get_first(self.schema.section)
                    .and_then(|value| value.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let matched = match_evidence_fields(
                    &name,
                    &path,
                    &extension,
                    &ocr,
                    parent.is_some(),
                    tokens,
                    allowed,
                );
                Ok(LexicalHit {
                    object_id: ObjectId(id),
                    parent,
                    score: f64::from(score),
                    matched,
                    section,
                    name,
                    path,
                    extension,
                })
            })
            .collect::<LexicalResult<Vec<LexicalHit>>>()?;
        Ok(hits)
    }

    /// Bulk sibling of `SearchBackend::get`: one bounded union query for a
    /// known id set instead of one query per id. The semantic lane discipline
    /// re-checks the whole recall window on every filtered query (doc §33
    /// hot path), where the per-id round trip was the dominant cost. Ids are
    /// de-duplicated; ids that are not in the index simply do not appear.
    pub fn get_many(&self, object_ids: &[ObjectId]) -> LexicalResult<Vec<SearchDoc>> {
        let mut wanted: Vec<u64> = Vec::with_capacity(object_ids.len().min(MAX_POINT_GET));
        let mut seen = std::collections::HashSet::new();
        for id in object_ids {
            if seen.insert(id.0) {
                wanted.push(id.0);
            }
        }
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        if wanted.len() > MAX_POINT_GET {
            return Err(LexicalError::BatchTooLarge(wanted.len()));
        }
        self.reload_reader()?;
        let searcher = self.reader.searcher();
        let clauses: Vec<(Occur, Box<dyn Query>)> = wanted
            .iter()
            .map(|id| {
                let term = Term::from_field_u64(self.schema.object_id, *id);
                (
                    Occur::Should,
                    Box::new(TermQuery::new(term, IndexRecordOption::Basic)) as Box<dyn Query>,
                )
            })
            .collect();
        let mut union = BooleanQuery::new(clauses);
        union.set_minimum_number_should_match(1);
        let results = searcher
            .search(&union, &TopDocs::with_limit(wanted.len()).order_by_score())
            .map_err(engine_error)?;
        let mut docs = Vec::with_capacity(results.len());
        for (_, address) in results {
            let stored = searcher
                .doc::<tantivy::TantivyDocument>(address)
                .map_err(engine_error)?;
            docs.push(self.project_stored(&stored)?);
        }
        Ok(docs)
    }

    /// Bounded probe: which of the given content-segment doc ids carry the
    /// `source_image_semantic` tag (VLM captions / keyframe descriptions)?
    ///
    /// The single-hanzi ranking proof demotes `body` text that lives only in
    /// timed containers (ASR windows, subtitle scenes), because spoken words
    /// are not visual evidence. A keyframe caption is visual evidence and is
    /// written to the same `body` field, so the demotion must consult the
    /// source tag. The tag is indexed but not stored; probing the index costs
    /// one bounded search and changes no index structure.
    ///
    /// Bounded: at most [`MAX_POINT_GET`] distinct ids are probed; ids past
    /// the cap are ignored, so their parents keep their tier (fail open).
    pub fn semantic_source_ids(
        &self,
        seg_ids: &[u64],
    ) -> LexicalResult<std::collections::HashSet<u64>> {
        let mut out = std::collections::HashSet::new();
        let Some(tag) = self.schema.source_image_semantic else {
            return Ok(out);
        };
        let mut wanted: Vec<u64> = Vec::with_capacity(seg_ids.len().min(MAX_POINT_GET));
        let mut seen = std::collections::HashSet::new();
        for &id in seg_ids {
            if wanted.len() >= MAX_POINT_GET {
                break;
            }
            if seen.insert(id) {
                wanted.push(id);
            }
        }
        if wanted.is_empty() {
            return Ok(out);
        }
        self.reload_reader()?;
        let searcher = self.reader.searcher();
        let id_clauses: Vec<(Occur, Box<dyn Query>)> = wanted
            .iter()
            .map(|id| {
                (
                    Occur::Should,
                    Box::new(TermQuery::new(
                        Term::from_field_u64(self.schema.object_id, *id),
                        IndexRecordOption::Basic,
                    )) as Box<dyn Query>,
                )
            })
            .collect();
        let mut id_union = BooleanQuery::new(id_clauses);
        id_union.set_minimum_number_should_match(1);
        let tag_clause: (Occur, Box<dyn Query>) = (Occur::Must, term_query(tag, "1"));
        let query = BooleanQuery::new(vec![
            (Occur::Must, Box::new(id_union) as Box<dyn Query>),
            tag_clause,
        ]);
        let results = searcher
            .search(&query, &TopDocs::with_limit(wanted.len()).order_by_score())
            .map_err(engine_error)?;
        for (_, address) in results {
            let stored = searcher
                .doc::<tantivy::TantivyDocument>(address)
                .map_err(engine_error)?;
            if let Some(id) = stored
                .get_first(self.schema.object_id)
                .and_then(|value| value.as_u64())
            {
                out.insert(id);
            }
        }
        Ok(out)
    }

    /// The point-lookup projection carried by one stored document: name,
    /// path, extension and the owning object id. Shared by `get` and `get_many`
    /// so the two read paths can never drift apart. `body` is index-only (the
    /// text itself lives in the TextStore), so the Body entry is projected as
    /// the empty string by both.
    fn project_stored(&self, stored: &tantivy::TantivyDocument) -> LexicalResult<SearchDoc> {
        let field = |id: tantivy::schema::Field| {
            stored
                .get_first(id)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string()
        };
        let object_id = stored
            .get_first(self.schema.object_id)
            .and_then(|value| value.as_u64())
            .ok_or_else(|| LexicalError::Backend("missing object_id in indexed doc".into()))?;
        Ok(SearchDoc {
            object_id: ObjectId(object_id),
            parent_object_id: stored
                .get_first(self.schema.parent_id)
                .and_then(|value| value.as_u64())
                .map(ObjectId),
            fields: [
                (LexicalField::Name, field(self.schema.name)),
                (LexicalField::Path, field(self.schema.path)),
                (LexicalField::Extension, field(self.schema.extension)),
                (LexicalField::Body, field(self.schema.body)),
            ]
            .into_iter()
            .collect(),
        })
    }
    fn reload_reader(&self) -> LexicalResult<()> {
        self.reader.reload().map_err(engine_error)?;
        if !self.dir.as_os_str().is_empty() {
            let published = read_generation_marker(&self.dir)?;
            self.generation.fetch_max(published, Ordering::AcqRel);
        }
        Ok(())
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
            dir: PathBuf::new(),
            merge_meter: Mutex::new(crate::merge_meter::MergeMeter::new()),
        })
    }

    /// Test-only constructor over a caller-supplied RAM index, used to run
    /// the same query corpus against a legacy schema (ngram positions
    /// present) and the current compact schema.
    #[cfg(test)]
    fn from_ram_index(index: Index, holder: SchemaHolder) -> LexicalResult<Self> {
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
            dir: PathBuf::new(),
            merge_meter: Mutex::new(crate::merge_meter::MergeMeter::new()),
        })
    }

    /// Cross-process read mirror (ADR-EXEC-002): opens the index WITHOUT a
    /// writer — no meta.lock contention with the ingest process. Search
    /// and get already reload the reader per call, so snapshots follow the
    /// ingest process's commits; dirty/stale reads are the accepted
    /// semantics. Fails on schema mismatch like a normal open.
    pub fn open_read_only(dir: &Path) -> LexicalResult<Self> {
        verify_codec(dir)?;
        let (_schema, mut holder) = build_schema();

        let directory = tantivy::directory::MmapDirectory::open(dir)
            .map_err(|e| open_failure_error(tantivy::TantivyError::OpenDirectoryError(e)))?;
        let index = Index::open(directory).map_err(open_failure_error)?;
        ensure_schema_matches(&index.schema(), &mut holder)?;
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
            generation: AtomicU64::new(initial_generation(dir)?),
            poisoned: AtomicBool::new(false),
            dir: dir.to_path_buf(),
            merge_meter: Mutex::new(crate::merge_meter::MergeMeter::new()),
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
        let (schema, mut holder) = build_schema();
        let index = Index::create_in_ram(schema);
        ensure_schema_matches(&index.schema(), &mut holder)?;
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
            dir: PathBuf::new(),
            merge_meter: Mutex::new(crate::merge_meter::MergeMeter::new()),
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
        let token = CommitToken::new(
            self.generation
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1),
        );
        self.publish_generation(token.value());
        Ok(token)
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
        let (schema, mut holder) = build_schema();
        let directory = tantivy::directory::MmapDirectory::open(dir)
            .map_err(|e| open_failure_error(tantivy::TantivyError::OpenDirectoryError(e)))?;
        // `Index::open_or_create` compares the WHOLE schema (including each
        // field's index record option) and refuses to open when it differs.
        // That is too strict for backward compatibility: an index built
        // before n-gram positions were dropped stores
        // `WithFreqsAndPositions` on `name_n`/`path_n`, while this build's
        // schema declares `WithFreqs`. Tantivy keeps the on-disk schema as
        // the authority for the writer, and the field SLOTS are identical,
        // so opening the existing index and letting `ensure_schema_matches`
        // validate slots/names (below) keeps old roots serving without a
        // forced reindex; only freshly created indexes get the compact
        // option. Query-side clauses for n-gram fields are whole-term
        // queries with `WithFreqs`, valid in both layouts.
        let index = if fresh {
            Index::open_or_create(directory, schema).map_err(open_failure_error)?
        } else {
            Index::open(directory).map_err(open_failure_error)?
        };
        ensure_schema_matches(&index.schema(), &mut holder)?;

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
            generation: AtomicU64::new(initial_generation(dir)?),
            poisoned: AtomicBool::new(false),
            dir: dir.to_path_buf(),
            merge_meter: Mutex::new(crate::merge_meter::MergeMeter::new()),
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
        let token = CommitToken::new(
            self.generation
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1),
        );
        self.publish_generation(token.value());
        Ok(token)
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
        let parsed = parse_query(&request.query, request.and_terms)?;
        let (root, evidence_tokens) = match parsed.expr.as_ref() {
            Some(expr) => {
                let Some(root) = root_query_expr(&self.schema, request, expr)? else {
                    return Ok(LexicalTopK {
                        generation_id: self.generation.load(Ordering::Relaxed),
                        hits: empty,
                    });
                };
                (root, expr.positive_tokens())
            }
            None => {
                let tokens = tokenize(&ps_text::fold_str(&request.query));
                if tokens.is_empty() {
                    return Ok(LexicalTopK {
                        generation_id: self.generation.load(Ordering::Relaxed),
                        hits: empty,
                    });
                }
                let Some(root) = root_query(&self.schema, request, &tokens)? else {
                    return Ok(LexicalTopK {
                        generation_id: self.generation.load(Ordering::Relaxed),
                        hits: empty,
                    });
                };
                (root, tokens)
            }
        };
        self.reload_reader()?;
        let searcher = self.reader.searcher();
        let allowed = search_fields(&self.schema, request);
        let hits =
            self.collect_hits(&searcher, &root, request.top_k, &evidence_tokens, &allowed)?;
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
        // Explicit syntax (`|`, `-`, `!`, quoted phrase) is exact: a typo
        // fallback must never resurrect an excluded term or drop an OR branch,
        // so those queries get no fuzzy pass at all.
        let parsed = parse_query(&request.query, request.and_terms)?;
        if parsed.explicit {
            return Ok(empty(self));
        }
        let tokens = tokenize(&ps_text::fold_str(&request.query));
        if tokens.is_empty() {
            return Ok(empty(self));
        }
        self.reload_reader()?;
        let searcher = self.reader.searcher();
        let Some(root) = root_query_fuzzy(&self.schema, request, &tokens)? else {
            return Ok(empty(self));
        };
        let allowed = fuzzy_fields(&self.schema, request);
        let hits = self.collect_hits(&searcher, &root, request.top_k, &tokens, &allowed)?;
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    fn get(&self, object_id: ObjectId) -> LexicalResult<Option<SearchDoc>> {
        self.reload_reader()?;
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
        self.project_stored(&stored).map(Some)
    }

    fn reload(&self) -> LexicalResult<()> {
        self.reload_reader()
    }

    fn compact(&self, budget: CompactBudget) -> LexicalResult<()> {
        // §38C: explicit maintenance is bounded by caller budget. merge size
        // is estimated in live docs (Tantivy segment metadata exposes no
        // byte count); max_merge_bytes is still checked before any merge is
        // scheduled. The writer runs `NoMergePolicy`, so there is no async
        // auto-merge: every merge below is synchronous
        // (`writer.merge().wait()` + commit) and is metered deterministically
        // by diffing the searchable segment set (compact() performs no
        // ingest, so a reduction observed here is exactly a merge). One
        // aggregate `MergeRun` is recorded per merge step.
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
        for attempt in 0..3usize {
            let metas = self.searchable_segments()?;
            let mut before = metas.clone();
            let candidates = bounded_merge_candidates(&metas, MergePolicyConfig::default());
            let mut conflict = false;
            for candidate in candidates {
                let input_ids = candidate.0;
                if input_ids.is_empty() {
                    continue;
                }
                // A single segment only earns a rewrite when it expunges
                // tombstones; a lone normal segment is skipped (defensive —
                // bounded_merge_candidates only emits single-segment
                // candidates for delete-heavy expunge).
                let lone_normal = input_ids.len() == 1
                    && !metas
                        .iter()
                        .any(|meta| meta.id() == input_ids[0] && delete_heavy(meta));
                if lone_normal {
                    continue;
                }
                let started = Instant::now();
                match writer.merge(&input_ids).wait() {
                    Ok(_) => {
                        writer.commit().map_err(|e| {
                            self.poisoned.store(true, Ordering::Release);
                            engine_error(e)
                        })?;
                        let current = self.searchable_segments()?;
                        self.record_merge_delta(&mut before, current, started)?;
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
                // Consecutive writer-side conflicts (a merge was already in
                // flight). Treating the conflict as completion is correct:
                // the work is running and the next compact() converges it.
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    fn stats(&self) -> LexicalResult<SearchStats> {
        self.reload_reader()?;
        let searcher = self.reader.searcher();
        let counters = self
            .merge_meter
            .lock()
            .map_err(|_| LexicalError::Backend("merge meter poisoned".into()))?
            .counters();
        Ok(SearchStats {
            doc_count: searcher.num_docs(),
            segment_count: u64::try_from(searcher.segment_readers().len()).unwrap_or(u64::MAX),
            segments: (0..searcher.segment_readers().len())
                .map(|ord| SegmentId(u64::try_from(ord).unwrap_or(u64::MAX)))
                .collect(),
            generation_id: self.generation.load(Ordering::Relaxed),
            merge_runs: counters.runs,
            merge_input_segments: counters.input_segments,
            merge_input_docs: counters.input_docs,
            merge_output_docs: counters.output_docs,
            merge_elapsed_ms: counters.elapsed_ms,
            merge_output_bytes: counters.output_bytes,
        })
    }
}

impl TantivyBackend {
    /// Sums the on-disk byte size of one segment's files (filename prefix =
    /// the segment uuid). Returns 0 for in-RAM backends or unreadable dirs;
    /// satellite/maintenance-time only, never on the commit hot path.
    fn measure_segment_bytes(&self, id: &TantivySegmentId) -> u64 {
        if self.dir.as_os_str().is_empty() {
            return 0;
        }
        let prefix = id.uuid_string();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut total = 0u64;
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with(&prefix)
                && let Ok(len) = entry.metadata().map(|meta| meta.len())
            {
                total = total.saturating_add(len);
            }
        }
        total
    }

    /// Cumulative merge telemetry of this backend (for tests/bench).
    #[must_use]
    pub fn merge_counters(&self) -> crate::merge_meter::MergeCounters {
        self.merge_meter
            .lock()
            .map(|meter| meter.counters())
            .unwrap_or_default()
    }

    /// Cross-process view of this plane's committed generation (doc §74
    /// generation publication, GP-1): the ingest process's latest published
    /// watermark, at least as large as this backend's own in-RAM commits.
    /// In-RAM backends (no dir) report the in-RAM counter. A corrupt
    /// watermark is surfaced (`Corrupt`), never plausibly-wrong 1.
    pub fn published_generation(&self) -> LexicalResult<u64> {
        if self.dir.as_os_str().is_empty() {
            return Ok(self.generation.load(Ordering::Relaxed));
        }
        read_generation_marker(&self.dir)
            .map(|watermark| watermark.max(self.generation.load(Ordering::Relaxed)))
    }

    /// Best-effort publication after a successful content-changing commit:
    /// rewrites the watermark so separate query processes observe the bump.
    /// Non-fatal by design — the tantivy commit already succeeded and
    /// failing this batch would invite a double-commit on retry — but a
    /// persistent failure is surfaced on stderr so the lag is never silent.
    fn publish_generation(&self, generation: u64) {
        if self.dir.as_os_str().is_empty() {
            return;
        }
        if let Err(e) = write_generation_marker(&self.dir, generation) {
            eprintln!(
                "warn: generation watermark publish failed for {}: {e}; cross-process generation will lag",
                self.dir.display()
            );
        }
    }

    /// Snapshot of the currently searchable segments.
    fn searchable_segments(&self) -> LexicalResult<Vec<SegmentMeta>> {
        self.index.searchable_segment_metas().map_err(engine_error)
    }

    /// Records the segment-set transition `before -> current` as ONE
    /// aggregate [`MergeRun`] when segments vanished, treating the diff as a
    /// merge (compact() performs no ingest, so a reduction is exactly a
    /// merge). The `before` snapshot advances to `current` so repeated
    /// observations never double-count. Durability: output bytes come from
    /// the on-disk segment files, so the merge write-amplification side is
    /// observed, not guessed.
    fn record_merge_delta(
        &self,
        before: &mut Vec<SegmentMeta>,
        current: Vec<SegmentMeta>,
        started: Instant,
    ) -> LexicalResult<()> {
        let removed: Vec<SegmentMeta> = before
            .iter()
            .filter(|meta| !current.iter().any(|new| new.id() == meta.id()))
            .cloned()
            .collect();
        let added: Vec<SegmentMeta> = current
            .iter()
            .filter(|meta| !before.iter().any(|old| old.id() == meta.id()))
            .cloned()
            .collect();
        *before = current;
        if removed.is_empty() {
            // No segment vanished: no merge this step (a commit of new
            // documents would also hit here, but compact() adds none).
            return Ok(());
        }
        let input_docs: u64 = removed.iter().map(|meta| u64::from(meta.num_docs())).sum();
        let output_docs: u64 = added.iter().map(|meta| u64::from(meta.num_docs())).sum();
        let output_bytes: u64 = added
            .iter()
            .map(|meta| self.measure_segment_bytes(&meta.id()))
            .fold(0u64, u64::saturating_add);
        let output_id = match added.as_slice() {
            [single] => Some(single.id().uuid_string()),
            _ => None,
        };
        self.merge_meter
            .lock()
            .map_err(|_| LexicalError::Backend("merge meter poisoned".into()))?
            .record(MergeRun {
                input_count: u32::try_from(removed.len()).unwrap_or(u32::MAX),
                input_docs,
                output_id,
                output_docs,
                output_bytes,
                elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            });
        Ok(())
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
        let (_ours, mut holder) = build_schema();
        let err = ensure_schema_matches(&old, &mut holder)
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
        let (ours, mut holder) = build_schema();
        ensure_schema_matches(&ours, &mut holder).expect("build schema matches itself");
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
        let slot_err = ensure_schema_matches(&rotated, &mut holder)
            .expect_err("misordered numeric slots must be rejected");
        assert!(
            slot_err.to_string().contains("object_id"),
            "first mismatch calls out the expected slot: {slot_err}"
        );
    }
    // ---- OCR evidence field (doc §11.2/§32, ADR-MODEL-002) ----

    /// The dedicated `ocr` field sits at the expected tail slot and the
    /// build's own schema passes the open guard.
    #[test]
    fn new_schema_carries_ocr_field_at_expected_slot() {
        let (ours, mut holder) = build_schema();
        let ocr_id = ours
            .fields()
            .find(|(_, entry)| entry.name() == "ocr")
            .map(|(field, _)| field)
            .expect("new schema has ocr field");
        assert_eq!(Some(ocr_id), holder.ocr, "holder resolves the ocr slot");
        ensure_schema_matches(&ours, &mut holder).expect("build schema matches itself");
        assert!(
            holder.ocr.is_some(),
            "guard keeps the ocr slot on new schema"
        );
    }

    /// N-gram fields must not pay for positions: every folded gram sits at
    /// position 0 and the query side only issues whole-term queries, so
    /// `WithFreqsAndPositions` would store unusable position data.
    /// Phrase-capable word fields keep positions (phrase_query uses them).
    #[test]
    fn ngram_fields_index_freqs_only() {
        let (ours, holder) = build_schema();
        for (label, field) in [("name_n", holder.name_n), ("path_n", holder.path_n)] {
            assert_eq!(
                ours.get_field_entry(field)
                    .field_type()
                    .index_record_option(),
                Some(IndexRecordOption::WithFreqs),
                "{label} stores no positions"
            );
        }
        for (label, field) in [
            ("name", holder.name),
            ("path", holder.path),
            ("body", holder.body),
            ("section", holder.section),
        ] {
            assert_eq!(
                ours.get_field_entry(field)
                    .field_type()
                    .index_record_option(),
                Some(IndexRecordOption::WithFreqsAndPositions),
                "{label} keeps positions for phrase queries"
            );
        }
        if let Some(ocr) = holder.ocr {
            assert_eq!(
                ours.get_field_entry(ocr).field_type().index_record_option(),
                Some(IndexRecordOption::WithFreqsAndPositions),
                "ocr keeps positions for phrase queries"
            );
        }
    }

    /// The record-option change must be invisible to retrieval: run the same
    /// corpus and query ladder against a legacy index (positions present)
    /// and the current compact schema, then compare hit sets, matched
    /// fields and scores.
    #[test]
    fn ngram_position_option_does_not_change_search_results() {
        let (legacy_schema, legacy_holder) =
            build_schema_with_ngram_option(IndexRecordOption::WithFreqsAndPositions);
        let legacy =
            TantivyBackend::from_ram_index(Index::create_in_ram(legacy_schema), legacy_holder)
                .unwrap();
        let current = TantivyBackend::open_in_memory().unwrap();

        let fields = |items: &[(LexicalField, &str)]| {
            items
                .iter()
                .map(|(field, text)| (*field, (*text).to_string()))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let docs = [
            SearchDoc {
                object_id: ObjectId(1),
                parent_object_id: None,
                fields: fields(&[
                    (LexicalField::Name, "holiday-photo-2024.jpg"),
                    (
                        LexicalField::Path,
                        "E:/Pictures/2024/holiday-photo-2024.jpg",
                    ),
                    (LexicalField::Extension, "jpg"),
                    (LexicalField::Body, "beach sunset with family"),
                ]),
            },
            SearchDoc {
                object_id: ObjectId(2),
                parent_object_id: None,
                fields: fields(&[
                    (LexicalField::Name, "annual-report.docx"),
                    (LexicalField::Path, "E:/Documents/work/annual-report.docx"),
                    (LexicalField::Extension, "docx"),
                    (LexicalField::Body, "annual quarterly report draft"),
                ]),
            },
            SearchDoc {
                object_id: ObjectId(3),
                parent_object_id: None,
                fields: fields(&[
                    (LexicalField::Name, "假期照片.png"),
                    (LexicalField::Path, "E:/Pictures/假期照片.png"),
                    (LexicalField::Extension, "png"),
                    (LexicalField::Body, "海边 日落 家庭"),
                ]),
            },
            SearchDoc {
                object_id: ObjectId(4),
                parent_object_id: None,
                fields: fields(&[
                    (LexicalField::Name, "cat-and-dog.jpg"),
                    (LexicalField::Path, "E:/Pictures/pets/cat-and-dog.jpg"),
                    (LexicalField::Extension, "jpg"),
                    (LexicalField::Body, "猫 和 狗 在 花园"),
                ]),
            },
            SearchDoc {
                object_id: ObjectId(5),
                parent_object_id: None,
                fields: fields(&[
                    (LexicalField::Name, "vacationphotography-notes.txt"),
                    (
                        LexicalField::Path,
                        "E:/Documents/vacationphotography-notes.txt",
                    ),
                    (LexicalField::Extension, "txt"),
                    (LexicalField::Body, "travel notes"),
                ]),
            },
        ];
        let ops: Vec<IndexOp> = docs.iter().cloned().map(IndexOp::Upsert).collect();
        legacy.apply_batch(&ops).unwrap();
        current.apply_batch(&ops).unwrap();

        for (query, and_terms) in [
            ("holiday", false),
            ("photo2024", false),
            ("vacationphotography", false),
            ("假期照片", false),
            ("猫", false),
            ("annual report", true),
            ("Pictures", false),
            ("report annual", false),
        ] {
            let request = LexicalRequest {
                query: query.to_string(),
                top_k: 20,
                and_terms,
                ..Default::default()
            };
            let legacy_hits = legacy.search(&request).unwrap().hits;
            let current_hits = current.search(&request).unwrap().hits;
            let ids =
                |hits: &[LexicalHit]| hits.iter().map(|hit| hit.object_id.0).collect::<Vec<_>>();
            assert_eq!(
                ids(&legacy_hits),
                ids(&current_hits),
                "match set/order changed for {query:?}"
            );
            for (before, after) in legacy_hits.iter().zip(current_hits.iter()) {
                assert_eq!(
                    before.matched, after.matched,
                    "matched fields changed for {query:?}"
                );
                assert!(
                    (before.score - after.score).abs() <= 1e-9,
                    "score changed for {query:?}: {} vs {}",
                    before.score,
                    after.score
                );
            }
        }
    }

    /// A pre-OCR index (no `ocr` slot) opens gracefully: the guard resolves
    /// `holder.ocr = None` instead of failing, so old roots keep serving.
    #[test]
    fn pre_ocr_schema_opens_gracefully_with_ocr_none() {
        let pre_ocr = {
            let mut builder = SchemaBuilder::default();
            let word = TextFieldIndexing::default()
                .set_tokenizer("ps_simple")
                .set_index_option(IndexRecordOption::WithFreqsAndPositions);
            let body = TextFieldIndexing::default()
                .set_tokenizer("ps_body")
                .set_index_option(IndexRecordOption::WithFreqsAndPositions);
            let opts = TextOptions::default().set_indexing_options(word);
            let body_opts = TextOptions::default().set_indexing_options(body);
            let numeric = NumericOptions::default().set_indexed().set_stored();
            builder.add_u64_field("object_id", numeric.clone());
            builder.add_u64_field("parent_id", numeric);
            builder.add_text_field("name", opts.clone());
            builder.add_text_field("name_n", opts.clone());
            builder.add_text_field("path", opts.clone());
            builder.add_text_field("path_n", opts.clone());
            builder.add_text_field("extension", opts);
            builder.add_text_field("body", body_opts.clone());
            builder.add_text_field("section", body_opts);
            builder.build()
        };
        let (_, mut holder) = build_schema();
        ensure_schema_matches(&pre_ocr, &mut holder).expect("pre-OCR index stays openable");
        assert_eq!(holder.ocr, None, "old index has no ocr slot");
    }

    #[test]
    fn pre_source_schema_opens_but_source_filter_requires_reindex() {
        let pre_source = {
            let mut builder = SchemaBuilder::default();
            let word = TextFieldIndexing::default()
                .set_tokenizer("ps_simple")
                .set_index_option(IndexRecordOption::WithFreqsAndPositions);
            let body = TextFieldIndexing::default()
                .set_tokenizer("ps_body")
                .set_index_option(IndexRecordOption::WithFreqsAndPositions);
            let numeric = NumericOptions::default().set_indexed().set_stored();
            builder.add_u64_field("object_id", numeric.clone());
            builder.add_u64_field("parent_id", numeric);
            for name in ["name", "name_n", "path", "path_n", "extension"] {
                builder.add_text_field(
                    name,
                    TextOptions::default().set_indexing_options(word.clone()),
                );
            }
            builder.add_text_field(
                "body",
                TextOptions::default().set_indexing_options(body.clone()),
            );
            builder.add_text_field("section", TextOptions::default().set_indexing_options(body));
            builder.build()
        };
        let (_, mut holder) = build_schema();
        ensure_schema_matches(&pre_source, &mut holder).expect("pre-source index stays openable");
        assert_eq!(holder.source_ocr, None);
        assert_eq!(holder.source_asr, None);
        assert_eq!(holder.source_image_semantic, None);

        let fresh_holder = holder;
        let mut root = Vec::new();
        let err = append_filter_clauses(
            &fresh_holder,
            &mut root,
            &[FieldFilter::exact(LexicalField::SourceOcr, "1")],
        )
        .expect_err("missing source field must reject the filter");
        assert!(matches!(err, LexicalError::VersionMismatch(_)), "{err}");
        assert!(err.to_string().contains("reindex"), "{err}");
    }

    /// Content-segment evidence: OCR-derived text reports the "OCR" label,
    /// and the generic "正文" label stays the fallback for other lanes.
    #[test]
    fn ocr_text_reports_ocr_label_for_content_segments() {
        let tokens = vec!["月亮".to_string()];
        let ocr_hit = match_evidence_fields(
            "paper.jpg",
            "D:/p/paper.jpg",
            "jpg",
            "月亮很圆",
            true,
            &tokens,
            &ALL_EVIDENCE_FIELDS,
        );
        assert_eq!(ocr_hit, vec![LexicalField::Ocr], "{ocr_hit:?}");
        let body_hit = match_evidence_fields(
            "paper.jpg",
            "D:/p/paper.jpg",
            "jpg",
            "",
            true,
            &tokens,
            &ALL_EVIDENCE_FIELDS,
        );
        assert_eq!(
            body_hit,
            vec![LexicalField::Body],
            "no ocr text keeps body label"
        );
        // Object-plane docs never claim OCR/body from stored fields.
        let object = match_evidence_fields(
            "paper.jpg",
            "D:/p/paper.jpg",
            "jpg",
            "月亮很圆",
            false,
            &tokens,
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(object.is_empty(), "{object:?}");
        // OCR label only fires when the stored text actually holds a token.
        let miss = match_evidence_fields(
            "paper.jpg",
            "D:/p/paper.jpg",
            "jpg",
            "无关文字",
            true,
            &tokens,
            &ALL_EVIDENCE_FIELDS,
        );
        assert_eq!(miss, vec![LexicalField::Body], "{miss:?}");
    }

    /// Full round trip on the RAM backend: OCR text upserted into the
    /// `ocr` field is searchable and the hit reports the OCR evidence field.
    #[test]
    fn ocr_field_upsert_is_searchable_and_labels_evidence() {
        let backend = TantivyBackend::open_in_memory().expect("ram backend");
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, "paper.jpg".to_string());
        fields.insert(LexicalField::Path, "D:/p/paper.jpg".to_string());
        fields.insert(LexicalField::Extension, "jpg".to_string());
        fields.insert(LexicalField::Ocr, "月亮很圆 夜晚安静".to_string());
        backend
            .apply_batch(&[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(7),
                parent_object_id: Some(ObjectId(1)),
                fields,
            })])
            .expect("apply ocr doc");
        let req = LexicalRequest {
            query: "月亮".to_string(),
            top_k: 10,
            boosts: std::collections::HashMap::new(),
            filter_expr: None,
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        let hits = backend.search(&req).expect("search").hits;
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].object_id, ObjectId(7));
        assert_eq!(
            hits[0].matched,
            vec![LexicalField::Ocr],
            "{:?}",
            hits[0].matched
        );
        // A query term absent from the OCR text but present nowhere else
        // must not match this doc through the OCR lane.
        let miss = backend
            .search(&LexicalRequest {
                query: "不存在词".to_string(),
                top_k: 10,
                boosts: std::collections::HashMap::new(),
                filter_expr: None,
                filters: Vec::new(),
                and_terms: false,
                ..Default::default()
            })
            .expect("search")
            .hits;
        assert!(miss.is_empty(), "{miss:?}");
    }

    #[test]
    fn source_tag_filters_cut_lexical_results() {
        let backend = TantivyBackend::open_in_memory().expect("ram backend");
        for object_id in 1..=3u64 {
            let mut fields = std::collections::HashMap::new();
            fields.insert(LexicalField::Name, "media".to_string());
            fields.insert(LexicalField::Path, format!("D:/media/{object_id}.bin"));
            let source = match object_id {
                1 => LexicalField::SourceOcr,
                2 => LexicalField::SourceAsr,
                _ => LexicalField::SourceImageSemantic,
            };
            fields.insert(source, "1".to_string());
            backend
                .apply_batch(&[IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(object_id),
                    parent_object_id: Some(ObjectId(object_id)),
                    fields,
                })])
                .expect("apply tagged doc");
        }
        for (source, object_id) in [
            (LexicalField::SourceOcr, 1),
            (LexicalField::SourceAsr, 2),
            (LexicalField::SourceImageSemantic, 3),
        ] {
            let hits = backend
                .search(&LexicalRequest {
                    query: "media".to_string(),
                    top_k: 10,
                    boosts: std::collections::HashMap::new(),
                    filter_expr: None,
                    filters: vec![FieldFilter::exact(source, "1")],
                    and_terms: false,
                    ..Default::default()
                })
                .expect("source-filtered search")
                .hits;
            assert_eq!(hits.len(), 1, "{source:?}: {hits:?}");
            assert_eq!(hits[0].object_id, ObjectId(object_id), "{source:?}");
        }
    }
}

#[cfg(test)]
mod merge_policy_tests {
    use super::*;
    use tantivy::TantivyDocument;
    use tantivy::directory::MmapDirectory;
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

    fn merge_scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-search/merge")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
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
    fn single_delete_heavy_segment_expunges_alone() {
        // One segment that added two docs and deleted one (ratio 0.5) sits
        // alone in its level. `del_docs_ratio` unlocks a lone-segment
        // expunge even below `min_segments` — tombstone reclamation must
        // not wait for a full level.
        let metas = committed_segments(0, true);
        assert_eq!(metas.len(), 1);
        assert!(metas[0].has_deletes());
        let candidates = bounded_merge_candidates(&metas, test_config(4, 50, 100));
        assert_eq!(candidates.len(), 1, "delete-heavy lone segment expunges");
        assert_eq!(candidates[0].0.len(), 1);
    }

    #[test]
    fn mature_segment_never_selected_across_repeated_rounds() {
        // A segment above `max_candidate_docs` is mature: it must never be
        // rewritten to absorb tinies, even when the policy is re-evaluated
        // repeatedly over the same segment set (the UAT "big absorbs tinies"
        // shape). Delegation to `LogMergePolicy.max_docs_before_merge` makes
        // the mature segment drop out of candidate selection entirely.
        let metas = mixed_segments(200, 12);
        let big_id = metas
            .iter()
            .max_by_key(|segment| segment.num_docs())
            .expect("big segment")
            .id();
        let config = MergePolicyConfig {
            min_segments: 4,
            max_candidate_segments: 8,
            max_candidate_docs: 150, // the 200-doc segment is mature here
            max_candidate_total_docs: 40_000,
        };
        for _ in 0..8 {
            let candidates = bounded_merge_candidates(&metas, config);
            assert!(candidates.len() <= 1, "one candidate per call");
            if let Some(candidate) = candidates.first() {
                assert!(
                    !candidate.0.contains(&big_id),
                    "mature segment must never be rewritten"
                );
            }
        }
    }

    #[test]
    fn compact_merges_backlog_and_measures_write_amplification() {
        // Real-component UAT invariant (doc B0): a NoMergePolicy backlog of
        // tiny segments must be drained by the budgeted compact path, never
        // lose documents, stay fan-out bounded, and METER the merge write
        // side (output bytes) separately from ingest.
        let dir = merge_scratch("compact-backlog");
        // Codec marker BEFORE meta.json exists: the A.5.4 reindex guard only
        // blesses a markerless dir that has no index yet.
        write_codec_marker(&dir).expect("stamp codec marker");
        let (schema, holder) = build_schema();
        let index = Index::open_or_create(MmapDirectory::open(&dir).unwrap(), schema).unwrap();
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        for id in 0..24u64 {
            add_doc(&mut writer, &holder, id);
            writer.commit().unwrap();
        }
        drop(writer);
        let backend = TantivyBackend::open(&dir).expect("reopen the preserved index");
        let before = backend.stats().expect("stats before compact");
        assert_eq!(before.doc_count, 24, "all docs survived reopen");
        assert_eq!(before.segment_count, 24, "NoMergePolicy kept the backlog");
        let budget = CompactBudget {
            max_merge_bytes: 32 * 1024 * 1024,
            max_cpu_ms: None,
        };
        for _ in 0..16 {
            backend.compact(budget).expect("bounded compact");
        }
        let after = backend.stats().expect("stats after compact");
        assert_eq!(after.doc_count, 24, "merge must never drop documents");
        assert!(
            after.segment_count < before.segment_count,
            "compact must shrink fan-out: {} -> {}",
            before.segment_count,
            after.segment_count
        );
        assert!(
            after.segment_count <= 6,
            "24 one-doc segments converge to a handful, got {}",
            after.segment_count
        );
        let counters = backend.merge_counters();
        assert!(counters.runs >= 1, "compact executed at least one merge");
        assert!(counters.input_segments >= counters.runs);
        // 24 singletons drain through merges into three 8-doc segments.
        assert_eq!(
            counters.output_docs, 24,
            "all docs flow through merge output"
        );
        assert_eq!(
            counters.input_docs, 24,
            "all singleton docs were merge input"
        );
        assert!(
            counters.output_bytes > 0,
            "on-disk merge must write bytes (merge write-amplification meter)"
        );
        assert_eq!(
            after.merge_runs, counters.runs,
            "SearchStats mirrors the meter"
        );
        assert_eq!(after.merge_output_bytes, counters.output_bytes);
        assert_eq!(after.merge_output_docs, counters.output_docs);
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
        // merged — the index grew to hundreds of segments. Segments within
        // one `LogMergePolicy` level (0.75-ratio size band) must still
        // combine, even at different exact sizes.
        let (schema, holder) = build_schema();
        let index = Index::create_in_ram(schema);
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        writer.set_merge_policy(Box::new(NoMergePolicy));
        // Six segments of distinct sizes whose log2-values fit one
        // 0.75-ratio level: log2(70)≈6.13 .. log2(95)≈6.57 (span 0.44).
        for (seg, size) in [70u32, 75, 80, 85, 90, 95].into_iter().enumerate() {
            for d in 0..size {
                add_doc(&mut writer, &holder, u64::from(seg as u32 * 1000 + d));
            }
            writer.commit().unwrap();
        }
        let metas = index.searchable_segment_metas().unwrap();
        let candidates = bounded_merge_candidates(&metas, MergePolicyConfig::default());
        assert_eq!(candidates.len(), 1, "same-tier uneven segments merge");
        assert_eq!(candidates[0].0.len(), 6, "all six same-tier segments");
        // Every selected segment is in the same level (64..=127 doc band).
        let ids: std::collections::HashSet<_> = candidates[0].0.iter().copied().collect();
        for meta in &metas {
            if ids.contains(&meta.id()) {
                assert!(
                    (64..=127).contains(&meta.num_docs()),
                    "selected segment {} has {} docs, outside the level",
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

    /// Backward compatibility: an index written before the n-gram position
    /// optimisation stores `WithFreqsAndPositions` on `name_n`/`path_n`.
    /// The current build declares `WithFreqs`, and `Index::open_or_create`
    /// compares the full schema, so the open path must bypass that equality
    /// check for existing roots. This test materialises the old schema and
    /// proves the index keeps serving without a forced reindex.
    #[test]
    fn pre_optimisation_ngram_position_index_opens_without_reindex() {
        let dir = scratch("legacy-ngram-positions");
        let (legacy_schema, legacy_holder) =
            build_schema_with_ngram_option(IndexRecordOption::WithFreqsAndPositions);
        let index = tantivy::Index::create_in_dir(&dir, legacy_schema).unwrap();
        register_tokenizers(&index);
        let mut writer = index.writer_with_num_threads(1, 15 * 1024 * 1024).unwrap();
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, "holiday-photo.jpg".to_string());
        fields.insert(
            LexicalField::Path,
            "E:/Pictures/holiday-photo.jpg".to_string(),
        );
        fields.insert(LexicalField::Extension, "jpg".to_string());
        fields.insert(LexicalField::Body, "beach sunset".to_string());
        writer
            .add_document(build_document(
                &legacy_holder,
                &SearchDoc {
                    object_id: ObjectId(1),
                    parent_object_id: None,
                    fields,
                },
            ))
            .unwrap();
        writer.commit().unwrap();
        drop(writer);
        drop(index);
        write_codec_marker(&dir).unwrap();

        let backend = TantivyBackend::open(&dir).expect("legacy index opens without reindex");
        let docs = backend.get_many(&[ObjectId(1)]).unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].fields[&LexicalField::Name], "holiday-photo.jpg");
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

#[cfg(test)]
mod generation_publication_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-search/generation")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn doc(id: u64) -> IndexOp {
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, format!("gen_doc_{id}.txt"));
        fields.insert(LexicalField::Body, "generation publication body".into());
        IndexOp::Upsert(SearchDoc {
            object_id: ObjectId(id),
            parent_object_id: None,
            fields,
        })
    }

    #[test]
    fn fresh_backend_starts_at_one_and_first_commit_publishes_two() {
        let dir = scratch("fresh-start");
        let backend = TantivyBackend::open(&dir).unwrap();
        assert_eq!(backend.published_generation().unwrap(), 1);
        backend.apply_batch(&[doc(1)]).unwrap();
        assert_eq!(backend.published_generation().unwrap(), 2);
        let text = std::fs::read_to_string(generation_marker_path(&dir)).unwrap();
        assert_eq!(text.trim(), "2");
        // Atomic rewrite leaves no tmp leftover behind.
        assert!(!dir.join(format!("{GENERATION_MARKER}.tmp")).exists());
    }

    #[test]
    fn cross_process_mirror_observes_published_generation() {
        let dir = scratch("mirror-observe");
        {
            let ingest = TantivyBackend::open(&dir).unwrap();
            ingest.apply_batch(&[doc(1)]).unwrap();
            ingest.apply_batch(&[doc(2)]).unwrap();
            assert_eq!(ingest.published_generation().unwrap(), 3);
        }
        // A SEPARATE read-only instance sees the persisted bump and starts
        // its in-RAM counter at the published generation (GP-1).
        let mirror = TantivyBackend::open_read_only(&dir).unwrap();
        assert_eq!(mirror.generation.load(Ordering::Relaxed), 3);
        assert_eq!(mirror.published_generation().unwrap(), 3);
        drop(mirror);

        // delete_all is a content-changing commit and bumps it too.
        let ingest = TantivyBackend::open(&dir).unwrap();
        ingest.delete_all_documents().unwrap();
        assert_eq!(ingest.published_generation().unwrap(), 4);
        let mirror = TantivyBackend::open_read_only(&dir).unwrap();
        assert_eq!(mirror.published_generation().unwrap(), 4);
    }

    #[test]
    fn live_read_only_mirror_advances_generation_on_reload() {
        let dir = scratch("mirror-live-generation");
        let ingest = TantivyBackend::open(&dir).unwrap();
        ingest.apply_batch(&[doc(1)]).unwrap();
        let mirror = TantivyBackend::open_read_only(&dir).unwrap();
        assert_eq!(mirror.generation.load(Ordering::Relaxed), 2);

        ingest.apply_batch(&[doc(2)]).unwrap();
        mirror.reload().unwrap();
        assert_eq!(mirror.generation.load(Ordering::Relaxed), 3);
        assert_eq!(mirror.published_generation().unwrap(), 3);
    }

    #[test]
    fn missing_watermark_defaults_to_one() {
        let dir = scratch("missing-defaults");
        assert_eq!(read_generation_marker(&dir).unwrap(), 1);
        let backend = TantivyBackend::open(&dir).unwrap();
        assert_eq!(backend.published_generation().unwrap(), 1);
        // In-RAM backends have no dir and report the in-RAM counter.
        let ram = TantivyBackend::open_in_memory().unwrap();
        assert_eq!(ram.published_generation().unwrap(), 1);
    }

    #[test]
    fn corrupt_watermark_surfaces_as_typed_error() {
        // Bad payload on disk: open and read both surface Corrupt, never a
        // plausibly-wrong silent `1`.
        let dir = scratch("corrupt-open");
        std::fs::write(generation_marker_path(&dir), b"not-a-number").unwrap();
        assert!(matches!(
            read_generation_marker(&dir),
            Err(LexicalError::Corrupt(_))
        ));
        assert!(matches!(
            TantivyBackend::open(&dir),
            Err(LexicalError::Corrupt(_))
        ));

        // Corruption AFTER open is surfaced by published_generation.
        let live = scratch("corrupt-live");
        let backend = TantivyBackend::open(&live).unwrap();
        backend.apply_batch(&[doc(1)]).unwrap();
        std::fs::write(generation_marker_path(&live), b"garbage").unwrap();
        assert!(matches!(
            backend.published_generation(),
            Err(LexicalError::Corrupt(_))
        ));
    }

    #[test]
    fn publish_failure_is_non_fatal_and_cleans_tmp() {
        // Target occupied by a directory: the rename fails after bounded
        // retries and the tmp file is cleaned up. The COMMIT still succeeds
        // — a failed advisory watermark must never roll back a tantivy
        // commit (non-fatal by design, GP-1).
        let dir = scratch("publish-nonfatal");
        let backend = TantivyBackend::open(&dir).unwrap();
        std::fs::create_dir_all(generation_marker_path(&dir)).unwrap();
        let token = backend.apply_batch(&[doc(1)]).unwrap();
        assert_eq!(token.value(), 2, "commit token unaffected by publish");
        assert!(
            write_generation_marker(&dir, 99).is_err(),
            "file-onto-directory rename must fail typed"
        );
        std::fs::remove_dir_all(generation_marker_path(&dir)).unwrap();
        assert!(!dir.join(format!("{GENERATION_MARKER}.tmp")).exists());
    }

    #[test]
    fn unreadable_watermark_surfaces_backend_error_not_corrupt() {
        // Marker path is a directory: read_to_string fails (not NotFound)
        // and the io error is a typed Backend error, not a misread 1.
        let dir = scratch("unreadable-watermark");
        std::fs::create_dir_all(generation_marker_path(&dir)).unwrap();
        let read = read_generation_marker(&dir);
        assert!(read.is_err(), "directory-as-watermark must not read as 1");
        std::fs::remove_dir_all(generation_marker_path(&dir)).unwrap();
    }

    #[test]
    fn initial_generation_empty_dir_is_one() {
        // The defensive no-dir branch (in-RAM backends never call this, but
        // the helper must stay total): an empty path starts at 1.
        assert_eq!(initial_generation(Path::new("")).unwrap(), 1);
        let dir = scratch("initial-disk");
        assert_eq!(initial_generation(&dir).unwrap(), 1);
        write_generation_marker(&dir, 5).unwrap();
        assert_eq!(initial_generation(&dir).unwrap(), 5);
    }

    #[test]
    fn concurrent_watermark_writers_never_produce_torn_content() {
        let dir = scratch("concurrent");
        std::fs::create_dir_all(&dir).unwrap();
        let writers: Vec<_> = (0..4)
            .map(|thread| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for round in 0..50u64 {
                        let value = 1_000 + thread as u64 * 50 + round;
                        write_generation_marker(&dir, value).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let text = std::fs::read_to_string(generation_marker_path(&dir)).unwrap();
        let parsed: u64 = text
            .trim()
            .parse()
            .expect("final watermark is exactly one decimal id");
        assert!((1_000..1_200).contains(&parsed));
        assert!(!dir.join(format!("{GENERATION_MARKER}.tmp")).exists());
    }
}

#[cfg(test)]
mod evidence_fields_tests {
    use super::*;

    fn tokens(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn name_path_and_extension_match_case_insensitively() {
        let matched = match_evidence_fields(
            "Annual_Report_2024.pdf",
            "D:/docs/Annual_Report_2024.pdf",
            "pdf",
            "",
            false,
            &tokens(&["annual", "pdf"]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(matched.contains(&LexicalField::Name));
        assert!(matched.contains(&LexicalField::Path));
        assert!(matched.contains(&LexicalField::Extension));
        assert!(!matched.contains(&LexicalField::Body));
    }

    #[test]
    fn dedupes_fields_across_repeated_tokens() {
        let matched = match_evidence_fields(
            "report.txt",
            "D:/a/report.txt",
            "txt",
            "",
            false,
            &tokens(&["report", "report"]),
            &ALL_EVIDENCE_FIELDS,
        );
        let name_count = matched.iter().filter(|f| **f == LexicalField::Name).count();
        assert_eq!(name_count, 1);
    }

    #[test]
    fn content_segment_without_stored_match_reports_body() {
        // A segment doc whose stored name/path do not contain the query must
        // have matched its indexed body/section text, so the label is body.
        let matched = match_evidence_fields(
            "chapter-2.txt",
            "D:/novel/chapter-2.txt",
            "txt",
            "",
            true,
            &tokens(&["初雪"]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(matched.contains(&LexicalField::Body));
        // Object-plane docs (parent None) never claim body from stored fields.
        let object = match_evidence_fields(
            "chapter-2.txt",
            "D:/novel/chapter-2.txt",
            "txt",
            "",
            false,
            &tokens(&["初雪"]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(object.is_empty());
    }

    /// UAT 2026-11-20 (`狗`): a content-plane request restricted to
    /// Body/Ocr/Section must not attribute a segment hit to Name/Path, even
    /// though every segment doc carries a copy of the file's name and path.
    /// The wrong label disabled the timed-media demotion downstream.
    #[test]
    fn restricted_content_plane_never_claims_name_or_path() {
        let allowed = [LexicalField::Body, LexicalField::Ocr, LexicalField::Section];
        let matched = match_evidence_fields(
            "狗狗视频.mp4",
            "Z:/Library/狗狗视频.mp4",
            "mp4",
            "",
            true,
            &tokens(&["狗"]),
            &allowed,
        );
        assert_eq!(matched, vec![LexicalField::Body], "{matched:?}");
        // Stored OCR text still reports the more specific OCR label.
        let ocr = match_evidence_fields(
            "狗狗视频.mp4",
            "Z:/Library/狗狗视频.mp4",
            "mp4",
            "狗在跑",
            true,
            &tokens(&["狗"]),
            &allowed,
        );
        assert_eq!(ocr, vec![LexicalField::Ocr], "{ocr:?}");
        // The object plane keeps its name/path attribution.
        let object = match_evidence_fields(
            "狗狗视频.mp4",
            "Z:/Library/狗狗视频.mp4",
            "mp4",
            "",
            false,
            &tokens(&["狗"]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(object.contains(&LexicalField::Name), "{object:?}");
    }

    #[test]
    fn empty_or_oversized_tokens_are_ignored() {
        let matched = match_evidence_fields(
            "a.txt",
            "D:/a.txt",
            "txt",
            "",
            true,
            &tokens(&["", "zz"]),
            &ALL_EVIDENCE_FIELDS,
        );
        // "zz" is not in any stored field; the empty token is skipped, but the
        // segment heuristic still fires because the token list is non-empty.
        assert!(matched.contains(&LexicalField::Body));
        let no_tokens = match_evidence_fields(
            "a.txt",
            "D:/a.txt",
            "txt",
            "",
            true,
            &tokens(&[]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(no_tokens.is_empty());
    }

    #[test]
    fn extension_matches_exact_ascii_case_insensitively() {
        let matched = match_evidence_fields(
            "movie.MKV",
            "D:/v/movie.MKV",
            "MKV",
            "",
            false,
            &tokens(&["mkv"]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(matched.contains(&LexicalField::Extension));
        // A token that is only a substring of the extension must not match.
        let partial = match_evidence_fields(
            "movie.mkv",
            "D:/v/movie.mkv",
            "mkv",
            "",
            false,
            &tokens(&["mk"]),
            &ALL_EVIDENCE_FIELDS,
        );
        assert!(!partial.contains(&LexicalField::Extension));
    }

    #[test]
    fn contains_ci_is_bounded_and_boundary_safe() {
        assert!(contains_ci("Annual Report", "REPORT"));
        assert!(contains_ci("annual report", "Annual"));
        assert!(!contains_ci("no match", "zzz"));
        assert!(!contains_ci("", "x"));
        assert!(!contains_ci("abc", ""));
        assert!(!contains_ci("abc", "abcd"));
        // ASCII case folding only: high bytes are compared exactly, and a
        // needle whose bytes are not contiguous must not match.
        assert!(contains_ci("年度项目", "年度"));
        assert!(!contains_ci("年度项目", "年目"));
        assert!(!contains_ci("é", "c3"));
        // Long haystack is scanned only to the 4KiB guard.
        let long = "a".repeat(8192) + "NEEDLE";
        assert!(!contains_ci(&long, "needle"));
    }

    #[test]
    fn evidence_scan_window_snaps_down_to_char_boundary() {
        // 1366 three-byte CJK characters = 4098 bytes, so offset 4096 falls
        // inside the final character and is not a char boundary.
        let haystack = "猫".repeat(1366);
        assert_eq!(haystack.len(), 4098);
        assert!(!haystack.is_char_boundary(4096));
        let window = evidence_scan_window(haystack.as_str());
        assert_eq!(window.len(), 4095);
        assert!(window.is_char_boundary(window.len()));
        assert_eq!(window, &haystack[..4095]);

        // Exactly at the cap: returned untouched, no truncation.
        let exact = format!("{}{}", "猫".repeat(1365), "a");
        assert_eq!(exact.len(), 4096);
        assert_eq!(evidence_scan_window(exact.as_str()).len(), 4096);

        // Short and empty haystacks are returned as-is.
        assert_eq!(evidence_scan_window("猫狗"), "猫狗");
        assert_eq!(evidence_scan_window(""), "");
    }

    #[test]
    fn contains_ci_does_not_panic_on_multibyte_boundary() {
        let haystack = format!("{}狗", "猫".repeat(1366));
        // 狗 sits past the 4 KiB window and must not be scanned.
        assert!(contains_ci(&haystack, "猫"));
        assert!(!contains_ci(&haystack, "狗"));
    }
}

#[cfg(test)]
mod prefix_filter_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-search/prefix")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// doc §17.1: on an index without the `path_raw` lane (written before
    /// this field existed) a prefix filter must FAIL loudly with a typed
    /// reindex error, never silently return zero results.
    #[test]
    fn prefix_filter_without_path_raw_fails_loudly() {
        let backend = TantivyBackend::open(&scratch("no-raw")).unwrap();
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, "deep.txt".into());
        fields.insert(
            LexicalField::Path,
            "D:/Pictures/上海野生动物园/2026/1.jpg".into(),
        );
        backend
            .apply_batch(&[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(70),
                parent_object_id: None,
                fields,
            })])
            .unwrap();
        // Simulate a pre-`path_raw` index: the slot resolves to None on
        // open, exactly as `ensure_schema_matches` does for legacy dirs.
        let backend = {
            let mut b = backend;
            b.schema.path_raw = None;
            b
        };
        let req = LexicalRequest {
            query: "1.jpg".into(),
            top_k: 10,
            boosts: std::collections::HashMap::new(),
            filter_expr: None,
            filters: vec![FieldFilter::path_prefix("D:/Pictures/上海野生动物园")],
            and_terms: false,
            ..Default::default()
        };
        let err = backend
            .search(&req)
            .expect_err("missing path_raw must reject prefix filters");
        assert!(
            matches!(err, LexicalError::VersionMismatch(_)),
            "typed reindex error expected: {err:?}"
        );
        assert!(
            err.to_string().contains("reindex"),
            "message points at the remedy: {err}"
        );
    }

    /// The `path_raw` slot is populated by `build_document` and served by
    /// the range query, so a freshly created index answers prefix filters
    /// (the on-disk contract test covers both backends end-to-end).
    #[test]
    fn fresh_index_writes_and_serves_path_raw() {
        let backend = TantivyBackend::open(&scratch("fresh-raw")).unwrap();
        assert!(backend.schema.path_raw.is_some());
    }

    #[test]
    fn not_path_prefix_excludes_directory_without_sibling_boundary_loss() {
        let backend = TantivyBackend::open(&scratch("not-prefix-boundary")).unwrap();
        for (object_id, path) in [
            (80u64, "D:/root/in/shared.txt"),
            (81, "D:/root/in2/shared.txt"),
            (82, "D:/root/elsewhere/shared.txt"),
        ] {
            let mut fields = std::collections::HashMap::new();
            fields.insert(LexicalField::Name, "shared.txt".into());
            fields.insert(LexicalField::Path, path.into());
            backend
                .apply_batch(&[IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(object_id),
                    parent_object_id: None,
                    fields,
                })])
                .unwrap();
        }
        let hits = backend
            .search(&LexicalRequest {
                query: "shared".into(),
                top_k: 10,
                boosts: std::collections::HashMap::new(),
                filter_expr: None,
                filters: vec![FieldFilter::not_path_prefix("D:/root/in")],
                and_terms: false,
                ..Default::default()
            })
            .unwrap();
        let mut ids: Vec<u64> = hits.hits.iter().map(|hit| hit.object_id.0).collect();
        ids.sort_unstable();
        assert_eq!(ids, [81, 82], "{hits:?}");
    }

    #[test]
    fn filter_expr_all_any_not_matches_production_semantics() {
        let backend = TantivyBackend::open(&scratch("filter-expr")).unwrap();
        for (object_id, extension, path) in [
            (90u64, "jpg", "D:/root/in/photo.jpg"),
            (91, "png", "D:/root/in/photo.png"),
            (92, "png", "D:/root/elsewhere/photo.png"),
        ] {
            let mut fields = std::collections::HashMap::new();
            fields.insert(LexicalField::Name, "photo".into());
            fields.insert(LexicalField::Extension, extension.into());
            fields.insert(LexicalField::Path, path.into());
            backend
                .apply_batch(&[IndexOp::Upsert(SearchDoc {
                    object_id: ObjectId(object_id),
                    parent_object_id: Some(ObjectId(object_id)),
                    fields,
                })])
                .unwrap();
        }
        let request = LexicalRequest {
            query: "photo".into(),
            top_k: 10,
            boosts: std::collections::HashMap::new(),
            filter_expr: Some(FilterExpr::All(vec![
                FilterExpr::Any(vec![
                    FilterExpr::leaf(FieldFilter::exact(LexicalField::Extension, "jpg")),
                    FilterExpr::leaf(FieldFilter::exact(LexicalField::Extension, "png")),
                ]),
                FilterExpr::Not(Box::new(FilterExpr::leaf(FieldFilter::path_prefix(
                    "D:/root/in",
                )))),
            ])),
            filters: Vec::new(),
            and_terms: false,
            ..Default::default()
        };
        let hits = backend
            .search(&request)
            .expect("boolean filter search")
            .hits;
        assert_eq!(
            hits.iter().map(|hit| hit.object_id.0).collect::<Vec<_>>(),
            [92]
        );
    }
}

#[cfg(test)]
mod point_get_tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-search/point-get")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_doc(id: u64, parent: Option<ObjectId>, ext: &str) -> SearchDoc {
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, format!("photo.{ext}"));
        fields.insert(LexicalField::Path, format!("E:/Pictures/2026/photo.{ext}"));
        fields.insert(LexicalField::Extension, ext.to_ascii_lowercase());
        fields.insert(LexicalField::Body, format!("body of {id}"));
        SearchDoc {
            object_id: ObjectId(id),
            parent_object_id: parent,
            fields,
        }
    }

    fn seed(backend: &TantivyBackend, ids: &[u64]) {
        let ops: Vec<IndexOp> = ids
            .iter()
            .map(|id| {
                IndexOp::Upsert(sample_doc(
                    *id,
                    None,
                    if *id % 2 == 0 { "png" } else { "JPG" },
                ))
            })
            .collect();
        backend.apply_batch(&ops).unwrap();
    }

    #[test]
    fn get_many_empty_id_list_returns_empty() {
        let backend = TantivyBackend::open(&scratch("empty")).unwrap();
        seed(&backend, &[1, 2, 3]);
        assert!(backend.get_many(&[]).unwrap().is_empty());
    }

    #[test]
    fn get_many_round_trips_every_projected_field() {
        let backend = TantivyBackend::open(&scratch("roundtrip")).unwrap();
        seed(&backend, &[11, 12]);
        backend
            .apply_batch(&[IndexOp::Upsert(sample_doc(101, Some(ObjectId(7)), "mp4"))])
            .unwrap();
        let mut docs = backend.get_many(&[ObjectId(11), ObjectId(101)]).unwrap();
        docs.sort_by_key(|doc| doc.object_id.0);
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].parent_object_id, None);
        assert_eq!(docs[0].fields[&LexicalField::Name], "photo.JPG");
        assert_eq!(
            docs[0].fields[&LexicalField::Path],
            "E:/Pictures/2026/photo.JPG"
        );
        assert_eq!(docs[0].fields[&LexicalField::Extension], "jpg");
        assert_eq!(
            docs[0].fields[&LexicalField::Body],
            "",
            "body is index-only: point lookup never returns it"
        );
        assert_eq!(docs[1].parent_object_id, Some(ObjectId(7)));
        assert_eq!(docs[1].fields[&LexicalField::Extension], "mp4");
    }

    #[test]
    fn get_many_omits_ids_that_are_not_indexed() {
        let backend = TantivyBackend::open(&scratch("ghost")).unwrap();
        seed(&backend, &[1]);
        let docs = backend.get_many(&[ObjectId(1), ObjectId(999_999)]).unwrap();
        assert_eq!(
            docs.iter().map(|doc| doc.object_id.0).collect::<Vec<_>>(),
            vec![1u64]
        );
    }

    #[test]
    fn get_many_deduplicates_repeated_ids() {
        let backend = TantivyBackend::open(&scratch("dupe")).unwrap();
        seed(&backend, &[5, 6]);
        let docs = backend
            .get_many(&[
                ObjectId(5),
                ObjectId(5),
                ObjectId(5),
                ObjectId(6),
                ObjectId(6),
            ])
            .unwrap();
        assert_eq!(docs.len(), 2);
    }

    #[test]
    fn get_many_at_cap_succeeds_and_one_more_is_rejected() {
        let backend = TantivyBackend::open(&scratch("cap")).unwrap();
        seed(&backend, &[1]);
        let at_cap: Vec<ObjectId> = (0..MAX_POINT_GET as u64).map(ObjectId).collect();
        let docs = backend.get_many(&at_cap).unwrap();
        assert_eq!(docs.len(), 1, "only the indexed id survives the probe");
        let above: Vec<ObjectId> = (0..=MAX_POINT_GET as u64).map(ObjectId).collect();
        let err = backend
            .get_many(&above)
            .expect_err("above the cap must be rejected, not truncated");
        assert!(
            matches!(err, LexicalError::BatchTooLarge(n) if n == MAX_POINT_GET + 1),
            "typed cap error expected: {err:?}"
        );
    }

    #[test]
    fn get_and_get_many_agree_on_the_projection() {
        let backend = TantivyBackend::open(&scratch("drift")).unwrap();
        seed(&backend, &[21, 22]);
        backend
            .apply_batch(&[IndexOp::Upsert(sample_doc(201, Some(ObjectId(3)), "png"))])
            .unwrap();
        for id in [21u64, 22, 201] {
            let single = backend
                .get(ObjectId(id))
                .unwrap()
                .expect("document must be indexed");
            let bulk = backend.get_many(&[ObjectId(id)]).unwrap();
            assert_eq!(bulk.len(), 1);
            assert_eq!(single.object_id, bulk[0].object_id);
            assert_eq!(single.parent_object_id, bulk[0].parent_object_id);
            assert_eq!(single.fields, bulk[0].fields);
        }
    }
}

#[cfg(test)]
mod search_fields_tests {
    use super::*;

    fn req(fields: Option<Vec<LexicalField>>) -> LexicalRequest {
        LexicalRequest {
            query: "x".to_owned(),
            top_k: 10,
            search_fields: fields,
            ..Default::default()
        }
    }

    #[test]
    fn none_returns_default_in_evaluation_order() {
        let (_schema, holder) = build_schema();
        assert_eq!(
            search_fields(&holder, &req(None)),
            vec![
                LexicalField::Name,
                LexicalField::Path,
                LexicalField::Extension,
                LexicalField::Body,
                LexicalField::Section,
                LexicalField::Ocr,
            ]
        );
    }

    #[test]
    fn caller_order_wins_and_duplicates_and_source_tags_drop() {
        let (_schema, holder) = build_schema();
        let out = search_fields(
            &holder,
            &req(Some(vec![
                LexicalField::Body,
                LexicalField::Name,
                LexicalField::Body,
                LexicalField::SourceImageSemantic,
                LexicalField::Ocr,
            ])),
        );
        assert_eq!(
            out,
            vec![LexicalField::Body, LexicalField::Name, LexicalField::Ocr]
        );
    }

    #[test]
    fn empty_allowlist_emits_no_field() {
        let (_schema, holder) = build_schema();
        assert!(search_fields(&holder, &req(Some(Vec::new()))).is_empty());
    }

    #[test]
    fn fuzzy_fallback_pinned_to_body_never_uses_name_or_path() {
        let (_schema, holder) = build_schema();
        let body_only = LexicalRequest {
            query: "cot".to_owned(),
            top_k: 10,
            search_fields: Some(vec![LexicalField::Body]),
            ..Default::default()
        };
        assert!(
            root_query_fuzzy(&holder, &body_only, &["cot".to_owned()])
                .expect("fuzzy compile is infallible here")
                .is_none(),
            "a Body-pinned plane must not resurrect Name/Path typos"
        );
    }

    #[test]
    fn fuzzy_fallback_empty_allowlist_yields_nothing() {
        let (_schema, holder) = build_schema();
        let none_allowed = LexicalRequest {
            query: "cot".to_owned(),
            top_k: 10,
            search_fields: Some(Vec::new()),
            ..Default::default()
        };
        assert!(
            root_query_fuzzy(&holder, &none_allowed, &["cot".to_owned()])
                .expect("fuzzy compile is infallible here")
                .is_none(),
            "Some(vec![]) means no field may match, fuzzy included"
        );
    }

    #[test]
    fn fuzzy_fallback_default_fields_still_compile_name_path() {
        let (_schema, holder) = build_schema();
        let all_fields = LexicalRequest {
            query: "cot".to_owned(),
            top_k: 10,
            ..Default::default()
        };
        assert!(
            root_query_fuzzy(&holder, &all_fields, &["cot".to_owned()])
                .expect("fuzzy compile is infallible here")
                .is_some(),
            "the default allowlist keeps the Name/Path typo envelope alive"
        );
    }
}

#[cfg(test)]
mod fold_tokenizer_tests {
    use super::*;
    use tantivy::tokenizer::{TextAnalyzer, TokenStream, Tokenizer};

    fn collect<T: Tokenizer>(tokenizer: &mut T, text: &str) -> Vec<(String, usize, usize)> {
        let mut stream = tokenizer.token_stream(text);
        let mut out = Vec::new();
        while stream.advance() {
            let token = stream.token();
            out.push((token.text.clone(), token.offset_from, token.offset_to));
        }
        out
    }

    fn collect_analyzer(analyzer: &mut TextAnalyzer, text: &str) -> Vec<(String, usize, usize)> {
        let mut stream = analyzer.token_stream(text);
        let mut out = Vec::new();
        while stream.advance() {
            let token = stream.token();
            out.push((token.text.clone(), token.offset_from, token.offset_to));
        }
        out
    }

    #[test]
    fn fold_filter_folds_tokens_and_keeps_source_offsets() {
        let text = "Café ＡＢＣ１２３ 繁體";
        let mut analyzer = simple_analyzer();
        let got = collect_analyzer(&mut analyzer, text);
        assert_eq!(got[0].0, "cafe");
        assert_eq!((got[0].1, got[0].2), (0, 5));
        assert_eq!(got[1].0, "abc123");
        assert_eq!(got[2].0, "繁体");
        for (_, from, to) in &got {
            assert!(from < to, "empty token span");
            assert!(*to <= text.len(), "span escaped the source text");
        }
    }

    #[test]
    fn folded_ngram_offsets_stay_in_source_text() {
        let text = "ßＡé";
        let mut tokenizer = FoldedNgramTokenizer::new(2, 2);
        let got = collect(&mut tokenizer, text);
        assert_eq!(got[0], ("ss".to_owned(), 0, 2));
        assert_eq!(got[1], ("sa".to_owned(), 0, 5));
        assert_eq!(got[2], ("ae".to_owned(), 2, 7));
        for (_, from, to) in &got {
            assert!(from < to, "empty gram span");
            assert!(*to <= text.len(), "gram span escaped the source text");
        }
    }

    #[test]
    fn long_substring_query_engages_only_above_max_ngram() {
        // MAX_NGRAM boundary: the ngram dictionary already covers 8 chars,
        // so the regex fallback must stay off there and turn on at 9.
        let (_schema, holder) = build_schema();
        let (word_field, _) = holder.pair(LexicalField::Name);
        assert!(long_substring_query(word_field, "一二三四五六七八").is_none());
        assert!(long_substring_query(word_field, "一二三四五六七八九").is_some());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../_tmp/tests/ps-search/evidence")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// F-M1 end-to-end: the helper test above proves the predicate, this one
    /// proves the real index answers a Name/Path substring longer than the
    /// 8-char ngram window.  Boundary -1 / boundary / boundary + 1 / +2.
    #[test]
    fn long_cjk_name_and_path_substrings_hit_the_real_index() {
        let backend = TantivyBackend::open(&scratch("long-cjk")).unwrap();
        let name = "一二三四五六七八九十.txt";
        let path = "D:/资料/一二三四五六七八九十/一二三四五六七八九十.txt";
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, name.into());
        fields.insert(LexicalField::Path, path.into());
        fields.insert(LexicalField::Extension, "txt".into());
        backend
            .apply_batch(&[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(4242),
                parent_object_id: None,
                fields,
            })])
            .unwrap();

        for needle in [
            "一二三四五六七",
            "一二三四五六七八",
            "一二三四五六七八九",
            "一二三四五六七八九十",
        ] {
            let hits = backend
                .search(&LexicalRequest {
                    query: needle.into(),
                    top_k: 5,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(hits.hits.len(), 1, "missed {needle}: {hits:?}");
            let matched = &hits.hits[0].matched;
            assert!(
                matched.contains(&LexicalField::Name),
                "{needle} did not report Name: {matched:?}"
            );
            assert!(
                matched.contains(&LexicalField::Path),
                "{needle} did not report Path: {matched:?}"
            );
        }

        // Above the boundary but absent: the regex fallback must not invent a
        // hit from a non-contiguous sequence.
        let miss = backend
            .search(&LexicalRequest {
                query: "一二三四五六七八一".into(),
                top_k: 5,
                ..Default::default()
            })
            .unwrap();
        assert!(miss.hits.is_empty(), "invented a hit: {miss:?}");
    }

    /// ASCII counterpart of the CJK boundary test: the reported UAT case was
    /// `EkuOMCAU` (8 chars, still an ngram term) hitting
    /// `EKuOMCAUwAAIsnp.jpg` while `EkuOMCAUw` (9 chars, above the ngram
    /// dictionary) returned nothing. The 16-char full stem must hit too.
    #[test]
    fn long_ascii_name_and_path_substrings_hit_the_real_index() {
        let backend = TantivyBackend::open(&scratch("long-ascii")).unwrap();
        let name = "EKuOMCAUwAAIsnp.jpg";
        let path = "W:/downloads/complete/other/EKuOMCAUwAAIsnp.jpg";
        let mut fields = std::collections::HashMap::new();
        fields.insert(LexicalField::Name, name.into());
        fields.insert(LexicalField::Path, path.into());
        fields.insert(LexicalField::Extension, "jpg".into());
        backend
            .apply_batch(&[IndexOp::Upsert(SearchDoc {
                object_id: ObjectId(9_001),
                parent_object_id: None,
                fields,
            })])
            .unwrap();

        for needle in ["EkuOMCAU", "EkuOMCAUw", "EkuOMCAUwAAIsnp"] {
            let hits = backend
                .search(&LexicalRequest {
                    query: needle.into(),
                    top_k: 5,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(hits.hits.len(), 1, "missed {needle}: {hits:?}");
            let matched = &hits.hits[0].matched;
            assert!(
                matched.contains(&LexicalField::Name),
                "{needle} did not report Name: {matched:?}"
            );
            assert!(
                matched.contains(&LexicalField::Path),
                "{needle} did not report Path: {matched:?}"
            );
        }

        let miss = backend
            .search(&LexicalRequest {
                query: "EkuOMCAUx".into(),
                top_k: 5,
                ..Default::default()
            })
            .unwrap();
        assert!(miss.hits.is_empty(), "invented a hit: {miss:?}");
    }
}
