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
/// Largest source file the `#[cfg(test)]` scope scanner will read.
pub const MAX_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Largest number of `#[cfg(test)]` items accepted for one source file.
pub const MAX_TEST_RANGES: usize = 4_096;
/// Largest number of functions tracked for one source file.
pub const MAX_FILE_FNS: usize = 20_000;
/// Cap on the coalesced uncovered ranges computed for one file.
pub const MAX_UNCOVERED_RANGES: usize = 4_096;
/// Cap on the coalesced uncovered ranges one file may list.
pub const MAX_DUMP_RANGES_PER_FILE: usize = 64;
/// Cap on the files one gap dump may render.
pub const MAX_UNCOVERED_DUMP_FILES: usize = 40;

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
    /// Every counted `(source line, hits)` pair, ascending by line. Kept so a
    /// later pass can re-scope one file without re-reading the trace.
    pub lines: Vec<(u32, u64)>,
    /// Every function as `(start line, hits)`, ascending by start line. Start
    /// line 0 means the trace carried no `FN:` record for that function.
    pub fns: Vec<(u32, u64)>,
}

impl FileCov {
    /// Derive every summary field from raw per-line and per-function records,
    /// so a re-scoped subset and the whole trace cannot drift apart.
    #[must_use]
    pub fn from_records(path: String, lines: Vec<(u32, u64)>, fns: Vec<(u32, u64)>) -> Self {
        let found = u64::try_from(lines.len()).unwrap_or(u64::MAX);
        let mut missing: Vec<u32> = Vec::new();
        let mut hit = 0_u64;
        for (line, hits) in &lines {
            if *hits > 0 {
                hit += 1;
            } else if missing.len() < MAX_MISSING_LISTED {
                missing.push(*line);
            }
        }
        let fn_found = u64::try_from(fns.len()).unwrap_or(u64::MAX);
        let fn_hit =
            u64::try_from(fns.iter().filter(|(_, hits)| *hits > 0).count()).unwrap_or(u64::MAX);
        Self {
            path,
            found,
            hit,
            fn_found,
            fn_hit,
            missing,
            missing_total: found.saturating_sub(hit),
            lines,
            fns,
        }
    }

    #[must_use]
    pub fn missed(&self) -> u64 {
        self.found.saturating_sub(self.hit)
    }

    #[must_use]
    pub fn crate_name(&self) -> String {
        crate_of(&self.path)
    }
}

/// Coalesce the uncovered lines of one file into ascending `(first, last)`
/// ranges, so a fix pass can jump straight at a gap instead of at the first
/// eight line numbers. Assumes `FileCov::lines` is ascending, which
/// `parse_lcov` guarantees; past `MAX_UNCOVERED_RANGES` it stops.
#[must_use]
pub fn uncovered_ranges(file: &FileCov) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (line, hits) in &file.lines {
        if *hits > 0 {
            continue;
        }
        if let Some(tail) = out.last_mut()
            && *line == tail.1.saturating_add(1)
        {
            tail.1 = *line;
            continue;
        }
        if out.len() >= MAX_UNCOVERED_RANGES {
            break;
        }
        out.push((*line, *line));
    }
    out
}

