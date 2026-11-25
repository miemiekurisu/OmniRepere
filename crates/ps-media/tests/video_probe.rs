//! Real-container and crafted-JSON coverage for the ffprobe lane.
//!
//! Fixtures are real files produced by the real `ffprobe`/`ffmpeg` binaries
//! under `_tmp` (AGENTS.md section 11 / section 18); the parser branches use
//! real crafted JSON payloads, including malformed and truncated input
//! (AGENTS.md section 23).

mod common;

use common::{TempDir, ffmpeg, ffmpeg_mux, ffprobe};
use ps_media::video::{FfprobeBackend, MediaBackend, MediaError, is_video_ext, parse_probe_json};
use std::path::{Path, PathBuf};

#[test]
fn media_error_display_names_every_variant() {
    let cases = [
        (MediaError::BackendMissing, "no ffprobe backend on PATH"),
        (MediaError::Unreadable, "media unreadable to backend"),
        (MediaError::BadOutput, "backend returned unparsable output"),
        (MediaError::Oversize, "backend output exceeded cap"),
        (MediaError::Spawn, "backend spawn failed"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), format!("media backend: {text}"));
        // The `Error` impl must round-trip through the same message.
        let boxed: Box<dyn std::error::Error> = Box::new(error);
        assert_eq!(boxed.to_string(), format!("media backend: {text}"));
    }
}

#[test]
fn is_video_ext_accepts_the_routed_containers_only() {
    for ext in [
        "mp4", "m4v", "mkv", "mov", "avi", "webm", "flv", "wmv", "mpg", "mpeg", "ts", "m2ts",
    ] {
        assert!(is_video_ext(ext), "{ext} must route to the media backend");
    }
    for ext in [
        "", "MP4", "m4a", "mkv ", "mkvv", "txt", "MP4 ", "m2tss", "ts2",
    ] {
        assert!(
            !is_video_ext(ext),
            "{ext:?} must not route to the media backend"
        );
    }
}

#[test]
fn probe_json_reads_format_section_variants() {
    // duration as a numeric string plus a string bit_rate: the normal shape.
    let probe =
        parse_probe_json(r#"{"format":{"duration":"12.5","bit_rate":"2048000"},"streams":[]}"#)
            .expect("well formed probe json");
    assert_eq!(probe.duration_ms, Some(12_500));
    assert_eq!(probe.bitrate_bps, Some(2_048_000));

    // Rounding boundary: sub-millisecond durations still clamp to >= 0.
    let probe = parse_probe_json(r#"{"format":{"duration":"0.0004"}}"#).expect("duration json");
    assert_eq!(probe.duration_ms, Some(0));
    let probe = parse_probe_json(r#"{"format":{"duration":"-3"}}"#).expect("negative json");
    assert_eq!(
        probe.duration_ms,
        Some(0),
        "negative durations clamp to zero"
    );

    // duration as a JSON number is *not* a string: fall back to None.
    let probe = parse_probe_json(r#"{"format":{"duration":12.5}}"#).expect("number json");
    assert_eq!(probe.duration_ms, None);

    // Unparsable duration string, unparsable and numeric bit_rate.
    let probe = parse_probe_json(r#"{"format":{"duration":"n/a","bit_rate":"not-a-number"}}"#)
        .expect("junk format json");
    assert_eq!(probe.duration_ms, None);
    assert_eq!(probe.bitrate_bps, None);
    let probe = parse_probe_json(r#"{"format":{"bit_rate":99}}"#).expect("numeric bit_rate json");
    assert_eq!(probe.bitrate_bps, None);

    // A root without `format` skips the whole section.
    let probe = parse_probe_json(r#"{"streams":[]}"#).expect("no format json");
    assert_eq!(probe, Default::default());
}

#[test]
fn probe_json_picks_the_default_video_stream() {
    let json = r#"{
      "format": {"duration": "4"},
      "streams": [
        {"codec_type":"video","codec_name":"hevc","width":1920,"height":1080,
         "nb_frames":"120","disposition":{"default":0}},
        {"codec_type":"video","codec_name":"h264","width":640,"height":480,
         "nb_frames":"60","disposition":{"default":1},
         "tags":{"rotate":"90"}},
        {"codec_type":"video","codec_name":"av1","width":320,"height":240,
         "disposition":{"default":0}}
      ]
    }"#;
    let probe = parse_probe_json(json).expect("multi video json");
    assert_eq!(probe.video_streams, 3, "every video stream is counted");
    assert_eq!(probe.video_codec.as_deref(), Some("h264"), "default wins");
    assert_eq!((probe.width, probe.height), (640, 480));
    assert_eq!(probe.nb_frames, Some(60));
    assert_eq!(probe.rotation_deg, 90);
}

#[test]
fn probe_json_takes_the_first_video_when_none_is_default() {
    // No `disposition` at all: `unwrap_or(0)` == 0, but the codec slot is
    // still empty, so the very first video stream is adopted.
    let probe = parse_probe_json(
        r#"{"streams":[{"codec_type":"video","codec_name":"mpeg4","width":8,"height":8}]}"#,
    )
    .expect("first video json");
    assert_eq!(probe.video_codec.as_deref(), Some("mpeg4"));
    assert_eq!((probe.width, probe.height), (8, 8));
    assert_eq!(probe.nb_frames, None);
    assert_eq!(probe.rotation_deg, 0);
}

#[test]
fn probe_json_tolerates_missing_and_mis_typed_video_fields() {
    let probe = parse_probe_json(
        r#"{"streams":[
             {"codec_type":"video","width":"wide","height":null,
              "nb_frames":"lots","disposition":{"default":"yes"},
              "tags":{"rotate":"forty"}},
             {"codec_type":"video"}
           ]}"#,
    )
    .expect("mis-typed video json");
    assert_eq!(probe.video_streams, 2);
    assert_eq!(probe.video_codec, None, "absent codec_name stays None");
    assert_eq!(
        (probe.width, probe.height),
        (0, 0),
        "non-numeric axes default to 0"
    );
    assert_eq!(probe.nb_frames, None, "non-numeric nb_frames is dropped");
    assert_eq!(probe.rotation_deg, 0);
}

#[test]
fn probe_json_wraps_rotation_past_a_full_turn() {
    let probe = parse_probe_json(
        r#"{"streams":[{"codec_type":"video","disposition":{"default":1},
                        "tags":{"rotate":"450"}}]}"#,
    )
    .expect("rotation json");
    assert_eq!(probe.rotation_deg, 90, "450 degrees is a quarter turn");
}

#[test]
fn probe_json_keeps_the_widest_audio_sample_rate() {
    let json = r#"{"streams":[
        {"codec_type":"audio","sample_rate":"8000"},
        {"codec_type":"audio","sample_rate":"48000"},
        {"codec_type":"audio","sample_rate":"22050"},
        {"codec_type":"audio"},
        {"codec_type":"audio","sample_rate":"n/a"}
    ]}"#;
    let probe = parse_probe_json(json).expect("audio json");
    assert_eq!(probe.audio_streams, 5);
    assert_eq!(probe.audio_sample_rate, 48_000, "the highest rate wins");
}

