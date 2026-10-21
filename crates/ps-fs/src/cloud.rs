//! cloud - durable guard that keeps every lane away from a cloud-sync folder.
//!
//! Why a path rule and not an attribute test: the online-only placeholder bits
//! ([`crate::is_online_only_attributes`]) only cover files the provider has not
//! materialised. A OneDrive item the user pinned with "Always keep on this
//! device" carries no such flag, and a single read of it still counts as a
//! background process using the user's cloud account - which the standing
//! test-environment ruling (2026-10-20) forbids outright, for daemons, the CLI,
//! the GUI, tests and dev scripts alike. So the exclusion happens on the path,
//! before any open, and it survives settings edits because the rules are pinned
//! inside the backend's own [`Exclusions`] rather than stored as user input.
//!
//! Detection is bounded and content-free: it reads a fixed handful of
//! environment variables the OneDrive client publishes for the user session,
//! plus the default per-account folder under the user profile. No directory
//! walk, no network access, no registry enumeration; the whole guard is at most
//! [`MAX_SYNC_ROOTS`] canonicalized prefixes.
//!
//! Known residual gap, stated honestly: a sync root that is *neither* exported
//! through those variables *nor* named `<profile>\OneDrive` is invisible here
//! (OneDrive only guarantees the variables for a normally started client). Such
//! a location must be added to the user exclude list; the daemon logs what it
//! detected at startup so the operator can see the guard's view.

use std::path::{Path, PathBuf};

use crate::exclude::Exclusions;

/// Environment variables the OneDrive sync client publishes per account:
/// `OneDrive` (active account), `OneDriveConsumer` (personal),
/// `OneDriveCommercial` (work/school). Absent or blank means no account of
/// that kind, which is the normal case off Windows.
pub const ONEDRIVE_ENV_VARS: [&str; 3] = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"];

/// Hard cap on detected roots: the variables above plus the profile default.
/// Anything beyond that is a misconfiguration, and an unbounded rule list would
/// defeat the bounded-work rule (AGENTS 1).
pub const MAX_SYNC_ROOTS: usize = ONEDRIVE_ENV_VARS.len() + 1;

/// User-profile folder name OneDrive creates for the personal account. The
/// commercial account appends the organisation name (`OneDrive - Contoso`),
/// which cannot be guessed, so it relies on `OneDriveCommercial` instead.
pub const PROFILE_ONEDRIVE_FOLDER: &str = "OneDrive";

/// Immutable set of paths that must never be scanned, opened or previewed.
///
/// Wraps [`Exclusions`] so the guard inherits the canonicalizing,
/// case-per-platform, component-wise prefix matcher that the scanner already
/// uses - one implementation of "is this path below that path", no drift
/// between the guard and the scan prune.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudGuard {
    inner: Exclusions,
}

impl CloudGuard {
    /// Builds the guard from the live process environment.
    #[must_use]
    pub fn detect() -> Self {
        Self::from_paths(sync_root_candidates())
    }

    /// Builds the guard from explicit roots (tests, future config override).
    #[must_use]
    pub fn from_paths<I>(roots: I) -> Self
    where
        I: IntoIterator<Item = PathBuf>,
    {
        Self {
            inner: Exclusions::with_pinned(Vec::<PathBuf>::new(), roots, cfg!(windows)),
        }
    }

    /// True when `path` is the sync root itself or lives below it.
    #[must_use]
    pub fn is_excluded(&self, path: &Path) -> bool {
        self.inner.is_pinned(path)
    }

    /// The sync root that covers `path`, when there is one. Naming the owning
    /// root is what turns a silent "no results" into an explainable refusal.
    #[must_use]
    pub fn violation(&self, path: &Path) -> Option<PathBuf> {
        // Refuse first, resolve never. The textual pass does no filesystem I/O,
        // so a protected name is refused without the guard itself querying the
        // path it is refusing - one metadata round trip on a sync root is one
        // too many under the standing ruling. Only a path that passes that pass
        // pays the bounded ancestor walk, which is what also sees an alias
        // (symlink/junction) pointing into a protected tree.
        self.inner
            .pinned_covering(path)
            .or_else(|| self.inner.pinned_covering_after_resolve(path))
    }

