use std::io::{self, Read, Write};

pub const MAGIC: [u8; 4] = *b"PSIP";
pub const PROTOCOL_MAJOR: u16 = 0;
/// v2: adds the streaming search frame family (MSG_STREAM_SEARCH /
/// MSG_STREAM_BATCH, §7A.3/§38D.1). Major stays 0: one-frame-per-request
/// semantics are unaffected for every pre-existing message.
/// v3: adds `IndexStatus.heavy_pending` (ADR-IPC-WIRE-003).
/// v4: adds collection/schedule/settings projector requests.
/// v5: adds photo preview cache request/response.
/// v6: adds photo capture/GPS metadata search.
/// v7: adds filtered lexical search.
/// v8: adds business backup/restore requests. Major stays 0: the frame
/// envelope and existing message semantics are unchanged.
/// v9: adds Batch 2F ContentIdentity fold annotations to `SearchHit`
/// (`duplicates`, `group_token`, `duplicate_sample`) with additive serde
/// defaults.
/// v10: adds `IndexStatus.object_generation/content_generation` (doc §74
/// generation publication, GP-1) as additive trailing serde-default fields.
/// Major stays 0: older clients decode the frame payload prefix and ignore
/// the trailing fields (ADR-IPC-WIRE-003).
/// v11: adds the Batch 4C-v1 directory-aggregation family
/// (`MSG_HIERARCHY_DIRS` / `MSG_HIERARCHY_DIR_LIST`). Major stays 0: every
/// pre-existing message keeps its frame semantics.
/// v13: `IndexAction::SetIndexMode` and additive trailing
/// `IndexStatus.index_mode` expose the backend governor mode. Older clients
/// decode the prefix and ignore the trailing field (ADR-IPC-WIRE-003).
/// v14: adds the bounded schedule list request/response family.
/// v16: adds runtime analysis-lane control (`IndexAction::SetAnalysisLanes`)
/// and additive trailing `IndexStatus` fields. Major stays 0: older clients
/// decode the frame payload prefix and ignore trailing fields.
/// v17: adds additive indexed file metadata to `SearchHit`; clients can
/// distinguish "missing", "changed", and "unknown freshness" results.
/// v18: adds a streaming variant that carries structured hard filters.
/// v19: adds bounded daemon-backed GUI preference reads.
/// v20: adds additive trailing `RootStatus.expected_files` / `skipped_files`
/// (the root census denominator the Settings progress line needs).
/// v21: adds additive trailing `SearchPageFound.total` (the bounded ranking
/// size a paged client renders as its result count; ADR-IPC-WIRE-005).
/// v22: adds `Request::SearchPageOptions` (same page shape, plus the
/// caller's explicit fuzzy/semantic options; ADR-IPC-WIRE-006). The v21
/// `SearchPage` frame stays byte-identical.
/// v23: adds trailing `IndexStatus` heavy-backlog evidence
/// (`heavy_pending_saturated` / `heavy_in_flight` / `heavy_enabled`) and the
/// per-object `Request::ObjectStatus` family (ADR-IPC-WIRE-007). Both are
/// additive: older peers decode the prefix and ignore the tail.
/// v24: adds trailing `IndexStatus.heavy_done` / `heavy_done_saturated`,
/// the durable completion numerator behind the separated light/heavy
/// progress (KI-2026-11-08). Additive: v23 peers ignore the tail.
/// v25: adds trailing `IndexStatus.census_settled`, which tells the client
/// whether every enabled root has published a complete census denominator.
/// Additive: v24 peers ignore the tail.
/// v26: adds the `Request::DocumentPreview` / `Response::DocumentPreviewContent`
/// preview family (PR-2). Message-family only: the frame header is unchanged,
/// and a v25 daemon answers `Response::Error` for the new message type, which
/// the GUI degrades to the existing snippet.
/// v27: adds trailing `IndexStatus.parse_failures` /
/// `parse_failures_saturated` / `extract_errors_session`, the durable
/// parse-failure evidence behind KI-DOC-OBS-1. Additive: v26 peers ignore
/// the tail, and a v26 daemon leaves the fields at their defaults.
/// v28: adds `PreviewSource::BodyPrefix`, the honest label for a bounded
/// whole-body prefix read that has no verified segment mapping.
/// v29: adds trailing `MatchEvidence.slide_no` (PR-4 PPTX playback order).
/// Additive: v28 peers ignore the tail.
/// v30: adds trailing `MatchEvidence.section`, the human-readable chapter
/// label that lets the GUI ask for an exact-section preview. Additive to the
/// header layout: only the minor value byte moves.
/// v31: adds `Request::ReanalyzeObject` with a durable, idempotent per-object
/// re-extraction queue (PR-5.0 / KI-CAP-1). Additive: no existing frame shape
/// changes, and a v30 peer simply lacks the new message type.
/// v32: adds `DocumentPreviewSegment.geometry`, the source-pixel OCR line
/// rectangles that let the preview panel overlay the passage it shows
/// (PR-5.2). The field is `Option`, but it sits *inside* the segment record
/// after `text`, so a v31 frame has no byte for it: decoders must gate on
/// `protocol_minor >= 32` instead of probing for a trailing remainder.
/// v33: adds `Request::CancelDocumentPreview` (MSG 106) and the trailing
/// `IndexStatus` idle-gate fields. Additive: a v32 peer sees neither, and
/// the request variant is appended after `ReanalyzeObject` so no postcard
/// index moves.
/// v34: adds the trailing `PreviewStatus::ExtractSkipped` variant so a file
/// the index could not extract stops answering `NoText` (KI-2026-11-16-02).
/// Additive: the variant is appended after `Unsupported`, so every pre-v34
/// ordinal is unchanged, and a v33 daemon never emits it.
/// v35: adds the trailing `IndexStatus.heavy_dropped_oldest` counter so
/// the heavy-lane cap evictions behind KI-2026-11-01-10 are observable.
/// Additive: a v34 peer ignores the tail.
/// v36: adds the trailing `IndexStatus.sample_backfill_pending_roots` /
/// `sample_backfill_roots_total` pair so the legacy-row sample backfill
/// (KI-2026-11-08-01) is observable while it runs. Additive: a v35 peer
/// ignores the tail.
/// v37: adds the read-only `Request::ParseFailures` /
/// `Response::ParseFailureList` family (MSG 107/108) and the read-only
/// `Request::ReanalyzeStatusQuery` (MSG 109, answered with the existing
/// MSG_REANALYZE_OBJECT_REPLY). Message-family only: no existing frame
/// shape changes, and the request variants are appended after
/// `CancelDocumentPreview` so no postcard index moves.
/// v39: adds the ingest-owned model-download family (MSG 110–113): start,
/// cancel and a read-only status snapshot. All three request variants are
/// appended after `ParseFailures`, so no existing postcard index moves; the
/// only wire change is the new message types and the minor byte.
/// v40: adds trailing `MatchEvidence.highlight_spans` (A2, server-proven
/// match spans inside `snippet`) and trailing `SearchHit.similar` (A3,
/// simhash near-duplicate count). postcard reads a struct's fields in order,
/// so a v39 reader must not decode v40 `Vec<SearchHit>`-shaped payloads;
/// both sides of the bundled build move together.
/// v41: appends the trailing `IndexStatus.heavy_backfill_pending_roots` /
/// `heavy_backfill_roots_total` pair so the heavy-lane backfill sweep is
/// observable while it runs. Additive: a v40 peer ignores the tail.
/// v42: formalises the per-element trailing `RootStatus.hash_samples` /
/// `hash_failures` pair. `RootStatus` lives inside `Vec<RootStatus>` and
/// postcard is not self-describing, so appending fields there breaks every
/// element after the first: the decoder reads the next root's id as the
/// omitted counter. RC8 shipped this tail while still advertising minor 41
/// (commit b863ffd), so a decoder must consume the pair for any peer at v41
/// or newer; v42 only records the contract. Bumping the minor makes the
/// bundled C++ GUI and the backend re-declare the shape together.
/// v43: adds `RootStatus.excluded_files`, the exclude-policy subset of the
/// census skip count, as the final field of every root record. A v43 decoder
/// reads v42 records without it; the strict v42 decoder refuses the extra tail.
pub const PROTOCOL_MINOR: u16 = 44;

