//! Keyframe-lane integration tests (AGENTS.md sections 11, 18, 23, 25, 7).
//!
//! Every fixture is a real file on disk produced by the real ffmpeg binary,
//! every bound is tripped with real bytes rather than a mock.

mod common;

use common::{
    Rng, TempDir, fail_with_seed, ffmpeg, synth_jpeg_noise, synth_noisy_video, synth_ppm, tmp_dir,
};
use ps_media::frames::{
    FRAME_JPEG_MAX_BYTES, FRAMES_OUTPUT_CAP, FRAMES_WALL, FfmpegFrames, FrameError, FrameJpeg,
    VIDEO_FRAMES_MAX, decode_rgb_frame, split_jpeg,
};
use std::path::PathBuf;
use std::time::Duration;

fn backend(dir: &TempDir) -> FfmpegFrames {
    let _ = dir;
    FfmpegFrames::new(ffmpeg())
}

// ---------------------------------------------------------------- metadata

#[test]
fn frame_error_display_covers_every_variant() {
    let cases = [
        (FrameError::Missing, "no ffmpeg binary available"),
        (
            FrameError::Unreadable,
            "video unreadable by frame extractor",
        ),
        (FrameError::Oversize, "frame stream exceeded bounded caps"),
        (
            FrameError::ResourceLimit {
                need: 4096,
                available: 1,
            },
            "frame decode deferred by commit budget",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
        let boxed: Box<dyn std::error::Error> = Box::new(error);
        assert_eq!(boxed.to_string(), expected);
    }
    assert!(format!("{:?}", FrameError::Oversize).contains("Oversize"));
    assert_eq!(
        FrameError::ResourceLimit {
            need: 7,
            available: 3
        },
        FrameError::ResourceLimit {
            need: 7,
            available: 3
        }
    );
    assert_ne!(FrameError::Missing, FrameError::Unreadable);
}

#[test]
fn frame_jpeg_struct_is_clonable_and_indexed_by_producers() {
    let frame = FrameJpeg {
        index: 3,
        jpeg: vec![0xFF, 0xD8],
    };
    let clone = frame.clone();
    assert_eq!(frame, clone);
    assert_eq!(clone.index, 3);
    // Bounds are part of the public contract the lane relies upon.
    assert_eq!(VIDEO_FRAMES_MAX, 8);
    assert_eq!(FRAME_JPEG_MAX_BYTES, 512 * 1024);
    assert_eq!(FRAMES_OUTPUT_CAP, 4 * 1024 * 1024);
    assert_eq!(FRAMES_WALL, Duration::from_secs(20));
}

#[test]
fn new_binary_and_with_wall_are_explicit_and_bounded() {
    let explicit = PathBuf::from("definitely-not-ffmpeg");
    let lane = FfmpegFrames::new(explicit.clone());
    assert_eq!(lane.binary(), explicit);
    assert_eq!(lane.clone().binary(), explicit);
    let tight = lane.with_wall(Duration::from_millis(1));
    assert_eq!(tight.binary(), explicit);
    let real = FfmpegFrames::discover().expect("ffmpeg must be discoverable on PATH");
    assert!(real.binary().is_file());
}

// ------------------------------------------------------------ jpeg splitter

fn frame_with_body(body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF];
    out.extend_from_slice(body);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

#[test]
fn split_jpeg_empty_and_tiny_buffers_return_none() {
    let mut empty: Vec<u8> = Vec::new();
    assert_eq!(split_jpeg(&mut empty), None);
    assert!(empty.is_empty());

    for bytes in [[0xFF_u8, 0x00], [0xFF, 0xD8], [0xFF, 0xD9], [0xD8, 0xFF]] {
        let mut buf = bytes.to_vec();
        assert_eq!(split_jpeg(&mut buf), None, "input {bytes:?}",);
        assert_eq!(buf, bytes.to_vec(), "buffer must be untouched");
    }
}

#[test]
fn split_jpeg_drops_junk_before_the_start_of_image_marker() {
    let junk = [0x00_u8, 0x12, 0x34, 0xFF, 0x00];
    let frame = frame_with_body(&[0xE0, 0x00, 0x10]);
    let mut buf = junk.to_vec();
    buf.extend_from_slice(&frame);
    let got = split_jpeg(&mut buf).expect("frame after junk prefix");
    assert_eq!(got, frame);
    assert!(buf.is_empty(), "consumed bytes must be drained: {buf:?}");
}

#[test]
fn split_jpeg_waits_for_end_of_image_and_resumes_after_more_bytes() {
    let frame = frame_with_body(&[0xE0, 0x00, 0x10, 0x01, 0x02]);
    let mut buf = Vec::new();
    for (consumed, byte) in frame.iter().enumerate() {
        buf.push(*byte);
        let got = split_jpeg(&mut buf);
        if consumed + 1 == frame.len() {
            assert_eq!(got, Some(frame.clone()));
            assert!(buf.is_empty());
        } else {
            assert_eq!(got, None, "must wait for EOI at {consumed}");
            assert_eq!(buf, frame[..=consumed]);
        }
    }
}

#[test]
fn split_jpeg_ignores_a_stray_end_of_image_before_the_first_frame() {
    let frame = frame_with_body(&[0xDB, 0x00, 0x43]);
    let mut buf = vec![0xFF, 0xD9, 0x00, 0xFF, 0x00];
    buf.extend_from_slice(&frame);
    assert_eq!(split_jpeg(&mut buf), Some(frame));
    assert!(buf.is_empty());
}

#[test]
fn split_jpeg_returns_consecutive_frames_then_none() {
    let first = frame_with_body(&[0xE0, 0x01]);
    let second = frame_with_body(&[0xDB, 0x02]);
    let mut buf = Vec::new();
    buf.extend_from_slice(&first);
    buf.extend_from_slice(&[0xAA, 0xBB]);
    buf.extend_from_slice(&second);
    assert_eq!(split_jpeg(&mut buf), Some(first));
    assert_eq!(split_jpeg(&mut buf), Some(second));
    assert_eq!(split_jpeg(&mut buf), None);
    assert!(buf.is_empty());
}

#[test]
fn split_jpeg_truncated_tail_frame_is_left_in_the_buffer() {
    let first = frame_with_body(&[0xE0]);
    let mut buf = first.clone();
    buf.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1, 0x7F]);
    assert_eq!(split_jpeg(&mut buf), Some(first));
    assert_eq!(buf, vec![0xFF, 0xD8, 0xFF, 0xE1, 0x7F]);
    assert_eq!(split_jpeg(&mut buf), None);
    assert_eq!(buf, vec![0xFF, 0xD8, 0xFF, 0xE1, 0x7F]);
}

