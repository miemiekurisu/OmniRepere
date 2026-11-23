//! ps-model::vlm — DeepVision lane face: engine-swappable VLM captions
//! (ADR-MODEL-005 §6 runtime bake-off, §6g elected weights).
//!
//! Decoupling contract: callers depend only on the [`VlmDescriber`] trait;
//! concrete engines join through [`VlmEngineKind`] (llama.cpp
//! `llama-server` subprocess today; c-api / ORT-GenAI lanes may be added
//! without any caller change). Everything here is bounded: image bytes,
//! prompt, response size, spawn retries, startup and request deadlines.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::{ModelError, ModelResult};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Caption prompt size guard (prompt text, not file bodies).
pub const MAX_PROMPT_BYTES: usize = 2048;
/// Encoded photo guard: the deep-vision lane runs on downsized frames;
/// a raw camera export must never reach the server.
pub const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
/// Caption body cap (max_new_tokens already bounds it; this catches a
/// runaway/misconfigured server).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
/// Wire cap (status line + headers + chunked framing overhead included).
const MAX_WIRE_BYTES: usize = 2 * 1024 * 1024;
/// Generation budget; Qwen3.5 with thinking disabled fits well below.
pub const MAX_NEW_TOKENS_CAP: u32 = 128;
/// llama-server intra-op thread clamp (MaintenancePool lane).
pub const MAX_SERVER_THREADS: u32 = 8;
/// Context budget clamps (8192 is ample for one photo plus caption).
pub const MIN_CTX_TOKENS: u32 = 1024;
pub const MAX_CTX_TOKENS: u32 = 32_768;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const READ_POLL: Duration = Duration::from_millis(250);
const HEALTH_POLL: Duration = Duration::from_millis(300);
/// Bounded stderr tail kept for startup-failure diagnostics.
const STDERR_TAIL_BYTES: usize = 8192;
const STARTUP_DEADLINE_SECS: u64 = 90;
const REQUEST_DEADLINE_SECS: u64 = 120;

/// Default caption prompt (operator requirement 2026-11-08): document, not
/// dialogue. Subject/action first, then the 2–4 most discriminative details;
/// no guesses, no transcription (OCR owns text), no prefix.
pub const DEFAULT_CAPTION_PROMPT: &str = "为搜索索引客观描述画面：先写可辨认的主体与动作，再补充最有区分度的2–4项细节，如环境、数量、颜色、外观、服饰、物品、背景或位置关系。用描述紧凑具体，不允许空泛概括；看不清的略过，不猜测、不转写文字、不加前缀。";

/// DeepVision lane face. Engines hold session/runtime state, so use is
/// `&mut self`; callers serialize through the ModelPool exactly like the
/// OCR/text-embed sessions.
pub trait VlmDescriber: Send {
    /// One caption for one bounded JPEG frame. Returns the trimmed
    /// answer; any engine/runtime failure is a structured error (the
    /// lane degrades, the daemon never dies).
    fn describe(&mut self, image_jpeg: &[u8], prompt: &str) -> ModelResult<String>;
    /// Engine identity (logs only, not business logic).
    fn engine_name(&self) -> &'static str;
    /// Liveness probe; `false` marks the engine run-down for cleanup.
    fn ready(&mut self) -> bool;
    /// Explicit engine shutdown (DeepVisionScheduler unloads). Idempotent;
    /// after `stop`, `describe` errs and `ready` is false. Drop is only
    /// the fallback path.
    fn stop(&mut self);
}

/// llama.cpp `llama-server` subprocess engine configuration.
#[derive(Debug, Clone)]
pub struct LlamaServerConfig {
    pub exe: PathBuf,
    pub model: PathBuf,
    pub mmproj: PathBuf,
    pub threads: u32,
    pub ctx_tokens: u32,
    pub max_new_tokens: u32,
    pub startup_deadline_secs: u64,
    pub request_deadline_secs: u64,
}

impl Default for LlamaServerConfig {
    fn default() -> Self {
        Self {
            exe: PathBuf::from("llama-server"),
            model: PathBuf::new(),
            mmproj: PathBuf::new(),
            // Elected 2026-10-27, ratified in ADR-MODEL-005 section 6g: 4 threads is the
            // CPU budget the background DeepVision lane may hold while the GUI,
            // OCR and the CLIP lanes share an 8-16 GB / 11th-gen-Intel machine.
            // 8 threads measured ~1.8x the wall rate at flat RSS on the 8c/16t
            // bench host (`_tmp/bench-results/vlm-arms-knee2-20261027`), but it
            // starved the interactive lanes. An operator may raise it through
            // `PS_VLM_THREADS` up to MAX_SERVER_THREADS after measuring.
            threads: 4,
            ctx_tokens: 8192,
            max_new_tokens: 48,
            startup_deadline_secs: STARTUP_DEADLINE_SECS,
            request_deadline_secs: REQUEST_DEADLINE_SECS,
        }
    }
}

impl LlamaServerConfig {
    pub fn validate(&self) -> ModelResult<()> {
        for (label, path) in [
            ("exe", &self.exe),
            ("model", &self.model),
            ("mmproj", &self.mmproj),
        ] {
            if !path.is_file() {
                return Err(ModelError::NotFound(format!(
                    "vlm {label}: {}",
                    path.display()
                )));
            }
        }
        if self.threads == 0 || self.threads > MAX_SERVER_THREADS {
            return Err(ModelError::ResourceLimit(format!(
                "vlm server threads {} outside 1..={MAX_SERVER_THREADS}",
                self.threads
            )));
        }
        if !(MIN_CTX_TOKENS..=MAX_CTX_TOKENS).contains(&self.ctx_tokens) {
            return Err(ModelError::ResourceLimit(format!(
                "vlm ctx {} outside {MIN_CTX_TOKENS}..={MAX_CTX_TOKENS}",
                self.ctx_tokens
            )));
        }
        if self.max_new_tokens == 0 || self.max_new_tokens > MAX_NEW_TOKENS_CAP {
            return Err(ModelError::ResourceLimit(format!(
                "vlm max_new_tokens {} outside 1..={MAX_NEW_TOKENS_CAP}",
                self.max_new_tokens
            )));
        }
        if self.startup_deadline_secs == 0 || self.request_deadline_secs == 0 {
            return Err(ModelError::Unsupported("vlm zero deadline".into()));
        }
        Ok(())
    }
}

/// Engine choices for the DeepVision lane. New engines attach here; the
/// trait surface is the only thing callers ever see.
#[derive(Debug, Clone)]
pub enum VlmEngineKind {
    LlamaServer(LlamaServerConfig),
}

