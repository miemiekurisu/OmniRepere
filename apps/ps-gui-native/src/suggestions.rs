pub const MAX_QUERY_SUGGESTIONS: usize = 8;
const MAX_SUGGESTION_TEXT_CHARS: usize = 256;
const MAX_HISTORY_CANDIDATES: usize = 256;
const MAX_SAVED_CANDIDATES: usize = 64;
const MAX_TAG_CANDIDATES: usize = 128;
const MAX_MACRO_CANDIDATES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuerySuggestionKind {
    History,
    SavedSearch,
    Continue,
    RecentFile,
    FrequentFile,
    FieldOperator,
    Extension,
    Tag,
    PinnedScope,
    Macro,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuerySuggestion {
    pub label: String,
    pub replacement: String,
    pub kind: QuerySuggestionKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextCandidate<'a> {
    pub label: &'a str,
    pub replacement: &'a str,
}

const FIELD_CANDIDATES: [&str; 7] = [
    "source:", "path:", "ext:", "kind:", "tag:", "after:", "before:",
];
const KIND_CANDIDATES: [&str; 6] = [
    "file",
    "note",
    "bookmark",
    "collection",
    "schedule",
    "setting",
];

pub fn query_suggestions(
    query: &str,
    history: &[String],
    saved: &[TextCandidate<'_>],
    scopes: &[TextCandidate<'_>],
    tags: &[String],
    macros: &[TextCandidate<'_>],
) -> Vec<QuerySuggestion> {
    let Some((token_start, token)) = last_non_space_token(query) else {
        return Vec::new();
    };
    let prefix = query.get(..token_start).unwrap_or_default();
    let mut suggestions = Vec::with_capacity(MAX_QUERY_SUGGESTIONS);
    let mut seen = Vec::with_capacity(MAX_QUERY_SUGGESTIONS);

    for history in history.iter().rev().take(MAX_HISTORY_CANDIDATES) {
        push_suggestion(
            &mut suggestions,
            &mut seen,
            prefix,
            token,
            history,
            history,
            QuerySuggestionKind::History,
        );
    }
    for saved in saved.iter().take(MAX_SAVED_CANDIDATES) {
        push_text_candidate(
            &mut suggestions,
            &mut seen,
            prefix,
            token,
            saved,
            QuerySuggestionKind::SavedSearch,
        );
    }
    for scope in scopes.iter().take(MAX_SAVED_CANDIDATES) {
        push_text_candidate(
            &mut suggestions,
            &mut seen,
            prefix,
            token,
            scope,
            QuerySuggestionKind::PinnedScope,
        );
    }
    for macro_candidate in macros.iter().take(MAX_MACRO_CANDIDATES) {
        push_text_candidate(
            &mut suggestions,
            &mut seen,
            prefix,
            token,
            macro_candidate,
            QuerySuggestionKind::Macro,
        );
    }

    if let Some((key, _value)) = token.split_once(':') {
        match key.to_ascii_lowercase().as_str() {
            "ext" => push_extensions(&mut suggestions, &mut seen, prefix, token),
            "kind" => {
                for kind in KIND_CANDIDATES {
                    push_suggestion(
                        &mut suggestions,
                        &mut seen,
                        prefix,
                        token,
                        kind,
                        &format!("kind:{kind}"),
                        QuerySuggestionKind::FieldOperator,
                    );
                }
            }
            "tag" => {
                for tag in tags.iter().take(MAX_TAG_CANDIDATES) {
                    push_suggestion(
                        &mut suggestions,
                        &mut seen,
                        prefix,
                        token,
                        tag,
                        &format!("tag:{tag}"),
                        QuerySuggestionKind::Tag,
                    );
                }
            }
            _ => {}
        }
    } else {
        for field in FIELD_CANDIDATES {
            push_suggestion(
                &mut suggestions,
                &mut seen,
                prefix,
                token,
                field,
                field,
                QuerySuggestionKind::FieldOperator,
            );
        }
        for tag in tags.iter().take(MAX_TAG_CANDIDATES) {
            let replacement = format!("tag:{tag}");
            push_suggestion(
                &mut suggestions,
                &mut seen,
                prefix,
                token,
                tag,
                &replacement,
                QuerySuggestionKind::Tag,
            );
        }
        push_extensions(&mut suggestions, &mut seen, prefix, token);
    }

    suggestions.truncate(MAX_QUERY_SUGGESTIONS);
    suggestions
}

pub fn revisit_suggestions(
    continue_query: Option<&str>,
    recent: &[TextCandidate<'_>],
    frequent: &[TextCandidate<'_>],
    pinned: &[TextCandidate<'_>],
) -> Vec<QuerySuggestion> {
    let mut suggestions = Vec::with_capacity(MAX_QUERY_SUGGESTIONS);
    if let Some(query) = continue_query.filter(|query| !query.trim().is_empty()) {
        suggestions.push(QuerySuggestion {
            label: format!(
                "继续 · {}",
                middle_ellipsis(query, MAX_SUGGESTION_TEXT_CHARS)
            ),
            replacement: query.to_owned(),
            kind: QuerySuggestionKind::Continue,
        });
    }
    let capacities = [
        (recent, QuerySuggestionKind::RecentFile, "最近"),
        (frequent, QuerySuggestionKind::FrequentFile, "常用"),
        (pinned, QuerySuggestionKind::SavedSearch, "固定"),
    ];
    for (candidates, kind, prefix) in capacities {
        for candidate in candidates {
            if suggestions.len() >= MAX_QUERY_SUGGESTIONS {
                return suggestions;
            }
            suggestions.push(QuerySuggestion {
                label: format!(
                    "{} · {}",
                    prefix,
                    middle_ellipsis(candidate.label, MAX_SUGGESTION_TEXT_CHARS)
                ),
                replacement: candidate.replacement.to_owned(),
                kind,
            });
        }
    }
    suggestions
}

fn middle_ellipsis(text: &str, max_chars: usize) -> String {
    let length = text.chars().count();
    if length <= max_chars {
        return text.to_owned();
    }
    let head_chars = 12.min(max_chars.saturating_sub(1));
    let tail_chars = max_chars.saturating_sub(head_chars + 1);
    let head = text.chars().take(head_chars).collect::<String>();
    let tail = text.chars().skip(length - tail_chars).collect::<String>();
    format!("{head}…{tail}")
}

fn push_extensions(
    suggestions: &mut Vec<QuerySuggestion>,
    seen: &mut Vec<String>,
    prefix: &str,
    token: &str,
) {
    const EXTENSIONS: [&str; 12] = [
        "pdf", "docx", "md", "txt", "png", "jpg", "mp4", "mkv", "mp3", "flac", "zip", "7z",
    ];
    for extension in EXTENSIONS {
        let replacement = format!("ext:{extension}");
        push_suggestion(
            suggestions,
            seen,
            prefix,
            token,
            extension,
            &replacement,
            QuerySuggestionKind::Extension,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn push_suggestion(
    suggestions: &mut Vec<QuerySuggestion>,
    seen: &mut Vec<String>,
    prefix: &str,
    token: &str,
    label: &str,
    replacement: &str,
    kind: QuerySuggestionKind,
) {
    if !valid_candidate(label) || !valid_candidate(replacement) {
        return;
    }
    if !candidate_starts_with_token(replacement, token)
        && !candidate_starts_with_token(label, token)
    {
        return;
    }
    let Some(full_replacement) = full_replacement(prefix, replacement) else {
        return;
    };
    if seen.iter().any(|existing| existing == &full_replacement) {
        return;
    }
    if suggestions.len() >= MAX_QUERY_SUGGESTIONS {
        return;
    }
    seen.push(full_replacement.clone());
    suggestions.push(QuerySuggestion {
        label: label.to_owned(),
        replacement: full_replacement,
        kind,
    });
}

fn push_text_candidate(
    suggestions: &mut Vec<QuerySuggestion>,
    seen: &mut Vec<String>,
    prefix: &str,
    token: &str,
    candidate: &TextCandidate<'_>,
    kind: QuerySuggestionKind,
) {
    push_suggestion(
        suggestions,
        seen,
        prefix,
        token,
        candidate.label,
        candidate.replacement,
        kind,
    );
}

fn full_replacement(prefix: &str, candidate: &str) -> Option<String> {
    Some(format!("{prefix}{candidate}"))
}

fn candidate_starts_with_token(candidate: &str, token: &str) -> bool {
    starts_with_case_insensitive(candidate, token)
}

fn starts_with_case_insensitive(candidate: &str, prefix: &str) -> bool {
    candidate
        .chars()
        .zip(prefix.chars())
        .all(|(candidate_char, prefix_char)| {
            candidate_char.to_lowercase().eq(prefix_char.to_lowercase())
        })
        && candidate.chars().count() >= prefix.chars().count()
}

fn valid_candidate(text: &str) -> bool {
    text.chars().count() <= MAX_SUGGESTION_TEXT_CHARS
        && !text.contains('\0')
        && !text.chars().any(char::is_control)
}

fn last_non_space_token(query: &str) -> Option<(usize, &str)> {
    let mut start = query.len();
    for (index, character) in query.char_indices().rev() {
        if character.is_whitespace() {
            start = index.checked_add(character.len_utf8())?;
            break;
        }
        start = index;
    }
    let token = query.get(start..)?;
    (!token.is_empty()).then_some((start, token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_ellipsis_bounded_and_preserves_tail() {
        assert_eq!(middle_ellipsis("short", 16), "short");
        let text = "abcdefghij".repeat(64);
        let ellipsized = middle_ellipsis(&text, 16);
        assert_eq!(ellipsized.chars().count(), 16);
        assert!(ellipsized.contains('…'));
        assert!(
            ellipsized.ends_with(
                text.chars()
                    .rev()
                    .take(3)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
                    .as_str()
            )
        );
    }

    fn text_candidate<'a>(label: &'a str, replacement: &'a str) -> TextCandidate<'a> {
        TextCandidate { label, replacement }
    }

    #[test]
    fn empty_and_whitespace_queries_return_no_suggestions() {
        assert!(query_suggestions("", &[], &[], &[], &[], &[]).is_empty());
        assert!(query_suggestions(" ", &[], &[], &[], &[], &[]).is_empty());
        assert!(query_suggestions("\t\n　", &[], &[], &[], &[], &[]).is_empty());
    }

    #[test]
    fn last_non_space_token_preserves_byte_spans() {
        assert_eq!(last_non_space_token(""), None);
        assert_eq!(last_non_space_token(" "), None);
        assert_eq!(last_non_space_token("report ext:pd"), Some((7, "ext:pd")));
        assert_eq!(last_non_space_token("中文 测试"), Some((7, "测试")));
    }

    #[test]
    fn history_is_recent_first_and_replaces_only_current_token() {
        let history = ["alpha beta".to_owned(), "中文测试".to_owned()];
        let suggestions = query_suggestions("中", &history, &[], &[], &[], &[]);
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].replacement, "中文测试");
        assert_eq!(suggestions[0].kind, QuerySuggestionKind::History);
    }

    #[test]
    fn history_matching_is_case_insensitive() {
        let history = ["Report Final".to_owned()];
        let suggestions = query_suggestions("report", &history, &[], &[], &[], &[]);
        assert_eq!(suggestions[0].replacement, "Report Final");
    }

    #[test]
    fn saved_search_uses_label_and_query_replacement() {
        let saved = [text_candidate("工作文档", "source:Work kind:note")];
        let suggestions = query_suggestions("工", &[], &saved, &[], &[], &[]);
        assert_eq!(suggestions[0].label, "工作文档");
        assert_eq!(suggestions[0].replacement, "source:Work kind:note");
    }

    #[test]
    fn pinned_scope_suggestions_use_query_replacement() {
        let scopes = [
            text_candidate("Downloads", r"path:W:\downloads"),
            text_candidate("电影", r"path:Z:\Library\电影"),
        ];
        let suggestions = query_suggestions("电", &[], &[], &scopes, &[], &[]);
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].label, "电影");
        assert_eq!(suggestions[0].replacement, r"path:Z:\Library\电影");
        assert_eq!(suggestions[0].kind, QuerySuggestionKind::PinnedScope);
    }

    #[test]
    fn field_completion_covers_known_operators_only() {
        let suggestions = query_suggestions("s", &[], &[], &[], &[], &[]);
        let replacements = suggestions
            .iter()
            .map(|item| item.replacement.as_str())
            .collect::<Vec<_>>();
        assert!(replacements.contains(&"source:"));
        assert!(!replacements.contains(&"unknown:"));
        assert!(
            suggestions
                .iter()
                .all(|item| item.kind == QuerySuggestionKind::FieldOperator)
        );
    }

    #[test]
    fn extension_completion_handles_partial_values() {
        let suggestions = query_suggestions("report ext:pd", &[], &[], &[], &[], &[]);
        assert_eq!(suggestions.len(), 1, "{suggestions:?}");
        assert_eq!(suggestions[0].replacement, "report ext:pdf");
        assert_eq!(suggestions[0].kind, QuerySuggestionKind::Extension);
    }

    #[test]
    fn kind_completion_is_exact_known_kind() {
        let suggestions = query_suggestions("kind:no", &[], &[], &[], &[], &[]);
        assert_eq!(suggestions[0].replacement, "kind:note");
    }

    #[test]
    fn unknown_field_does_not_offer_value_completion() {
        let tags = ["important".to_owned()];
        let suggestions = query_suggestions("unknown:im", &[], &[], &[], &tags, &[]);
        assert!(suggestions.is_empty());
    }

    #[test]
    fn tag_completion_accepts_cjk_and_deduplicates() {
        let tags = ["旅行".to_owned(), "旅行".to_owned()];
        let suggestions = query_suggestions("tag:旅", &[], &[], &[], &tags, &[]);
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].replacement, "tag:旅行");
        assert_eq!(suggestions[0].kind, QuerySuggestionKind::Tag);
    }

    #[test]
    fn plain_tag_suggestions_include_operator_prefix() {
        let tags = ["旅行".to_owned()];
        let suggestions = query_suggestions("旅", &[], &[], &[], &tags, &[]);
        assert_eq!(suggestions[0].replacement, "tag:旅行");
    }

    #[test]
    fn macro_completion_is_pure_local_expansion() {
        let macros = [text_candidate("work:", "source:Work -path:Archive")];
        let suggestions = query_suggestions("wo", &[], &[], &[], &[], &macros);
        assert_eq!(suggestions[0].replacement, "source:Work -path:Archive");
        assert_eq!(suggestions[0].kind, QuerySuggestionKind::Macro);
    }

    #[test]
    fn suggestions_are_deduplicated_by_replacement() {
        let history = ["kind:note".to_owned()];
        let saved = [text_candidate("note", "kind:note")];
        let suggestions = query_suggestions("kind:n", &history, &saved, &[], &[], &[]);
        assert_eq!(suggestions.len(), 1);
    }

    #[test]
    fn invalid_candidates_are_rejected() {
        let history = ["bad\0".to_owned(), "bad\u{7}".to_owned()];
        let suggestions = query_suggestions("bad", &history, &[], &[], &[], &[]);
        assert!(suggestions.is_empty());
    }

    #[test]
    fn suggestion_count_is_hard_capped() {
        let history = (0..MAX_QUERY_SUGGESTIONS * 4)
            .map(|index| format!("query-{index}"))
            .collect::<Vec<_>>();
        let saved = (0..MAX_SAVED_CANDIDATES)
            .map(|_index| text_candidate("saved", "saved"))
            .collect::<Vec<_>>();
        let suggestions = query_suggestions("query", &history, &saved, &[], &[], &[]);
        assert_eq!(suggestions.len(), MAX_QUERY_SUGGESTIONS);
        assert_eq!(suggestions[0].replacement, "query-31");
    }

    #[test]
    fn max_sized_candidates_remain_supported() {
        let text = "中".repeat(MAX_SUGGESTION_TEXT_CHARS);
        let history = [text.clone()];
        let suggestions = query_suggestions("中", &history, &[], &[], &[], &[]);
        assert_eq!(suggestions[0].replacement, text);
    }

    #[test]
    fn oversized_candidates_are_rejected() {
        let text = "中".repeat(MAX_SUGGESTION_TEXT_CHARS + 1);
        let history = [text];
        let suggestions = query_suggestions("中", &history, &[], &[], &[], &[]);
        assert!(suggestions.is_empty());
    }

    #[test]
    fn revisit_suggestions_compose_empty_query_and_cap_results() {
        let recent = [text_candidate("D:\\a.mp4", "D:\\a.mp4")];
        let frequent = [
            text_candidate("D:\\b.mp4", "D:\\b.mp4"),
            text_candidate("D:\\c.mp4", "D:\\c.mp4"),
        ];
        let pinned = [text_candidate("报告", "报告 kind:document")];
        let suggestions = revisit_suggestions(Some("报告"), &recent, &frequent, &pinned);
        assert_eq!(suggestions.len(), 5);
        assert_eq!(suggestions[0].kind, QuerySuggestionKind::Continue);
        assert_eq!(suggestions[0].replacement, "报告");
        assert_eq!(suggestions[1].kind, QuerySuggestionKind::RecentFile);
        assert_eq!(suggestions[2].kind, QuerySuggestionKind::FrequentFile);
        assert_eq!(suggestions[4].kind, QuerySuggestionKind::SavedSearch);
        let recent_paths = (0..MAX_QUERY_SUGGESTIONS + 4)
            .map(|index| format!("D:\\{index}.mp4"))
            .collect::<Vec<_>>();
        let many_recent = recent_paths
            .iter()
            .map(|path| text_candidate("recent", path))
            .collect::<Vec<_>>();
        assert_eq!(
            revisit_suggestions(None, &many_recent, &[], &[]).len(),
            MAX_QUERY_SUGGESTIONS
        );
    }

    #[test]
    fn revisit_suggestions_ignore_blank_continue_query() {
        let suggestions = revisit_suggestions(Some("  "), &[], &[], &[]);
        assert!(suggestions.is_empty());
    }
}
