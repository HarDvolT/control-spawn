// Every token, name and answer here is made up.
// The helpers outside the tests may unwrap too.
#![allow(clippy::unwrap_used)]

use controlspawn_nanoleaf::*;
use proptest::prelude::*;

fn token() -> Token {
    Token::new("MadeUpToken123").unwrap()
}

fn effects(reply: &str) -> Effects {
    read_effects(&token()).read(200, reply.as_bytes()).unwrap()
}

fn temperature(reply: &str) -> Temperature {
    read_temperature(&token()).read(200, reply.as_bytes()).unwrap()
}

fn assert_get<A>(request: Request<A>, what: &str) {
    assert_eq!(request.method(), Method::Get);
    assert_eq!(request.address().reveal(), format!("/api/v1/MadeUpToken123/{what}"));
    assert!(request.body().is_empty());
}

fn assert_put(request: &Request<Done>, what: &str, body: &str) {
    assert_eq!(request.method(), Method::Put);
    assert_eq!(request.address().reveal(), format!("/api/v1/MadeUpToken123/{what}"));
    assert_eq!(String::from_utf8_lossy(request.body()), body);
}

#[test]
fn pairing_asks_without_a_token_and_reads_one() {
    let request = pair();
    assert_eq!((request.method(), request.address().reveal()), (Method::Post, "/api/v1/new"));
    assert!(request.body().is_empty());
    let token = request.read(200, br#"{"auth_token" : "MadeUpToken123"}"#).unwrap();
    assert_eq!(token.reveal(), "MadeUpToken123");
}

#[test]
fn the_readings_go_to_these_addresses() {
    let token = token();
    assert_get(read_on(&token), "state/on");
    assert_get(read_brightness(&token), "state/brightness");
    assert_get(read_hue(&token), "state/hue");
    assert_get(read_saturation(&token), "state/sat");
    assert_get(read_temperature(&token), "state/ct");
    assert_get(read_colour_mode(&token), "state/colorMode");
    assert_get(read_effect(&token), "effects/select");
    assert_get(read_effects(&token), "effects/effectsList");
}

#[test]
fn the_changes_are_exactly_these() {
    let token = token();
    assert_put(&set_on(&token, true), "state", r#"{"on":{"value":true}}"#);
    assert_put(&set_on(&token, false), "state", r#"{"on":{"value":false}}"#);
    let brightness = Brightness::new(40).unwrap();
    assert_put(&set_brightness(&token, brightness, None), "state", r#"{"brightness":{"value":40}}"#);
    let slow = set_brightness(&token, brightness, Some(3));
    assert_put(&slow, "state", r#"{"brightness":{"duration":3,"value":40}}"#);
    let [hue, saturation] = set_colour(&token, Hue::new(360).unwrap(), Saturation::new(0).unwrap());
    assert_put(&hue, "state", r#"{"hue":{"value":360}}"#);
    assert_put(&saturation, "state", r#"{"sat":{"value":0}}"#);
    let range = temperature(r#"{"value":3000,"max":6500,"min":1200}"#).range().unwrap();
    let warm = set_temperature(&token, range.kelvin(2700).unwrap());
    assert_put(&warm, "state", r#"{"ct":{"value":2700}}"#);
    let list = effects(r#"["Made \"up\""]"#);
    let chosen = select_effect(&token, list.iter().next().unwrap());
    assert_put(&chosen, "effects", r#"{"select":"Made \"up\""}"#);
}

#[test]
fn values_have_limits() {
    assert!(Brightness::new(0).is_none() && Brightness::new(101).is_none());
    assert!(Brightness::new(1).is_some() && Brightness::new(100).is_some());
    assert!(Hue::new(360).is_some() && Hue::new(361).is_none());
    assert!(Saturation::new(100).is_some() && Saturation::new(101).is_none());
}

#[test]
fn numbers_are_read_and_senseless_ones_are_unknown() {
    let token = token();
    let brightness = read_brightness(&token);
    assert_eq!(brightness.read(200, br#"{"value":0,"max":100,"min":0}"#), Ok(Some(0)));
    assert_eq!(read_hue(&token).read(200, br#"{"value":360}"#), Ok(Hue::new(360)));
    assert_eq!(read_saturation(&token).read(200, br#"{"value":55}"#), Ok(Saturation::new(55)));
    for odd in [r#"{"value":101}"#, r#"{"value":-1}"#, r#"{"value":4.5}"#, r#"{"value":"40"}"#] {
        assert_eq!(brightness.read(200, odd.as_bytes()), Ok(None));
    }
    assert_eq!(brightness.read(200, b"{}"), Err(ReplyError::NotNanoleaf));
}

#[test]
fn on_off_is_read_and_unknown_stays_unknown() {
    let request = read_on(&token());
    assert_eq!(request.read(200, br#"{"value" : true}"#), Ok(Some(true)));
    assert_eq!(request.read(200, br#"{"value":false}"#), Ok(Some(false)));
    for odd in [r#"{"value":1}"#, r#"{"value":"true"}"#, r#"{"value":null}"#] {
        assert_eq!(request.read(200, odd.as_bytes()), Ok(None));
    }
    for other in ["{}", "[]", "true", r#"{"on":true}"#] {
        assert_eq!(request.read(200, other.as_bytes()), Err(ReplyError::NotNanoleaf));
    }
    assert_eq!(request.read(200, b"<html>"), Err(ReplyError::NotJson));
    assert_eq!(request.read(200, b""), Err(ReplyError::NotJson));
}

#[test]
fn the_temperature_range_is_the_panels_own() {
    let elements = temperature(r#"{"value":2700,"max":4000,"min":1500}"#);
    let range = elements.range().unwrap();
    assert_eq!((elements.value(), range.min(), range.max()), (Some(2700), 1500, 4000));
    assert!(range.kelvin(1500).is_some() && range.kelvin(4000).is_some());
    assert!(range.kelvin(1499).is_none() && range.kelvin(4001).is_none());
}

#[test]
fn the_wrong_limits_of_firmware_1_5_0_are_put_right() {
    let range = temperature(r#"{"value":4000,"max":100,"min":0}"#).range().unwrap();
    assert_eq!((range.min(), range.max()), (LOWEST_KELVIN, HIGHEST_KELVIN));
}

#[test]
fn a_senseless_temperature_range_is_unknown() {
    for reply in [
        r#"{"value":3000}"#,
        r#"{"value":3000,"max":9000,"min":1200}"#,
        r#"{"value":3000,"max":6500,"min":0}"#,
        r#"{"value":3000,"max":1200,"min":6500}"#,
        r#"{"value":3000,"max":99999999,"min":1200}"#,
    ] {
        let read = temperature(reply);
        assert_eq!((read.value(), read.range()), (Some(3000), None));
    }
    assert_eq!(temperature(r#"{"value":50,"max":100,"min":0}"#).value(), None);
}

#[test]
fn only_the_three_known_modes_in_quotes_count() {
    let request = read_colour_mode(&token());
    assert_eq!(request.read(200, br#""effect""#), Ok(Some(ColourMode::Effect)));
    assert_eq!(request.read(200, br#""hs""#), Ok(Some(ColourMode::HueSaturation)));
    assert_eq!(request.read(200, br#""ct""#), Ok(Some(ColourMode::Temperature)));
    assert_eq!(request.read(200, br#""disco""#), Ok(None));
    assert_eq!(request.read(200, br#"{"value":"hs"}"#), Ok(None));
    assert_eq!(request.read(200, b"hs"), Err(ReplyError::NotJson));
}

#[test]
fn the_shown_effect_is_saved_or_reserved() {
    let request = read_effect(&token());
    assert_eq!(request.read(200, br#""Example""#), Ok(Some(Shown::Saved("Example".to_owned()))));
    assert_eq!(request.read(200, br#""*Static*""#), Ok(Some(Shown::Static)));
    assert_eq!(request.read(200, br#""*Dynamic*""#), Ok(Some(Shown::Dynamic)));
    assert_eq!(request.read(200, br#""*Solid*""#), Ok(Some(Shown::Solid)));
    assert_eq!(request.read(200, br#""""#), Ok(None));
    assert_eq!(request.read(200, b"7"), Ok(None));
    assert_eq!(request.read(200, b"Example"), Err(ReplyError::NotJson));
}

#[test]
fn only_readable_saved_effects_are_listed() {
    let long = "a".repeat(LONGEST_NAME + 1);
    let reply = format!(r#"["Kept ","*Solid*","*Static*","*Dynamic*","","  ","a\nb","a\u202eb",7,null,"{long}"]"#);
    let names: Vec<_> = effects(&reply).iter().map(|e| e.name().to_owned()).collect();
    // Letter for letter, also the space at the end.
    assert_eq!(names, ["Kept "]);
    assert!(effects("[]").iter().next().is_none());
    assert_eq!(read_effects(&token()).read(200, b"{}"), Err(ReplyError::NotNanoleaf));
}

#[test]
fn a_long_list_is_cut() {
    let names: Vec<_> = (0..MAX_EFFECTS + 5).map(|n| format!("\"{n}\"")).collect();
    assert_eq!(effects(&format!("[{}]", names.join(","))).iter().count(), MAX_EFFECTS);
}

#[test]
fn only_the_right_status_is_success() {
    let change = set_on(&token(), true);
    assert_eq!(change.read(204, b""), Ok(Done));
    assert_eq!(change.read(200, b""), Err(ReplyError::Status(200)));
    let reading = read_on(&token());
    for (status, error) in [
        (204, ReplyError::Status(204)),
        (301, ReplyError::Status(301)),
        (400, ReplyError::NotUnderstood),
        (401, ReplyError::Unauthorized),
        (403, ReplyError::Forbidden),
        (404, ReplyError::NotFound),
        (422, ReplyError::NotUnderstood),
        (500, ReplyError::Status(500)),
    ] {
        assert_eq!(reading.read(status, br#"{"value":true}"#), Err(error));
    }
}

#[test]
fn a_bad_token_in_the_answer_is_refused_and_not_repeated() {
    for reply in [r#"{"auth_token":"../new"}"#, r#"{"auth_token":""}"#, r#"{"auth_token":"MadeUp Token"}"#] {
        let error = pair().read(200, reply.as_bytes()).unwrap_err();
        assert_eq!(error, ReplyError::UnusableToken);
        assert!(!error.to_string().contains("MadeUp"));
    }
    for reply in [r#"{}"#, r#"{"auth_token":5}"#] {
        assert_eq!(pair().read(200, reply.as_bytes()).unwrap_err(), ReplyError::NotNanoleaf);
    }
}

#[test]
fn a_long_answer_is_refused() {
    let reply = vec![b' '; MAX_REPLY + 1];
    assert_eq!(pair().read(200, &reply).unwrap_err(), ReplyError::TooLong);
}

#[test]
fn nothing_printed_holds_the_token() {
    let printed = [
        format!("{:?}", read_on(&token())),
        format!("{:?}", set_on(&token(), true)),
        format!("{:?}", read_on(&token()).address()),
    ];
    for text in printed {
        assert!(text.contains("Address(hidden)"));
        assert!(!text.contains("MadeUp"));
    }
}

proptest! {
    #[test]
    fn no_answer_makes_it_panic(status in any::<u16>(), reply in prop::collection::vec(any::<u8>(), 0..512)) {
        let token = token();
        // The right status too, or the body would hardly ever be looked at.
        for status in [status, 200, 204] {
            let _ = pair().read(status, &reply);
            let _ = read_on(&token).read(status, &reply);
            let _ = read_brightness(&token).read(status, &reply);
            let _ = read_hue(&token).read(status, &reply);
            let _ = read_saturation(&token).read(status, &reply);
            let _ = read_temperature(&token).read(status, &reply);
            let _ = read_colour_mode(&token).read(status, &reply);
            let _ = read_effect(&token).read(status, &reply);
            let _ = read_effects(&token).read(status, &reply);
            let _ = set_on(&token, true).read(status, &reply);
        }
    }

    #[test]
    fn a_token_never_adds_to_an_address(bytes in prop::collection::vec(any::<u8>(), 0..64)) {
        if let Ok(token) = Token::new(&String::from_utf8_lossy(&bytes)) {
            let request = read_on(&token);
            prop_assert_eq!(request.address().reveal().split('/').count(), 6);
            prop_assert!(!request.address().reveal().contains(['?', '#', '%', '.', ' ']));
        }
    }
}
