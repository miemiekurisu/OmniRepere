//! Fuzzes the strict config parse boundary (AGENTS §8 manifest/parser
//! boundary): arbitrary TOML-ish text must yield typed config values or a
//! structured `ConfigError` — never a panic, never silent unknown-field
//! acceptance.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(raw) = std::str::from_utf8(data) {
        // Err paths (bad type / unknown field / invalid range) are all
        // legal outcomes; a panic on hostile bytes is not.
        let _ = ps_config::Config::parse(raw);
    }
});
