use controlspawn_hue::{Error, Method, PairStep, Paired, Pairing};
use serde_json::{Value, json};

use super::*;

fn answer(status: u16, reply: &str) -> Result<Paired, Error> {
    Pairing::new().answer(Duration::ZERO, status, reply.as_bytes().to_vec())
}

fn error(number: Value) -> String {
    json!([{ "error": { "type": number, "address": "", "description": "made up" } }]).to_string()
}

#[test]
fn asks_for_a_key_and_nothing_more() {
    let PairStep::Send(request) = Pairing::new().next(Duration::ZERO) else { panic!() };
    assert_eq!((request.method(), request.path()), (Method::Post, "/api"));
    let body: Value = serde_json::from_slice(request.body()).unwrap();
    assert_eq!(body, json!({ "devicetype": "control_spawn#pc" }));
    assert!(request.headers().all(|h| !h.secret));
}

#[test]
fn waits_for_the_button_and_then_gets_the_key() {
    assert!(matches!(answer(200, &error(json!(101))), Ok(Paired::PressButton)));
    // The second key is only for entertainment. It is dropped.
    let reply = json!([{ "success": { "username": KEY, "clientkey": "FAKECLIENTKEY" } }]).to_string();
    let Ok(Paired::Yes(key)) = answer(200, &reply) else { panic!() };
    assert_eq!(key.reveal_for_secret_store(), KEY);
}

#[test]
fn anything_else_is_an_error() {
    assert_eq!(answer(200, &error(json!(7))).unwrap_err(), Error::PairingRefused(7));
    assert_eq!(answer(429, "").unwrap_err(), Error::Busy { kept: false });
    assert_eq!(answer(503, "").unwrap_err(), Error::Busy { kept: false });
    assert_eq!(answer(404, "").unwrap_err(), Error::NotFound);
    assert_eq!(answer(403, &error(json!(101))).unwrap_err(), Error::Status(403));
    let success = |key: Value| json!([{ "success": { "username": key } }]).to_string();
    let good = success(json!(KEY));
    let both = json!([{ "success": { "username": KEY }, "error": { "type": 101 } }]).to_string();
    let two = json!([{ "success": { "username": KEY } }, { "error": { "type": 101 } }]).to_string();
    for bad in [
        "",
        "null",
        "[]",
        "{}",
        "[[]]",
        "[{}]",
        r#"[{"success":[]}]"#,
        r#"[{"success":{}}]"#,
        r#"[{"error":{"type":"101"}}]"#,
        r#"[{"error":{"type":-101}}]"#,
        r#"[{"error":{"type":101.5}}]"#,
        &both,
        &two,
        &good[1..good.len() - 1],
        &success(json!("short")),
        &success(json!("x".repeat(65))),
        &success(json!(format!("{KEY}\r\nEvil: header"))),
        &success(json!(format!("{KEY}\u{e9}"))),
        &success(json!(12345678901234u64)),
        &success(json!([KEY])),
    ] {
        assert_eq!(answer(200, bad).unwrap_err(), Error::Unreadable, "{bad}");
    }
    assert_eq!(answer(200, &" ".repeat(3 << 20)).unwrap_err(), Error::TooBig);
}

/// Runs a whole try with the button never pressed, and gives back when each question went out.
fn run(pairing: &mut Pairing, mut now: Duration, status: u16) -> Vec<Duration> {
    let mut sent = vec![];
    loop {
        match pairing.next(now) {
            PairStep::Send(_) => {
                sent.push(now);
                let _ = pairing.answer(now, status, error(json!(101)).into_bytes());
            }
            PairStep::Wait(time) => now += time,
            PairStep::Over => return sent,
        }
    }
}

#[test]
fn asks_every_two_seconds_for_a_minute() {
    let sent = run(&mut Pairing::new(), ms(5000), 200);
    assert_eq!(sent.len(), 30);
    assert!(sent.windows(2).all(|two| two[1] - two[0] == ms(2000)));
    // Slower when the bridge is too busy.
    assert_eq!(run(&mut Pairing::new(), ms(0), 503).len(), 10);
}

#[test]
fn stops_when_paired_or_refused_and_survives_a_clock_that_jumps_back() {
    let mut pairing = Pairing::new();
    let good = json!([{ "success": { "username": KEY } }]).to_string().into_bytes();
    assert!(pairing.answer(ms(0), 200, good).is_ok());
    assert!(matches!(pairing.next(ms(1)), PairStep::Over));

    let mut pairing = Pairing::new();
    assert!(pairing.answer(ms(0), 200, error(json!(7)).into_bytes()).is_err());
    assert!(matches!(pairing.next(ms(1)), PairStep::Over));

    let mut pairing = Pairing::new();
    assert!(matches!(pairing.next(ms(900_000)), PairStep::Send(_)));
    assert!(matches!(pairing.next(ms(0)), PairStep::Wait(time) if time == ms(2000)));
    assert!(matches!(pairing.next(ms(2000)), PairStep::Send(_)));
}
