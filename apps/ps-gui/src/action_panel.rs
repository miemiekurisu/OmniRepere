//! Unified Action Panel model (doc §65): a bounded, filterable action list.

pub const MAX_FILTER_CHARS: usize = 128;

/// Stable identity for every panel action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionId {
    Open,
    OpenWith,
    Reveal,
    QuickLook,
    CopyPath,
    CopyName,
    CopyMatch,
    CopyFile,
    Buffer,
    Favorite,
    Tag,
    Collection,
    Similar,
    SearchFolder,
    SearchSameDate,
    Related,
    Exclude,
}

impl ActionId {
    /// Label used both in the UI and as the filter haystack.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "打开",
            Self::OpenWith => "打开方式…",
            Self::Reveal => "显示位置",
            Self::QuickLook => "快速预览",
            Self::CopyPath => "复制路径",
            Self::CopyName => "复制名称",
            Self::CopyMatch => "复制命中依据",
            Self::CopyFile => "复制文件",
            Self::Buffer => "加入 / 移除缓冲",
            Self::Favorite => "固定 / 取消固定",
            Self::Tag => "添加 / 移除标签",
            Self::Collection => "加入收藏",
            Self::Similar => "查找相似",
            Self::SearchFolder => "搜索所在目录",
            Self::SearchSameDate => "搜索同日期",
            Self::Related => "相关版本 / 重复",
            Self::Exclude => "排除此路径",
        }
    }
}

/// One currently available action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionRow {
    pub id: ActionId,
}

impl ActionRow {
    pub fn label(self) -> &'static str {
        self.id.label()
    }
}

/// Filter draft and cursor for the action list. The cursor indexes the
/// filtered list, so it is normalized whenever the filter changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PanelState {
    pub draft: String,
    pub cursor: Option<usize>,
}

impl PanelState {
    /// Prepares the panel for a newly available action list.
    pub fn open(&mut self) {
        self.draft.clear();
        self.cursor = Some(0);
    }

    /// Bounds the filter input so copy/paste cannot make panel state unbounded.
    pub fn set_filter(&mut self, draft: String) {
        self.draft = draft.chars().take(MAX_FILTER_CHARS).collect();
        self.cursor = Some(0);
    }

    /// Keeps the filtered-list cursor valid after filtering or cursor moves.
    pub fn normalize(&mut self, count: usize) {
        if count == 0 {
            self.cursor = None;
        } else if self.cursor.is_none_or(|index| index >= count) {
            self.cursor = Some(0);
        }
    }
}

/// Builds the bounded action catalog for one selection. Unsupported actions
/// are omitted instead of shown disabled, matching the current capability
/// behavior and keeping the filtered list short.
#[must_use]
pub fn rows(kind: &str, has_evidence: bool, has_mtime: bool, windows: bool) -> Vec<ActionRow> {
    let ids: &[ActionId] = match kind {
        "file" => &[
            ActionId::Open,
            ActionId::OpenWith,
            ActionId::Reveal,
            ActionId::QuickLook,
            ActionId::CopyPath,
            ActionId::CopyName,
            ActionId::CopyMatch,
            ActionId::CopyFile,
            ActionId::Buffer,
            ActionId::Favorite,
            ActionId::Tag,
            ActionId::Collection,
            ActionId::Similar,
            ActionId::SearchFolder,
            ActionId::SearchSameDate,
            ActionId::Related,
            ActionId::Exclude,
        ],
        "note" | "bookmark" | "collection" | "schedule" | "setting" => &[
            ActionId::Open,
            ActionId::CopyName,
            ActionId::CopyMatch,
            ActionId::Favorite,
        ],
        _ => &[],
    };
    ids.iter()
        .copied()
        .filter(|id| match id {
            ActionId::OpenWith | ActionId::CopyFile => windows,
            ActionId::CopyMatch => has_evidence,
            ActionId::SearchSameDate => has_mtime,
            _ => true,
        })
        .map(|id| ActionRow { id })
        .collect()
}

/// Case-insensitive substring filter over display labels.
#[must_use]
pub fn filtered(rows: &[ActionRow], query: &str) -> Vec<ActionRow> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .copied()
        .filter(|row| row.label().to_lowercase().contains(&query))
        .collect()
}

/// Moves the cursor with wrap-around; empty lists always yield `None`.
#[must_use]
pub fn moved_cursor(cursor: Option<usize>, count: usize, delta: i32) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let count32 = u32::try_from(count).ok()?;
    let current32 = u32::try_from(cursor.unwrap_or(0).min(count - 1)).ok()?;
    let next = i64::from(current32) + i64::from(delta);
    let count = i64::from(count32);
    usize::try_from(next.rem_euclid(count)).ok()
}

