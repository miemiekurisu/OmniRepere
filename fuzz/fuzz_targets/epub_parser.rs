#![no_main]

use libfuzzer_sys::fuzz_target;
use ps_engine::ebook::extract_epub;

fuzz_target!(|data: &[u8]| {
    // A corrupt archive, hostile manifest, XML bomb, or path-traversal EPUB
    // must return a Result rather than panicking or inflating without bound.
    let _ = extract_epub(data, 64 * 1024);
});