/// Open the configured engine. Failure before any child exists is config
/// validation; startup failure carries the capped stderr tail.
pub fn open_vlm(kind: VlmEngineKind) -> ModelResult<Box<dyn VlmDescriber + Send>> {
    match kind {
        VlmEngineKind::LlamaServer(cfg) => {
            cfg.validate()?;
            Ok(Box::new(LlamaServerDescriber::spawn(cfg)?))
        }
    }
}

/// llama.cpp `llama-server` engine: self-contained subprocess plus a
/// minimal HTTP/1.1 client (`Connection: close`; no runtime dependency
/// beyond `serde_json` for the OpenAI wire format).
struct LlamaServerDescriber {
    child: Option<Child>,
    port: u16,
    cfg: LlamaServerConfig,
}

// Windows-only: keep the child out of console windows when spawned from
// a GUI process. Public std API, no unsafe; the flag is meaningless on
// other platforms, so the cfg keeps behavior per-platform explicit.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// OpenAI chat-completions body for one photo caption. §6c hard
/// constraint: Qwen3.5 defaults drain the budget into thinking tokens,
/// so `enable_thinking=false` is pinned here, not configurable.
fn llama_chat_body(max_new_tokens: u32, image_b64: &str, prompt: &str) -> serde_json::Value {
    serde_json::json!({
        "messages": [{"role": "user", "content": [
            {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{image_b64}")}},
            {"type": "text", "text": prompt},
        ]}],
        "max_tokens": max_new_tokens,
        "temperature": 0.0,
        "stream": false,
        "chat_template_kwargs": {"enable_thinking": false},
    })
}

/// Mandatory memory-bound switches for the pinned llama.cpp build.
///
/// Measured on the vendored `llama-server` 0.7.0-dev (build 11819,
/// commit 0693dbfb9) with 512px photo previews: `--cache-ram` defaults to
/// an 8 GiB RAM prompt cache and every distinct image is a distinct
/// prompt, so RSS grew ~40 MB per photo and reached ~6 GB inside one E2E
/// run. `--ctx-checkpoints` defaults to 32 copies per slot and added
/// another ~19 MB per photo. With these flags RSS stays flat (~1.22 GB)
/// across 12 distinct photos (`_tmp/bench-results/diag-vlm/*`), which is
/// the bounded behaviour the lane contract requires. These flags bound
/// memory, not speed; dropping them reintroduces the growth.
const SERVER_MEMORY_BOUND_ARGS: &[&str] = &[
    "-np",
    "1",
    "--threads-http",
    "1",
    "--ctx-checkpoints",
    "0",
    "--cache-ram",
    "0",
];

/// Builds the child argv as `OsString` so the model and mmproj paths reach
/// the OS byte-for-byte. `Path::display()` would be lossy on Windows paths
/// outside UTF-8 (AGENTS §34), and the previous direct `cmd.arg(&path)`
/// form did preserve them.
fn server_args(cfg: &LlamaServerConfig, port: u16) -> Vec<OsString> {
    // 15 literal/value pairs below plus the fixed memory-bound flags;
    // sizing this exactly keeps the audit's "bounded allocation" honest.
    let mut args = Vec::with_capacity(15 + SERVER_MEMORY_BOUND_ARGS.len());
    args.push(OsString::from("-m"));
    args.push(cfg.model.as_os_str().to_owned());
    args.push(OsString::from("--mmproj"));
    args.push(cfg.mmproj.as_os_str().to_owned());
    args.push(OsString::from("--port"));
    args.push(OsString::from(port.to_string()));
    args.push(OsString::from("--host"));
    args.push(OsString::from("127.0.0.1"));
    args.push(OsString::from("-t"));
    args.push(OsString::from(cfg.threads.to_string()));
    // Prompt/prefill threads default to `-t`, but state it explicitly: a
    // future llama.cpp default change must not silently widen the budget.
    args.push(OsString::from("--threads-batch"));
    args.push(OsString::from(cfg.threads.to_string()));
    args.push(OsString::from("-c"));
    args.push(OsString::from(cfg.ctx_tokens.to_string()));
    args.push(OsString::from("--no-webui"));
    args.extend(
        SERVER_MEMORY_BOUND_ARGS
            .iter()
            .map(|flag| OsString::from(*flag)),
    );
    args
}

/// Builds the child Command for one server attempt: pinned args, the OpenMP
/// thread-pool bound, and piped stderr for the failure tail. Separated from
/// `spawn` so the audit can assert the exact child environment.
fn server_command(cfg: &LlamaServerConfig, port: u16) -> Command {
    let mut cmd = Command::new(&cfg.exe);
    for arg in server_args(cfg, port) {
        cmd.arg(arg);
    }
    // The Windows llama.cpp build links libomp (`libomp.dll`). Without this,
    // the OpenMP runtime sizes its own pool to the logical CPU count, which is
    // how a `-t 4` run still reached ~12 cores in the 2026-10-27 E2E.
    cmd.env("OMP_NUM_THREADS", cfg.threads.to_string());
    cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

impl LlamaServerDescriber {
    fn spawn(cfg: LlamaServerConfig) -> ModelResult<Self> {
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let mut last_err = "llama-server spawn exhausted retries".to_owned();
        for _attempt in 0..3 {
            let Some(port) = free_port() else {
                last_err = "no free TCP port".to_owned();
                continue;
            };
            let mut cmd = server_command(&cfg, port);
            match cmd.spawn() {
                Ok(mut child) => {
                    drain_pipe(child.stderr.take(), Arc::clone(&stderr_tail));
                    let startup = wait_healthy(port, cfg.startup_deadline_secs);
                    if let Err(e) = startup {
                        kill_child(&mut Some(child));
                        last_err = format!("llama-server startup failed: {e}");
                        continue;
                    }
                    return Ok(Self {
                        child: Some(child),
                        port,
                        cfg,
                    });
                }
                Err(e) => last_err = format!("llama-server spawn: {e}"),
            }
        }
        Err(ModelError::Runtime(format!(
            "{last_err}; stderr tail: {}",
            tail_snapshot(&stderr_tail)
        )))
    }
}

impl VlmDescriber for LlamaServerDescriber {
    fn describe(&mut self, image_jpeg: &[u8], prompt: &str) -> ModelResult<String> {
        if image_jpeg.is_empty() {
            return Err(ModelError::Unsupported("empty vlm image".into()));
        }
        if image_jpeg.len() > MAX_IMAGE_BYTES {
            return Err(ModelError::ResourceLimit(format!(
                "vlm image {} > {} bytes",
                image_jpeg.len(),
                MAX_IMAGE_BYTES
            )));
        }
        if prompt.is_empty() {
            return Err(ModelError::Unsupported("empty vlm prompt".into()));
        }
        if prompt.len() > MAX_PROMPT_BYTES {
            return Err(ModelError::ResourceLimit(format!(
                "vlm prompt {} > {} bytes",
                prompt.len(),
                MAX_PROMPT_BYTES
            )));
        }
        if self.child.is_none() {
            return Err(ModelError::Runtime("vlm server already down".into()));
        }
        let b64 = to_base64(image_jpeg);
        let body = llama_chat_body(self.cfg.max_new_tokens, &b64, prompt).to_string();
        let (status, resp) = http_request(
            self.port,
            "POST",
            "/v1/chat/completions",
            Some(&body),
            Duration::from_secs(self.cfg.request_deadline_secs),
        )?;
        if status != 200 {
            return Err(ModelError::Runtime(format!(
                "vlm server status {status}: {}",
                String::from_utf8_lossy(&resp[..resp.len().min(256)])
            )));
        }
        extract_caption(&resp)
    }

    fn engine_name(&self) -> &'static str {
        "llama-server"
    }

    fn ready(&mut self) -> bool {
        health_ok(self.port)
    }

    fn stop(&mut self) {
        kill_child(&mut self.child);
    }
}

impl Drop for LlamaServerDescriber {
    fn drop(&mut self) {
        kill_child(&mut self.child);
    }
}

fn kill_child(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn tail_snapshot(tail: &Arc<Mutex<Vec<u8>>>) -> String {
    match tail.lock() {
        Ok(buf) => String::from_utf8_lossy(buf.as_slice()).to_string(),
        Err(_) => "stderr tail poisoned".to_owned(),
    }
}

/// Dedicated stderr drainer: exits on EOF (kill exits the child), keeps
/// only the last [`STDERR_TAIL_BYTES`] bytes for failure diagnostics.
fn drain_pipe(pipe: Option<ChildStderr>, tail: Arc<Mutex<Vec<u8>>>) {
    let Some(mut pipe) = pipe else { return };
    let _ = std::thread::Builder::new()
        .name("vlm-server-stderr".to_owned())
        .spawn(move || {
            let mut buf = [0u8; 512];
            loop {
                match pipe.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut t) = tail.lock() {
                            t.extend_from_slice(&buf[..n]);
                            let excess = t.len().saturating_sub(STDERR_TAIL_BYTES);
                            t.drain(..excess);
                        }
                    }
                }
            }
        });
}

