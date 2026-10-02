//! exclude - matches user "排除位置" rules against scanned paths (v1.2 S26).
//!
//! Priority and semantics (S26): an exclude rule beats every scan rule. Rules
//! are canonicalized before construction, and case sensitivity follows the
//! platform (Windows/macOS case-insensitive, Linux case-sensitive). Separator
//! style is normalised so `D:/Work/target` and `D:\Work\target` are the same
//! rule.
//!
//! The engine owns this matcher as backend truth: full scans prune excluded
//! subtrees and watcher events are dropped before they can resurrect stale
//! rows. Matching uses already-built path components and never performs
//! `canonicalize()` per file on the scan/watcher hot path.
//!
//! Comparison keys are UTF-16 units on Windows and raw bytes on unix, so no
//! lossy conversion ever happens (AGENTS.md S34: never key identity off a
//! lossy string).

use std::path::{Component, Path, PathBuf};

/// Maximum number of live rules (mirrors `settings::MAX_EXCLUDE_DIRS`).
pub const MAX_RULES: usize = 64;

/// An immutable, canonicalized, bounded set of exclude rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exclusions {
    rules: Vec<Rule>,
    case_insensitive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    display: PathBuf,
    parts: Vec<Vec<u16>>,
}

impl Exclusions {
    /// Builds the matcher from raw settings strings. Relative or blank rules
    /// are dropped; anything past [`MAX_RULES`] is ignored (bounded input).
    pub fn new<I, S>(raw: I, case_insensitive: bool) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<Path>,
    {
        let mut rules: Vec<Rule> = Vec::new();
        for entry in raw {
            if rules.len() >= MAX_RULES {
                break;
            }
            let text = entry.as_ref();
            // Blank or relative input is dropped, never resolved against the
            // GUI process CWD (that would make the rule non-deterministic).
            if text.as_os_str().is_empty() || !text.is_absolute() {
                continue;
            }
            // `text` is absolute, and canonicalize()/path::absolute() both
            // return an absolute path, so `parts` always holds at least the
            // root component - a rule can therefore never match "everything".
            let display = canonical(text);
            let parts = parts_of(&display, case_insensitive);
            let dup = rules.iter().any(|kept| kept.parts == parts);
            if !dup {
                rules.push(Rule { display, parts });
            }
        }
        Self {
            rules,
            case_insensitive,
        }
    }

    /// True when there is nothing to filter (fast path for the hot query loop).
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Canonical rule paths, in settings order (for the Settings list).
    pub fn rules(&self) -> Vec<PathBuf> {
        self.rules.iter().map(|rule| rule.display.clone()).collect()
    }

    /// Index of the first rule that covers `path` (S26 shows the owning rule).
    pub fn matching(&self, path: &Path) -> Option<usize> {
        let parts = self.matching_parts(path);
        self.rules
            .iter()
            .position(|rule| is_prefix(&rule.parts, &parts))
    }

    /// Component keys for a live path without touching the filesystem.
    ///
    /// Rules are canonicalized once at construction. Scan/watcher paths are
    /// real enumerated paths; textual verbatim stripping is sufficient and
    /// keeps matching allocation- and I/O-bounded.
    fn matching_parts(&self, path: &Path) -> Vec<Vec<u16>> {
        parts_of(&strip_verbatim(path), self.case_insensitive)
    }

    /// Whether a result path must be hidden.
    pub fn is_excluded(&self, path: &Path) -> bool {
        self.matching(path).is_some()
    }

    /// True when `rule` lives inside (or at) `root` - S26 "排除目录可显示命中
    /// 上级扫描根关系".
    pub fn rule_under_root(&self, rule: &Path, root: &Path) -> bool {
        let rule_parts = parts_of(&canonical(rule), self.case_insensitive);
        let root_parts = parts_of(&canonical(root), self.case_insensitive);
        is_prefix(&root_parts, &rule_parts)
    }
}

