//! What today's C# service sends to the app, one line.

#![no_main]

use control_spawn_fuzz::has_fraction;
use cs_ipc::app::FromService;
use libfuzzer_sys::fuzz_target;
use serde_json::json;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok(message) = FromService::parse(text) else { return };
    let written = match &message {
        FromService::State(state) => state.clone(),
        FromService::Response(response) => {
            let mut value = serde_json::to_value(response).expect("a response can be written");
            value["type"] = json!("response");
            value
        }
    };
    let again = FromService::parse(&written.to_string()).expect("what was read, written again, is read");
    if !has_fraction(&written) {
        assert_eq!(again, message);
    }
});
