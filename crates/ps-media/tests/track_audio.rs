//! Real-container coverage for the ffmpeg audio-track lane (`track.rs`).
//!
//! Every fixture is a real mp4 produced by the real ffmpeg binary under the
//! repository `_tmp` tree (AGENTS.md section 11 / section 18 / section 15).
//! Bounds follow AGENTS.md section 6.5: below / at / above for every cap.

mod common;

use common::{TempDir, ffmpeg, synth_video_with_audio};
use ps_media::track::{
    TRACK_MAX_SECONDS_CEILING, TRACK_MAX_SECONDS_DEFAULT, TRACK_SAMPLE_RATE, TRACK_WALL,
    TrackError, audio_track_f32, audio_track_f32_bounded,
};
use std::path::Path;
use std::time::Duration;

/// Generous but finite wall bound for the decode tests.
const WALL: Duration = Duration::from_secs(20);

/// Mean absolute amplitude, so "silence" and "a real tone" are separated by
/// measurement rather than by sample count alone.
fn rms(samples: &[f32]) -> f32 {
    let total: f64 = samples
        .iter()
        .map(|s| f64::from(*s) * f64::from(*s))
        .sum::<f64>();
    (total / f64::from(crate_len_u32(samples))).sqrt() as f32
}

fn crate_len_u32(samples: &[f32]) -> u32 {
    u32::try_from(samples.len()).expect("fixture fits in u32")
}

#[test]
fn track_error_display_covers_every_variant() {
    let cases = [
        (TrackError::Missing, "no ffmpeg binary available"),
        (
            TrackError::Unreadable,
            "video audio track unreadable or absent",
        ),
        (
            TrackError::Deadline,
            "audio track decode exceeded wall bound",
        ),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
        let boxed: Box<dyn std::error::Error> = Box::new(error);
        assert_eq!(boxed.to_string(), text);
        assert_eq!(error, error);
    }
}

#[test]
fn track_bounds_are_the_documented_numbers() {
    // AGENTS.md section 6.4: the max-value configuration itself is a contract.
    assert_eq!(TRACK_SAMPLE_RATE, 16_000);
    assert_eq!(TRACK_MAX_SECONDS_DEFAULT, 600);
    assert_eq!(TRACK_MAX_SECONDS_CEILING, 3_600);
    const _: () = assert!(TRACK_MAX_SECONDS_DEFAULT <= TRACK_MAX_SECONDS_CEILING);
    assert_eq!(TRACK_WALL, Duration::from_secs(30));
}

#[test]
fn public_wrapper_decodes_a_real_audio_track() {
    let dir = TempDir::new_named("track-wrapper");
    let binary = ffmpeg();
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 3);

    let decoded = audio_track_f32(&video, &binary, 0, 30)
        .expect("a real 3s aac-in-mp4 track must decode through the public wrapper");
    assert_eq!(decoded.target_rate, TRACK_SAMPLE_RATE);
    assert!(!decoded.truncated, "cap 30s > 3s source: EOF wins");
    assert!(
        decoded.samples.len() > 40_000 && decoded.samples.len() < 52_000,
        "3s at 16 kHz is ~48000 samples, got {}",
        decoded.samples.len()
    );
    assert!(
        rms(&decoded.samples) > 0.01,
        "a 440 Hz sine must not decode to silence"
    );
    assert!(
        decoded
            .samples
            .iter()
            .all(|s| s.is_finite() && s.abs() <= 1.0),
        "f32le samples stay finite and inside full scale"
    );
}

#[test]
fn max_seconds_below_min_is_rejected_without_touching_ffmpeg() {
    let dir = TempDir::new_named("track-zero");
    let binary = ffmpeg();
    // Boundary - 1 of the legal range: 0 is rejected before any spawn, so a
    // nonexistent path still reports the *same* structured error.
    let missing = dir.file("never-written.mp4");
    assert_eq!(
        audio_track_f32_bounded(&missing, &binary, 0, 0, WALL),
        Err(TrackError::Unreadable)
    );
}

#[test]
fn max_seconds_at_min_is_exact_and_flags_truncation() {
    let dir = TempDir::new_named("track-cap-min");
    let binary = ffmpeg();
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 3);

    // Boundary: the smallest legal cap == exactly one second of samples.
    let one = audio_track_f32_bounded(&video, &binary, 0, 1, WALL).expect("decode 1s");
    assert_eq!(one.samples.len(), 16_000, "1s cap = exactly 16000 samples");
    assert!(one.truncated, "the cap stopped the demux early");
    assert_eq!(one.target_rate, TRACK_SAMPLE_RATE);

    // Boundary + 1.
    let two = audio_track_f32_bounded(&video, &binary, 0, 2, WALL).expect("decode 2s");
    assert_eq!(two.samples.len(), 32_000);
    assert!(two.truncated);
}

