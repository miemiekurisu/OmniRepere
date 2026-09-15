pub mod client;
pub mod codec;
pub mod messages;
pub mod server;
#[cfg(windows)]
pub mod win_sec;

pub use client::Connection;
pub use codec::{IpcError, MAX_PAYLOAD_LEN, PROTOCOL_MAJOR, PROTOCOL_MINOR};
pub use messages::{
    IndexAction, IndexStatus, MAX_STREAM_FRAMES, Request, RequestValidationError, Response,
    RootInfo, RootStatus, SearchHit, StreamPhase,
};
pub use server::{MAX_CONNECTIONS, ServerShutdown, serve_forever, serve_until};
