//! USN Journal incremental reading (doc §12.1 "Incremental changes",
//! Batch 1B-W). The journal is the persistent correctness source for the
//! watcher: events are derived from reason bits, and the cursor
//! (volume serial + journal id + next USN) survives daemon restarts.
//!
//! Pure parts (event state machine, cursor codec) are platform-neutral
//! and fully tested on every host OS; the Win32 calls live behind
//! `#[cfg(windows)]` gates in this same module. A journal id change
//! (reformat, journal deletion) surfaces as `FsError::JournalInvalidated`
//! — the caller answers it with a full reconciliation scan (§12.3),
//! never with silent data loss.

#[cfg(windows)]
use crate::FsError;
use crate::usn_record::UsnRecord;
#[cfg(windows)]
use crate::usn_record::parse_usn_record;
use std::collections::VecDeque;

/// USN_REASON_FILE_CREATE.
pub const REASON_FILE_CREATE: u32 = 0x0000_0100;
/// USN_REASON_FILE_DELETE.
pub const REASON_FILE_DELETE: u32 = 0x0000_0200;
/// USN_REASON_RENAME_OLD_NAME.
pub const REASON_RENAME_OLD: u32 = 0x0000_1000;
/// USN_REASON_RENAME_NEW_NAME.
pub const REASON_RENAME_NEW: u32 = 0x0000_2000;
/// DATA_EXTEND | DATA_OVERWRITE | DATA_TRUNCATION — content mutations.
pub const REASON_DATA_MASK: u32 = 0x0000_0007;

/// Cap on in-flight rename-old records; a well-formed journal pairs them
/// within a few records, so 1024 is generous. Bounded by design (AGENTS).
const PENDING_RENAMES_MAX: usize = 1024;

/// One derived change event for the reconcile layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalEvent {
    Created {
        frn: u64,
        parent_frn: u64,
        name: String,
    },
    Deleted {
        frn: u64,
        parent_frn: u64,
        name: String,
    },
    Renamed {
        frn: u64,
        /// `None` when the RENAME_OLD record was evicted (cap) or absent.
        old: Option<(u64, String)>,
        new_parent_frn: u64,
        new_name: String,
    },
    Changed {
        frn: u64,
        parent_frn: u64,
        name: String,
    },
}

/// In-flight rename-old slots, kept between batches so a rename split
/// across two read pages still pairs up.
#[derive(Debug, Default)]
pub struct RenamePending {
    slots: VecDeque<(u64, u64, String)>, // (frn, parent, old_name)
}

impl RenamePending {
    fn insert(&mut self, frn: u64, parent: u64, name: String) {
        while self.slots.len() >= PENDING_RENAMES_MAX {
            self.slots.pop_front(); // evict oldest
        }
        self.slots.push_back((frn, parent, name));
    }

    fn take(&mut self, frn: u64) -> Option<(u64, String)> {
        let index = self.slots.iter().position(|(f, _, _)| *f == frn)?;
        let (_, parent, name) = self.slots.remove(index)?;
        Some((parent, name))
    }
}

/// Derive change events from journal records. Priority per record:
/// Create > Delete > RenameNew > Data; records carrying none of those
/// reasons (security/EA/stream churn) are ignored. Delete also clears
/// any pending rename for the same file.
pub fn derive_events(
    records: impl Iterator<Item = UsnRecord>,
    pending: &mut RenamePending,
) -> Vec<JournalEvent> {
    let mut events = Vec::new();
    for record in records {
        let reason = record.reason;
        let name_empty = record.name.is_empty();
        if name_empty {
            continue; // nameless records never become events
        }
        if reason & REASON_FILE_CREATE != 0 {
            events.push(JournalEvent::Created {
                frn: record.file_reference,
                parent_frn: record.parent_reference,
                name: record.name,
            });
        } else if reason & REASON_FILE_DELETE != 0 {
            pending.take(record.file_reference); // rename→delete resolves here
            events.push(JournalEvent::Deleted {
                frn: record.file_reference,
                parent_frn: record.parent_reference,
                name: record.name,
            });
        } else if reason & REASON_RENAME_NEW != 0 {
            let old = pending.take(record.file_reference);
            events.push(JournalEvent::Renamed {
                frn: record.file_reference,
                old,
                new_parent_frn: record.parent_reference,
                new_name: record.name,
            });
        } else if reason & REASON_RENAME_OLD != 0 {
            pending.insert(record.file_reference, record.parent_reference, record.name);
        } else if reason & REASON_DATA_MASK != 0 {
            events.push(JournalEvent::Changed {
                frn: record.file_reference,
                parent_frn: record.parent_reference,
                name: record.name,
            });
        }
    }
    events
}