/// The inclusive `[start, end]` millisecond window for the same local day.
#[must_use]
pub fn same_day_range_ms(mtime_ms: i64) -> Option<(i64, i64)> {
    use chrono::{Local, TimeZone};
    let date = Local.timestamp_millis_opt(mtime_ms).single()?.date_naive();
    let start_time = date.and_hms_opt(0, 0, 0)?;
    let start = Local
        .from_local_datetime(&start_time)
        .earliest()?
        .timestamp_millis();
    let next_date = date.succ_opt()?;
    let next_start = Local
        .from_local_datetime(&next_date.and_hms_opt(0, 0, 0)?)
        .earliest()?
        .timestamp_millis();
    let end = next_start.checked_sub(1)?;
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: ActionId) -> ActionRow {
        ActionRow { id }
    }

    #[test]
    fn empty_kind_has_no_actions() {
        assert!(rows("", true, true, cfg!(windows)).is_empty());
    }

    #[test]
    fn business_objects_only_expose_safe_general_actions() {
        let note = rows("note", true, false, true);
        assert_eq!(
            note,
            vec![
                row(ActionId::Open),
                row(ActionId::CopyName),
                row(ActionId::CopyMatch),
                row(ActionId::Favorite),
            ]
        );
        for kind in ["bookmark", "collection", "schedule", "setting"] {
            let actions = rows(kind, false, true, false);
            assert_eq!(
                actions,
                vec![
                    row(ActionId::Open),
                    row(ActionId::CopyName),
                    row(ActionId::Favorite),
                ]
            );
        }
    }

    #[test]
    fn file_rows_are_ordered_and_bounded() {
        let all = rows("file", true, true, true);
        assert_eq!(all.first().copied().map(ActionRow::label), Some("打开"));
        assert_eq!(
            all.last().copied().map(ActionRow::label),
            Some("排除此路径")
        );
        assert_eq!(all.len(), 17);
    }

    #[test]
    fn conditional_actions_follow_capabilities() {
        let without = rows("file", false, false, true);
        assert!(without.iter().all(|row| row.id != ActionId::CopyMatch));
        assert!(without.iter().all(|row| row.id != ActionId::SearchSameDate));
        assert!(without.iter().any(|row| row.id == ActionId::SearchFolder));
        let without_windows = rows("file", true, true, false);
        assert!(
            without_windows
                .iter()
                .all(|row| row.id != ActionId::OpenWith)
        );
    }

    #[test]
    fn filter_matches_case_insensitively() {
        let all = rows("file", true, true, false);
        assert!(
            filtered(&all, "  复制路径  ")
                .iter()
                .any(|row| row.id == ActionId::CopyPath)
        );
        let matches = filtered(&all, "  相似  ");
        assert_eq!(matches, vec![row(ActionId::Similar)]);
    }

    #[test]
    fn cursor_moves_and_wraps_safely() {
        assert_eq!(moved_cursor(Some(0), 3, -1), Some(2));
        assert_eq!(moved_cursor(Some(2), 3, 1), Some(0));
        assert_eq!(moved_cursor(None, 3, 1), Some(1));
        assert_eq!(moved_cursor(Some(1), 0, 1), None);
    }

    #[test]
    fn filter_input_has_a_hard_character_bound() {
        let mut state = PanelState::default();
        state.set_filter("长".repeat(MAX_FILTER_CHARS + 8));
        assert_eq!(state.draft.chars().count(), MAX_FILTER_CHARS);
        assert_eq!(state.cursor, Some(0));
    }

    #[test]
    fn cursor_normalization_covers_empty_and_overflow() {
        let mut state = PanelState {
            cursor: Some(2),
            ..Default::default()
        };
        state.normalize(0);
        assert_eq!(state.cursor, None);

        state.cursor = Some(4);
        state.normalize(3);
        assert_eq!(state.cursor, Some(0));

        state.cursor = None;
        state.normalize(3);
        assert_eq!(state.cursor, Some(0));

        state.cursor = Some(2);
        state.normalize(3);
        assert_eq!(state.cursor, Some(2));
    }

    #[test]
    fn same_day_range_is_inclusive() {
        use chrono::{TimeZone, Timelike};
        let date = chrono::NaiveDate::from_ymd_opt(2026, 10, 4).unwrap();
        let time = date.and_hms_opt(10, 30, 0).unwrap();
        let mtime = chrono::Local
            .from_local_datetime(&time)
            .single()
            .unwrap()
            .timestamp_millis();
        let (start, end) = same_day_range_ms(mtime).unwrap();
        assert!(start < mtime && mtime < end);
        assert_eq!(
            chrono::Local
                .timestamp_millis_opt(end)
                .single()
                .unwrap()
                .hour(),
            23
        );
    }
}
