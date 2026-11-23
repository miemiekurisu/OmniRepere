//! Explicit multi-word query syntax, aligned with Everything and Listary.
//!
//! Everything (`https://voidtools.com/en-us/support/everything/search_syntax/`)
//! and Listary v7 (`https://help.listary.com/advanced-search-syntax`) both
//! define a bare space as **AND**. OR only exists as an explicit operator
//! (`|` in Everything; absent in Listary), and `-word` / `!word` excludes.
//!
//! Two behaviours are deliberate:
//!
//! * **No silent degradation.** A query that contains `|`, `-term`, `!term`
//!   or a quoted phrase is parsed; malformed syntax is a `QuerySyntax` error
//!   instead of quietly turning into an AND of the raw tokens.
//! * **Everything's precedence.** `a b | c` means `a AND (b OR c)`: OR binds
//!   tighter than the implicit AND, exactly as documented by voidtools.
//!
//! Everything's `< >` grouping is implemented, so precedence can be changed
//! explicitly: `a b|c` is `a AND (b OR c)` while `<a b>|c` is
//! `(a AND b) OR c`. A negated group (`!<a b>`) is rejected: "everything
//! except this subtree" needs a match-all wildcard the lexical contract does
//! not have, so it must fail loudly instead of quietly matching nothing.

use crate::backend::{LexicalError, LexicalResult, MAX_QUERY_LEN};

/// Hard ceiling on parsed syntax nodes (terms, phrases, operators). Keeps the
/// AST walk, the tantivy clause tree and the per-document evaluation strictly
/// bounded, per AGENTS.md section 1.
pub const MAX_QUERY_NODES: usize = 64;

/// Hard ceiling on nested `< >` groups. Grouping makes the recursive descent
/// depth user-controlled, so it is capped explicitly instead of trusting the
/// grammar shape. Eight levels is far past any real query and keeps the stack
/// use bounded, per AGENTS.md section 1.
pub const MAX_GROUP_DEPTH: usize = 8;

// Nesting note: the lexer only emits a single `Not` immediately before a
// term/phrase, and a negated group is a syntax error, so `Not` always wraps a
// leaf. Group nesting is the one user-controlled recursion, bounded by
// `MAX_GROUP_DEPTH`.

/// Parsed lexical query.
///
/// `Term` is one whitespace-delimited word, possibly containing separators
/// after tokenization (`IMG-2024` -> `img` + `2024`, matched contiguously).
/// `Phrase` keeps the raw quoted text and is tokenized by the backend so a
/// quoted CJK phrase stays a character-level phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryExpr {
    Term(String),
    Phrase(String),
    And {
        children: Vec<QueryExpr>,
        proximity: bool,
    },
    Or(Vec<QueryExpr>),
    Not(Box<QueryExpr>),
}

/// One parse result. `expr == None` means "use the legacy whole-query path":
/// that only happens for an operator-free query with `and_terms == false`,
/// which keeps the reference phrase semantics of older callers intact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedQuery {
    pub expr: Option<QueryExpr>,
    /// True when the user wrote an explicit operator (`|`, `-`, `!`) or a
    /// quoted phrase. Callers use this to disable fuzzy fallback: a typo
    /// fallback must never resurrect a term the user excluded.
    pub explicit: bool,
}

impl QueryExpr {
    /// Tokens that must be present in any hit. `Not` subtrees are skipped, so
    /// evidence labelling never blames an excluded word.
    pub fn positive_tokens(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.walk_positive(&mut out);
        out
    }

    fn walk_positive(&self, out: &mut Vec<String>) {
        match self {
            Self::Term(text) | Self::Phrase(text) => {
                out.extend(crate::memory_backend::tokenize(&ps_text::fold_str(text)));
            }
            Self::And { children, .. } | Self::Or(children) => {
                for child in children {
                    match child {
                        Self::Not(_) => {}
                        other => other.walk_positive(out),
                    }
                }
            }
            Self::Not(_) => {}
        }
    }

    /// Number of `Term`/`Phrase` leaves outside any `Not` subtree. Used by the
    /// engine to recognise a genuine multi-term conjunction (semantic lane
    /// discipline).
    pub fn positive_leaf_count(&self) -> usize {
        match self {
            Self::Term(_) | Self::Phrase(_) => 1,
            Self::And { children, .. } | Self::Or(children) => children
                .iter()
                .filter(|child| !matches!(child, Self::Not(_)))
                .map(Self::positive_leaf_count)
                .sum(),
            Self::Not(_) => 0,
        }
    }

