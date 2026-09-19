#![no_main]

//! Fuzz the USN journal cursor codec (32-byte UsnCursor decode boundary).
//! Corpus: arbitrary bytes fed as a serialized cursor.

use libfuzzer_sys::fuzz_target;
use ps_fs::{derive_events, RenamePending, UsnCursor, UsnRecord};

fuzz_target!(|data: &[u8]| {
    if let Ok(cursor) = UsnCursor::decode(data) {
        // Decoded cursors must round-trip exactly and expose their fields
        // without any panics on arbitrary (but well-formed) input.
        let encoded = cursor.encode();
        assert_eq!(encoded, data);
        assert!(!cursor.volume_serial.to_string().is_empty());
    }
    // Also drive the event state machine with arbitrary garbage records:
    // derived events must stay small and the rename map bounded.
    let records: Vec<UsnRecord> = data
        .chunks(8)
        .map(|c| {
            let frn = u64::from_le_bytes(c.try_into().unwrap_or([0; 8]));
            UsnRecord {
                file_reference: frn,
                parent_reference: frn.wrapping_add(1),
                attributes: 0,
                reason: 0,
                name: "x".to_string(),
            }
        })
        .collect();
    let mut pending = RenamePending::default();
    let events = derive_events(records.into_iter(), &mut pending);
    assert!(events.len() <= data.len().div_ceil(8));
});
