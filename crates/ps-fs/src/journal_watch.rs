//! Batch 1B-J: journal-backed change source — the production consumer of
//! [`crate::usn_journal::read_events`].
//!
//! The USN journal is the durable change log (doc §12.1): unlike a
//! ReadDirectoryChangesW hint it survives daemon restarts and never
//! silently overflows. Journal records speak in file reference numbers;
//! this module bridges them back to watch paths with a [`DirTable`] built
//! once from an MFT directory pass, then emits exactly the same
//! [`WatchEvent`] stream the notify backends produce, so every downstream
//! consumer (engine attach path, reconciler) is source-agnostic.
//!
//! The FRN→path bridge is pure and platform-neutral (fully tested on every
//! host OS); only table seeding and the poll thread touch Win32. All FRNs
//! pass through [`MFT_FRN_MASK`](crate::usn): high sequence bits differ
//! between the MFT stream and `GetFileInformationByHandle`, low 48 bits are
//! the stable identity (lesson of the fast-scan fix).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::usn_journal::JournalEvent;
use crate::usn_record::MFT_FRN_MASK;
use crate::watcher::{WatchEvent, WatchEventKind};

/// Hard cap on directory table entries (AGENTS: bounded by design). A
/// volume exceeding it is refused by [`journal_supported`] and the watcher
/// falls back to the native backend instead of growing unbounded.
pub const MAX_TABLE_DIRS: usize = 4_000_000;

/// Safety cap on parent-chain walk depth during resolve: NTFS has no
/// directory cycles, so a longer chain can only mean corrupt input.
const MAX_CHAIN_DEPTH: usize = 512;

/// FRN → (parent FRN, name) map for one watch root's volume. Resolution
/// walks the chain up to the root FRN, so a subtree rename is a single
/// entry update (paths recompute from the new ancestor).
#[derive(Debug, Default, Clone)]
pub struct DirTable {
    root_frn: u64,
    entries: HashMap<u64, (u64, String)>,
}

