//! Second reading of an lcov trace: separate a genuine missing test from the
//! regions LLVM emits for control-flow code that *did* run.
//!
//! Measured on this toolchain (rustc 1.98.1, LLVM 22.1.8, stable channel):
//!
//! * stable rustc emits no branch regions at all. `crates/ps-business`
//!   reports zero `BRDA` records in lcov and zero branch entries in the JSON
//!   report, so a line-only gate cannot tell "never executed" apart from
//!   "executed, but the untaken side of a decision owns this region".
//! * `--skip-branches` changes nothing: the uncovered line count is identical
//!   with and without the flag, so the artefact is not a branch region.
//! * the terminator artefact is real. `crates/ps-business/src/lib.rs` line 488
//!   is literally `)?;`; its only region starts on the `?` with count 0 while
//!   lines 487 and 489 both carry count 5.
//!
//! A zero-count line only leaves [`GapKind::Real`] when the trace itself proves
//! the surrounding flow ran, which needs all of:
//!
//! 1. [`flow_arounds`]: the nearest `DA` records on both sides were executed,
//!    sit within [`MAX_GAP_EVIDENCE_LINES`] lines, and bracket this line;
//! 2. [`owning_fn_hits`]: the enclosing `FN` record reported an entry count;
//! 3. the masked source text of the line is either pure control-flow
//!    punctuation ([`is_terminator_code`]) or the head of a decision
//!    ([`is_decision_code`]).
//!
//! Everything else stays `Real` and has to be covered by a test. Nothing here
//! rewrites the AGENTS 5.1 gate: this is a parallel, machine-recomputable
//! reading of the same trace, with no hand-maintained line whitelist.

use crate::coverage::{self, FileCov};

/// What an uncovered line actually is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapKind {
    /// Genuinely never executed: needs a test.
    Real,
    /// `?`, `}`, `)` and friends: the region exists only to hold a
    /// control-flow edge, and the flow around it provably ran.
    Terminator,
    /// Head of an `if`/`else`/`match`/loop whose untaken side was never
    /// walked, in code that provably ran.
    Decision,
}

/// Widest line window still accepted as flow evidence.
const MAX_GAP_EVIDENCE_LINES: u32 = 8;
/// Most `Real` gaps itemised for one file, so one large file cannot flood
/// stdout. It never changes a count, only the listing.
pub const MAX_CLASS_LISTED_PER_FILE: usize = 96;
/// Most files one classification run itemises. Every match is still counted.
pub const MAX_CLASS_DUMP_FILES: usize = 40;
/// Most bytes of one source line quoted in the report.
const MAX_GAP_SOURCE_BYTES: usize = 200;
/// Keywords that open a control-flow decision.
const DECISION_KEYWORDS: [&str; 6] = ["if", "else", "match", "for", "while", "loop"];

/// How many lines of each kind a set of files contributed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClassSummary {
    /// Files whose detail was printed, bounded by the caller's file limit.
    pub files: usize,
    pub real: u64,
    pub terminator: u64,
    pub decision: u64,
}

impl ClassSummary {
    /// Zero-count lines that are artefacts of the trace format rather than
    /// missing tests.
    #[must_use]
    pub fn artefacts(self) -> u64 {
        self.terminator.saturating_add(self.decision)
    }

    /// Every zero-count line that was classified.
    #[must_use]
    pub fn total(self) -> u64 {
        self.real.saturating_add(self.artefacts())
    }
}

/// Hits of the `FN` record that owns `line`, or `None` when the trace carries
/// no located function above that line. `fns` is ascending by start line;
/// start line 0 means "no location" and can never own a line.
#[must_use]
pub fn owning_fn_hits(fns: &[(u32, u64)], line: u32) -> Option<u64> {
    let mut owner = None;
    for (start, hits) in fns {
        if *start == 0 {
            continue;
        }
        if *start > line {
            break;
        }
        owner = Some(*hits);
    }
    owner
}

