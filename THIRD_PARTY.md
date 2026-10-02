# THIRD_PARTY.md

Workspace in-code third-party dependency inventory.

- Generated with `cargo-deny v0.20.2` via `cargo deny list --format json`
  over the full workspace dependency graph.
- Gates: `deny.toml` (licenses/bans/sources/advisories);
  `cargo deny --offline check` all-green on 2026-09-15.
- Runtime models (code/weights/redistribution) live separately in
  `MODEL_BOM.json`.
- Vendored code under `third_party/` keeps its upstream license
  (currently vendored Tantivy 0.26.1, MIT, unmodified).
- **Stale as of 2026-10-01:** this inventory predates the ps-gui CPU renderer migration
  (`apps/ps-gui/FRAMEWORK_NOTES.md` #20). Dropping `eframe` removed its GPU stack from the
  graph (`wgpu`, `ash`, `glow`, `accesskit*` and the GPU-side `winit` features), so the
  rows below over-report and no longer match `Cargo.lock`. Regenerate with
  `cargo deny list --format json` at the next license review. `raw-window-handle` and
  `softbuffer` (both already listed above, Zlib) are now direct ps-gui dependencies.

| License | Crates |
|---|---|
| 0BSD (4) | adler2 2.0.1 registry, doctest-file 1.1.1 registry, interprocess 2.4.4 registry, recvmsg 1.0.0 registry |
| Apache-2.0 (456) | ab_glyph 0.2.32 registry, ab_glyph_rasterizer 0.1.10 registry, accesskit 0.24.1 registry, accesskit_atspi_common 0.18.1 registry, accesskit_consumer 0.35.0 registry, accesskit_consumer 0.36.0 registry, accesskit_consumer 0.38.0 registry, accesskit_macos 0.26.3 registry, accesskit_unix 0.21.1 registry, accesskit_windows 0.32.1 registry, accesskit_winit 0.32.2 registry, adler2 2.0.1 registry, ahash 0.8.12 registry, allocator-api2 0.2.21 registry, android-activity 0.6.1 registry, android_system_properties 0.1.6 registry, anndists 0.1.5 registry, anstream 1.0.0 registry, anstyle 1.0.14 registry, anstyle-parse 1.0.0 registry, anstyle-query 1.1.5 registry, anstyle-wincon 3.0.11 registry, anyhow 1.0.104 registry, arboard 3.6.1 registry, arc-swap 1.9.2 registry, arrayvec 0.7.8 registry, as-raw-xcb-connection 1.0.1 registry, ash 0.38.0, async-broadcast 0.7.2 registry, async-channel 2.5.0 registry, async-executor 1.14.0 registry, async-io 2.6.0 registry, async-lock 3.4.2 registry, async-process 2.5.0 registry, async-recursion 1.1.1 registry, async-signal 0.2.14 registry, async-task 4.7.1 registry, async-trait 0.1.92 registry, atomic-waker 1.1.2 registry, atspi 0.29.0 registry ... |
| Apache-2.0 WITH LLVM-exception (9) | blake3 1.8.7 registry, linux-raw-sys 0.12.1 registry, linux-raw-sys 0.4.15 registry, rustix 0.38.44 registry, rustix 1.1.4 registry, target-lexicon 0.12.16 registry, wasi 0.11.1, wasip2 1.0.4, wit-bindgen 0.57.1 registry |
| BSD-2-Clause (4) | arrayref 0.3.9 registry, mach2 0.4.3 registry, zerocopy 0.8.56 registry, zerocopy-derive 0.8.56 registry |
| BSD-3-Clause (11) | encoding_rs 0.8.41 registry, moxcms 0.8.1 registry, num_enum 0.7.6 registry, num_enum_derive 0.7.6 registry, pxfm 0.1.30 registry, rust-stemmers 1.2.0 registry, subtle 2.6.1 registry, tiny-skia 0.11.4 registry, tiny-skia-path 0.11.4 registry, zstd-safe 7.3.0 registry, zstd-sys 2.1.0 |
| BSL-1.0 (3) | clipboard-win 5.4.1 registry, error-code 3.4.0 registry, ryu 1.0.23 registry |
| CC0-1.0 (3) | blake3 1.8.7 registry, constant_time_eq 0.4.2 registry, notify 8.2.0 registry |
| CDLA-Permissive-2.0 (1) | webpki-roots 1.0.9 registry |
| GPL-2.0-only (1) | self_cell 1.3.0 registry |
| GPL-3.0-or-later (24) | ps-asr 0.1.0 path, ps-bench 0.1.0 path, ps-business 0.1.0 path, ps-cli 0.1.0 path, ps-concepts 0.1.0 path, ps-config 0.1.0 path, ps-daemon 0.1.0 path, ps-domain 0.1.0 path, ps-engine 0.1.0 path, ps-engine-state 0.1.0 path, ps-exec 0.1.0 path, ps-fs 0.1.0 path, ps-gui 0.1.0 path, ps-indexd 0.1.0 path, ps-ipc 0.1.0 path, ps-media 0.1.0 path, ps-model 0.1.0 path, ps-ocr-bench 0.1.0 path, ps-queryd 0.1.0 path, ps-search 0.1.0 path, ps-uat 0.1.0 path, ps-vectors 0.1.0 path, ps-vectors-bench 0.1.0 path, xtask 0.1.0 path |
| ISC (9) | hmac-sha256 1.1.14 registry, inotify 0.11.5 registry, inotify-sys 0.1.8 registry, libloading 0.7.4 registry, libloading 0.8.9 registry, ring 0.17.14 registry, rustls 0.23.45 registry, rustls-webpki 0.103.15 registry, untrusted 0.9.0 registry |
| LGPL-2.1-or-later (2) | r-efi 5.3.0 registry, r-efi 6.0.0 registry |
| MIT (593) | accesskit 0.24.1 registry, accesskit_atspi_common 0.18.1 registry, accesskit_consumer 0.35.0 registry, accesskit_consumer 0.36.0 registry, accesskit_consumer 0.38.0 registry, accesskit_macos 0.26.3 registry, accesskit_unix 0.21.1 registry, accesskit_windows 0.32.1 registry, adler2 2.0.1 registry, ahash 0.8.12 registry, aho-corasick 1.1.5 registry, allocator-api2 0.2.21 registry, android-activity 0.6.1 registry, android-properties 0.2.2 registry, android_system_properties 0.1.6 registry, anndists 0.1.5 registry, anstream 1.0.0 registry, anstyle 1.0.14 registry, anstyle-parse 1.0.0 registry, anstyle-query 1.1.5 registry, anstyle-wincon 3.0.11 registry, anyhow 1.0.104 registry, arboard 3.6.1 registry, arc-swap 1.9.2 registry, arrayvec 0.7.8 registry, as-raw-xcb-connection 1.0.1 registry, ash 0.38.0, async-broadcast 0.7.2 registry, async-channel 2.5.0 registry, async-executor 1.14.0 registry, async-io 2.6.0 registry, async-lock 3.4.2 registry, async-process 2.5.0 registry, async-recursion 1.1.1 registry, async-signal 0.2.14 registry, async-task 4.7.1 registry, async-trait 0.1.92 registry, atk 0.18.2 registry, atk-sys 0.18.2 registry, atomic-waker 1.1.2 registry ... |
| MIT-0 (1) | constant_time_eq 0.4.2 registry |
| MPL-2.0 (18) | htmlescape 0.3.1 registry, option-ext 0.2.0 registry, symphonia 0.6.1 registry, symphonia-bundle-flac 0.6.1 registry, symphonia-bundle-mp3 0.6.1 registry, symphonia-codec-aac 0.6.1 registry, symphonia-codec-adpcm 0.6.1 registry, symphonia-codec-alac 0.6.1 registry, symphonia-codec-pcm 0.6.1 registry, symphonia-codec-vorbis 0.6.1 registry, symphonia-common 0.6.1 registry, symphonia-core 0.6.1 registry, symphonia-format-caf 0.6.1 registry, symphonia-format-isomp4 0.6.1 registry, symphonia-format-mkv 0.6.1 registry, symphonia-format-ogg 0.6.1 registry, symphonia-format-riff 0.6.1 registry, symphonia-metadata 0.6.1 registry |
| OFL-1.1 (1) | epaint_default_fonts 0.36.1 registry |
| Ubuntu-font-1.0 (1) | epaint_default_fonts 0.36.1 registry |
| Unicode-3.0 (19) | icu_collections 2.3.0 registry, icu_locale_core 2.3.0 registry, icu_normalizer 2.3.0 registry, icu_normalizer_data 2.3.0 registry, icu_properties 2.3.0 registry, icu_properties_data 2.3.0 registry, icu_provider 2.3.1 registry, litemap 0.8.3 registry, potential_utf 0.1.6 registry, tinystr 0.8.4 registry, unicode-ident 1.0.24 registry, writeable 0.6.4 registry, yoke 0.8.3 registry, yoke-derive 0.8.2 registry, zerofrom 0.1.8 registry, zerofrom-derive 0.1.7 registry, zerotrie 0.2.5 registry, zerovec 0.11.8 registry, zerovec-derive 0.11.6 registry |
| Unlicense (11) | aho-corasick 1.1.5 registry, byteorder 1.5.0 registry, byteorder-lite 0.1.0 registry, jiff 0.2.35 registry, jiff-core 0.1.0 registry, memchr 2.8.3 registry, same-file 1.0.6 registry, tantivy-fst 0.5.0 registry, utf8-ranges 1.0.5 registry, walkdir 2.5.0 registry, winapi-util 0.1.11 registry |
| Zlib (21) | bytemuck 1.25.2 registry, bytemuck_derive 1.12.0 registry, cursor-icon 1.2.0 registry, foldhash 0.1.5 registry, foldhash 0.2.0 registry, glow 0.17.0 registry, macro_rules_attribute 0.2.3 registry, macro_rules_attribute-proc_macro 0.2.3 registry, miniz_oxide 0.8.9 registry, miniz_oxide 0.9.1 registry, objc2-app-kit 0.3.2 registry, objc2-core-foundation 0.3.2 registry, objc2-core-graphics 0.3.2 registry, objc2-metal 0.3.2 registry, objc2-quartz-core 0.3.2 registry, objc2-ui-kit 0.3.2 registry, raw-window-handle 0.6.2 registry, slotmap 1.1.1 registry, xkeysym 0.2.1 registry, zune-core 0.5.3 registry, zune-jpeg 0.5.15 registry |
| zlib-acknowledgement (1) | fastdivide 0.4.2 registry |

Total crates in graph: 1193.