impl DirTable {
    #[must_use]
    pub fn new(root_frn: u64) -> Self {
        Self {
            root_frn: root_frn & MFT_FRN_MASK,
            entries: HashMap::new(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Register/refresh a directory. Returns false when the table is at
    /// capacity and the insert was refused (caller treats as unsupported).
    pub fn insert_dir(&mut self, frn: u64, parent: u64, name: &str) -> bool {
        let frn = frn & MFT_FRN_MASK;
        let parent = parent & MFT_FRN_MASK;
        if !self.entries.contains_key(&frn) && self.entries.len() >= MAX_TABLE_DIRS {
            return false;
        }
        self.entries.insert(frn, (parent, name.to_owned()));
        true
    }

    pub fn remove(&mut self, frn: u64) {
        self.entries.remove(&(frn & MFT_FRN_MASK));
    }

    /// Absolute path of `frn` under `watch_root`, or `None` when the frn
    /// is unknown, escapes the root, or the chain is corrupt/too deep.
    #[must_use]
    pub fn resolve(&self, frn: u64, watch_root: &Path) -> Option<PathBuf> {
        let mut frn = frn & MFT_FRN_MASK;
        let mut names: Vec<&str> = Vec::new();
        let mut depth = 0usize;
        loop {
            if frn == self.root_frn {
                let mut path = watch_root.to_path_buf();
                for name in names.iter().rev() {
                    path.push(name);
                }
                return Some(path);
            }
            let (parent, name) = self.entries.get(&frn)?;
            names.push(name.as_str());
            frn = *parent;
            depth += 1;
            if depth > MAX_CHAIN_DEPTH {
                return None;
            }
        }
    }
}

/// Outcome of bridging one batch of journal events.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BridgeOutcome {
    /// Path events in journal order (rename = Remove then Create).
    pub events: Vec<WatchEvent>,
    /// Events whose parent frn was not in the table.
    pub unresolved: usize,
    /// Whether the caller must force a reconciliation scan: on the first
    /// (startup) tick the table was built from an MFT pass racing the
    /// cursor, so an unresolved parent could be a real in-subtree miss —
    /// reconcile. On later ticks it can only be out-of-subtree churn
    /// (total journal order guarantees in-subtree dirs emit their own
    /// Created event before their children's events).
    pub reconcile: bool,
}

/// Bridge journal events to watch events, maintaining `table` along the
/// way. `probe` answers "is this path a directory now" (injected so the
/// core stays pure); registered dirs make their future children
/// resolvable. `watch_root` is the spelling events must carry (the same
/// anchor discipline the notify backend applies after re-anchoring).
pub fn bridge_events(
    events: &[JournalEvent],
    table: &mut DirTable,
    watch_root: &Path,
    startup: bool,
    probe: &mut dyn FnMut(&Path) -> bool,
) -> BridgeOutcome {
    let mut out = BridgeOutcome::default();
    for event in events {
        match event {
            JournalEvent::Created {
                frn,
                parent_frn,
                name,
            } => {
                let Some(dir) = table.resolve(*parent_frn, watch_root) else {
                    out.unresolved += 1;
                    continue;
                };
                let path = dir.join(name);
                if probe(&path) && !table.insert_dir(*frn, *parent_frn, name) {
                    out.reconcile = true; // table cap hit: caller must rescan
                }
                out.events.push(WatchEvent {
                    path,
                    kind: WatchEventKind::Create,
                });
            }
            JournalEvent::Changed {
                parent_frn, name, ..
            } => {
                let Some(dir) = table.resolve(*parent_frn, watch_root) else {
                    out.unresolved += 1;
                    continue;
                };
                out.events.push(WatchEvent {
                    path: dir.join(name),
                    kind: WatchEventKind::Modify,
                });
            }
            JournalEvent::Deleted {
                frn,
                parent_frn,
                name,
            } => {
                table.remove(*frn);
                let Some(dir) = table.resolve(*parent_frn, watch_root) else {
                    out.unresolved += 1;
                    continue;
                };
                out.events.push(WatchEvent {
                    path: dir.join(name),
                    kind: WatchEventKind::Remove,
                });
            }
            JournalEvent::Renamed {
                frn,
                old,
                new_parent_frn,
                new_name,
            } => {
                // Old path first (indexers delete then insert), when the
                // RENAME_OLD pairing survived; an unpaired rename still
                // emits the Create side.
                if let Some((old_parent, old_name)) = old {
                    // The old parent may itself have moved away since; if
                    // unresolvable, only the new side surfaces — the
                    // indexer's upsert + reconcile sweep cover it.
                    if let Some(dir) = table.resolve(*old_parent, watch_root) {
                        out.events.push(WatchEvent {
                            path: dir.join(old_name),
                            kind: WatchEventKind::Remove,
                        });
                    }
                }
                let Some(dir) = table.resolve(*new_parent_frn, watch_root) else {
                    out.unresolved += 1;
                    continue;
                };
                let path = dir.join(new_name);
                table.remove(*frn);
                if probe(&path) && !table.insert_dir(*frn, *new_parent_frn, new_name) {
                    out.reconcile = true;
                }
                out.events.push(WatchEvent {
                    path,
                    kind: WatchEventKind::Create,
                });
            }
        }
    }
    if startup && out.unresolved > 0 {
        out.reconcile = true;
    }
    out
}

// ---- Windows backend: table seeding + poll thread ----

#[cfg(windows)]
use crate::queue::BoundedQueue;
#[cfg(windows)]
use crate::usn_journal;
#[cfg(windows)]
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};

/// True when `root` sits on an NTFS volume with a usable USN journal and
/// a fresh cursor can be obtained (probes/tests/service decision point).
#[cfg(windows)]
#[must_use]
pub fn journal_supported(root: &Path) -> bool {
    let Some(letter) = crate::usn::disk_letter(root) else {
        return false;
    };
    if !crate::usn::is_ntfs(letter) {
        return false;
    }
    usn_journal::fresh_cursor(letter).is_ok()
}

#[cfg(not(windows))]
#[must_use]
pub fn journal_supported(_root: &Path) -> bool {
    false
}

/// A fresh cursor pinned to the live journal's current end, taken before
/// the slow table build so no change during the build is skipped.
#[cfg(windows)]
pub(crate) fn fresh_cursor_for(root: &Path) -> Option<crate::usn_journal::UsnCursor> {
    let letter = crate::usn::disk_letter(root)?;
    usn_journal::fresh_cursor(letter).ok()
}

/// Journal polling parameters shared by the thread and its constructor.
#[cfg(windows)]
pub(crate) struct JournalConfig {
    pub interval: std::time::Duration,
    pub queue_cap: usize,
    pub saved_cursor: Option<crate::usn_journal::UsnCursor>,
}

/// Shared plumbing the poll thread drives: the bounded event queue, the
/// one-shot reconcile flag, the cooperative stop flag, and the published
/// cursor slot the daemon persists across restarts.
#[cfg(windows)]
pub(crate) struct JournalHandles {
    pub queue: Arc<BoundedQueue<WatchEvent>>,
    pub reconcile: Arc<AtomicBool>,
    pub stop: Arc<AtomicBool>,
    pub published: Arc<std::sync::Mutex<Option<crate::usn_journal::UsnCursor>>>,
}

/// Seed the directory table from one MFT directory pass. Returns `None`
/// on any pre-emission failure (no volume access, stream error, table
/// cap) so the caller can fall back to the native backend cleanly.
#[cfg(windows)]
pub(crate) fn build_table(root: &Path) -> Option<DirTable> {
    let letter = crate::usn::disk_letter(root)?;
    let root_frn = crate::usn::root_frn(root)?;
    let mut table = DirTable::new(root_frn);
    let mut stream = crate::usn::volume_stream(letter)?;
    for record in &mut stream {
        if record.is_directory()
            && !table.insert_dir(record.file_reference, record.parent_reference, &record.name)
        {
            return None; // volume exceeds the bounded table: unsupported
        }
    }
    if stream.take_error().is_some() {
        return None;
    }
    Some(table)
}

/// The running journal poll thread: owns the DirTable, advances the
/// cursor, and publishes its latest 32-byte encoding for persistence.
#[cfg(windows)]
pub(crate) fn spawn_journal_thread(
    watch_root: PathBuf,
    anchor: PathBuf,
    table: DirTable,
    config: JournalConfig,
    handles: JournalHandles,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let letter = crate::usn::disk_letter(&watch_root)
        .ok_or_else(|| std::io::Error::other("journal root lacks a drive letter"))?;
    let JournalConfig {
        interval,
        queue_cap,
        saved_cursor,
    } = config;
    let JournalHandles {
        queue,
        reconcile,
        stop,
        published,
    } = handles;
    let handle = std::thread::Builder::new()
        .name(format!("ps-journal-{}", watch_root.display()))
        .spawn(move || {
            let mut table = table;
            let mut cursor = saved_cursor;
            let mut startup = true;
            while !stop.load(Ordering::SeqCst) {
                // A missing cursor (cold start, or cleared after an
                // invalidation whose fresh_cursor also failed) is refilled
                // from the live journal; if even that fails we reconcile
                // and retry next tick rather than spin.
                if cursor.is_none() {
                    match usn_journal::fresh_cursor(letter) {
                        Ok(c) => cursor = Some(c),
                        Err(_) => {
                            reconcile.store(true, Ordering::SeqCst);
                            sleep_or_stop(&stop, interval);
                            continue;
                        }
                    }
                }
                let Some(cur) = cursor else {
                    // Unreachable: the block above guarantees Some unless
                    // fresh_cursor raced to None, handled by `continue`.
                    sleep_or_stop(&stop, interval);
                    continue;
                };
                match usn_journal::read_events(letter, cur, queue_cap.max(1)) {
                    Ok((events, next)) => {
                        let outcome =
                            bridge_events(&events, &mut table, &watch_root, startup, &mut |p| {
                                p.is_dir()
                            });
                        if outcome.reconcile {
                            reconcile.store(true, Ordering::SeqCst);
                        }
                        for mut event in outcome.events {
                            // Re-anchor from the canonical root spelling
                            // to the caller's (same rule as the notify
                            // backend sink).
                            if let Ok(rel) = event.path.strip_prefix(&watch_root) {
                                event.path = anchor.join(rel);
                            }
                            if queue
                                .push_timeout(event, std::time::Duration::from_millis(100))
                                .is_err()
                            {
                                // Overflow: drop-then-reconcile, doc §36.
                                reconcile.store(true, Ordering::SeqCst);
                            }
                        }
                        cursor = Some(next);
                        if let Ok(mut slot) = published.lock() {
                            *slot = Some(next);
                        }
                        // Only after a successful bridge does the startup
                        // safety net stand down.
                        startup = false;
                    }
                    Err(crate::FsError::JournalInvalidated { .. }) => {
                        // Journal recreated (reformat/delete): durable
                        // answer is a full rescan + fresh position.
                        reconcile.store(true, Ordering::SeqCst);
                        cursor = usn_journal::fresh_cursor(letter).ok();
                        if let Some(new_table) = build_table(&watch_root) {
                            table = new_table;
                        }
                        startup = true;
                    }
                    Err(_) => {
                        // Transient or unsupported: keep the flag hot and
                        // retry next tick; persistent failures converge
                        // through the reconcile loop.
                        reconcile.store(true, Ordering::SeqCst);
                    }
                }
                sleep_or_stop(&stop, interval);
            }
        })?;
    Ok(handle)
}

#[cfg(windows)]
fn sleep_or_stop(stop: &AtomicBool, interval: std::time::Duration) {
    // Sleep in small quanta so stop() is responsive well below `interval`.
    let mut slept = std::time::Duration::ZERO;
    let quantum = std::time::Duration::from_millis(50);
    while slept < interval && !stop.load(Ordering::SeqCst) {
        std::thread::sleep(quantum.min(interval - slept));
        slept += quantum;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: u64 = 0x0000_0000_0001_0000;
    const SEQ_BITS: u64 = 0x0001_0000_0000_0000;

    fn table() -> DirTable {
        // root frn carries a sequence in the high bits to prove masking.
        DirTable::new(ROOT | 0xABCD_0000_0000_0000)
    }

    fn watch() -> PathBuf {
        PathBuf::from("/watch")
    }

    fn never_dir() -> impl FnMut(&Path) -> bool {
        |_| false
    }

    #[test]
    fn root_frn_resolves_to_watch_root() {
        let t = table();
        assert_eq!(t.resolve(ROOT, &watch()), Some(watch()));
    }

    #[test]
    fn high_sequence_bits_are_masked_on_resolve_and_insert() {
        let mut t = table();
        // Insert with sequence bits, resolve with a different sequence.
        t.insert_dir(5 | 0x1111_0000_0000_0000, ROOT, "dir");
        assert_eq!(
            t.resolve(5 | 0x9999_0000_0000_0000, &watch()),
            Some(watch().join("dir"))
        );
    }

    #[test]
    fn nested_chain_resolves_through_masked_parents() {
        let mut t = table();
        t.insert_dir(10, ROOT, "a");
        t.insert_dir(11, 10 | SEQ_BITS, "b");
        assert_eq!(t.resolve(11, &watch()), Some(watch().join("a").join("b")));
    }

    #[test]
    fn unknown_parent_is_unresolved() {
        let t = table();
        assert_eq!(t.resolve(999, &watch()), None);
    }

    #[test]
    fn parent_cycle_is_capped_not_infinite() {
        let mut t = table();
        t.insert_dir(7, 7, "loop"); // self-parent: only corrupt input does this
        assert_eq!(t.resolve(7, &watch()), None);
    }

    #[test]
    fn chain_deeper_than_cap_resolves_none() {
        let mut t = table();
        let deep = MAX_CHAIN_DEPTH as u64 + 10;
        for i in 1..=deep {
            t.insert_dir(i, i + 1, "x"); // each child points to a higher frn
        }
        // Chain from frn 1 never reaches root within the cap.
        assert_eq!(t.resolve(1, &watch()), None);
    }

    #[test]
    fn created_file_emits_create_under_parent() {
        let mut t = table();
        t.insert_dir(10, ROOT, "photos");
        let events = [JournalEvent::Created {
            frn: 42,
            parent_frn: 10,
            name: "a.jpg".into(),
        }];
        let out = bridge_events(&events, &mut t, &watch(), false, &mut never_dir());
        assert!(!out.reconcile);
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0].kind, WatchEventKind::Create);
        assert_eq!(out.events[0].path, watch().join("photos").join("a.jpg"));
    }

