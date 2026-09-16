#![no_main]

use libfuzzer_sys::fuzz_target;
use ps_engine::pdf::extract_pdf_text;

fuzz_target!(|data: &[u8]| {
    // A corrupt, encrypted, truncated, or decompression-bomb-shaped PDF must
    // return a Result; it must never panic or allocate without bound.
    let _ = extract_pdf_text(data, 64 * 1024);
});