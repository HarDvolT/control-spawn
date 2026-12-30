//! The key may be in the header and in what `reveal_for_secret_store` gives. Nowhere else.

use controlspawn_hue::{AppKey, Light, Pairing};
use serde_json::json;

use super::*;

/// Fails when any 6 characters in a row of the key are in the text. The marker repeats, so any piece of it is found.
fn hidden(text: &str) {
    let text = text.to_uppercase();
    for piece in KEY.as_bytes().windows(6) {
        assert!(!text.contains(std::str::from_utf8(piece).unwrap()), "the key is in: {text}");
    }
    // Also not as a list of byte numbers.
    assert!(!text.contains("70, 65, 75, 69"), "the key is in: {text}");
}

#[test]
fn the_check_itself_finds_a_leak() {
    for leak in [KEY, &KEY[7..20], &format!("{:?}", KEY.as_bytes())] {
        assert!(std::panic::catch_unwind(|| hidden(leak)).is_err());
    }
}

#[test]
fn nothing_that_holds_the_key_prints_it() {
    let key = AppKey::from_secret_store(KEY).unwrap();
    hidden(&format!("{key:?} {key:#?}"));
    let mut bridge = Bridge::new(key);
    let lamp = read(json!([color_lamp(1)])).lamps.remove(0);
    bridge.ask_lamps();
    bridge.ask_connections();
    bridge.set(lamp.change(Light { on: Some(true), ..Light::default() }).unwrap()).unwrap();
    hidden(&format!("{bridge:?} {bridge:#?}"));
    let mut now = Duration::ZERO;
    for _ in 0..3 {
        let request = send(&mut bridge, &mut now);
        hidden(&format!("{request:?} {request:#?} {bridge:?}"));
        hidden(request.path());
        hidden(std::str::from_utf8(request.body()).unwrap());
        // It is there, once, in the one header that is marked.
        let with_key: Vec<_> = request.headers().filter(|h| h.value.contains(KEY)).collect();
        assert_eq!((with_key.len(), with_key[0].name, with_key[0].secret), (1, "hue-application-key", true));
        hidden(&format!("{with_key:?} {:#?}", with_key[0]));
        bridge.no_answer(request.ticket());
        hidden(&format!("{:?}", Next::Send(request)));
    }
}

#[test]
fn a_bad_key_is_refused_without_repeating_it() {
    for bad in [
        format!("{KEY}\r\nx: y"),
        format!("{KEY}\n"),
        format!("{KEY} "),
        format!("{KEY}\0"),
        format!("{KEY}é"),
        KEY.repeat(2),
        KEY[..9].to_owned(),
        String::new(),
    ] {
        let error = AppKey::from_secret_store(&bad).unwrap_err();
        hidden(&format!("{error} {error:?}"));
    }
}

/// Every way to cut or damage the answer with the key in it.
#[test]
fn a_damaged_pairing_answer_never_shows_the_key() {
    let good = json!([{ "success": { "username": KEY, "clientkey": KEY } }]).to_string();
    let mut replies: Vec<Vec<u8>> = (0..=good.len()).map(|cut| good.as_bytes()[..cut].to_vec()).collect();
    replies.extend((0..good.len()).map(|cut| good.as_bytes()[cut..].to_vec()));
    for i in 0..good.len() {
        for byte in [b'"', b'{', b']', b'\\', b'\n', 0, 0xFF] {
            let mut reply = good.clone().into_bytes();
            reply[i] = byte;
            replies.push(reply);
        }
    }
    // The key in places where it doesn't belong, so a parser would complain about it.
    for wrong in [
        json!(KEY),
        json!([KEY]),
        json!([{ "success": KEY }]),
        json!([{ "error": KEY }]),
        json!([{ "error": { "type": KEY, "description": KEY } }]),
        json!([{ "error": { "type": 101, "description": KEY } }]),
        json!([{ "error": { "type": 3, "address": KEY, "description": KEY } }]),
        json!([{ KEY: KEY }]),
        json!({ KEY: KEY }),
    ] {
        replies.push(wrong.to_string().into_bytes());
    }
    for reply in replies {
        for status in [200, 207, 400, 403, 404, 429, 500, 503] {
            let mut pairing = Pairing::new();
            match pairing.answer(Duration::ZERO, status, reply.clone()) {
                Ok(fine) => hidden(&format!("{fine:?} {fine:#?}")),
                Err(error) => hidden(&format!("{error} {error:?} {error:#?}")),
            }
            hidden(&format!("{pairing:?}"));
        }
    }
}

/// A bridge that sends the key back in an ordinary answer.
#[test]
fn an_echo_of_the_key_in_an_error_is_not_repeated() {
    let echo = json!({ "errors": [{ "description": KEY }], KEY: KEY }).to_string();
    for reply in [echo.as_str(), KEY, &echo[..40]] {
        for status in [200, 207, 400, 401, 403, 404, 429, 500, 503] {
            let (mut bridge, mut now) = (bridge(), Duration::ZERO);
            bridge.ask_lamps();
            let ticket = send(&mut bridge, &mut now).ticket();
            let error = bridge.answer(now, ticket, status, reply.as_bytes()).unwrap_err();
            hidden(&format!("{error} {error:?} {bridge:?}"));
        }
    }
}
