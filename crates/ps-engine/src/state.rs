//! EngineState record codecs (authority doc §19): per-file scan/cursor
//! state for the indexer's incremental diffing.
//!
//! Key layout (byte-sorted, so u64 big-endian ordering == scan order):
//! ```text
//! heavy: b'h' + u64_be(root_id) + u64_be(object_id) -> path bytes
//! file:  b'o' + u64_be(root_id) + u64_be(object_id) -> FileRecord
//! root:  b'r' + u64_be(root_id)                     -> RootState
//! cursor: b'c' + u64_be(root_id)                    -> 32-byte USN journal cursor
//! heavy done: b'D' + u64_be(root_id) + u64_be(object_id) + kind -> [1]
//! ```
//!
//! `scan_range.prefix` scans are derived from these key bounds, so a root's
//! whole file state is enumerable in one merged-join pass with a sorted scan
//! result.

use std::path::{Path, PathBuf};

use ps_engine_state::{EngineStateStore, Result as StateResult, StateError};
use ps_fs::usn_journal::CURSOR_LEN as JOURNAL_CURSOR_LEN;

/// Durable backend policy keys. These use unambiguous string keys so they
/// remain disjoint from the numeric root/file/object state key layouts.
pub const INCLUDE_HIDDEN_KEY: &[u8] = b"policy/include_hidden";
pub const INDEX_MODE_KEY: &[u8] = b"policy/index_mode";
/// Durable analysis-lane policy (ADR-MODEL-005 §70A). Each lane has its own
/// key so a partial write can never flip unrelated lanes, and a missing key
/// keeps the historical default instead of failing startup.
pub const ANALYSIS_L2_KEY: &[u8] = b"policy/analysis_l2";
pub const ANALYSIS_L2_CLIP_KEY: &[u8] = b"policy/analysis_l2_clip";
pub const ANALYSIS_VIDEO_FRAMES_KEY: &[u8] = b"policy/analysis_video_frames";
pub const ANALYSIS_VIDEO_ASR_SECONDS_KEY: &[u8] = b"policy/analysis_video_asr_seconds";
pub const ANALYSIS_CONCEPTS_KEY: &[u8] = b"policy/analysis_concepts";
pub const EXCLUDE_DIRS_KEY: &[u8] = b"policy/exclude_dirs";

/// Mirrors `ps_ipc::MAX_EXCLUDE_RULES`: the IPC layer rejects longer lists,
/// and persisted rows must decode with the same bound.
pub const MAX_EXCLUDE_RULES: usize = 64;
/// Mirrors `ps_ipc::MAX_PATH_LEN` (Windows extended-path ceiling).
pub const MAX_EXCLUDE_RULE_LEN: usize = 32_767;
/// Fixed per-rule length prefix in the durable row.
const EXCLUDE_RULE_LEN_PREFIX: usize = 4;

/// Cursor-row prefix: `b'c' + u64_be(root_id)` -> 32-byte journal cursor.
pub const JOURNAL_CURSOR_PREFIX: u8 = b'c';
pub const JOURNAL_CURSOR_KEY_LEN: usize = 1 + 8;

/// Durably stored watch cursor key for `root_id` (doc §12.1).
#[must_use]
pub fn journal_cursor_key(root_id: u64) -> [u8; JOURNAL_CURSOR_KEY_LEN] {
    let mut key = [0u8; JOURNAL_CURSOR_KEY_LEN];
    key[0] = JOURNAL_CURSOR_PREFIX;
    key[1..].copy_from_slice(&root_id.to_be_bytes());
    key
}

/// Reads the persisted raw journal-cursor bytes for `root_id`.
/// `Ok(None)` means no durable cursor: the journal backend then takes a
/// fresh position and the bounded catch-up covers anything since the last
/// full scan. A stored cursor whose codec version changed decodes as `None`
/// upstream, which degrades the same safe way.
pub fn journal_cursor_get(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<Vec<u8>>> {
    store.get(&journal_cursor_key(root_id))
}

/// Durably stores the journal cursor for `root_id`. A failed write is
/// non-fatal to the caller's at-least-once flow: an older cursor merely
/// replays a bounded prefix of already-applied, idempotent mutations.
pub fn journal_cursor_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    cursor: &[u8; JOURNAL_CURSOR_LEN],
) -> StateResult<()> {
    store.put_batch(&[(journal_cursor_key(root_id).to_vec(), cursor.to_vec())])
}

/// Removes the durable journal cursor when a root is deleted. This keeps
/// EngineState bounded by live roots; a later root with a reused numeric ID
/// must never inherit an earlier volume's watch position.
pub fn journal_cursor_remove(store: &dyn EngineStateStore, root_id: u64) -> StateResult<()> {
    store.remove_batch(&[journal_cursor_key(root_id).to_vec()])
}

/// Reads a one-byte boolean policy value. Corrupt rows are surfaced instead
/// of silently selecting a different index policy on restart.
pub fn bool_policy_get(
    store: &dyn EngineStateStore,
    key: &[u8],
    name: &'static str,
) -> StateResult<Option<bool>> {
    match store.get(key)? {
        None => Ok(None),
        Some(bytes) if bytes.len() == 1 && bytes[0] == 0 => Ok(Some(false)),
        Some(bytes) if bytes.len() == 1 && bytes[0] == 1 => Ok(Some(true)),
        Some(_) => Err(StateError::Corrupt(format!("{name} policy value"))),
    }
}

/// Durably writes a one-byte boolean policy value.
pub fn bool_policy_put(store: &dyn EngineStateStore, key: &[u8], value: bool) -> StateResult<()> {
    store.put_batch(&[(key.to_vec(), vec![u8::from(value)])])
}

/// Reads a small enum policy value constrained to `0..=max_tag`. The caller
/// maps tags to a concrete enum; out-of-range rows are a corruption error.
pub fn enum_policy_get(
    store: &dyn EngineStateStore,
    key: &[u8],
    name: &'static str,
    max_tag: u8,
) -> StateResult<Option<u8>> {
    match store.get(key)? {
        None => Ok(None),
        Some(bytes) if bytes.len() == 1 && bytes[0] <= max_tag => Ok(Some(bytes[0])),
        Some(_) => Err(StateError::Corrupt(format!("{name} policy value"))),
    }
}

/// Durably writes a small enum policy value.
pub fn enum_policy_put(
    store: &dyn EngineStateStore,
    key: &[u8],
    tag: u8,
    name: &'static str,
    max_tag: u8,
) -> StateResult<()> {
    if tag > max_tag {
        return Err(StateError::Corrupt(format!("{name} policy tag")));
    }
    store.put_batch(&[(key.to_vec(), vec![tag])])
}

/// Reads a fixed-width big-endian `u64` policy value bounded by `max`.
/// A wrong width or an out-of-range value is surfaced as corruption rather
/// than silently selecting a different lane policy on restart.
pub fn u64_policy_get(
    store: &dyn EngineStateStore,
    key: &[u8],
    name: &'static str,
    max: u64,
) -> StateResult<Option<u64>> {
    match store.get(key)? {
        None => Ok(None),
        Some(bytes) if bytes.len() == 8 => {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&bytes);
            let value = u64::from_be_bytes(raw);
            if value > max {
                return Err(StateError::Corrupt(format!("{name} policy value")));
            }
            Ok(Some(value))
        }
        Some(_) => Err(StateError::Corrupt(format!("{name} policy value"))),
    }
}

/// Durably writes a fixed-width big-endian `u64` policy value. Callers pass
/// an already clamped value; an out-of-range write is rejected so the
/// persisted row can never decode as corruption on the next startup.
pub fn u64_policy_put(
    store: &dyn EngineStateStore,
    key: &[u8],
    value: u64,
    name: &'static str,
    max: u64,
) -> StateResult<()> {
    if value > max {
        return Err(StateError::Corrupt(format!("{name} policy value")));
    }
    store.put_batch(&[(key.to_vec(), value.to_be_bytes().to_vec())])
}

/// Upper bound of one encoded exclude row, checked with checked arithmetic so
/// the allocation can never be driven by a corrupt length.
fn max_exclude_row_len() -> Option<usize> {
    MAX_EXCLUDE_RULES
        .checked_mul(EXCLUDE_RULE_LEN_PREFIX.checked_add(MAX_EXCLUDE_RULE_LEN)?)?
        .checked_add(EXCLUDE_RULE_LEN_PREFIX)
}

/// Reads the persisted user exclude rules. A missing row means "no user
/// rules" (the caller still folds in the pinned cloud guard). Any malformed
/// row is surfaced as corruption instead of silently dropping a hard rule.
pub fn exclude_dirs_get(store: &dyn EngineStateStore) -> StateResult<Vec<String>> {
    let Some(bytes) = store.get(EXCLUDE_DIRS_KEY)? else {
        return Ok(Vec::new());
    };
    let Some(max_len) = max_exclude_row_len() else {
        return Err(StateError::Corrupt("exclude dirs policy bound".into()));
    };
    if bytes.len() > max_len {
        return Err(StateError::Corrupt("exclude dirs policy too large".into()));
    }
    let mut rules = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        if rules.len() >= MAX_EXCLUDE_RULES {
            return Err(StateError::Corrupt(
                "exclude dirs policy too many rules".into(),
            ));
        }
        let remaining = bytes.len() - offset;
        if remaining < EXCLUDE_RULE_LEN_PREFIX {
            return Err(StateError::Corrupt(
                "exclude dirs policy truncated length".into(),
            ));
        }
        let mut raw_len = [0u8; EXCLUDE_RULE_LEN_PREFIX];
        raw_len.copy_from_slice(&bytes[offset..offset + EXCLUDE_RULE_LEN_PREFIX]);
        let rule_len = u32::from_be_bytes(raw_len) as usize;
        offset += EXCLUDE_RULE_LEN_PREFIX;
        if rule_len == 0 || rule_len > MAX_EXCLUDE_RULE_LEN || bytes.len() - offset < rule_len {
            return Err(StateError::Corrupt(
                "exclude dirs policy bad rule length".into(),
            ));
        }
        let rule = std::str::from_utf8(&bytes[offset..offset + rule_len])
            .map_err(|_| StateError::Corrupt("exclude dirs policy not utf-8".into()))?;
        offset += rule_len;
        rules.push(rule.to_owned());
    }
    Ok(rules)
}

/// Persists the user exclude rules. Encoding is length-prefixed UTF-8 so no
/// path character can ever be interpreted as a separator, and the caller's
/// list is validated against the same bounds the IPC layer enforces.
pub fn exclude_dirs_put(store: &dyn EngineStateStore, rules: &[String]) -> StateResult<()> {
    if rules.len() > MAX_EXCLUDE_RULES {
        return Err(StateError::Corrupt(
            "exclude dirs policy too many rules".into(),
        ));
    }
    let Some(max_len) = max_exclude_row_len() else {
        return Err(StateError::Corrupt("exclude dirs policy bound".into()));
    };
    let mut bytes = Vec::new();
    for rule in rules {
        let len = rule.len();
        if len == 0
            || len > MAX_EXCLUDE_RULE_LEN
            || rule.contains('\0')
            || !Path::new(rule).is_absolute()
        {
            return Err(StateError::Corrupt(
                "exclude dirs policy invalid rule".into(),
            ));
        }
        let Some(next_len) = bytes
            .len()
            .checked_add(EXCLUDE_RULE_LEN_PREFIX)
            .and_then(|n| n.checked_add(len))
        else {
            return Err(StateError::Corrupt(
                "exclude dirs policy size overflow".into(),
            ));
        };
        if next_len > max_len {
            return Err(StateError::Corrupt("exclude dirs policy too large".into()));
        }
        bytes.extend_from_slice(&(len as u32).to_be_bytes());
        bytes.extend_from_slice(rule.as_bytes());
    }
    store.put_batch(&[(EXCLUDE_DIRS_KEY.to_vec(), bytes)])
}

