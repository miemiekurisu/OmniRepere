//! Bounded Timeline view over the active result stream (doc §52/§57).

use chrono::{Local, TimeZone};

/// Hard cap for flattened timeline rows. This is a display guard, not a
/// query path: the active result stream itself remains bounded by the IPC
/// response, while a corrupt or oversized future result cannot grow the UI.
pub const MAX_LINES: usize = 2_000;
/// Height of both timeline separators and rows so `show_rows` stays
/// virtualizable without two different line-height layouts.
pub const HEADER_HEIGHT: f32 = 28.0;

/// One row in the flattened Timeline display: either a date header or a
/// reference back to the shared result stream. No result payloads are copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineLine {
    Header(String),
    Row(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TimedIndex {
    epoch_ms: i64,
    index: usize,
}

/// Effective time for a Timeline row. Fresh filesystem metadata wins when the
/// sort cache has it; otherwise the indexing-time mtime is used. This keeps
/// Timeline useful when the index remains but a file changed or was deleted.
#[must_use]
pub fn hit_time_ms(
    hit: &ps_ipc::SearchHit,
    meta: Option<crate::query::HitSortMeta>,
) -> Option<i64> {
    meta.and_then(|meta| meta.mtime_ms)
        .and_then(|value| i64::try_from(value).ok())
        .or_else(|| {
            hit.indexed_mtime_ms
                .and_then(|value| i64::try_from(value).ok())
        })
}

fn local_date_label(epoch_ms: i64) -> Option<String> {
    Local
        .timestamp_millis_opt(epoch_ms)
        .single()
        .map(|time| time.format("%Y-%m-%d").to_string())
}

/// Flattens the active result stream into date-descending timeline lines.
/// Untimed rows stay after dated rows in their original relevance order, so
/// ordering authority does not silently discard results.
#[must_use]
pub fn timeline_lines(
    hits: &[ps_ipc::SearchHit],
    sortmeta: &crate::sortmeta::SortMetaStore,
) -> Vec<TimelineLine> {
    let mut dated = Vec::with_capacity(hits.len().min(MAX_LINES));
    let mut untimed = Vec::with_capacity(hits.len().min(MAX_LINES));
    for (index, hit) in hits.iter().enumerate().take(MAX_LINES) {
        match hit_time_ms(hit, sortmeta.get(hit.object_id)) {
            Some(epoch_ms) => dated.push(TimedIndex { epoch_ms, index }),
            None => untimed.push(index),
        }
    }
    dated.sort_by(|left, right| {
        right
            .epoch_ms
            .cmp(&left.epoch_ms)
            .then_with(|| left.index.cmp(&right.index))
    });

    let total = dated.len() + untimed.len();
    let mut lines = Vec::with_capacity(total.saturating_add(16));
    let mut previous_date: Option<String> = None;
    for item in dated {
        let date = local_date_label(item.epoch_ms);
        if date != previous_date {
            lines.push(TimelineLine::Header(
                date.as_ref()
                    .map_or_else(|| item.epoch_ms.to_string(), String::clone),
            ));
            previous_date = date;
        }
        lines.push(TimelineLine::Row(item.index));
    }
    if !untimed.is_empty() {
        lines.push(TimelineLine::Header("无时间".to_owned()));
    }
    lines.extend(untimed.into_iter().map(TimelineLine::Row));
    lines.truncate(MAX_LINES);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::HitSortMeta;

    fn hit(id: u64, mtime_ms: Option<u64>) -> ps_ipc::SearchHit {
        ps_ipc::SearchHit {
            object_id: id,
            indexed_mtime_ms: mtime_ms,
            ..ps_ipc::SearchHit::default()
        }
    }

    #[test]
    fn fresh_metadata_wins_then_indexed_mtime_is_fallback() {
        let mut hit = hit(1, Some(100));
        hit.indexed_mtime_ms = Some(500);
        assert_eq!(hit_time_ms(&hit, None), Some(500));
        assert_eq!(
            hit_time_ms(
                &hit,
                Some(HitSortMeta {
                    mtime_ms: Some(200),
                    ..Default::default()
                })
            ),
            Some(200)
        );
    }

    #[test]
    fn huge_indexed_mtime_does_not_overflow() {
        assert_eq!(hit_time_ms(&hit(1, Some(u64::MAX)), None), None);
    }

    #[test]
    fn dated_rows_sort_descending_and_untimed_remain_last() {
        let hits = vec![
            hit(1, Some(200)),
            hit(2, None),
            hit(3, Some(300)),
            hit(4, Some(200)),
        ];
        let lines = timeline_lines(&hits, &crate::sortmeta::SortMetaStore::new());
        assert_eq!(
            lines,
            vec![
                TimelineLine::Header(local_date_label(300).unwrap()),
                TimelineLine::Row(2),
                TimelineLine::Row(0),
                TimelineLine::Row(3),
                TimelineLine::Header("无时间".to_owned()),
                TimelineLine::Row(1),
            ]
        );
    }

    #[test]
    fn output_is_hard_capped() {
        let hits: Vec<_> = (0..(MAX_LINES + 100))
            .map(|id| hit(id as u64, Some(id as u64 * 1_000)))
            .collect();
        let lines = timeline_lines(&hits, &crate::sortmeta::SortMetaStore::new());
        assert_eq!(lines.len(), MAX_LINES);
    }
}
