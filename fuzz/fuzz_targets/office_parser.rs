#![no_main]

use libfuzzer_sys::fuzz_target;
use ps_engine::office::{extract_office, extract_office_sections};

fuzz_target!(|data: &[u8]| {
    // Corrupt, truncated, zip64, or deflate-bomb-shaped OOXML containers must
    // return a Result from every lane; they must never panic. The sheet lane
    // additionally bounds manifest, worksheet and shared-string work.
    for ext in ["xlsx", "docx", "pptx"] {
        let _ = extract_office(data, ext, 64 * 1024);
        let _ = extract_office_sections(data, ext, 64 * 1024);
    }
});
