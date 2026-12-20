//! Pure NTFS USN record parsing and MFT-tree emission logic (doc §12.1).
//!
//! Deliberately platform-neutral parser logic: the binary record format is
//! a parser boundary (AGENTS §8) that must be fuzzable and fully covered on
//! every host OS. The Win32 FFI enumeration lives in `usn.rs`; it feeds raw
//! record bytes into [`parse_usn_record`] and files into [`emit_under_root`].
//! The pure MFT-tree emission helpers are Windows-only production code and
//! are also compiled for tests on every OS so the parser/emitter boundary
//! stays platform-neutral.

#[cfg(any(windows, test))]
use crate::{ScanLimits, ScanSummary, ScanVisitor, ScannedFile};
#[cfg(any(windows, test))]
use std::collections::HashMap;
#[cfg(any(windows, test))]
use std::io;
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};

/// USN_RECORD_V2 fixed header: RecordLength(u32) MajorVersion(u16)
/// MinorVersion(u16) FileReferenceNumber(u64) ParentFileReferenceNumber(u64)
/// Usn(i64) TimeStamp(u64) Reason(u32) SourceInfo(u32) SecurityId(u32)
/// FileAttributes(u32) FileNameLength(u16) FileNameOffset(u16).
const V2_HEADER_LEN: usize = 60;

/// File reference numbers carry a 16-bit sequence in the high bits that
/// differs between the MFT stream and `GetFileInformationByHandle`; the
/// low 48 bits are the stable file identity across both sources.
pub const MFT_FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// One parsed USN record (V2 layout). Only the fields the fast scanner
/// needs; `usn`/`timestamp`/`reason` are ignored by initial enumeration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsnRecord {
    pub file_reference: u64,
    pub parent_reference: u64,
    pub attributes: u32,
    /// Reason bitmask (journal records; 0 in enumeration pages — kept
    /// here so both paths share one parser).
    pub reason: u32,
    pub name: String,
}

impl UsnRecord {
    pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    pub const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    pub fn is_directory(&self) -> bool {
        self.attributes & Self::FILE_ATTRIBUTE_DIRECTORY != 0
    }

    /// Same skip rules as `scan_tree`: directories, reparse points
    /// (junctions/symlinks, cycle safety), hidden entries (dot-prefix rule
    /// included) and online-only cloud placeholders (whose bytes would be
    /// downloaded by reading them) never reach the visitor.
    pub fn is_visible_file(&self) -> bool {
        !self.is_directory()
            && self.attributes
                & (Self::FILE_ATTRIBUTE_REPARSE_POINT | crate::ONLINE_ONLY_ATTRIBUTES)
                == 0
            && self.attributes & Self::FILE_ATTRIBUTE_HIDDEN == 0
            && !self.name.starts_with('.')
    }
}

/// Parse one USN_RECORD_V2 out of `buf`. Returns `None` on any structural
/// violation (truncation, bad version, zero length, offset overrun) —
/// corrupted MFT pages must never panic or over-read (AGENTS §30).
pub fn parse_usn_record(buf: &[u8]) -> Option<UsnRecord> {
    if buf.len() < 4 {
        return None;
    }
    let record_len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if record_len == 0 || record_len > buf.len() {
        return None;
    }
    let rec = &buf[..record_len];
    if rec.len() < V2_HEADER_LEN {
        return None;
    }
    let major_version = u16::from_le_bytes([rec[4], rec[5]]);
    let minor_version = u16::from_le_bytes([rec[6], rec[7]]);
    if major_version != 2 || minor_version != 0 {
        return None;
    }
    let read_u64 = |off: usize| -> u64 {
        let mut b = [0u8; 8];
        b.copy_from_slice(&rec[off..off + 8]);
        u64::from_le_bytes(b)
    };
    let read_u32 = |off: usize| -> u32 {
        let mut b = [0u8; 4];
        b.copy_from_slice(&rec[off..off + 4]);
        u32::from_le_bytes(b)
    };
    // Field order per MS-USN_RECORD_V2: FileNameLength (bytes) first,
    // then FileNameOffset (from record start). Swapping them yields
    // garbage names — the exact bug class this parser must not ship.
    let name_len = u16::from_le_bytes([rec[56], rec[57]]) as usize;
    let name_offset = u16::from_le_bytes([rec[58], rec[59]]) as usize;
    let name_end = name_offset.checked_add(name_len)?;
    if name_end > rec.len() || name_len == 0 {
        return None;
    }
    // as_chunks: complete u16 pairs only — an odd trailing byte is a
    // structural violation and rejects the record.
    let (pairs, rest) = rec[name_offset..name_end].as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let name = String::from_utf16_lossy(&units);
    if name.is_empty() {
        return None;
    }
    Some(UsnRecord {
        file_reference: read_u64(8),
        parent_reference: read_u64(16),
        attributes: read_u32(52),
        reason: read_u32(40),
        name,
    })
}

