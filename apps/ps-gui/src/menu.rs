//! Quick Search context menu model (design v1.2 SS20 / SS51.4).
//!
//! The launcher keeps exactly four logical action slots with one separator:
//!
//! ```text
//! 打开文件
//! 在文件管理器中显示
//! ────────────
//! 系统右键菜单…      (capability-conditioned)
//! 在此处打开终端
//! ```
//!
//! Everything here is pure so the menu semantics (slot set, separator
//! placement, wrap-around navigation that never lands on a separator) are
//! unit-testable without a frame, a window, or a shell.

/// One logical action slot of the Quick Search menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// Open with the system default handler.
    OpenFile,
    /// Open the parent directory and select the target.
    Reveal,
    /// Hand off to the real platform shell menu (Windows only).
    ShellMenu,
    /// Open a terminal whose CWD is the target directory.
    Terminal,
}

impl Slot {
    /// Stable identity used by tests and the smoke band.
    pub fn tag(self) -> &'static str {
        match self {
            Self::OpenFile => "open",
            Self::Reveal => "reveal",
            Self::ShellMenu => "shell",
            Self::Terminal => "term",
        }
    }

    /// Localised label exactly as specified by SS20.
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenFile => "打开文件",
            Self::Reveal => "在文件管理器中显示",
            Self::ShellMenu => "系统右键菜单…",
            Self::Terminal => "在此处打开终端",
        }
    }
}

/// One rendered row of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// A selectable action.
    Action(Slot),
    /// A non-selectable divider.
    Separator,
}

/// Hard bound on menu rows. The design fixes the menu at four slots plus one
/// separator, so five is the maximum legal construction; the bound also keeps
/// [`MenuNav::with_items`] from accepting an unbounded caller-supplied list.
pub const MAX_ITEMS: usize = 5;

/// Returns true when `item` can receive keyboard highlight.
pub fn is_actionable(item: Item) -> bool {
    matches!(item, Item::Action(_))
}

/// Builds the fixed item list for the current platform capabilities.
///
/// `native_available` is false on every non-Windows platform and on Windows
/// when the shell menu host cannot be created; in that case the slot is
/// omitted entirely rather than rendered as a fake menu (SS20, SS82).
pub fn items(native_available: bool) -> Vec<Item> {
    let mut out = Vec::with_capacity(MAX_ITEMS);
    out.push(Item::Action(Slot::OpenFile));
    out.push(Item::Action(Slot::Reveal));
    out.push(Item::Separator);
    if native_available {
        out.push(Item::Action(Slot::ShellMenu));
    }
    out.push(Item::Action(Slot::Terminal));
    out
}

/// Highlighted-menu cursor state for one open popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuNav {
    items: Vec<Item>,
    cursor: usize,
    has_cursor: bool,
}

impl MenuNav {
    /// Menu for the current platform, cursor on the first action.
    pub fn new(native_available: bool) -> Self {
        Self::with_items(items(native_available))
    }

    /// Adopts `items`, truncating to [`MAX_ITEMS`] and normalising the cursor
    /// onto the first actionable row. A list with no actionable row keeps the
    /// cursor unset so activation can never invent an action.
    pub fn with_items(items: Vec<Item>) -> Self {
        let mut items = items;
        if items.len() > MAX_ITEMS {
            items.truncate(MAX_ITEMS);
        }
        let cursor = items.iter().copied().position(is_actionable);
        Self {
            items,
            cursor: cursor.unwrap_or(0),
            has_cursor: cursor.is_some(),
        }
    }

    /// Rendered rows.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Index of the highlighted row, or `None` when nothing is selectable.
    pub fn cursor(&self) -> Option<usize> {
        if self.has_cursor {
            Some(self.cursor)
        } else {
            None
        }
    }

    /// Number of selectable rows.
    pub fn actionable_count(&self) -> usize {
        self.items
            .iter()
            .copied()
            .filter(|item| is_actionable(*item))
            .count()
    }

    /// Highlighted action, if any.
    pub fn selected(&self) -> Option<Slot> {
        if !self.has_cursor {
            return None;
        }
        match self.items.get(self.cursor)? {
            Item::Action(slot) => Some(*slot),
            Item::Separator => None,
        }
    }

    /// Moves the highlight by `delta` *selectable* rows, skipping separators
    /// and wrapping at both ends. `delta` is clamped to +/-[`MAX_ITEMS`] so a
    /// flooded key repeat cannot drive an unbounded loop.
    pub fn move_by(&mut self, delta: i32) {
        if !self.has_cursor {
            return;
        }
        if self.actionable_count() <= 1 {
            return;
        }
        let step = delta.clamp(-(MAX_ITEMS as i32), MAX_ITEMS as i32);
        let dir = step.signum();
        let mut remaining = step.unsigned_abs();
        let mut index = self.cursor;
        while remaining > 0 {
            let Some(next) = self.next_actionable(index, dir) else {
                return;
            };
            index = next;
            remaining -= 1;
        }
        self.cursor = index;
    }