    #[test]
    fn created_directory_registers_so_children_resolve() {
        let mut t = table();
        let events = [JournalEvent::Created {
            frn: 20,
            parent_frn: ROOT,
            name: "sub".into(),
        }];
        let mut is_dir = |_: &Path| true;
        let out = bridge_events(&events, &mut t, &watch(), false, &mut is_dir);
        assert_eq!(out.events.len(), 1);
        // After registration a later child of frn 20 resolves.
        assert_eq!(t.resolve(20, &watch()), Some(watch().join("sub")));
    }

    #[test]
    fn created_file_is_not_registered_as_dir() {
        let mut t = table();
        let events = [JournalEvent::Created {
            frn: 20,
            parent_frn: ROOT,
            name: "f.txt".into(),
        }];
        let _ = bridge_events(&events, &mut t, &watch(), false, &mut never_dir());
        assert_eq!(t.resolve(20, &watch()), None);
    }

    #[test]
    fn deleted_unregisters_and_emits_remove() {
        let mut t = table();
        t.insert_dir(10, ROOT, "d");
        let events = [JournalEvent::Deleted {
            frn: 10,
            parent_frn: ROOT,
            name: "d".into(),
        }];
        let out = bridge_events(&events, &mut t, &watch(), false, &mut never_dir());
        assert_eq!(out.events[0].kind, WatchEventKind::Remove);
        assert!(t.is_empty());
    }

