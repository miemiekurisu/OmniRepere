//! Sampling diagnostic: walks a directory, N random files per media class,
//! runs the 2C/2D/2E pipelines and prints success/failure distributions.
//! Read-only; engine-independent (used with _tmp smoke corpora too).

use std::path::{Path, PathBuf};
use std::time::Instant;

fn collect(dir: &Path, exts: &[&str], limit: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(next) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if out.len() >= limit {
                return out;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => {
                    seen += 1;
                    stack.push(path);
                }
                Ok(t) if t.is_file() => {
                    let ext = path
                        .extension()
                        .map(|e| e.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    if exts.contains(&ext.as_str()) {
                        out.push(path);
                    }
                }
                _ => {}
            }
        }
        if seen > 20_000 {
            break;
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let Some(mode) = args.get(1) else {
        eprintln!("usage: media_sample <photo|audio|video> <dir> [limit]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(args.get(2).cloned().unwrap_or_else(|| ".".into()));
    let limit: usize = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(40);

    #[derive(Default)]
    struct Stats {
        ok: usize,
        err: usize,
        featured: usize,
        error_kinds: std::collections::HashMap<&'static str, usize>,
        millis: u128,
    }
    impl Stats {
        fn record_err(&mut self, kind: &'static str) {
            self.err += 1;
            *self.error_kinds.entry(kind).or_default() += 1;
        }
    }

    match mode.as_str() {
        "photo" => {
            let exts = ["jpg", "jpeg", "png"]; // webp/heic/dng = known gaps
            let mut st = Stats::default();
            let mut per_ext: std::collections::HashMap<String, (u128, usize)> =
                std::collections::HashMap::new();
            for path in collect(&dir, &exts, limit) {
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let t0 = Instant::now();
                match ps_media::photo::photo_metrics(&path) {
                    Ok(m) => {
                        st.ok += 1;
                        st.millis += t0.elapsed().as_millis();
                        if m.phash.is_some() {
                            st.featured += 1;
                        } else {
                            println!(
                                "no-phash {} {}x{} axis-{} pixel-{}",
                                path.display(),
                                m.header.width,
                                m.header.height,
                                m.header.width.max(m.header.height),
                                u64::from(m.header.width) * u64::from(m.header.height)
                            );
                        }
                        let slot = per_ext.entry(ext).or_default();
                        slot.0 += t0.elapsed().as_millis();
                        slot.1 += 1;
                    }
                    Err(e) => {
                        println!("ERROR {path:?}: {e}");
                        st.record_err("photo_metrics");
                    }
                }
            }
            println!(
                "photo: ok={ok} featured(phash)={featured} err={err} avg_ms={avg} errs={kinds:?}",
                ok = st.ok,
                featured = st.featured,
                err = st.err,
                avg = if st.ok > 0 {
                    st.millis / st.ok as u128
                } else {
                    0
                },
                kinds = st.error_kinds,
            );
            for (ext, (total, count)) in per_ext {
                println!(
                    "  ext {ext}: n={count} avg_ms={}",
                    if count > 0 { total / count as u128 } else { 0 }
                );
            }
        }
        "audio" => {
            let exts = [
                "flac", "wav", "mp3", "ogg", "oga", "opus", "m4a", "aiff", "aif", "mka", "aac",
                "caf", "dsf",
            ];
            let mut st = Stats::default();
            for path in collect(&dir, &exts, limit) {
                let t0 = Instant::now();
                match ps_media::audio::audio_info(&path) {
                    Ok(info) => {
                        st.ok += 1;
                        st.millis += t0.elapsed().as_millis();
                        if info.header.is_some() {
                            st.featured += 1;
                        }
                    }
                    Err(e) => st.record_err(match e {
                        ps_media::audio::AudioError::Unreadable => "unreadable",
                        ps_media::audio::AudioError::Io(_) => "io",
                    }),
                }
            }
            println!(
                "audio: ok={ok} headered={featured} err={err} avg_ms={avg} errs={kinds:?}",
                ok = st.ok,
                featured = st.featured,
                err = st.err,
                avg = if st.ok > 0 {
                    st.millis / st.ok as u128
                } else {
                    0
                },
                kinds = st.error_kinds,
            );
        }
        "video" => {
            let exts = [
                "mp4", "mkv", "mov", "avi", "webm", "m4v", "flv", "wmv", "mpg", "mpeg", "ts",
                "m2ts",
            ];
            let Some(backend) = ps_media::video::FfprobeBackend::discover() else {
                eprintln!("no ffprobe on this system");
                std::process::exit(3);
            };
            let mut st = Stats::default();
            let mut with_subs = 0usize;
            for path in collect(&dir, &exts, limit) {
                let t0 = Instant::now();
                match ps_media::video::MediaBackend::probe(&backend, &path) {
                    Ok(p) => {
                        st.ok += 1;
                        st.millis += t0.elapsed().as_millis();
                        if !p.subtitle_langs.is_empty() {
                            with_subs += 1;
                        }
                    }
                    Err(e) => st.record_err(match e {
                        ps_media::video::MediaError::Unreadable => "unreadable",
                        ps_media::video::MediaError::Spawn => "spawn",
                        ps_media::video::MediaError::BackendMissing => "backend-missing",
                        ps_media::video::MediaError::BadOutput => "bad-output",
                        ps_media::video::MediaError::Oversize => "oversize",
                    }),
                }
            }
            println!(
                "video: ok={ok} with_subs={with_subs} err={err} avg_ms={avg} errs={kinds:?}",
                ok = st.ok,
                with_subs = with_subs,
                err = st.err,
                avg = if st.ok > 0 {
                    st.millis / st.ok as u128
                } else {
                    0
                },
                kinds = st.error_kinds,
            );
        }
        other => {
            eprintln!("unknown mode {other}");
            std::process::exit(2);
        }
    }
}