    /// True when the tree contains any `Not` node.
    pub fn has_negation(&self) -> bool {
        match self {
            Self::Term(_) | Self::Phrase(_) => false,
            Self::Not(_) => true,
            Self::And { children, .. } | Self::Or(children) => {
                children.iter().any(Self::has_negation)
            }
        }
    }

    /// True when the tree contains an explicit `Or` node. Callers use this to
    /// keep the semantic lane's strict-conjunction discipline limited to real
    /// intersections: an explicit OR is allowed to widen.
    pub fn has_or(&self) -> bool {
        match self {
            Self::Term(_) | Self::Phrase(_) => false,
            Self::Not(child) => child.has_or(),
            Self::And { children, .. } | Self::Or(children) => {
                matches!(self, Self::Or(_)) || children.iter().any(Self::has_or)
            }
        }
    }

    /// True when the tree contains an `And` node with two or more positive
    /// branches. Such a query is an intersection even when one operand is an
    /// `Or` (`a b|c`), so the semantic lane may re-rank lexical rows but must
    /// never add a row that never proved the conjunction.
    pub fn has_conjunction(&self) -> bool {
        match self {
            Self::Term(_) | Self::Phrase(_) => false,
            Self::Not(child) => child.has_conjunction(),
            Self::And { children, .. } => {
                children
                    .iter()
                    .filter(|child| !matches!(child, Self::Not(_)))
                    .count()
                    > 1
                    || children.iter().any(Self::has_conjunction)
            }
            Self::Or(children) => children.iter().any(Self::has_conjunction),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Phrase(String),
    Or,
    Not,
    GroupStart,
    GroupEnd,
}

/// Parses `query` into an AST.
///
/// * `and_terms == false` + no explicit operator -> `expr: None` (legacy
///   whole-query phrase semantics, unchanged for older callers).
/// * `and_terms == true`  + no explicit operator -> implicit `And` of terms,
///   i.e. a **global** AND across all indexed fields.
pub fn parse_query(query: &str, and_terms: bool) -> LexicalResult<ParsedQuery> {
    if query.len() > MAX_QUERY_LEN {
        return Err(LexicalError::QueryTooLong(query.len()));
    }
    let tokens = lex(query)?;
    if tokens.is_empty() {
        return Ok(ParsedQuery {
            expr: None,
            explicit: false,
        });
    }
    let explicit = tokens.iter().any(|token| {
        matches!(
            token,
            Token::Or | Token::Not | Token::Phrase(_) | Token::GroupStart | Token::GroupEnd
        )
    });
    if !and_terms && !explicit {
        return Ok(ParsedQuery {
            expr: None,
            explicit: false,
        });
    }
    let mut position = 0usize;
    let expr = parse_and(&tokens, &mut position, 0)?;
    if position != tokens.len() {
        // Only a stray `>` can be left over: `parse_and` keeps consuming
        // terms, negations and `(`-style group starts until it cannot.
        return Err(LexicalError::QuerySyntax("unmatched '>' in query".into()));
    }
    validate_not_placement(&expr)?;
    if expr.positive_leaf_count() == 0 {
        // Everything would answer a bare `!foo` with "every document except
        // foo"; the lexical contract has no match-all wildcard, so accepting
        // it would silently return nothing. Fail loudly instead.
        return Err(LexicalError::QuerySyntax(
            "query needs at least one positive term".into(),
        ));
    }
    let nodes = node_count(&expr);
    if nodes > MAX_QUERY_NODES {
        return Err(LexicalError::QuerySyntax(format!(
            "query has {nodes} syntax nodes, exceeds MAX_QUERY_NODES {MAX_QUERY_NODES}"
        )));
    }
    Ok(ParsedQuery {
        expr: Some(expr),
        explicit,
    })
}

fn lex(input: &str) -> LexicalResult<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut index = 0usize;
    let mut term_start = true;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            // A space is an implicit AND separator, so a negation prefix is
            // legal again on the next token.
            term_start = true;
            index += 1;
            continue;
        }
        if ch == '|' {
            out.push(Token::Or);
            index += 1;
            term_start = true;
            continue;
        }
        // Everything's grouping operator. Handled at the head of the loop so a
        // `>` that closes a word (`<a b>`) is also split off: the word scan
        // below stops at `<` / `>` for that reason.
        if ch == '<' || ch == '>' {
            out.push(if ch == '<' {
                Token::GroupStart
            } else {
                Token::GroupEnd
            });
            index += 1;
            term_start = true;
            continue;
        }
        // Consume the whole negation prefix so `!!b` collapses to `b`
        // instead of turning the second `!` into part of the word. The loop
        // is bounded by the remaining character count and stops at the first
        // non-operator character.
        let mut negations = 0u32;
        while term_start && (chars[index] == '-' || chars[index] == '!') {
            let next = chars.get(index + 1).copied();
            match next {
                // `!<a b>` would mean "everything except (a AND b)", which the
                // lexical contract cannot express. Reject it instead of
                // compiling a subtree that silently matches nothing.
                Some(next_ch) if next_ch == '<' || next_ch == '>' => {
                    return Err(LexicalError::QuerySyntax(
                        "a negated group is not supported".into(),
                    ));
                }
                Some(next_ch) if !next_ch.is_whitespace() && next_ch != '|' => {
                    negations += 1;
                    index += 1;
                }
                // `a -b` is NOT; a bare `-` / `!` is a syntax error rather
                // than a term that matches nothing.
                _ => {
                    return Err(LexicalError::QuerySyntax(
                        "dangling negation operator at end of query".into(),
                    ));
                }
            }
        }
        let negated = negations % 2 == 1;
        // The negation branch above only advances when a following character
        // exists, so `index` is always in bounds here.
        let start_ch = chars[index];
        if start_ch == '"' {
            index += 1;
            let start = index;
            while index < chars.len() && chars[index] != '"' {
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            // Listary treats an unclosed quote as "the rest of the query".
            if index < chars.len() {
                index += 1;
            }
            if text.trim().is_empty() {
                return Err(LexicalError::QuerySyntax("empty quoted phrase".into()));
            }
            if negated {
                out.push(Token::Not);
            }
            out.push(Token::Phrase(text));
            term_start = false;
            continue;
        }
        let start = index;
        while index < chars.len() {
            let ch = chars[index];
            if ch.is_whitespace() || ch == '|' || ch == '"' || ch == '<' || ch == '>' {
                break;
            }
            index += 1;
        }
        let word: String = chars[start..index].iter().collect();
        if negated {
            out.push(Token::Not);
        }
        out.push(Token::Word(word));
        term_start = false;
    }
    Ok(out)
}