// ---- cursor codec (32 bytes, versioned) ----

/// Persisted journal position (doc §12.1: journal id + next USN + volume
/// identity). Encoded as `USNC` | version(1) | reserved | volume_serial |
/// journal_id | next_usn — 32 bytes exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsnCursor {
    pub volume_serial: u64,
    pub journal_id: u64,
    pub next_usn: u64,
}

const CURSOR_MAGIC: [u8; 4] = *b"USNC";
const CURSOR_VERSION: u16 = 1;
pub const CURSOR_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorError {
    /// Truncated or wrong magic.
    Corrupt,
    /// Well-formed but written by a different codec version.
    Version,
}

impl UsnCursor {
    #[must_use]
    pub fn encode(&self) -> [u8; CURSOR_LEN] {
        let mut out = [0u8; CURSOR_LEN];
        out[0..4].copy_from_slice(&CURSOR_MAGIC);
        out[4..6].copy_from_slice(&CURSOR_VERSION.to_le_bytes());
        // 6..8 reserved zeros
        out[8..16].copy_from_slice(&self.volume_serial.to_le_bytes());
        out[16..24].copy_from_slice(&self.journal_id.to_le_bytes());
        out[24..32].copy_from_slice(&self.next_usn.to_le_bytes());
        out
    }

    /// Strict decode: truncated, wrong-magic, wrong-version and non-zero
    /// reserved bytes are all rejected — a silently misread cursor would
    /// skip journal events.
    pub fn decode(bytes: &[u8]) -> Result<UsnCursor, CursorError> {
        if bytes.len() != CURSOR_LEN || bytes[0..4] != CURSOR_MAGIC {
            return Err(CursorError::Corrupt);
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != CURSOR_VERSION {
            return Err(CursorError::Version);
        }
        // Reserved bytes must be zero so encode/decode form a canonical
        // round-trip; anything else is corrupt input.
        if bytes[6] != 0 || bytes[7] != 0 {
            return Err(CursorError::Corrupt);
        }
        let read_u64 = |off: usize| -> u64 {
            let mut b = [0u8; 8];
            b.copy_from_slice(&bytes[off..off + 8]);
            u64::from_le_bytes(b)
        };
        Ok(UsnCursor {
            volume_serial: read_u64(8),
            journal_id: read_u64(16),
            next_usn: read_u64(24),
        })
    }
}

// ---- Win32 journal access ----

#[cfg(windows)]
mod ffi {
    use super::*;
    use crate::usn::RawHandle;
    use std::io;
    use windows_sys::Win32::Foundation::{
        ERROR_HANDLE_EOF, GENERIC_READ, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    /// CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 61, METHOD_BUFFERED, FILE_ANY_ACCESS).
    const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
    /// CTL_CODE(FILE_DEVICE_FILE_SYSTEM, 46, METHOD_NEITHER, FILE_ANY_ACCESS).
    /// Validated against a live journal (diag + e2e green) with the exact
    /// 40-byte READ_USN_JOURNAL_DATA_V0 input below.
    const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;
    /// Fixed journal page buffer (same discipline as MFT enumeration).
    const JOURNAL_PAGE_BYTES: usize = 64 * 1024;
    /// READ_USN_JOURNAL_DATA_V0 (40 bytes, exact field order and widths
    /// per wingnt: StartUsn i64, ReasonMask u32, ReturnOnlyOnClose u32,
    /// Timeout LARGE_INTEGER i64, BytesToWaitFor i64, UsnJournalID u64).
    /// A wrong size/layout makes DeviceIoControl fail with ERROR_-
    /// USER_BUFFER_MISSING (1784) — caught only against a real journal.
    #[repr(C)]
    struct ReadUsnJournalData {
        start_usn: i64,
        reason_mask: u32,
        return_only_on_close: u32,
        timeout: i64,
        bytes_to_wait_for: i64,
        usn_journal_id: u64,
    }

    // Layout regression guard: a wrong size silently breaks the FSCTL.
    const _: () = assert!(core::mem::size_of::<ReadUsnJournalData>() == 40);

    /// USN_JOURNAL_DATA_V0 output layout.
    #[derive(Debug, Clone, Copy)]
    pub struct JournalInfo {
        pub journal_id: u64,
        pub first_usn: u64,
        pub next_usn: u64,
        pub lowest_valid_usn: u64,
        pub max_usn: u64,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_volume(letter: u8) -> io::Result<RawHandle> {
        let path = wide(&format!("\\\\.\\{}:", letter as char));
        // SAFETY: path is a null-terminated wide string; the handle is
        // wrapped in RawHandle for RAII close. Read-only volume access.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::from_raw_os_error(
                unsafe { GetLastError() } as i32
            ));
        }
        Ok(RawHandle(handle))
    }

