//! Fuzzes the durable heavy-pending state boundary (AGENTS §8): malformed
//! EngineState keys/values must reject cleanly or decode without panicking.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = ps_engine::state::heavy_pending_parse_key(data);
    let _ = ps_engine::state::heavy_pending_decode_path(data);
    if data.len() <= 64 {
        let _ = ps_engine::state::heavy_pending_parse_key(
            &[b"h".as_slice(), data].concat(),
        );
    }
});
