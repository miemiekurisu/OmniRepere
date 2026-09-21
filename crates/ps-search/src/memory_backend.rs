//! In-memory reference SearchBackend — the executable definition of the
//! contract. Real engines (Tantivy et al., Batch 0E) must visibly agree with
//! these semantics: query matching, boosts, filters, Top-K, atomic upserts.

use std::collections::HashMap;
use std::path::Path;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    CommitToken, CompactBudget, IndexOp, LexicalField, LexicalHit, LexicalRequest, LexicalResult,
    LexicalTopK, MAX_BATCH_OPS, SearchBackend, SearchDoc, SearchStats,
};
use crate::ObjectId;
use crate::backend::{AND_TERMS_PHRASE_BOOST, LexicalError};

pub struct MemoryBackend {
    state: RwLock<State>,
    generation: AtomicU64,
}

struct State {
    docs: HashMap<ObjectId, SearchDoc>,
    commit_id: u64,
}

/// ASCII word building + per-CJK-char tokens; lowercased. Good enough to
/// define contract semantics deterministically (engines may differ in scoring
/// details, not in match/no-match).
pub fn tokenize(text: &str) -> Vec<String> {
    tokenize_spans(text)
        .into_iter()
        .map(|(token, _, _)| token)
        .collect()
}

/// `tokenize` plus byte spans, one shared driver so the tantivy body
/// tokenizer and the reference semantics can never drift apart.
/// Span = byte range of the original run/char (before lowercasing).
pub fn tokenize_spans(text: &str) -> Vec<(String, usize, usize)> {
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    let mut current = String::new();
    let mut current_start = 0usize;
    for (offset, ch) in text.char_indices() {
        if ch.is_ascii_alphanumeric() {
            if current.is_empty() {
                current_start = offset;
            }
            current.push(ch.to_lowercase().next().unwrap_or(ch));
        } else {
            if !current.is_empty() {
                out.push((std::mem::take(&mut current), current_start, offset));
            }
            let size = ch.len_utf8();
            // non-ASCII alphanumeric (CJK etc.) becomes a standalone token
            if ch.is_alphanumeric() {
                let lower = ch.to_lowercase().next().unwrap_or(ch).to_string();
                out.push((lower, offset, offset + size));
            }
        }
    }
    if !current.is_empty() {
        let end = text.len();
        out.push((current, current_start, end));
    }
    out
}

fn field_terms(doc: &SearchDoc, field: LexicalField) -> Option<&String> {
    doc.fields.get(&field).filter(|s| !s.is_empty())
}

impl MemoryBackend {
    /// Stable display projection for all hit paths.
    fn display(doc: &SearchDoc) -> (String, String) {
        (
            doc.fields
                .get(&LexicalField::Name)
                .cloned()
                .unwrap_or_default(),
            doc.fields
                .get(&LexicalField::Path)
                .cloned()
                .unwrap_or_default(),
        )
    }

    /// Doc matches when: (a) all filters hold, and (b) some indexed field
    /// contains the query as: exact token set, prefix, or CJK substring.
    fn matches(doc: &SearchDoc, request: &LexicalRequest) -> Option<(f64, Vec<LexicalField>)> {
        for filter in &request.filters {
            let value = doc.fields.get(&filter.field)?;
            if value != &filter.value {
                return None;
            }
        }
        let query_lower = request.query.to_lowercase();
        if query_lower.is_empty() {
            // empty query matches nothing (searchable index has no "all docs"
            // wildcard in the lexical contract)
            return None;
        }
        let query_tokens = tokenize(&query_lower);
        let mut total = 0.0f64;
        let mut matched = Vec::new();
        for field in [
            LexicalField::Name,
            LexicalField::Path,
            LexicalField::Extension,
            LexicalField::Body,
            LexicalField::Section,
        ] {
            let Some(text) = field_terms(doc, field) else {
                continue;
            };
            let text_lower = text.to_lowercase();
            let terms = tokenize(&text_lower);
            let hit = if request.and_terms
                && query_tokens.len() > 1
                && query_tokens.iter().all(|t| t.is_ascii())
            {
                // A.5.3 AND-of-terms: every token must match as an EXACT
                // word token (mirroring the tantivy word-field AND; the
                // prefix/substring flank is not consulted so `reports/`
                // cannot satisfy `report`), and the contiguous phrase adds
                // the proximity ladder on top.
                let all_present = query_tokens.iter().all(|q| terms.iter().any(|t| t == q));
                if all_present {
                    matched.push(field);
                    total += self_boost(request, field);
                    if terms.windows(query_tokens.len()).any(|w| w == query_tokens) {
                        total += self_boost(request, field) * AND_TERMS_PHRASE_BOOST;
                    }
                    continue;
                }
                false
            } else if query_tokens.len() > 1 {
                // phrase: contiguous TOKEN subsequence (separators invisible)
                terms.windows(query_tokens.len()).any(|w| w == query_tokens)
            } else {
                let q = &query_tokens[0];
                terms.iter().any(|t| t == q) || terms.iter().any(|t| t.starts_with(q))
            };
            if hit {
                matched.push(field);
                total += self_boost(request, field);
            }
        }
        if matched.is_empty() {
            None
        } else {
            Some((total, matched))
        }
    }
}