    /// Volume serial for cursor identity (doc §12.1 "volume identity").
    pub fn volume_serial(letter: u8) -> io::Result<u64> {
        use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
        let root = wide(&format!("{}:\\", letter as char));
        let mut serial: u32 = 0;
        // SAFETY: all buffers are either null (unused outputs) or the
        // live `serial` u32 sized to its count parameter.
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                std::ptr::null_mut(),
                0,
                &mut serial,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        if ok == 0 {
            return Err(io::Error::from_raw_os_error(
                unsafe { GetLastError() } as i32
            ));
        }
        Ok(u64::from(serial))
    }

    /// FSCTL_QUERY_USN_JOURNAL.
    pub fn query_journal(letter: u8) -> io::Result<JournalInfo> {
        let volume = open_volume(letter)?;
        let mut out = [0u8; 56];
        let mut returned: u32 = 0;
        // SAFETY: out is a live 56-byte buffer matching USN_JOURNAL_DATA_V0;
        // no overlapped I/O, the call blocks until complete.
        let ok = unsafe {
            DeviceIoControl(
                volume.0,
                FSCTL_QUERY_USN_JOURNAL,
                std::ptr::null(),
                0,
                out.as_mut_ptr() as *mut core::ffi::c_void,
                out.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::from_raw_os_error(
                unsafe { GetLastError() } as i32
            ));
        }
        let read_u64 = |off: usize| -> u64 {
            let mut b = [0u8; 8];
            b.copy_from_slice(&out[off..off + 8]);
            u64::from_le_bytes(b)
        };
        Ok(JournalInfo {
            journal_id: read_u64(0),
            first_usn: read_u64(8),
            next_usn: read_u64(16),
            lowest_valid_usn: read_u64(24),
            max_usn: read_u64(32),
        })
    }