fn free_port() -> Option<u16> {
    TcpListener::bind("127.0.0.1:0")
        .ok()?
        .local_addr()
        .ok()
        .map(|a| a.port())
}

fn wait_healthy(port: u16, deadline_secs: u64) -> ModelResult<()> {
    let start = Instant::now();
    loop {
        if health_ok(port) {
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(deadline_secs) {
            return Err(ModelError::Timeout(format!(
                "llama-server /health not ok within {deadline_secs}s"
            )));
        }
        std::thread::sleep(HEALTH_POLL);
    }
}

fn health_ok(port: u16) -> bool {
    matches!(
        http_request(port, "GET", "/health", None, Duration::from_secs(3)),
        Ok((200, ref body)) if body.windows(2).any(|w| w == b"ok")
    )
}

/// Minimal HTTP/1.1 one-shot client: `Connection: close`, bounded read
/// loop with deadline polling (WouldBlock/TimedOut keep cancellation
/// responsive instead of a silent blocking read).
fn http_request(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    deadline: Duration,
) -> ModelResult<(u16, Vec<u8>)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|e| ModelError::Runtime(format!("vlm connect: {e}")))?;
    let _ = stream.set_read_timeout(Some(READ_POLL));
    // Bounded write too: a wedged server must abort the request instead
    // of holding a 40+ MB base64 body write open forever.
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let head = match body {
        Some(b) => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            b.len()
        ),
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        ),
    };
    stream
        .write_all(head.as_bytes())
        .and_then(|()| match body {
            Some(b) => stream.write_all(b.as_bytes()),
            None => Ok(()),
        })
        .and_then(|()| stream.flush())
        .map_err(|e| ModelError::Runtime(format!("vlm write: {e}")))?;
    let start = Instant::now();
    let mut raw = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len().saturating_add(n) > MAX_WIRE_BYTES {
                    return Err(ModelError::ResourceLimit(format!(
                        "vlm wire > {MAX_WIRE_BYTES} bytes"
                    )));
                }
                raw.extend_from_slice(&chunk[..n]);
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if start.elapsed() >= deadline {
                    return Err(ModelError::Timeout(format!(
                        "vlm response exceeded {deadline:?}"
                    )));
                }
            }
            Err(e) => return Err(ModelError::Runtime(format!("vlm read: {e}"))),
        }
    }
    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> ModelResult<(u16, Vec<u8>)> {
    let head_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| ModelError::Corrupt("vlm http: no header terminator".into()))?;
    let (head, rest) = raw.split_at(head_end);
    let body = &rest[4..];
    let status_line: Vec<u8> = head.iter().copied().take_while(|&b| b != b'\r').collect();
    let status_line = std::str::from_utf8(&status_line)
        .map_err(|_| ModelError::Corrupt("vlm http: status line not utf8".into()))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| ModelError::Corrupt(format!("vlm http status: {status_line}")))?;
    let headers = String::from_utf8_lossy(head).to_ascii_lowercase();
    if headers.contains("transfer-encoding:") && headers.contains("chunked") {
        return chunked_decode(body, MAX_RESPONSE_BYTES).map(|b| (status, b));
    }
    if let Some(idx) = headers.find("content-length:") {
        let digits = headers[idx..]
            .split(['\r', '\n'])
            .next()
            .and_then(|l| l.strip_prefix("content-length:"))
            .map(str::trim)
            .ok_or_else(|| ModelError::Corrupt("vlm http: bad content-length".into()))?;
        let len: usize = digits
            .parse()
            .map_err(|_| ModelError::Corrupt("vlm http: bad content-length".into()))?;
        if len > MAX_RESPONSE_BYTES {
            return Err(ModelError::ResourceLimit(format!(
                "vlm http content-length {len} > {MAX_RESPONSE_BYTES}"
            )));
        }
        if body.len() < len {
            return Err(ModelError::Corrupt(
                "vlm http: truncated body vs content-length".into(),
            ));
        }
        return Ok((status, body[..len].to_vec()));
    }
    // Connection: close — the remainder is the body.
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(ModelError::ResourceLimit(format!(
            "vlm http body > {MAX_RESPONSE_BYTES} bytes"
        )));
    }
    Ok((status, body.to_vec()))
}

/// Hex-radix `chunked` size header line: `1000` or `1000;ext=…`.
fn parse_chunk_size(line: &str) -> ModelResult<usize> {
    usize::from_str_radix(line.split(';').next().unwrap_or("").trim(), 16)
        .map_err(|_| ModelError::Corrupt("vlm http: bad chunk size".into()))
}