/// Resolves a path for comparison: canonicalize when possible (removes `.\`,
/// `..`, symlinks and the Windows `\\?\` verbatim prefix), else make it
/// absolute textually. Non-existent rules stay usable.
pub fn canonical(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(resolved) => strip_verbatim(&resolved),
        Err(_) => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// Drops the Windows verbatim prefix so `\\?\C:\Work` compares equal to
/// `C:\Work`. UNC becomes `\\server\share`.
pub fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.as_os_str();
    let units: Vec<u16> = wide_units(text);
    let verbatim = matches!(units.as_slice(), [a, b, c, d, ..]
        if *a == b'\\' as u16 && *b == b'\\' as u16 && *c == b'?' as u16 && *d == b'\\' as u16);
    if !verbatim {
        return path.to_path_buf();
    }
    if units.len() == 4 {
        return path.to_path_buf();
    }
    let rest = &units[4..];
    // `\\?\C:\...` -> `C:\...`; `\\?\UNC\server\share\...` -> `\\server\share\...`
    // Only the literal `UNC\` marker is a network path: a drive-letter root
    // must come back as `C:\...`, otherwise the same path would canonicalize
    // into two different component shapes depending on whether it exists.
    let rebuilt: Vec<u16> = if is_unc_marker(rest) {
        let mut out = vec![b'\\' as u16, b'\\' as u16];
        out.extend_from_slice(&rest[4..]);
        out
    } else {
        rest.to_vec()
    };
    PathBuf::from(from_wide(&rebuilt))
}

/// True for the `UNC\` marker that `\\?\UNC\server\share` writes after the
/// verbatim prefix. Case-folded because a hand-typed rule may say `unc`.
fn is_unc_marker(rest: &[u16]) -> bool {
    let marker = [b'U' as u16, b'N' as u16, b'C' as u16, b'\\' as u16];
    rest.len() >= marker.len()
        && rest[..marker.len()]
            .iter()
            .zip(marker)
            .all(|(unit, want)| fold_ascii_lower(*unit) == fold_ascii_lower(want))
}

/// ASCII case-fold constants used by `normalize`. Patterns cannot carry `as`
/// casts, so the fold is spelled out with named constants instead.
const ASCII_UPPER_A: u16 = 0x41;
const ASCII_UPPER_Z: u16 = 0x5A;
const ASCII_CASE_DELTA: u16 = 0x20;

/// Folds one ASCII upper unit to lower; non-ASCII units pass through.
fn fold_ascii_lower(unit: u16) -> u16 {
    if (ASCII_UPPER_A..=ASCII_UPPER_Z).contains(&unit) {
        unit + ASCII_CASE_DELTA
    } else {
        unit
    }
}

/// Component-wise comparison keys (separator-normalised, case-folded when the
/// platform asks for it). Drive/root components keep their trailing separator,
/// which is fine because both sides go through the same canonicalizer.
pub fn parts_of(path: &Path, case_insensitive: bool) -> Vec<Vec<u16>> {
    path.components()
        .map(|component| component_key(component, case_insensitive))
        .collect()
}

fn component_key(component: Component<'_>, case_insensitive: bool) -> Vec<u16> {
    let text = match component {
        Component::Prefix(prefix) => PathBuf::from(prefix.as_os_str()),
        other => PathBuf::from(other.as_os_str()),
    };
    normalize(text.as_os_str(), case_insensitive)
}

/// Normalizes one OS string into comparable units.
pub fn normalize(text: &std::ffi::OsStr, case_insensitive: bool) -> Vec<u16> {
    let mut units = wide_units(text);
    for unit in &mut units {
        if *unit == b'/' as u16 {
            *unit = b'\\' as u16;
        } else if case_insensitive {
            *unit = fold_ascii_lower(*unit);
        }
    }
    units
}

/// `needle` is a component-wise prefix of `hay` (equal counts as covered).
fn is_prefix(needle: &[Vec<u16>], hay: &[Vec<u16>]) -> bool {
    needle.len() <= hay.len() && needle.iter().zip(hay.iter()).all(|(a, b)| a == b)
}

#[cfg(windows)]
fn wide_units(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().collect()
}

#[cfg(windows)]
fn from_wide(units: &[u16]) -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(units)
}

#[cfg(unix)]
fn wide_units(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::unix::ffi::OsStrExt;
    text.as_bytes()
        .iter()
        .map(|byte| u16::from(*byte))
        .collect()
}

#[cfg(unix)]
fn from_wide(units: &[u16]) -> std::ffi::OsString {
    let bytes: Vec<u8> = units.iter().map(|unit| *unit as u8).collect();
    std::os::unix::ffi::OsStringExt::from_vec(bytes)
}