/// Junk that cannot accidentally contain a JPEG marker pair.
fn safe_junk(rng: &mut Rng, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            loop {
                let byte = rng.byte();
                if byte < 0xD8 {
                    break byte;
                }
            }
        })
        .collect()
}

fn assert_frame_invariants(frame: &[u8], seed: u64, case: &str) {
    if frame.len() < 5
        || frame[..3] != [0xFF, 0xD8, 0xFF]
        || frame[frame.len() - 2..] != [0xFF, 0xD9]
    {
        fail_with_seed(seed, case, &format!("malformed frame {frame:?}"));
    }
}

#[test]
fn split_jpeg_property_frames_are_extracted_in_order_over_random_streams() {
    for seed in 0_u64..48 {
        let mut rng = Rng::new(seed | 1);
        let count = rng.below(5);
        let head_len = rng.below(24);
        let mut stream = safe_junk(&mut rng, head_len);
        if rng.below(4) == 0 {
            // A stray EOI ahead of the first SOI must be discarded, not used.
            stream.splice(0..0, [0xFF, 0xD9]);
        }
        let mut expected = Vec::with_capacity(count);
        for _ in 0..count {
            let gap = rng.below(16);
            stream.extend_from_slice(&safe_junk(&mut rng, gap));
            let body = rng.below(64);
            let frame = frame_with_body(&safe_junk(&mut rng, body));
            expected.push(frame.clone());
            stream.extend_from_slice(&frame);
        }
        let tail_len = rng.below(24);
        let trailing = safe_junk(&mut rng, tail_len);
        stream.extend_from_slice(&trailing);

        let mut buf = stream.clone();
        let mut got = Vec::new();
        let mut previous = buf.len() + 1;
        while let Some(frame) = split_jpeg(&mut buf) {
            assert_frame_invariants(&frame, seed, "extracted frame");
            assert!(
                buf.len() < previous,
                "seed {seed}: buffer must shrink ({} -> {})",
                previous,
                buf.len()
            );
            previous = buf.len();
            got.push(frame);
            assert!(got.len() <= count, "seed {seed}: produced phantom frames");
        }
        if got != expected {
            fail_with_seed(
                seed,
                "frame sequence",
                &format!("got {} want {}", got.len(), expected.len()),
            );
        }
        if got.is_empty() {
            // Without a SOI the splitter must not consume anything at all.
            assert_eq!(buf, stream, "seed {seed}: markerless stream mutated");
        } else {
            assert_eq!(buf, trailing, "seed {seed}: trailing junk must survive");
        }
        assert!(
            !buf.windows(3).any(|w| w == [0xFF, 0xD8, 0xFF]),
            "seed {seed}: residual buffer still holds a start of image marker"
        );
    }
}