/// `and_expr := or_expr (or_expr)*` — a bare space is an implicit AND, and OR
/// binds tighter, so `a b | c` parses as `a AND (b OR c)` exactly like
/// Everything's documented precedence.
fn parse_and(tokens: &[Token], position: &mut usize, depth: usize) -> LexicalResult<QueryExpr> {
    let mut items = vec![parse_or(tokens, position, depth)?];
    while matches!(
        tokens.get(*position),
        Some(Token::Word(_)) | Some(Token::Phrase(_)) | Some(Token::Not) | Some(Token::GroupStart)
    ) {
        items.push(parse_or(tokens, position, depth)?);
    }
    if items.len() == 1 {
        Ok(items.pop().expect("one item"))
    } else {
        // Proximity is only meaningful when every operand is a plain term:
        // it adds the contiguous-phrase boost without changing the match set.
        let proximity = items.iter().all(|item| matches!(item, QueryExpr::Term(_)));
        Ok(QueryExpr::And {
            children: items,
            proximity,
        })
    }
}

/// `or_expr := unary ('|' unary)*`
fn parse_or(tokens: &[Token], position: &mut usize, depth: usize) -> LexicalResult<QueryExpr> {
    let mut items = vec![parse_unary(tokens, position, depth)?];
    while matches!(tokens.get(*position), Some(Token::Or)) {
        *position += 1;
        items.push(parse_unary(tokens, position, depth)?);
    }
    if items.len() == 1 {
        Ok(items.pop().expect("one item"))
    } else {
        Ok(QueryExpr::Or(items))
    }
}

