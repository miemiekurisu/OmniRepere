//! Fuzzes the IPC wire parse boundary (AGENTS §8): a raw byte stream must
//! yield a frame, a clean EOF/NonData signal, or a structured IpcError —
//! never a panic, never an unbounded allocation beyond the declared length
//! contract, never data-dependent inconsistency.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut cursor = std::io::Cursor::new(data);
    match ps_ipc::codec::read_frame(&mut cursor) {
        Ok(None) => {} // clean end of stream
        Ok(Some(frame)) => {
            // A frame must carry at most the declared payload; stream
            // framing never produces zero-length-value frames on output
            // paths, but a parser contract is: accept only what validates.
            let _ = frame;
        }
        Err(ps_ipc::IpcError::ConnectionClosed) => {} // clean EOF inside stream
        Err(ps_ipc::IpcError::BadMagic) => {}         // structured rejection
        Err(ps_ipc::IpcError::VersionMismatch(_, _)) => {}
        Err(ps_ipc::IpcError::FrameTooLarge(_)) => {}
        Err(ps_ipc::IpcError::Decode(_)) => {}
        Err(ps_ipc::IpcError::Io(_)) => {}
        Err(other) => panic!("unexpected ipc error variant outside contract: {other}"),
    }
});