/// Bump when FileRecord layout meaning changes; old records then re-process
/// (idempotent upserts) on the next reconcile.
pub const STATE_VERSION: u32 = 1;

pub const FILE_RECORD_LEN: usize = 8 + 8 + 4 + 4 + 4;

/// One indexed file's incremental diff state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRecord {
    pub size: u64,
    pub mtime_ms: u64,
    pub content_ver: u32,
    pub parser_ver: u32,
    /// Segment docs currently indexed for this file's content.
    pub seg_count: u32,
}

impl FileRecord {
    /// Neutral record: "nothing tracked yet" on the read side, no segments.
    pub const ZERO: FileRecord = FileRecord {
        size: 0,
        mtime_ms: 0,
        content_ver: 0,
        parser_ver: 0,
        seg_count: 0,
    };

    pub fn encode(&self) -> [u8; FILE_RECORD_LEN] {
        let mut out = [0u8; FILE_RECORD_LEN];
        out[0..8].copy_from_slice(&self.size.to_le_bytes());
        out[8..16].copy_from_slice(&self.mtime_ms.to_le_bytes());
        out[16..20].copy_from_slice(&self.content_ver.to_le_bytes());
        out[20..24].copy_from_slice(&self.parser_ver.to_le_bytes());
        out[24..28].copy_from_slice(&self.seg_count.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> StateResult<Self> {
        let b: [u8; FILE_RECORD_LEN] = bytes
            .try_into()
            .map_err(|_| StateError::Corrupt("file record wrong length".into()))?;
        Ok(Self {
            size: u64::from_le_bytes(b[0..8].try_into().expect("08")),
            mtime_ms: u64::from_le_bytes(b[8..16].try_into().expect("08")),
            content_ver: u32::from_le_bytes(b[16..20].try_into().expect("04")),
            parser_ver: u32::from_le_bytes(b[20..24].try_into().expect("04")),
            seg_count: u32::from_le_bytes(b[24..28].try_into().expect("04")),
        })
    }

    /// True when the recorded extraction is current for this instance.
    pub fn is_fresh(&self, size: u64, mtime_ms: u64) -> bool {
        self.size == size
            && self.mtime_ms == mtime_ms
            && self.content_ver == STATE_VERSION
            && self.parser_ver == crate::content::PARSER_VERSION
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RootState {
    /// Root requires a full reconciliation scan (overflow, watcher loss,
    /// truncation, or user request).
    pub needs_reconcile: bool,
}

pub fn file_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(b'o');
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

pub fn root_key(root_id: u64) -> [u8; 9] {
    let mut key = [0u8; 9];
    key[0] = b'r';
    key[1..9].copy_from_slice(&root_id.to_be_bytes());
    key
}

/// End bound (exclusive) of root's file-key prefix: `b'o' + be(root+1)`.
pub fn file_prefix_end(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(b'o');
    key.extend_from_slice(&(root_id.saturating_add(1)).to_be_bytes());
    key
}

pub fn heavy_pending_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(b'h');
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

// ---------------------------------------------------------------------------
// Parse-failure state (doc §59 Parser Failure Model): one fixed-size row per
// file currently in a failed-parse state. Absent row == Done (or Pending).
// Persisted fields: parser_ver, error_class, attempt_count, retry_after_ms.
// `Stale` is a derived state: `parser_ver < current` — a parser upgrade
// re-arms every older failure. `Pending`/`Running` are ephemeral (within a
// reconcile pass) and never persisted.
// ---------------------------------------------------------------------------

/// Fixed byte length of one ParseFailRecord: u32 + u8 + u32 + u64.
pub const PARSE_FAIL_LEN: usize = 4 + 1 + 4 + 8;

/// Error class that drives the retry policy (doc §59 `error_class`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ParseErrorClass {
    /// Transient (I/O): exponential backoff, auto-retried.
    Retryable = 0,
    /// Corrupt/unsupported/parse: no auto-retry; re-armed by parser upgrade.
    Permanent = 1,
    /// Config/limit: no auto-retry (a config change re-arms the file by
    /// re-planned upsert, not by parser version).
    Config = 2,
}

impl ParseErrorClass {
    /// Raw byte code (stable on disk).
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// `None` for an unknown byte (corrupt row → caller treats as absent).
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Retryable),
            1 => Some(Self::Permanent),
            2 => Some(Self::Config),
            _ => None,
        }
    }
}

/// One file's persisted parse-failure row (doc §59).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseFailRecord {
    /// Parser version that failed; `< current` marks the row `Stale`.
    pub parser_ver: u32,
    pub class: ParseErrorClass,
    /// Successful parse attempts that failed (backoff exponent).
    pub attempt_count: u32,
    /// Monotonic-ms wall clock before which a retry is NOT attempted.
    pub retry_after_ms: u64,
}

impl ParseFailRecord {
    pub const ZERO: ParseFailRecord = ParseFailRecord {
        parser_ver: 0,
        class: ParseErrorClass::Retryable,
        attempt_count: 0,
        retry_after_ms: 0,
    };

    pub fn encode(&self) -> [u8; PARSE_FAIL_LEN] {
        let mut out = [0u8; PARSE_FAIL_LEN];
        out[0..4].copy_from_slice(&self.parser_ver.to_le_bytes());
        out[4] = self.class.code();
        out[5..9].copy_from_slice(&self.attempt_count.to_le_bytes());
        out[9..17].copy_from_slice(&self.retry_after_ms.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> StateResult<Self> {
        let b: [u8; PARSE_FAIL_LEN] = bytes
            .try_into()
            .map_err(|_| StateError::Corrupt("parse-fail record wrong length".into()))?;
        let class = ParseErrorClass::from_code(b[4])
            .ok_or_else(|| StateError::Corrupt("parse-fail record bad class byte".into()))?;
        Ok(Self {
            parser_ver: u32::from_le_bytes(b[0..4].try_into().expect("04")),
            class,
            attempt_count: u32::from_le_bytes(b[5..9].try_into().expect("04")),
            retry_after_ms: u64::from_le_bytes(b[9..17].try_into().expect("08")),
        })
    }

    /// Derived `Stale` state: the failure predates the current parser.
    #[must_use]
    pub fn is_stale(&self, current_parser_ver: u32) -> bool {
        self.parser_ver < current_parser_ver
    }
}

pub fn parse_fail_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(b'f');
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

/// Reads a file's parse-failure row; corrupt rows degrade to `None` (the
/// caller treats the file as eligible and the next outcome rewrites the row).
pub fn parse_fail_get(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<Option<ParseFailRecord>> {
    match store.get(&parse_fail_key(root_id, object_id))? {
        Some(bytes) => match ParseFailRecord::decode(&bytes) {
            Ok(record) => Ok(Some(record)),
            Err(_) => {
                tracing::debug!(object_id, "corrupt parse-fail row treated as absent");
                Ok(None)
            }
        },
        None => Ok(None),
    }
}

pub fn parse_fail_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    record: &ParseFailRecord,
) -> StateResult<()> {
    store.put_batch(&[(parse_fail_key(root_id, object_id), record.encode().to_vec())])
}

pub fn parse_fail_remove(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<()> {
    store.remove_batch(&[parse_fail_key(root_id, object_id)])
}

/// Range over every durable parse-failure row (`b'f' + be(root) + be(obj)`).
pub fn parse_fail_scan_start() -> &'static [u8] {
    b"f"
}

pub fn parse_fail_scan_end() -> &'static [u8] {
    b"g"
}

/// Inclusive start of one root's parse-failure rows: `b'f' + be(root)`.
/// Nine bytes, so it sorts before every 17-byte row key of that root.
pub fn parse_fail_prefix_start(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(b'f');
    key.extend_from_slice(&root_id.to_be_bytes());
    key
}

/// Exclusive end of one root's parse-failure rows. `u64::MAX` has no
/// successor root, so it falls back to the plane end.
pub fn parse_fail_prefix_end(root_id: u64) -> Vec<u8> {
    if root_id == u64::MAX {
        return parse_fail_scan_end().to_vec();
    }
    let mut key = Vec::with_capacity(9);
    key.push(b'f');
    key.extend_from_slice(&root_id.saturating_add(1).to_be_bytes());
    key
}

/// Parses a well-formed parse-failure key. A damaged row cannot prove a file
/// is still failed, so the status census skips it and never inflates the
/// count (KI-DOC-OBS-1).
pub fn parse_fail_parse_key(key: &[u8]) -> Option<(u64, u64)> {
    if key.len() != 17 || key.first() != Some(&b'f') {
        return None;
    }
    let root_id = u64::from_be_bytes(key[1..9].try_into().ok()?);
    let object_id = u64::from_be_bytes(key[9..17].try_into().ok()?);
    Some((root_id, object_id))
}

/// §59 backoff: Retryable grows `60s * 2^(attempt-1)` capped at 24h;
/// Permanent/Config rows re-arm only on parser upgrade, so their window is
/// a long horizon (7 days) that the upgrade check overrides anyway.
#[must_use]
pub fn parse_fail_backoff_ms(class: ParseErrorClass, attempt_count: u32) -> u64 {
    match class {
        ParseErrorClass::Retryable => {
            let exponent = attempt_count.saturating_sub(1).min(20);
            60_000u64.saturating_mul(1u64 << exponent).min(86_400_000)
        }
        ParseErrorClass::Permanent | ParseErrorClass::Config => 7 * 86_400_000,
    }
}

// ---------------------------------------------------------------------------
// Source state (doc §53 网络盘): one fixed-size row per root describing a
// temporarily-offline source. Absent row == online. Offline rows carry the
// failure class, the retry backoff window, and when the source went offline
// so a query layer can mark results "source currently offline" while the
// existing index keeps serving (the engine never deletes on offline).
// ---------------------------------------------------------------------------

/// Fixed byte length of one SourceState: bool + u8 + u32 + u64 + u64.
pub const SOURCE_STATE_LEN: usize = 1 + 1 + 4 + 8 + 8;

/// Why a source is currently offline (doc §53). Drives retry/backoff policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OfflineClass {
    /// Root scan failed with a transient I/O error (NAS/NFS offline,
    /// network loss) — backoff-driven retries.
    Io = 1,
    /// A complete scan returned zero files while the engine still tracks
    /// files: NOT immediate proof of deletion (a momentarily-unmounted NAS
    /// leaves a silent empty mountpoint); requires `EMPTY_SCAN_CONFIRM`
    /// consecutive empty scans before tombstoning.
    EmptyScan = 2,
}

impl OfflineClass {
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Io),
            2 => Some(Self::EmptyScan),
            _ => None,
        }
    }
}

/// One root's persisted source state (doc §53).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceState {
    /// True while the source is offline; absent row == online.
    pub offline: bool,
    /// `OfflineClass` byte (0 when online).
    pub class: u8,
    /// Consecutive offline observations (backoff exponent; also the
    /// empty-scan confirmation counter for `EmptyScan`).
    pub attempt_count: u32,
    /// Monotonic-ms wall clock before which the source is NOT scanned again.
    pub retry_after_ms: u64,
    /// When the source went offline (monotonic-ms), for the UI marker.
    pub since_ms: u64,
}