fn chunked_decode(body: &[u8], cap: usize) -> ModelResult<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(cr) = body[pos..].iter().position(|&b| b == b'\r') else {
            return Err(ModelError::Corrupt("vlm http: truncated chunk size".into()));
        };
        let size_line = std::str::from_utf8(&body[pos..pos + cr])
            .map_err(|_| ModelError::Corrupt("vlm http: chunk size not utf8".into()))?;
        let size = parse_chunk_size(size_line)?;
        if size == 0 {
            return Ok(out);
        }
        if out.len() + size > cap {
            return Err(ModelError::ResourceLimit(format!(
                "vlm http: chunked body > {cap}"
            )));
        }
        pos += cr + 2; // skip \r\n after the size line
        if body.len() < pos + size {
            return Err(ModelError::Corrupt("vlm http: truncated chunk data".into()));
        }
        out.extend_from_slice(&body[pos..pos + size]);
        pos += size;
        if body.len() < pos + 2 || &body[pos..pos + 2] != b"\r\n" {
            return Err(ModelError::Corrupt(
                "vlm http: missing chunk terminator".into(),
            ));
        }
        pos += 2;
    }
}

/// Minimal base64 (standard alphabet, RFC 4648; server input only).
fn to_base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

// --- OpenAI response shape ---

#[derive(Deserialize)]
struct ChatCompletions {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Deserialize)]
struct ChatMessage {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
}

fn extract_caption(resp: &[u8]) -> ModelResult<String> {
    let parsed: ChatCompletions = serde_json::from_slice(resp)
        .map_err(|e| ModelError::Corrupt(format!("vlm response json: {e}")))?;
    let msg = parsed
        .choices
        .into_iter()
        .next()
        .map(|c| c.message)
        .ok_or_else(|| ModelError::Corrupt("vlm response: no choices".into()))?;
    let content = msg.content.unwrap_or_default().trim().to_owned();
    if content.is_empty() {
        if msg.reasoning_content.is_some() {
            // Fail loud: ADR-MODEL-005 §6c requires the thinking path off.
            return Err(ModelError::Unsupported(
                "vlm thinking path active; enable_thinking=false not honored".into(),
            ));
        }
        return Err(ModelError::Corrupt("vlm response: empty content".into()));
    }
    if content.len() > 64 * 1024 {
        return Err(ModelError::ResourceLimit("vlm caption > 64KiB".into()));
    }
    Ok(content)
}

/// Operator-visible caption floor: after the prompt echo is stripped, a
/// shorter answer is template noise (greedy engines stall on the header),
/// not a description worth indexing.
pub const MIN_CAPTION_CHARS: usize = 4;

/// Degenerate-loop detector bounds (character units, not bytes).
const REPEAT_UNIT_MIN_CHARS: usize = 2;
const REPEAT_UNIT_MAX_CHARS: usize = 24;
const REPEAT_MIN_COUNT: usize = 6;
const REPEAT_MIN_TOTAL_CHARS: usize = 64;
/// Only the head of a (bounded) answer is scanned. A decode loop that has
/// not fired after this many characters is not the pathology this guards,
/// and the cap keeps the scan linear in practice.
const REPEAT_SCAN_CHARS: usize = 8192;
/// More prompt echoes than this is a runaway template, not a preamble.
const MAX_ECHO_STRIPS: usize = 8;

/// Cleans one raw VLM answer into indexable caption text (KI-CAP-1).
///
/// Observed pathology (2026-11-11): the elected Qwen3.5 build sometimes
/// (a) echoes the operator prompt — once or repeatedly — before the real
/// description, and (b) falls into a greedy decode loop that emits the
/// same n-gram dozens of times. Either shape would otherwise be stored as
/// content-index body text and pollute lexical/vector recall.
///
/// Returns the trimmed caption, or an empty string when nothing indexable
/// remains (echo-only, runaway echo, degenerate loop, header-only noise).
/// Never panics; `raw` is already bounded by [`MAX_RESPONSE_BYTES`].
pub fn sanitize_caption(raw: &str, prompt: &str) -> String {
    let mut rest = raw.trim();
    if rest.is_empty() {
        return String::new();
    }
    let prompt = prompt.trim();
    // The instruction label is everything before the first colon; models
    // echo either the whole prompt or just the label plus a separator.
    let label = prompt
        .split([':', '\u{FF1A}'])
        .next()
        .unwrap_or(prompt)
        .trim();
    let full_echo = if prompt.chars().count() >= MIN_CAPTION_CHARS {
        prompt
    } else {
        ""
    };
    let label_echo = if label.chars().count() >= MIN_CAPTION_CHARS {
        label
    } else {
        ""
    };

    let mut stripped = 0usize;
    loop {
        let next = if !full_echo.is_empty() && rest.starts_with(full_echo) {
            &rest[full_echo.len()..]
        } else if !label_echo.is_empty() && rest.starts_with(label_echo) {
            &rest[label_echo.len()..]
        } else {
            break;
        };
        rest = strip_leading_caption_separators(next);
        stripped += 1;
        if stripped > MAX_ECHO_STRIPS {
            return String::new();
        }
    }

    // The model may echo a *middle* clause of the prompt rather than the
    // label: "可辨认的主体与动作：<caption>" at the head, or a
    // truncated "<caption>可辨认的2–4项细节" at the tail. Both are
    // instruction residue, never description, and must not reach the content
    // index (KI-2026-11-21-10).
    rest = strip_prompt_clause_residue(rest, prompt);

    // An echo that survives after the preamble (or that alternates with
    // fragments) means the template looped; the text is not a caption.
    if !full_echo.is_empty() && rest.contains(full_echo) {
        return String::new();
    }
    if !label_echo.is_empty() {
        let mut colonized = String::with_capacity(label_echo.len() + 3);
        for colon in ['\u{FF1A}', ':'] {
            colonized.clear();
            colonized.push_str(label_echo);
            colonized.push(colon);
            if rest.contains(colonized.as_str()) {
                return String::new();
            }
        }
    }

    let rest = rest.trim();
    if rest.chars().count() < MIN_CAPTION_CHARS {
        return String::new();
    }
    if is_degenerate_repetition(rest) {
        return String::new();
    }
    rest.to_owned()
}

/// Strips the punctuation a model puts between a prompt echo and its
/// answer. Only the leading edge is touched, so a caption's own trailing
/// punctuation survives.
fn strip_leading_caption_separators(text: &str) -> &str {
    text.trim_start_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ':' | '\u{FF1A}'
                    | ','
                    | '\u{FF0C}'
                    | '.'
                    | '\u{3002}'
                    | '\u{3001}'
                    | ';'
                    | '\u{FF1B}'
                    | '-'
                    | '\u{2014}'
            )
    })
}