#[test]
fn split_jpeg_property_incremental_feeding_matches_one_shot() {
    for seed in 100_u64..140 {
        let mut rng = Rng::new(seed | 1);
        let head_len = rng.below(8);
        let mut stream = safe_junk(&mut rng, head_len);
        let mut expected = Vec::new();
        let frames = rng.below(4) + 1;
        for _ in 0..frames {
            let body = rng.below(40);
            let frame = frame_with_body(&safe_junk(&mut rng, body));
            expected.push(frame.clone());
            stream.extend_from_slice(&frame);
            let gap = rng.below(8);
            stream.extend_from_slice(&safe_junk(&mut rng, gap));
        }

        // Byte-at-a-time feeding must reconstruct exactly the same frames.
        let mut buf = Vec::new();
        let mut got = Vec::new();
        for byte in &stream {
            buf.push(*byte);
            while let Some(frame) = split_jpeg(&mut buf) {
                assert_frame_invariants(&frame, seed, "incremental frame");
                got.push(frame);
            }
        }
        if got != expected {
            fail_with_seed(
                seed,
                "incremental",
                &format!("got {} want {}", got.len(), expected.len()),
            );
        }
    }
}

#[test]
fn split_jpeg_property_markerless_buffers_never_change() {
    for seed in 200_u64..260 {
        let mut rng = Rng::new(seed | 1);
        let len = rng.below(200);
        let junk = safe_junk(&mut rng, len);
        let mut buf = junk.clone();
        if split_jpeg(&mut buf).is_some() {
            fail_with_seed(seed, "markerless", "marker-free buffer yielded a frame");
        }
        if buf != junk {
            fail_with_seed(seed, "markerless", "marker-free buffer was mutated");
        }
    }
}

// ------------------------------------------------------------- keyframes

#[test]
fn keyframes_indexes_every_keyframe_and_clamps_the_request() {
    let dir = tmp_dir("frames-real");
    // 2 fps for 4 s with GOP 1 => 8 independently addressable keyframes.
    let video = synth_noisy_video(&dir, "clip.mp4", "64x48", 4.0, 1);

    let lane = backend(&dir);
    let all = lane.keyframes(&video, VIDEO_FRAMES_MAX).expect("keyframes");
    assert_eq!(all.len(), VIDEO_FRAMES_MAX, "eight keyframes expected");
    for (position, frame) in all.iter().enumerate() {
        assert_eq!(frame.index, position, "decode-order index");
        assert_eq!(&frame.jpeg[..3], &[0xFF, 0xD8, 0xFF], "SOI");
        assert_eq!(&frame.jpeg[frame.jpeg.len() - 2..], &[0xFF, 0xD9], "EOI");
        assert!(frame.jpeg.len() <= FRAME_JPEG_MAX_BYTES);
    }

    // Boundary -1 / boundary / boundary +1 around the public frame cap.
    let one = lane.keyframes(&video, 1).expect("one frame");
    assert_eq!(one.len(), 1);
    let seven = lane.keyframes(&video, VIDEO_FRAMES_MAX - 1).expect("seven");
    assert_eq!(seven.len(), VIDEO_FRAMES_MAX - 1);
    let over = lane
        .keyframes(&video, VIDEO_FRAMES_MAX + 1)
        .expect("clamped to cap");
    assert_eq!(over.len(), VIDEO_FRAMES_MAX);
    // Zero and huge requests clamp into 1..=VIDEO_FRAMES_MAX instead of failing.
    assert_eq!(lane.keyframes(&video, 0).expect("clamped up").len(), 1);
    assert_eq!(
        lane.keyframes(&video, usize::MAX)
            .expect("clamped down")
            .len(),
        VIDEO_FRAMES_MAX
    );
    // Same request twice must be deterministic in count (not necessarily bytes).
    let again = lane.keyframes(&video, VIDEO_FRAMES_MAX).expect("stable");
    assert_eq!(again.len(), all.len());
}

#[test]
fn keyframes_rejects_a_frame_larger_than_the_per_frame_cap() {
    let dir = tmp_dir("frames-per-frame-cap");
    // Real raster sized so the encoded JPEG lands between the per-frame cap
    // (512 KiB) and the total stream cap (4 MiB): measured 1.5 MB.
    let image = synth_ppm(&dir, "tall.ppm", 512, 2_048, 0x5EED);
    let lane = backend(&dir);
    let error = lane
        .keyframes(&image, 4)
        .expect_err("a 1.5 MB JPEG must trip FRAME_JPEG_MAX_BYTES");
    assert!(matches!(error, FrameError::Oversize), "got {error:?}");
}

