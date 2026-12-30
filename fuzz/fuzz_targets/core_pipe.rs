//! Both ends of the pipe between the window and the core: requests going in, snapshots coming out.

#![no_main]

use cs_ipc::core::{Ask, SNAPSHOT, Snapshot};
use cs_ipc::rpc::{Message, code};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    match Message::parse(text) {
        Ok(Message::Request { method, params, .. }) => match Ask::from_request(&method, params) {
            Ok(ask) => {
                if let Ask::SetLight { set, .. } = &ask {
                    assert!(set.get().color.is_none() || set.get().kelvin.is_none());
                }
                let Message::Request { method, params, .. } = ask.clone().into_request(1) else {
                    panic!("a request is written as a request");
                };
                assert_eq!(Ask::from_request(&method, params), Ok(ask));
            }
            Err(error) => assert!(error.code == code::METHOD_NOT_FOUND || error.code == code::INVALID_PARAMS, "{error}"),
        },
        Ok(Message::Notification { method, params }) if method == SNAPSHOT => {
            let Ok(snapshot) = serde_json::from_value::<Snapshot>(params) else { return };
            let written = serde_json::to_value(&snapshot).expect("a snapshot can be written");
            let again: Snapshot = serde_json::from_value(written).expect("what we write, we can read");
            assert_eq!(again, snapshot);
        }
        _ => {}
    }
});