#[test]
fn probe_json_collects_only_usable_subtitle_languages() {
    let json = r#"{"streams":[
        {"codec_type":"subtitle","tags":{"language":"eng"}},
        {"codec_type":"subtitle","tags":{"language":""}},
        {"codec_type":"subtitle"},
        {"codec_type":"subtitle","tags":{"TITLE":42,"language":"jpn"}},
        {"codec_type":"subtitle","tags":{"Language":"CHS"}},
        {"codec_type":"attachment"},
        {"codec_type":null},
        42,
        "not a stream"
    ]}"#;
    let probe = parse_probe_json(json).expect("subtitle json");
    assert_eq!(
        probe.subtitle_langs,
        vec!["eng".to_string(), "jpn".to_string(), "CHS".to_string()],
        "tag *keys* are case-folded, tag values are preserved verbatim; \
         empty and absent languages are skipped"
    );
}

#[test]
fn probe_json_rejects_malformed_truncated_and_empty_input() {
    for bad in [
        "",
        "   ",
        "not json at all",
        "{\"format\":",
        "{\"format\":{\"duration\":\"1\"}",
        "{\"streams\":[{\"codec_type\":\"video\"",
        "{\"format\":{\"duration\":\"1\"},\"streams\":[}",
    ] {
        assert_eq!(
            parse_probe_json(bad),
            Err(MediaError::BadOutput),
            "input {bad:?} must be rejected as unparsable"
        );
    }
}

#[test]
fn probe_json_accepts_json_that_is_not_an_object() {
    // Valid JSON, wrong shape: every lookup falls back, so this is a
    // well-formed probe with all-default facts rather than an error.
    for text in ["[]", "null", "\"video\"", "123", "{}"] {
        let probe = parse_probe_json(text).unwrap_or_else(|e| panic!("{text:?} -> {e}"));
        assert_eq!(probe, Default::default(), "{text:?} must yield defaults");
    }
    // `streams` present but not an array is the same graceful degradation.
    let probe = parse_probe_json(r#"{"streams":{"0":{"codec_type":"video"}}}"#).expect("map json");
    assert_eq!(probe.video_streams, 0);
}

fn backend_for(path: &Path) -> FfprobeBackend {
    let backend = FfprobeBackend::new(path.to_path_buf());
    assert_eq!(
        backend.binary(),
        path,
        "the binary accessor echoes the path"
    );
    backend
}

#[test]
fn ffprobe_backend_probes_a_real_video_container() {
    let dir = TempDir::new_named("video-probe-real");
    let binary = ffprobe();
    let probe_bin = ffmpeg();
    let sidecar = dir.file("en.srt");
    std::fs::write(
        &sidecar,
        "1\n00:00:00,000 --> 00:00:01,000\nhello\n\n2\n00:00:01,000 --> 00:00:02,000\nworld\n",
    )
    .expect("write sidecar srt");
    let video = ffmpeg_mux(
        &probe_bin,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=2:size=128x96:rate=5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-f",
            "srt",
            "-i",
            sidecar.to_str().expect("ascii sidecar path"),
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:s",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-c:s",
            "mov_text",
            "-metadata:s:s:0",
            "language=eng",
        ],
        &dir.file("clip.mp4"),
    );

    let probe = backend_for(&binary)
        .probe(&video)
        .expect("ffprobe reads a real mp4");
    assert_eq!(probe.video_streams, 1);
    assert_eq!(probe.audio_streams, 1);
    assert_eq!(probe.video_codec.as_deref(), Some("h264"));
    assert_eq!((probe.width, probe.height), (128, 96));
    let duration = probe.duration_ms.expect("container duration");
    assert!((1_500..=2_600).contains(&duration), "duration {duration}ms");
    assert!(probe.bitrate_bps.unwrap_or(0) > 0, "container bitrate");
    assert_eq!(probe.audio_sample_rate, 44_100);
    assert_eq!(probe.subtitle_langs, vec!["eng".to_string()]);

    // The same facts through the trait object must be identical.
    let boxed: &dyn MediaBackend = &backend_for(&binary);
    assert_eq!(boxed.probe(&video).expect("trait probe"), probe);
}