impl SourceState {
    pub const ZERO: SourceState = SourceState {
        offline: false,
        class: 0,
        attempt_count: 0,
        retry_after_ms: 0,
        since_ms: 0,
    };

    #[must_use]
    pub fn encode(&self) -> [u8; SOURCE_STATE_LEN] {
        let mut out = [0u8; SOURCE_STATE_LEN];
        out[0] = u8::from(self.offline);
        out[1] = self.class;
        out[2..6].copy_from_slice(&self.attempt_count.to_le_bytes());
        out[6..14].copy_from_slice(&self.retry_after_ms.to_le_bytes());
        out[14..22].copy_from_slice(&self.since_ms.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> StateResult<Self> {
        let b: [u8; SOURCE_STATE_LEN] = bytes
            .try_into()
            .map_err(|_| StateError::Corrupt("source state wrong length".into()))?;
        let offline = b[0] != 0;
        // an offline row must carry a known class; unknown bytes are corrupt
        if offline && OfflineClass::from_code(b[1]).is_none() {
            return Err(StateError::Corrupt("source state bad class byte".into()));
        }
        Ok(Self {
            offline,
            class: b[1],
            attempt_count: u32::from_le_bytes(b[2..6].try_into().expect("04")),
            retry_after_ms: u64::from_le_bytes(b[6..14].try_into().expect("08")),
            since_ms: u64::from_le_bytes(b[14..22].try_into().expect("08")),
        })
    }
}

pub fn source_key(root_id: u64) -> [u8; 9] {
    let mut key = [0u8; 9];
    key[0] = b'n';
    key[1..9].copy_from_slice(&root_id.to_be_bytes());
    key
}

/// Reads a root's source state; corrupt rows degrade to `None` (online).
pub fn source_state_get(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<SourceState>> {
    match store.get(&source_key(root_id))? {
        Some(bytes) => match SourceState::decode(&bytes) {
            Ok(record) => Ok(Some(record)),
            Err(_) => {
                tracing::debug!(root_id, "corrupt source state row treated as online");
                Ok(None)
            }
        },
        None => Ok(None),
    }
}

pub fn source_state_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    record: &SourceState,
) -> StateResult<()> {
    store.put_batch(&[(source_key(root_id).to_vec(), record.encode().to_vec())])
}

pub fn source_state_remove(store: &dyn EngineStateStore, root_id: u64) -> StateResult<()> {
    store.remove_batch(&[source_key(root_id).to_vec()])
}

/// §53 offline backoff: `30s * 2^(attempt-1)` capped at 6h. Network sources
/// are never retried hot; the cap keeps a permanently-dead NAS from spinning
/// forever while still probing occasionally.
#[must_use]
pub fn source_offline_backoff_ms(attempt_count: u32) -> u64 {
    let exponent = attempt_count.saturating_sub(1).min(20);
    30_000u64
        .saturating_mul(1u64 << exponent)
        .min(6 * 3_600_000)
}

/// §53 empty-scan confirmation: how many consecutive complete empty scans
/// prove a source is genuinely gone rather than momentarily empty (unmount).
pub const EMPTY_SCAN_CONFIRM: u32 = 2;

/// §53: minimum wall-clock gap between the FIRST empty/vanished-root
/// observation and the confirming one. Two back-to-back scans (for example a
/// watcher-failure storm on a 90 ms tick) must never tombstone a source; the
/// daemon reconcile cadence (>= 60 s) satisfies this on its second pass.
pub const EMPTY_SCAN_CONFIRM_MIN_GAP_MS: u64 = 30_000;

pub fn heavy_pending_scan_start() -> &'static [u8] {
    b"h"
}

pub fn heavy_pending_scan_end() -> &'static [u8] {
    b"i"
}

pub fn heavy_pending_encode_path(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let mut out = Vec::new();
        for unit in path.as_os_str().encode_wide() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Vec::new()
    }
}

pub fn heavy_pending_decode_path(bytes: &[u8]) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        if !bytes.len().is_multiple_of(2) {
            return None;
        }
        let wide: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        Some(PathBuf::from(OsString::from_wide(&wide)))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = bytes;
        None
    }
}

pub fn heavy_pending_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    path: &Path,
) -> StateResult<()> {
    store.put_batch(&[(
        heavy_pending_key(root_id, object_id),
        heavy_pending_encode_path(path),
    )])
}

pub fn heavy_pending_remove(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<()> {
    store.remove_batch(&[heavy_pending_key(root_id, object_id)])
}

/// Presence of the shared durable heavy-pending row. The row carries no
/// kind, so `true` means "some heavy lane still owns this object".
pub fn heavy_pending_exists(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<bool> {
    Ok(store.get(&heavy_pending_key(root_id, object_id))?.is_some())
}

/// Heavy-lane kind byte stored in the completion marker. The values are
/// wire-independent (local state only); they mirror `heavy::HeavyKind`.
pub const HEAVY_DONE_KIND_PHOTO: u8 = 0;
pub const HEAVY_DONE_KIND_VIDEO: u8 = 1;

/// Durable completion marker: `b'D' + be(root) + be(obj) + kind`.
///
/// KI-2026-11-01-08: the pending row proves work is outstanding, but its
/// absence used to be ambiguous ("never queued" vs "finished"). The marker
/// makes "finished" observable without rescanning the object. `b'D'` sorts
/// below the `b'h'` pending range, so backlog scans never see these rows.
#[must_use]
pub fn heavy_done_key(root_id: u64, object_id: u64, kind: u8) -> Vec<u8> {
    let mut key = Vec::with_capacity(18);
    key.push(b'D');
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key.push(kind);
    key
}

pub fn heavy_done_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    kind: u8,
) -> StateResult<()> {
    store.put_batch(&[(heavy_done_key(root_id, object_id, kind), vec![1])])
}

pub fn heavy_done_remove(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    kind: u8,
) -> StateResult<()> {
    store.remove_batch(&[heavy_done_key(root_id, object_id, kind)])
}

pub fn heavy_done_exists(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    kind: u8,
) -> StateResult<bool> {
    Ok(store
        .get(&heavy_done_key(root_id, object_id, kind))?
        .is_some())
}

/// End bound (exclusive) of the completion-marker range: every `b'D'` row
/// sorts below `b'E'`, and no other state key lives in between.
pub fn heavy_done_scan_start() -> &'static [u8] {
    b"D"
}

pub fn heavy_done_scan_end() -> &'static [u8] {
    b"E"
}

/// Parses `b'D' + be(root) + be(obj) + kind`. Only well-formed markers may
/// be counted: a damaged row cannot prove a finished job and must neither
/// inflate the heavy numerator nor stall pagination.
pub fn heavy_done_parse_key(key: &[u8]) -> Option<(u64, u64, u8)> {
    if key.len() != 18 || key.first() != Some(&b'D') {
        return None;
    }
    let root_id = u64::from_be_bytes(key[1..9].try_into().ok()?);
    let object_id = u64::from_be_bytes(key[9..17].try_into().ok()?);
    Some((root_id, object_id, key[17]))
}

// ---------------------------------------------------------------------------
// Video cover self-heal policy markers
// ---------------------------------------------------------------------------
// `b'v' + be(root) + be(obj) -> fixed 27-byte marker`. The lane writes one
// row per video it has verified or attempted, so a settled index does not
// decode every cover on every sweep and a permanently frame-less file backs
// off instead of retrying forever. `b'v'` sits outside every existing scan
// range (`x`, `o`, `r`, `c`, `h`, `D`, `f`, `R`, `S`, `K`, `H`, `C`, `G`).
pub const VIDEO_COVER_MARKER_PREFIX: u8 = b'v';
pub const VIDEO_COVER_MARKER_VERSION: u8 = 1;
pub const VIDEO_COVER_MARKER_LEN: usize = 27;
/// The cover exists, decodes, and is visibly lit (or is the best a dark clip
/// can offer).
pub const VIDEO_COVER_STATUS_OK: u8 = 0;
/// Extraction engaged but produced no decodable frames.
pub const VIDEO_COVER_STATUS_NO_FRAMES: u8 = 1;
/// Extraction or cover storage failed for a transient reason.
pub const VIDEO_COVER_STATUS_FAILED: u8 = 2;

/// One video's cover-policy outcome for a specific content version.
///
/// `size`/`mtime_ms` are the same stat pair the ingest freshness gate uses:
/// a changed file invalidates the marker without touching the ingest path.
/// `retry_at_ms` is only meaningful for non-OK statuses; it is precomputed
/// with a bounded exponential backoff so the lane never hot-loops on a
/// broken container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoCoverMarker {
    pub size: u64,
    pub mtime_ms: u64,
    pub status: u8,
    pub attempts: u8,
    pub retry_at_ms: u64,
}

impl VideoCoverMarker {
    #[must_use]
    pub fn encode(&self) -> [u8; VIDEO_COVER_MARKER_LEN] {
        let mut out = [0u8; VIDEO_COVER_MARKER_LEN];
        out[0] = VIDEO_COVER_MARKER_VERSION;
        out[1..9].copy_from_slice(&self.size.to_be_bytes());
        out[9..17].copy_from_slice(&self.mtime_ms.to_be_bytes());
        out[17] = self.status;
        out[18] = self.attempts;
        out[19..27].copy_from_slice(&self.retry_at_ms.to_be_bytes());
        out
    }

    /// `None` on a wrong width/version or an unknown status byte: a corrupt
    /// marker must cause a fresh verification, never a silent "done".
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let raw: [u8; VIDEO_COVER_MARKER_LEN] = bytes.try_into().ok()?;
        if raw[0] != VIDEO_COVER_MARKER_VERSION {
            return None;
        }
        let status = raw[17];
        if status > VIDEO_COVER_STATUS_FAILED {
            return None;
        }
        Some(Self {
            size: u64::from_be_bytes(raw[1..9].try_into().ok()?),
            mtime_ms: u64::from_be_bytes(raw[9..17].try_into().ok()?),
            status,
            attempts: raw[18],
            retry_at_ms: u64::from_be_bytes(raw[19..27].try_into().ok()?),
        })
    }

    /// True when the marker describes exactly this content version.
    #[must_use]
    pub fn matches(&self, size: u64, mtime_ms: u64) -> bool {
        self.size == size && self.mtime_ms == mtime_ms
    }
}

#[must_use]
pub fn video_cover_marker_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(17);
    key.push(VIDEO_COVER_MARKER_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

// ---------------------------------------------------------------------------
// KI-CAP-1 targeted re-analysis queue (PR-5.0)
// ---------------------------------------------------------------------------
// `b'R' + be(root) + be(obj) -> [state, error_code]`.
//
// Why durable: a targeted re-analysis is user-visible work, so a crash after
// the request was accepted must not silently drop it. Why keyed by
// (root, object): re-requesting the same object must not create a second job.
// `b'R'` (0x52) sorts between the `b'D'` completion markers (0x44) and the
// `b'h'` heavy-pending range (0x68), so no existing scan range observes these
// rows and no existing reader changes meaning.
pub const REANALYZE_PREFIX: u8 = b'R';
pub const REANALYZE_KEY_LEN: usize = 17;
pub const REANALYZE_VALUE_LEN: usize = 2;

/// Hard per-root cap on queue rows (pending + terminal markers). Enqueueing
/// past the cap prunes terminal markers first and then fails with
/// `ResourceLimit`; the queue therefore never grows without bound.
pub const REANALYZE_ROWS_PER_ROOT: usize = 4096;
/// Terminal markers retained per root for status lookups and de-duplication.
/// Retention is by object-id order, not wall clock: exact recency is not
/// promised because the row cannot carry a timestamp without widening the
/// fixed 2-byte value. Status is advisory, so a coarse window is sufficient.
pub const REANALYZE_COMPLETED_KEEP: usize = 512;
/// Maximum objects drained per root per maintenance pass. A single large
/// backlog must not monopolise the root worker.
pub const REANALYZE_DRAIN_PER_PASS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ReanalyzeState {
    Pending = 0,
    Done = 1,
    Failed = 2,
}

impl ReanalyzeState {
    #[must_use]
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Pending),
            1 => Some(Self::Done),
            2 => Some(Self::Failed),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Pending)
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