fn self_boost(request: &LexicalRequest, field: LexicalField) -> f64 {
    request.boosts.get(&field).copied().unwrap_or(1.0)
}

/// Same envelope as tantivy_backend::fuzzy_distance (one policy, two impls).
fn fuzzy_distance(token: &str) -> u8 {
    if token.chars().count() >= 6 { 2 } else { 1 }
}

/// Early-exit DP; `None`-free bounded variant capped at 2 so the scan cannot
/// blow O(n²) on long file paths.
fn edit_distance_bounded(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > 2 {
        return 3;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            let best = (prev[j] + cost, cur[j] + 1, prev[j + 1] + 1);
            cur.push(best.0.min(best.1).min(best.2));
        }
        if cur.iter().copied().min().unwrap_or(usize::MAX) > 2 {
            return 3;
        }
        prev = cur;
    }
    prev[b.len()]
}

impl SearchBackend for MemoryBackend {
    fn open(_dir: &Path) -> LexicalResult<Self> {
        Ok(Self {
            state: RwLock::new(State {
                docs: HashMap::new(),
                commit_id: 0,
            }),
            generation: AtomicU64::new(1),
        })
    }

    fn apply_batch(&self, ops: &[IndexOp]) -> LexicalResult<CommitToken> {
        if ops.len() > MAX_BATCH_OPS {
            return Err(LexicalError::BatchTooLarge(ops.len()));
        }
        let mut state = self
            .state
            .write()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        for op in ops {
            match op {
                IndexOp::Upsert(doc) => {
                    state.docs.insert(doc.object_id, doc.clone());
                }
                IndexOp::Delete(id) => {
                    state.docs.remove(id);
                }
            }
        }
        state.commit_id += 1;
        Ok(CommitToken::new(state.commit_id))
    }
    fn search(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        request.validate()?;
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;

        // Reference impl: full scan. Resource-bounded Top-K pruning
        // (BlockWAND etc.) is a production-engine responsibility.
        let mut hits: Vec<LexicalHit> = state
            .docs
            .iter()
            .filter_map(|(id, doc_data)| {
                let (score, matched) = Self::matches(doc_data, request)?;
                let (name, path) = Self::display(doc_data);
                Some(LexicalHit {
                    object_id: *id,
                    parent: doc_data.parent_object_id,
                    score,
                    matched,
                    name,
                    path,
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.object_id.cmp(&b.object_id))
        });
        hits.truncate(request.top_k);
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    /// Reference fuzzy (§37.3): Name/Path tokens within a bounded edit
    /// distance of any query token. Distance mirrors the tantivy policy —
    /// long tokens may stretch to 2, short stay at 1 — so both backends
    /// broaded the SAME fallback envelope.
    fn search_fuzzy(&self, request: &LexicalRequest) -> LexicalResult<LexicalTopK> {
        request.validate()?;
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        let query_lower = request.query.to_lowercase();
        let query_tokens = tokenize(&query_lower);
        let mut hits: Vec<LexicalHit> = state
            .docs
            .iter()
            .filter_map(|(id, doc_data)| {
                for filter in &request.filters {
                    let value = doc_data.fields.get(&filter.field)?;
                    if value != &filter.value {
                        return None;
                    }
                }
                let mut total = 0.0f64;
                let mut matched = Vec::new();
                for field in [LexicalField::Name, LexicalField::Path] {
                    let Some(text) = field_terms(doc_data, field) else {
                        continue;
                    };
                    let terms = tokenize(&text.to_lowercase());
                    let hit = terms.iter().any(|term| {
                        query_tokens.iter().any(|q| {
                            edit_distance_bounded(term, q) <= usize::from(fuzzy_distance(q))
                        })
                    });
                    if hit {
                        matched.push(field);
                        total += self_boost(request, field);
                    }
                }
                if matched.is_empty() {
                    return None;
                }
                let (name, path) = Self::display(doc_data);
                Some(LexicalHit {
                    object_id: *id,
                    parent: doc_data.parent_object_id,
                    score: total,
                    matched,
                    name,
                    path,
                })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.object_id.cmp(&b.object_id))
        });
        hits.truncate(request.top_k);
        Ok(LexicalTopK {
            generation_id: self.generation.load(Ordering::Relaxed),
            hits,
        })
    }

    fn reload(&self) -> LexicalResult<()> {
        // Reference backend holds all state in memory; nothing to re-read.
        Ok(())
    }

    fn compact(&self, _budget: CompactBudget) -> LexicalResult<()> {
        // Reference backend has no segments; vacuously compacted.
        Ok(())
    }

    fn get(&self, object_id: ObjectId) -> LexicalResult<Option<SearchDoc>> {
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        Ok(state.docs.get(&object_id).cloned())
    }

    fn stats(&self) -> LexicalResult<SearchStats> {
        let state = self
            .state
            .read()
            .map_err(|_| LexicalError::Backend("backend lock poisoned".into()))?;
        Ok(SearchStats {
            doc_count: u64::try_from(state.docs.len()).unwrap_or(u64::MAX),
            segment_count: 1,
            segments: vec![crate::SegmentId(0)],
            generation_id: self.generation.load(Ordering::Relaxed),
        })
    }
}