/// True when the trace itself proves flow passed this line: the nearest
/// distinct `DA` records on both sides were executed, sit within
/// [`MAX_GAP_EVIDENCE_LINES`] lines, and bracket `records[index]`. A
/// zero-count neighbour breaks the chain, and so does a record in between that
/// shares this line number without proving anything.
#[must_use]
pub fn flow_arounds(records: &[(u32, u64)], index: usize) -> bool {
    if index >= records.len() {
        return false;
    }
    let (line, _) = records[index];
    let prior = records[..index]
        .iter()
        .rev()
        .find(|(other, _)| *other < line)
        .copied();
    let tail = index.checked_add(1).unwrap_or(records.len());
    let after = records[tail.min(records.len())..]
        .iter()
        .find(|(other, _)| *other > line)
        .copied();
    let (Some((before, prior_hits)), Some((later, later_hits))) = (prior, after) else {
        return false;
    };
    prior_hits > 0
        && later_hits > 0
        && line.saturating_sub(before) <= MAX_GAP_EVIDENCE_LINES
        && later.saturating_sub(line) <= MAX_GAP_EVIDENCE_LINES
}

/// True when the line holds nothing but control-flow punctuation: `?`, `}`,
/// `)`, `]`, `,`, `;`, optionally around opening brackets and whitespace. Any
/// identifier character disqualifies it, so `Ok(())` and `x?` stay real gaps.
#[must_use]
pub fn is_terminator_code(code: &str) -> bool {
    let mut saw_edge = false;
    for c in code.chars() {
        match c {
            '{' | '(' | '[' => {}
            other if other.is_whitespace() => {}
            '?' | '}' | ')' | ']' | ',' | ';' => saw_edge = true,
            _ => return false,
        }
    }
    saw_edge
}

/// True when the line heads a control-flow decision: a `match` arm arrow, or a
/// decision keyword at the start of the trimmed code. Comments and strings are
/// masked away before this runs, so an arrow can only be a real arm, and a
/// keyword only counts as a whole word (`iffy`, `elsewhere`, `matcher` are
/// ordinary identifiers).
#[must_use]
pub fn is_decision_code(code: &str) -> bool {
    if code.contains("=>") {
        return true;
    }
    let head = code
        .trim_start()
        .trim_start_matches(['}', ')', '(', ' ', ';']);
    if head.is_empty() {
        return false;
    }
    for keyword in DECISION_KEYWORDS {
        if let Some(rest) = head.strip_prefix(keyword) {
            return !rest.chars().next().is_some_and(coverage::is_ident_char);
        }
    }
    false
}

/// Classify one zero-count line from its masked source text and the evidence
/// the trace offers. Without evidence nothing leaves [`GapKind::Real`].
#[must_use]
pub fn gap_kind(code: &str, fns: &[(u32, u64)], line: u32, flow: bool) -> GapKind {
    if !flow || owning_fn_hits(fns, line).is_none_or(|hits| hits == 0) {
        return GapKind::Real;
    }
    if is_terminator_code(code) {
        return GapKind::Terminator;
    }
    if is_decision_code(code) {
        return GapKind::Decision;
    }
    GapKind::Real
}

/// One classified uncovered line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gap {
    pub line: u32,
    pub kind: GapKind,
}

/// Classify every zero-count record of one file. Nothing is dropped here: a
/// later render step truncates the listing, never the tally.
#[must_use]
pub fn classify_file(source: &str, file: &FileCov) -> Vec<Gap> {
    let masked = coverage::mask_non_code(source);
    let lines: Vec<&str> = masked.lines().collect();
    let mut out: Vec<Gap> = Vec::new();
    for (index, (line, hits)) in file.lines.iter().enumerate() {
        if *hits > 0 {
            continue;
        }
        let code = usize::try_from(line.saturating_sub(1))
            .ok()
            .and_then(|offset| lines.get(offset))
            .copied()
            .unwrap_or("");
        out.push(Gap {
            line: *line,
            kind: gap_kind(code, &file.fns, *line, flow_arounds(&file.lines, index)),
        });
    }
    out
}