/// Persisted error codes for a failed row; `NONE` is the only code a
/// non-failed row may carry.
pub const REANALYZE_ERR_NONE: u8 = 0;
pub const REANALYZE_ERR_PATH_UNAVAILABLE: u8 = 1;
pub const REANALYZE_ERR_PATH_MISMATCH: u8 = 2;
pub const REANALYZE_ERR_OUTSIDE_ROOT: u8 = 3;
pub const REANALYZE_ERR_RESCAN_FAILED: u8 = 4;
pub const REANALYZE_ERR_PATH_VANISHED: u8 = 5;
/// The rescan ran and the content parser still rejected the file
/// (KI-2026-11-18-07). Distinct from `RESCAN_FAILED`: the upsert itself
/// succeeded, but the document degraded to metadata-only.
pub const REANALYZE_ERR_EXTRACT_FAILED: u8 = 6;
pub const REANALYZE_ERR_MAX: u8 = REANALYZE_ERR_EXTRACT_FAILED;

/// Stable, non-localised label for a persisted error code. Unknown bytes are
/// reported as `unknown` rather than silently mapped onto a real cause.
#[must_use]
pub fn reanalyze_error_label(code: u8) -> &'static str {
    match code {
        REANALYZE_ERR_NONE => "none",
        REANALYZE_ERR_PATH_UNAVAILABLE => "path_unavailable",
        REANALYZE_ERR_PATH_MISMATCH => "path_mismatch",
        REANALYZE_ERR_OUTSIDE_ROOT => "outside_root",
        REANALYZE_ERR_RESCAN_FAILED => "rescan_failed",
        REANALYZE_ERR_PATH_VANISHED => "path_vanished",
        REANALYZE_ERR_EXTRACT_FAILED => "extract_failed",
        _ => "unknown",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReanalyzeRow {
    pub state: ReanalyzeState,
    pub error_code: u8,
}

impl ReanalyzeRow {
    pub const PENDING: Self = Self {
        state: ReanalyzeState::Pending,
        error_code: REANALYZE_ERR_NONE,
    };

    #[must_use]
    pub fn done() -> Self {
        Self {
            state: ReanalyzeState::Done,
            error_code: REANALYZE_ERR_NONE,
        }
    }

    #[must_use]
    pub fn failed(code: u8) -> Self {
        Self {
            state: ReanalyzeState::Failed,
            error_code: code,
        }
    }

    #[must_use]
    pub fn encode(self) -> [u8; REANALYZE_VALUE_LEN] {
        [self.state as u8, self.error_code]
    }

    /// Returns `None` for any wrong-length or undecodable value so a damaged
    /// row can neither be executed nor be counted as a real state.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != REANALYZE_VALUE_LEN {
            return None;
        }
        Some(Self {
            state: ReanalyzeState::from_byte(bytes[0])?,
            error_code: bytes[1],
        })
    }
}

#[must_use]
pub fn reanalyze_key(root_id: u64, object_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(REANALYZE_KEY_LEN);
    key.push(REANALYZE_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&object_id.to_be_bytes());
    key
}