/// Prompt-clause fragment scan bounds. Fragments shorter than
/// [`MIN_PROMPT_RESIDUE_CHARS`] are ordinary caption vocabulary ("颜色",
/// "数量"); matching them would delete real description. `RESIDUE_EDGE_CHARS`
/// bounds the trailing scan so a corrupt or oversized answer cannot make
/// sanitizing quadratic, and `MAX_TRAILING_RESIDUE_CHARS` refuses to treat a
/// long interior prompt echo as a tail fragment (that shape stays fail-closed
/// as an empty caption).
const MIN_PROMPT_RESIDUE_CHARS: usize = 5;
const MAX_PROMPT_RESIDUE_CHARS: usize = 24;
const MAX_PROMPT_CLAUSES: usize = 64;
const RESIDUE_EDGE_CHARS: usize = 256;
const MAX_TRAILING_RESIDUE_CHARS: usize = 32;

/// Splits the operator prompt into the fragments a model can echo on its
/// own. Bounded: an operator prompt is a few sentences, but the cap keeps
/// sanitizing independent of configuration size.
fn prompt_clauses(prompt: &str) -> Vec<&str> {
    prompt
        .split([
            ':', '\u{FF1A}', ',', '\u{FF0C}', ';', '\u{FF1B}', '。', '\u{3002}',
        ])
        .map(str::trim)
        .filter(|clause| !clause.is_empty())
        .take(MAX_PROMPT_CLAUSES)
        .collect()
}

/// Strips prompt-clause residue from the edges of an answer. Interior
/// occurrences are left to the caller's runaway-template checks: truncating
/// there would discard a real description that merely quotes a prompt word.
fn strip_prompt_clause_residue<'a>(text: &'a str, prompt: &str) -> &'a str {
    let clauses = prompt_clauses(prompt);
    let mut rest = text;
    // Leading ("<fragment>：<caption>"), repeated so clause chains converge.
    for _ in 0..MAX_ECHO_STRIPS {
        match clauses
            .iter()
            .find_map(|clause| strip_clause_prefix_once(rest, clause))
        {
            Some(after) => rest = after,
            None => break,
        }
    }
    // Trailing ("<caption><fragment>"). Only the last few characters are
    // inspected; a full prompt echo is not residue and must fail closed.
    let chars = rest.chars().count();
    let tail_chars = chars.min(RESIDUE_EDGE_CHARS);
    if tail_chars == 0 {
        return rest.trim();
    }
    let tail_start = rest
        .char_indices()
        .nth(chars - tail_chars)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let tail = &rest[tail_start..];
    let mut cut = tail.len();
    for clause in &clauses {
        let clause_chars: Vec<char> = clause.chars().collect();
        let max = MAX_PROMPT_RESIDUE_CHARS.min(clause_chars.len());
        for len in MIN_PROMPT_RESIDUE_CHARS..=max {
            let fragment: String = clause_chars[clause_chars.len() - len..].iter().collect();
            if let Some(pos) = tail.find(fragment.as_str()) {
                if tail[pos..].chars().count() > MAX_TRAILING_RESIDUE_CHARS {
                    continue;
                }
                let boundary = clause_boundary_before(tail, pos);
                let candidate = if boundary > 0 { boundary } else { pos };
                if candidate < cut {
                    cut = candidate;
                }
            }
        }
    }
    let trimmed = if cut < tail.len() { &tail[..cut] } else { rest };
    trimmed.trim()
}

/// Byte index just after the last sentence/clause separator before `pos`.
/// Residue usually starts a fresh clause, so cutting here keeps the caption's
/// own punctuation and drops the partial clause head the suffix match missed.
fn clause_boundary_before(text: &str, pos: usize) -> usize {
    let mut cut = 0usize;
    for (i, ch) in text[..pos].char_indices() {
        if matches!(
            ch,
            '。' | '！' | '？' | '；' | '，' | '.' | '!' | '?' | ';' | ','
        ) {
            cut = i + ch.len_utf8();
        }
    }
    cut
}

/// Matches one prompt clause at the head of `text`, allowing the model to
/// drop the instruction verb ("先写") or stop mid-clause. Returns the
/// remainder after the fragment and its separators.
fn strip_clause_prefix_once<'a>(text: &'a str, clause: &str) -> Option<&'a str> {
    let clause_chars: Vec<char> = clause.chars().collect();
    let clause_len = clause_chars.len();
    if clause_len >= MIN_PROMPT_RESIDUE_CHARS && text.starts_with(clause) {
        let after = strip_leading_caption_separators(&text[clause.len()..]);
        if after.len() != text.len() {
            return Some(after);
        }
    }
    let max = clause_len.min(MAX_PROMPT_RESIDUE_CHARS);
    for len in (MIN_PROMPT_RESIDUE_CHARS..=max).rev() {
        let fragment: String = clause_chars[clause_len - len..].iter().collect();
        if let Some(after) = text.strip_prefix(fragment.as_str()) {
            let after = strip_leading_caption_separators(after);
            if after.len() != text.len() {
                return Some(after);
            }
        }
    }
    None
}

