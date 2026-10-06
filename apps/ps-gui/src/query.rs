//! QueryRunner — the single in-memory search state machine (GUI authority doc
//! §5/§9/§46: one query model, streaming phases, stale-drop, order freeze).
//!
//! Pure logic with no egui/I/O dependency so every branch is unit-tested
//! (AGENTS.md §5: 100% line coverage on own production code). The UI layer
//! only feeds it batches and reads the rendered hits.

use ps_ipc::SearchHit;

/// Ranking phase of the currently visible hit list. Mirrors the backend
/// stream phases the GUI is allowed to understand (doc §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RankState {
    /// First lexical batch (or the one-shot filtered search result).
    Lexical,
    /// Terminal fused ranking (supersedes scores under stable object ids).
    Fused,
}

/// Bounded per-generation search runner.
#[derive(Debug)]
pub struct QueryRunner {
    /// Monotonic query generation (§46: every keystroke-committed query
    /// bumps it; any batch from an older generation is dropped).
    generation: u64,
    query: String,
    /// Visible hits; after a user interaction this ranking stays frozen.
    hits: Vec<SearchHit>,
    phase: RankState,
    /// User interacted with the result area ⇒ visible order is frozen until
    /// the next generation (doc §9.2).
    frozen: bool,
    /// Selected result identity (`object_id`), restored by id on reorder
    /// (doc §46: restore by ID, never by row index).
    selected: Option<u64>,
    top_k: usize,
}

impl QueryRunner {
    /// Hard bound on rows the GUI keeps/renders (bounded memory, doc §4).
    pub const HARD_TOP_K: usize = 200;