    #[test]
    fn paired_rename_is_remove_then_create_and_moves_subtree() {
        let mut t = table();
        t.insert_dir(10, ROOT, "old");
        t.insert_dir(11, 10, "child"); // dir under the renamed subtree
        let events = [JournalEvent::Renamed {
            frn: 10,
            old: Some((ROOT, "old".into())),
            new_parent_frn: ROOT,
            new_name: "new".into(),
        }];
        let mut is_dir = |p: &Path| p == watch().join("new");
        let out = bridge_events(&events, &mut t, &watch(), false, &mut is_dir);
        assert_eq!(
            out.events.iter().map(|e| e.kind).collect::<Vec<_>>(),
            vec![WatchEventKind::Remove, WatchEventKind::Create]
        );
        assert_eq!(out.events[0].path, watch().join("old"));
        assert_eq!(out.events[1].path, watch().join("new"));
        // The moved dir is registered, so its child recomputes under /new.
        assert_eq!(
            t.resolve(11, &watch()),
            Some(watch().join("new").join("child"))
        );
    }

    #[test]
    fn unpaired_rename_still_emits_create() {
        let mut t = table();
        let events = [JournalEvent::Renamed {
            frn: 30,
            old: None, // RENAME_OLD was evicted by the cap
            new_parent_frn: ROOT,
            new_name: "here".into(),
        }];
        let out = bridge_events(&events, &mut t, &watch(), false, &mut never_dir());
        assert_eq!(out.events.len(), 1);
        assert_eq!(out.events[0].kind, WatchEventKind::Create);
    }

    #[test]
    fn changed_emits_modify() {
        let mut t = table();
        t.insert_dir(10, ROOT, "dir");
        let events = [JournalEvent::Changed {
            frn: 42,
            parent_frn: 10,
            name: "a.txt".into(),
        }];
        let out = bridge_events(&events, &mut t, &watch(), false, &mut never_dir());
        assert_eq!(out.events[0].kind, WatchEventKind::Modify);
    }

    #[test]
    fn unresolved_parent_reconciles_only_at_startup() {
        let mut t = table();
        let events = [JournalEvent::Changed {
            frn: 99,
            parent_frn: 555, // never seen parent
            name: "x".into(),
        }];
        let out = bridge_events(&events, &mut t, &watch(), true, &mut never_dir());
        assert!(out.reconcile, "startup unresolved must force reconcile");
        assert_eq!(out.unresolved, 1);
        assert!(out.events.is_empty());
        let out = bridge_events(&events, &mut t, &watch(), false, &mut never_dir());
        assert!(!out.reconcile, "steady out-of-subtree churn is skipped");
        assert_eq!(out.unresolved, 1);
    }
}