#[cfg(any(windows, test))]
pub(crate) struct DirNode {
    pub parent: u64,
    pub name: String,
    /// Attribute-hidden or dot-prefixed; the portable walk never descends
    /// into such dirs, so chains through them are treated as outside root.
    pub hidden: bool,
}

/// Per-file metadata the visitor contract requires (USN records carry
/// neither size nor timestamps). Injected so the pure emission logic stays
/// testable without a filesystem.
#[cfg(any(windows, test))]
pub(crate) struct FileMeta {
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
}

/// Result of one metadata lookup: `Ok(meta)` or an error whose kind decides
/// between permission counting and transient skip.
#[cfg(any(windows, test))]
pub(crate) type MetaFetch<'a> = dyn FnMut(&Path) -> io::Result<FileMeta> + 'a;

/// FRN -> parent chain walk result below `root`.
/// `names` excludes the file name itself: it is the ordered dir path below
/// root (root excluded, immediate parent first... reversed into path order).
/// `None` when the chain leaves root, hits a hidden dir, or is cyclic.
#[cfg(any(windows, test))]
fn chain_below_root(
    dirs: &HashMap<u64, DirNode>,
    mut frn: u64,
    root_frn: u64,
    include_hidden: bool,
) -> Option<(Vec<String>, u32)> {
    // Bounded by the number of distinct dirs; a parent cycle can only loop
    // through dirs, so visiting more than dirs.len() nodes means a cycle.
    let mut names: Vec<String> = Vec::new();
    let mut hidden_in_chain = false;
    let cap = dirs.len();
    while frn != root_frn {
        if names.len() > cap {
            return None; // parent cycle: impossible on healthy NTFS
        }
        let node = dirs.get(&frn)?;
        if node.hidden && !include_hidden {
            hidden_in_chain = true;
        }
        names.push(node.name.clone());
        frn = node.parent;
    }
    if hidden_in_chain {
        return None; // hidden subtree: portable path never descends here
    }
    names.reverse();
    let depth = names.len() as u32;
    Some((names, depth))
}

#[cfg(any(windows, test))]
fn build_path(root: &Path, names: &[String], file_name: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in names {
        path.push(part);
    }
    path.push(file_name);
    path
}

/// Two-pass MFT emission (RAM bounded by the directory count only):
/// `dirs` was collected in pass 1, `file_records` lazily streams pass 2 —
/// records are dropped as soon as the visitor consumes them.
///
/// Semantics mirror `scan_tree`: max_files cap with `truncated`, max_depth
/// via parent-dir depth (a file is visited iff its parent dir depth is
/// `<= max_depth`), hidden subtrees skipped wholesale, `permission_denied`
/// counts per-file metadata refusals. The visitor is fed in MFT order.
#[cfg(any(windows, test))]
pub(crate) fn emit_under_root(
    dirs: &HashMap<u64, DirNode>,
    file_records: impl Iterator<Item = UsnRecord>,
    root_frn: u64,
    root: &Path,
    limits: &ScanLimits,
    fetch_meta: &mut MetaFetch,
    visitor: &mut dyn ScanVisitor,
) -> ScanSummary {
    let mut summary = ScanSummary {
        files_visited: 0,
        dirs_visited: 0,
        truncated: false,
        permission_denied: 0,
        files_skipped: 0,
        files_excluded: 0,
    };
    // The root itself is always visited first in the portable walk.
    summary.dirs_visited = 1;
    for frn in dirs.keys() {
        if *frn == root_frn {
            continue; // already counted as the root visit
        }
        if chain_below_root(dirs, *frn, root_frn, limits.include_hidden).is_some() {
            summary.dirs_visited += 1;
        }
    }
    for record in file_records {
        if record.attributes
            & (UsnRecord::FILE_ATTRIBUTE_REPARSE_POINT | crate::ONLINE_ONLY_ATTRIBUTES)
            != 0
        {
            summary.files_skipped += 1; // reparse point / cloud placeholder
            continue;
        }
        if record.attributes & UsnRecord::FILE_ATTRIBUTE_DIRECTORY != 0 {
            continue;
        }
        // AppleDouble sidecars are metadata, never content: hard-skip even
        // when the caller opted hidden files in.
        if crate::is_apple_double_name(std::ffi::OsStr::new(&record.name)) {
            summary.files_skipped += 1;
            continue;
        }
        let hidden = record.name.starts_with('.')
            || record.attributes & UsnRecord::FILE_ATTRIBUTE_HIDDEN != 0;
        if hidden && !limits.include_hidden {
            summary.files_skipped += 1;
            continue;
        }
        let Some((names, parent_depth)) = chain_below_root(
            dirs,
            record.parent_reference,
            root_frn,
            limits.include_hidden,
        ) else {
            summary.files_skipped += 1; // parent chain outside the root/hidden
            continue;
        };
        if parent_depth > limits.max_depth {
            summary.truncated = true;
            summary.files_skipped += 1;
            continue;
        }
        if summary.files_visited == limits.max_files {
            summary.truncated = true;
            return summary;
        }
        let path = build_path(root, &names, &record.name);
        if limits.exclusions.is_excluded(&path) {
            summary.files_skipped += 1;
            summary.files_excluded += 1;
            continue;
        }
        let meta = match fetch_meta(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                summary.permission_denied += 1;
                continue;
            }
            Err(_) => {
                summary.files_skipped += 1; // raced away mid-scan: transient
                continue;
            }
        };
        let extension = path
            .extension()
            .map_or_else(String::new, |ext| ext.to_string_lossy().into_owned());
        let file = ScannedFile {
            file_name: record.name.clone(),
            extension,
            size: meta.size,
            modified: meta.modified,
            path,
        };
        summary.files_visited += 1;
        if !visitor.visit(&file) {
            summary.truncated = true;
            return summary;
        }
    }
    summary
}