    pub fn new(top_k: usize) -> Self {
        Self {
            generation: 0,
            query: String::new(),
            hits: Vec::new(),
            phase: RankState::Lexical,
            frozen: false,
            selected: None,
            top_k: top_k.clamp(1, Self::HARD_TOP_K),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn phase(&self) -> RankState {
        self.phase
    }

    pub fn frozen(&self) -> bool {
        self.frozen
    }

    pub fn top_k(&self) -> usize {
        self.top_k
    }

    /// Re-applies a settings change without dropping an in-flight generation.
    pub fn set_top_k(&mut self, top_k: usize) {
        self.top_k = top_k.clamp(1, Self::HARD_TOP_K);
    }

    pub fn hits(&self) -> &[SearchHit] {
        &self.hits
    }

    pub fn len(&self) -> usize {
        self.hits.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    /// Starts a new query generation: resets visible order, phase, freeze
    /// and selection. `generation` MUST be strictly newer than the previous
    /// one for the stale-drop contract to hold.
    pub fn begin(&mut self, generation: u64, query: String) {
        self.generation = generation;
        self.query = query;
        self.hits.clear();
        self.phase = RankState::Lexical;
        self.frozen = false;
        self.selected = None;
    }

    /// Starts a new generation while the query text stays unchanged, as when
    /// a type tab changes. Keeping the previous generation's rows prevents a
    /// result-column collapse; the new generation immediately invalidates
    /// stale batches, and its first lexical batch replaces the old list.
    pub fn begin_filtering(&mut self, generation: u64, query: String) {
        self.generation = generation;
        self.query = query;
        self.phase = RankState::Lexical;
        self.frozen = false;
        self.selected = None;
    }

    /// Applies one streamed batch. Returns `true` when it changed the
    /// visible list; `false` when the batch is stale (wrong generation) or
    /// a frozen fused reorder was suppressed.
    pub fn apply_batch(
        &mut self,
        generation: u64,
        phase: RankState,
        incoming: Vec<SearchHit>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        match phase {
            RankState::Lexical => {
                self.hits = incoming;
                self.phase = RankState::Lexical;
            }
            RankState::Fused => {
                self.phase = RankState::Fused;
                if self.frozen {
                    return false;
                }
                self.replace_visible(incoming);
            }
        }
        true
    }

    /// Replaces the visible list preserving the selected object id.
    fn replace_visible(&mut self, incoming: Vec<SearchHit>) {
        let keep = self.selected_index_in(&incoming);
        self.hits = incoming;
        self.selected = keep;
    }

    fn selected_index_in(&self, list: &[SearchHit]) -> Option<u64> {
        self.selected
            .and_then(|id| list.iter().any(|h| h.object_id == id).then_some(id))
    }

    pub fn selected_id(&self) -> Option<u64> {
        self.selected
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected
            .and_then(|id| self.hits.iter().position(|h| h.object_id == id))
    }

    pub fn selected(&self) -> Option<&SearchHit> {
        self.selected_index().and_then(|i| self.hits.get(i))
    }

    /// Selects the row at `index` (clamped), freezing the order. Returns the
    /// resulting row index, or `None` when there is nothing to select.
    pub fn select_index(&mut self, index: usize) -> Option<usize> {
        if self.hits.is_empty() {
            self.selected = None;
            return None;
        }
        let idx = index.min(self.hits.len() - 1);
        self.selected = Some(self.hits[idx].object_id);
        self.frozen = true;
        Some(idx)
    }

    /// Moves selection one row down (wraps at the end back to the head).
    pub fn select_next(&mut self) -> Option<usize> {
        let next = match self.selected_index() {
            None => 0,
            Some(i) if i + 1 >= self.hits.len() => 0,
            Some(i) => i + 1,
        };
        self.select_index(next)
    }

    /// Moves selection one row up (wraps at the head back to the tail).
    pub fn select_prev(&mut self) -> Option<usize> {
        let prev = match self.selected_index() {
            None => 0,
            Some(0) => self.hits.len() - 1,
            Some(i) => i - 1,
        };
        self.select_index(prev)
    }

    /// Selects the first row WITHOUT freezing the visible order (used on
    /// first-batch arrival before the user has interacted, so the fused
    /// reorder may still slide the selection into place — doc §9.2).
    /// Reorders the visible window to `mode` (doc §16) preserving the
    /// selected object id and the frozen flag: a user-selected sort is the
    /// user's own interaction, so it must not be mistaken for a backend
    /// reorder that §9.2 would suppress. `Relevance` restores the engine
    /// order (score desc) and needs no metadata. Returns `true` when the
    /// visible order changed.
    pub fn resort(&mut self, mode: SortMode, meta: impl Fn(u64) -> Option<HitSortMeta>) -> bool {
        if self.hits.len() < 2 {
            return false;
        }
        let keep = self.selected;
        sort_hits(&mut self.hits, mode, meta);
        self.selected = keep;
        true
    }

    /// Selects the row whose object id equals `id` (doc §59.4: Inspector
    /// relation rows pivot the runner selection), freezing the visible order
    /// like every explicit selection. Returns the resulting row index, or
    /// `None` when no visible row carries that id.
    pub fn select_by_id(&mut self, id: u64) -> Option<usize> {
        let index = self.hits.iter().position(|h| h.object_id == id)?;
        self.selected = Some(id);
        self.frozen = true;
        Some(index)
    }

    pub fn select_first_soft(&mut self) -> Option<usize> {
        if self.hits.is_empty() {
            self.selected = None;
            return None;
        }
        self.selected = Some(self.hits[0].object_id);
        Some(0)
    }
}

/// User-selectable result order (doc §16). Full Search exposes the switch;
/// Quick Search intentionally stays Relevance-only. The engine always ranks
/// candidates by relevance; a non-Relevance mode only reorders the visible
/// window client-side, so semantic score still decides who enters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortMode {
    #[default]
    Relevance,
    /// Modified time, newest first.
    Modified,
    /// Created/taken time, newest first.
    Created,
    /// File name, case-insensitive ascending.
    Name,
    /// Byte size, largest first.
    Size,
}

impl SortMode {
    /// All modes in UI order (doc §16). Kept in one place so the Full Search
    /// combo and its tests share the exact same option set.
    pub const ALL: [SortMode; 5] = [
        SortMode::Relevance,
        SortMode::Modified,
        SortMode::Created,
        SortMode::Name,
        SortMode::Size,
    ];

    /// Localised label exactly as specified by §16.
    pub fn label(self) -> &'static str {
        match self {
            Self::Relevance => "相关度",
            Self::Modified => "修改时间",
            Self::Created => "创建时间",
            Self::Name => "名称",
            Self::Size => "大小",
        }
    }

    /// True when this mode needs per-hit filesystem metadata to order.
    pub fn needs_metadata(self) -> bool {
        matches!(self, Self::Modified | Self::Created | Self::Size)
    }
}

/// Best-effort per-hit metadata used by non-Relevance sorting. Missing
/// fields order last; the GUI fills them from a bounded background worker
/// (`sortmeta`), never from the UI thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HitSortMeta {
    pub mtime_ms: Option<u64>,
    pub created_ms: Option<u64>,
    pub size: Option<u64>,
}

