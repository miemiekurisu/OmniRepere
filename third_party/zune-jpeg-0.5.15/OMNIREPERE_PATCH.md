# zune-jpeg 0.5.15 — OmniRepere vendored patch

Vendored because upstream `zune-jpeg` **0.5.15** is the newest published release
(0.5.16 exists only as RCs), and it contains an infallible allocation on the
JPEG decode path that the project cannot bound from outside the crate:

```rust
// src/decoder.rs: reassemble_extended_xmp()
let mut result = Vec::with_capacity(total_size as usize);
```

`total_size` is read from the APP1 Extended-XMP segment header
(`src/headers.rs`), i.e. a *declared* 32-bit field. Every segment body was also
copied with `.to_vec()` before that. Both are infallible allocations.

## Change

`src/headers.rs` — the Extended-XMP branch now validates the segment header and
then skips the payload. It no longer copies segment bodies, no longer allocates
the GUID, and no longer pushes into `decoder.extended_xmp_segments`. With no
producer, `reassemble_extended_xmp()` returns immediately (guarded and
documented in `src/decoder.rs`) and never reaches the `with_capacity` above.

Standard (non-extended) XMP is left untouched: its copy is bounded by one APP1
segment (16-bit length field, ≤ 64 KiB).

## Why it is safe for this project

- `image 0.25` never surfaces `extended_xmp`; only `xmp_metadata()` reads the
  standard XMP payload, and no call site in the workspace calls it.
- Pixel decoding (headers, Huffman tables, MCU/DCT, progressive planes) is
  byte-for-byte upstream code.

## Scope

Zero behavioural change to decoded pixels. The only observable difference is
that `JpegDecoder::extended_xmp()` returns `None`, which nothing reads.

## Upgrade policy

Do not bump the patch target without re-auditing this diff against the next
upstream release and re-running the `ps-media` decode tests plus the E2E photo
scan.

License: upstream `MIT OR Apache-2.0 OR Zlib` (LICENSE-* files included
verbatim).