/// Collect pass-1 directories from an MFT record stream: every directory
/// record keyed by its FRN (low 48 bits), carrying its parent FRN, name,
/// and whether it is hidden (attribute or dot-prefixed). Files are ignored
/// — pass 2 streams them separately. Pure so the Win32 FFI in `usn.rs` and
/// the tests share one implementation (AGENTS §11).
#[cfg(any(windows, test))]
/// Build the FRN -> directory map used by the MFT fast path.
///
/// `max_dirs` is a hard allocation guard (AGENTS 1/37): the map holds one node
/// per directory on the *whole volume*, so an unbounded map would let a large
/// volume size the daemon's memory. On overflow the function returns `None`
/// and the caller falls back to the bounded portable walk.
pub(crate) fn build_dir_map(
    records: impl Iterator<Item = UsnRecord>,
    max_dirs: usize,
) -> Option<HashMap<u64, DirNode>> {
    let mut dirs: HashMap<u64, DirNode> = HashMap::new();
    for record in records {
        if !record.is_directory() {
            continue;
        }
        if dirs.len() >= max_dirs {
            return None;
        }
        let hidden = record.attributes & UsnRecord::FILE_ATTRIBUTE_HIDDEN != 0
            || record.name.starts_with('.');
        dirs.insert(
            record.file_reference & MFT_FRN_MASK,
            DirNode {
                parent: record.parent_reference & MFT_FRN_MASK,
                name: record.name,
                hidden,
            },
        );
    }
    Some(dirs)
}