#[cfg(not(any(windows, unix)))]
fn wide_units(text: &std::ffi::OsStr) -> Vec<u16> {
    text.to_string_lossy().encode_utf16().collect()
}

#[cfg(not(any(windows, unix)))]
fn from_wide(units: &[u16]) -> std::ffi::OsString {
    String::from_utf16_lossy(units).into()
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::fs;

    /// Repo-internal tmp for tests (AGENTS.md 15): `<repo>/_tmp/tests/ps-gui/`.
    fn tmp_path(leaf: &str) -> PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(2).expect("workspace root");
        root.join("_tmp").join("tests").join("ps-gui").join(leaf)
    }

    fn text(path: &Path) -> String {
        path.as_os_str().to_string_lossy().into_owned()
    }

    #[test]
    fn a_rule_covers_itself_and_its_descendants_only() {
        let base = tmp_path("exclude-tree");
        let _ = fs::remove_dir_all(&base);
        let work = base.join("work");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(base.join("workx")).unwrap();
        let rules = Exclusions::new([work.as_path()], cfg!(windows));
        assert_eq!(rules.rules().len(), 1);
        assert!(!rules.is_empty());
        assert!(rules.is_excluded(&work));
        assert!(rules.is_excluded(&work.join("note.txt")));
        assert!(rules.is_excluded(&work.join("deep").join("a.rs")));
        // A sibling whose name merely starts with the rule name stays visible.
        assert!(!rules.is_excluded(&base.join("workx").join("a.rs")));
        assert!(!rules.is_excluded(&base));
        assert_eq!(rules.matching(&work.join("note.txt")), Some(0));
        assert_eq!(rules.matching(&base.join("other.txt")), None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn canonical_strips_verbatim_and_is_idempotent() {
        let dir = tmp_path("exclude-canonical");
        fs::create_dir_all(&dir).unwrap();
        let once = canonical(&dir);
        assert_eq!(canonical(&once), once);
        assert!(
            !text(&once).starts_with(r"\\?\"),
            "verbatim prefix leaked into a comparison key: {}",
            text(&once)
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_drive_form_canonicalizes_like_the_plain_form() {
        // Regression: `\\?\C:\x` used to come back as `\\C:\x`, so the same
        // directory produced two different keys depending on whether it exists.
        let dir = tmp_path("exclude-verbatim");
        fs::create_dir_all(&dir).unwrap();
        let plain = canonical(&dir);
        let verbatim = strip_verbatim(&PathBuf::from(format!(r"\\?\{}", text(&plain))));
        assert_eq!(verbatim, plain);
        assert!(!text(&verbatim).starts_with(r"\\"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn strip_verbatim_covers_drive_unc_and_malformed_forms() {
        let cases: &[(&str, &str)] = &[
            (r"C:\Work", r"C:\Work"),
            (r"\\?\C:\Work", r"C:\Work"),
            (r"\\?\c:\Work", r"c:\Work"),
            (r"\\?\UNC\server\share\x", r"\\server\share\x"),
            (r"\\?\unc\server\share", r"\\server\share"),
            (r"\\?\UNc\host\pub", r"\\host\pub"),
            (r"\\?\", r"\\?\"),
            (r"\\?\x", r"x"),
            (r"\\?\x\y", r"x\y"),
            ("", ""),
        ];
        for (input, want) in cases {
            let got = strip_verbatim(Path::new(input));
            assert_eq!(text(&got), *want, "input {input:?}");
        }
    }

    #[test]
    fn missing_rules_stay_usable_and_case_follows_the_flag() {
        // Nothing here exists on disk, so both sides use the textual fallback.
        let ghost = tmp_path("exclude-ghost-missing");
        assert!(!ghost.exists());
        let rule = ghost.join("Target");
        let probe = ghost.join("target").join("file.txt");
        let folded = Exclusions::new([rule.as_path()], true);
        assert!(folded.is_excluded(&probe));
        let exact = Exclusions::new([rule.as_path()], false);
        assert!(!exact.is_excluded(&probe));
        assert!(exact.is_excluded(&ghost.join("Target").join("file.txt")));
    }

    #[test]
    fn relative_blank_and_duplicate_rules_are_dropped() {
        let empty = Exclusions::new(["", "   ", "."], true);
        assert!(empty.is_empty());
        assert!(empty.rules().is_empty());
        // A dropped rule must never degrade into "exclude everything".
        assert!(!empty.is_excluded(Path::new("/somewhere/over/the/rainbow")));
        let ghost = tmp_path("exclude-dupe").join("Dup");
        let dupe = Exclusions::new([ghost.as_path(), ghost.as_path(), Path::new("")], true);
        assert_eq!(dupe.rules().len(), 1);
    }

    #[test]
    fn rule_count_stops_at_the_hard_bound() {
        let ghost = tmp_path("exclude-bounded");
        let bounds = [
            (MAX_RULES - 1, MAX_RULES - 1),
            (MAX_RULES, MAX_RULES),
            (MAX_RULES + 1, MAX_RULES),
            (MAX_RULES * 2, MAX_RULES),
        ];
        for (count, want) in bounds {
            let raw: Vec<PathBuf> = (0..count).map(|i| ghost.join(format!("r{i}"))).collect();
            let set = Exclusions::new(&raw, cfg!(windows));
            assert_eq!(set.rules().len(), want, "input count {count}");
        }
    }

    #[test]
    fn matching_reports_the_first_owning_rule() {
        let ghost = tmp_path("exclude-order");
        let inner = ghost.join("A");
        let rules = Exclusions::new([inner.as_path(), ghost.as_path()], true);
        assert_eq!(rules.matching(&inner.join("x.txt")), Some(0));
        assert_eq!(rules.matching(&ghost.join("B").join("y.txt")), Some(1));
        assert_eq!(
            rules.matching(&tmp_path("excludeelsewhere").join("z")),
            None
        );
        let listed = rules.rules();
        assert_eq!(listed.len(), 2);
        assert_eq!(canonical(&listed[0]), canonical(&inner));
    }

    #[test]
    fn rule_under_root_shows_the_scan_root_relationship() {
        let base = tmp_path("exclude-roots");
        let _ = fs::remove_dir_all(&base);
        let root = base.join("scan");
        let rule = root.join("node_modules");
        fs::create_dir_all(&rule).unwrap();
        let set = Exclusions::new([rule.as_path()], cfg!(windows));
        assert!(set.rule_under_root(&rule, &root));
        assert!(set.rule_under_root(&rule, &base));
        assert!(!set.rule_under_root(&root, &rule));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn normalize_folds_separators_and_ascii_case() {
        assert_eq!(
            normalize(OsStr::new("Work/Target"), false),
            normalize(OsStr::new(r"Work\Target"), false)
        );
        assert_eq!(
            normalize(OsStr::new("WORK"), true),
            normalize(OsStr::new("work"), false)
        );
        assert_ne!(
            normalize(OsStr::new("Work"), true),
            normalize(OsStr::new("Work"), false)
        );
        assert!(normalize(OsStr::new(""), false).is_empty());
        // Non-ASCII units pass the fold untouched.
        assert_eq!(normalize(OsStr::new("\u{4e2d}"), true).len(), 1);
    }

    #[test]
    fn parts_of_keeps_every_component_of_an_absolute_path() {
        let shallow = parts_of(Path::new("/a/b"), true);
        assert!(shallow.len() >= 2);
        assert_eq!(parts_of(Path::new("/a/b/c"), true).len(), shallow.len() + 1);
        assert!(parts_of(Path::new(""), true).is_empty());
        // Separator style must not create or destroy components.
        assert_eq!(
            parts_of(Path::new("/a/b"), false).len(),
            parts_of(Path::new("/a/b"), true).len()
        );
    }

    #[test]
    fn ascii_fold_leaves_otherwise_legal_text_alone() {
        assert_eq!(fold_ascii_lower(u16::from(b'A')), u16::from(b'a'));
        assert_eq!(fold_ascii_lower(u16::from(b'Z')), u16::from(b'z'));
        assert_eq!(fold_ascii_lower(u16::from(b'a')), u16::from(b'a'));
        assert_eq!(fold_ascii_lower(u16::from(b'0')), u16::from(b'0'));
        assert_eq!(fold_ascii_lower(0x4e2d), 0x4e2d);
    }
}