/// True when one short unit repeats consecutively at least
/// [`REPEAT_MIN_COUNT`] times and covers at least
/// [`REPEAT_MIN_TOTAL_CHARS`] characters. That shape is a greedy decode
/// loop; ordinary prose (even a deliberately repeated phrase) does not
/// reach both thresholds.
fn is_degenerate_repetition(text: &str) -> bool {
    let chars: Vec<char> = text.chars().take(REPEAT_SCAN_CHARS).collect();
    let n = chars.len();
    for start in 0..n {
        let max_unit = REPEAT_UNIT_MAX_CHARS.min((n - start) / 2);
        for unit in REPEAT_UNIT_MIN_CHARS..=max_unit {
            let head = &chars[start..start + unit];
            if head != &chars[start + unit..start + 2 * unit] {
                continue;
            }
            let mut count = 2usize;
            let mut pos = start + 2 * unit;
            while pos + unit <= n && head == &chars[pos..pos + unit] {
                count += 1;
                pos += unit;
            }
            if count >= REPEAT_MIN_COUNT && count.saturating_mul(unit) >= REPEAT_MIN_TOTAL_CHARS {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- base64 ---

    #[test]
    fn base64_empty_is_empty() {
        assert_eq!(to_base64(b""), "");
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(to_base64(b"f"), "Zg==");
        assert_eq!(to_base64(b"fo"), "Zm8=");
        assert_eq!(to_base64(b"foo"), "Zm9v");
        assert_eq!(to_base64(b"foob"), "Zm9vYg==");
        assert_eq!(to_base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(to_base64(b"foobar"), "Zm9vYmFy");
    }

    // --- chunk size ---

    #[test]
    fn chunk_size_plain_ext_and_reject() {
        assert_eq!(parse_chunk_size("A").unwrap(), 10);
        assert_eq!(parse_chunk_size("ff").unwrap(), 255);
        assert_eq!(parse_chunk_size("10;ext=1").unwrap(), 16);
        assert!(matches!(
            parse_chunk_size("zz"),
            Err(ModelError::Corrupt(_))
        ));
    }

    // --- chunked decode ---

    fn chunk_frame(frames: &[(usize, &[u8])]) -> Vec<u8> {
        let mut v = Vec::new();
        for (size, data) in frames {
            v.extend_from_slice(format!("{size:x}\r\n").as_bytes());
            v.extend_from_slice(data);
            v.extend_from_slice(b"\r\n");
        }
        v.extend_from_slice(b"0\r\n\r\n");
        v
    }

    #[test]
    fn chunked_single_multi_and_empty_frames_ok() {
        assert_eq!(
            chunked_decode(&chunk_frame(&[(3, b"abc")]), 16).unwrap(),
            b"abc"
        );
        let multi = chunk_frame(&[(2, b"ab"), (1, b"c")]);
        assert_eq!(chunked_decode(&multi, 16).unwrap(), b"abc");
        assert_eq!(chunked_decode(b"0\r\n\r\n", 16).unwrap(), b"");
    }

    #[test]
    fn chunked_rejects_truncated_oversize_badsize_framing() {
        let full = chunk_frame(&[(3, b"abc")]);
        assert!(matches!(
            chunked_decode(&full[..full.len() - 5], 16),
            Err(ModelError::Corrupt(_))
        ));
        assert!(matches!(
            chunked_decode(&chunk_frame(&[(9, b"abc")]), 4),
            Err(ModelError::ResourceLimit(_))
        ));
        assert!(matches!(
            chunked_decode(b"zz\r\nabc\r\n0\r\n\r\n", 16),
            Err(ModelError::Corrupt(_))
        ));
        // Declared size longer than the data breaks the terminator.
        assert!(matches!(
            chunked_decode(&chunk_frame(&[(3, b"abcd")]), 64),
            Err(ModelError::Corrupt(_))
        ));
        // Missing terminator between size line and data is corrupt too.
        assert!(matches!(
            chunked_decode(b"3\rabc\r\n0\r\n\r\n", 16),
            Err(ModelError::Corrupt(_))
        ));
    }

    // --- http parse ---

    fn http_frame(status_line: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
        let mut v = Vec::from(status_line.as_bytes());
        v.extend_from_slice(b"\r\n");
        for (k, val) in headers {
            v.extend_from_slice(format!("{k}: {val}\r\n").as_bytes());
        }
        v.extend_from_slice(b"\r\n");
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn http_content_length_ok_truncated_bound() {
        let ok = http_frame("HTTP/1.1 200 OK", &[("Content-Length", "3")], b"abc");
        assert_eq!(parse_http_response(&ok).unwrap(), (200, b"abc".to_vec()));
        let truncated = http_frame("HTTP/1.1 200 OK", &[("Content-Length", "9")], b"abc");
        assert!(matches!(
            parse_http_response(&truncated),
            Err(ModelError::Corrupt(_))
        ));
        let over = http_frame("HTTP/1.1 200 OK", &[("Content-Length", "2097153")], b"abc");
        assert!(matches!(
            parse_http_response(&over),
            Err(ModelError::ResourceLimit(_))
        ));
    }

    #[test]
    fn http_chunked_ok_and_error_status_passes_through() {
        let chunked = http_frame(
            "HTTP/1.1 200 OK",
            &[("Transfer-Encoding", "chunked")],
            &chunk_frame(&[(2, b"hi")]),
        );
        assert_eq!(
            parse_http_response(&chunked).unwrap(),
            (200, b"hi".to_vec())
        );
        let err = http_frame(
            "HTTP/1.1 500 Oops",
            &[("Content-Length", "7")],
            b"everything",
        );
        assert_eq!(
            parse_http_response(&err).unwrap(),
            (500, b"everyth".to_vec())
        );
    }

    #[test]
    fn http_missing_terminator_is_corrupt() {
        assert!(matches!(
            parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 0"),
            Err(ModelError::Corrupt(_))
        ));
    }

    #[test]
    fn http_chunked_data_over_cap_is_resource_limit() {
        let size = MAX_RESPONSE_BYTES + 1;
        let mut wire = http_frame("HTTP/1.1 200 OK", &[("Transfer-Encoding", "chunked")], &[]);
        wire.extend_from_slice(format!("{size:x}\r\n").as_bytes());
        wire.extend_from_slice(&[0u8; 16]);
        wire.extend_from_slice(b"\r\n0\r\n\r\n");
        assert!(matches!(
            parse_http_response(&wire),
            Err(ModelError::ResourceLimit(_))
        ));
    }

    // --- caption extraction ---

    const ZEBRA_OK: &[u8] =
        br#"{"choices":[{"message":{"role":"assistant","content":"A zebra on gravel.\n"}}]}"#;

    #[test]
    fn caption_ok_trims_content() {
        assert_eq!(extract_caption(ZEBRA_OK).unwrap(), "A zebra on gravel.");
    }

    #[test]
    fn caption_missing_content_field_is_empty_content() {
        let body = br#"{"choices":[{"message":{"role":"assistant"}}]}"#;
        assert!(matches!(extract_caption(body), Err(ModelError::Corrupt(_))));
    }

    #[test]
    fn caption_reasoning_only_fails_loud() {
        let body = br#"{"choices":[{"message":{"content":"","reasoning_content":"thought"}}]}"#;
        assert!(matches!(
            extract_caption(body),
            Err(ModelError::Unsupported(_))
        ));
    }

    #[test]
    fn caption_garbage_and_no_choices_corrupt() {
        assert!(matches!(
            extract_caption(b"not json"),
            Err(ModelError::Corrupt(_))
        ));
        assert!(matches!(
            extract_caption(br#"{"choices":[]}"#),
            Err(ModelError::Corrupt(_))
        ));
    }

    // --- caption sanitization (KI-CAP-1) ---

    const CAPTION_TEXT: &str = "一只橘猫趴在窗台上，窗外正在下雨。";

    #[test]
    fn caption_sanitize_strips_full_prompt_echo() {
        let raw = format!("{DEFAULT_CAPTION_PROMPT}{CAPTION_TEXT}");
        assert_eq!(sanitize_caption(&raw, DEFAULT_CAPTION_PROMPT), CAPTION_TEXT);
    }

    #[test]
    fn caption_sanitize_strips_label_only_echo() {
        let raw = format!("为搜索索引客观描述画面：{CAPTION_TEXT}");
        assert_eq!(sanitize_caption(&raw, DEFAULT_CAPTION_PROMPT), CAPTION_TEXT);
    }

    #[test]
    fn caption_sanitize_strips_repeated_echo() {
        let raw = format!(
            "为搜索索引客观描述画面：为搜索索引客观描述画面：为搜索索引客观描述画面：{CAPTION_TEXT}"
        );
        assert_eq!(sanitize_caption(&raw, DEFAULT_CAPTION_PROMPT), CAPTION_TEXT);
    }

    #[test]
    fn caption_sanitize_echo_only_is_empty() {
        let raw = format!("{DEFAULT_CAPTION_PROMPT}\u{FF1A}");
        assert_eq!(sanitize_caption(&raw, DEFAULT_CAPTION_PROMPT), "");
    }

    #[test]
    fn caption_sanitize_rejects_degenerate_ngram_loop() {
        let looped = "搜索索引的".repeat(20);
        assert_eq!(sanitize_caption(&looped, DEFAULT_CAPTION_PROMPT), "");
        let with_tail = format!("{CAPTION_TEXT}{}", "一只橘猫".repeat(20));
        assert_eq!(sanitize_caption(&with_tail, DEFAULT_CAPTION_PROMPT), "");
    }

    #[test]
    fn caption_sanitize_keeps_ordinary_prose_with_repeated_phrases() {
        let text = "桌上有两杯水，一杯水是热的，另一杯水是冷的，杯子旁边放着一把钥匙。";
        assert_eq!(sanitize_caption(text, DEFAULT_CAPTION_PROMPT), text);
    }

    #[test]
    fn caption_sanitize_repeat_needs_both_count_and_total() {
        // 11 chars x 5 = 55 chars: below the 64-char floor, kept.
        let unit = "一只橘猫趴在窗台上看雨";
        let five = unit.repeat(5);
        assert_eq!(sanitize_caption(&five, DEFAULT_CAPTION_PROMPT), five);
        // 11 x 6 = 66 and six consecutive units: degenerate.
        let six = unit.repeat(6);
        assert_eq!(sanitize_caption(&six, DEFAULT_CAPTION_PROMPT), "");
    }

    #[test]
    fn caption_sanitize_rejects_echo_in_the_middle() {
        let raw = format!("一张桌子。{DEFAULT_CAPTION_PROMPT}一只狗。");
        assert_eq!(sanitize_caption(&raw, DEFAULT_CAPTION_PROMPT), "");
    }

    #[test]
    fn caption_sanitize_handles_custom_prompt_without_colon() {
        let prompt = "描述这张图片的主体和动作";
        let raw = format!("{prompt}{CAPTION_TEXT}");
        assert_eq!(sanitize_caption(&raw, prompt), CAPTION_TEXT);
    }

    #[test]
    fn caption_sanitize_short_and_empty_inputs() {
        assert_eq!(sanitize_caption("", DEFAULT_CAPTION_PROMPT), "");
        assert_eq!(sanitize_caption("   \n\t ", DEFAULT_CAPTION_PROMPT), "");
        assert_eq!(
            sanitize_caption("\u{FF1A}\u{3002}", DEFAULT_CAPTION_PROMPT),
            ""
        );
        assert_eq!(sanitize_caption("多", DEFAULT_CAPTION_PROMPT), "");
    }

    #[test]
    fn caption_sanitize_preserves_unicode_and_never_grows() {
        let text = "👩‍👩‍👧 一家人在草地上合影，背景是蓝色天空。";
        let out = sanitize_caption(text, DEFAULT_CAPTION_PROMPT);
        assert_eq!(out, text);
        assert!(out.len() <= text.len());
    }

    #[test]
    fn caption_sanitize_strips_leading_clause_fragment() {
        let raw = "可辨认的主体与动作：晾衣架上挂着多色衣物。";
        assert_eq!(
            sanitize_caption(raw, DEFAULT_CAPTION_PROMPT),
            "晾衣架上挂着多色衣物。"
        );
    }

    #[test]
    fn caption_sanitize_strips_leading_clause_with_instruction_verb() {
        let raw = "先写可辨认的主体与动作：一只橘猫趴在窗台上。";
        assert_eq!(
            sanitize_caption(raw, DEFAULT_CAPTION_PROMPT),
            "一只橘猫趴在窗台上。"
        );
    }

    #[test]
    fn caption_sanitize_truncates_trailing_clause_residue() {
        let raw = "一只橘猫趴在窗台上，窗外正在下雨。可辨认的2–4项细节";
        assert_eq!(sanitize_caption(raw, DEFAULT_CAPTION_PROMPT), CAPTION_TEXT);
    }

    #[test]
    fn caption_sanitize_keeps_short_prompt_words() {
        let text = "桌上有两只杯子，颜色是蓝色，背景是墙。";
        assert_eq!(sanitize_caption(text, DEFAULT_CAPTION_PROMPT), text);
    }

    #[test]
    fn caption_sanitize_trailing_residue_leaving_too_little_is_empty() {
        let raw = "猫。可辨认的2–4项细节";
        assert_eq!(sanitize_caption(raw, DEFAULT_CAPTION_PROMPT), "");
    }

    // --- request body shape (§6c hard constraint) ---

    #[test]
    fn chat_body_pins_thinking_off_and_stream_off() {
        let body = llama_chat_body(48, "f00d", "What is it?");
        assert_eq!(body["stream"], serde_json::json!(false));
        assert_eq!(body["temperature"], serde_json::json!(0.0));
        assert_eq!(
            body["chat_template_kwargs"]["enable_thinking"],
            serde_json::json!(false)
        );
        assert_eq!(body["max_tokens"], serde_json::json!(48));
        assert_eq!(body["messages"][0]["role"], serde_json::json!("user"));
        assert_eq!(
            body["messages"][0]["content"][0]["image_url"]["url"],
            serde_json::json!("data:image/jpeg;base64,f00d")
        );
    }

    // --- server argv (memory bounds are part of the lane contract) ---

    #[test]
    fn default_threads_stay_inside_the_background_cpu_budget() {
        // ADR-MODEL-005 section 6d: the deep-vision lane is a background lane.
        // Its elected default must stay inside 2..=4 threads so a photo backlog
        // can never monopolise a machine the user is typing on.
        let cfg = LlamaServerConfig::default();
        assert!(
            (2..=4).contains(&cfg.threads),
            "default threads {} outside the 2..=4 background budget",
            cfg.threads
        );
    }

    #[test]
    fn server_args_pin_config_and_memory_bounds() {
        let cfg = LlamaServerConfig {
            model: PathBuf::from("model.gguf"),
            mmproj: PathBuf::from("mmproj.gguf"),
            ..Default::default()
        };
        let args = server_args(&cfg, 1234);
        let joined = args
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("-m model.gguf"));
        assert!(joined.contains("--mmproj mmproj.gguf"));
        assert!(joined.contains("--port 1234"));
        assert!(joined.contains("--host 127.0.0.1"));
        assert!(joined.contains("-t 4"));
        assert!(
            joined.contains("--threads-batch 4"),
            "prefill must not outgrow the pinned decode budget"
        );
        assert!(joined.contains("-c 8192"));
        assert!(joined.contains("--no-webui"));
        assert!(joined.contains("-np 1"), "one slot bounds KV memory");
        assert!(joined.contains("--threads-http 1"));
        assert!(
            joined.contains("--ctx-checkpoints 0"),
            "context checkpoints retain one KV copy per distinct photo"
        );
        assert!(
            joined.contains("--cache-ram 0"),
            "the 8 GiB default prompt cache grows per distinct photo"
        );
        assert_eq!(args.iter().filter(|a| *a == "-np").count(), 1);
    }

    #[test]
    fn server_command_bounds_the_openmp_pool_to_the_pinned_threads() {
        let cfg = LlamaServerConfig {
            model: PathBuf::from("model.gguf"),
            mmproj: PathBuf::from("mmproj.gguf"),
            threads: 3,
            ..Default::default()
        };
        let cmd = server_command(&cfg, 7777);
        let envs: Vec<(String, Option<String>)> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(
            envs,
            vec![("OMP_NUM_THREADS".to_owned(), Some("3".to_owned()))],
            "the child environment sets exactly the OpenMP bound"
        );
        let joined = server_args(&cfg, 7777)
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(joined.contains("-t 3"));
        assert!(joined.contains("--threads-batch 3"));
    }

    #[cfg(windows)]
    #[test]
    fn server_args_preserve_non_utf8_model_path() {
        use std::os::windows::ffi::OsStringExt;

        // An unpaired surrogate is legal in a Windows path but cannot be
        // represented in UTF-8; `Path::display()` would replace it.
        let model = OsString::from_wide(&[0x006d, 0xD800, 0x002e]);
        let cfg = LlamaServerConfig {
            model: PathBuf::from(model.clone()),
            mmproj: PathBuf::from("mmproj.gguf"),
            ..Default::default()
        };
        let args = server_args(&cfg, 1);
        assert_eq!(args[1], model, "model path reaches the child unmodified");
    }

    // --- config validation ---

    fn file_like_cfg() -> LlamaServerConfig {
        let mut cfg = LlamaServerConfig::default();
        let marker = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        cfg.exe = marker.clone();
        cfg.model = marker;
        cfg.mmproj = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
        cfg
    }

    #[test]
    fn config_validate_paths_and_bounds() {
        assert!(matches!(
            LlamaServerConfig::default().validate(),
            Err(ModelError::NotFound(_))
        ));
        let mut cfg = file_like_cfg();
        assert!(cfg.validate().is_ok());
        for threads in [0, MAX_SERVER_THREADS + 1] {
            cfg.threads = threads;
            assert!(matches!(cfg.validate(), Err(ModelError::ResourceLimit(_))));
        }
        cfg.threads = 1;
        for ctx in [MIN_CTX_TOKENS - 1, MAX_CTX_TOKENS + 1] {
            cfg.ctx_tokens = ctx;
            assert!(matches!(cfg.validate(), Err(ModelError::ResourceLimit(_))));
        }
        cfg.ctx_tokens = 8192;
        cfg.max_new_tokens = 0;
        assert!(matches!(cfg.validate(), Err(ModelError::ResourceLimit(_))));
        cfg.max_new_tokens = MAX_NEW_TOKENS_CAP;
        assert!(cfg.validate().is_ok());
        cfg.max_new_tokens = MAX_NEW_TOKENS_CAP + 1;
        assert!(matches!(cfg.validate(), Err(ModelError::ResourceLimit(_))));
        cfg.max_new_tokens = 1;
        assert!(cfg.validate().is_ok());
        cfg.startup_deadline_secs = 0;
        assert!(matches!(cfg.validate(), Err(ModelError::Unsupported(_))));
    }

    // --- describe input bounds (validation before any spawn/io) ---

    #[test]
    fn describe_bounds_reject_before_server_touch() {
        let cfg = file_like_cfg();
        let mut d: Box<dyn VlmDescriber> = Box::new(LlamaServerDescriber {
            child: None,
            port: 1,
            cfg: cfg.clone(),
        });
        assert!(matches!(
            d.describe(b"", "p"),
            Err(ModelError::Unsupported(_))
        ));
        let big = vec![0u8; MAX_IMAGE_BYTES + 1];
        assert!(matches!(
            d.describe(&big, "p"),
            Err(ModelError::ResourceLimit(_))
        ));
        assert!(matches!(
            d.describe(b"x", ""),
            Err(ModelError::Unsupported(_))
        ));
        let big_prompt = " ".repeat(MAX_PROMPT_BYTES + 1);
        assert!(matches!(
            d.describe(b"x", &big_prompt),
            Err(ModelError::ResourceLimit(_))
        ));
        // child: None short-circuits before any bound work.
        assert!(matches!(d.describe(b"x", "p"), Err(ModelError::Runtime(_))));
        let ready = d.ready();
        assert!(!ready, "no server on port 1");
    }

    #[test]
    fn open_vlm_reports_spawn_or_startup_failure_without_hanging() {
        let mut cfg = file_like_cfg();
        cfg.exe = std::env::current_exe().expect("test executable exists");
        cfg.startup_deadline_secs = 1;
        let Err(err) = open_vlm(VlmEngineKind::LlamaServer(cfg)) else {
            panic!("non-llama-server executable must fail to open the VLM lane");
        };
        assert!(matches!(err, ModelError::Runtime(_)));
        let message = err.to_string();
        assert!(
            message.contains("spawn") || message.contains("startup failed"),
            "unexpected vlm open failure: {message}"
        );
    }

    #[test]
    fn tail_snapshot_is_lossy_and_poison_safe() {
        let tail = Arc::new(Mutex::new(Vec::from("stderr 你好".as_bytes())));
        assert_eq!(tail_snapshot(&tail), "stderr 你好");

        let poisoned = Arc::new(Mutex::new(Vec::<u8>::new()));
        let worker = {
            let tail = Arc::clone(&poisoned);
            std::thread::spawn(move || {
                let _guard = tail.lock().unwrap();
                panic!("poison stderr tail");
            })
        };
        let _ = worker.join();
        assert_eq!(tail_snapshot(&poisoned), "stderr tail poisoned");
    }
}