/// Under-report guard for the MFT fast path (doc §12.1). A whole-volume
/// `FSCTL_ENUM_USN_DATA` enumeration is trustworthy only when it can place
/// what we are about to scan; otherwise a silently truncated stream (e.g. a
/// wrong USN range) would emit too few files as an apparent success.
/// Returns `false` to request the authoritative portable walk instead.
///
/// - (a) A scanned subdirectory is itself an MFT record, so a complete
///   enumeration must contain it. The volume root (NTFS FRN 5) is never
///   emitted as an ordinary record and is exempt via `root_is_volume_root`.
/// - (b) If the root demonstrably has a real immediate subdirectory on
///   disk, a complete enumeration must have surfaced at least one child of
///   the root. Zero children for a parent that has them means truncation.
///
/// Both checks only ever reject: a healthy enumeration always contains the
/// root and its children, so this never diverts a correct fast scan.
#[cfg(any(windows, test))]
pub(crate) fn enumeration_is_plausible(
    dirs: &HashMap<u64, DirNode>,
    root_frn: u64,
    root_is_volume_root: bool,
    root_has_child_dir_on_disk: bool,
) -> bool {
    if !root_is_volume_root && !dirs.contains_key(&root_frn) {
        return false;
    }
    if root_has_child_dir_on_disk && !dirs.values().any(|node| node.parent == root_frn) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Exclusions;
    use proptest::prelude::*;
    use std::sync::Arc;

    /// Fake metadata: deterministic size derived from the file name, no
    /// timestamps — proves the fetcher seam is actually used.
    fn fake_meta(path: &Path) -> io::Result<FileMeta> {
        if path.to_string_lossy().contains("denied") {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        if path.to_string_lossy().contains("gone") {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        Ok(FileMeta {
            size: path.to_string_lossy().len() as u64,
            modified: None,
        })
    }

    const ATTR_NONE: u32 = 0x20; // ARCHIVE
    const ATTR_DIR: u32 = UsnRecord::FILE_ATTRIBUTE_DIRECTORY | ATTR_NONE;
    const ATTR_HIDDEN: u32 = UsnRecord::FILE_ATTRIBUTE_HIDDEN | ATTR_NONE;

    fn push_u16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    fn push_u32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    fn push_u64(v: &mut Vec<u8>, x: u64) {
        v.extend_from_slice(&x.to_le_bytes());
    }

    /// Build a syntactically valid USN_RECORD_V2.
    fn build_record(frn: u64, parent: u64, attrs: u32, name: &str) -> Vec<u8> {
        let name_units: Vec<u16> = name.encode_utf16().collect();
        let name_bytes: usize = name_units.len() * 2;
        let mut rec = Vec::with_capacity(V2_HEADER_LEN + name_bytes);
        push_u32(&mut rec, 0); // RecordLength, patched below
        push_u16(&mut rec, 2); // MajorVersion
        push_u16(&mut rec, 0); // MinorVersion
        push_u64(&mut rec, frn);
        push_u64(&mut rec, parent);
        push_u64(&mut rec, 0x1000); // Usn
        push_u64(&mut rec, 0); // TimeStamp
        push_u32(&mut rec, 0); // Reason
        push_u32(&mut rec, 0); // SourceInfo
        push_u32(&mut rec, 0); // SecurityId
        push_u32(&mut rec, attrs);
        push_u16(&mut rec, name_bytes as u16);
        push_u16(&mut rec, V2_HEADER_LEN as u16);
        for unit in name_units {
            push_u16(&mut rec, unit);
        }
        let len = rec.len() as u32;
        rec[0..4].copy_from_slice(&len.to_le_bytes());
        rec
    }

    struct Collector {
        files: Vec<ScannedFile>,
    }
    impl ScanVisitor for Collector {
        fn visit(&mut self, file: &ScannedFile) -> bool {
            self.files.push(file.clone());
            true
        }
    }

    // ---- parse_usn_record ----

    #[test]
    fn parse_valid_record_roundtrips_all_fields() {
        let rec = build_record(0x1122_3344, 0x5566_7788, ATTR_NONE, "note.txt");
        let parsed = parse_usn_record(&rec).expect("valid record");
        assert_eq!(parsed.file_reference, 0x1122_3344);
        assert_eq!(parsed.parent_reference, 0x5566_7788);
        assert_eq!(parsed.attributes, ATTR_NONE);
        assert_eq!(parsed.reason, 0); // enumeration-style record
        assert_eq!(parsed.name, "note.txt");
    }

    #[test]
    fn parse_reason_field_survives_for_journal_records() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[40..44].copy_from_slice(&0x8000_0200u32.to_le_bytes()); // CLOSE|FILE_DELETE
        let parsed = parse_usn_record(&rec).expect("journal record");
        assert_eq!(parsed.reason, 0x8000_0200);
    }

    #[test]
    fn parse_empty_and_tiny_buffers_return_none() {
        assert_eq!(parse_usn_record(&[]), None);
        assert_eq!(parse_usn_record(&[0u8; 3]), None);
        assert_eq!(parse_usn_record(&[0u8; 4]), None); // declared len 0
    }

    #[test]
    fn parse_zero_record_length_returns_none() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[0..4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_record_length_exceeding_buffer_returns_none() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_record_shorter_than_declared_length_returns_none() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec.truncate(rec.len() - 1); // name now runs past the buffer
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_header_shorter_than_v2_returns_none() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec.truncate(59); // one byte below the fixed header
        rec[0..4].copy_from_slice(&59u32.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_rejects_major_version_3() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[4..6].copy_from_slice(&3u16.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_rejects_minor_version_nonzero() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[6..8].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_rejects_odd_name_length() {
        let mut rec = build_record(1, 2, ATTR_NONE, "xy");
        rec[56..58].copy_from_slice(&3u16.to_le_bytes()); // 3 bytes: odd
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_rejects_zero_name_length() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[56..58].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_name_offset_overrun_returns_none() {
        let mut rec = build_record(1, 2, ATTR_NONE, "x");
        rec[56..58].copy_from_slice(&u16::MAX.to_le_bytes());
        assert_eq!(parse_usn_record(&rec), None);
    }

    #[test]
    fn parse_unicode_and_chinese_names_survive() {
        for name in ["斑马.JPG", "emoji 🦓.png", "café.txt"] {
            let parsed = parse_usn_record(&build_record(1, 2, ATTR_NONE, name))
                .unwrap_or_else(|| panic!("parse {name}"));
            assert_eq!(parsed.name, name);
        }
    }

    #[test]
    fn parse_trailing_bytes_after_record_are_ignored() {
        let mut page = build_record(1, 2, ATTR_NONE, "x");
        page.extend_from_slice(&[0xAA; 16]); // next-record garbage
        let parsed = parse_usn_record(&page).expect("first record wins");
        assert_eq!(parsed.file_reference, 1);
    }

    // ---- is_visible_file ----

    #[test]
    fn visibility_rules_match_portable_scan() {
        let visible = build_record(1, 2, ATTR_NONE, "a.txt");
        let hidden = build_record(1, 2, ATTR_HIDDEN, "a.txt");
        let dot = build_record(1, 2, ATTR_NONE, ".gitignore");
        let dir = build_record(1, 2, ATTR_DIR, "sub");
        let reparse = build_record(1, 2, UsnRecord::FILE_ATTRIBUTE_REPARSE_POINT, "link");
        assert!(parse_usn_record(&visible).unwrap().is_visible_file());
        assert!(!parse_usn_record(&hidden).unwrap().is_visible_file());
        assert!(!parse_usn_record(&dot).unwrap().is_visible_file());
        assert!(!parse_usn_record(&dir).unwrap().is_visible_file());
        assert!(!parse_usn_record(&reparse).unwrap().is_visible_file());
    }

    #[test]
    fn online_only_cloud_placeholder_is_not_visible() {
        for attrs in [
            crate::FILE_ATTRIBUTE_OFFLINE,
            crate::FILE_ATTRIBUTE_RECALL_ON_OPEN,
            crate::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            let record = parse_usn_record(&build_record(1, 2, attrs, "cloud.jpg"))
                .unwrap_or_else(|| panic!("parse online-only attrs {attrs:#x}"));
            assert!(!record.is_visible_file());
        }
    }
    // ---- emit_under_root ----

    fn dir_map(entries: &[(u64, u64, &str, bool)]) -> HashMap<u64, DirNode> {
        entries
            .iter()
            .map(|(frn, parent, name, hidden)| {
                (
                    *frn,
                    DirNode {
                        parent: *parent,
                        name: (*name).to_string(),
                        hidden: *hidden,
                    },
                )
            })
            .collect()
    }

    const ROOT: u64 = 100;
    fn limits(max_files: u64, max_depth: u32) -> ScanLimits {
        ScanLimits {
            max_files,
            max_depth,
            max_dirs: 1_000_000,
            include_hidden: false,
            exclusions: Arc::default(),
        }
    }

    fn file_rec(frn: u64, parent: u64, name: &str) -> UsnRecord {
        UsnRecord {
            file_reference: frn,
            parent_reference: parent,
            attributes: ATTR_NONE,
            reason: 0,
            name: name.to_owned(),
        }
    }

    #[test]
    fn emit_file_directly_under_root_builds_flat_path() {
        let dirs = dir_map(&[]);
        let files = [file_rec(1, ROOT, "leaf.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.dirs_visited, 1); // root only
        assert_eq!(visitor.files.len(), 1);
        assert_eq!(visitor.files[0].path, PathBuf::from("/tmp/root/leaf.txt"));
        assert_eq!(visitor.files[0].file_name, "leaf.txt");
        assert_eq!(visitor.files[0].extension, "txt");
    }

    #[test]
    fn emit_apple_double_skipped_even_when_hidden_included() {
        let dirs = dir_map(&[]);
        let files = [
            file_rec(1, ROOT, "._sidecar.mp4"),
            file_rec(2, ROOT, "ok.txt"),
        ];
        let mut visitor = Collector { files: Vec::new() };
        let mut limits = limits(10, 64);
        limits.include_hidden = true;
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits,
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.files_skipped, 1);
        assert_eq!(visitor.files.len(), 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_nested_file_reconstructs_ancestor_chain() {
        let dirs = dir_map(&[(ROOT, 0, "root", false), (200, ROOT, "one", false)]);
        let files = [file_rec(1, 200, "leaf.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.dirs_visited, 2); // root + one
        assert_eq!(
            visitor.files[0].path,
            PathBuf::from("/tmp/root/one/leaf.txt")
        );
    }

    #[test]
    fn emit_skips_files_outside_root() {
        let dirs = dir_map(&[(300, 5, "elsewhere", false)]); // parent = volume root
        let files = [file_rec(1, 300, "outside.txt"), file_rec(2, ROOT, "in.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "in.txt");
    }

    #[test]
    fn emit_skips_hidden_subtrees_wholesale() {
        // dir "secret" is hidden: its files are unreachable in the portable
        // walk, so they must not be emitted and its dir is not visited.
        let dirs = dir_map(&[(300, ROOT, "secret", true)]);
        let files = [file_rec(1, 300, "x.txt"), file_rec(2, ROOT, "y.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.dirs_visited, 1); // hidden dir not visited
        assert_eq!(visitor.files[0].file_name, "y.txt");
    }

    #[test]
    fn emit_hidden_file_is_skipped() {
        let dirs = dir_map(&[]);
        let hidden = UsnRecord {
            attributes: ATTR_HIDDEN,
            ..file_rec(1, ROOT, "h.txt")
        };
        let files = [hidden, file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_under_excluded_directory_is_skipped() {
        let dirs = dir_map(&[(300, ROOT, "skip", false)]);
        let files = [file_rec(1, 300, "x.txt"), file_rec(2, ROOT, "y.txt")];
        let root = if cfg!(windows) {
            PathBuf::from("C:/tmp/root")
        } else {
            PathBuf::from("/tmp/root")
        };
        let scan_limits = ScanLimits {
            exclusions: Arc::new(Exclusions::new(
                [root.join("skip").display().to_string()],
                cfg!(windows),
            )),
            ..ScanLimits::default()
        };
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            &root,
            &scan_limits,
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.files_skipped, 1);
        assert_eq!(summary.files_excluded, 1);
        assert_eq!(visitor.files[0].file_name, "y.txt");
    }

    #[test]
    fn emit_dot_prefixed_file_is_skipped() {
        let dirs = dir_map(&[]);
        let files = [file_rec(1, ROOT, ".hidden"), file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_reparse_point_file_is_skipped() {
        let dirs = dir_map(&[]);
        let reparse = UsnRecord {
            attributes: UsnRecord::FILE_ATTRIBUTE_REPARSE_POINT,
            ..file_rec(1, ROOT, "junction")
        };
        let files = [reparse, file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_online_only_cloud_placeholder_is_skipped() {
        let dirs = dir_map(&[]);
        let cloud = UsnRecord {
            attributes: crate::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            ..file_rec(1, ROOT, "cloud.jpg")
        };
        let files = [cloud, file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }
    #[test]
    fn emit_max_files_cap_truncates() {
        let dirs = dir_map(&[]);
        let files: Vec<UsnRecord> = (1..=5)
            .map(|i| file_rec(i, ROOT, &format!("{i}.txt")))
            .collect();
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(3, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 3);
        assert!(summary.truncated);
        assert_eq!(visitor.files.len(), 3);
    }

    #[test]
    fn emit_file_cap_boundary_plus_one_fires_not_boundary() {
        let dirs = dir_map(&[]);
        let files: Vec<UsnRecord> = (1..=3)
            .map(|i| file_rec(i, ROOT, &format!("{i}.txt")))
            .collect();
        // exactly at the cap: no truncation
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(3, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 3);
        assert!(!summary.truncated);
    }

    #[test]
    fn emit_max_depth_blocks_files_beyond_boundary() {
        // root(100) -> one(200) -> two(300); max_depth=1 means parent depth
        // 2 > 1 -> blocked + truncated; depth 1 file stays visible.
        let dirs = dir_map(&[(200, ROOT, "one", false), (300, 200, "two", false)]);
        let files = [
            file_rec(1, 200, "shallow.txt"),
            file_rec(2, 300, "deep.txt"),
        ];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 1),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert!(summary.truncated);
        assert_eq!(visitor.files[0].file_name, "shallow.txt");
    }

    #[test]
    fn emit_depth_boundary_exact_parent_depth_is_allowed() {
        // parent depth == max_depth must still be visited (portable pushes
        // dirs while the *parent's* depth is below the cap).
        let dirs = dir_map(&[(200, ROOT, "one", false), (300, 200, "two", false)]);
        let files = [file_rec(1, 300, "edge.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 2),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "edge.txt");
    }

    #[test]
    fn emit_zero_max_depth_still_visits_root_files() {
        // The portable walk never depth-checks files directly in the root
        // — only dir pushes are gated. max_depth=0 must therefore still
        // deliver root files (and must not truncate when no dirs exist).
        let dirs = dir_map(&[]);
        let files = [file_rec(1, ROOT, "x.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 0),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert!(!summary.truncated);
        assert_eq!(visitor.files[0].file_name, "x.txt");
    }

    #[test]
    fn emit_zero_max_depth_blocks_subdir_files_and_truncates() {
        let dirs = dir_map(&[(200, ROOT, "one", false)]);
        let files = [file_rec(1, 200, "deep.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 0),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 0);
        assert!(summary.truncated);
        assert!(visitor.files.is_empty());
    }

    #[test]
    fn emit_parent_cycle_is_contained_not_hang() {
        // A cyclic parent chain must be rejected, not loop forever.
        let dirs = dir_map(&[(200, 300, "a", false), (300, 200, "b", false)]);
        let files = [file_rec(1, 200, "cycled.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 0);
        assert!(visitor.files.is_empty());
    }

    #[test]
    fn emit_missing_parent_record_is_skipped() {
        let dirs = dir_map(&[]);
        let files = [file_rec(1, 999, "orphan.txt"), file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_visitor_abort_stops_and_marks_truncated() {
        struct Stop;
        impl ScanVisitor for Stop {
            fn visit(&mut self, _file: &ScannedFile) -> bool {
                false
            }
        }
        let dirs = dir_map(&[]);
        let files = [file_rec(1, ROOT, "a.txt"), file_rec(2, ROOT, "b.txt")];
        let mut visitor = Stop;
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert!(summary.truncated);
    }

    #[test]
    fn emit_metadata_permission_denied_is_counted() {
        // The fake fetcher refuses paths containing "denied": proves the
        // PermissionDenied branch counts without touching a real FS.
        let dirs = dir_map(&[(200, ROOT, "denied", false)]);
        let files = [file_rec(1, 200, "secret.txt"), file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.permission_denied, 1);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_metadata_not_found_is_skipped_silently() {
        // "gone" paths are NotFound in the fake fetcher: transient races
        // must not count as permission failures and must not abort.
        let dirs = dir_map(&[]);
        let files = [file_rec(1, ROOT, "gone.txt"), file_rec(2, ROOT, "ok.txt")];
        let mut visitor = Collector { files: Vec::new() };
        let summary = emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        assert_eq!(summary.files_visited, 1);
        assert_eq!(summary.permission_denied, 0);
        assert_eq!(visitor.files[0].file_name, "ok.txt");
    }

    #[test]
    fn emit_visitor_sees_size_from_injected_fetcher() {
        let dirs = dir_map(&[]);
        let files = [file_rec(1, ROOT, "abc.txt")];
        let mut visitor = Collector { files: Vec::new() };
        emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        // "/tmp/root/abc.txt".len() == 17
        assert_eq!(visitor.files[0].size, 17);
        assert_eq!(visitor.files[0].modified, None);
    }

    #[test]
    fn emit_mft_order_is_preserved_for_visitors() {
        let dirs = dir_map(&[]);
        let files = [file_rec(9, ROOT, "b.txt"), file_rec(3, ROOT, "a.txt")];
        let mut visitor = Collector { files: Vec::new() };
        emit_under_root(
            &dirs,
            files.into_iter(),
            ROOT,
            Path::new("/tmp/root"),
            &limits(10, 64),
            &mut fake_meta,
            &mut visitor,
        );
        let names: Vec<String> = visitor.files.iter().map(|f| f.file_name.clone()).collect();
        assert_eq!(names, ["b.txt".to_owned(), "a.txt".to_owned()]);
    }

    // ---- build_dir_map ----

    fn dir_rec(frn: u64, parent: u64, attrs: u32, name: &str) -> UsnRecord {
        UsnRecord {
            file_reference: frn,
            parent_reference: parent,
            attributes: attrs | UsnRecord::FILE_ATTRIBUTE_DIRECTORY,
            reason: 0,
            name: name.to_owned(),
        }
    }

    #[test]
    fn build_dir_map_keeps_directories_and_drops_files() {
        let recs = vec![dir_rec(200, ROOT, 0, "sub"), file_rec(1, ROOT, "file.txt")];
        let dirs = build_dir_map(recs.into_iter(), usize::MAX).expect("under cap");
        assert_eq!(dirs.len(), 1);
        let node = dirs.get(&200).expect("dir kept");
        assert_eq!(node.parent, ROOT);
        assert_eq!(node.name, "sub");
        assert!(!node.hidden);
    }

    #[test]
    fn build_dir_map_empty_iterator_is_empty_map() {
        let dirs = build_dir_map(std::iter::empty(), usize::MAX).expect("under cap");
        assert!(dirs.is_empty());
    }

    #[test]
    fn build_dir_map_flags_attribute_hidden_directory() {
        let dirs = build_dir_map(
            vec![dir_rec(200, ROOT, UsnRecord::FILE_ATTRIBUTE_HIDDEN, "h")].into_iter(),
            usize::MAX,
        )
        .expect("under cap");
        assert!(dirs.get(&200).unwrap().hidden);
    }

    #[test]
    fn build_dir_map_flags_dot_prefixed_directory() {
        let dirs = build_dir_map(vec![dir_rec(200, ROOT, 0, ".git")].into_iter(), usize::MAX)
            .expect("under cap");
        assert!(dirs.get(&200).unwrap().hidden);
    }

    #[test]
    fn build_dir_map_masks_sequence_bits_on_both_references() {
        // High 16 bits are the MFT sequence number; both sides must be
        // masked to the stable 48-bit identity before use.
        let seq = 0x1234_0000_0000_0000u64;
        let dirs = build_dir_map(
            vec![dir_rec(seq | 200, seq | ROOT, 0, "sub")].into_iter(),
            usize::MAX,
        )
        .expect("under cap");
        let node = dirs.get(&200).expect("masked key");
        assert_eq!(node.parent, ROOT);
    }

    #[test]
    fn build_dir_map_directory_cap_covers_boundaries() {
        // Boundary-1 / boundary / boundary+1 against a cap of three.
        let dirs =
            |n: u64| -> Vec<UsnRecord> { (0..n).map(|i| dir_rec(200 + i, ROOT, 0, "d")).collect() };
        assert_eq!(
            build_dir_map(dirs(2).into_iter(), 3)
                .expect("below cap")
                .len(),
            2
        );
        assert_eq!(
            build_dir_map(dirs(3).into_iter(), 3).expect("at cap").len(),
            3
        );
        assert!(build_dir_map(dirs(4).into_iter(), 3).is_none());
        // Degenerate cap refuses the very first directory.
        assert!(build_dir_map(dirs(1).into_iter(), 0).is_none());
        // Files never consume the directory budget.
        assert!(build_dir_map(vec![file_rec(1, ROOT, "a.txt")].into_iter(), 0).is_some());
    }

    // ---- enumeration_is_plausible (under-report guard) ----

    #[test]
    fn plausible_subdir_root_present_without_children_on_disk() {
        // Leaf directory scan: root is in the map, no child dirs on disk.
        let dirs = dir_map(&[(ROOT, 5, "root", false)]);
        assert!(enumeration_is_plausible(&dirs, ROOT, false, false));
    }

    #[test]
    fn implausible_when_subdir_root_absent_from_map() {
        // The exact reported defect: enumeration returned unrelated records
        // and never surfaced the directory we were asked to scan.
        let dirs = dir_map(&[(200, 5, "other", false)]);
        assert!(!enumeration_is_plausible(&dirs, ROOT, false, true));
    }

    #[test]
    fn plausible_subdir_root_present_with_child_in_map() {
        let dirs = dir_map(&[(ROOT, 5, "root", false), (200, ROOT, "child", false)]);
        assert!(enumeration_is_plausible(&dirs, ROOT, false, true));
    }

    #[test]
    fn implausible_when_root_has_disk_children_but_map_has_none() {
        // Coverage check (b): root is present but the stream never surfaced
        // any of its children although the disk shows at least one.
        let dirs = dir_map(&[(ROOT, 5, "root", false)]);
        assert!(!enumeration_is_plausible(&dirs, ROOT, false, true));
    }

    #[test]
    fn volume_root_is_exempt_from_presence_check() {
        // FRN 5 is never emitted as an ordinary record; an empty-of-root
        // map with no disk children is still plausible for the volume root.
        let dirs = dir_map(&[]);
        assert!(enumeration_is_plausible(&dirs, 5, true, false));
    }

    #[test]
    fn volume_root_with_disk_children_requires_a_child_in_map() {
        let empty = dir_map(&[]);
        assert!(!enumeration_is_plausible(&empty, 5, true, true));
        let with_child = dir_map(&[(200, 5, "Windows", false)]);
        assert!(enumeration_is_plausible(&with_child, 5, true, true));
    }

    #[test]
    fn reported_underreport_scenario_is_rejected() {
        // Reconstruct "6 unrelated records" through the real map builder,
        // then scan a subdirectory whose FRN is not among them.
        let records = vec![
            dir_rec(11, 5, 0, "$Extend"),
            dir_rec(12, 11, 0, "$Deleted"),
            file_rec(13, 5, "pagefile.sys"),
            file_rec(14, 5, "hiberfil.sys"),
            dir_rec(15, 5, 0, "System Volume Information"),
            file_rec(16, 15, "tracking.log"),
        ];
        let dirs = build_dir_map(records.into_iter(), usize::MAX).expect("under cap");
        let scanned_root_frn = 987_654u64; // a real user dir, absent above
        assert!(!enumeration_is_plausible(
            &dirs,
            scanned_root_frn,
            false,
            true
        ));
    }

    proptest! {
        /// Property (AGENTS §7): a healthy map (contains the root and one of
        /// its children) is ALWAYS trusted — the guard must never divert a
        /// correct fast scan (a false fallback is silent perf loss).
        #[test]
        fn prop_healthy_map_is_always_plausible(
            root_frn in 16u64..1_000_000,
            child_frn in 1_000_001u64..2_000_000,
            is_vol_root in any::<bool>(),
            has_disk_child in any::<bool>(),
            noise in proptest::collection::vec((2_000_001u64..3_000_000, 0u64..16), 0..8),
        ) {
            let mut entries: Vec<(u64, u64, &str, bool)> =
                vec![(root_frn, 5, "root", false), (child_frn, root_frn, "child", false)];
            for (frn, parent) in &noise {
                entries.push((*frn, *parent, "n", false));
            }
            let dirs = dir_map(&entries);
            prop_assert!(enumeration_is_plausible(&dirs, root_frn, is_vol_root, has_disk_child));
        }

        /// Property: for a non-volume-root scan, a map that lacks the
        /// scanned root is ALWAYS rejected — truncation must be caught.
        #[test]
        fn prop_missing_subdir_root_is_always_rejected(
            root_frn in 16u64..1_000_000,
            has_disk_child in any::<bool>(),
            noise in proptest::collection::vec((1_000_001u64..2_000_000, 0u64..16), 0..8),
        ) {
            let entries: Vec<(u64, u64, &str, bool)> = noise
                .iter()
                .map(|(frn, parent)| (*frn, *parent, "n", false))
                .collect();
            let dirs = dir_map(&entries);
            prop_assume!(!dirs.contains_key(&root_frn));
            prop_assert!(!enumeration_is_plausible(&dirs, root_frn, false, has_disk_child));
        }
    }

    proptest! {
        /// Property (AGENTS §7): any syntactically valid record built from
        /// arbitrary field values must parse back to exactly those values.
        #[test]
        fn prop_valid_record_roundtrips(
            frn in any::<u64>(),
            parent in any::<u64>(),
            attrs in any::<u32>(),
            name in "[^\u{0000}\u{FFFE}\u{FFFF}]{1,64}",
        ) {
            let buf = build_record(frn, parent, attrs, &name);
            let rec = parse_usn_record(&buf).expect("valid record must parse");
            prop_assert_eq!(rec.file_reference, frn);
            prop_assert_eq!(rec.parent_reference, parent);
            prop_assert_eq!(rec.attributes, attrs);
            prop_assert_eq!(rec.reason, 0);
            prop_assert_eq!(rec.name, name);
        }

        /// Property: parsing arbitrary bytes never panics, and any record
        /// it does accept carries a non-empty name (the invariant the
        /// scanner and the fuzzer rely on).
        #[test]
        fn prop_arbitrary_bytes_never_panic(
            data in proptest::collection::vec(any::<u8>(), 0..256),
        ) {
            if let Some(rec) = parse_usn_record(&data) {
                prop_assert!(!rec.name.is_empty());
                let _ = rec.is_visible_file();
            }
        }
    }
}