#[test]
fn keyframes_rejects_a_stream_larger_than_the_output_cap() {
    let dir = tmp_dir("frames-output-cap");
    // Measured 6.2 MB of JPEG for a single frame: the read loop trips the
    // whole-stream cap before the first frame is even complete.
    let image = synth_ppm(&dir, "huge.ppm", 512, 8_192, 0xBEEF);
    let lane = backend(&dir);
    let error = lane
        .keyframes(&image, 1)
        .expect_err("a 6 MB JPEG must trip FRAMES_OUTPUT_CAP");
    assert!(matches!(error, FrameError::Oversize), "got {error:?}");
}

#[test]
fn keyframes_reports_unreadable_for_junk_missing_and_video_less_inputs() {
    let dir = tmp_dir("frames-unreadable");
    let lane = backend(&dir);

    let junk = common::write_file(
        &dir.file("junk.mp4"),
        b"this is not a media container at all",
    );
    assert!(matches!(
        lane.keyframes(&junk, 4),
        Err(FrameError::Unreadable)
    ));

    let empty = common::write_file(&dir.file("empty.mp4"), b"");
    assert!(matches!(
        lane.keyframes(&empty, 4),
        Err(FrameError::Unreadable)
    ));

    let missing = dir.file("does-not-exist.mp4");
    assert!(matches!(
        lane.keyframes(&missing, 4),
        Err(FrameError::Unreadable)
    ));

    // A real container with an audio stream but no video stream.
    let audio = common::synth_audio(&dir, "voice.m4a", &["-c:a", "aac"]);
    assert!(matches!(
        lane.keyframes(&audio, 4),
        Err(FrameError::Unreadable)
    ));
}

#[test]
fn keyframes_trips_the_wall_clock_bound_before_reading_anything() {
    let dir = tmp_dir("frames-wall");
    let video = synth_noisy_video(&dir, "clip.mp4", "64x48", 1.0, 1);
    let lane = FfmpegFrames::new(ffmpeg()).with_wall(Duration::ZERO);
    assert!(matches!(
        lane.keyframes(&video, 4),
        Err(FrameError::Unreadable)
    ));
    // A generous wall still succeeds: the bound is a stall guard, not a race.
    let generous = FfmpegFrames::new(ffmpeg()).with_wall(Duration::from_secs(60));
    assert!(!generous.keyframes(&video, 1).expect("succeeds").is_empty());
}

#[test]
fn keyframes_reports_missing_for_an_unusable_binary() {
    let dir = tmp_dir("frames-missing");
    let video = synth_noisy_video(&dir, "clip.mp4", "64x48", 1.0, 1);
    let lane = FfmpegFrames::new(PathBuf::from("no-such-ffmpeg-binary-here"));
    assert!(matches!(
        lane.keyframes(&video, 4),
        Err(FrameError::Missing)
    ));
    // A path that exists but is not an executable: still a spawn failure.
    let not_a_binary = common::write_file(&dir.file("fake.exe"), b"not executable");
    let lane = FfmpegFrames::new(not_a_binary);
    assert!(matches!(
        lane.keyframes(&video, 4),
        Err(FrameError::Missing)
    ));
}

#[test]
fn keyframes_resolves_a_path_with_redundant_segments() {
    let dir = tmp_dir("frames-path");
    synth_noisy_video(&dir, "clip.mp4", "64x48", 1.0, 1);
    // "." and ".." segments must be lexically normalized away before the
    // argument reaches ffmpeg, which does not understand them.
    let redundant = dir
        .path()
        .join(".")
        .join("..")
        .join(dir.path().file_name().unwrap())
        .join("clip.mp4");
    let frames = backend(&dir)
        .keyframes(&redundant, 1)
        .expect("lexically normalized path must still resolve");
    assert_eq!(frames.len(), 1);
}

// --------------------------------------------------------- rgb decoding

#[test]
fn decode_rgb_frame_rejects_input_beyond_the_frame_cap() {
    let oversized = vec![0xFF_u8; FRAME_JPEG_MAX_BYTES + 1];
    assert!(matches!(
        decode_rgb_frame(&oversized, u64::MAX, u32::MAX),
        Err(FrameError::Oversize)
    ));
    // Boundary: exactly at the cap is admitted to the decoder (and then
    // rejected as junk, which proves the length guard was not tripped).
    let at_cap = vec![0x00_u8; FRAME_JPEG_MAX_BYTES];
    assert!(matches!(
        decode_rgb_frame(&at_cap, u64::MAX, u32::MAX),
        Err(FrameError::Unreadable)
    ));
}

