//! Fuzzes the WAL record parse boundary (AGENTS §8): any byte prefix must
//! decode into Record / CutTail / Corrupt without panic; payloads are CRC
//! validated, so an oversized declared length must never translate into an
//! allocation greater than the observed buffer.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    match ps_engine_state::journal::decode_record(data) {
        ps_engine_state::journal::DecodeOutcome::Record(key, value) => {
            // CRC-validated record: key/value live inside the input.
            let total = key.len() + value.as_ref().map_or(0, |v| v.len());
            assert!(
                total <= data.len(),
                "record payload {total}B exceeds buffer {}B",
                data.len()
            );
        }
        ps_engine_state::journal::DecodeOutcome::CutTail => {}
        ps_engine_state::journal::DecodeOutcome::Corrupt(_) => {}
    }
});