    /// Scans at most one full revolution from `from` in direction `dir`.
    fn next_actionable(&self, from: usize, dir: i32) -> Option<usize> {
        let total = self.items.len();
        let mut probe = from;
        for _ in 0..total {
            probe = advance(probe, dir, total);
            if is_actionable(self.items[probe]) {
                return Some(probe);
            }
        }
        None
    }

    /// Highlights `index` when it points at an actionable row.
    pub fn set_cursor(&mut self, index: usize) -> bool {
        match self.items.get(index) {
            Some(item) if is_actionable(*item) => {
                self.cursor = index;
                self.has_cursor = true;
                true
            }
            _ => false,
        }
    }

    /// Consumes the nav and returns the action to run.
    pub fn activate(&self) -> Option<Slot> {
        self.selected()
    }
}

/// Moves `index` by `step` inside `total` with wrap-around, without ever
/// wrapping through an overflow of `i32`.
fn advance(index: usize, step: i32, total: usize) -> usize {
    let total = total.max(1) as i64;
    let mut next = index as i64 + i64::from(step);
    next %= total;
    if next < 0 {
        next += total;
    }
    next as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_tag_and_label_are_distinct() {
        let slots = [
            Slot::OpenFile,
            Slot::Reveal,
            Slot::ShellMenu,
            Slot::Terminal,
        ];
        let tags: Vec<&str> = slots.iter().map(|slot| slot.tag()).collect();
        let labels: Vec<&str> = slots.iter().map(|slot| slot.label()).collect();
        let mut sorted = tags.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 4);
        let mut sorted = labels.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 4);
        assert_eq!(Slot::OpenFile.label(), "打开文件");
        assert_eq!(Slot::Reveal.label(), "在文件管理器中显示");
        assert_eq!(Slot::ShellMenu.label(), "系统右键菜单…");
        assert_eq!(Slot::Terminal.label(), "在此处打开终端");
    }

    #[test]
    fn items_native_has_five_rows_with_one_separator() {
        let items = items(true);
        assert_eq!(items.len(), 5);
        assert_eq!(items[2], Item::Separator);
        assert_eq!(items[3], Item::Action(Slot::ShellMenu));
        assert_eq!(
            items
                .iter()
                .filter(|item| **item == Item::Separator)
                .count(),
            1
        );
        assert_eq!(MenuNav::new(true).actionable_count(), 4);
    }

    #[test]
    fn items_without_native_omits_shell_slot() {
        let items = items(false);
        assert_eq!(items.len(), 4);
        assert_eq!(items[2], Item::Separator);
        assert!(!items.contains(&Item::Action(Slot::ShellMenu)));
        assert_eq!(MenuNav::new(false).actionable_count(), 3);
    }

    #[test]
    fn is_actionable_only_true_for_action() {
        assert!(is_actionable(Item::Action(Slot::Terminal)));
        assert!(!is_actionable(Item::Separator));
    }

    #[test]
    fn new_starts_on_first_action() {
        let nav = MenuNav::new(true);
        assert_eq!(nav.cursor(), Some(0));
        assert_eq!(nav.selected(), Some(Slot::OpenFile));
    }

    #[test]
    fn down_navigation_skips_separator() {
        let mut nav = MenuNav::new(true);
        nav.move_by(1);
        assert_eq!(nav.cursor(), Some(1));
        nav.move_by(1);
        assert_eq!(nav.cursor(), Some(3));
        assert_eq!(nav.selected(), Some(Slot::ShellMenu));
        nav.move_by(1);
        assert_eq!(nav.cursor(), Some(4));
        assert_eq!(nav.selected(), Some(Slot::Terminal));
    }

    #[test]
    fn up_navigation_wraps_separator_to_last() {
        let mut nav = MenuNav::new(true);
        nav.move_by(-1);
        assert_eq!(nav.cursor(), Some(4));
        assert_eq!(nav.selected(), Some(Slot::Terminal));
        nav.move_by(-1);
        assert_eq!(nav.cursor(), Some(3));
    }

    #[test]
    fn down_from_last_wraps_to_first() {
        let mut nav = MenuNav::new(true);
        nav.move_by(3);
        assert_eq!(nav.cursor(), Some(4));
        nav.move_by(1);
        assert_eq!(nav.cursor(), Some(0));
    }

    #[test]
    fn move_by_zero_is_noop() {
        let mut nav = MenuNav::new(true);
        nav.move_by(1);
        nav.move_by(0);
        assert_eq!(nav.cursor(), Some(1));
    }

    #[test]
    fn huge_delta_is_clamped_to_bounded_steps() {
        // A flooded key repeat is clamped to MAX_ITEMS selectable hops, so it
        // can never spin the scan loop; with 4 actions that is one extra hop.
        let mut nav = MenuNav::new(true);
        nav.move_by(i32::MAX);
        assert_eq!(nav.cursor(), Some(1));
        let mut nav = MenuNav::new(true);
        nav.move_by(i32::MIN);
        assert_eq!(nav.cursor(), Some(4));
        // A whole number of cycles returns to the same row.
        for delta in [4i32, -4] {
            let mut nav = MenuNav::new(true);
            nav.move_by(delta);
            assert_eq!(nav.cursor(), Some(0), "delta {delta}");
        }
        // Anything past the clamp behaves like exactly MAX_ITEMS hops.
        for delta in [8i32, -8, i32::MAX, i32::MIN + 1] {
            let mut nav = MenuNav::new(true);
            nav.move_by(delta);
            let mut clamped = MenuNav::new(true);
            clamped.move_by(delta.signum() * MAX_ITEMS as i32);
            assert_eq!(nav.cursor(), clamped.cursor(), "delta {delta}");
        }
    }

    #[test]
    fn empty_items_has_no_cursor_and_no_action() {
        let nav = MenuNav::with_items(Vec::new());
        assert_eq!(nav.cursor(), None);
        assert_eq!(nav.selected(), None);
        assert_eq!(nav.actionable_count(), 0);
        assert_eq!(nav.activate(), None);
    }

    #[test]
    fn separator_only_items_has_no_cursor() {
        let mut nav = MenuNav::with_items(vec![Item::Separator, Item::Separator]);
        assert_eq!(nav.cursor(), None);
        nav.move_by(1);
        assert_eq!(nav.cursor(), None);
        assert!(!nav.set_cursor(0));
    }

    #[test]
    fn one_actionable_item_never_moves() {
        let mut nav = MenuNav::with_items(vec![Item::Separator, Item::Action(Slot::Reveal)]);
        assert_eq!(nav.cursor(), Some(1));
        nav.move_by(1);
        assert_eq!(nav.cursor(), Some(1));
        nav.move_by(-1);
        assert_eq!(nav.cursor(), Some(1));
        nav.move_by(5);
        assert_eq!(nav.selected(), Some(Slot::Reveal));
    }

    #[test]
    fn with_items_truncates_to_max_items() {
        let flooded = vec![Item::Action(Slot::Terminal); MAX_ITEMS + 40];
        let nav = MenuNav::with_items(flooded);
        assert_eq!(nav.items().len(), MAX_ITEMS);
        assert_eq!(nav.actionable_count(), MAX_ITEMS);
    }

    #[test]
    fn set_cursor_rejects_separator_and_out_of_range() {
        let mut nav = MenuNav::new(true);
        assert!(!nav.set_cursor(2));
        assert!(!nav.set_cursor(99));
        assert!(nav.set_cursor(4));
        assert_eq!(nav.selected(), Some(Slot::Terminal));
    }

    #[test]
    fn zero_total_items_move_by_is_safe() {
        let mut nav = MenuNav::with_items(Vec::new());
        nav.move_by(1);
        nav.move_by(-1);
        nav.move_by(i32::MAX);
        assert_eq!(nav.cursor(), None);
    }

    #[test]
    fn moves_count_actions_not_rows() {
        // 5 rows / 4 actions: two hops from OpenFile land on ShellMenu, which
        // proves separators are skipped rather than merely stepped over.
        let mut nav = MenuNav::new(true);
        nav.move_by(2);
        assert_eq!(nav.selected(), Some(Slot::ShellMenu));
        nav.move_by(-2);
        assert_eq!(nav.selected(), Some(Slot::OpenFile));
        let mut nav = MenuNav::new(false);
        nav.move_by(2);
        assert_eq!(nav.selected(), Some(Slot::Terminal));
        nav.move_by(1);
        assert_eq!(nav.selected(), Some(Slot::OpenFile));
    }

    #[test]
    fn advance_wraps_negative_and_positive() {
        assert_eq!(advance(0, -1, 5), 4);
        assert_eq!(advance(4, 1, 5), 0);
        assert_eq!(advance(2, 0, 5), 2);
        assert_eq!(advance(0, 7, 5), 2);
        assert_eq!(advance(3, -9, 5), 4);
    }

    #[test]
    fn advance_with_zero_total_does_not_panic() {
        assert_eq!(advance(0, 1, 0), 0);
    }

    #[test]
    fn navigation_is_always_on_an_action_for_any_delta() {
        for delta in -40i32..=40 {
            for native in [true, false] {
                let mut nav = MenuNav::new(native);
                nav.move_by(delta);
                let idx = nav.cursor().expect("cursor");
                assert!(is_actionable(nav.items()[idx]));
            }
        }
    }
}