/// Compares live filesystem metadata with the indexed file snapshot.
/// Missing live metadata means deleted/offline; a different mtime or size
/// means changed since indexing. Unknown indexed metadata stays honest as
/// "not provably stale" so an older daemon cannot create false warnings.
#[must_use]
pub fn indexed_file_is_stale(hit: &SearchHit, live: Option<HitSortMeta>) -> bool {
    if hit.kind != "file" {
        return false;
    }
    let Some(live) = live else {
        return hit.indexed_mtime_ms.is_some() || hit.indexed_size.is_some();
    };
    match (hit.indexed_mtime_ms, hit.indexed_size) {
        (Some(indexed_mtime), _) if live.mtime_ms.is_some_and(|mtime| mtime != indexed_mtime) => {
            true
        }
        (_, Some(indexed_size)) if live.size.is_some_and(|size| size != indexed_size) => true,
        (Some(_), _) if live.mtime_ms.is_none() && live.size.is_none() => true,
        _ => false,
    }
}

/// `None` (missing) orders after `Some`, so fields that could not be read
/// (offline NAS, deleted file) never jump ahead of known values.
fn cmp_opt_desc(a: Option<u64>, b: Option<u64>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => y.cmp(&x),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Relevance tie-break shared by every non-Relevance mode: higher score
/// first, then stable object id, so the ordering is total and deterministic
/// (doc §16: UI order follows the user choice; ties keep relevance).
fn cmp_tie(a: &SearchHit, b: &SearchHit) -> std::cmp::Ordering {
    b.score
        .total_cmp(&a.score)
        .then_with(|| a.object_id.cmp(&b.object_id))
}

/// Orders the visible window by `mode` using the provided metadata
/// resolver. `Relevance` restores the engine order (score desc, object id
/// as the stable tie-break — the fused rank IS score-desc). Missing
/// metadata orders last; remaining ties break by relevance then object id.
pub fn sort_hits(
    hits: &mut [SearchHit],
    mode: SortMode,
    meta: impl Fn(u64) -> Option<HitSortMeta>,
) {
    if hits.len() < 2 {
        return;
    }
    hits.sort_by(|a, b| {
        let order = match mode {
            SortMode::Relevance => cmp_tie(a, b),
            SortMode::Modified => cmp_opt_desc(
                meta(a.object_id).and_then(|m| m.mtime_ms),
                meta(b.object_id).and_then(|m| m.mtime_ms),
            ),
            SortMode::Created => cmp_opt_desc(
                meta(a.object_id).and_then(|m| m.created_ms),
                meta(b.object_id).and_then(|m| m.created_ms),
            ),
            SortMode::Size => cmp_opt_desc(
                meta(a.object_id).and_then(|m| m.size),
                meta(b.object_id).and_then(|m| m.size),
            ),
            SortMode::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        };
        if mode == SortMode::Relevance {
            order
        } else {
            order.then_with(|| cmp_tie(a, b))
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: u64, score: f64) -> SearchHit {
        SearchHit {
            object_id: id,
            score,
            kind: "file".into(),
            name: format!("f{id}.txt"),
            path: format!("D:/x/f{id}.txt"),
            ..Default::default()
        }
    }

    #[test]
    fn new_empty_and_bounded_top_k() {
        let low = QueryRunner::new(0);
        assert_eq!(low.top_k(), 1);
        let high = QueryRunner::new(QueryRunner::HARD_TOP_K + 1000);
        assert_eq!(high.top_k(), QueryRunner::HARD_TOP_K);
        let ok = QueryRunner::new(50);
        assert_eq!(ok.top_k(), 50);
        assert!(ok.is_empty());
        assert_eq!(ok.len(), 0);
        assert_eq!(ok.selected(), None);
        assert_eq!(ok.phase(), RankState::Lexical);
        assert!(!ok.frozen());
    }

    #[test]
    fn begin_resets_phase_order_and_selection() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "a".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(1, 0.1)]);
        r.select_index(0);
        assert!(r.frozen());
        r.begin(2, "b".into());
        assert!(r.is_empty());
        assert_eq!(r.selected(), None);
        assert!(!r.frozen());
        assert_eq!(r.generation(), 2);
        assert_eq!(r.query(), "b");
    }

    #[test]
    fn begin_filtering_retains_rows_until_the_new_generation_replaces_them() {
        let mut runner = QueryRunner::new(10);
        runner.begin(1, "video".into());
        runner.apply_batch(1, RankState::Lexical, vec![hit(1, 0.2), hit(2, 0.1)]);
        runner.select_index(1);

        runner.begin_filtering(2, "video".into());
        assert_eq!(runner.generation(), 2);
        assert_eq!(runner.query(), "video");
        assert_eq!(
            runner
                .hits()
                .iter()
                .map(|h| h.object_id)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(runner.selected(), None);
        assert!(!runner.frozen());
        assert!(!runner.apply_batch(1, RankState::Lexical, vec![hit(9, 0.9)]));

        assert!(runner.apply_batch(2, RankState::Lexical, vec![hit(3, 0.3)]));
        assert_eq!(
            runner
                .hits()
                .iter()
                .map(|h| h.object_id)
                .collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn stale_batch_is_dropped() {
        let mut r = QueryRunner::new(10);
        r.begin(7, "q".into());
        assert!(!r.apply_batch(6, RankState::Lexical, vec![hit(1, 0.9)]));
        assert!(r.is_empty());
        assert!(r.apply_batch(7, RankState::Lexical, vec![hit(5, 0.1)]));
        assert_eq!(r.len(), 1);
        assert_eq!(r.hits()[0].object_id, 5);
    }

    #[test]
    fn lexical_then_fused_updates_visible() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        assert!(r.apply_batch(1, RankState::Lexical, vec![hit(2, 0.2), hit(3, 0.1)]));
        assert_eq!(r.phase(), RankState::Lexical);
        assert_eq!(r.hits()[0].object_id, 2);
        assert!(r.apply_batch(1, RankState::Fused, vec![hit(3, 0.9), hit(2, 0.8)]));
        assert_eq!(r.phase(), RankState::Fused);
        assert_eq!(r.hits()[0].object_id, 3);
        assert_eq!(r.hits()[1].object_id, 2);
    }

    #[test]
    fn selection_survives_fused_reorder() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(2, 0.2), hit(3, 0.1)]);
        r.select_first_soft(); // soft-select id=2 (index 0); order NOT frozen
        assert_eq!(r.selected_id(), Some(2));
        assert_eq!(r.selected().map(|h| h.object_id), Some(2));
        r.apply_batch(1, RankState::Fused, vec![hit(3, 0.9), hit(2, 0.8)]);
        // Visible order re-ranks, but the selection follows its object id
        // across the reorder, never the row index (doc §46).
        assert_eq!(r.hits()[0].object_id, 3);
        assert_eq!(r.hits()[1].object_id, 2);
        assert_eq!(r.selected_index(), Some(1));
        assert_eq!(r.selected().map(|h| h.object_id), Some(2));
    }

    #[test]
    fn fused_reorder_is_frozen_after_interaction() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(2, 0.2), hit(3, 0.1)]);
        r.select_index(1);
        assert!(r.frozen());
        // Fused arrives after the user interacted: visible order must NOT
        // jump under the mouse/cursor.
        assert!(!r.apply_batch(1, RankState::Fused, vec![hit(3, 0.9), hit(2, 0.8)]));
        assert_eq!(r.hits()[0].object_id, 2);
        assert_eq!(r.hits()[1].object_id, 3);
        assert_eq!(r.selected_id(), Some(3));
    }

    #[test]
    fn selection_moves_and_wraps() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(1, 0.3), hit(2, 0.2)]);
        assert_eq!(r.select_index(0), Some(0));
        assert_eq!(r.selected_id(), Some(1));
        assert_eq!(r.select_next(), Some(1));
        assert_eq!(r.selected_id(), Some(2));
        assert_eq!(r.select_prev(), Some(0)); // move up within the list
        assert_eq!(r.selected_id(), Some(1));
        assert_eq!(r.select_prev(), Some(1)); // wraps to tail
        assert_eq!(r.selected_id(), Some(2));
        assert_eq!(r.select_next(), Some(0)); // wraps to head
        assert_eq!(r.selected_id(), Some(1));
    }

    #[test]
    fn select_on_empty_returns_none() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        assert_eq!(r.select_index(0), None);
        assert_eq!(r.select_next(), None);
        assert_eq!(r.select_prev(), None);
        assert_eq!(r.selected_id(), None);
    }

    #[test]
    fn select_index_clamps_to_bounds() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(1, 0.3), hit(2, 0.2)]);
        assert_eq!(r.select_index(99), Some(1));
        assert_eq!(r.selected_id(), Some(2));
        assert_eq!(r.selected_index(), Some(1));
        // Frozen: a later fused reorder must not jump under the user, and an
        // id that is absent in a suppressed batch cannot drop the selection.
        assert!(!r.apply_batch(1, RankState::Fused, vec![hit(9, 0.9)]));
        assert_eq!(r.selected_id(), Some(2));
        assert_eq!(r.hits()[0].object_id, 1);
    }

    #[test]
    fn selection_drops_when_id_vanishes_in_fused() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(1, 0.3), hit(2, 0.2)]);
        r.select_first_soft(); // id=1; order NOT frozen
        assert_eq!(r.selected_id(), Some(1));
        r.apply_batch(1, RankState::Fused, vec![hit(9, 0.9)]);
        // Unfrozen fused replacement drops the selection when its id vanishes.
        assert_eq!(r.selected_id(), None);
        assert_eq!(r.selected_index(), None);
        assert_eq!(r.selected(), None);
    }

    #[test]
    fn fused_stored_for_unfreeze_but_applied_later() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(1, RankState::Lexical, vec![hit(1, 0.3), hit(2, 0.2)]);
        r.select_index(0);
        // frozen; no visible change now
        assert!(!r.apply_batch(1, RankState::Fused, vec![hit(3, 0.7), hit(1, 0.3)]));
        assert_eq!(r.hits()[0].object_id, 1);
        // a new generation always re-orders fresh
        r.begin(2, "q".into());
        r.apply_batch(2, RankState::Lexical, vec![hit(1, 0.3), hit(2, 0.2)]);
        r.apply_batch(2, RankState::Fused, vec![hit(3, 0.7), hit(1, 0.3)]);
        assert_eq!(r.hits()[0].object_id, 3);
    }

    #[test]
    fn select_first_soft_selects_without_freezing() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        assert_eq!(r.select_first_soft(), None);
        assert_eq!(r.selected_id(), None);
        r.apply_batch(1, RankState::Lexical, vec![hit(2, 0.2), hit(3, 0.1)]);
        assert_eq!(r.select_first_soft(), Some(0));
        assert_eq!(r.selected_id(), Some(2));
        assert!(!r.frozen(), "soft select must not freeze visible order");
        // Fused arrives and may still reorder under the soft selection; the
        // selection follows its object id (doc §46).
        assert!(r.apply_batch(1, RankState::Fused, vec![hit(3, 0.9), hit(2, 0.8)]));
        assert_eq!(r.hits()[0].object_id, 3);
        assert_eq!(r.selected_id(), Some(2));
        assert_eq!(r.selected_index(), Some(1));
    }

    fn meta(mtime: u64, created: u64, size: u64) -> HitSortMeta {
        HitSortMeta {
            mtime_ms: Some(mtime),
            created_ms: Some(created),
            size: Some(size),
        }
    }

    #[test]
    fn indexed_file_staleness_covers_missing_changed_and_unknown() {
        let mut indexed = hit(1, 1.0);
        indexed.indexed_mtime_ms = Some(100);
        indexed.indexed_size = Some(20);
        assert!(!indexed_file_is_stale(&indexed, Some(meta(100, 1, 20))));
        assert!(indexed_file_is_stale(
            &indexed,
            Some(HitSortMeta {
                mtime_ms: None,
                created_ms: None,
                size: None,
            })
        ));
        assert!(indexed_file_is_stale(&indexed, Some(meta(101, 1, 20))));
        assert!(indexed_file_is_stale(
            &indexed,
            Some(HitSortMeta {
                mtime_ms: Some(100),
                created_ms: None,
                size: Some(21),
            })
        ));
        indexed.indexed_mtime_ms = None;
        indexed.indexed_size = None;
        assert!(!indexed_file_is_stale(&indexed, None));
        indexed.kind = "note".into();
        indexed.indexed_mtime_ms = Some(100);
        assert!(!indexed_file_is_stale(&indexed, None));
    }

    #[test]
    fn sort_mode_labels_are_localised_and_metadata_need_is_honest() {
        assert_eq!(SortMode::Relevance.label(), "相关度");
        assert_eq!(SortMode::Modified.label(), "修改时间");
        assert_eq!(SortMode::Created.label(), "创建时间");
        assert_eq!(SortMode::Name.label(), "名称");
        assert_eq!(SortMode::Size.label(), "大小");
        assert!(!SortMode::Relevance.needs_metadata());
        assert!(SortMode::Modified.needs_metadata());
        assert!(SortMode::Created.needs_metadata());
        assert!(!SortMode::Name.needs_metadata());
        assert!(SortMode::Size.needs_metadata());
        assert_eq!(SortMode::ALL.len(), 5);
    }

    #[test]
    fn sort_hits_relevance_orders_by_score_desc_then_id() {
        let mut hits = vec![hit(2, 0.5), hit(3, 0.9), hit(1, 0.5)];
        sort_hits(&mut hits, SortMode::Relevance, |_| None);
        let ids: Vec<u64> = hits.iter().map(|h| h.object_id).collect();
        assert_eq!(ids, vec![3, 1, 2]);
    }

    #[test]
    fn sort_hits_modified_newest_first_and_missing_last() {
        let mut hits = vec![hit(1, 0.1), hit(2, 0.2), hit(3, 0.3), hit(4, 0.4)];
        sort_hits(&mut hits, SortMode::Modified, |id| match id {
            1 => Some(meta(100, 0, 0)),
            2 => Some(meta(300, 0, 0)),
            3 => None, // missing orders last
            4 => Some(meta(200, 0, 0)),
            _ => None,
        });
        let ids: Vec<u64> = hits.iter().map(|h| h.object_id).collect();
        assert_eq!(ids, vec![2, 4, 1, 3]);
    }

    #[test]
    fn sort_hits_created_newest_first() {
        let mut hits = vec![hit(1, 0.0), hit(2, 0.0), hit(3, 0.0)];
        sort_hits(&mut hits, SortMode::Created, |id| match id {
            1 => Some(meta(0, 700, 0)),
            2 => Some(meta(0, 900, 0)),
            3 => Some(meta(0, 800, 0)),
            _ => None,
        });
        let ids: Vec<u64> = hits.iter().map(|h| h.object_id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
    }

    #[test]
    fn sort_hits_name_is_case_insensitive_ascending() {
        let mut hits = vec![hit(1, 0.0), hit(2, 0.0), hit(3, 0.0)];
        hits[0].name = "Zebra.txt".into();
        hits[1].name = "apple.txt".into();
        hits[2].name = "Banana.txt".into();
        sort_hits(&mut hits, SortMode::Name, |_| None);
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, vec!["apple.txt", "Banana.txt", "Zebra.txt"]);
    }

    #[test]
    fn sort_hits_size_largest_first_and_missing_last() {
        let mut hits = vec![hit(1, 0.0), hit(2, 0.0), hit(3, 0.0)];
        sort_hits(&mut hits, SortMode::Size, |id| match id {
            1 => Some(meta(0, 0, 10)),
            2 => None,
            3 => Some(meta(0, 0, 99)),
            _ => None,
        });
        let ids: Vec<u64> = hits.iter().map(|h| h.object_id).collect();
        assert_eq!(ids, vec![3, 1, 2]);
    }

    #[test]
    fn sort_hits_ties_break_by_score_then_id() {
        let mut hits = vec![hit(2, 0.4), hit(1, 0.7), hit(3, 0.4)];
        sort_hits(&mut hits, SortMode::Modified, |id| match id {
            1 => Some(meta(500, 0, 0)),
            2 => Some(meta(500, 0, 0)),
            3 => Some(meta(500, 0, 0)),
            _ => None,
        });
        let ids: Vec<u64> = hits.iter().map(|h| h.object_id).collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn resort_preserves_selection_and_frozen_flag() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(
            1,
            RankState::Lexical,
            vec![hit(1, 0.1), hit(2, 0.9), hit(3, 0.5)],
        );
        r.select_index(2); // freezes and selects id 3
        let changed = r.resort(SortMode::Size, |id| match id {
            1 => Some(meta(0, 0, 50)),
            2 => Some(meta(0, 0, 10)),
            3 => Some(meta(0, 0, 5)),
            _ => None,
        });
        assert!(changed);
        assert_eq!(r.hits()[0].object_id, 1);
        assert_eq!(r.selected_id(), Some(3));
        assert_eq!(r.selected_index(), Some(2));
        assert!(r.frozen());
    }

    #[test]
    fn resort_relevance_restores_score_order() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        r.apply_batch(
            1,
            RankState::Lexical,
            vec![hit(1, 0.1), hit(2, 0.9), hit(3, 0.5)],
        );
        let changed = r.resort(SortMode::Relevance, |_| None);
        assert!(changed);
        let ids: Vec<u64> = r.hits().iter().map(|h| h.object_id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
    }

    #[test]
    fn resort_single_or_empty_does_nothing() {
        let mut r = QueryRunner::new(10);
        r.begin(1, "q".into());
        assert!(!r.resort(SortMode::Size, |_| None));
        r.apply_batch(1, RankState::Lexical, vec![hit(1, 0.0)]);
        assert!(!r.resort(SortMode::Size, |_| None));
    }
}