/// `unary := NOT unary | WORD | PHRASE`
fn parse_unary(tokens: &[Token], position: &mut usize, depth: usize) -> LexicalResult<QueryExpr> {
    match tokens.get(*position) {
        Some(Token::Not) => {
            *position += 1;
            let child = parse_unary(tokens, position, depth)?;
            // `!!a` is just `a`; collapsing here keeps `Not` always wrapping a
            // leaf, so both backends can compile negation without a
            // "match-all minus subtree" special case.
            let child = match child {
                QueryExpr::Not(inner) => *inner,
                other => other,
            };
            Ok(QueryExpr::Not(Box::new(child)))
        }
        Some(Token::GroupStart) => {
            if depth >= MAX_GROUP_DEPTH {
                return Err(LexicalError::QuerySyntax(format!(
                    "group nesting exceeds MAX_GROUP_DEPTH {MAX_GROUP_DEPTH}"
                )));
            }
            *position += 1;
            let inner = parse_and(tokens, position, depth + 1)?;
            match tokens.get(*position) {
                Some(Token::GroupEnd) => {
                    *position += 1;
                    Ok(inner)
                }
                _ => Err(LexicalError::QuerySyntax("unmatched '<' in query".into())),
            }
        }
        Some(Token::Word(word)) => {
            *position += 1;
            Ok(QueryExpr::Term(word.clone()))
        }
        Some(Token::Phrase(text)) => {
            *position += 1;
            Ok(QueryExpr::Phrase(text.clone()))
        }
        Some(Token::GroupEnd) => Err(LexicalError::QuerySyntax("unmatched '>' in query".into())),
        Some(Token::Or) | None => Err(LexicalError::QuerySyntax(
            "missing operand next to an OR operator".into(),
        )),
    }
}

/// Rejects `a | -b`: a negative set cannot be an OR operand without grouping
/// (Everything's `< >`), and quietly dropping the negation would resurrect the
/// excluded term. Negation is a conjunct only.
fn validate_not_placement(expr: &QueryExpr) -> LexicalResult<()> {
    match expr {
        QueryExpr::Term(_) | QueryExpr::Phrase(_) | QueryExpr::Not(_) => Ok(()),
        QueryExpr::And { children, .. } => {
            for child in children {
                match child {
                    QueryExpr::Not(inner) => validate_not_placement(inner)?,
                    other => validate_not_placement(other)?,
                }
            }
            Ok(())
        }
        QueryExpr::Or(children) => {
            for child in children {
                if matches!(child, QueryExpr::Not(_)) {
                    return Err(LexicalError::QuerySyntax(
                        "a negated term cannot be an OR operand".into(),
                    ));
                }
                validate_not_placement(child)?;
            }
            Ok(())
        }
    }
}

