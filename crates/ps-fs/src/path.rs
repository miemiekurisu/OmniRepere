//! Windows long-path boundary forms (authority doc §74 "long path").
//!
//! Windows Win32 `W` APIs cap file paths at `MAX_PATH` unless the path
//! carries the verbatim prefix `\\?\` (drive) or `\\?\UNC\` (share).
//! Shell/Explorer APIs, by contrast, do *not* accept the verbatim prefix.
//! [`WinPath`] is the single tested conversion point between the stored
//! user-facing path and each OS boundary — instead of ad-hoc `encode_wide`
//! spread across every FFI site:
//!
//! ```text
//! filesystem:  C:\a\b        -> \\?\C:\a\b
//!              \\srv\sh\b    -> \\?\UNC\srv\sh\b
//! shell:       \\?\C:\a\b    -> C:\a\b        (verbatim stripped)
//! display:     shell form as user-facing text
//! ```
//!
//! Off Windows every form is the identity, so the module is portable and
//! its shared tests run on every host OS.

use std::path::{Component, Path, PathBuf, Prefix};

/// A path together with its boundary-form conversions (doc §74).
///
/// The stored value is the user-facing path (what the index/database keep).
/// `for_filesystem()` yields the verbatim Win32 form, `for_shell()` the
/// Explorer form, and `display()` the lossy textual form.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WinPath {
    path: PathBuf,
}

impl WinPath {
    /// Wraps a user-facing path without touching it.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The original user-facing path.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        &self.path
    }

    /// Filesystem/Win32-boundary form: verbatim on Windows, identity
    /// elsewhere. Idempotent for already-verbatim and device (`\\.\`) paths.
    #[must_use]
    pub fn for_filesystem(&self) -> PathBuf {
        to_verbatim(&self.path)
    }

    /// Shell/Explorer form: never carries the verbatim prefix.
    #[must_use]
    pub fn for_shell(&self) -> PathBuf {
        strip_verbatim(&self.path)
    }

    /// User-facing display text (lossy; strips the verbatim prefix).
    #[must_use]
    pub fn display(&self) -> String {
        display_str(&self.path)
    }
}

impl From<&Path> for WinPath {
    fn from(path: &Path) -> Self {
        Self::new(path)
    }
}

impl From<PathBuf> for WinPath {
    fn from(path: PathBuf) -> Self {
        Self::new(path)
    }
}

/// Verbatim (long-path-safe) form of `path` (doc §74): `C:\…` -> `\\?\C:\…`,
/// `\\srv\sh\…` -> `\\?\UNC\srv\sh\…`. Already-verbatim, device (`\\.\`),
/// relative and drive-relative (`C:`) paths — which have no valid verbatim
/// spelling — are returned unchanged.
#[must_use]
pub fn to_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        to_verbatim_windows(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        path.to_path_buf()
    }
}

/// Removes a verbatim prefix for Shell/Explorer use: `\\?\C:\…` -> `C:\…`,
/// `\\?\UNC\srv\sh\…` -> `\\srv\sh\…`. Identity elsewhere / for non-verbatim
/// input.
#[must_use]
pub fn strip_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        strip_verbatim_windows(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        path.to_path_buf()
    }
}