const SIZE_PREFIX_LEN: usize = 4;
const SIZE_MAJOR_MINOR: usize = 4;
const SIZE_MESSAGE_TYPE: usize = 2;
const SIZE_REQUEST_ID: usize = 8;
const SIZE_PAYLOAD_LEN: usize = 4;
pub const HEADER_LEN: usize =
    SIZE_PREFIX_LEN + SIZE_MAJOR_MINOR + SIZE_MESSAGE_TYPE + SIZE_REQUEST_ID + SIZE_PAYLOAD_LEN;

/// Hard cap on a single frame payload; guards against corrupt/hostile peers
/// triggering huge allocations.
pub const MAX_PAYLOAD_LEN: u32 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub message_type: u16,
    pub request_id: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum IpcError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("connection closed by peer")]
    ConnectionClosed,
    #[error("bad frame magic")]
    BadMagic,
    #[error("unsupported protocol version {0}.{1}")]
    VersionMismatch(u16, u16),
    #[error("frame payload too large: {0}")]
    FrameTooLarge(u32),
    #[error("payload decode error: {0}")]
    Decode(#[from] postcard::Error),
    #[error("payload encode error: {0}")]
    Encode(postcard::Error),
    #[error("message type mismatch: expected {expected}, got {actual}")]
    MessageTypeMismatch { expected: u16, actual: u16 },
    #[error("invalid endpoint name: {0}")]
    EndpointName(String),
    #[error("server connection limit reached")]
    ConnectionLimit,
    #[error("stale response id: expected {expected}, got {actual}")]
    StaleResponse { expected: u64, actual: u64 },
    #[error("request id 0 is reserved on the wire")]
    InvalidRequestId,
    #[error("stream never terminated: {0} frames without a Fused batch")]
    StreamTooLong(usize),
    #[error("security descriptor error: {0}")]
    SecurityDescriptor(String),
    #[error("peer user not permitted: {0}")]
    PeerDenied(String),
}

