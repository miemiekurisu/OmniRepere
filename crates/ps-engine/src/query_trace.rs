//! Opt-in query/preview phase trace for latency attribution.
//!
//! Enabled ONLY by `PS_QUERY_TRACE=<absolute file path>`; unset, empty, or
//! relative paths disable it and every entry point costs one atomic load.
//! Lines are append-only, one per phase mark, so an offline reader can
//! diff consecutive `t=` values per `req=` to get phase durations. The file
//! has a hard byte cap: past it the sink goes quiet instead of growing.

use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Environment switch; value must be an absolute path.
pub const ENV: &str = "PS_QUERY_TRACE";
/// Hard cap on trace bytes (bounded diagnostics, AGENTS §37).
const MAX_TRACE_BYTES: u64 = 32 * 1024 * 1024;
/// Detail fields never carry more than this many chars of caller text.
const MAX_DETAIL_CHARS: usize = 160;

struct Sink {
    file: Mutex<std::fs::File>,
    written: AtomicU64,
}

impl Sink {
    fn write(&self, request: u64, t_ms: u128, phase: &str, detail: &str) {
        let total = self.written.load(Ordering::Relaxed);
        if total >= MAX_TRACE_BYTES {
            return;
        }
        let us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_micros() as u64);
        let line = format!(
            "qt us={us} req={request} t={t_ms} phase={} detail={}\n",
            sanitize(phase),
            sanitize(detail)
        );
        self.written.fetch_add(line.len() as u64, Ordering::Relaxed);
        let Ok(mut file) = self.file.lock() else {
            return;
        };
        let _ = file.write_all(line.as_bytes());
        let _ = file.flush();
    }
}

/// Replaces control characters and whitespace runs with single spaces so one
/// mark stays on one line and never echoes a whole query back verbatim.
fn sanitize(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if out.chars().count() >= MAX_DETAIL_CHARS {
            out.push('~');
            break;
        }
        if ch.is_control() || ch == ' ' {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn sink() -> Option<&'static Sink> {
    SINK.get_or_init(|| {
        let raw = std::env::var_os(ENV)?;
        if raw.is_empty() {
            return None;
        }
        let path = PathBuf::from(&raw);
        if !path.is_absolute() {
            return None;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()?;
        Some(Sink {
            file: Mutex::new(file),
            written: AtomicU64::new(0),
        })
    })
    .as_ref()
}

static SINK: OnceLock<Option<Sink>> = OnceLock::new();

thread_local! {
    /// `(request id, burst start)` for the request being served here.
    static STAGE: RefCell<Option<(u64, Instant)>> = const { RefCell::new(None) };
}

/// Whether tracing is live; callers use this to skip building detail strings.
#[must_use]
pub fn enabled() -> bool {
    sink().is_some()
}

/// The open trace window, copyable so a phase mark can follow one request
/// onto a pool worker: the lexical planes run off the caller thread.
pub type Stage = (u64, Instant);

/// Snapshot of the window open on this thread, if tracing is live.
#[must_use]
pub fn capture() -> Option<Stage> {
    sink()?;
    STAGE.with(|stage| *stage.borrow())
}

/// Binds `stage` to the current thread and returns what was bound before.
pub fn bind(stage: Option<Stage>) -> Option<Stage> {
    STAGE.with(|slot| slot.replace(stage))
}

/// Opens a trace window for `request`; resets the cumulative clock.
pub fn begin(request: u64, detail: &str) {
    let Some(sink) = sink() else {
        return;
    };
    STAGE.with(|stage| {
        *stage.borrow_mut() = Some((request, Instant::now()));
    });
    sink.write(request, 0, "begin", detail);
}

/// Records a phase mark at `elapsed` since the enclosing [`begin`].
pub fn mark(phase: &str, detail: &str) {
    let Some(sink) = sink() else {
        return;
    };
    STAGE.with(|stage| {
        let Some((request, started)) = *stage.borrow() else {
            return;
        };
        sink.write(request, started.elapsed().as_millis(), phase, detail);
    });
}

/// Closes the trace window for the current request.
pub fn end(detail: &str) {
    let Some(sink) = sink() else {
        return;
    };
    STAGE.with(|stage| {
        let Some((request, started)) = *stage.borrow() else {
            return;
        };
        sink.write(request, started.elapsed().as_millis(), "end", detail);
        *stage.borrow_mut() = None;
    });
}