    /// The guard as an exclude policy, so a caller can pin it straight into
    /// [`ScanLimits`]`exclusions` and get exactly the prune the engine applies.
    #[must_use]
    pub fn policy(&self) -> Exclusions {
        self.inner.clone()
    }
    /// True when no cloud-sync root was detected (fast path for callers that
    /// check per entry).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// The detected roots, canonicalized (startup log, doctor, Settings view).
    #[must_use]
    pub fn roots(&self) -> Vec<PathBuf> {
        self.inner.pinned_rules()
    }
}

/// Candidate cloud-sync roots for this process, in detection order and capped
/// at [`MAX_SYNC_ROOTS`]. Duplicates collapse through the matcher, so a machine
/// whose personal account is also the active one yields one rule.
#[must_use]
pub fn sync_root_candidates() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for name in ONEDRIVE_ENV_VARS {
        if candidates.len() >= MAX_SYNC_ROOTS {
            break;
        }
        push_absolute(&mut candidates, std::env::var_os(name).as_deref());
    }
    if candidates.len() < MAX_SYNC_ROOTS {
        let profile = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .filter(|profile| profile.is_absolute());
        if let Some(profile) = profile {
            candidates.push(profile.join(PROFILE_ONEDRIVE_FOLDER));
        }
    }
    candidates
}