/// Writes one framed message: header + payload, all little-endian.
///
/// Layout: magic(4) | major(2) | minor(2) | message_type(2) | request_id(8) | payload_len(4)
pub fn write_frame<W: Write>(
    w: &mut W,
    message_type: u16,
    request_id: u64,
    payload: &[u8],
) -> Result<(), IpcError> {
    let payload_len =
        u32::try_from(payload.len()).map_err(|_| IpcError::FrameTooLarge(u32::MAX))?;
    if payload_len > MAX_PAYLOAD_LEN {
        return Err(IpcError::FrameTooLarge(payload_len));
    }
    let mut header = [0u8; HEADER_LEN];
    header[..4].copy_from_slice(&MAGIC);
    header[4..6].copy_from_slice(&PROTOCOL_MAJOR.to_le_bytes());
    header[6..8].copy_from_slice(&PROTOCOL_MINOR.to_le_bytes());
    header[8..10].copy_from_slice(&message_type.to_le_bytes());
    header[10..18].copy_from_slice(&request_id.to_le_bytes());
    header[18..22].copy_from_slice(&payload_len.to_le_bytes());
    w.write_all(&header)?;
    w.write_all(payload)?;
    w.flush()?;
    Ok(())
}

enum FillOutcome {
    Complete,
    CleanEof,
}

/// Fills `buf` entirely. Returns `CleanEof` only when zero bytes were read
/// before EOF (client closed without starting a frame).
fn fill_exact<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<FillOutcome, IpcError> {
    let mut filled = 0usize;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => {
                if filled == 0 {
                    return Ok(FillOutcome::CleanEof);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "partial frame header/body",
                )
                .into());
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(FillOutcome::Complete)
}

/// Reads one framed message. `Ok(None)` means the peer closed cleanly between
/// frames.
pub fn read_frame<R: Read>(r: &mut R) -> Result<Option<Frame>, IpcError> {
    let mut header = [0u8; HEADER_LEN];
    match fill_exact(r, &mut header)? {
        FillOutcome::CleanEof => return Ok(None),
        FillOutcome::Complete => {}
    }

    if header[..4] != MAGIC {
        return Err(IpcError::BadMagic);
    }
    let major = u16::from_le_bytes([header[4], header[5]]);
    let minor = u16::from_le_bytes([header[6], header[7]]);
    if major != PROTOCOL_MAJOR {
        return Err(IpcError::VersionMismatch(major, minor));
    }
    let message_type = u16::from_le_bytes([header[8], header[9]]);
    let request_id = u64::from_le_bytes(header[10..18].try_into().expect("8-byte slice"));
    let payload_len = u32::from_le_bytes([header[18], header[19], header[20], header[21]]);
    if payload_len > MAX_PAYLOAD_LEN {
        return Err(IpcError::FrameTooLarge(payload_len));
    }

    let mut payload = vec![0u8; payload_len as usize];
    match fill_exact(r, &mut payload)? {
        FillOutcome::CleanEof => {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "eof inside payload").into());
        }
        FillOutcome::Complete => {}
    }

    Ok(Some(Frame {
        message_type,
        request_id,
        payload,
    }))
}