    /// One FSCTL_READ_USN_JOURNAL page: returns (next_usn, records).
    pub fn read_page(
        letter: u8,
        journal_id: u64,
        start_usn: u64,
    ) -> io::Result<(u64, Vec<UsnRecord>)> {
        let volume = open_volume(letter)?;
        let input = ReadUsnJournalData {
            start_usn: start_usn as i64,
            reason_mask: u32::MAX,
            return_only_on_close: 0,
            timeout: 0,
            bytes_to_wait_for: 0, // poll: return whatever is available now
            usn_journal_id: journal_id,
        };
        let mut out = vec![0u8; JOURNAL_PAGE_BYTES];
        let mut returned: u32 = 0;
        // SAFETY: input is a fully initialized #[repr(C)] 40-byte struct
        // matching READ_USN_JOURNAL_DATA_V0; out is a live buffer with its
        // true length; returned receives the byte count.
        let ok = unsafe {
            DeviceIoControl(
                volume.0,
                FSCTL_READ_USN_JOURNAL,
                &input as *const ReadUsnJournalData as *const core::ffi::c_void,
                std::mem::size_of::<ReadUsnJournalData>() as u32,
                out.as_mut_ptr() as *mut core::ffi::c_void,
                out.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        let returned = returned as usize;
        if returned < 8 {
            return Err(io::Error::other("journal page shorter than header"));
        }
        let next_usn = u64::from_le_bytes(out[0..8].try_into().expect("8 bytes"));
        let mut records = Vec::new();
        let mut off = 8;
        while off + 4 <= returned {
            let len =
                u32::from_le_bytes([out[off], out[off + 1], out[off + 2], out[off + 3]]) as usize;
            if len == 0 || off + len > returned {
                break; // corrupt page tail: keep what parsed so far
            }
            if let Some(rec) = parse_usn_record(&out[off..off + len]) {
                records.push(rec);
            }
            off += len;
        }
        Ok((next_usn, records))
    }

    /// Read journal pages until exhausted or `max_events` derived. Returns
    /// the events plus the advanced cursor. Journal id mismatch surfaces
    /// as `FsError::JournalInvalidated` (caller rescans).
    pub fn read_events(
        letter: u8,
        cursor: UsnCursor,
        max_events: usize,
    ) -> Result<(Vec<JournalEvent>, UsnCursor), FsError> {
        let serial = volume_serial(letter).map_err(FsError::Io)?;
        if serial != cursor.volume_serial {
            return Err(FsError::JournalInvalidated {
                expected: cursor.journal_id,
            });
        }
        let info = query_journal(letter).map_err(FsError::Io)?;
        if info.journal_id != cursor.journal_id {
            return Err(FsError::JournalInvalidated {
                expected: cursor.journal_id,
            });
        }
        let mut events = Vec::new();
        let mut pending = RenamePending::default();
        let mut usn = cursor.next_usn;
        while events.len() < max_events {
            let (next, records) = match read_page(letter, cursor.journal_id, usn) {
                Ok(page) => page,
                // ERROR_HANDLE_EOF on a journal read means "caught up" —
                // a normal terminal state, not a failure.
                Err(err) if err.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) => break,
                Err(err) => return Err(FsError::Io(err)),
            };
            let page_advanced = next > usn && !records.is_empty();
            events.extend(derive_events(records.into_iter(), &mut pending));
            if !page_advanced {
                break; // no forward progress / caught up
            }
            usn = next;
        }
        Ok((
            events,
            UsnCursor {
                volume_serial: serial,
                journal_id: cursor.journal_id,
                next_usn: usn,
            },
        ))
    }

    /// Fresh cursor from the live journal (first boot / after invalidation).
    pub fn fresh_cursor(letter: u8) -> Result<UsnCursor, FsError> {
        let serial = volume_serial(letter).map_err(FsError::Io)?;
        let info = query_journal(letter).map_err(FsError::Io)?;
        Ok(UsnCursor {
            volume_serial: serial,
            journal_id: info.journal_id,
            next_usn: info.next_usn,
        })
    }
}

#[cfg(windows)]
pub use ffi::{JournalInfo, fresh_cursor, query_journal, read_events, volume_serial};

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn rec(frn: u64, parent: u64, reason: u32, name: &str) -> UsnRecord {
        UsnRecord {
            file_reference: frn,
            parent_reference: parent,
            attributes: 0x20,
            reason,
            name: name.to_owned(),
        }
    }

    // ---- derive_events ----

    #[test]
    fn create_reason_maps_to_created() {
        let mut pending = RenamePending::default();
        let events = derive_events(
            [rec(1, 10, REASON_FILE_CREATE, "new.txt")].into_iter(),
            &mut pending,
        );
        assert_eq!(
            events,
            [JournalEvent::Created {
                frn: 1,
                parent_frn: 10,
                name: "new.txt".into()
            }]
        );
    }

    #[test]
    fn delete_reason_maps_to_deleted_and_clears_pending_rename() {
        let mut pending = RenamePending::default();
        pending.insert(5, 50, "old.txt".into());
        let events = derive_events(
            [rec(
                5,
                50,
                REASON_FILE_DELETE | REASON_RENAME_OLD,
                "old.txt",
            )]
            .into_iter(),
            &mut pending,
        );
        // Delete has priority; the pending slot is consumed either way.
        assert!(matches!(events[0], JournalEvent::Deleted { frn: 5, .. }));
        assert!(pending.take(5).is_none());
    }