/// Keeps only a usable absolute directory path from an environment variable.
/// Blank, relative and whitespace-only values are dropped: a relative rule
/// would resolve against whatever CWD the daemon happens to run in.
fn push_absolute(candidates: &mut Vec<PathBuf>, value: Option<&std::ffi::OsStr>) {
    let Some(value) = value else { return };
    let path = PathBuf::from(value);
    if path.is_absolute() {
        candidates.push(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScanLimits, scan_tree};
    use std::ffi::OsStr;
    use std::fs;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    /// Repo-internal tmp (AGENTS 15): `<repo>/_tmp/tests/ps-fs/cloud-guard/`.
    fn tmp_path(leaf: &str) -> PathBuf {
        let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = crate_dir.ancestors().nth(2).expect("workspace root");
        let path = root.join("_tmp").join("tests").join("ps-fs").join(leaf);
        let _ = fs::remove_dir_all(&path);
        path
    }

    /// Records what a scan was actually allowed to see.
    #[derive(Default)]
    struct Collector {
        paths: Mutex<Vec<PathBuf>>,
    }

    impl crate::ScanVisitor for Collector {
        fn visit(&mut self, file: &crate::ScannedFile) -> bool {
            self.paths
                .lock()
                .expect("collector lock")
                .push(file.path.clone());
            true
        }
    }

    #[test]
    fn push_absolute_keeps_only_usable_absolute_values() {
        let absolute = std::env::current_dir().expect("cwd is absolute");
        let mut out: Vec<PathBuf> = Vec::new();
        push_absolute(&mut out, None);
        assert!(out.is_empty(), "a missing variable contributes nothing");
        push_absolute(&mut out, Some(OsStr::new("")));
        push_absolute(&mut out, Some(OsStr::new("relative/OneDrive")));
        assert!(
            out.is_empty(),
            "blank and relative values must never become rules"
        );
        push_absolute(&mut out, Some(absolute.as_os_str()));
        assert_eq!(out, vec![absolute]);
    }

    #[test]
    fn sync_root_candidates_are_absolute_and_bounded() {
        let candidates = sync_root_candidates();
        assert!(
            candidates.len() <= MAX_SYNC_ROOTS,
            "detection must stay bounded: {candidates:?}"
        );
        for candidate in &candidates {
            assert!(
                candidate.is_absolute(),
                "candidate must be absolute: {}",
                candidate.display()
            );
        }
        // Whatever the machine reports through the active-account variable must
        // be a candidate: that variable is the guard's primary evidence.
        let active = std::env::var_os(ONEDRIVE_ENV_VARS[0]).map(PathBuf::from);
        if let Some(active) = active.filter(|value| value.is_absolute()) {
            assert!(
                candidates.contains(&active),
                "the active account root must be a candidate: {candidates:?}"
            );
        }
    }

    #[test]
    fn detect_is_total_and_reports_only_absolute_roots() {
        let guard = CloudGuard::detect();
        let roots = guard.roots();
        assert!(roots.len() <= MAX_SYNC_ROOTS, "{roots:?}");
        assert!(
            roots.iter().all(|root| root.is_absolute()),
            "{roots:?} must all be absolute"
        );
    }

    #[test]
    fn an_empty_guard_protects_nothing() {
        let guard = CloudGuard::from_paths(Vec::<PathBuf>::new());
        assert!(guard.is_empty());
        assert!(guard.roots().is_empty());
        assert!(!guard.is_excluded(Path::new("/anywhere")));
        assert!(guard.violation(Path::new("/anywhere")).is_none());
    }

    #[test]
    fn a_parent_component_in_a_named_path_is_still_a_violation() {
        // The guard is the last line of defence for a path a client names
        // itself, so walking out of a folder and back in must not read as a
        // different subtree: `Pictures\..\Sync\a.jpg` is inside the sync root.
        let base = tmp_path("guard-parent");
        let cloud = base.join("OneDrive");
        let photos = base.join("Pictures");
        fs::create_dir_all(&cloud).expect("create cloud");
        fs::create_dir_all(&photos).expect("create photos");
        let guard = CloudGuard::from_paths([cloud.clone()]);
        let sneak = photos.join("..").join("OneDrive").join("a.jpg");
        assert!(
            guard.is_excluded(&sneak),
            "the prune must collapse `..`: {}",
            sneak.display()
        );
        assert_eq!(guard.violation(&sneak).as_deref(), Some(cloud.as_path()));
        fs::remove_dir_all(&base).expect("clean tmp");
    }

    #[test]
    fn a_protected_name_is_refused_without_resolving_it() {
        // Nothing behind these names exists on disk, so coverage can only come
        // from the path text. That is the point: the refusal lane must not
        // resolve, stat or open a component of a request it is about to refuse.
        let anchor = std::env::current_dir().expect("cwd");
        let missing = anchor.join("_tmp").join("tests").join("guard-unresolved");
        let guard = CloudGuard::from_paths([missing.clone()]);
        assert_eq!(guard.roots().len(), 1, "{:?}", guard.roots());
        let named = missing.join("Camera").join("a.jpg");
        assert!(guard.is_excluded(&named), "{}", named.display());
        assert_eq!(guard.violation(&named).as_deref(), Some(missing.as_path()));
    }

    #[cfg(windows)]
    #[test]
    fn an_alias_into_the_sync_root_is_still_a_violation() {
        // A scan never follows a reparse point, so such a path reaches the
        // engine only when a client names it itself. The textual pass cannot see
        // through the link; the bounded resolve pass must.
        let base = tmp_path("guard-alias");
        let cloud = base.join("OneDrive");
        let outside = base.join("outside");
        fs::create_dir_all(&cloud).expect("create cloud");
        fs::create_dir_all(&outside).expect("create outside");
        let link = outside.join("link");
        if std::os::windows::fs::symlink_dir(&cloud, &link).is_err() {
            eprintln!("skip: cannot create a directory symlink on this host");
            fs::remove_dir_all(&base).expect("clean tmp");
            return;
        }
        let guard = CloudGuard::from_paths([cloud.clone()]);
        let named = link.join("a.jpg");
        assert!(
            !guard.is_excluded(&named),
            "the textual prune sees an unrelated subtree: {}",
            named.display()
        );
        assert_eq!(
            guard.violation(&named).as_deref(),
            Some(cloud.as_path()),
            "the resolve pass must see through the alias: {}",
            named.display()
        );
        fs::remove_dir_all(&base).expect("clean tmp");
    }

    #[test]
    fn the_root_and_every_descendant_are_protected_but_siblings_are_not() {
        let base = tmp_path("guard-tree");
        let cloud = base.join("OneDrive");
        fs::create_dir_all(cloud.join("Pictures")).expect("create cloud");
        fs::create_dir_all(base.join("OneDriveBackup")).expect("create sibling");
        let guard = CloudGuard::from_paths([cloud.clone()]);
        assert!(!guard.is_empty());
        assert!(
            guard.is_excluded(&cloud),
            "the sync root itself is protected"
        );
        assert!(guard.is_excluded(&cloud.join("Pictures").join("DSC00943.JPG")));
        assert!(
            !guard.is_excluded(&base.join("OneDriveBackup").join("a.txt")),
            "a sibling whose name merely starts with the root name stays visible"
        );
        assert!(
            !guard.is_excluded(&base),
            "the parent of a sync root is not protected"
        );
        fs::remove_dir_all(&base).expect("clean tmp");
    }

    #[test]
    fn violation_names_the_owning_sync_root() {
        let base = tmp_path("guard-owning");
        let personal = base.join("OneDrive");
        let work = base.join("OneDrive - Contoso");
        fs::create_dir_all(&personal).expect("create personal");
        fs::create_dir_all(&work).expect("create work");
        let guard = CloudGuard::from_paths([personal.clone(), work.clone()]);
        assert_eq!(
            guard.violation(&work.join("a.docx")).as_deref(),
            Some(work.as_path())
        );
        assert_eq!(
            guard.violation(&personal.join("b.jpg")).as_deref(),
            Some(personal.as_path())
        );
        assert_eq!(guard.violation(&base.join("c.txt")), None);
        fs::remove_dir_all(&base).expect("clean tmp");
    }

    #[test]
    fn duplicate_candidates_collapse_into_one_rule() {
        let base = tmp_path("guard-dup");
        let cloud = base.join("OneDrive");
        fs::create_dir_all(&cloud).expect("create cloud");
        // The active account and the personal account are normally the same
        // folder; reporting it twice would make the startup log lie about it.
        let guard = CloudGuard::from_paths([cloud.clone(), cloud.clone()]);
        assert_eq!(guard.roots().len(), 1, "{:?}", guard.roots());
        fs::remove_dir_all(&base).expect("clean tmp");
    }

    #[test]
    fn pinned_relative_or_blank_candidates_protect_nothing() {
        let guard = CloudGuard::from_paths([PathBuf::from("OneDrive"), PathBuf::new()]);
        assert!(guard.roots().is_empty(), "{:?}", guard.roots());
        assert!(guard.is_empty());
    }

    #[test]
    fn the_policy_from_the_guard_prunes_a_real_scan() {
        // Real filesystem, real scanner: the guarantee is that nothing below a
        // sync root is ever enumerated (and therefore never opened), not merely
        // that a string compare says "excluded".
        let base = tmp_path("guard-scan");
        let cloud = base.join("OneDrive");
        let local = base.join("Pictures");
        fs::create_dir_all(cloud.join("Pictures")).expect("create cloud");
        fs::create_dir_all(&local).expect("create local");
        fs::write(cloud.join("Pictures").join("private.jpg"), b"cloud").expect("write cloud");
        fs::write(local.join("keep.jpg"), b"local").expect("write local");
        let guard = CloudGuard::from_paths([cloud.clone()]);
        let limits = ScanLimits {
            exclusions: Arc::new(guard.policy()),
            ..ScanLimits::default()
        };

        let mut blocked = Collector::default();
        scan_tree(&cloud, &limits, &mut blocked).expect("scan the protected root");
        assert!(
            blocked.paths.lock().expect("lock").is_empty(),
            "a sync root must enumerate no files at all"
        );

        let mut open = Collector::default();
        let summary = scan_tree(&base, &limits, &mut open).expect("scan the parent");
        let seen: Vec<String> = open
            .paths
            .lock()
            .expect("lock")
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(summary.files_visited, 1, "{seen:?}");
        assert!(
            seen.iter().any(|path| path.ends_with("keep.jpg")),
            "outside the sync root the scan is unaffected: {seen:?}"
        );
        assert!(
            !seen.iter().any(|path| path.contains("OneDrive")),
            "the protected subtree must not leak into a parent scan: {seen:?}"
        );
        fs::remove_dir_all(&base).expect("clean tmp");
    }
}
