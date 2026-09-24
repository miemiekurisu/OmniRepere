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
    pub fn select_first_soft(&mut self) -> Option<usize> {
        if self.hits.is_empty() {
            self.selected = None;
            return None;
        }
        self.selected = Some(self.hits[0].object_id);
        Some(0)
    }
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
}