    #[test]
    fn rename_pair_across_batches_pairs_up() {
        let mut pending = RenamePending::default();
        let first = derive_events(
            [rec(7, 70, REASON_RENAME_OLD, "a.txt")].into_iter(),
            &mut pending,
        );
        assert!(first.is_empty()); // deferred until the NEW record arrives
        let second = derive_events(
            [rec(7, 80, REASON_RENAME_NEW, "b.txt")].into_iter(),
            &mut pending,
        );
        assert_eq!(
            second,
            [JournalEvent::Renamed {
                frn: 7,
                old: Some((70, "a.txt".into())),
                new_parent_frn: 80,
                new_name: "b.txt".into()
            }]
        );
    }

    #[test]
    fn orphan_rename_new_yields_unknown_old() {
        let mut pending = RenamePending::default();
        let events = derive_events(
            [rec(9, 90, REASON_RENAME_NEW, "x.txt")].into_iter(),
            &mut pending,
        );
        assert!(matches!(
            &events[0],
            JournalEvent::Renamed { old: None, .. }
        ));
    }

    #[test]
    fn data_reasons_map_to_changed() {
        for reason in [0x1, 0x2, 0x4] {
            let mut pending = RenamePending::default();
            let events = derive_events([rec(2, 20, reason, "f.bin")].into_iter(), &mut pending);
            assert!(
                matches!(events[0], JournalEvent::Changed { .. }),
                "{reason:#x}"
            );
        }
    }

    #[test]
    fn irrelevant_reasons_are_ignored() {
        for reason in [0x800, 0x400, 0x0040_0000, 0] {
            let mut pending = RenamePending::default();
            let events = derive_events([rec(3, 30, reason, "f.txt")].into_iter(), &mut pending);
            assert!(events.is_empty(), "{reason:#x}");
        }
    }

    #[test]
    fn create_wins_over_data_bits_on_same_record() {
        let mut pending = RenamePending::default();
        let events = derive_events(
            [rec(
                4,
                40,
                REASON_FILE_CREATE | REASON_DATA_MASK,
                "fresh.txt",
            )]
            .into_iter(),
            &mut pending,
        );
        assert!(matches!(events[0], JournalEvent::Created { .. }));
    }

    #[test]
    fn pending_rename_cap_evicts_oldest() {
        let mut pending = RenamePending::default();
        for i in 0..(PENDING_RENAMES_MAX + 10) {
            pending.insert(u64::try_from(i).expect("bounded"), 1, format!("{i}.txt"));
        }
        // Oldest evicted, newest still resolvable.
        assert!(pending.take(0).is_none());
        assert_eq!(pending.slots.len(), PENDING_RENAMES_MAX);
        let last = u64::try_from(PENDING_RENAMES_MAX + 9).expect("bounded");
        assert!(pending.take(last).is_some());
        assert_eq!(pending.slots.len(), PENDING_RENAMES_MAX - 1);
    }

    #[test]
    fn empty_and_nameless_records_derive_nothing() {
        let mut pending = RenamePending::default();
        assert!(derive_events(std::iter::empty(), &mut pending).is_empty());
        let events = derive_events(
            [rec(1, 1, REASON_FILE_CREATE, "")].into_iter(),
            &mut pending,
        );
        assert!(events.is_empty(), "nameless record never becomes an event");
    }

    // ---- cursor codec ----

    #[test]
    fn cursor_encode_decode_roundtrips() {
        let cursor = UsnCursor {
            volume_serial: 0x1234_5678_9abc_def0,
            journal_id: 0xdead_beef_cafe_babe,
            next_usn: 0x0100_0000_0000_0042,
        };
        assert_eq!(UsnCursor::decode(&cursor.encode()).expect("decode"), cursor);
    }

