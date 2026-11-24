//! Coverage scope, ratchet floor and the AGENTS 5.1 zero-miss audit.
//!
//! `cargo llvm-cov --all-targets` instruments benchmark and example binaries
//! that no test ever executes, so the workspace-wide percentage understates the
//! coverage of shipped code and cannot be quoted as a release gate. This module
//! defines the authoritative production scope (`xtask/coverage-policy.txt`) and
//! turns an lcov trace into the only numbers the release gate may quote.
//!
//! Dependency-free on purpose: `xtask` declares no dependencies (AGENTS 38).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

/// AGENTS 1: every parser input is bounded.
pub const MAX_LCOV_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_LCOV_FILES: usize = 4_096;
pub const MAX_FILE_LINES: u32 = 1_000_000;
pub const MAX_REASON_BYTES: usize = 512;
pub const MAX_DIRECTIVE_LEN: usize = 64;
pub const MAX_MISSING_LISTED: usize = 8;
pub const MAX_WORST_FILES: usize = 60;
pub const MAX_REPORTED_VIOLATIONS: usize = 200;

/// AGENTS 5.4: the only categories allowed to skip coverage.
pub const EXCEPTION_CATEGORIES: [&str; 5] = ["generated", "bindgen", "third-party", "abi", "glue"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExcludedCrate {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exception {
    pub prefix: String,
    pub category: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    pub min_lines: u32,
    pub excluded_crates: Vec<ExcludedCrate>,
    pub exceptions: Vec<Exception>,
}

impl Policy {
    #[must_use]
    pub fn excluded_crate(&self, crate_name: &str) -> Option<&ExcludedCrate> {
        self.excluded_crates
            .iter()
            .find(|entry| entry.name == crate_name)
    }

    #[must_use]
    pub fn exception_for(&self, path: &str) -> Option<&Exception> {
        self.exceptions.iter().find(|entry| {
            path == entry.prefix
                || path
                    .strip_prefix(entry.prefix.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }
}

/// Policy file: one directive per line, `#` starts a comment.
///
/// ```text
/// min-lines 87
/// exclude-crate <crate> <reason ...>
/// exception <path-or-dir> <generated|bindgen|third-party|abi|glue> <reason ...>
/// ```
pub fn parse_policy(text: &str) -> Result<Policy, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    let mut policy = Policy::default();
    let mut seen_min_lines = false;

    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let directive = fields.next().unwrap_or_default();
        if directive.len() > MAX_DIRECTIVE_LEN {
            errors.push(format!(
                "line {}: directive longer than {MAX_DIRECTIVE_LEN} bytes",
                index + 1
            ));
            continue;
        }
        match directive {
            "min-lines" => {
                if seen_min_lines {
                    errors.push(format!("line {}: duplicate min-lines", index + 1));
                    continue;
                }
                seen_min_lines = true;
                let value = fields.next().unwrap_or_default();
                match value.parse::<u32>() {
                    Ok(value) => policy.min_lines = value,
                    Err(e) => errors.push(format!(
                        "line {}: min-lines {value:?} is not a u32: {e}",
                        index + 1
                    )),
                }
                if fields.next().is_some() {
                    errors.push(format!(
                        "line {}: trailing tokens after min-lines",
                        index + 1
                    ));
                }
            }
            "exclude-crate" => {
                let name = fields.next().unwrap_or_default();
                let reason: Vec<&str> = fields.collect();
                if name.is_empty() {
                    errors.push(format!(
                        "line {}: exclude-crate needs a crate name",
                        index + 1
                    ));
                    continue;
                }
                if let Some(reason) = bounded_reason(&reason.join(" "), index + 1, &mut errors) {
                    if policy
                        .excluded_crates
                        .iter()
                        .any(|entry| entry.name == name)
                    {
                        errors.push(format!(
                            "line {}: duplicate exclude-crate {name}",
                            index + 1
                        ));
                        continue;
                    }
                    policy.excluded_crates.push(ExcludedCrate {
                        name: name.to_string(),
                        reason,
                    });
                }
            }
            "exception" => {
                let prefix = fields.next().unwrap_or_default();
                let category = fields.next().unwrap_or_default();
                let reason: Vec<&str> = fields.collect();
                if prefix.is_empty() {
                    errors.push(format!("line {}: exception needs a path prefix", index + 1));
                    continue;
                }
                if !EXCEPTION_CATEGORIES.contains(&category) {
                    errors.push(format!(
                        "line {}: exception category {category:?} not in {EXCEPTION_CATEGORIES:?}",
                        index + 1
                    ));
                    continue;
                }
                if let Some(reason) = bounded_reason(&reason.join(" "), index + 1, &mut errors) {
                    if policy.exceptions.iter().any(|entry| entry.prefix == prefix) {
                        errors.push(format!("line {}: duplicate exception {prefix}", index + 1));
                        continue;
                    }
                    policy.exceptions.push(Exception {
                        prefix: prefix.replace('\\', "/"),
                        category: category.to_string(),
                        reason,
                    });
                }
            }
            other => errors.push(format!(
                "line {}: unknown policy directive {other:?}",
                index + 1
            )),
        }
    }

    if !seen_min_lines {
        errors.push("policy is missing the mandatory `min-lines <u32>` floor".to_string());
    }
    if errors.is_empty() {
        Ok(policy)
    } else {
        Err(errors)
    }
}

fn bounded_reason(raw: &str, line: usize, errors: &mut Vec<String>) -> Option<String> {
    if raw.is_empty() {
        errors.push(format!("line {}: a written reason is mandatory", line));
        return None;
    }
    if raw.len() > MAX_REASON_BYTES {
        errors.push(format!(
            "line {}: reason is {} bytes, limit {MAX_REASON_BYTES}",
            line,
            raw.len()
        ));
        return None;
    }
    Some(raw.to_string())
}

/// One instrumented source file as reported by lcov, merged across records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCov {
    pub path: String,
    pub found: u64,
    pub hit: u64,
    pub fn_found: u64,
    pub fn_hit: u64,
    /// First `MAX_MISSING_LISTED` uncovered line numbers, ascending.
    pub missing: Vec<u32>,
    pub missing_total: u64,
}

impl FileCov {
    #[must_use]
    pub fn missed(&self) -> u64 {
        self.found.saturating_sub(self.hit)
    }

    #[must_use]
    pub fn crate_name(&self) -> String {
        crate_of(&self.path)
    }
}

/// Aggregate line/function counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Aggregate {
    pub files: u64,
    pub found: u64,
    pub hit: u64,
    pub fn_found: u64,
    pub fn_hit: u64,
}

impl Aggregate {
    pub fn merge(&mut self, file: &FileCov) {
        self.files += 1;
        self.found += file.found;
        self.hit += file.hit;
        self.fn_found += file.fn_found;
        self.fn_hit += file.fn_hit;
    }

    #[must_use]
    pub fn missed(&self) -> u64 {
        self.found.saturating_sub(self.hit)
    }

    /// Percentage times 100, computed in integer arithmetic so the gate never
    /// depends on float rounding at the boundary.
    #[must_use]
    pub fn basis_points(&self) -> Option<u64> {
        if self.found == 0 {
            return None;
        }
        Some(
            u64::try_from(u128::from(self.hit) * 10_000 / u128::from(self.found))
                .unwrap_or(u64::MAX),
        )
    }

    #[must_use]
    pub fn percent(&self) -> String {
        self.basis_points().map_or_else(
            || "n/a".to_string(),
            |points| format!("{}.{:02}%", points / 100, points % 100),
        )
    }
}

/// True when the measured line percentage reaches the floor. An empty scope
/// fails loudly: nothing was measured, so nothing may be certified.
#[must_use]
pub fn meets_floor(scope: &Aggregate, floor_lines: u32) -> bool {
    scope
        .basis_points()
        .is_some_and(|points| points >= u64::from(floor_lines) * 100)
}

/// Map an lcov `SF:` path to its workspace package name.
///
/// Traces spell paths in three shapes depending on how the instrumented
/// build was invoked: `crates/<crate>/src/...`, `../crates/<crate>/...` and
/// absolute `D:\repo\crates\<crate>\src\lib.rs`. The workspace roots `crates/`
/// and `apps/` win because they name the package directly; otherwise the
/// Cargo target directory (`src`, `benches`, `tests`, `examples`) names its
/// owning package, and anything else falls back to its first segment.
#[must_use]
pub fn crate_of(path: &str) -> String {
    const TARGETS: [&str; 4] = ["src", "benches", "tests", "examples"];
    let normalized = path.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect();
    if let Some(index) = parts
        .iter()
        .position(|part| *part == "crates" || *part == "apps")
        && let Some(name) = parts.get(index + 1)
    {
        return (*name).to_string();
    }
    if let Some(index) = parts.iter().rposition(|part| TARGETS.contains(part))
        && index > 0
    {
        return parts[index - 1].to_string();
    }
    parts.first().copied().unwrap_or_default().to_string()
}

/// Parse an lcov trace. `DA` records are authoritative: `LF`/`LH`/`FN*`/`BR*`
/// lines are derived summaries and are ignored, which also makes duplicate
/// `SF:` records for one file merge correctly by summing per-line hits.
pub fn parse_lcov(text: &str) -> Result<Vec<FileCov>, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    if text.len() > MAX_LCOV_BYTES {
        return Err(vec![format!(
            "lcov trace is {} bytes, limit {MAX_LCOV_BYTES}",
            text.len()
        )]);
    }

    let mut order: Vec<String> = Vec::new();
    let mut lines: HashMap<String, BTreeMap<u32, u64>> = HashMap::new();
    let mut funcs: HashMap<String, (u64, u64)> = HashMap::new();
    let mut current: Option<String> = None;

    for (index, raw) in text.lines().enumerate() {
        let record = raw.trim();
        if record.is_empty() {
            continue;
        }
        let line_no = index + 1;
        if let Some(path) = record.strip_prefix("SF:") {
            if current.is_some() {
                errors.push(format!("line {line_no}: SF: inside an open record"));
                break;
            }
            let path = path.trim().replace('\\', "/");
            if path.is_empty() {
                errors.push(format!("line {line_no}: SF: without a path"));
                continue;
            }
            let is_new = !lines.contains_key(&path);
            if is_new && lines.len() >= MAX_LCOV_FILES {
                errors.push(format!(
                    "lcov trace declares more than {MAX_LCOV_FILES} source files"
                ));
                break;
            }
            if is_new {
                order.push(path.clone());
                lines.insert(path.clone(), BTreeMap::new());
                funcs.insert(path.clone(), (0, 0));
            }
            current = Some(path);
            continue;
        }
        if record == "end_of_record" {
            match current.take() {
                Some(_) => {}
                None => errors.push(format!("line {line_no}: end_of_record outside a record")),
            }
            continue;
        }
        if record.starts_with("TN:") || record.starts_with("LF:") || record.starts_with("LH:") {
            continue;
        }
        if record.starts_with("FNF:") || record.starts_with("FNH:") {
            continue;
        }
        if record.starts_with("FN:") || record.starts_with("BRDA:") {
            continue;
        }
        if record.starts_with("BRF:") || record.starts_with("BRH:") {
            continue;
        }
        if let Some(payload) = record.strip_prefix("FNDA:") {
            let Some(path) = current.as_ref() else {
                errors.push(format!("line {line_no}: FNDA: outside a record"));
                continue;
            };
            let mut fields = payload.splitn(2, ',');
            let hits = fields.next().unwrap_or_default();
            if fields.next().is_none() || hits == "-" {
                errors.push(format!("line {line_no}: malformed FNDA: {record}"));
                continue;
            }
            match hits.parse::<u64>() {
                Ok(hits) => {
                    if let Some(entry) = funcs.get_mut(path) {
                        entry.0 += 1;
                        if hits > 0 {
                            entry.1 += 1;
                        }
                    }
                }
                Err(e) => errors.push(format!(
                    "line {line_no}: FNDA: hit count {hits:?} is not a u64: {e}"
                )),
            }
            continue;
        }
        let Some(payload) = record.strip_prefix("DA:") else {
            errors.push(format!("line {line_no}: unknown lcov record {record}"));
            continue;
        };
        let Some(path) = current.as_ref() else {
            errors.push(format!("line {line_no}: DA: outside a record"));
            continue;
        };
        let mut fields = payload.splitn(2, ',');
        let raw_line = fields.next().unwrap_or_default().trim();
        let raw_hits = fields.next().unwrap_or_default().trim();
        if raw_hits == "-" {
            // lcov spells "not executable" as a dash; it is not a miss.
            continue;
        }
        let Ok(line) = raw_line.parse::<u32>() else {
            errors.push(format!(
                "line {line_no}: DA: source line {raw_line:?} is not a u32"
            ));
            continue;
        };
        let Ok(hits) = raw_hits.parse::<u64>() else {
            errors.push(format!(
                "line {line_no}: DA: hit count {raw_hits:?} is not a u64"
            ));
            continue;
        };
        if line == 0 || line > MAX_FILE_LINES {
            errors.push(format!(
                "line {line_no}: DA: source line {line} outside 1..={MAX_FILE_LINES}"
            ));
            continue;
        }
        if let Some(entry) = lines.get_mut(path) {
            *entry.entry(line).or_insert(0) += hits;
        } else {
            errors.push(format!(
                "line {line_no}: no open record bookkeeping for {path}"
            ));
        }
    }

    if let Some(path) = current {
        errors.push(format!("lcov record for {path} is not terminated"));
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut files = Vec::with_capacity(order.len());
    for path in order {
        let hits = lines.remove(&path).unwrap_or_default();
        let (fn_found, fn_hit) = funcs.remove(&path).unwrap_or((0, 0));
        let found = u64::try_from(hits.len()).unwrap_or(u64::MAX);
        let mut missing: Vec<u32> = Vec::new();
        let mut hit_count = 0_u64;
        for (line, hits) in hits {
            if hits > 0 {
                hit_count += 1;
            } else if missing.len() < MAX_MISSING_LISTED {
                missing.push(line);
            }
        }
        let missing_total = found.saturating_sub(hit_count);
        files.push(FileCov {
            path,
            found,
            hit: hit_count,
            fn_found,
            fn_hit,
            missing,
            missing_total,
        });
    }
    Ok(files)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateCov {
    pub name: String,
    pub files: usize,
    pub with_misses: usize,
    pub agg: Aggregate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    pub label: String,
    pub reason: String,
    pub agg: Aggregate,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Audit {
    pub all: Aggregate,
    pub scope: Aggregate,
    pub crates: Vec<CrateCov>,
    pub worst: Vec<FileCov>,
    pub worst_truncated: usize,
    pub excluded: Vec<Bucket>,
    pub excepted: Vec<Bucket>,
    pub violations: Vec<String>,
}

impl Audit {
    /// AGENTS 5.1: 100% of own production code, plus a self-consistent policy.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.violations.is_empty() && self.scope.missed() == 0
    }

    /// Production files that still contain uncovered lines. `worst` is a
    /// bounded view, so counts must come from here, never from its length.
    #[must_use]
    pub fn files_with_misses(&self) -> usize {
        self.crates.iter().map(|entry| entry.with_misses).sum()
    }
}

/// Split an lcov trace into the production scope, the excluded non-production
/// targets and the AGENTS 5.4 exceptions, and audit the result.
#[must_use]
pub fn audit(files: &[FileCov], policy: &Policy) -> Audit {
    let mut audit = Audit::default();
    let mut per_crate: BTreeMap<String, (Aggregate, usize, usize)> = BTreeMap::new();
    let mut excluded: BTreeMap<&str, Aggregate> = BTreeMap::new();
    let mut excepted: BTreeMap<&str, Aggregate> = BTreeMap::new();
    let mut production: Vec<&FileCov> = Vec::new();

    for file in files {
        audit.all.merge(file);
        let crate_name = file.crate_name();
        if let Some(entry) = policy.excluded_crate(&crate_name) {
            excluded.entry(entry.name.as_str()).or_default().merge(file);
            continue;
        }
        if let Some(entry) = policy.exception_for(&file.path) {
            excepted
                .entry(entry.prefix.as_str())
                .or_default()
                .merge(file);
            continue;
        }
        audit.scope.merge(file);
        production.push(file);
    }

    for file in &production {
        let entry = per_crate
            .entry(file.crate_name())
            .or_insert_with(|| (Aggregate::default(), 0, 0));
        entry.0.merge(file);
        entry.1 += 1;
        if file.missed() > 0 {
            entry.2 += 1;
        }
    }

    audit.crates = per_crate
        .into_iter()
        .map(|(name, (agg, files, with_misses))| CrateCov {
            name,
            files,
            with_misses,
            agg,
        })
        .collect();
    audit.crates.sort_by(|left, right| {
        right
            .agg
            .missed()
            .cmp(&left.agg.missed())
            .then_with(|| left.name.cmp(&right.name))
    });

    let mut worst: Vec<FileCov> = production
        .into_iter()
        .filter(|file| file.missed() > 0)
        .cloned()
        .collect();
    worst.sort_by(|left, right| {
        right
            .missed()
            .cmp(&left.missed())
            .then_with(|| left.path.cmp(&right.path))
    });
    audit.worst_truncated = worst.len().saturating_sub(MAX_WORST_FILES);
    worst.truncate(MAX_WORST_FILES);
    audit.worst = worst;

    // Buckets are emitted in policy order; a bucket that collected no
    // instrumented file is a policy drift violation.
    let mut drift: Vec<String> = Vec::new();
    audit.excluded = policy
        .excluded_crates
        .iter()
        .map(|entry| {
            let agg = excluded
                .get(entry.name.as_str())
                .copied()
                .unwrap_or_default();
            if agg.files == 0 {
                drift.push(format!(
                    "policy excludes crate `{}` but the trace has no records for it (policy drift)",
                    entry.name
                ));
            }
            Bucket {
                label: entry.name.clone(),
                reason: entry.reason.clone(),
                agg,
            }
        })
        .collect();
    audit.excepted = policy
        .exceptions
        .iter()
        .map(|entry| {
            let agg = excepted
                .get(entry.prefix.as_str())
                .copied()
                .unwrap_or_default();
            if agg.files == 0 {
                drift.push(format!(
                    "policy exception `{}` ({}) matches no instrumented file (stale exception)",
                    entry.prefix, entry.category
                ));
            }
            Bucket {
                label: entry.prefix.clone(),
                reason: format!("{}: {}", entry.category, entry.reason),
                agg,
            }
        })
        .collect();
    audit.violations.extend(drift);
    audit.violations.truncate(MAX_REPORTED_VIOLATIONS);
    audit
}

/// Markdown evidence for the release gate. Everything a human or a document
/// quotes about coverage must come from here, never from a hand-typed number.
#[must_use]
pub fn render_report(audit: &Audit, policy: &Policy, source: &str) -> String {
    let mut out = String::with_capacity(16 * 1024);
    out.push_str("# Coverage Gate Report\n\n");
    let _ = writeln!(
        out,
        "> Generated by `cargo xtask coverage-audit` from `{source}`. Do not edit by hand; regenerate instead of retyping.\n"
    );
    let _ = writeln!(
        out,
        "- policy floor (`xtask/coverage-policy.txt`): `min-lines {}`",
        policy.min_lines
    );
    let _ = writeln!(
        out,
        "- production scope: **{} lines** covered of {} (**{}**), {} uncovered lines in {} files",
        audit.scope.hit,
        audit.scope.found,
        audit.scope.percent(),
        audit.scope.missed(),
        audit.files_with_misses()
    );
    let _ = writeln!(
        out,
        "- production functions: {} of {} ({})",
        audit.scope.fn_hit,
        audit.scope.fn_found,
        percent_of(audit.scope.fn_hit, audit.scope.fn_found)
    );
    let _ = writeln!(
        out,
        "- whole trace (incl. non-production targets): {} of {} ({}), {} uncovered",
        audit.all.hit,
        audit.all.found,
        audit.all.percent(),
        audit.all.missed()
    );
    let _ = writeln!(
        out,
        "- ratchet floor verdict: **{}**",
        if meets_floor(&audit.scope, policy.min_lines) {
            "PASS"
        } else {
            "FAIL"
        }
    );
    let _ = writeln!(
        out,
        "- AGENTS 5.1 zero-miss verdict: **{}**",
        if audit.passed() { "PASS" } else { "FAIL" }
    );
    if !audit.violations.is_empty() {
        out.push_str("\n## Policy violations\n\n");
        for violation in &audit.violations {
            let _ = writeln!(out, "- {violation}");
        }
    }

    out.push_str("\n## Excluded scope (non-production targets)\n\n");
    out.push_str(
        "| target | files | lines | covered | % | written reason |\n|---|---|---|---|---|---|\n",
    );
    for bucket in &audit.excluded {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} |",
            bucket.label,
            bucket.agg.files,
            bucket.agg.found,
            bucket.agg.hit,
            bucket.agg.percent(),
            bucket.reason
        );
    }

    out.push_str("\n## AGENTS 5.4 exceptions\n\n");
    if audit.excepted.is_empty() {
        out.push_str("none declared\n");
    } else {
        out.push_str("| path prefix | files | lines | covered | reason |\n|---|---|---|---|---|\n");
        for bucket in &audit.excepted {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {} | {} |",
                bucket.label, bucket.agg.files, bucket.agg.found, bucket.agg.hit, bucket.reason
            );
        }
    }

    out.push_str("\n## Production crates\n\n");
    out.push_str(
        "| crate | files | files with uncovered lines | lines | covered | % | uncovered |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|\n");
    for entry in &audit.crates {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} | {} |",
            entry.name,
            entry.files,
            entry.with_misses,
            entry.agg.found,
            entry.agg.hit,
            entry.agg.percent(),
            entry.agg.missed()
        );
    }

    let _ = writeln!(
        out,
        "\n## Files with uncovered lines (worst {}){}\n",
        audit.worst.len(),
        if audit.worst_truncated == 0 {
            String::new()
        } else {
            format!(", {} more not listed", audit.worst_truncated)
        }
    );
    out.push_str("| file | lines | covered | % | uncovered | first uncovered lines |\n|---|---|---|---|---|---|\n");
    for file in &audit.worst {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} |",
            file.path,
            file.found,
            file.hit,
            percent_of(file.hit, file.found),
            file.missed(),
            if file.missing.is_empty() {
                "-".to_string()
            } else {
                file.missing
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
    }
    out
}

