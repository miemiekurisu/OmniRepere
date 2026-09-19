#![no_main]

//! Fuzz the NTFS USN_RECORD_V2 parser (doc §12.1 binary boundary).
//! Corpus: arbitrary bytes fed as one MFT page record slice.

use libfuzzer_sys::fuzz_target;
use ps_fs::{parse_usn_record, UsnRecord};

fuzz_target!(|data: &[u8]| {
    if let Some(record) = parse_usn_record(data) {
        // Parsed records must satisfy the invariants the scanner relies on:
        // non-empty UTF-16 name and the declared record length having been
        // honored by construction.
        assert!(!record.name.is_empty());
        let _ = record.is_visible_file(); // must not panic on any attributes
        let _ = UsnRecord::FILE_ATTRIBUTE_DIRECTORY; // keep consts referenced
    }
});