/// Summarise one file's gaps. `files` is one, or zero for an empty slice.
#[must_use]
pub fn tally(gaps: &[Gap]) -> ClassSummary {
    let mut summary = ClassSummary::default();
    for gap in gaps {
        summary.files = 1;
        match gap.kind {
            GapKind::Real => summary.real = summary.real.saturating_add(1),
            GapKind::Terminator => summary.terminator = summary.terminator.saturating_add(1),
            GapKind::Decision => summary.decision = summary.decision.saturating_add(1),
        }
    }
    summary
}

/// Shorten a quoted source line without splitting a multi-byte character.
fn clip(line: &str) -> &str {
    if line.len() <= MAX_GAP_SOURCE_BYTES {
        return line;
    }
    match line.char_indices().nth(MAX_GAP_SOURCE_BYTES) {
        Some((offset, _)) => &line[..offset],
        None => line,
    }
}

/// Classify the production files whose workspace-relative path contains
/// `filter`, case-insensitively.
///
/// Returns the report text, how many files matched, and the tally over *every*
/// matched file: `limit_files` only bounds the itemised detail, never a count,
/// so the numbers cannot drift with a display choice. A file whose source
/// cannot be read keeps all of its zero lines as `Real`, because there is no
/// evidence to do otherwise.
pub fn render_classified(
    files: &[FileCov],
    filter: &str,
    read: &dyn Fn(&str) -> Option<String>,
    limit_files: usize,
) -> (String, usize, ClassSummary) {
    let needle = filter.to_lowercase();
    let mut out = String::new();
    let mut summary = ClassSummary::default();
    let mut matched = 0_usize;
    let mut printed = 0_usize;
    for file in files {
        if file.missed() == 0 {
            continue;
        }
        let relative = coverage::workspace_relative(&file.path);
        if !relative.to_lowercase().contains(&needle) {
            continue;
        }
        matched = matched.saturating_add(1);
        let itemise = printed < limit_files;
        let Some(source) = read(&file.path) else {
            let missed = file.missed();
            summary.real = summary.real.saturating_add(missed);
            if itemise {
                printed = printed.saturating_add(1);
                out.push_str(&format!(
                    "### {relative}  source unreadable: {missed} zero lines kept as real\n"
                ));
            }
            continue;
        };
        let gaps = classify_file(&source, file);
        let one = tally(&gaps);
        summary.real = summary.real.saturating_add(one.real);
        summary.terminator = summary.terminator.saturating_add(one.terminator);
        summary.decision = summary.decision.saturating_add(one.decision);
        if !itemise {
            continue;
        }
        printed = printed.saturating_add(1);
        out.push_str(&format!(
            "### {relative}  zero={} real={} terminator={} decision={}\n",
            file.missed(),
            one.real,
            one.terminator,
            one.decision
        ));
        let lines: Vec<&str> = source.lines().collect();
        let mut listed = 0_usize;
        for gap in gaps.iter().filter(|gap| gap.kind == GapKind::Real) {
            if listed >= MAX_CLASS_LISTED_PER_FILE {
                out.push_str(&format!(
                    "        ... real gaps truncated at {MAX_CLASS_LISTED_PER_FILE}\n"
                ));
                break;
            }
            listed = listed.saturating_add(1);
            let body = usize::try_from(gap.line.saturating_sub(1))
                .ok()
                .and_then(|offset| lines.get(offset))
                .copied()
                .map_or("<past end of file>", str::trim);
            out.push_str(&format!("{:>6}  {}\n", gap.line, clip(body)));
        }
    }
    summary.files = printed;
    (out, matched, summary)
}

#[cfg(test)]
mod tests {
    use super::{
        ClassSummary, Gap, GapKind, MAX_CLASS_LISTED_PER_FILE, classify_file, clip, flow_arounds,
        gap_kind, is_decision_code, is_terminator_code, owning_fn_hits, render_classified, tally,
    };
    use crate::coverage::FileCov;

