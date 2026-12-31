//! The one request to the guardian that could change a fan: the parameters of `fans.setMode`. These are only message
//! shapes. Nothing here reads or drives a fan.

#![no_main]

use cs_ipc::guardian::{Cause, SetMode};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(asked) = serde_json::from_slice::<SetMode>(data) else { return };
    // Fan rule 9.
    match &asked.cause {
        Cause::User {} | Cause::Scene { .. } => assert!(asked.cause.may_change_fans()),
        Cause::Rule { rule } => {
            assert_eq!(asked.cause.may_change_fans(), ["lock", "game", "night"].contains(&rule.as_str()));
        }
        Cause::Plugin { .. } => assert!(!asked.cause.may_change_fans()),
    }
    let written = serde_json::to_string(&asked).expect("a request can be written");
    assert_eq!(serde_json::from_str::<SetMode>(&written).expect("what we write, we can read"), asked);
});