/// Inclusive lower bound of a root's queue range: the 9-byte root prefix.
#[must_use]
pub fn reanalyze_root_scan_start(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(9);
    key.push(REANALYZE_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key
}

/// Exclusive upper bound of a root's queue range: the root prefix followed by
/// nine `0xFF` bytes. That is strictly greater than every 17-byte key of this
/// root and still below any key of a larger root, so it works for
/// `root_id == u64::MAX` without the `saturating_add(1)` degenerate range that
/// a 9-byte `root+1` bound would produce.
#[must_use]
pub fn reanalyze_root_scan_end(root_id: u64) -> Vec<u8> {
    let mut key = Vec::with_capacity(18);
    key.push(REANALYZE_PREFIX);
    key.extend_from_slice(&root_id.to_be_bytes());
    key.extend_from_slice(&[0xFF; 9]);
    key
}

/// Parses `b'R' + be(root) + be(obj)`. Only well-formed keys are returned;
/// damaged rows cannot identify an object and must not stall pagination.
#[must_use]
pub fn reanalyze_parse_key(key: &[u8]) -> Option<(u64, u64)> {
    if key.len() != REANALYZE_KEY_LEN || key.first() != Some(&REANALYZE_PREFIX) {
        return None;
    }
    let root_id = u64::from_be_bytes(key[1..9].try_into().ok()?);
    let object_id = u64::from_be_bytes(key[9..17].try_into().ok()?);
    Some((root_id, object_id))
}

pub fn reanalyze_put(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
    row: ReanalyzeRow,
) -> StateResult<()> {
    store.put_batch(&[(reanalyze_key(root_id, object_id), row.encode().to_vec())])
}

pub fn reanalyze_get(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<Option<ReanalyzeRow>> {
    Ok(store
        .get(&reanalyze_key(root_id, object_id))?
        .as_deref()
        .and_then(ReanalyzeRow::decode))
}

pub fn reanalyze_remove(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<()> {
    store.remove_batch(&[reanalyze_key(root_id, object_id)])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReanalyzeCounts {
    pub pending: u32,
    pub done: u32,
    pub failed: u32,
}

impl ReanalyzeCounts {
    #[must_use]
    pub fn total(self) -> u32 {
        self.pending
            .saturating_add(self.done)
            .saturating_add(self.failed)
    }
}

/// Counts rows for one root. Caps at `REANALYZE_ROWS_PER_ROOT`, which is the
/// queue's own hard limit, so a corrupted store cannot force an unbounded scan.
pub fn reanalyze_counts(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<ReanalyzeCounts> {
    let start = reanalyze_root_scan_start(root_id);
    let end = reanalyze_root_scan_end(root_id);
    let rows = store.scan_range(&start, &end, REANALYZE_ROWS_PER_ROOT)?;
    let mut counts = ReanalyzeCounts::default();
    for (key, value) in &rows {
        if reanalyze_parse_key(key).is_none() {
            continue;
        }
        match ReanalyzeRow::decode(value) {
            Some(ReanalyzeRow {
                state: ReanalyzeState::Pending,
                ..
            }) => counts.pending = counts.pending.saturating_add(1),
            Some(ReanalyzeRow {
                state: ReanalyzeState::Done,
                ..
            }) => counts.done = counts.done.saturating_add(1),
            Some(ReanalyzeRow {
                state: ReanalyzeState::Failed,
                ..
            }) => counts.failed = counts.failed.saturating_add(1),
            None => {}
        }
    }
    Ok(counts)
}

/// Pending object ids for `root_id`, in ascending object-id order, strictly
/// after `after` (exclusive). `limit` is clamped to `REANALYZE_ROWS_PER_ROOT`.
///
/// The scan start is advanced past each returned page, so draining a backlog
/// is linear in the number of rows visited rather than quadratic.
pub fn reanalyze_pending_ids(
    store: &dyn EngineStateStore,
    root_id: u64,
    after: Option<u64>,
    limit: usize,
) -> StateResult<Vec<u64>> {
    let limit = limit.min(REANALYZE_ROWS_PER_ROOT);
    if limit == 0 {
        return Ok(Vec::new());
    }
    let end = reanalyze_root_scan_end(root_id);
    let mut out: Vec<u64> = Vec::with_capacity(limit.min(REANALYZE_DRAIN_PER_PASS));
    let mut cursor = after;
    loop {
        if out.len() >= limit {
            break;
        }
        let start = match cursor {
            Some(object_id) if object_id == u64::MAX => break,
            Some(object_id) => reanalyze_key(root_id, object_id.saturating_add(1)),
            None => reanalyze_root_scan_start(root_id),
        };
        let rows = store.scan_range(&start, &end, REANALYZE_ROWS_PER_ROOT)?;
        if rows.is_empty() {
            break;
        }
        let mut last_seen: Option<u64> = None;
        for (key, value) in &rows {
            let Some((row_root, object_id)) = reanalyze_parse_key(key) else {
                continue;
            };
            if row_root != root_id {
                continue;
            }
            last_seen = Some(object_id);
            if let Some(row) = ReanalyzeRow::decode(value)
                && row.state == ReanalyzeState::Pending
            {
                out.push(object_id);
                if out.len() >= limit {
                    break;
                }
            }
        }
        match last_seen {
            Some(object_id) => cursor = Some(object_id),
            None => break,
        }
    }
    Ok(out)
}

/// Deletes terminal rows beyond `keep`, oldest object ids first. Pending rows
/// are never pruned. Returns the number of removed rows.
pub fn reanalyze_prune_completed(
    store: &dyn EngineStateStore,
    root_id: u64,
    keep: usize,
) -> StateResult<usize> {
    let keep = keep.min(REANALYZE_ROWS_PER_ROOT);
    let start = reanalyze_root_scan_start(root_id);
    let end = reanalyze_root_scan_end(root_id);
    let rows = store.scan_range(&start, &end, REANALYZE_ROWS_PER_ROOT)?;
    let terminal: Vec<Vec<u8>> = rows
        .iter()
        .filter(|(key, value)| {
            reanalyze_parse_key(key).is_some()
                && ReanalyzeRow::decode(value).is_some_and(|row| row.state.is_terminal())
        })
        .map(|(key, _)| key.clone())
        .collect();
    if terminal.len() <= keep {
        return Ok(0);
    }
    let mut removed = 0usize;
    for chunk in terminal[..terminal.len() - keep].chunks(256) {
        store.remove_batch(chunk)?;
        removed = removed.saturating_add(chunk.len());
    }
    Ok(removed)
}

/// Enqueues (or re-arms) one re-analysis job. Returns `Ok(false)` when the
/// per-root capacity stays exhausted after pruning terminal markers; the
/// caller must map that onto a `ResourceLimit` error instead of growing the
/// queue.
pub fn reanalyze_enqueue(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<bool> {
    if let Some(row) = reanalyze_get(store, root_id, object_id)? {
        if row.state == ReanalyzeState::Pending {
            return Ok(true);
        }
        reanalyze_put(store, root_id, object_id, ReanalyzeRow::PENDING)?;
        return Ok(true);
    }
    if reanalyze_counts(store, root_id)?.total() >= REANALYZE_ROWS_PER_ROOT as u32 {
        reanalyze_prune_completed(store, root_id, REANALYZE_COMPLETED_KEEP)?;
        if reanalyze_counts(store, root_id)?.total() >= REANALYZE_ROWS_PER_ROOT as u32 {
            return Ok(false);
        }
    }
    reanalyze_put(store, root_id, object_id, ReanalyzeRow::PENDING)?;
    Ok(true)
}

/// Removes every queue row of a root (root deregistration / root deletion).
/// Returns the number of removed rows.
pub fn reanalyze_clear_root(store: &dyn EngineStateStore, root_id: u64) -> StateResult<usize> {
    let start = reanalyze_root_scan_start(root_id);
    let end = reanalyze_root_scan_end(root_id);
    let rows = store.scan_range(&start, &end, REANALYZE_ROWS_PER_ROOT)?;
    let keys: Vec<Vec<u8>> = rows
        .into_iter()
        .map(|(key, _)| key)
        .filter(|key| reanalyze_parse_key(key).is_some_and(|(row_root, _)| row_root == root_id))
        .collect();
    let mut removed = 0usize;
    for chunk in keys.chunks(256) {
        store.remove_batch(chunk)?;
        removed = removed.saturating_add(chunk.len());
    }
    Ok(removed)
}

#[cfg(test)]
mod reanalyze_tests {
    use super::*;
    use crate::timed_test;
    use ps_engine_state::StateBackend;
    use ps_engine_state::open_state_store;

    fn store(name: &str) -> Box<dyn EngineStateStore> {
        let dir = crate::test_support::tmp_dir("ps-engine-state", name);
        open_state_store(StateBackend::Redb, &dir).expect("open state store")
    }

    timed_test!(reanalyze_key_layout_and_value_codec, 30, {
        let key = reanalyze_key(7, 99);
        assert_eq!(key.len(), REANALYZE_KEY_LEN);
        assert_eq!(key[0], REANALYZE_PREFIX);
        assert_eq!(reanalyze_parse_key(&key), Some((7, 99)));
        assert_eq!(
            reanalyze_parse_key(&reanalyze_key(u64::MAX, u64::MAX)),
            Some((u64::MAX, u64::MAX))
        );

        assert_eq!(reanalyze_parse_key(b""), None);
        assert_eq!(reanalyze_parse_key(b"R"), None);
        assert_eq!(reanalyze_parse_key(&[b'R'; 16]), None);
        assert_eq!(reanalyze_parse_key(&[b'R'; 18]), None);
        assert_eq!(reanalyze_parse_key(&[b'Q'; 17]), None);

        assert_eq!(ReanalyzeRow::PENDING.encode(), [0, REANALYZE_ERR_NONE]);
        assert_eq!(ReanalyzeRow::done().encode(), [1, REANALYZE_ERR_NONE]);
        assert_eq!(
            ReanalyzeRow::failed(REANALYZE_ERR_PATH_VANISHED).encode(),
            [2, 5]
        );
        assert_eq!(
            ReanalyzeRow::decode(&ReanalyzeRow::PENDING.encode()),
            Some(ReanalyzeRow::PENDING)
        );
        assert_eq!(
            ReanalyzeRow::decode(&ReanalyzeRow::failed(7).encode()),
            Some(ReanalyzeRow::failed(7))
        );
        assert_eq!(ReanalyzeRow::decode(&[]), None);
        assert_eq!(ReanalyzeRow::decode(&[0]), None);
        assert_eq!(ReanalyzeRow::decode(&[0, 0, 0]), None);
        assert_eq!(ReanalyzeRow::decode(&[3, 0]), None);

        assert!(!ReanalyzeState::Pending.is_terminal());
        assert!(ReanalyzeState::Done.is_terminal());
        assert!(ReanalyzeState::Failed.is_terminal());
        assert_eq!(ReanalyzeState::Pending.label(), "pending");
        assert_eq!(ReanalyzeState::Done.label(), "done");
        assert_eq!(ReanalyzeState::Failed.label(), "failed");
        assert_eq!(reanalyze_error_label(REANALYZE_ERR_NONE), "none");
        assert_eq!(
            reanalyze_error_label(REANALYZE_ERR_PATH_UNAVAILABLE),
            "path_unavailable"
        );
        assert_eq!(
            reanalyze_error_label(REANALYZE_ERR_PATH_MISMATCH),
            "path_mismatch"
        );
        assert_eq!(
            reanalyze_error_label(REANALYZE_ERR_OUTSIDE_ROOT),
            "outside_root"
        );
        assert_eq!(
            reanalyze_error_label(REANALYZE_ERR_RESCAN_FAILED),
            "rescan_failed"
        );
        assert_eq!(
            reanalyze_error_label(REANALYZE_ERR_PATH_VANISHED),
            "path_vanished"
        );
        assert_eq!(
            reanalyze_error_label(REANALYZE_ERR_EXTRACT_FAILED),
            "extract_failed"
        );
        assert_eq!(reanalyze_error_label(REANALYZE_ERR_MAX + 1), "unknown");
    });

    timed_test!(reanalyze_range_is_disjoint_from_existing_scans, 30, {
        let max_key = reanalyze_key(u64::MAX, u64::MAX);
        assert!(
            max_key.as_slice() > heavy_done_scan_end(),
            "R rows must sort above the D range"
        );
        assert!(
            max_key.as_slice() < heavy_pending_scan_start(),
            "R rows must sort below the h range"
        );
        assert!(reanalyze_key(0, 0).as_slice() > heavy_done_scan_end());
        assert!(reanalyze_key(0, 0).as_slice() < heavy_pending_scan_start());

        for root in [0u64, 1, 7, u64::MAX] {
            let start = reanalyze_root_scan_start(root);
            let end = reanalyze_root_scan_end(root);
            assert!(start < end);
            assert!(start.as_slice() <= reanalyze_key(root, 0).as_slice());
            assert!(reanalyze_key(root, u64::MAX).as_slice() < end.as_slice());
        }
        assert!(
            reanalyze_root_scan_end(u64::MAX).as_slice()
                > reanalyze_key(u64::MAX, u64::MAX).as_slice()
        );
    });

    timed_test!(reanalyze_enqueue_is_idempotent_and_durable, 60, {
        let store = store("reanalyze-enqueue");
        let value = store.as_ref();

        assert!(reanalyze_get(value, 3, 40).unwrap().is_none());
        assert!(reanalyze_enqueue(value, 3, 40).unwrap());
        assert!(reanalyze_enqueue(value, 3, 40).unwrap());
        assert_eq!(
            reanalyze_counts(value, 3).unwrap(),
            ReanalyzeCounts {
                pending: 1,
                done: 0,
                failed: 0
            }
        );
        assert_eq!(reanalyze_pending_ids(value, 3, None, 8).unwrap(), vec![40]);

        reanalyze_put(value, 3, 40, ReanalyzeRow::done()).unwrap();
        assert_eq!(
            reanalyze_counts(value, 3).unwrap(),
            ReanalyzeCounts {
                pending: 0,
                done: 1,
                failed: 0
            }
        );
        assert_eq!(
            reanalyze_pending_ids(value, 3, None, 8).unwrap(),
            Vec::<u64>::new()
        );

        assert!(
            reanalyze_enqueue(value, 3, 40).unwrap(),
            "a terminal row is re-armed in place"
        );
        assert_eq!(
            reanalyze_counts(value, 3).unwrap(),
            ReanalyzeCounts {
                pending: 1,
                done: 0,
                failed: 0
            }
        );

        reanalyze_put(
            value,
            3,
            41,
            ReanalyzeRow::failed(REANALYZE_ERR_RESCAN_FAILED),
        )
        .unwrap();
        assert_eq!(
            reanalyze_counts(value, 3).unwrap(),
            ReanalyzeCounts {
                pending: 1,
                done: 0,
                failed: 1
            }
        );
        let failed = reanalyze_get(value, 3, 41).unwrap().expect("failed row");
        assert_eq!(failed.state, ReanalyzeState::Failed);
        assert_eq!(reanalyze_error_label(failed.error_code), "rescan_failed");

        assert_eq!(
            reanalyze_counts(value, 4).unwrap(),
            ReanalyzeCounts::default(),
            "roots are isolated"
        );
        assert_eq!(
            reanalyze_pending_ids(value, 4, None, 8).unwrap(),
            Vec::<u64>::new()
        );

        reanalyze_remove(value, 3, 40).unwrap();
        reanalyze_remove(value, 3, 40).unwrap();
        assert!(reanalyze_get(value, 3, 40).unwrap().is_none());
    });

    timed_test!(reanalyze_pending_ids_pages_and_skips_damaged_rows, 60, {
        let store = store("reanalyze-paging");
        let value = store.as_ref();
        for object_id in [5u64, 6, 7, 8, 9] {
            reanalyze_put(value, 2, object_id, ReanalyzeRow::PENDING).unwrap();
        }
        reanalyze_put(value, 2, 6, ReanalyzeRow::done()).unwrap();

        assert_eq!(
            reanalyze_pending_ids(value, 2, None, 0).unwrap(),
            Vec::<u64>::new()
        );
        assert_eq!(reanalyze_pending_ids(value, 2, None, 1).unwrap(), vec![5]);
        assert_eq!(
            reanalyze_pending_ids(value, 2, Some(5), 2).unwrap(),
            vec![7, 8]
        );
        assert_eq!(
            reanalyze_pending_ids(value, 2, Some(8), 8).unwrap(),
            vec![9]
        );
        assert_eq!(
            reanalyze_pending_ids(value, 2, Some(9), 8).unwrap(),
            Vec::<u64>::new()
        );
        assert_eq!(
            reanalyze_pending_ids(value, 2, Some(u64::MAX), 8).unwrap(),
            Vec::<u64>::new()
        );
        assert_eq!(
            reanalyze_pending_ids(value, 2, None, REANALYZE_ROWS_PER_ROOT).unwrap(),
            vec![5, 7, 8, 9]
        );

        store.put_batch(&[(reanalyze_key(2, 10), vec![0])]).unwrap();
        store
            .put_batch(&[(reanalyze_key(2, 11), vec![9, 9])])
            .unwrap();
        assert_eq!(
            reanalyze_pending_ids(value, 2, Some(9), 8).unwrap(),
            Vec::<u64>::new(),
            "damaged rows are skipped"
        );
        assert_eq!(
            reanalyze_counts(value, 2).unwrap(),
            ReanalyzeCounts {
                pending: 4,
                done: 1,
                failed: 0
            }
        );
    });

    timed_test!(reanalyze_capacity_prunes_terminal_rows, 120, {
        let store = store("reanalyze-capacity");
        let value = store.as_ref();
        for object_id in 0..REANALYZE_ROWS_PER_ROOT as u64 {
            reanalyze_put(value, 9, object_id, ReanalyzeRow::done()).unwrap();
        }
        assert_eq!(
            reanalyze_counts(value, 9).unwrap().total(),
            REANALYZE_ROWS_PER_ROOT as u32
        );

        assert!(
            reanalyze_enqueue(value, 9, 10_000).unwrap(),
            "terminal rows are pruned to make room"
        );
        let counts = reanalyze_counts(value, 9).unwrap();
        assert_eq!(counts.pending, 1);
        assert_eq!(counts.done, REANALYZE_COMPLETED_KEEP as u32);
        assert_eq!(counts.total(), REANALYZE_COMPLETED_KEEP as u32 + 1);

        for object_id in 0..(REANALYZE_ROWS_PER_ROOT as u64 - 1) {
            reanalyze_put(value, 9, 20_000 + object_id, ReanalyzeRow::PENDING).unwrap();
        }
        let counts = reanalyze_counts(value, 9).unwrap();
        assert_eq!(
            counts.pending,
            REANALYZE_ROWS_PER_ROOT as u32 - REANALYZE_COMPLETED_KEEP as u32
        );
        assert!(
            !reanalyze_enqueue(value, 9, 99_999).unwrap(),
            "a pending-full queue rejects instead of growing"
        );
        assert_eq!(reanalyze_get(value, 9, 99_999).unwrap(), None);
    });

    timed_test!(reanalyze_prune_and_clear_are_bounded, 120, {
        let store = store("reanalyze-prune-clear");
        let value = store.as_ref();
        for object_id in 0..600u64 {
            reanalyze_put(value, 1, object_id, ReanalyzeRow::done()).unwrap();
        }
        reanalyze_put(value, 1, 1, ReanalyzeRow::PENDING).unwrap();
        // 599 rows are terminal: object 1 was re-armed to pending above.
        assert_eq!(
            reanalyze_prune_completed(value, 1, REANALYZE_COMPLETED_KEEP).unwrap(),
            599 - REANALYZE_COMPLETED_KEEP
        );
        assert_eq!(
            reanalyze_counts(value, 1).unwrap(),
            ReanalyzeCounts {
                pending: 1,
                done: REANALYZE_COMPLETED_KEEP as u32,
                failed: 0
            }
        );
        assert_eq!(
            reanalyze_prune_completed(value, 1, REANALYZE_ROWS_PER_ROOT).unwrap(),
            0
        );

        for object_id in 0..40u64 {
            reanalyze_put(value, 2, object_id, ReanalyzeRow::PENDING).unwrap();
        }
        assert_eq!(reanalyze_clear_root(value, 2).unwrap(), 40);
        assert_eq!(
            reanalyze_counts(value, 2).unwrap(),
            ReanalyzeCounts::default()
        );
        assert_eq!(reanalyze_clear_root(value, 2).unwrap(), 0);
        assert_eq!(
            reanalyze_counts(value, 1).unwrap().pending,
            1,
            "other roots are untouched"
        );
    });
}

pub fn state_get(
    store: &dyn EngineStateStore,
    root_id: u64,
    object_id: u64,
) -> StateResult<Option<FileRecord>> {
    match store.get(&file_key(root_id, object_id))? {
        Some(bytes) => FileRecord::decode(&bytes).map(Some),
        None => Ok(None),
    }
}

pub fn state_get_root(
    store: &dyn EngineStateStore,
    root_id: u64,
) -> StateResult<Option<RootState>> {
    match store.get(&root_key(root_id))? {
        Some(bytes) => Ok(Some(RootState {
            needs_reconcile: bytes.first().is_some_and(|&b| b != 0),
        })),
        None => Ok(None),
    }
}

pub fn state_set_root(
    store: &dyn EngineStateStore,
    root_id: u64,
    state: RootState,
) -> StateResult<()> {
    store.put_batch(&[(
        root_key(root_id).to_vec(),
        vec![u8::from(state.needs_reconcile)],
    )])
}

pub fn state_mark_needs_reconcile(store: &dyn EngineStateStore, root_id: u64) -> StateResult<()> {
    let mut state = state_get_root(store, root_id)?.unwrap_or_default();
    state.needs_reconcile = true;
    state_set_root(store, root_id, state)
}

pub fn heavy_pending_parse_key(key: &[u8]) -> Option<(u64, u64)> {
    let root_bytes: [u8; 8] = key.get(1..9)?.try_into().ok()?;
    let object_bytes: [u8; 8] = key.get(9..17)?.try_into().ok()?;
    if key.first() != Some(&b'h') || key.len() != 17 {
        return None;
    }
    Some((
        u64::from_be_bytes(root_bytes),
        u64::from_be_bytes(object_bytes),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timed_test;
    use ps_engine_state::StateBackend;
    use ps_engine_state::open_state_store;
    use std::path::PathBuf;

    fn tmp_dir(name: &str) -> PathBuf {
        // shared runner: registers the dir so `timed_test!`'s RunDrainer
        // wipes it on success (AGENTS §15.2; no test residue allowed).
        crate::test_support::tmp_dir("ps-engine-state", name)
    }

    timed_test!(file_record_roundtrip_and_extremes, 30, {
        let record = FileRecord {
            size: u64::MAX,
            mtime_ms: u64::MAX,
            content_ver: u32::MAX,
            parser_ver: u32::MAX,
            seg_count: u32::MAX,
        };
        let bytes = record.encode();
        assert_eq!(FileRecord::decode(&bytes).unwrap(), record);
        let zero = FileRecord::ZERO;
        assert_eq!(FileRecord::decode(&zero.encode()).unwrap(), zero);
        assert_eq!(
            zero,
            FileRecord {
                size: 0,
                mtime_ms: 0,
                content_ver: 0,
                parser_ver: 0,
                seg_count: 0
            }
        );
        assert!(FileRecord::decode(&bytes[..FILE_RECORD_LEN - 1]).is_err());
        assert!(FileRecord::decode(&[]).is_err());
    });

    timed_test!(key_ordering_is_root_then_object, 30, {
        assert!(file_key(1, 9) < file_key(2, 0), "root sorts before object");
        assert!(file_key(1, 1) < file_key(1, 2));
        assert!(file_key(1, u64::MAX) < file_prefix_end(1));
        assert!(file_key(2, 0) >= file_prefix_end(1));
        assert_eq!(
            file_prefix_end(u64::MAX),
            file_prefix_end(u64::MAX),
            "saturation never wraps into another root"
        );
    });

    timed_test!(journal_cursor_get_put_roundtrips_idempotently, 30, {
        let dir = tmp_dir("journal-cursor-state");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        let root_id = 42u64;
        let cursor = [7u8; JOURNAL_CURSOR_LEN];

        // Absent -> None (no durable cursor yet).
        assert_eq!(journal_cursor_get(store.as_ref(), root_id).unwrap(), None);

        // Put then read: exact raw bytes survive (codec lives in ps-fs).
        journal_cursor_put(store.as_ref(), root_id, &cursor).unwrap();
        assert_eq!(
            journal_cursor_get(store.as_ref(), root_id).unwrap(),
            Some(cursor.to_vec())
        );

        // Overwrite is idempotent: same key, last write wins, no growth.
        let newer = [9u8; JOURNAL_CURSOR_LEN];
        journal_cursor_put(store.as_ref(), root_id, &newer).unwrap();
        assert_eq!(
            journal_cursor_get(store.as_ref(), root_id).unwrap(),
            Some(newer.to_vec())
        );

        // Roots are isolated; the key never collides with file rows.
        assert_eq!(
            journal_cursor_get(store.as_ref(), root_id + 1).unwrap(),
            None
        );
        let key = journal_cursor_key(root_id);
        assert_eq!(key.len(), JOURNAL_CURSOR_KEY_LEN);
        assert_eq!(key[0], JOURNAL_CURSOR_PREFIX);
    });

    timed_test!(journal_cursor_remove_clears_only_the_target_root, 30, {
        let dir = tmp_dir("journal-cursor-remove");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();
        let removed_root = 7u64;
        let live_root = 8u64;
        let cursor = [11u8; JOURNAL_CURSOR_LEN];

        journal_cursor_put(store.as_ref(), removed_root, &cursor).unwrap();
        journal_cursor_put(store.as_ref(), live_root, &cursor).unwrap();
        journal_cursor_remove(store.as_ref(), removed_root).unwrap();

        assert_eq!(
            journal_cursor_get(store.as_ref(), removed_root).unwrap(),
            None
        );
        assert_eq!(
            journal_cursor_get(store.as_ref(), live_root).unwrap(),
            Some(cursor.to_vec())
        );
        // Removal is idempotent: a repeated remove-root must still succeed.
        journal_cursor_remove(store.as_ref(), removed_root).unwrap();
    });

    timed_test!(heavy_pending_key_and_path_codec_roundtrip, 30, {
        assert_eq!(
            heavy_pending_parse_key(&heavy_pending_key(3, 44)),
            Some((3, 44))
        );
        assert_eq!(heavy_pending_parse_key(&file_key(3, 44)), None);
        assert_eq!(heavy_pending_parse_key(b"h12345678901234567"), None);
        assert_eq!(
            heavy_pending_parse_key(&[b'x'; 17]),
            None,
            "wrong prefix must not parse"
        );
        assert!(heavy_pending_key(0, 0) < heavy_pending_key(0, 1));
        assert!(heavy_pending_key(0, u64::MAX).as_slice() < heavy_pending_scan_end());
        assert!(heavy_pending_scan_start() < heavy_pending_key(0, 0).as_slice());

        let path = Path::new("中文/照片 😀.jpg");
        let encoded = heavy_pending_encode_path(path);
        assert_eq!(heavy_pending_decode_path(&encoded).as_deref(), Some(path));
        assert_eq!(
            heavy_pending_decode_path(&[]).as_deref(),
            Some(Path::new(""))
        );
        #[cfg(windows)]
        assert_eq!(heavy_pending_decode_path(&[0]), None);
    });

    timed_test!(heavy_pending_put_remove_and_reconcile_arm, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("heavy-pending")).unwrap();
        let path = Path::new("root/photo.jpg");
        heavy_pending_put(store.as_ref(), 4, 17, path).unwrap();
        let key = heavy_pending_key(4, 17);
        assert_eq!(
            heavy_pending_decode_path(&store.get(&key).unwrap().unwrap()).as_deref(),
            Some(path)
        );
        assert!(
            !state_get_root(store.as_ref(), 4)
                .unwrap()
                .is_some_and(|s| s.needs_reconcile)
        );
        state_mark_needs_reconcile(store.as_ref(), 4).unwrap();
        assert!(
            state_get_root(store.as_ref(), 4)
                .unwrap()
                .unwrap()
                .needs_reconcile
        );
        heavy_pending_remove(store.as_ref(), 4, 17).unwrap();
        assert!(store.get(&key).unwrap().is_none());
        heavy_pending_remove(store.as_ref(), 4, 17).unwrap();
    });

    timed_test!(heavy_done_marker_key_and_kind_isolation, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("heavy-done")).unwrap();
        let key = heavy_done_key(7, 99, HEAVY_DONE_KIND_PHOTO);
        assert_eq!(key.len(), 18);
        assert_eq!(key[0], b'D');
        assert!(
            key.as_slice() < heavy_pending_scan_start(),
            "completion markers must sort below the backlog range"
        );
        assert!(
            !(heavy_pending_scan_start() <= key.as_slice()
                && key.as_slice() < heavy_pending_scan_end()),
            "a marker must never be counted as backlog"
        );
        assert_ne!(
            heavy_done_key(7, 99, HEAVY_DONE_KIND_PHOTO),
            heavy_done_key(7, 99, HEAVY_DONE_KIND_VIDEO)
        );
        assert_ne!(
            heavy_done_key(7, 99, HEAVY_DONE_KIND_PHOTO),
            heavy_done_key(7, 98, HEAVY_DONE_KIND_PHOTO)
        );
        assert_eq!(heavy_done_key(u64::MAX, u64::MAX, u8::MAX).len(), 18);
        assert_eq!(
            heavy_done_parse_key(&key),
            Some((7, 99, HEAVY_DONE_KIND_PHOTO))
        );
        assert_eq!(
            heavy_done_parse_key(&heavy_done_key(u64::MAX, u64::MAX, u8::MAX)),
            Some((u64::MAX, u64::MAX, u8::MAX))
        );
        assert_eq!(heavy_done_parse_key(b""), None);
        assert_eq!(heavy_done_parse_key(b"D"), None);
        assert_eq!(heavy_done_parse_key(b"Dshort"), None);
        assert_eq!(heavy_done_parse_key(&[b'E'; 18]), None);
        assert_eq!(heavy_done_parse_key(&[b'D'; 17]), None);
        assert_eq!(heavy_done_parse_key(&[b'D'; 19]), None);
        assert!(heavy_done_scan_start() <= key.as_slice());
        assert!(heavy_done_scan_start() < heavy_done_scan_end());
        assert!(key.as_slice() < heavy_done_scan_end());
        assert!(
            heavy_done_key(u64::MAX, u64::MAX, u8::MAX).as_slice() < heavy_done_scan_end(),
            "the widest marker still falls inside the range"
        );

        assert!(
            !heavy_done_exists(store.as_ref(), 7, 99, HEAVY_DONE_KIND_PHOTO).unwrap(),
            "absent marker is not proof either way"
        );
        heavy_done_put(store.as_ref(), 7, 99, HEAVY_DONE_KIND_PHOTO).unwrap();
        assert!(heavy_done_exists(store.as_ref(), 7, 99, HEAVY_DONE_KIND_PHOTO).unwrap());
        assert!(
            !heavy_done_exists(store.as_ref(), 7, 99, HEAVY_DONE_KIND_VIDEO).unwrap(),
            "photo completion must not imply video"
        );
        assert!(!heavy_done_exists(store.as_ref(), 7, 98, HEAVY_DONE_KIND_PHOTO).unwrap());
        assert!(!heavy_done_exists(store.as_ref(), 8, 99, HEAVY_DONE_KIND_PHOTO).unwrap());

        heavy_done_put(store.as_ref(), 7, 99, HEAVY_DONE_KIND_VIDEO).unwrap();
        heavy_done_remove(store.as_ref(), 7, 99, HEAVY_DONE_KIND_PHOTO).unwrap();
        assert!(!heavy_done_exists(store.as_ref(), 7, 99, HEAVY_DONE_KIND_PHOTO).unwrap());
        assert!(heavy_done_exists(store.as_ref(), 7, 99, HEAVY_DONE_KIND_VIDEO).unwrap());
        heavy_done_remove(store.as_ref(), 7, 99, HEAVY_DONE_KIND_VIDEO).unwrap();
        heavy_done_remove(store.as_ref(), 7, 99, HEAVY_DONE_KIND_VIDEO).unwrap();
        assert!(!heavy_done_exists(store.as_ref(), 7, 99, HEAVY_DONE_KIND_VIDEO).unwrap());
    });

    #[test]
    fn video_cover_marker_round_trips_and_rejects_corruption() {
        let marker = VideoCoverMarker {
            size: u64::MAX,
            mtime_ms: 1_700_000_000_123,
            status: VIDEO_COVER_STATUS_NO_FRAMES,
            attempts: u8::MAX,
            retry_at_ms: 42,
        };
        let bytes = marker.encode();
        assert_eq!(bytes.len(), VIDEO_COVER_MARKER_LEN);
        assert_eq!(VideoCoverMarker::decode(&bytes), Some(marker));
        assert!(marker.matches(u64::MAX, 1_700_000_000_123));
        assert!(!marker.matches(u64::MAX, 1_700_000_000_124));

        assert_eq!(VideoCoverMarker::decode(&[]), None);
        assert_eq!(VideoCoverMarker::decode(&bytes[..26]), None);
        assert_eq!(VideoCoverMarker::decode(&[0u8; 28]), None);
        let mut wrong_version = bytes;
        wrong_version[0] = VIDEO_COVER_MARKER_VERSION + 1;
        assert_eq!(VideoCoverMarker::decode(&wrong_version), None);
        let mut wrong_status = bytes;
        wrong_status[17] = VIDEO_COVER_STATUS_FAILED + 1;
        assert_eq!(VideoCoverMarker::decode(&wrong_status), None);
    }

    #[test]
    fn video_cover_marker_key_is_root_and_object_scoped() {
        let one = video_cover_marker_key(1, 2);
        assert_eq!(one.len(), 17);
        assert_eq!(one[0], VIDEO_COVER_MARKER_PREFIX);
        assert_ne!(one, video_cover_marker_key(1, 3));
        assert_ne!(one, video_cover_marker_key(2, 2));
        assert_ne!(one[0], b'x');
        assert_ne!(one[0], b'h');
        assert_ne!(one[0], b'D');
    }

    timed_test!(bool_policy_codec_covers_all_byte_boundaries, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("bool-policy")).unwrap();
        let key = INCLUDE_HIDDEN_KEY;

        assert_eq!(
            bool_policy_get(store.as_ref(), key, "hidden file indexing").unwrap(),
            None
        );

        for value in [false, true] {
            bool_policy_put(store.as_ref(), key, value).unwrap();
            assert_eq!(
                bool_policy_get(store.as_ref(), key, "hidden file indexing").unwrap(),
                Some(value)
            );
        }

        for bad in [vec![], vec![2], vec![0, 1], vec![255]] {
            store.put_batch(&[(key.to_vec(), bad.clone())]).unwrap();
            assert!(matches!(
                bool_policy_get(store.as_ref(), key, "hidden file indexing"),
                Err(StateError::Corrupt(_))
            ));
        }
    });

    timed_test!(enum_policy_codec_covers_tags_and_bounds, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("enum-policy")).unwrap();
        let key = INDEX_MODE_KEY;

        assert_eq!(
            enum_policy_get(store.as_ref(), key, "index mode", 2).unwrap(),
            None
        );

        for tag in 0..=2 {
            enum_policy_put(store.as_ref(), key, tag, "index mode", 2).unwrap();
            assert_eq!(
                enum_policy_get(store.as_ref(), key, "index mode", 2).unwrap(),
                Some(tag)
            );
        }

        assert!(matches!(
            enum_policy_put(store.as_ref(), key, 3, "index mode", 2),
            Err(StateError::Corrupt(_))
        ));

        for bad in [vec![], vec![3], vec![0, 1], vec![255]] {
            store.put_batch(&[(key.to_vec(), bad.clone())]).unwrap();
            assert!(matches!(
                enum_policy_get(store.as_ref(), key, "index mode", 2),
                Err(StateError::Corrupt(_))
            ));
        }
    });

    timed_test!(u64_policy_codec_covers_width_and_range, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("u64-policy")).unwrap();
        let key = ANALYSIS_VIDEO_ASR_SECONDS_KEY;
        const MAX: u64 = 3_600;

        assert_eq!(
            u64_policy_get(store.as_ref(), key, "video asr seconds", MAX).unwrap(),
            None
        );

        for value in [0u64, 1, 3_599, 3_600] {
            u64_policy_put(store.as_ref(), key, value, "video asr seconds", MAX).unwrap();
            assert_eq!(
                u64_policy_get(store.as_ref(), key, "video asr seconds", MAX).unwrap(),
                Some(value)
            );
        }

        assert!(matches!(
            u64_policy_put(store.as_ref(), key, 3_601, "video asr seconds", MAX),
            Err(StateError::Corrupt(_))
        ));

        let mut out_of_range = 3_601u64.to_be_bytes().to_vec();
        out_of_range[0] = 0xff;
        for bad in [
            vec![],
            vec![0; 7],
            vec![0; 9],
            vec![0xff; 8],
            out_of_range,
            // Boundary + 1 in its real big-endian encoding. The previous
            // literal decoded to 257, which is a legal ASR value, so the
            // assertion below was checking a valid row as corruption.
            3_601u64.to_be_bytes().to_vec(),
        ] {
            store.put_batch(&[(key.to_vec(), bad.clone())]).unwrap();
            assert!(matches!(
                u64_policy_get(store.as_ref(), key, "video asr seconds", MAX),
                Err(StateError::Corrupt(_))
            ));
        }
    });

    timed_test!(root_state_roundtrip_and_empty_treated_unreconciled, 30, {
        let store = open_state_store(StateBackend::Redb, &tmp_dir("roots")).unwrap();
        assert!(state_get_root(store.as_ref(), 7).unwrap().is_none());
        state_set_root(
            store.as_ref(),
            7,
            RootState {
                needs_reconcile: true,
            },
        )
        .unwrap();
        assert!(
            state_get_root(store.as_ref(), 7)
                .unwrap()
                .is_some_and(|s| s.needs_reconcile)
        );
        state_set_root(store.as_ref(), 7, RootState::default()).unwrap();
        assert!(
            !state_get_root(store.as_ref(), 7)
                .unwrap()
                .unwrap()
                .needs_reconcile
        );
    });

    timed_test!(parse_fail_record_codec_roundtrip_and_extremes, 30, {
        let record = ParseFailRecord {
            parser_ver: u32::MAX,
            class: ParseErrorClass::Config,
            attempt_count: u32::MAX,
            retry_after_ms: u64::MAX,
        };
        assert_eq!(ParseFailRecord::decode(&record.encode()).unwrap(), record);
        assert_eq!(
            ParseFailRecord::decode(&ParseFailRecord::ZERO.encode()).unwrap(),
            ParseFailRecord::ZERO
        );
        // truncated / wrong-length rows are corrupt
        assert!(ParseFailRecord::decode(&record.encode()[..PARSE_FAIL_LEN - 1]).is_err());
        assert!(ParseFailRecord::decode(&[]).is_err());
        // unknown class byte is corrupt, never silently remapped
        let mut bad = record.encode();
        bad[4] = 99;
        assert!(ParseFailRecord::decode(&bad).is_err());
        // every legal class code roundtrips
        for class in [
            ParseErrorClass::Retryable,
            ParseErrorClass::Permanent,
            ParseErrorClass::Config,
        ] {
            let r = ParseFailRecord {
                parser_ver: 7,
                class,
                attempt_count: 3,
                retry_after_ms: 1234,
            };
            assert_eq!(ParseFailRecord::decode(&r.encode()).unwrap(), r);
        }
    });

    timed_test!(parse_fail_key_shape_and_scan_range, 30, {
        let key = parse_fail_key(u64::MAX, u64::MAX);
        assert_eq!(parse_fail_parse_key(&key), Some((u64::MAX, u64::MAX)));
        assert!(parse_fail_scan_start() <= key.as_slice());
        assert!(key.as_slice() < parse_fail_scan_end());
        assert!(parse_fail_scan_start() < parse_fail_scan_end());
        assert_eq!(
            parse_fail_parse_key(&parse_fail_key(0, 0)),
            Some((0, 0)),
            "the smallest key is well formed"
        );
        assert_eq!(parse_fail_parse_key(b""), None);
        assert_eq!(parse_fail_parse_key(b"f"), None);
        assert_eq!(parse_fail_parse_key(b"fshort"), None);
        assert_eq!(
            parse_fail_parse_key(&[b'f'; 17]),
            Some((0x6666_6666_6666_6666, 0x6666_6666_6666_6666))
        );
        let mut overlong = key.clone();
        overlong.push(0);
        assert_eq!(parse_fail_parse_key(&overlong), None);
        let mut wrong_prefix = key.clone();
        wrong_prefix[0] = b'e';
        assert_eq!(parse_fail_parse_key(&wrong_prefix), None);
        // An adjacent plane's key must never be counted as a parse failure.
        assert!(parse_fail_parse_key(&crate::state::heavy_pending_key(1, 2)).is_none());

        // Per-root sweep bounds: start is the bare 9-byte prefix, end is the
        // next root's prefix (exclusive), so one root's rows never include a
        // neighbour's and the whole plane stays reachable.
        let lo = parse_fail_prefix_start(1);
        assert_eq!(lo, vec![b'f', 0, 0, 0, 0, 0, 0, 0, 1]);
        let hi = parse_fail_prefix_end(1);
        assert_eq!(hi, vec![b'f', 0, 0, 0, 0, 0, 0, 0, 2]);
        assert!(lo.as_slice() <= parse_fail_key(1, 0).as_slice());
        assert!(parse_fail_key(1, u64::MAX).as_slice() < hi.as_slice());
        assert!(parse_fail_key(0, u64::MAX).as_slice() < lo.as_slice());
        assert!(hi.as_slice() <= parse_fail_key(2, 0).as_slice());
        // u64::MAX has no successor root: the bound is the plane end.
        assert_eq!(
            parse_fail_prefix_end(u64::MAX),
            parse_fail_scan_end().to_vec()
        );
        let top = parse_fail_key(u64::MAX, u64::MAX);
        assert!(parse_fail_prefix_start(u64::MAX).as_slice() <= top.as_slice());
        assert!(top.as_slice() < parse_fail_prefix_end(u64::MAX).as_slice());
    });

    timed_test!(parse_fail_class_and_stale_semantics, 30, {
        assert_eq!(ParseErrorClass::Retryable.code(), 0);
        assert_eq!(ParseErrorClass::Permanent.code(), 1);
        assert_eq!(ParseErrorClass::Config.code(), 2);
        assert_eq!(
            ParseErrorClass::from_code(0),
            Some(ParseErrorClass::Retryable)
        );
        assert_eq!(
            ParseErrorClass::from_code(1),
            Some(ParseErrorClass::Permanent)
        );
        assert_eq!(ParseErrorClass::from_code(2), Some(ParseErrorClass::Config));
        assert_eq!(ParseErrorClass::from_code(3), None);
        // stale = older parser version, even at the far horizon
        let row = ParseFailRecord {
            parser_ver: 4,
            class: ParseErrorClass::Permanent,
            attempt_count: 1,
            retry_after_ms: u64::MAX,
        };
        assert!(row.is_stale(5));
        assert!(!row.is_stale(4));
        assert!(!row.is_stale(3));
    });

    timed_test!(parse_fail_backoff_grows_exponentially_and_caps, 30, {
        // Retryable: 60s * 2^(n-1), capped at 24h
        assert_eq!(parse_fail_backoff_ms(ParseErrorClass::Retryable, 1), 60_000);
        assert_eq!(
            parse_fail_backoff_ms(ParseErrorClass::Retryable, 2),
            120_000
        );
        assert_eq!(
            parse_fail_backoff_ms(ParseErrorClass::Retryable, 3),
            240_000
        );
        assert_eq!(
            parse_fail_backoff_ms(ParseErrorClass::Retryable, 20),
            86_400_000,
            "exponent saturates at the 24h cap"
        );
        assert_eq!(
            parse_fail_backoff_ms(ParseErrorClass::Retryable, u32::MAX),
            86_400_000,
            "huge attempt counts saturate, never overflow"
        );
        // Permanent/Config: long horizon, upgrade is the real re-arm
        assert_eq!(
            parse_fail_backoff_ms(ParseErrorClass::Permanent, 1),
            7 * 86_400_000
        );
        assert_eq!(
            parse_fail_backoff_ms(ParseErrorClass::Config, 1),
            7 * 86_400_000
        );
    });

    timed_test!(
        parse_fail_rows_persist_roundtrip_and_corrupt_read_degrades,
        30,
        {
            let store = open_state_store(StateBackend::Redb, &tmp_dir("parse-fail-store")).unwrap();
            let obj = 77u64;
            assert!(parse_fail_get(store.as_ref(), 1, obj).unwrap().is_none());
            let record = ParseFailRecord {
                parser_ver: 9,
                class: ParseErrorClass::Retryable,
                attempt_count: 4,
                retry_after_ms: 1_000_000,
            };
            parse_fail_put(store.as_ref(), 1, obj, &record).unwrap();
            assert_eq!(
                parse_fail_get(store.as_ref(), 1, obj).unwrap(),
                Some(record)
            );
            // key is namespaced per root
            assert!(parse_fail_get(store.as_ref(), 2, obj).unwrap().is_none());
            parse_fail_remove(store.as_ref(), 1, obj).unwrap();
            assert!(parse_fail_get(store.as_ref(), 1, obj).unwrap().is_none());
            // a corrupt row degrades to None instead of wedging the file
            store
                .put_batch(&[(parse_fail_key(1, obj), vec![1, 2, 3])])
                .unwrap();
            assert!(parse_fail_get(store.as_ref(), 1, obj).unwrap().is_none());
        }
    );

    timed_test!(source_state_codec_roundtrip_and_extremes, 30, {
        let record = SourceState {
            offline: true,
            class: OfflineClass::Io.code(),
            attempt_count: u32::MAX,
            retry_after_ms: u64::MAX,
            since_ms: u64::MAX,
        };
        assert_eq!(SourceState::decode(&record.encode()).unwrap(), record);
        assert_eq!(
            SourceState::decode(&SourceState::ZERO.encode()).unwrap(),
            SourceState::ZERO
        );
        assert!(SourceState::decode(&record.encode()[..SOURCE_STATE_LEN - 1]).is_err());
        assert!(SourceState::decode(&[]).is_err());
        // offline row with an unknown class byte is corrupt
        let mut bad = record.encode();
        bad[1] = 99;
        assert!(SourceState::decode(&bad).is_err());
        // an online row may carry class 0
        let mut online = SourceState::ZERO.encode();
        online[0] = 0;
        assert!(SourceState::decode(&online).is_ok());
        for class in [OfflineClass::Io, OfflineClass::EmptyScan] {
            let r = SourceState {
                offline: true,
                class: class.code(),
                attempt_count: 7,
                retry_after_ms: 1_234,
                since_ms: 5_678,
            };
            assert_eq!(SourceState::decode(&r.encode()).unwrap(), r);
        }
        assert_eq!(OfflineClass::from_code(1), Some(OfflineClass::Io));
        assert_eq!(OfflineClass::from_code(2), Some(OfflineClass::EmptyScan));
        assert_eq!(OfflineClass::from_code(0), None);
        assert_eq!(OfflineClass::from_code(3), None);
    });

    timed_test!(
        source_state_persists_roundtrip_and_corrupt_read_is_online,
        30,
        {
            let store =
                open_state_store(StateBackend::Redb, &tmp_dir("source-state-store")).unwrap();
            assert!(source_state_get(store.as_ref(), 3).unwrap().is_none());
            let record = SourceState {
                offline: true,
                class: OfflineClass::Io.code(),
                attempt_count: 2,
                retry_after_ms: 9_000_000,
                since_ms: 1_000_000,
            };
            source_state_put(store.as_ref(), 3, &record).unwrap();
            assert_eq!(source_state_get(store.as_ref(), 3).unwrap(), Some(record));
            assert!(
                source_state_get(store.as_ref(), 4).unwrap().is_none(),
                "per-root"
            );
            source_state_remove(store.as_ref(), 3).unwrap();
            assert!(source_state_get(store.as_ref(), 3).unwrap().is_none());
            store
                .put_batch(&[(source_key(3).to_vec(), vec![9, 9])])
                .unwrap();
            assert!(
                source_state_get(store.as_ref(), 3).unwrap().is_none(),
                "corrupt row degrades to online, never wedges the source"
            );
        }
    );

    timed_test!(source_offline_backoff_grows_exponentially_and_caps, 30, {
        assert_eq!(source_offline_backoff_ms(1), 30_000);
        assert_eq!(source_offline_backoff_ms(2), 60_000);
        assert_eq!(source_offline_backoff_ms(3), 120_000);
        assert_eq!(source_offline_backoff_ms(20), 6 * 3_600_000, "6h cap");
        assert_eq!(
            source_offline_backoff_ms(u32::MAX),
            6 * 3_600_000,
            "huge attempts saturate, never overflow"
        );
        assert_eq!(EMPTY_SCAN_CONFIRM, 2);
        assert_eq!(EMPTY_SCAN_CONFIRM_MIN_GAP_MS, 30_000);
    });

    fn absolute_rule(suffix: &str) -> String {
        #[cfg(windows)]
        let root = "C:\\";
        #[cfg(not(windows))]
        let root = "/";
        format!("{root}{suffix}")
    }

    timed_test!(exclude_dirs_roundtrip_bounds_and_corruption, 30, {
        let dir = tmp_dir("exclude-dirs-codec");
        let store = open_state_store(StateBackend::Redb, &dir).unwrap();

        // Absent row: no user rules (the pinned cloud guard is separate).
        assert!(exclude_dirs_get(store.as_ref()).unwrap().is_empty());

        // Unicode and separator variety survive byte-exactly.
        let one = vec![absolute_rule("工作\\目标")];
        exclude_dirs_put(store.as_ref(), &one).unwrap();
        assert_eq!(exclude_dirs_get(store.as_ref()).unwrap(), one);

        // Empty list persists as an empty row and reads back empty.
        exclude_dirs_put(store.as_ref(), &[]).unwrap();
        assert!(exclude_dirs_get(store.as_ref()).unwrap().is_empty());

        // Maximum legal count round-trips; one past it is rejected.
        let max_rules: Vec<String> = (0..MAX_EXCLUDE_RULES)
            .map(|i| absolute_rule(&format!("d{i}")))
            .collect();
        exclude_dirs_put(store.as_ref(), &max_rules).unwrap();
        assert_eq!(exclude_dirs_get(store.as_ref()).unwrap(), max_rules);
        let too_many: Vec<String> = (0..=MAX_EXCLUDE_RULES)
            .map(|i| absolute_rule(&format!("d{i}")))
            .collect();
        assert!(exclude_dirs_put(store.as_ref(), &too_many).is_err());

        // Boundary +-1 bytes on one rule.
        let root = if cfg!(windows) { 3 } else { 1 };
        let exact = "a".repeat(MAX_EXCLUDE_RULE_LEN - root);
        let exact_rule = absolute_rule(&exact);
        assert_eq!(exact_rule.len(), MAX_EXCLUDE_RULE_LEN);
        exclude_dirs_put(store.as_ref(), &[exact_rule]).unwrap();
        let over = "a".repeat(MAX_EXCLUDE_RULE_LEN - root + 1);
        assert!(
            exclude_dirs_put(store.as_ref(), &[absolute_rule(&over)]).is_err(),
            "one byte over the rule cap is rejected"
        );

        // Invalid caller input never reaches the durable row.
        for bad in ["".to_owned(), "relative\\dir".to_owned(), "a\0b".to_owned()] {
            assert!(exclude_dirs_put(store.as_ref(), &[bad]).is_err());
        }

        // Corrupt rows surface instead of silently weakening a hard rule.
        store
            .put_batch(&[(EXCLUDE_DIRS_KEY.to_vec(), vec![0, 0, 0])])
            .unwrap();
        assert!(
            exclude_dirs_get(store.as_ref()).is_err(),
            "truncated prefix"
        );
        let mut overlong = Vec::new();
        overlong.extend_from_slice(
            &u32::try_from(MAX_EXCLUDE_RULE_LEN + 1)
                .unwrap()
                .to_be_bytes(),
        );
        overlong.extend_from_slice(&[b'a'; 8]);
        store
            .put_batch(&[(EXCLUDE_DIRS_KEY.to_vec(), overlong)])
            .unwrap();
        assert!(exclude_dirs_get(store.as_ref()).is_err(), "overlong rule");
        let invalid_utf8 = {
            let mut row = Vec::new();
            row.extend_from_slice(&2u32.to_be_bytes());
            row.extend_from_slice(&[0xFF, 0xFE]);
            row
        };
        store
            .put_batch(&[(EXCLUDE_DIRS_KEY.to_vec(), invalid_utf8)])
            .unwrap();
        assert!(exclude_dirs_get(store.as_ref()).is_err(), "invalid utf-8");
        let too_large = vec![0u8; max_exclude_row_len().unwrap() + 1];
        store
            .put_batch(&[(EXCLUDE_DIRS_KEY.to_vec(), too_large)])
            .unwrap();
        assert!(exclude_dirs_get(store.as_ref()).is_err(), "oversized row");
    });
}