    const SHAPED_LINES: [&str; 10] = [
        "fn a() -> Result<(), Error> {",
        "    let x = foo();",
        "    if b {",
        "        c();",
        "    }",
        "    let y = bar(",
        "        x,",
        "    )?;",
        "    Ok(())",
        "}",
    ];

    fn shaped() -> String {
        SHAPED_LINES.join("\n") + "\n"
    }

    fn cov(path: &str, lines: Vec<(u32, u64)>, fns: Vec<(u32, u64)>) -> FileCov {
        FileCov::from_records(path.to_string(), lines, fns)
    }

    fn reads(source: String) -> impl Fn(&str) -> Option<String> {
        move |_path| Some(source.clone())
    }

    fn unread(_path: &str) -> Option<String> {
        None
    }

    #[test]
    fn classify_file_uses_flow_evidence_for_decision_and_terminator() {
        let file = cov(
            "crates/ps-demo/src/lib.rs",
            vec![(2, 5), (3, 0), (6, 5), (7, 5), (8, 0), (9, 5)],
            vec![(1, 9)],
        );
        let gaps = classify_file(&shaped(), &file);
        assert_eq!(
            gaps,
            vec![
                Gap {
                    line: 3,
                    kind: GapKind::Decision
                },
                Gap {
                    line: 8,
                    kind: GapKind::Terminator
                },
            ]
        );
    }

    #[test]
    fn classify_file_without_function_records_keeps_everything_real() {
        let file = cov(
            "crates/ps-demo/src/lib.rs",
            vec![(2, 5), (3, 0), (6, 5), (7, 5), (8, 0), (9, 5)],
            vec![],
        );
        let gaps = classify_file(&shaped(), &file);
        assert_eq!(gaps.len(), 2);
        assert!(
            gaps.iter().all(|gap| gap.kind == GapKind::Real),
            "an unowned line has no proof it ran"
        );
    }

    #[test]
    fn classify_file_reports_one_entry_per_zero_record() {
        let source = [
            "fn a() {",
            "    let x = 1;",
            "    let y = 2;",
            "    let z = 3;",
            "}",
        ]
        .join("\n");
        let file = cov(
            "crates/ps-demo/src/lib.rs",
            vec![(2, 5), (3, 0), (4, 5)],
            vec![(1, 3)],
        );
        assert_eq!(
            classify_file(&source, &file),
            vec![Gap {
                line: 3,
                kind: GapKind::Real
            }]
        );
        let covered = cov("crates/ps-demo/src/lib.rs", vec![(2, 5)], vec![(1, 3)]);
        assert!(classify_file(&source, &covered).is_empty());
    }

    #[test]
    fn owning_function_is_the_last_record_at_or_above_the_line() {
        assert_eq!(owning_fn_hits(&[], 3), None);
        assert_eq!(owning_fn_hits(&[(5, 9)], 3), None);
        assert_eq!(owning_fn_hits(&[(1, 2)], 1), Some(2));
        let fns = [(1, 2), (4, 0), (6, 7)];
        assert_eq!(owning_fn_hits(&fns, 3), Some(2));
        assert_eq!(owning_fn_hits(&fns, 5), Some(0));
        assert_eq!(owning_fn_hits(&fns, 6), Some(7));
        assert_eq!(owning_fn_hits(&fns, u32::MAX), Some(7));
        assert_eq!(
            owning_fn_hits(&[(0, 9), (4, 3)], 5),
            Some(3),
            "an unlocated function owns nothing"
        );
    }

    #[test]
    fn flow_evidence_needs_executed_neighbours_that_bracket_the_line() {
        let records = [(1, 4), (2, 0), (3, 9)];
        assert!(flow_arounds(&records, 1));
        assert!(!flow_arounds(&records, 0), "no prior record");
        assert!(!flow_arounds(&records, 2), "no later record");
        assert!(!flow_arounds(&records, 9), "index past the records");
        assert!(!flow_arounds(&[], 0), "no records at all");
        assert!(
            !flow_arounds(&[(1, 0), (2, 0), (3, 9)], 1),
            "prior never ran"
        );
        assert!(
            !flow_arounds(&[(1, 4), (2, 0), (3, 0)], 1),
            "later never ran"
        );
    }