#[test]
fn decode_rgb_frame_decodes_a_real_jpeg_and_reports_its_plane() {
    let dir = tmp_dir("frames-decode");
    let jpeg = synth_jpeg_noise(&dir, "frame.jpg", 320, 240, 0xC0FFEE);
    let bytes = common::read_file(&jpeg);
    assert!(bytes.len() <= FRAME_JPEG_MAX_BYTES);

    let frame = decode_rgb_frame(&bytes, 24_000_000, 8_192).expect("real jpeg decodes");
    assert_eq!(frame.width(), 320);
    assert_eq!(frame.height(), 240);
    assert_eq!(frame.rgb().len(), 320 * 240 * 3);
    // The perceptual hash must be computed through the shared RGB path.
    let hash = frame.phash();
    assert_eq!(hash, frame.into_phash());
}

#[test]
fn decode_rgb_frame_refuses_decodes_above_the_pixel_and_axis_policy() {
    let dir = tmp_dir("frames-policy");
    let jpeg = synth_jpeg_noise(&dir, "frame.jpg", 320, 240, 0xC0FFEE);
    let bytes = common::read_file(&jpeg);

    // Boundary around the pixel-area policy.
    for max_pixels in [320_u64 * 240 - 1, 320 * 240 + 1] {
        let result = decode_rgb_frame(&bytes, max_pixels, 8_192);
        if max_pixels < 320 * 240 {
            assert!(
                matches!(result, Err(FrameError::Oversize)),
                "max_pixels {max_pixels} must refuse, got {:?}",
                result.as_ref().err()
            );
        } else {
            assert!(result.is_ok(), "max_pixels {max_pixels} must admit");
        }
    }
    // Boundary around the axis policy.
    for max_axis in [319_u32, 321] {
        let result = decode_rgb_frame(&bytes, 24_000_000, max_axis);
        if max_axis < 320 {
            assert!(
                matches!(result, Err(FrameError::Oversize)),
                "max_axis {max_axis} must refuse, got {:?}",
                result.as_ref().err()
            );
        } else {
            assert!(result.is_ok(), "max_axis {max_axis} must admit");
        }
    }
    assert!(matches!(
        decode_rgb_frame(&bytes, 0, 0),
        Err(FrameError::Oversize)
    ));
}

#[test]
fn decode_rgb_frame_treats_garbage_as_unreadable_not_a_panic() {
    let mut rng = Rng::new(0x5EED_F00D);
    let mut noise = Vec::with_capacity(4096);
    for _ in 0..4096 {
        noise.push(rng.byte());
    }
    for case in [
        b"".to_vec(),
        b"not a jpeg".to_vec(),
        vec![0xFF, 0xD8, 0xFF],
        vec![0xFF, 0xD8, 0xFF, 0xD9],
        vec![0xFF, 0xD8, 0xFF, 0xE0],
        [&[0xFF, 0xD8, 0xFF][..], &noise[..]].concat(),
        [&[0xFF, 0xD8][..], &noise[..400]].concat(),
    ] {
        let result = decode_rgb_frame(&case, 24_000_000, 8_192);
        assert!(
            matches!(result, Err(FrameError::Unreadable)),
            "input len {} got {:?}",
            case.len(),
            result.as_ref().err()
        );
    }
}

#[test]
fn decode_rgb_frame_survives_a_truncated_real_jpeg() {
    let dir = tmp_dir("frames-truncated");
    let jpeg = synth_jpeg_noise(&dir, "frame.jpg", 128, 96, 0x5A5A);
    let bytes = common::read_file(&jpeg);
    // Cut the file apart at every scan-header boundary: a truncated payload
    // must either yield a partial plane or refuse, never panic (section 23).
    let sos = bytes
        .windows(2)
        .rposition(|w| w == [0xFF, 0xDA])
        .expect("real jpeg has a start-of-scan marker");
    for cut in [0usize, 2, 8, sos, sos + 2, sos + 40, bytes.len() / 2] {
        let case = &bytes[..cut.min(bytes.len())];
        match decode_rgb_frame(case, 24_000_000, 8_192) {
            Ok(frame) => {
                assert_eq!(
                    frame.rgb().len(),
                    usize::try_from(frame.width()).unwrap()
                        * usize::try_from(frame.height()).unwrap()
                        * 3
                );
            }
            Err(FrameError::Unreadable) => {}
            Err(other) => panic!("truncation at {cut} produced {other:?}"),
        }
    }
}