/// True when `path` already carries the Windows verbatim prefix.
#[must_use]
pub fn is_verbatim(path: &Path) -> bool {
    #[cfg(windows)]
    {
        starts_with_verbatim(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// Lossy user-visible rendering, verbatim prefix stripped.
#[must_use]
pub fn display_str(path: &Path) -> String {
    strip_verbatim(path).to_string_lossy().into_owned()
}

/// Lexically resolves `.`/`..` segments WITHOUT touching the filesystem,
/// preserving the raw OsStr bytes of every segment. The Windows portable
/// walker canonicalizes scanned paths (resolving the `crates/../..` that
/// config/test roots may carry) while Unix keeps them verbatim; identity
/// derivation and path-prefix comparisons normalize through this single
/// abstraction so the two walkers never disagree about the same file.
#[must_use]
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(windows)]
fn to_verbatim_windows(path: &Path) -> PathBuf {
    let mut iter = path.components();
    let Some(Component::Prefix(prefix)) = iter.next() else {
        // Relative path: no absolute form to make longer.
        return path.to_path_buf();
    };
    match prefix.kind() {
        Prefix::Disk(letter) => {
            // `C:` drive-relative has no RootDir and no valid verbatim
            // spelling; keep it untouched rather than producing an
            // unopenable `\\?\C:…`.
            if !path.components().any(|c| matches!(c, Component::RootDir)) {
                return path.to_path_buf();
            }
            let mut out = std::ffi::OsString::from(format!(r"\\?\{}:", letter as char));
            push_normalized(&mut out, iter);
            PathBuf::from(out)
        }
        Prefix::UNC(server, share) => {
            // Rebuild `\\?\UNC\server\share` from the prefix components:
            // `prefix.as_os_str()` already spells `\\server\share`, which the
            // verbatim UNC form does not use.
            let mut out = std::ffi::OsString::from(r"\\?\UNC\");
            out.push(server);
            out.push(r"\");
            out.push(share);
            push_normalized(&mut out, iter);
            PathBuf::from(out)
        }
        // Already verbatim / device namespace: keep as-is.
        Prefix::VerbatimDisk(_)
        | Prefix::VerbatimUNC(_, _)
        | Prefix::Verbatim(_)
        | Prefix::DeviceNS(_) => path.to_path_buf(),
    }
}

/// Appends the components after a drive/share prefix, inserting the `\`
/// separators that `Component::as_os_str()` does not carry, and lexically
/// resolving `.`/`..`.
///
/// The verbatim namespace never processes `.`/`..` — a raw `\\?\C:\a\..\b`
/// names a literal `..` directory and is unopenable (ERROR_INVALID_NAME).
/// Resolution is the only way a non-canonical absolute path (e.g. one built
/// from `CARGO_MANIFEST_DIR\..\..\_tmp`, or a config root with a parent
/// hop) can be made safe for `\\?\`. A `..` that would climb above the
/// volume root is dropped, pinning at the root — the documented Windows
/// behaviour of `C:\..` == `C:\`.
#[cfg(windows)]
fn push_normalized(out: &mut std::ffi::OsString, iter: std::path::Components<'_>) {
    let mut segments: Vec<std::ffi::OsString> = Vec::new();
    let mut rooted = false;
    for comp in iter {
        match comp {
            Component::Normal(os) => segments.push(os.to_os_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                if segments.pop().is_none() {
                    // Above the volume root: pins to the root, i.e. drop.
                }
            }
            Component::RootDir => rooted = true,
            Component::Prefix(_) => {}
        }
    }
    if rooted {
        out.push(r"\");
    }
    for segment in segments {
        out.push(r"\");
        out.push(segment);
    }
}

#[cfg(windows)]
#[cfg(test)]
mod windows_tests {
    use super::*;

    #[test]
    fn verbatim_resolves_dot_and_parent_hops() {
        // `..` above the root pins to the root; `.` is dropped.
        let a = to_verbatim(Path::new(r"C:\a\..\b"));
        assert_eq!(a, PathBuf::from(r"\\?\C:\b"));
        let b = to_verbatim(Path::new(r"C:\..\windows"));
        assert_eq!(b, PathBuf::from(r"\\?\C:\windows"));
        let c = to_verbatim(Path::new(r"\\srv\sh\a\..\b"));
        assert_eq!(c, PathBuf::from(r"\\?\UNC\srv\sh\b"));
        let d = to_verbatim(Path::new(r"\\srv\sh\..\..\x"));
        assert_eq!(d, PathBuf::from(r"\\?\UNC\srv\sh\x"));
        let e = to_verbatim(Path::new(r"C:\a\.\b"));
        assert_eq!(e, PathBuf::from(r"\\?\C:\a\b"));
    }
}

#[cfg(windows)]
fn starts_with_verbatim(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.len() >= 4
        && wide[0] == '\\' as u16
        && wide[1] == '\\' as u16
        && wide[2] == '?' as u16
        && wide[3] == '\\' as u16
}

#[cfg(windows)]
fn strip_verbatim_windows(path: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    if !starts_with_verbatim(path) {
        return path.to_path_buf();
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    let is_unc = wide.len() >= 8
        && ascii_upper_u16(wide[4]) == 'U' as u16
        && ascii_upper_u16(wide[5]) == 'N' as u16
        && ascii_upper_u16(wide[6]) == 'C' as u16
        && wide[7] == '\\' as u16;
    let mut win: Vec<u16> = if is_unc {
        vec![b'\\' as u16, b'\\' as u16]
    } else {
        Vec::with_capacity(wide.len() - 4)
    };
    win.extend_from_slice(&wide[if is_unc { 8 } else { 4 }..]);
    PathBuf::from(std::ffi::OsString::from_wide(&win))
}

/// ASCII-only uppercase for a UTF-16 code unit (verbatim prefix matching
/// must tolerate `unc` spelled lower-case; CJK/unpaired surrogates pass
/// through unchanged and simply fail the U/N/C comparison).
#[cfg(windows)]
fn ascii_upper_u16(code: u16) -> u16 {
    if (0x61..=0x7A).contains(&code) {
        code - 0x20
    } else {
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const VERB_PREFIX: &str = r"\\?\";
    #[cfg(not(windows))]
    const VERB_PREFIX: &str = "";

    #[test]
    fn filesystem_verbatim_drive_path() {
        let p = Path::new(r"C:\a\b\c.txt");
        assert_eq!(
            to_verbatim(p),
            PathBuf::from(format!(r"{VERB_PREFIX}C:\a\b\c.txt"))
        );
    }

    #[test]
    fn is_verbatim_plain_paths_are_not_flagged() {
        assert!(!is_verbatim(Path::new(r"C:\x")));
        assert!(!is_verbatim(Path::new(r"\\server\share")));
        assert!(!is_verbatim(Path::new("relative")));
    }

    #[test]
    fn filesystem_verbatim_drive_root() {
        let p = Path::new(r"D:\");
        assert_eq!(to_verbatim(p), PathBuf::from(format!(r"{VERB_PREFIX}D:\")));
    }

    #[test]
    fn verbatim_unc_drive_conversion_is_windows_only() {
        let unc = Path::new(r"\\server\share\dir\f.txt");
        let unc_root = Path::new(r"\\server\share");
        #[cfg(windows)]
        {
            assert_eq!(
                to_verbatim(unc),
                PathBuf::from(r"\\?\UNC\server\share\dir\f.txt")
            );
            // The trailing separator is the share root's RootDir, kept to
            // mirror `C:\` -> `\\?\C:\` faithfully.
            assert_eq!(
                to_verbatim(unc_root),
                PathBuf::from(r"\\?\UNC\server\share\")
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(to_verbatim(unc), unc);
            assert_eq!(to_verbatim(unc_root), unc_root);
        }
    }

    #[test]
    fn filesystem_verbatim_idempotent_on_already_verbatim() {
        let p = Path::new(r"\\?\C:\x");
        assert_eq!(to_verbatim(p), PathBuf::from(r"\\?\C:\x"));
    }

    #[test]
    fn filesystem_verbatim_identity_for_relative_and_drive_relative() {
        let rel = Path::new("relative/path");
        assert_eq!(to_verbatim(rel), rel);
        let drive_rel = Path::new(r"C:foo");
        assert_eq!(to_verbatim(drive_rel), drive_rel);
        let empty = Path::new("");
        assert_eq!(to_verbatim(empty), empty);
    }

    #[test]
    fn filesystem_verbatim_identity_for_device_path() {
        let dev = Path::new(r"\\.\C:");
        assert_eq!(to_verbatim(dev), dev);
    }

    #[cfg(windows)]
    #[test]
    fn filesystem_verbatim_long_component_preserved() {
        let long = "段".repeat(150);
        let p = Path::new(r"C:\a").join(&long);
        let expected = format!(r"{VERB_PREFIX}C:\a\{long}");
        assert_eq!(to_verbatim(&p), PathBuf::from(expected));
    }

    #[test]
    fn strip_verbatim_drive_and_unc_round_trip() {
        let drive = Path::new(r"\\?\C:\a\b");
        let unc = Path::new(r"\\?\UNC\srv\sh\f");
        let plain = Path::new(r"C:\x");
        assert_eq!(strip_verbatim(plain), plain);
        #[cfg(windows)]
        {
            assert_eq!(strip_verbatim(drive), PathBuf::from(r"C:\a\b"));
            assert_eq!(strip_verbatim(unc), PathBuf::from(r"\\srv\sh\f"));
        }
        #[cfg(not(windows))]
        {
            assert_eq!(strip_verbatim(drive), drive);
            assert_eq!(strip_verbatim(unc), unc);
        }
    }

    #[test]
    fn filesystem_shell_round_trip() {
        let user = Path::new(r"C:\a\b");
        let wp = WinPath::new(user);
        let verb = wp.for_filesystem();
        assert_eq!(to_verbatim(&verb), verb, "filesystem form stays verbatim");
        assert_eq!(strip_verbatim(&verb), user);
        assert_eq!(wp.for_shell(), user);
        assert_eq!(wp.display(), r"C:\a\b");
        assert_eq!(wp.as_path(), user);
    }

    #[test]
    fn display_is_verbatim_free() {
        let verb = Path::new(r"\\?\D:\docs\报告.txt");
        let plain = Path::new("/home/u/文件.txt");
        assert_eq!(display_str(plain), "/home/u/文件.txt");
        #[cfg(windows)]
        assert_eq!(display_str(verb), r"D:\docs\报告.txt");
        #[cfg(not(windows))]
        assert_eq!(display_str(verb), verb.to_string_lossy());
    }

    #[test]
    fn winpath_from_pathbuf_and_path() {
        let pb = PathBuf::from(r"C:\x");
        assert_eq!(WinPath::from(pb.clone()).as_path(), pb.as_path());
        assert_eq!(WinPath::from(pb.as_path()).as_path(), pb.as_path());
    }

    #[cfg(windows)]
    #[test]
    fn is_verbatim_flags_only_prefix() {
        assert!(is_verbatim(Path::new(r"\\?\C:\x")));
        assert!(is_verbatim(Path::new(r"\\?\UNC\s\s")));
        assert!(!is_verbatim(Path::new(r"C:\x")));
        assert!(!is_verbatim(Path::new(r"\\server\share")));
        assert!(!is_verbatim(Path::new(r"\\.\C:")));
        assert!(!is_verbatim(Path::new("relative")));
    }

    #[cfg(windows)]
    #[test]
    fn real_filesystem_long_path_survives_std_fs() {
        // Real-FS proof: a >MAX_PATH file (doc §74 matrix) opens through the
        // verbatim form exactly as through std (which prefixes internally).
        // Length comes from DEEP nesting — never a single >255-unit name,
        // which NTFS rejects even with the verbatim prefix.
        let base = test_support_tmp("longpath");
        std::fs::create_dir_all(&base).expect("create long-path dir");
        let mut normal = base.clone();
        for level in 0..10 {
            normal.push(format!("level{level}_{}", "x".repeat(30)));
        }
        std::fs::create_dir_all(&normal).expect("create deep long path");
        assert!(
            normal.as_os_str().to_string_lossy().len() > 260,
            "test path must exceed MAX_PATH: {}",
            normal.display()
        );
        let normal = normal.join("payload.txt");
        std::fs::write(&normal, b"long path body").expect("write via std");
        let verbatim = to_verbatim(&normal);
        assert!(verbatim.to_string_lossy().starts_with(r"\\?\"));
        let bytes = std::fs::read(&verbatim).expect("read via verbatim form");
        assert_eq!(bytes, b"long path body");
        std::fs::remove_file(&normal).ok();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn lexical_normalize_resolves_dot_and_parent_segments() {
        assert_eq!(
            lexical_normalize(Path::new("a/./b/../c")),
            PathBuf::from("a/c")
        );
        assert_eq!(
            lexical_normalize(Path::new("a/b/../../c")),
            PathBuf::from("c")
        );
    }

    #[test]
    fn lexical_normalize_preserves_non_ascii_bytes() {
        let input = Path::new("目录/子目录/../文件.txt");
        let want = PathBuf::from("目录/文件.txt");
        assert_eq!(lexical_normalize(input), want);
    }

    #[test]
    fn lexical_normalize_pins_over_pop_above_root() {
        assert_eq!(lexical_normalize(Path::new("..")), PathBuf::new());
        assert_eq!(lexical_normalize(Path::new(".")), PathBuf::new());
        assert_eq!(lexical_normalize(Path::new("/../x")), PathBuf::from("/x"));
    }

    #[cfg(windows)]
    #[test]
    fn lexical_normalize_resolves_windows_drive_paths() {
        assert_eq!(
            lexical_normalize(Path::new(r"C:\a\..\b")),
            PathBuf::from(r"C:\b")
        );
        assert_eq!(
            lexical_normalize(Path::new(r"\\srv\sh\a\..\b")),
            PathBuf::from(r"\\srv\sh\b")
        );
    }
}

/// Test scratch under the repo `_tmp` (AGENTS §15) — a small helper so the
/// real-FS test does not reach for system temp or escape the workspace.
#[cfg(test)]
pub(crate) fn test_support_tmp(module_name: &str) -> PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let run = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("_tmp")
        .join("tests")
        .join("ps-fs-path")
        .join(format!("{module_name}-{run}"))
}