/// Render the uncovered gaps of the files whose workspace-relative path
/// contains `filter` (case-insensitive), for `coverage-audit --uncovered`.
/// Bounded twice over: at most `limit_files` files are rendered and each file
/// lists at most `MAX_DUMP_RANGES_PER_FILE` ranges, so the dump cannot grow
/// with the trace. Returns the text plus how many files matched.
#[must_use]
pub fn render_uncovered(files: &[FileCov], filter: &str, limit_files: usize) -> (String, usize) {
    let needle = filter.to_lowercase();
    let mut out = String::new();
    let mut matched = 0_usize;
    for file in files {
        if file.missed() == 0 {
            continue;
        }
        let rel = workspace_relative(&file.path);
        if !rel.to_lowercase().contains(&needle) {
            continue;
        }
        matched += 1;
        if matched > limit_files {
            continue;
        }
        let ranges = uncovered_ranges(file);
        let listed = ranges.len().min(MAX_DUMP_RANGES_PER_FILE);
        let _ = writeln!(
            out,
            "### {rel}  ({} uncovered in {} ranges)",
            file.missed(),
            ranges.len()
        );
        for (first, last) in &ranges[..listed] {
            if first == last {
                let _ = write!(out, "{first} ");
            } else {
                let _ = write!(out, "{first}-{last} ");
            }
        }
        if ranges.len() > listed {
            let _ = write!(out, "... {} more ranges", ranges.len() - listed);
        }
        out.push('\n');
    }
    (out, matched)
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
    let mut fn_starts: HashMap<String, HashMap<String, u32>> = HashMap::new();
    let mut fn_hits: HashMap<String, BTreeMap<String, u64>> = HashMap::new();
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
                fn_starts.insert(path.clone(), HashMap::new());
                fn_hits.insert(path.clone(), BTreeMap::new());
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
        if record.starts_with("BRDA:") {
            continue;
        }
        if let Some(payload) = record.strip_prefix("FN:") {
            let Some(path) = current.as_ref() else {
                errors.push(format!("line {line_no}: FN: outside a record"));
                continue;
            };
            // Older traces spell `FN:<line>,<name>`, newer ones
            // `FN:<start>,<end>,<name>`. Only the start line is needed to map a
            // function back to the `#[cfg(test)]` ranges it lives in.
            let fields: Vec<&str> = payload.split(',').collect();
            let (raw_start, name) = match fields.as_slice() {
                [start, name] => (*start, *name),
                [start, _end, name] => (*start, *name),
                _ => {
                    errors.push(format!("line {line_no}: malformed FN: {record}"));
                    continue;
                }
            };
            match raw_start.trim().parse::<u32>() {
                Ok(start) => {
                    if let Some(entry) = fn_starts.get_mut(path) {
                        if !entry.contains_key(name) && entry.len() >= MAX_FILE_FNS {
                            errors.push(format!(
                                "line {line_no}: more than {MAX_FILE_FNS} functions in {path}"
                            ));
                        } else {
                            entry.insert(name.to_string(), start);
                        }
                    }
                }
                Err(e) => errors.push(format!(
                    "line {line_no}: FN: start line {raw_start:?} is not a u32: {e}"
                )),
            }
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
            let Some(name) = fields.next() else {
                errors.push(format!("line {line_no}: malformed FNDA: {record}"));
                continue;
            };
            if hits == "-" {
                errors.push(format!("line {line_no}: malformed FNDA: {record}"));
                continue;
            }
            match hits.parse::<u64>() {
                Ok(hits) => {
                    if let Some(entry) = fn_hits.get_mut(path) {
                        if !entry.contains_key(name) && entry.len() >= MAX_FILE_FNS {
                            errors.push(format!(
                                "line {line_no}: more than {MAX_FILE_FNS} functions in {path}"
                            ));
                        } else {
                            *entry.entry(name.to_string()).or_insert(0) += hits;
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
        let starts = fn_starts.remove(&path).unwrap_or_default();
        let by_name = fn_hits.remove(&path).unwrap_or_default();
        let mut fns: Vec<(u32, u64)> = by_name
            .into_iter()
            .map(|(name, hits)| (starts.get(&name).copied().unwrap_or(0), hits))
            .collect();
        fns.sort_by_key(|(start, _)| *start);
        files.push(FileCov::from_records(path, hits.into_iter().collect(), fns));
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

    // Buckets are emitted in policy order. An excluded crate is absent from
    // the trace by construction: `cargo xtask coverage` passes `--exclude`
    // for every `exclude-crate` entry, so "no records" is the expected
    // state, not policy drift. Only a 5.4 exception that matches nothing is
    // stale, because an exception names a path that should still be
    // instrumented.
    let mut drift: Vec<String> = Vec::new();
    audit.excluded = policy
        .excluded_crates
        .iter()
        .map(|entry| {
            let agg = excluded
                .get(entry.name.as_str())
                .copied()
                .unwrap_or_default();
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
pub fn render_report(audit: &Audit, policy: &Policy, source: &str, notes: &ScopeNotes) -> String {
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
        "- production scope plus policy-excluded targets (no `#[cfg(test)]` scaffolding): {} of {} ({}), {} uncovered",
        audit.all.hit,
        audit.all.found,
        audit.all.percent(),
        audit.all.missed()
    );
    let _ = writeln!(
        out,
        "- `#[cfg(test)]` scaffolding (excluded from the gate): {} of {} lines ({}), {} files",
        notes.test_code.hit,
        notes.test_code.found,
        notes.test_code.percent(),
        notes.test_code.files
    );
    if !notes.unread_sources.is_empty() {
        let _ = writeln!(
            out,
            "- sources the scanner could not read, kept in the production scope: {} ({})",
            notes.unread_sources.len(),
            notes.unread_sources[..notes.unread_sources.len().min(MAX_MISSING_LISTED)].join(", ")
        );
    }
    if !notes.scope_errors.is_empty() {
        let _ = writeln!(
            out,
            "- `#[cfg(test)]` regions the scanner could not locate, kept in the production scope: {}",
            notes.scope_errors.len()
        );
        for error in notes.scope_errors.iter().take(MAX_MISSING_LISTED) {
            let _ = writeln!(out, "  - {error}");
        }
    }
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

// ---------------------------------------------------------------------------
// production code vs `#[cfg(test)]` code
// ---------------------------------------------------------------------------

/// Largest item head (the text between an attribute and its `{` or `;`) scanned
/// before the scanner gives up, so a malformed attribute cannot scan a file.
pub const MAX_ITEM_HEAD_CHARS: usize = 4_096;
/// Largest module name accepted from a `#[cfg(test)] mod <name>;` declaration.
pub const MAX_MODULE_NAME: usize = 128;
/// Nesting limit for `cfg(all(...))` predicates.
const MAX_CFG_PREDICATE_DEPTH: usize = 8;

/// True when the `'` at `start` opens a char literal; lifetimes return `None`.
fn char_literal_end(chars: &[char], start: usize) -> Option<usize> {
    if chars.get(start) != Some(&'\'') {
        return None;
    }
    let mut index = start.checked_add(1)?;
    if chars.get(index) == Some(&'\\') {
        index = index.checked_add(1)?;
        if chars.get(index) == Some(&'u') {
            index = index.checked_add(1)?;
            if chars.get(index) != Some(&'{') {
                return None;
            }
            index = index.checked_add(1)?;
            loop {
                match chars.get(index) {
                    Some('}') => break,
                    Some(c) if c.is_ascii_hexdigit() => {}
                    _ => return None,
                }
                index = index.checked_add(1)?;
            }
            index = index.checked_add(1)?;
        } else {
            index = index.checked_add(1)?;
        }
    } else {
        index = index.checked_add(1)?;
    }
    if chars.get(index) == Some(&'\'') {
        Some(index.checked_add(1)?)
    } else {
        None
    }
}

/// End offset of a raw string (`r".."`, `r#".."#`, `br#".."#`) starting at
/// `start`, or `None` when the prefix does not spell one.
fn raw_string_end(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    if chars.get(index) == Some(&'b') {
        index = index.checked_add(1)?;
    }
    if chars.get(index) != Some(&'r') {
        return None;
    }
    index = index.checked_add(1)?;
    let mut hashes = 0_usize;
    while chars.get(index) == Some(&'#') {
        hashes = hashes.checked_add(1)?;
        index = index.checked_add(1)?;
    }
    if chars.get(index) != Some(&'"') {
        return None;
    }
    index = index.checked_add(1)?;
    loop {
        let Some(relative) = chars[index..].iter().position(|c| *c == '"') else {
            // Unterminated raw string: mask the remainder of the file.
            return Some(chars.len());
        };
        let quote = index.checked_add(relative)?;
        let mut cursor = quote.checked_add(1)?;
        let mut matched = 0_usize;
        while matched < hashes && chars.get(cursor) == Some(&'#') {
            matched = matched.checked_add(1)?;
            cursor = cursor.checked_add(1)?;
        }
        if matched == hashes {
            return Some(cursor);
        }
        index = quote.checked_add(1)?;
    }
}

pub(crate) fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn mask_span(out: &mut Vec<char>, chars: &[char], from: usize, to: usize) {
    for c in &chars[from..to] {
        out.push(if *c == '\n' { '\n' } else { ' ' });
    }
}

/// Blank every byte that cannot delimit a Rust item — comments, strings and
/// char literals — while keeping every newline, so byte offsets and line
/// numbers survive and braces can be matched mechanically.
#[must_use]
pub fn mask_non_code(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut index = 0_usize;
    let mut block_depth = 0_usize;
    while index < chars.len() {
        let c = chars[index];
        if block_depth > 0 {
            if c == '/' && chars.get(index + 1) == Some(&'*') {
                block_depth += 1;
                out.extend([' ', ' ']);
                index += 2;
                continue;
            }
            if c == '*' && chars.get(index + 1) == Some(&'/') {
                block_depth -= 1;
                out.extend([' ', ' ']);
                index += 2;
                continue;
            }
            out.push(if c == '\n' { '\n' } else { ' ' });
            index += 1;
            continue;
        }
        if c == '/' && chars.get(index + 1) == Some(&'/') {
            while index < chars.len() && chars[index] != '\n' {
                out.push(' ');
                index += 1;
            }
            continue;
        }
        if c == '/' && chars.get(index + 1) == Some(&'*') {
            block_depth += 1;
            out.extend([' ', ' ']);
            index += 2;
            continue;
        }
        if (c == 'r' || c == 'b')
            && !is_ident_char(if index == 0 { '\0' } else { chars[index - 1] })
            && let Some(end) = raw_string_end(&chars, index)
        {
            mask_span(&mut out, &chars, index, end);
            index = end;
            continue;
        }
        if c == '"' {
            let mut cursor = index + 1;
            while cursor < chars.len() {
                if chars[cursor] == '\\' {
                    cursor += 2;
                    continue;
                }
                if chars[cursor] == '"' {
                    cursor += 1;
                    break;
                }
                cursor += 1;
            }
            mask_span(&mut out, &chars, index, cursor.min(chars.len()));
            index = cursor;
            continue;
        }
        if c == '\''
            && let Some(end) = char_literal_end(&chars, index)
        {
            mask_span(&mut out, &chars, index, end);
            index = end;
            continue;
        }
        out.push(c);
        index += 1;
    }
    out.into_iter().collect()
}

/// Offset of every line start; index 0 is line 1.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts: Vec<usize> = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

/// 1-based line containing `offset`.
fn line_of(starts: &[usize], offset: usize) -> u32 {
    u32::try_from(starts.partition_point(|start| *start <= offset)).unwrap_or(u32::MAX)
}

/// Index of the `]` closing the `[` at `open`.
fn matching_bracket(chars: &[char], open: usize) -> Option<usize> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let mut depth = 0_usize;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Index of the `}` closing the `{` at `open`.
fn matching_brace(chars: &[char], open: usize) -> Option<usize> {
    if chars.get(open) != Some(&'{') {
        return None;
    }
    let mut depth = 0_usize;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '{' => depth += 1,
            '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Split a cfg predicate on top-level commas.
fn split_top_level(expr: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0_usize;
    for (index, c) in expr.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&expr[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&expr[start..]);
    parts
}

/// Conservative test-only test: `test` and `all(... test ...)` imply the item is
/// compiled only for tests. `any(test, ..)` does *not*, so such an item stays in
/// the production scope, which can only make the gate stricter.
fn cfg_implies_test(expr: &str, depth: usize) -> bool {
    if depth > MAX_CFG_PREDICATE_DEPTH {
        return false;
    }
    let expr = expr.trim();
    if expr == "test" {
        return true;
    }
    if let Some(inner) = expr
        .strip_prefix("all(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return split_top_level(inner)
            .iter()
            .any(|part| cfg_implies_test(part, depth + 1));
    }
    false
}

/// Module name declared by a `#[cfg(test)] mod <name>;` item head.
fn decl_module_name(head: &str) -> Option<String> {
    let mut tokens = head.split_whitespace();
    if !tokens.any(|token| token == "mod") {
        return None;
    }
    let name = tokens.next()?.trim_end_matches(';').trim();
    if name.is_empty() || name.len() > MAX_MODULE_NAME {
        return None;
    }
    Some(name.to_string())
}

/// True when `at` starts the keyword `else` and not a longer identifier.
fn starts_with_else(chars: &[char], at: usize) -> bool {
    let word = ['e', 'l', 's', 'e'];
    for (offset, letter) in word.iter().enumerate() {
        if chars.get(at + offset) != Some(letter) {
            return false;
        }
    }
    !chars
        .get(at + word.len())
        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
}

/// Token that continues the same element after a depth-0 `{ ... }` block, so a
/// gated `match` arm, macro argument or statement keeps its terminator.
fn is_continuation_char(c: char) -> bool {
    matches!(c, ';' | ',' | '.' | ')' | ']' | '?' | '+' | '*' | '&' | '|')
}

/// End of the element gated by a `#[cfg(test)]` attribute, plus the module name
/// when that element is a `mod <name>;` declaration. Scanning is depth-relative
/// to the attribute, which is what makes field attributes safe:
///
/// - `;` or `,` at depth 0 ends a statement, item, struct field or enum variant,
///   so `#[cfg(test)] field: AtomicBool,` stops on the field instead of running
///   on to the next `{`.
/// - `{` at depth 0 consumes its balanced block; only a continuation token (or
///   `else`) keeps the element open afterwards, so a trailing tail expression is
///   never swallowed into the gated scope.
/// - `}` or `)` at depth 0 means the enclosing scope ended first: the gated
///   element was a field or trailing expression and ends on the previous line.
///
/// Anything it cannot resolve is an error, and `split_scopes` then keeps the
/// whole file in the production scope, so a resolution failure can only make the
/// gate stricter.
fn gated_extent(
    chars: &[char],
    from: usize,
    limit: usize,
) -> Result<(usize, Option<String>), String> {
    let mut index = from;
    let mut depth = 0_usize;
    while index < limit {
        match chars[index] {
            '(' | '[' => depth = depth.checked_add(1).ok_or("depth overflow".to_string())?,
            ')' | ']' => {
                if depth == 0 {
                    return Ok((index.saturating_sub(1), None));
                }
                depth -= 1;
            }
            '}' if depth == 0 => return Ok((index.saturating_sub(1), None)),
            '{' if depth == 0 => {
                let Some(close) = matching_brace(chars, index) else {
                    return Err("no closing brace for the gated block".to_string());
                };
                let mut peek = close + 1;
                while chars.get(peek).is_some_and(|c| c.is_whitespace()) {
                    peek += 1;
                }
                if starts_with_else(chars, peek) {
                    index = peek + 4;
                    continue;
                }
                match chars.get(peek) {
                    Some(';') | Some(',') => {
                        let head: String = chars[from..=peek].iter().collect();
                        return Ok((peek, decl_module_name(&head)));
                    }
                    Some(c) if is_continuation_char(*c) => {
                        index = peek + 1;
                    }
                    _ => return Ok((close, None)),
                }
            }
            ';' | ',' if depth == 0 => {
                let head: String = chars[from..=index].iter().collect();
                return Ok((index, decl_module_name(&head)));
            }
            _ => {}
        }
        index += 1;
    }
    Err("no item head within the scan limit".to_string())
}

/// Workspace-relative directory that holds the body of `#[cfg(test)] mod <decl>;`
/// declared in `file`. Rust 2018 path rules: `mod.rs`/`lib.rs`/`main.rs` resolve
/// a child module next to the directory, every other file resolves it under a
/// directory named after the file.
#[must_use]
pub fn module_decl_prefix(file: &str, decl: &str) -> String {
    let dir = parent_dir(file);
    let stem = file
        .rsplit('/')
        .next()
        .and_then(|name| name.strip_suffix(".rs"))
        .unwrap_or("");
    let prefix = if matches!(stem, "mod" | "lib" | "main" | "") {
        dir.to_string()
    } else {
        match dir.is_empty() {
            true => stem.to_string(),
            false => format!("{dir}/{stem}"),
        }
    };
    match prefix.is_empty() {
        true => decl.to_string(),
        false => format!("{prefix}/{decl}"),
    }
}

fn parent_dir(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[..index],
        None => "",
    }
}

/// Workspace-relative path for an lcov `SF:` spelling.
#[must_use]
pub fn workspace_relative(path: &str) -> String {
    const ROOTS: [&str; 3] = ["crates", "apps", "xtask"];
    let normalized = path.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            parts.pop();
            continue;
        }
        parts.push(part);
    }
    if let Some(index) = parts.iter().position(|part| ROOTS.contains(part)) {
        return parts[index..].join("/");
    }
    parts.join("/")
}

/// True when `rel` is the module file or the directory of `<prefix>`.
#[must_use]
pub fn is_under_module(rel: &str, prefix: &str) -> bool {
    rel.strip_prefix(prefix)
        .is_some_and(|rest| rest == ".rs" || rest.starts_with('/'))
}

/// True when `line` falls in one of the sorted, non-overlapping `ranges`.
#[must_use]
pub fn in_ranges(ranges: &[(u32, u32)], line: u32) -> bool {
    let index = ranges.partition_point(|(_, end)| *end < line);
    ranges.get(index).is_some_and(|(start, _)| *start <= line)
}

/// `#[cfg(test)]` regions of one source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestScope {
    /// Inclusive 1-based line ranges, ascending and non-overlapping.
    pub ranges: Vec<(u32, u32)>,
    /// Names of `#[cfg(test)] mod <name>;` declarations whose body is elsewhere.
    pub decls: Vec<String>,
}

impl TestScope {
    fn push_range(&mut self, start: u32, end: u32) {
        let end = end.max(start);
        if let Some(last) = self.ranges.last_mut()
            && end >= last.0
            && start <= last.1.saturating_add(1)
        {
            last.1 = last.1.max(end);
            return;
        }
        self.ranges.push((start, end));
    }
}

/// Locate every `#[cfg(test)]` item in `source` (AGENTS 5.4: such code is test
/// scaffolding, not shipped code, so it must not be part of the gate
/// denominator, and its `assert!` failure strings are unreachable in a passing
/// run and therefore can never be covered).
pub fn scan_test_scope(path: &str, source: &str) -> Result<TestScope, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    if source.len() > MAX_SOURCE_BYTES {
        return Err(vec![format!(
            "{path}: source is {} bytes, limit {MAX_SOURCE_BYTES}",
            source.len()
        )]);
    }
    let masked = mask_non_code(source);
    let chars: Vec<char> = masked.chars().collect();
    let starts = line_starts(&masked);
    let mut scope = TestScope::default();
    let mut index = 0_usize;
    while index + 1 < chars.len() {
        if chars[index] != '#' || chars[index + 1] != '[' {
            index += 1;
            continue;
        }
        let Some(close) = matching_bracket(&chars, index + 1) else {
            errors.push(format!(
                "{path}: unterminated attribute at line {}",
                line_of(&starts, index)
            ));
            break;
        };
        let attr: String = chars[index + 2..close].iter().collect();
        let gated = attr
            .trim()
            .strip_prefix("cfg(")
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|body| cfg_implies_test(body, 0));
        if !gated {
            index = close + 1;
            continue;
        }
        let attr_line = line_of(&starts, index);
        let head_end = (close + 1 + MAX_ITEM_HEAD_CHARS).min(chars.len());
        let (end, decl) = match gated_extent(&chars, close + 1, head_end) {
            Ok(resolved) => resolved,
            Err(reason) => {
                errors.push(format!(
                    "{path}: cannot resolve the item gated by `#[cfg(test)]` at line {attr_line}: {reason}"
                ));
                break;
            }
        };
        if scope.ranges.len() >= MAX_TEST_RANGES {
            errors.push(format!(
                "{path}: more than {MAX_TEST_RANGES} cfg(test) items"
            ));
            break;
        }
        scope.push_range(attr_line, line_of(&starts, end));
        if let Some(decl) = decl {
            scope.decls.push(decl);
        }
        index = end + 1;
    }
    if errors.is_empty() {
        Ok(scope)
    } else {
        Err(errors)
    }
}

/// An lcov trace partitioned into shipped code and `#[cfg(test)]` scaffolding.
#[derive(Debug, Clone, Default)]
pub struct Scopes {
    /// Denominator of the release gate.
    pub production: Vec<FileCov>,
    /// Excluded from the gate, reported for transparency.
    pub test_code: Vec<FileCov>,
    /// Files whose source could not be read: kept in `production`, conservatively.
    pub unread_sources: Vec<String>,
    /// Files whose `#[cfg(test)]` regions could not be located: kept in
    /// `production`, conservatively.
    pub scope_errors: Vec<String>,
}

/// What the report must say about the split.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeNotes {
    pub test_code: Aggregate,
    pub unread_sources: Vec<String>,
    pub scope_errors: Vec<String>,
}

impl Scopes {
    #[must_use]
    pub fn notes(&self) -> ScopeNotes {
        let mut test_code = Aggregate::default();
        for file in &self.test_code {
            test_code.merge(file);
        }
        ScopeNotes {
            test_code,
            unread_sources: self.unread_sources.clone(),
            scope_errors: self.scope_errors.clone(),
        }
    }
}

/// Partition a trace by `#[cfg(test)]` scope. `read` resolves a workspace-
/// relative path to its current source; a `None` or a scan error keeps the
/// whole file in the production scope so the split can only ever raise, never
/// hide, a coverage gap.
#[must_use]
pub fn split_scopes(files: &[FileCov], read: &dyn Fn(&str) -> Option<String>) -> Scopes {
    let mut scopes = Scopes::default();
    let mut scanned: HashMap<String, TestScope> = HashMap::new();
    let mut module_prefixes: Vec<String> = Vec::new();

    for file in files {
        let rel = workspace_relative(&file.path);
        if scanned.contains_key(&rel) {
            continue;
        }
        let Some(source) = read(&rel) else {
            if !scopes.unread_sources.contains(&rel) {
                scopes.unread_sources.push(rel);
            }
            continue;
        };
        match scan_test_scope(&rel, &source) {
            Ok(scope) => {
                for decl in &scope.decls {
                    let prefix = module_decl_prefix(&rel, decl);
                    if !module_prefixes.contains(&prefix) {
                        module_prefixes.push(prefix);
                    }
                }
                scanned.insert(rel, scope);
            }
            Err(errors) => scopes.scope_errors.extend(errors),
        }
    }

    for file in files {
        let rel = workspace_relative(&file.path);
        if module_prefixes
            .iter()
            .any(|prefix| is_under_module(&rel, prefix))
        {
            scopes.test_code.push(file.clone());
            continue;
        }
        let Some(scope) = scanned.get(&rel).filter(|scope| !scope.ranges.is_empty()) else {
            scopes.production.push(file.clone());
            continue;
        };
        let mut prod_lines: Vec<(u32, u64)> = Vec::new();
        let mut test_lines: Vec<(u32, u64)> = Vec::new();
        for (line, hits) in &file.lines {
            if in_ranges(&scope.ranges, *line) {
                test_lines.push((*line, *hits));
            } else {
                prod_lines.push((*line, *hits));
            }
        }
        let mut prod_fns: Vec<(u32, u64)> = Vec::new();
        let mut test_fns: Vec<(u32, u64)> = Vec::new();
        for (start, hits) in &file.fns {
            if *start != 0 && in_ranges(&scope.ranges, *start) {
                test_fns.push((*start, *hits));
            } else {
                prod_fns.push((*start, *hits));
            }
        }
        if !prod_lines.is_empty() || !prod_fns.is_empty() {
            scopes.production.push(FileCov::from_records(
                file.path.clone(),
                prod_lines,
                prod_fns,
            ));
        }
        if !test_lines.is_empty() || !test_fns.is_empty() {
            scopes.test_code.push(FileCov::from_records(
                file.path.clone(),
                test_lines,
                test_fns,
            ));
        }
    }
    scopes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy_text() -> Policy {
        parse_policy(
            "min-lines 79\n\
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
        let lines: Vec<(u32, u64)> = (1..=u32::try_from(found).unwrap_or(u32::MAX))
            .map(|line| (line, if u64::from(line) <= hit { 1 } else { 0 }))
            .collect();
        FileCov::from_records(path.to_string(), lines, Vec::new())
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
    fn audit_reports_stale_exceptions_as_violations() {
        let audit = audit(&[file("crates/ps-a/src/lib.rs", 4, 4)], &policy_text());
        assert_eq!(audit.violations.len(), 1, "{:?}", audit.violations);
        assert!(audit.violations[0].contains("stale exception"));
        assert!(!audit.passed());
    }

    #[test]
    fn audit_accepts_an_excluded_crate_that_the_measuring_command_skips() {
        // `cargo xtask coverage` passes `--exclude` for every policy entry,
        // so the trace legitimately has no records for them.
        let policy = parse_policy("min-lines 82\nexclude-crate ps-bench benchmark harness\n")
            .expect("valid policy");
        let audit = audit(&[file("crates/ps-a/src/lib.rs", 4, 4)], &policy);
        assert!(audit.violations.is_empty(), "{:?}", audit.violations);
        assert_eq!(audit.excluded[0].label, "ps-bench");
        assert_eq!(audit.excluded[0].agg.files, 0);
    }

    #[test]
    fn render_report_quotes_the_generated_numbers() {
        let policy = policy_text();
        let files = vec![
            file("crates/ps-engine/src/lib.rs", 100, 90),
            file("apps/ps-bench/src/main.rs", 20, 0),
            file("crates/ps-x/bindings/src/lib.rs", 5, 0),
        ];
        let report = render_report(
            &audit(&files, &policy),
            &policy,
            "_tmp/coverage/lcov.info",
            &ScopeNotes::default(),
        );
        assert!(report.contains("`min-lines 79`"));
        assert!(report.contains("ps-engine"));
        assert!(report.contains("| `ps-bench` | 1 | 20 | 0 | 0.00% |"));
        assert!(report.contains("AGENTS 5.4 exceptions"));
        assert!(report.contains("zero-miss verdict: **FAIL**"));
        assert!(report.contains("_tmp/coverage/lcov.info"));
    }

    #[test]
    fn mask_non_code_blanks_delimiters_but_keeps_line_structure() {
        let source = r##"fn f() -> char {
    // } a brace in a line comment
    /* outer /* nested */ still } comment */
    let text = "a } \" { b";
    let raw = r#"raw } { text"#;
    let byte = b"byte }";
    let ch = '{';
    let life = identity::<'a>(x);
    ';'
}
"##;
        let masked = mask_non_code(source);
        assert_eq!(masked.len(), source.len());
        assert_eq!(masked.matches('\n').count(), source.matches('\n').count());
        assert_eq!(masked.matches('{').count(), 1);
        assert_eq!(masked.matches('}').count(), 1);
        assert!(masked.contains("identity::<'a>"), "lifetimes must survive");
    }

    #[test]
    fn scan_test_scope_stops_a_field_attribute_at_its_comma() {
        let source = r##"struct S {
    real: u8,
    #[cfg(test)]
    forced: std::sync::atomic::AtomicBool,
}
impl S {
    pub fn a(&self) -> u8 {
        self.real
    }
    pub fn b(&self) -> bool {
        true
    }
}
"##;
        let scope = scan_test_scope("s.rs", source).expect("scan");
        assert_eq!(scope.ranges, vec![(3, 4)]);
        assert!(scope.decls.is_empty());
        assert!(!in_ranges(&scope.ranges, 5));
        assert!(!in_ranges(&scope.ranges, 8));
    }

    #[test]
    fn scan_test_scope_spans_a_mod_block_without_recording_a_decl() {
        let source = r##"pub fn kept() -> bool {
    true
}
#[cfg(test)]
mod tests {
    #[test]
    fn t() {
        assert!(super::kept(), "message {0}");
    }
}
"##;
        let scope = scan_test_scope("m.rs", source).expect("scan");
        assert_eq!(scope.ranges, vec![(4, 10)]);
        assert!(scope.decls.is_empty());
        assert!(!in_ranges(&scope.ranges, 3));
    }

    #[test]
    fn scan_test_scope_records_a_module_declaration() {
        let source = "pub fn kept() {}\n#[cfg(test)]\nmod gated;\n";
        let scope = scan_test_scope("src/heavy.rs", source).expect("scan");
        assert_eq!(scope.ranges, vec![(2, 3)]);
        assert_eq!(scope.decls, vec!["gated".to_string()]);
    }

    #[test]
    fn scan_test_scope_gates_all_predicates_but_not_any_or_not() {
        let source = r##"#[cfg(all(test, unix))]
fn test_only() {}
#[cfg(any(test, feature = "extra"))]
fn shipped_for_tests_too() {}
#[cfg(not(test))]
fn shipped() {}
#[cfg(test)]
fn also_test_only() {}
"##;
        let scope = scan_test_scope("p.rs", source).expect("scan");
        assert_eq!(scope.ranges, vec![(1, 2), (7, 8)]);
    }

    #[test]
    fn scan_test_scope_keeps_a_tail_expression_out_of_a_gated_if() {
        let source = r##"fn f(c: bool) -> bool {
    #[cfg(test)]
    if c {
        return true;
    }
    probe();
    false
}
"##;
        let scope = scan_test_scope("t.rs", source).expect("scan");
        assert_eq!(scope.ranges, vec![(2, 5)]);
        assert!(!in_ranges(&scope.ranges, 6));
    }

    #[test]
    fn scan_test_scope_follows_an_else_chain_to_its_terminator() {
        let source = r##"fn f(c: bool) {
    #[cfg(test)]
    if c {
        a();
    } else {
        b();
    };
    probe();
}
"##;
        let scope = scan_test_scope("e.rs", source).expect("scan");
        assert_eq!(scope.ranges, vec![(2, 7)]);
        assert!(!in_ranges(&scope.ranges, 8));
    }

    #[test]
    fn scan_test_scope_rejects_unterminated_and_headless_attributes() {
        assert!(scan_test_scope("dangling.rs", "fn f() {}\n#[cfg(test)]\n").is_err());
        assert!(scan_test_scope("unterminated.rs", "#[cfg(test\nfn f() {}\n").is_err());
        let headless = format!("#[cfg(test)]{}", " ".repeat(MAX_ITEM_HEAD_CHARS + 8));
        assert!(scan_test_scope("headless.rs", &headless).is_err());
        assert!(scan_test_scope("unclosed.rs", "#[cfg(test)]\nmod gated {\nfn f() {}\n").is_err());
    }

    #[test]
    fn scan_test_scope_bounds_source_size_and_range_count() {
        let oversized = format!(
            "// {}\n#[cfg(test)]\nmod gated {{}}",
            "x".repeat(MAX_SOURCE_BYTES)
        );
        let errors = scan_test_scope("big.rs", &oversized).expect_err("oversized source");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("bytes"), "{}", errors[0]);
        let crowded: String = (0..=MAX_TEST_RANGES)
            .map(|index| format!("#[cfg(test)]\nconst C{index}: u8 = {index};\n\n"))
            .collect();
        let errors = scan_test_scope("many.rs", &crowded).expect_err("too many ranges");
        assert!(errors[0].contains("cfg(test) items"), "{}", errors[0]);
    }

    #[test]
    fn in_ranges_matches_boundaries_and_gaps() {
        let ranges = [(3_u32, 5_u32), (9_u32, 9_u32)];
        for line in [0, 1, 2, 6, 7, 8, 10, u32::MAX] {
            assert!(!in_ranges(&ranges, line), "line {line}");
        }
        for line in [3, 4, 5, 9] {
            assert!(in_ranges(&ranges, line), "line {line}");
        }
        assert!(!in_ranges(&[], 1));
    }

    #[test]
    fn workspace_relative_normalizes_every_sf_spelling() {
        assert_eq!(
            workspace_relative("/repo/crates/ps-engine/src/lib.rs"),
            "crates/ps-engine/src/lib.rs"
        );
        assert_eq!(
            workspace_relative("D:\\repo\\target\\llvm-cov\\xtask\\src\\main.rs"),
            "xtask/src/main.rs"
        );
        assert_eq!(workspace_relative("./a/../b.rs"), "b.rs");
        assert_eq!(workspace_relative(""), "");
    }

    #[test]
    fn is_under_module_matches_the_directory_and_the_exact_file() {
        assert!(is_under_module(
            "crates/a/src/tests/x.rs",
            "crates/a/src/tests"
        ));
        assert!(is_under_module(
            "crates/a/src/tests.rs",
            "crates/a/src/tests"
        ));
        assert!(!is_under_module(
            "crates/a/src/tests_x.rs",
            "crates/a/src/tests"
        ));
        assert!(!is_under_module(
            "crates/a/src/other/x.rs",
            "crates/a/src/tests"
        ));
    }

    #[test]
    fn module_decl_prefix_follows_rust_2018_path_rules() {
        assert_eq!(
            module_decl_prefix("crates/ps-engine/src/heavy.rs", "tests"),
            "crates/ps-engine/src/heavy/tests"
        );
        assert_eq!(
            module_decl_prefix("crates/ps-engine/src/lib.rs", "tests"),
            "crates/ps-engine/src/tests"
        );
        assert_eq!(
            module_decl_prefix("xtask/src/main.rs", "gated"),
            "xtask/src/gated"
        );
        assert_eq!(
            module_decl_prefix("crates/ps-x/src/gate/mod.rs", "tests"),
            "crates/ps-x/src/gate/tests"
        );
        assert_eq!(module_decl_prefix("loose.rs", "tests"), "loose/tests");
    }

    #[test]
    fn split_scopes_partitions_traces_and_stays_conservative() {
        let files = vec![
            FileCov::from_records(
                "crates/a/src/heavy.rs".to_string(),
                vec![(1, 5), (2, 0), (7, 0)],
                vec![(1, 5), (7, 0)],
            ),
            FileCov::from_records(
                "crates/a/src/heavy/gated.rs".to_string(),
                vec![(1, 0)],
                vec![(1, 0)],
            ),
            FileCov::from_records("crates/a/src/missing.rs".to_string(), vec![(1, 0)], vec![]),
            FileCov::from_records(
                "crates/a/src/plain.rs".to_string(),
                vec![(1, 0)],
                vec![(0, 0)],
            ),
        ];
        let read = |path: &str| -> Option<String> {
            match path {
                "crates/a/src/heavy.rs" => Some("\n#[cfg(test)]\nmod gated;\n".to_string()),
                "crates/a/src/heavy/gated.rs" => Some("#[cfg(test)]\nmod other;\n".to_string()),
                "crates/a/src/plain.rs" => Some("fn f() {}\n".to_string()),
                _ => None,
            }
        };
        let scopes = split_scopes(&files, &read);
        let production: Vec<&str> = scopes
            .production
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            production,
            vec![
                "crates/a/src/heavy.rs",
                "crates/a/src/missing.rs",
                "crates/a/src/plain.rs"
            ]
        );
        let heavy = &scopes.production[0];
        assert_eq!((heavy.found, heavy.hit), (2, 1));
        assert_eq!(heavy.missing, vec![7]);
        assert_eq!((heavy.fn_found, heavy.fn_hit), (2, 1));
        let test_code: Vec<&str> = scopes
            .test_code
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        assert_eq!(
            test_code,
            vec!["crates/a/src/heavy.rs", "crates/a/src/heavy/gated.rs"]
        );
        assert_eq!(scopes.unread_sources, vec!["crates/a/src/missing.rs"]);
        assert!(scopes.scope_errors.is_empty());
        let notes = scopes.notes();
        assert_eq!((notes.test_code.files, notes.test_code.found), (2, 2));
        assert_eq!(notes.unread_sources, vec!["crates/a/src/missing.rs"]);
        assert!(notes.scope_errors.is_empty());
    }

    #[test]
    fn split_scopes_keeps_unscannable_sources_in_production() {
        let files = vec![FileCov::from_records(
            "crates/a/src/broken.rs".to_string(),
            vec![(1, 0), (2, 0)],
            vec![(1, 0)],
        )];
        let scopes = split_scopes(&files, &|_| Some("#[cfg(test\n".to_string()));
        assert_eq!(scopes.production.len(), 1);
        assert_eq!(scopes.production[0].missing, vec![1, 2]);
        assert!(scopes.test_code.is_empty());
        assert_eq!(scopes.scope_errors.len(), 1);
    }

    #[test]
    fn uncovered_ranges_coalesces_gaps_and_skips_covered_lines() {
        let file = FileCov::from_records(
            "crates/a/src/lib.rs".to_string(),
            vec![(1, 0), (2, 0), (3, 5), (7, 0), (9, 0), (10, 0)],
            vec![(1, 0)],
        );
        assert_eq!(uncovered_ranges(&file), vec![(1, 2), (7, 7), (9, 10)]);
    }

    #[test]
    fn uncovered_ranges_is_empty_when_every_line_is_hit() {
        let file = FileCov::from_records(
            "crates/a/src/lib.rs".to_string(),
            vec![(1, 1), (2, 7)],
            vec![(1, 1)],
        );
        assert!(uncovered_ranges(&file).is_empty());
    }

    #[test]
    fn uncovered_ranges_stops_at_the_range_cap() {
        // Every other line uncovered, so no two gaps merge and the cap is the
        // only thing bounding the dump for a huge uncovered file.
        let last = MAX_UNCOVERED_RANGES * 2 + 2;
        let lines: Vec<(u32, u64)> = (1..=u32::try_from(last).unwrap_or(u32::MAX))
            .map(|line| {
                let hits = u64::from(line % 2 == 0);
                (line, hits)
            })
            .collect();
        let file = FileCov::from_records("crates/a/src/huge.rs".to_string(), lines, Vec::new());
        let ranges = uncovered_ranges(&file);
        assert_eq!(ranges.len(), MAX_UNCOVERED_RANGES);
        assert_eq!(ranges[0], (1, 1));
        let expected = u32::try_from(MAX_UNCOVERED_RANGES * 2 - 1).unwrap_or(u32::MAX);
        assert_eq!(ranges[MAX_UNCOVERED_RANGES - 1], (expected, expected));
    }

    #[test]
    fn render_uncovered_filters_by_path_and_renders_gaps() {
        let files = vec![
            FileCov::from_records(
                "D:\\repo\\crates\\ps-log\\src\\lib.rs".to_string(),
                vec![(4, 0), (5, 0), (6, 1)],
                vec![(4, 0)],
            ),
            FileCov::from_records(
                "crates/ps-exec/src/lib.rs".to_string(),
                vec![(2, 1)],
                vec![(2, 1)],
            ),
        ];
        let (text, matched) = render_uncovered(&files, "PS-LOG", 10);
        assert_eq!(matched, 1);
        assert!(text.contains("crates/ps-log/src/lib.rs"), "{text}");
        assert!(text.contains("(2 uncovered in 1 ranges)"), "{text}");
        assert!(text.contains("4-5 "), "{text}");
        assert!(!text.contains("ps-exec"), "{text}");
        let (empty, matched) = render_uncovered(&files, "no-such-crate", 10);
        assert!(empty.is_empty());
        assert_eq!(matched, 0);
    }

    #[test]
    fn render_uncovered_bounds_files_and_range_lists() {
        let wide: Vec<(u32, u64)> = (1..=200_u32)
            .map(|line| {
                let hits = u64::from(line % 2 == 0);
                (line, hits)
            })
            .collect();
        let mut files = vec![FileCov::from_records(
            "crates/a/src/wide.rs".to_string(),
            wide,
            Vec::new(),
        )];
        for index in 0..5 {
            files.push(FileCov::from_records(
                format!("crates/a/src/miss{index}.rs"),
                vec![(1, 0)],
                Vec::new(),
            ));
        }
        let (text, matched) = render_uncovered(&files, "crates/a", 3);
        assert_eq!(matched, 6, "all six files match, three are rendered");
        assert_eq!(text.matches("### ").count(), 3);
        assert!(
            text.contains("... 36 more ranges"),
            "100 gaps minus the 64 listed: {text}"
        );
    }
}
