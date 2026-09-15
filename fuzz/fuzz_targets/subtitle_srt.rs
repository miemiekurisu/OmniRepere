//! Fuzzes the subtitle byte boundary (AGENTS §8 media metadata boundary):
//! arbitrary bytes (mixed encodings, truncation, huge indices) must parse
//! into bounded segments with no panic.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let lines = ps_media::subtitle::parse_srt(data);
    // Parser contract: each line is (a slice of) the input; lines are
    // non-overlapping substrings, so both count and total text bytes are
    // linearly bounded by the input itself.
    assert!(
        lines.len() <= data.len() + 1,
        "synthesized {} lines from {} bytes",
        lines.len(),
        data.len()
    );
    let out_bytes: usize = lines.iter().map(|l| l.len()).sum();
    // UTF-8 lossy decoding can legitimately expand the input: each invalid
    // byte becomes U+FFFD (3 bytes), so the correct bound is 3x input.
    assert!(
        out_bytes <= 3 * (data.len() + 1),
        "parsed text {out_bytes}B exceeds 3x-lossy bound for input {}B",
        data.len()
    );
});