#[test]
fn ffprobe_backend_reports_unreadable_spawn_and_missing() {
    let dir = TempDir::new_named("video-probe-fail");
    let binary = ffprobe();
    let backend = backend_for(&binary);

    // Real file, not a media container.
    let junk = dir.file("junk.mp4");
    std::fs::write(&junk, vec![0u8; 4096]).expect("write junk");
    assert_eq!(backend.probe(&junk), Err(MediaError::Unreadable));

    // Empty file.
    let empty = dir.file("empty.mp4");
    std::fs::write(&empty, b"").expect("write empty");
    assert_eq!(backend.probe(&empty), Err(MediaError::Unreadable));

    // Path that does not exist at all.
    let missing = dir.file("never-written.mp4");
    assert_eq!(backend.probe(&missing), Err(MediaError::Unreadable));

    // A binary that cannot be spawned is a distinct failure class.
    let ghost = backend_for(Path::new("definitely-not-an-executable-9dd4a0f2"));
    assert_eq!(ghost.probe(&junk), Err(MediaError::Spawn));
}

#[test]
fn ffprobe_backend_refuses_output_beyond_the_probe_cap() {
    // AGENTS.md section 25: below / at / above the 4 MiB stdout bound. This
    // builds a container whose probe JSON really is larger than the cap.
    let dir = TempDir::new_named("video-probe-oversize");
    let ffmpeg_bin = ffmpeg();

    let mut meta = String::from("[METADATA]\n");
    for index in 0..48 {
        meta.push_str(&format!("tag{index}={}\n", "A".repeat(131_072)));
    }
    meta.push_str("[/METADATA]\n");
    let meta_path = dir.file("flood.txt");
    std::fs::write(&meta_path, &meta).expect("write ffmetadata file");
    assert!(meta_path.is_file());

    let meta_arg = meta_path.to_str().expect("ascii scratch path").to_owned();
    let bloated = ffmpeg_mux(
        &ffmpeg_bin,
        &[
            "-f",
            "ffmetadata",
            "-i",
            &meta_arg,
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=5",
            "-map",
            "1:v",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &dir.file("bloated.mkv"),
    );
    let probe_json_bytes = std::process::Command::new(ffprobe())
        .args([
            "-v",
            "quiet",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(&bloated)
        .output()
        .expect("run ffprobe")
        .stdout;
    assert!(
        probe_json_bytes.len() > 4 * 1024 * 1024,
        "fixture must exceed the 4 MiB probe cap, got {}",
        probe_json_bytes.len()
    );
    assert_eq!(
        backend_for(&ffprobe()).probe(&bloated),
        Err(MediaError::Oversize)
    );

    // Just under the cap the same metadata path still parses.
    let mut small_meta = String::from("[METADATA]\n");
    small_meta.push_str(&format!("tag={}\n", "B".repeat(64 * 1024)));
    small_meta.push_str("[/METADATA]\n");
    let small_path = dir.file("small.txt");
    std::fs::write(&small_path, &small_meta).expect("write small ffmetadata");
    let small_arg = small_path.to_str().expect("ascii scratch path").to_owned();
    let slim = ffmpeg_mux(
        &ffmpeg_bin,
        &[
            "-f",
            "ffmetadata",
            "-i",
            &small_arg,
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=1:size=64x64:rate=5",
            "-map",
            "1:v",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &dir.file("slim.mkv"),
    );
    let probe = backend_for(&ffprobe())
        .probe(&slim)
        .expect("sub-cap probe still succeeds");
    assert_eq!(probe.video_streams, 1);
}

#[test]
fn discover_returns_the_ffprobe_on_path() {
    let backend = FfprobeBackend::discover().expect("ffprobe is on PATH in this environment");
    assert!(
        backend.binary().file_name().is_some_and(|name| {
            let name = name.to_string_lossy().to_lowercase();
            name == "ffprobe" || name == "ffprobe.exe"
        }),
        "discovered {} looks like ffprobe",
        backend.binary().display()
    );
    assert_ne!(backend.binary(), &PathBuf::new());
}