#[test]
fn huge_max_seconds_saturates_without_an_unbounded_allocation() {
    // AGENTS.md section 6.4 / section 26: `u64::MAX * 16_000` saturates and
    // then truncates to a nonsense usize. The `with_capacity(.. .min(..))`
    // guard must keep the first allocation bounded, and EOF must win.
    let dir = TempDir::new_named("track-saturate");
    let binary = ffmpeg();
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 2);

    let decoded = audio_track_f32_bounded(&video, &binary, 0, u64::MAX, WALL)
        .expect("a saturating cap must not abort or allocate wildly");
    assert!(!decoded.truncated);
    assert!(decoded.samples.len() < 40_000, "2s source ends early");

    // The documented ceiling clamps the same way and is not truncated.
    let ceiling = audio_track_f32_bounded(&video, &binary, 0, TRACK_MAX_SECONDS_CEILING, WALL)
        .expect("ceiling cap decodes");
    assert!(!ceiling.truncated);
}

#[test]
fn zero_wall_budget_reports_deadline() {
    let dir = TempDir::new_named("track-deadline");
    let binary = ffmpeg();
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 2);
    // The pump checks the deadline before its first read, so a zero budget
    // must kill the child and surface the stall rather than hanging.
    assert_eq!(
        audio_track_f32_bounded(&video, &binary, 0, 5, Duration::ZERO),
        Err(TrackError::Deadline)
    );
    // One nanosecond behaves identically on a fast machine; it is still a
    // finite budget, so either Deadline or a completed decode is legal, but
    // it must never hang or panic.
    let outcome = audio_track_f32_bounded(&video, &binary, 0, 5, Duration::from_nanos(1));
    assert!(
        matches!(outcome, Err(TrackError::Deadline) | Ok(_)),
        "one-ns budget must terminate cleanly"
    );
}

#[test]
fn containers_without_a_usable_audio_track_are_unreadable() {
    let dir = TempDir::new_named("track-unreadable");
    let binary = ffmpeg();

    // Video-only container: `-map 0:a:0` finds nothing.
    let bare = common::synth_video_only(&dir, "bare.mp4", 1);
    assert_eq!(
        audio_track_f32_bounded(&bare, &binary, 0, 5, WALL),
        Err(TrackError::Unreadable)
    );

    // Real file, junk bytes (section 23).
    let junk = dir.file("junk.mp4");
    std::fs::write(&junk, vec![0u8; 4096]).expect("write junk");
    assert_eq!(
        audio_track_f32_bounded(&junk, &binary, 0, 5, WALL),
        Err(TrackError::Unreadable)
    );

    // Truncated container: a valid header with the body cut away.
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 3);
    let full = std::fs::read(&video).expect("read fixture");
    let cut = dir.file("cut.mp4");
    std::fs::write(&cut, &full[..full.len() / 4]).expect("write truncated fixture");
    let truncated_read = audio_track_f32_bounded(&cut, &binary, 0, 5, WALL);
    assert!(
        matches!(truncated_read, Ok(_) | Err(TrackError::Unreadable)),
        "a truncated container either decodes partially or degrades, never hangs: {truncated_read:?}"
    );

    // Path that does not exist.
    assert_eq!(
        audio_track_f32_bounded(&dir.file("absent.mp4"), &binary, 0, 5, WALL),
        Err(TrackError::Unreadable)
    );
}

#[test]
fn seek_beyond_the_stream_end_is_unreadable() {
    let dir = TempDir::new_named("track-seek");
    let binary = ffmpeg();
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 3);
    assert_eq!(
        audio_track_f32_bounded(&video, &binary, 3_600, 1, WALL),
        Err(TrackError::Unreadable)
    );
    // A legal mid-stream window still returns exactly the cap.
    let mid = audio_track_f32_bounded(&video, &binary, 1, 1, WALL).expect("seek 1s");
    assert_eq!(mid.samples.len(), 16_000);
    assert!(mid.truncated);
}

#[test]
fn a_binary_that_cannot_spawn_reports_missing() {
    let dir = TempDir::new_named("track-missing");
    let video = synth_video_with_audio(&dir, "with-audio.mp4", 1);
    let ghost = Path::new("definitely-not-an-executable-4f9c1a7e");
    assert_eq!(
        audio_track_f32_bounded(&video, ghost, 0, 1, WALL),
        Err(TrackError::Missing)
    );
    assert_eq!(
        audio_track_f32(&video, ghost, 0, 1),
        Err(TrackError::Missing)
    );
}