    #[test]
    fn cursor_rejects_truncation_and_bad_magic() {
        let cursor = UsnCursor {
            volume_serial: 1,
            journal_id: 2,
            next_usn: 3,
        };
        let encoded = cursor.encode();
        for len in [0usize, 4, 16, CURSOR_LEN - 1] {
            assert_eq!(
                UsnCursor::decode(&encoded[..len]),
                Err(CursorError::Corrupt)
            );
        }
        let mut bad_magic = encoded;
        bad_magic[0] = b'X';
        assert_eq!(UsnCursor::decode(&bad_magic), Err(CursorError::Corrupt));
        // Oversized input is also corrupt (exactly 32 bytes or nothing).
        let mut oversized = encoded.to_vec();
        oversized.push(0);
        assert_eq!(UsnCursor::decode(&oversized), Err(CursorError::Corrupt));
    }

    #[test]
    fn cursor_rejects_unknown_version() {
        let cursor = UsnCursor {
            volume_serial: 1,
            journal_id: 2,
            next_usn: 3,
        };
        let mut encoded = cursor.encode();
        encoded[4..6].copy_from_slice(&2u16.to_le_bytes());
        assert_eq!(UsnCursor::decode(&encoded), Err(CursorError::Version));
    }

    #[test]
    fn cursor_zero_values_roundtrip() {
        let cursor = UsnCursor {
            volume_serial: 0,
            journal_id: 0,
            next_usn: 0,
        };
        assert_eq!(UsnCursor::decode(&cursor.encode()).expect("decode"), cursor);
    }

    #[test]
    fn cursor_rejects_nonzero_reserved_bytes() {
        // Found by the usn-cursor fuzzer: non-zero reserved bytes were
        // accepted by decode but encode writes zeros, breaking the
        // canonical round-trip.
        let cursor = UsnCursor {
            volume_serial: 1,
            journal_id: 2,
            next_usn: 3,
        };
        for pos in [6usize, 7] {
            let mut encoded = cursor.encode();
            encoded[pos] = 0x80;
            assert_eq!(UsnCursor::decode(&encoded), Err(CursorError::Corrupt));
        }
    }

    proptest! {
        /// Property (AGENTS §7): decode(encode(x)) == x for every field
        /// combination, including u64::MAX boundaries.
        #[test]
        fn prop_cursor_roundtrip(
            volume_serial in any::<u64>(),
            journal_id in any::<u64>(),
            next_usn in any::<u64>(),
        ) {
            let cursor = UsnCursor {
                volume_serial,
                journal_id,
                next_usn,
            };
            assert_eq!(UsnCursor::decode(&cursor.encode()).expect("decode"), cursor);
        }

        /// Property: whenever a 32-byte input decodes, re-encoding it must
        /// reproduce the input byte-for-byte (canonical form).
        #[test]
        fn prop_cursor_decode_implies_canonical(
            bytes in proptest::array::uniform32(any::<u8>()),
        ) {
            if let Ok(cursor) = UsnCursor::decode(&bytes) {
                prop_assert_eq!(cursor.encode(), bytes);
            }
        }
    }
}

#[cfg(all(windows, test))]
mod windows_tests {
    use super::ffi::*;

    /// Unprivileged runs hit ERROR_ACCESS_DENIED on the volume handle and
    /// pin the error type; elevated runs exercise the real journal API.
    #[test]
    fn query_journal_denied_or_real() {
        match query_journal(b'D') {
            Ok(info) => {
                // Elevated: a live journal has a nonzero id and sane range.
                assert_ne!(info.journal_id, 0);
                assert!(info.next_usn >= info.first_usn);
            }
            Err(err) => {
                assert_eq!(
                    err.kind(),
                    std::io::ErrorKind::PermissionDenied,
                    "unexpected journal error: {err}"
                );
            }
        }
    }

    #[test]
    fn volume_serial_denied_or_real() {
        match volume_serial(b'D') {
            Ok(serial) => assert_ne!(serial, 0),
            Err(err) => {
                assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
            }
        }
    }

    #[test]
    fn bogus_drive_yields_error_not_panic() {
        assert!(query_journal(b'!').is_err());
        assert!(volume_serial(b'!').is_err());
    }
}