    #[test]
    fn flow_evidence_window_is_eight_lines() {
        assert!(flow_arounds(&[(1, 4), (9, 0), (10, 9)], 1));
        assert!(!flow_arounds(&[(1, 4), (10, 0), (11, 9)], 1));
        assert!(flow_arounds(&[(6, 4), (7, 0), (15, 9)], 1));
        assert!(!flow_arounds(&[(6, 4), (7, 0), (16, 9)], 1));
    }

    #[test]
    fn a_record_sharing_the_line_is_not_evidence() {
        assert!(!flow_arounds(&[(2, 4), (2, 0), (3, 9)], 1));
    }

    #[test]
    fn terminator_code_is_punctuation_only() {
        for code in [")?;", "  })  ", "},", "    ]"] {
            assert!(is_terminator_code(code), "{code} is a terminator");
        }
        for code in ["", "   ", "x?", "Ok(())", "{"] {
            assert!(!is_terminator_code(code), "{code} is not a terminator");
        }
    }

    #[test]
    fn decision_code_needs_a_whole_keyword_or_an_arm_arrow() {
        for code in [
            "if x {",
            "} else {",
            "} else if y {",
            "match x {",
            "for a in b {",
            "while c {",
            "while let Some(d) = e {",
            "loop {",
            "_ => {",
            "Some(1) => 2,",
        ] {
            assert!(is_decision_code(code), "{code} heads a decision");
        }
        for code in [
            "iffy thing",
            "elsewhere(x)",
            "matcher()",
            "format_it()",
            "loopy {",
            "let x = 1;",
            "",
            "   ",
            "  );",
        ] {
            assert!(!is_decision_code(code), "{code} is ordinary code");
        }
    }

    #[test]
    fn without_evidence_nothing_leaves_real() {
        for fns in [&[(1, 9)][..], &[][..], &[(1, 0)][..]] {
            assert_eq!(gap_kind(")?;", fns, 5, false), GapKind::Real);
        }
        assert_eq!(gap_kind(")?;", &[], 5, true), GapKind::Real);
        assert_eq!(gap_kind(")?;", &[(1, 0)], 5, true), GapKind::Real);
    }

    #[test]
    fn with_evidence_punctuation_and_heads_are_artefacts() {
        let fns = [(1, 9)];
        assert_eq!(gap_kind(")?;", &fns, 5, true), GapKind::Terminator);
        assert_eq!(gap_kind("})", &fns, 5, true), GapKind::Terminator);
        assert_eq!(gap_kind("} else {", &fns, 5, true), GapKind::Decision);
        assert_eq!(gap_kind("_ => {", &fns, 5, true), GapKind::Decision);
        assert_eq!(gap_kind("let y = 1;", &fns, 5, true), GapKind::Real);
        assert_eq!(gap_kind("    ", &fns, 5, true), GapKind::Real);
    }

    #[test]
    fn tally_counts_each_kind_and_default_is_empty() {
        let gaps = [
            Gap {
                line: 1,
                kind: GapKind::Real,
            },
            Gap {
                line: 2,
                kind: GapKind::Terminator,
            },
            Gap {
                line: 3,
                kind: GapKind::Terminator,
            },
            Gap {
                line: 4,
                kind: GapKind::Decision,
            },
        ];
        let summary = tally(&gaps);
        assert_eq!(
            summary,
            ClassSummary {
                files: 1,
                real: 1,
                terminator: 2,
                decision: 1,
            }
        );
        assert_eq!(summary.artefacts(), 3);
        assert_eq!(summary.total(), 4);
        assert_eq!(ClassSummary::default().total(), 0);
        assert_eq!(tally(&[]), ClassSummary::default());
    }