pub fn encode_message<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, IpcError> {
    postcard::to_allocvec(value).map_err(IpcError::Encode)
}

pub fn decode_message<T: serde::de::DeserializeOwned>(payload: &[u8]) -> Result<T, IpcError> {
    postcard::from_bytes(payload).map_err(IpcError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{MSG_PING, MSG_STATUS, Request};
    use proptest::prelude::*;

    #[test]
    fn eof_inside_payload_fails_typed() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 7, 1, &[0u8; 32]).expect("encodes");
        buf.truncate(buf.len() - 5); // cut the tail of the payload
        let r = read_frame(&mut buf.as_slice());
        assert!(r.is_err(), "partial payload must not pass");
    }

    #[test]
    fn frame_roundtrip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 7, 42, b"hello").unwrap();
        assert_eq!(buf.len(), HEADER_LEN + 5);
        let frame = read_frame(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(frame.message_type, 7);
        assert_eq!(frame.request_id, 42);
        assert_eq!(frame.payload, b"hello");
    }

    #[test]
    fn frame_empty_payload_roundtrip() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 0, 0, b"").unwrap();
        let frame = read_frame(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(frame.payload, Vec::<u8>::new());
        assert_eq!(frame.request_id, 0);
    }

    #[test]
    fn multi_frames_in_one_buffer() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, b"a").unwrap();
        write_frame(&mut buf, 2, 2, b"bb").unwrap();
        let mut slice = buf.as_slice();
        let f1 = read_frame(&mut slice).unwrap().unwrap();
        let f2 = read_frame(&mut slice).unwrap().unwrap();
        assert_eq!(f1.payload, b"a");
        assert_eq!(f2.payload, b"bb");
        assert!(read_frame(&mut slice).unwrap().is_none());
    }

    #[test]
    fn clean_eof_between_frames_returns_none() {
        let buf: Vec<u8> = Vec::new();
        assert!(read_frame(&mut buf.as_slice()).unwrap().is_none());
    }

    #[test]
    fn partial_header_eof_is_error() {
        let buf = vec![b'P'];
        assert!(read_frame(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, b"").unwrap();
        buf[0] = b'X';
        assert!(matches!(
            read_frame(&mut buf.as_slice()),
            Err(IpcError::BadMagic)
        ));
    }

    #[test]
    fn protocol_major_mismatch_is_rejected() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, b"").unwrap();
        buf[4] = 99;
        assert!(matches!(
            read_frame(&mut buf.as_slice()),
            Err(IpcError::VersionMismatch(99, PROTOCOL_MINOR))
        ));
    }

    // Golden wire vectors: the exact byte sequence is part of the frozen wire
    // format (§8.3.1 little-endian contract). A header-layout change
    // requires an ADR-IPC-WIRE entry and a protocol_major bump; message
    // family additions (ADR-IPC-WIRE-002/003, streaming search, generation
    // publication, directory aggregation) bump minor in place — only the
    // minor value byte moves, the header layout itself is unchanged.
    //
    // Minor byte tracks `PROTOCOL_MINOR` (reviewed by hand, §44): v10 added
    // cross-process generation publication, v11 the Batch 4C-v1 directory
    // family, v12 the video timeline evidence sidecar, v13 the user
    // governor-mode action/status, v14 the bounded schedule list, v15 indexed
    // SearchHit metadata, v16 Smart Collection full-state snapshots, v17
    // runtime analysis-lane control/status, v18 filtered streaming, v19 GUI
    // preference reads, v20 the root census denominator and v21 the additive
    // `SearchPageFound.total` field. v22 adds `Request::SearchPageOptions`;
    // v23 adds the heavy-backlog status tail and `Request::ObjectStatus`;
    // v24 adds the heavy-completion status tail; v25 adds the census-settled
    // status tail; v26 adds the bounded document preview message family;
    // v27 adds the parse-failure status tail (KI-DOC-OBS-1); v28 adds the
    // `PreviewSource::BodyPrefix` variant; v29 adds trailing
    // `MatchEvidence.slide_no`; v30 adds trailing `MatchEvidence.section`;
    // v31 adds the targeted re-analysis request/reply family (PR-5.0);
    // v32 adds `DocumentPreviewSegment.geometry` (PR-5.2); v33 adds the
    // preview-cancel request (MSG 106) and the trailing idle-gate status
    // fields (KI-2026-11-14-01/05); v34 adds the trailing
    // `PreviewStatus::ExtractSkipped` variant (KI-2026-11-16-02); v35
    // adds the trailing `IndexStatus.heavy_dropped_oldest` counter; v36
    // adds the trailing sample-backfill progress pair (KI-2026-11-08-01);
    // v37 adds the read-only parse-failure/reanalyze-status family.
    // v38 adds the `ModelLaneStatus.enabled` byte between `ready` and
    // `detail`, so an intentionally disabled lane is distinguishable from a
    // missing artifact. Older readers must not decode v38 model-status
    // payloads: that byte would be read as the detail length prefix.
    // v39 adds the model-download request/reply family (MSG 110–113).
    // v40 appends `MatchEvidence.highlight_spans` and `SearchHit.similar`,
    // so v39 readers must not decode v40 hit payloads.
    // v44 appends the FFmpeg/FFprobe media-tool tail to `IndexStatus`.
    // Only byte 6 changed; every other byte and the whole header layout are
    // frozen.
    #[test]
    fn golden_wire_vector_header_bytes() {
        let mut buf = Vec::new();
        write_frame(&mut buf, MSG_PING, 0x0102_0304_0506_0708, &[0xAA, 0xBB]).unwrap();
        assert_eq!(
            buf,
            vec![
                b'P', b'S', b'I', b'P', // magic
                0x00, 0x00, // protocol_major = 0, little-endian
                0x2C, 0x00, // protocol_minor = 44 (v44: media tools), LE
                0x01, 0x00, // message_type = 1 (PING), little-endian
                0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // request_id, LE
                0x02, 0x00, 0x00, 0x00, // payload_length = 2, LE
                0xAA, 0xBB, // payload
            ]
        );
    }

    #[test]
    fn golden_wire_vector_message_encoding() {
        let payload = encode_message(&Request::Ping {
            client_version: "v9".into(),
        })
        .unwrap();
        assert_eq!(payload, vec![0x00, 0x02, b'v', b'9']);
    }

    #[test]
    fn golden_wire_vector_max_le_saturation() {
        // request_id = u64::MAX, payload = empty: verifies LE encoding of the
        // saturating boundary value.
        let mut buf = Vec::new();
        write_frame(&mut buf, MSG_STATUS, u64::MAX, b"").unwrap();
        assert_eq!(
            &buf[10..18],
            &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        assert_eq!(&buf[18..22], &[0, 0, 0, 0]);
    }

    #[test]
    fn minor_version_mismatch_is_accepted() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, b"ok").unwrap();
        buf[6] = (PROTOCOL_MINOR as u8).wrapping_add(9);
        let frame = read_frame(&mut buf.as_slice()).unwrap().unwrap();
        assert_eq!(frame.payload, b"ok");
    }

    #[test]
    fn oversized_declared_payload_is_rejected() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, b"").unwrap();
        for (i, b) in (MAX_PAYLOAD_LEN + 1).to_le_bytes().iter().enumerate() {
            buf[18 + i] = *b;
        }
        assert!(matches!(
            read_frame(&mut buf.as_slice()),
            Err(IpcError::FrameTooLarge(_))
        ));
    }

    #[test]
    fn eof_inside_payload_is_error() {
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, b"abcd").unwrap();
        buf.truncate(HEADER_LEN + 2);
        assert!(read_frame(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn payload_at_hard_cap_roundtrips() {
        let payload = vec![0u8; usize::try_from(MAX_PAYLOAD_LEN).unwrap()];
        let mut buf = Vec::new();
        write_frame(&mut buf, 1, 1, &payload).unwrap();
        let mut slice = buf.as_slice();
        let frame = read_frame(&mut slice).unwrap().unwrap();
        assert_eq!(frame.payload.len(), payload.len());
    }

    #[test]
    fn payload_over_hard_cap_rejected_on_write() {
        let payload = vec![0u8; usize::try_from(MAX_PAYLOAD_LEN).unwrap() + 1];
        let mut buf = Vec::new();
        assert!(matches!(
            write_frame(&mut buf, 1, 1, &payload),
            Err(IpcError::FrameTooLarge(_))
        ));
    }

    proptest::proptest! {
        /// AGENTS §7 property: the wire layer is a total injective codec —
        /// arbitrary (type, id, payload) triples survive a write+read cycle
        /// byte-identically, at every frame boundary.
        #[test]
        fn frame_roundtrip_total_arbitrary_triples(
            message_type in 0_u16..=u16::MAX,
            request_id in 0_u64..=u64::MAX,
            payload in proptest::collection::vec(proptest::num::u8::ANY, 0..=64),
        ) {
            let mut buf = Vec::new();
            write_frame(&mut buf, message_type, request_id, &payload)
                .expect("bounded payload must always encode; length math must not overflow");
            // One cursor over the written buffer: first frame consumes a
            // prefix, tail must be empty and stay empty.
            let mut rest: &[u8] = &buf;
            let frame = read_frame(&mut rest)
                .expect("valid frame must parse into typed error or Ok")
                .expect("non-empty buffer has a frame");
            prop_assert_eq!(frame.message_type, message_type);
            prop_assert_eq!(frame.request_id, request_id);
            prop_assert_eq!(frame.payload, payload);
            let consumed = read_frame(&mut rest)
                .expect("exact write leaves no partial tail, no error can occur");
            prop_assert!(consumed.is_none());
            prop_assert!(rest.is_empty());
        }
    }

    /// `Read` adapter that fails the first `failures` reads with `kind`.
    /// `fill_exact` promises to retry `Interrupted` and propagate anything
    /// else, and the only way to prove that is a reader that really returns
    /// those errors -- a `&[u8]` never does.
    struct InjectedRead<R> {
        inner: R,
        failures: usize,
        kind: io::ErrorKind,
    }

    impl<R: Read> Read for InjectedRead<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.failures > 0 {
                self.failures -= 1;
                return Err(io::Error::new(self.kind, "injected read failure"));
            }
            self.inner.read(buf)
        }
    }

    #[test]
    fn interrupted_reads_are_retried_and_the_frame_still_decodes() {
        let mut buf = Vec::new();
        write_frame(&mut buf, MSG_PING, 7, b"retry me").expect("encodes");
        let mut noisy = InjectedRead {
            inner: buf.as_slice(),
            failures: 3,
            kind: io::ErrorKind::Interrupted,
        };
        let frame = read_frame(&mut noisy)
            .expect("Interrupted is retryable, not fatal")
            .expect("the frame is still there");
        assert_eq!(frame.message_type, MSG_PING);
        assert_eq!(frame.request_id, 7);
        assert_eq!(frame.payload, b"retry me");
    }

    #[test]
    fn a_fatal_read_error_in_the_header_propagates_typed() {
        let mut fatal = InjectedRead {
            inner: io::empty(),
            failures: 1,
            kind: io::ErrorKind::PermissionDenied,
        };
        let error = read_frame(&mut fatal).expect_err("a fatal read error must surface");
        assert!(
            matches!(&error, IpcError::Io(inner)
                if inner.kind() == io::ErrorKind::PermissionDenied),
            "unexpected: {error:?}"
        );
    }

    #[test]
    fn a_header_promising_a_payload_and_sending_none_is_an_eof_error() {
        // Truncating exactly at HEADER_LEN is the one shape where the payload
        // fill reads zero bytes. CleanEof is NOT a clean close there: a header
        // was already consumed, so the peer broke a promise mid-frame.
        let mut buf = Vec::new();
        write_frame(&mut buf, MSG_STATUS, 3, b"abcd").expect("encodes");
        buf.truncate(HEADER_LEN);
        let error = read_frame(&mut buf.as_slice()).expect_err("a promised body must arrive");
        assert!(
            matches!(&error, IpcError::Io(inner)
                if inner.kind() == io::ErrorKind::UnexpectedEof),
            "unexpected: {error:?}"
        );
    }
}