fn node_count(expr: &QueryExpr) -> usize {
    match expr {
        QueryExpr::Term(_) | QueryExpr::Phrase(_) => 1,
        QueryExpr::Not(child) => 1 + node_count(child),
        QueryExpr::And { children, .. } | QueryExpr::Or(children) => {
            1 + children.iter().map(node_count).sum::<usize>()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(query: &str, and_terms: bool) -> ParsedQuery {
        parse_query(query, and_terms).expect("query must parse")
    }

    fn term(text: &str) -> QueryExpr {
        QueryExpr::Term(text.to_string())
    }

    fn syntax_error(query: &str, and_terms: bool) -> String {
        match parse_query(query, and_terms) {
            Err(LexicalError::QuerySyntax(message)) => message,
            other => panic!("expected QuerySyntax for {query:?}, got {other:?}"),
        }
    }

    #[test]
    fn blank_query_has_no_expression() {
        for query in ["", " ", " \t\n ", "\u{3000}"] {
            let out = parsed(query, true);
            assert_eq!(out.expr, None, "{query:?}");
            assert!(!out.explicit, "{query:?}");
        }
    }

    #[test]
    fn single_word_is_a_term_only_when_and_terms_is_on() {
        assert_eq!(parsed("annual", true).expr, Some(term("annual")));
        assert_eq!(parsed("annual", false).expr, None);
    }

    #[test]
    fn a_space_is_an_and_with_proximity() {
        assert_eq!(
            parsed("annual report", true).expr,
            Some(QueryExpr::And {
                children: vec![term("annual"), term("report")],
                proximity: true,
            })
        );
    }

    #[test]
    fn multi_word_without_and_terms_keeps_the_legacy_path() {
        let out = parsed("annual report", false);
        assert_eq!(out.expr, None);
        assert!(!out.explicit);
    }

    #[test]
    fn or_is_explicit_and_binds_tighter_than_the_implicit_and() {
        assert_eq!(
            parsed("a|b", true).expr,
            Some(QueryExpr::Or(vec![term("a"), term("b")]))
        );
        assert_eq!(
            parsed("a | b", true).expr,
            Some(QueryExpr::Or(vec![term("a"), term("b")]))
        );
        // Everything: `a b | c` == `a AND (b OR c)`.
        assert_eq!(
            parsed("a b | c", true).expr,
            Some(QueryExpr::And {
                children: vec![term("a"), QueryExpr::Or(vec![term("b"), term("c")])],
                proximity: false,
            })
        );
    }

    #[test]
    fn explicit_syntax_parses_even_without_and_terms() {
        let out = parsed("a|b", false);
        assert!(out.explicit);
        assert_eq!(out.expr, Some(QueryExpr::Or(vec![term("a"), term("b")])));
    }

    #[test]
    fn negation_binds_to_one_term() {
        assert_eq!(
            parsed("a -b", true).expr,
            Some(QueryExpr::And {
                children: vec![term("a"), QueryExpr::Not(Box::new(term("b")))],
                proximity: false,
            })
        );
        assert_eq!(
            parsed("!a b", true).expr,
            Some(QueryExpr::And {
                children: vec![QueryExpr::Not(Box::new(term("a"))), term("b")],
                proximity: false,
            })
        );
        assert_eq!(
            parsed("a -\"b c\"", true).expr,
            Some(QueryExpr::And {
                children: vec![
                    term("a"),
                    QueryExpr::Not(Box::new(QueryExpr::Phrase("b c".into()))),
                ],
                proximity: false,
            })
        );
    }

    #[test]
    fn a_hyphen_inside_a_word_is_not_negation() {
        assert_eq!(parsed("IMG-2024", true).expr, Some(term("IMG-2024")));
        assert_eq!(parsed("a-", true).expr, Some(term("a-")));
    }

    #[test]
    fn quoted_phrase_keeps_operators_literal() {
        let out = parsed("\"a|b-c\"", true);
        assert!(out.explicit);
        assert_eq!(out.expr, Some(QueryExpr::Phrase("a|b-c".into())));
    }

    #[test]
    fn unclosed_quote_runs_to_the_end_of_the_query() {
        assert_eq!(
            parsed("\"annual report", true).expr,
            Some(QueryExpr::Phrase("annual report".into()))
        );
    }

    #[test]
    fn empty_quoted_phrase_is_rejected() {
        assert!(syntax_error("a \"\"", true).contains("empty quoted phrase"));
    }

    #[test]
    fn malformed_syntax_is_an_error_not_a_silent_and() {
        for query in ["a -", "a !", "- ", "|a", "a|", "a | -b", "a -|b"] {
            assert!(!syntax_error(query, true).is_empty(), "{query:?}");
        }
    }

    #[test]
    fn negation_only_query_is_rejected() {
        assert!(syntax_error("-annual", true).contains("positive term"));
        assert!(syntax_error("!annual", true).contains("positive term"));
    }

    #[test]
    fn double_negation_collapses_to_the_positive_leaf() {
        // `a b` keeps the proximity ladder, so the collapsed tree is exactly
        // the plain two-term conjunction.
        assert_eq!(parsed("a !!b", true).expr, parsed("a b", true).expr);
        assert!(
            !parsed("a !!b", true)
                .expr
                .expect("expression")
                .has_negation()
        );
    }

    #[test]
    fn has_or_reports_explicit_alternation() {
        assert!(parsed("a|b", true).expr.expect("expr").has_or());
        assert!(parsed("a b|c", true).expr.expect("expr").has_or());
        assert!(!parsed("a b", true).expr.expect("expr").has_or());
        assert!(!parsed("a -b", true).expr.expect("expr").has_or());
    }

    #[test]
    fn has_conjunction_reports_every_intersection() {
        assert!(parsed("a b", true).expr.expect("expr").has_conjunction());
        assert!(
            parsed("季度 报告", true)
                .expr
                .expect("expr")
                .has_conjunction()
        );
        assert!(
            parsed("a b|c", true).expr.expect("expr").has_conjunction(),
            "the outer AND still binds"
        );
        assert!(
            parsed("a|b c", true).expr.expect("expr").has_conjunction(),
            "the trailing AND still binds"
        );
        assert!(
            !parsed("a -b", true).expr.expect("expr").has_conjunction(),
            "one positive branch is not a conjunction"
        );
        assert!(!parsed("a|b", true).expr.expect("expr").has_conjunction());
        assert!(!parsed("a", true).expr.expect("expr").has_conjunction());
        assert!(
            !parsed("\"a b\"", true)
                .expr
                .expect("expr")
                .has_conjunction()
        );
    }

    #[test]
    fn node_budget_bounds_the_ast() {
        // 1 And node + 63 leaves == MAX_QUERY_NODES; one more leaf is refused.
        assert!(parse_query(&["a"; 63].join(" "), true).is_ok());
        assert!(matches!(
            parse_query(&["a"; 64].join(" "), true),
            Err(LexicalError::QuerySyntax(_))
        ));
    }

    #[test]
    fn query_length_limit_is_the_shared_constant() {
        assert!(parse_query(&"a".repeat(MAX_QUERY_LEN), true).is_ok());
        assert!(matches!(
            parse_query(&"a".repeat(MAX_QUERY_LEN + 1), true),
            Err(LexicalError::QueryTooLong(length)) if length == MAX_QUERY_LEN + 1
        ));
    }

    #[test]
    fn positive_helpers_ignore_negated_subtrees() {
        let expr = parsed("annual -budget", true).expr.expect("expression");
        assert_eq!(expr.positive_tokens(), vec!["annual".to_string()]);
        assert_eq!(expr.positive_leaf_count(), 1);
        assert!(expr.has_negation());

        let expr = parsed("季度 报告", true).expr.expect("expression");
        assert_eq!(
            expr.positive_tokens(),
            vec![
                "季".to_string(),
                "度".to_string(),
                "报".to_string(),
                "告".to_string()
            ]
        );
        assert_eq!(expr.positive_leaf_count(), 2);
        assert!(!expr.has_negation());
    }

    #[test]
    fn positive_helper_walks_or_children() {
        let expr = parsed("alpha|beta", true).expr.expect("expression");
        assert_eq!(
            expr.positive_tokens(),
            vec!["alpha".to_string(), "beta".to_string()]
        );
        assert_eq!(expr.positive_leaf_count(), 2);
        assert!(!expr.has_negation());
    }

    #[test]
    fn grouping_overrides_or_precedence() {
        // Everything: `a b|c` == `a AND (b OR c)`, `<a b>|c` == `(a AND b) OR c`.
        assert_eq!(
            parsed("alpha beta|gamma", true).expr,
            Some(QueryExpr::And {
                children: vec![
                    term("alpha"),
                    QueryExpr::Or(vec![term("beta"), term("gamma")]),
                ],
                proximity: false,
            })
        );
        assert_eq!(
            parsed("<alpha beta>|gamma", true).expr,
            Some(QueryExpr::Or(vec![
                QueryExpr::And {
                    children: vec![term("alpha"), term("beta")],
                    proximity: true,
                },
                term("gamma"),
            ]))
        );
    }

    #[test]
    fn group_binds_tightly_and_splits_adjacent_tokens() {
        assert_eq!(
            parsed("alpha <beta|gamma>", true).expr,
            Some(QueryExpr::And {
                children: vec![
                    term("alpha"),
                    QueryExpr::Or(vec![term("beta"), term("gamma")]),
                ],
                proximity: false,
            })
        );
        // No space before `>`: the word scan still splits the closer off.
        assert_eq!(
            parsed("<alpha beta>", true).expr,
            Some(QueryExpr::And {
                children: vec![term("alpha"), term("beta")],
                proximity: true,
            })
        );
        assert!(parsed("<alpha>", true).explicit);
    }

    #[test]
    fn malformed_groups_are_syntax_errors_not_silent_ands() {
        for query in [
            "<alpha beta",
            "alpha beta>",
            "<>",
            "<alpha | >",
            "alpha>beta",
        ] {
            assert!(
                matches!(parse_query(query, true), Err(LexicalError::QuerySyntax(_))),
                "{query:?} must be rejected"
            );
        }
    }

    #[test]
    fn negated_groups_are_rejected_explicitly() {
        assert_eq!(
            syntax_error("!<alpha beta>", true),
            "a negated group is not supported"
        );
        assert_eq!(
            syntax_error("-<alpha beta>", true),
            "a negated group is not supported"
        );
        assert_eq!(
            syntax_error("->alpha", true),
            "a negated group is not supported"
        );
    }

    #[test]
    fn group_depth_is_bounded() {
        let ok = format!(
            "{}alpha{}",
            "<".repeat(MAX_GROUP_DEPTH),
            ">".repeat(MAX_GROUP_DEPTH)
        );
        assert!(parse_query(&ok, true).is_ok());
        let too_deep = format!(
            "{}alpha{}",
            "<".repeat(MAX_GROUP_DEPTH + 1),
            ">".repeat(MAX_GROUP_DEPTH + 1)
        );
        assert!(matches!(
            parse_query(&too_deep, true),
            Err(LexicalError::QuerySyntax(_))
        ));
    }
}