fn percent_of(hit: u64, found: u64) -> String {
    if found == 0 {
        return "n/a".to_string();
    }
    let points = u128::from(hit) * 10_000 / u128::from(found);
    let points = u64::try_from(points).unwrap_or(u64::MAX);
    format!("{}.{:02}%", points / 100, points % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy_text() -> Policy {
        parse_policy(
            "min-lines 87\n\
             exclude-crate ps-bench benchmark harness\n\
             exception crates/ps-x/bindings third-party vendor binding\n",
        )
        .expect("valid policy")
    }

    #[test]
    fn parse_policy_accepts_minimal_floor_of_zero() {
        let policy = parse_policy("min-lines 0").expect("zero is a legal floor");
        assert_eq!(policy.min_lines, 0);
        assert!(policy.excluded_crates.is_empty());
        assert!(policy.exceptions.is_empty());
    }

    #[test]
    fn parse_policy_accepts_max_u32_floor() {
        let policy = parse_policy(&format!("min-lines {}", u32::MAX)).expect("max is legal");
        assert_eq!(policy.min_lines, u32::MAX);
    }

    #[test]
    fn parse_policy_rejects_floor_outside_u32() {
        let errors = parse_policy("min-lines 4294967296").expect_err("above u32::MAX");
        assert_eq!(errors.len(), 1);
        let errors = parse_policy("min-lines -1").expect_err("negative floor");
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn parse_policy_requires_floor_and_rejects_duplicates_and_trailing_tokens() {
        assert!(parse_policy("").is_err());
        assert!(parse_policy("# only a comment\n").is_err());
        let errors = parse_policy("min-lines 80\nmin-lines 81").expect_err("duplicate floor");
        assert!(errors[0].contains("duplicate min-lines"));
        let errors = parse_policy("min-lines 80 extra").expect_err("trailing tokens");
        assert!(errors[0].contains("trailing tokens"));
        let errors = parse_policy("min-lines 90\ncoverage 12").expect_err("unknown directive");
        assert!(errors[0].contains("unknown policy directive"));
    }

    #[test]
    fn parse_policy_rejects_overlong_directive() {
        let long = "x".repeat(MAX_DIRECTIVE_LEN + 1);
        let errors = parse_policy(&format!("min-lines 1\n{long} y")).expect_err("overlong");
        assert!(errors[0].contains("longer than"));
    }

    #[test]
    fn parse_policy_bounds_reason_at_512_bytes() {
        let exact = "y".repeat(MAX_REASON_BYTES);
        let policy = parse_policy(&format!("min-lines 1\nexclude-crate ps-a {exact}"))
            .expect("boundary is inclusive");
        assert_eq!(policy.excluded_crates[0].reason.len(), MAX_REASON_BYTES);
        let too_long = "y".repeat(MAX_REASON_BYTES + 1);
        let errors = parse_policy(&format!("min-lines 1\nexclude-crate ps-a {too_long}"))
            .expect_err("above boundary");
        assert!(errors[0].contains("limit"));
    }

    #[test]
    fn parse_policy_requires_written_reasons_and_known_categories() {
        let errors = parse_policy("min-lines 1\nexclude-crate ps-a").expect_err("no reason");
        assert!(errors[0].contains("reason is mandatory"));
        let errors =
            parse_policy("min-lines 1\nexception crates/a/src/lib.rs abi").expect_err("no reason");
        assert!(errors[0].contains("reason is mandatory"));
        let errors = parse_policy("min-lines 1\nexclude-crate").expect_err("no crate name");
        assert!(errors[0].contains("needs a crate name"));
        let errors = parse_policy("min-lines 1\nexception").expect_err("no prefix");
        assert!(errors[0].contains("needs a path prefix"));
        let errors =
            parse_policy("min-lines 1\nexception crates/a/src/lib.rs").expect_err("no category");
        assert!(errors[0].contains("not in"));
        let errors = parse_policy("min-lines 1\nexception crates/a/src/lib.rs generated-code why")
            .expect_err("unknown category");
        assert!(errors[0].contains("not in"));
    }

    #[test]
    fn parse_policy_rejects_duplicates_and_normalizes_prefix_separators() {
        let dup = concat!(
            "min-lines 1\nexception crates\\a\\gen glue why\n",
            "exception crates/b third-party why\n",
            "exception crates/b abi why",
        );
        let policy = parse_policy(dup).expect_err("duplicate prefix");
        assert!(policy[0].contains("duplicate exception"));
        let policy = parse_policy("min-lines 1\nexception crates\\a\\gen abi why").expect("valid");
        assert_eq!(policy.exceptions[0].prefix, "crates/a/gen");
        assert!(policy.exception_for("crates/a/gen/x.rs").is_some());
        assert!(policy.exception_for("crates/a/gentoo.rs").is_none());
        assert!(policy.exception_for("crates/a/gen").is_some());
    }

    #[test]
    fn policy_lookup_matches_crate_names() {
        let policy = policy_text();
        assert_eq!(
            policy.excluded_crate("ps-bench").unwrap().reason,
            "benchmark harness"
        );
        assert!(policy.excluded_crate("ps-engine").is_none());
    }

    #[test]
    fn parse_lcov_empty_trace_yields_no_files() {
        assert!(parse_lcov("").expect("empty is legal").is_empty());
        assert!(
            parse_lcov("\n\nTN:\n")
                .expect("blank lines are legal")
                .is_empty()
        );
    }

    #[test]
    fn parse_lcov_counts_lines_functions_and_lists_missing() {
        let trace = "SF:crates/ps-a/src/lib.rs\nFNDA:3,f\nFNDA:0,g\nDA:1,1\nDA:2,0\nDA:4,7\nend_of_record\n";
        let files = parse_lcov(trace).expect("valid trace");
        assert_eq!(files.len(), 1);
        let file = &files[0];
        assert_eq!(
            (file.found, file.hit, file.fn_found, file.fn_hit),
            (3, 2, 2, 1)
        );
        assert_eq!(file.missed(), 1);
        assert_eq!(file.missing, vec![2]);
        assert_eq!(file.missing_total, 1);
        assert_eq!(file.crate_name(), "ps-a");
    }

    #[test]
    fn parse_lcov_merges_duplicate_records_by_summing_hits() {
        let trace = "SF:crates/ps-a/src/lib.rs\nDA:1,0\nDA:2,1\nend_of_record\n\
                     SF:crates/ps-a/src/lib.rs\nDA:1,4\nend_of_record\n";
        let files = parse_lcov(trace).expect("mergeable trace");
        assert_eq!(files.len(), 1);
        assert_eq!((files[0].found, files[0].hit), (2, 2));
    }

    #[test]
    fn parse_lcov_ignores_derived_summaries_and_dash_lines() {
        let trace = "SF:apps/ps-cli/src/main.rs\nLF:99\nLH:0\nFNF:5\nFNH:0\nFN:1,f\n\
                     BRDA:1,0,0,-\nBRF:1\nBRH:0\nDA:1,-\nend_of_record\n";
        let files = parse_lcov(trace).expect("derived lines are ignored");
        assert_eq!((files[0].found, files[0].hit, files[0].missed()), (0, 0, 0));
        assert_eq!(files[0].crate_name(), "ps-cli");
    }

    fn assert_rejected(trace: &str, needle: &str) {
        let errors = parse_lcov(trace).expect_err("must be rejected");
        assert!(
            errors.iter().any(|error| error.contains(needle)),
            "expected {needle:?} in {errors:?}"
        );
    }

    #[test]
    fn parse_lcov_rejects_malformed_records() {
        assert_rejected("SF:a.rs\nDA:notaline,1\nend_of_record\n", "not a u32");
        assert_rejected("SF:a.rs\nDA:5,notahit\nend_of_record\n", "not a u64");
        assert_rejected("SF:a.rs\nDA:5\nend_of_record\n", "not a u64");
        assert_rejected("DA:1,1\nend_of_record\n", "outside a record");
        assert_rejected("FNDA:1,f\nend_of_record\n", "outside a record");
        assert_rejected("end_of_record\n", "outside a record");
        assert_rejected("SF:\nend_of_record\n", "without a path");
        assert_rejected("SF:a.rs\nSF:b.rs\nend_of_record\n", "inside an open record");
        assert_rejected("SF:a.rs\nDA:1,1\n", "not terminated");
        assert_rejected("SF:a.rs\nWAT:1\nend_of_record\n", "unknown lcov record");
    }

    #[test]
    fn parse_lcov_bounds_source_line_numbers() {
        let at_max = format!("SF:a.rs\nDA:{},1\nend_of_record\n", MAX_FILE_LINES);
        let files = parse_lcov(&at_max).expect("boundary is inclusive");
        assert_eq!(files[0].found, 1);
        assert_rejected(
            &format!("SF:a.rs\nDA:{},1\nend_of_record\n", MAX_FILE_LINES + 1),
            "outside 1..=",
        );
        assert_rejected("SF:a.rs\nDA:0,1\nend_of_record\n", "outside 1..=");
    }

    #[test]
    fn parse_lcov_bounds_file_count_and_size() {
        let mut trace = String::new();
        for index in 0..=MAX_LCOV_FILES {
            let _ = writeln!(
                trace,
                "SF:crates/ps-a/src/f{index}.rs\nDA:1,1\nend_of_record"
            );
        }
        assert_rejected(&trace, "more than");
        let huge = "SF:a.rs\n".to_string() + &" ".repeat(MAX_LCOV_BYTES);
        assert_rejected(&huge, "limit");
    }

    #[test]
    fn crate_of_maps_workspace_layouts() {
        assert_eq!(crate_of("crates/ps-engine/src/lib.rs"), "ps-engine");
        assert_eq!(crate_of("apps/ps-cli/src/main.rs"), "ps-cli");
        assert_eq!(crate_of(r"crates\ps-fs\src\usn.rs"), "ps-fs");
        assert_eq!(crate_of("../crates/ps-text/src/lib.rs"), "ps-text");
        assert_eq!(crate_of("xtask/src/main.rs"), "xtask");
        assert_eq!(crate_of("crates/ps-x/bindings/src/lib.rs"), "ps-x");
        assert_eq!(crate_of("build.rs"), "build.rs");
        assert_eq!(
            crate_of(r"D:\workspace\repo\crates\ps-uat\src\lib.rs"),
            "ps-uat"
        );
        assert_eq!(crate_of(r"D:\repo\xtask\src\main.rs"), "xtask");
        assert_eq!(crate_of("D:/repo/apps/ps-cli/src/main.rs"), "ps-cli");
        assert_eq!(
            crate_of("crates/ps-model/benches/e5_threshold_probe.rs"),
            "ps-model"
        );
        assert_eq!(crate_of(""), "");
    }

    #[test]
    fn aggregate_percent_and_floor_are_integer_bounded() {
        let empty = Aggregate::default();
        assert_eq!(empty.basis_points(), None);
        assert_eq!(empty.percent(), "n/a");
        assert!(!meets_floor(&empty, 0), "an empty scope certifies nothing");
        let exact = Aggregate {
            files: 1,
            found: 100,
            hit: 87,
            fn_found: 0,
            fn_hit: 0,
        };
        assert!(meets_floor(&exact, 87), "the floor is inclusive");
        assert!(!meets_floor(&exact, 88));
        assert_eq!(exact.percent(), "87.00%");
        assert_eq!(exact.missed(), 13);
        let rounded = Aggregate {
            files: 1,
            found: 3,
            hit: 2,
            fn_found: 0,
            fn_hit: 0,
        };
        assert_eq!(rounded.percent(), "66.66%");
    }

    fn file(path: &str, found: u64, hit: u64) -> FileCov {
        FileCov {
            path: path.to_string(),
            found,
            hit,
            fn_found: 0,
            fn_hit: 0,
            missing: if hit < found { vec![1] } else { Vec::new() },
            missing_total: found - hit,
        }
    }

    #[test]
    fn audit_splits_scope_and_fails_the_zero_miss_gate() {
        let policy = policy_text();
        let files = vec![
            file("crates/ps-engine/src/lib.rs", 100, 90),
            file("crates/ps-engine/src/other.rs", 10, 10),
            file("apps/ps-bench/src/main.rs", 500, 0),
            file("crates/ps-x/bindings/src/lib.rs", 50, 0),
        ];
        let audit = audit(&files, &policy);
        assert_eq!(
            (audit.scope.files, audit.scope.found, audit.scope.hit),
            (2, 110, 100)
        );
        assert_eq!((audit.all.files, audit.all.found), (4, 660));
        assert_eq!(audit.excluded[0].agg.found, 500);
        assert_eq!(audit.excepted[0].agg.found, 50);
        assert_eq!(audit.crates[0].name, "ps-engine");
        assert_eq!(audit.crates[0].with_misses, 1);
        assert_eq!(audit.worst.len(), 1);
        assert_eq!(audit.files_with_misses(), 1);
        assert!(!audit.passed());
        assert!(audit.violations.is_empty());
    }

    #[test]
    fn audit_passes_when_no_production_line_is_uncovered() {
        let policy = parse_policy("min-lines 90").expect("valid");
        let audit = audit(&[file("crates/ps-a/src/lib.rs", 8, 8)], &policy);
        assert!(audit.passed());
        assert!(audit.worst.is_empty());
    }

    #[test]
    fn audit_reports_policy_drift_as_violations() {
        let audit = audit(&[file("crates/ps-a/src/lib.rs", 4, 4)], &policy_text());
        assert_eq!(audit.violations.len(), 2, "{:?}", audit.violations);
        assert!(audit.violations[0].contains("ps-bench"));
        assert!(audit.violations[1].contains("stale exception"));
        assert!(!audit.passed());
    }

    #[test]
    fn render_report_quotes_the_generated_numbers() {
        let policy = policy_text();
        let files = vec![
            file("crates/ps-engine/src/lib.rs", 100, 90),
            file("apps/ps-bench/src/main.rs", 20, 0),
            file("crates/ps-x/bindings/src/lib.rs", 5, 0),
        ];
        let report = render_report(&audit(&files, &policy), &policy, "_tmp/coverage/lcov.info");
        assert!(report.contains("`min-lines 87`"));
        assert!(report.contains("ps-engine"));
        assert!(report.contains("| `ps-bench` | 1 | 20 | 0 | 0.00% |"));
        assert!(report.contains("AGENTS 5.4 exceptions"));
        assert!(report.contains("zero-miss verdict: **FAIL**"));
        assert!(report.contains("_tmp/coverage/lcov.info"));
    }
}