    #[test]
    fn artefacts_are_tallied_but_never_itemised() {
        let file = cov(
            "crates/ps-demo/src/lib.rs",
            vec![(2, 5), (3, 0), (6, 5), (7, 5), (8, 0), (9, 5)],
            vec![(1, 9)],
        );
        let (text, matched, summary) = render_classified(&[file], "ps-demo", &reads(shaped()), 1);
        assert_eq!(matched, 1);
        assert_eq!(summary.files, 1);
        assert_eq!(
            (summary.real, summary.terminator, summary.decision),
            (0, 1, 1)
        );
        assert_eq!(summary.total(), 2);
        assert!(text.contains("zero=2 real=0 terminator=1 decision=1"));
        assert!(
            !text.contains(")?;"),
            "artefacts are not listed line by line"
        );
    }

    #[test]
    fn filter_is_case_insensitive_and_the_file_limit_bounds_only_detail() {
        let lines = vec![(1, 9), (2, 0), (3, 5)];
        let first = cov("crates/ps-b/src/a.rs", lines.clone(), vec![(1, 9)]);
        let second = cov("crates/ps-b/src/b.rs", lines, vec![(1, 9)]);
        let files = [first, second];
        let (text, matched, summary) = render_classified(&files, "PS-B", &reads(shaped()), 1);
        assert_eq!(matched, 2, "the filter must ignore case");
        assert_eq!(summary.files, 1, "only one file is itemised");
        assert_eq!(summary.real, 2, "the limit never changes a count");
        assert_eq!(text.matches("### ").count(), 1);
        let (text, matched, summary) = render_classified(&files, "ps-b", &reads(shaped()), 0);
        assert_eq!(matched, 2);
        assert!(text.is_empty(), "a zero limit itemises nothing");
        assert_eq!(summary.real, 2, "counting still happened");
        assert_eq!(summary.files, 0);
        let (text, matched, summary) = render_classified(&files, "nope", &reads(shaped()), 5);
        assert_eq!((text.as_str(), matched), ("", 0));
        assert_eq!(summary, ClassSummary::default());
    }

    #[test]
    fn covered_files_are_skipped_and_a_missing_source_stays_real() {
        let clean = cov("crates/ps-b/src/a.rs", vec![(1, 4)], vec![(1, 4)]);
        let broken = cov(
            "crates/ps-b/src/b.rs",
            vec![(1, 9), (2, 0), (3, 0), (4, 5)],
            vec![(1, 9)],
        );
        let (text, matched, summary) = render_classified(&[clean, broken], "ps-b", &unread, 5);
        assert_eq!(matched, 1, "a fully covered file is not a gap");
        assert_eq!(summary.real, 2);
        assert_eq!(summary.files, 1);
        assert!(text.contains("source unreadable: 2 zero lines kept as real"));
    }

    #[test]
    fn itemisation_truncates_but_the_tally_does_not() {
        let mut lines: Vec<(u32, u64)> = vec![(1, 5)];
        lines.extend((2..=101).map(|line| (line, 0)));
        lines.push((102, 5));
        let mut rows: Vec<&str> = vec!["fn a() {"];
        rows.extend((0..100).map(|_| "    let v = 1;"));
        rows.push("}");
        let source = rows.join("\n") + "\n";
        let file = cov("crates/ps-b/src/big.rs", lines, vec![(1, 7)]);
        let (text, matched, summary) = render_classified(&[file], "big", &reads(source), 5);
        assert_eq!(matched, 1);
        assert_eq!(summary.real, 100, "truncation must not shrink the count");
        assert_eq!(
            text.matches("let v = 1;").count(),
            MAX_CLASS_LISTED_PER_FILE
        );
        assert!(text.contains(&format!(
            "real gaps truncated at {MAX_CLASS_LISTED_PER_FILE}"
        )));
    }

    #[test]
    fn a_quoted_line_is_clipped_on_a_character_boundary() {
        assert_eq!(clip("short"), "short");
        let ascii = "x".repeat(300);
        assert_eq!(clip(&ascii).len(), 200);
        let wide = "\u{4e2d}".repeat(300);
        assert_eq!(clip(&wide).chars().count(), 200);
        assert!(wide.starts_with(clip(&wide)));
    }
}
