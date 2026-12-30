//! One JSON-RPC line, as read on the plugin, core and guardian pipes.

#![no_main]

use std::mem::discriminant;

use control_spawn_fuzz::has_fraction;
use cs_ipc::line::{self, MAX_LINE};
use cs_ipc::rpc::Message;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let message = match Message::parse(text) {
        Ok(message) => message,
        Err(bad) => {
            // The answer to a bad line has to fit down the pipe too.
            assert!(line::encode(&Message::Reply { id: 0, result: Err(bad.to_error()) }).is_ok());
            return;
        }
    };
    let written = serde_json::to_string(&message).expect("what was read can be written");
    assert!(!written.contains('\n'));
    let again = Message::parse(&written).expect("what we write, we can read");
    let payload = match &message {
        Message::Request { params, .. } | Message::Notification { params, .. } => {
            assert!(params.is_object());
            Some(params)
        }
        Message::Reply { result, .. } => result.as_ref().ok(),
    };
    if payload.is_some_and(has_fraction) {
        assert_eq!(discriminant(&again), discriminant(&message));
    } else {
        assert_eq!(again, message);
    }
    // Numbers can grow when written, so a message may be too long to send on. One that is sent is one line.
    if let Ok(bytes) = line::encode(&message) {
        assert!(bytes.len() <= MAX_LINE + 1);
        assert_eq!(bytes.iter().position(|b| *b == b'\n'), Some(bytes.len() - 1));
    }
});
