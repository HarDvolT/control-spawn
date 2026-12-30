use controlspawn_hue::{Change, Lamp, LampId, Light, Method};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

fn lamps(n: u32) -> Vec<Lamp> {
    read((1..=n).map(color_lamp).collect()).lamps
}

fn bright(lamp: &Lamp, brightness: u8) -> Change {
    lamp.change(Light { brightness: Some(brightness), ..Light::default() }).unwrap()
}

fn json_of(request: &Request) -> Value {
    serde_json::from_slice(request.body()).unwrap()
}

fn fine() -> Vec<u8> {
    body(json!([]))
}

#[test]
fn ten_a_second_over_the_whole_bridge_and_everyone_gets_a_turn() {
    let lamps = lamps(25);
    let (mut bridge, mut now, mut sent) = (bridge(), Duration::ZERO, vec![]);
    let mut turns = vec![0; lamps.len()];
    for round in 0..250u32 {
        // Everybody wants something new all the time, and the first lamp shouts loudest.
        for lamp in lamps.iter().chain([&lamps[0]; 5]) {
            bridge.set(bright(lamp, (round % 100) as u8 + 1)).unwrap();
        }
        let request = send(&mut bridge, &mut now);
        turns[lamps.iter().position(|l| request.path().ends_with(&l.id().to_string())).unwrap()] += 1;
        sent.push(now);
        bridge.answer(now, request.ticket(), 200, &fine()).unwrap();
    }
    assert!(sent.windows(2).all(|two| two[1] - two[0] == ms(100)));
    assert_eq!(turns, [10; 25]);
}

#[test]
fn a_newer_change_goes_on_top_of_the_waiting_one() {
    let lamp = &lamps(1)[0];
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    let red = Light { on: Some(true), color: controlspawn_hue::Rgb::from_hex("#FF0000"), ..Light::default() };
    bridge.set(lamp.change(red).unwrap()).unwrap();
    bridge.set(bright(lamp, 10)).unwrap();
    bridge.set(bright(lamp, 20)).unwrap();
    bridge.set(lamp.change(Light { kelvin: Some(4000), ..Light::default() }).unwrap()).unwrap();
    let request = send(&mut bridge, &mut now);
    let want = json!({ "on": { "on": true }, "dimming": { "brightness": 20 }, "color_temperature": { "mirek": 250 } });
    assert_eq!(json_of(&request), want);
    bridge.no_answer(request.ticket());
    assert!(matches!(bridge.next(now), Next::Nothing));
}

#[test]
fn lists_go_once_a_second_and_dont_hold_up_changes() {
    let lamp = &lamps(1)[0];
    let (mut bridge, mut now, mut lists, mut changes) = (bridge(), Duration::ZERO, vec![], 0);
    while now < ms(10_000) {
        bridge.ask_lamps();
        bridge.ask_connections();
        bridge.set(bright(lamp, 50)).unwrap();
        let request = send(&mut bridge, &mut now);
        match request.method() {
            Method::Get => lists.push((now, request.path().to_owned())),
            _ => changes += 1,
        }
        bridge.no_answer(request.ticket());
    }
    assert!(lists.windows(2).all(|two| two[1].0 - two[0].0 == ms(1000) && two[0].1 != two[1].1));
    assert!(lists.len() == 10 && changes >= 89, "{} {changes}", lists.len());
}

#[test]
fn waits_for_the_answer_but_not_for_ever() {
    let lamps = lamps(2);
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    bridge.set(bright(&lamps[0], 1)).unwrap();
    bridge.set(bright(&lamps[1], 1)).unwrap();
    let first = send(&mut bridge, &mut now);
    assert!(matches!(bridge.next(now + ms(5000)), Next::Wait(time) if time == ms(5000)));
    let second = send(&mut bridge, &mut now);
    // The late answer isn't taken for the answer to the second message.
    assert_eq!(bridge.answer(now, first.ticket(), 200, &fine()), Err(Error::NotAsked));
    let changed = Answer::Changed { lamp: lamps[1].id(), sure: true };
    assert_eq!(bridge.answer(now, second.ticket(), 200, &fine()), Ok(changed));
    assert_eq!(bridge.answer(now, second.ticket(), 200, &fine()), Err(Error::NotAsked));
}

#[test]
fn says_when_a_change_isnt_sure() {
    let lamp = &lamps(1)[0];
    let remark = json!({ "errors": [{ "description": "made up" }], "data": [] }).to_string().into_bytes();
    for (status, reply, sure) in
        [(200, fine(), true), (207, fine(), false), (200, remark, false), (200, b"nonsense".to_vec(), false)]
    {
        let (mut bridge, mut now) = (bridge(), Duration::ZERO);
        bridge.set(bright(lamp, 1)).unwrap();
        let ticket = send(&mut bridge, &mut now).ticket();
        assert_eq!(bridge.answer(now, ticket, status, &reply), Ok(Answer::Changed { lamp: lamp.id(), sure }));
    }
}

#[test]
fn a_busy_bridge_gets_rest() {
    let lamp = &lamps(1)[0];
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    let mut rests = vec![];
    for i in 0..8 {
        // Changed again each time, so it keeps being offered.
        bridge.set(bright(lamp, i + 1)).unwrap();
        let ticket = send(&mut bridge, &mut now).ticket();
        assert_eq!(bridge.answer(now, ticket, 429, b""), Err(Error::Busy { kept: true }));
        let Next::Wait(rest) = bridge.next(now) else { panic!() };
        rests.push(rest.as_secs());
    }
    assert_eq!(rests, [1, 2, 4, 8, 16, 30, 30, 30]);
    // One good answer, and the usual pace is back.
    let ticket = send(&mut bridge, &mut now).ticket();
    bridge.answer(now, ticket, 200, &fine()).unwrap();
    bridge.set(bright(lamp, 1)).unwrap();
    assert!(matches!(bridge.next(now), Next::Wait(time) if time == ms(100)));
}

#[test]
fn a_refused_change_is_offered_three_times_and_newer_wishes_win() {
    let lamp = &lamps(1)[0];
    let (mut bridge, mut now) = (bridge(), Duration::ZERO);
    bridge.set(bright(lamp, 10)).unwrap();
    for kept in [true, true, false] {
        let request = send(&mut bridge, &mut now);
        assert_eq!(json_of(&request), json!({ "dimming": { "brightness": 10 } }));
        assert_eq!(bridge.answer(now, request.ticket(), 503, b""), Err(Error::Busy { kept }));
    }
    assert!(matches!(bridge.next(now), Next::Nothing));

    let both = Light { on: Some(true), brightness: Some(10), ..Light::default() };
    bridge.set(lamp.change(both).unwrap()).unwrap();
    let request = send(&mut bridge, &mut now);
    bridge.set(bright(lamp, 90)).unwrap();
    assert_eq!(bridge.answer(now, request.ticket(), 503, b""), Err(Error::Busy { kept: true }));
    let again = json_of(&send(&mut bridge, &mut now));
    assert_eq!(again, json!({ "on": { "on": true }, "dimming": { "brightness": 90 } }));
}

#[test]
fn a_refused_key_empties_the_queue() {
    for status in [401, 403] {
        let (mut bridge, mut now) = (bridge(), Duration::ZERO);
        bridge.ask_lamps();
        bridge.ask_connections();
        for lamp in lamps(3) {
            bridge.set(bright(&lamp, 1)).unwrap();
        }
        let ticket = send(&mut bridge, &mut now).ticket();
        assert_eq!(bridge.answer(now, ticket, status, b""), Err(Error::KeyRefused));
        assert!(matches!(bridge.next(now), Next::Nothing));
    }
}

#[test]
fn a_new_bridge_for_every_change_isnt_faster() {
    let lamp = &lamps(1)[0];
    let mut bridge = bridge();
    bridge.set(bright(lamp, 1)).unwrap();
    assert!(matches!(bridge.next(ms(77_777)), Next::Wait(time) if time == ms(100)));
}

#[test]
fn the_queue_has_an_end() {
    let (first, second) = (read((1..=1024).map(color_lamp).collect()), read(json!([color_lamp(5000)])));
    let mut bridge = bridge();
    for lamp in &first.lamps {
        bridge.set(bright(lamp, 1)).unwrap();
    }
    assert!(bridge.set(bright(&second.lamps[0], 1)).is_err());
    assert!(bridge.set(bright(&first.lamps[0], 2)).is_ok());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Whatever the app does and however its clock jumps: never two messages within 100 ms of time that really passed,
    /// and the last wish for each lamp is what the lamp gets last.
    #[test]
    fn the_pace_holds_whatever_happens(steps in prop::collection::vec((0..5usize, 0..400u64, 0..6u8, 1..=100u8), 1..200)) {
        let lamps = lamps(5);
        let mut bridge = bridge();
        let mut now = ms(1_000_000);
        // Real time only goes forward. The app's clock sometimes jumps back.
        let (mut real, mut last_sent, mut last_list) = (Duration::ZERO, None::<Duration>, None::<Duration>);
        let mut wished = [None; 5];
        let mut got: Vec<(LampId, u64)> = vec![];
        for (lamp, wait, what, brightness) in steps {
            now += ms(wait);
            real += ms(wait);
            match what {
                0 => now = now.saturating_sub(ms(wait * 1000)),
                1 => bridge.ask_lamps(),
                _ => {
                    bridge.set(bright(&lamps[lamp], brightness)).unwrap();
                    wished[lamp] = Some(u64::from(brightness));
                }
            }
            if let Next::Send(request) = bridge.next(now) {
                prop_assert!(last_sent.is_none_or(|last| real - last >= ms(100)));
                last_sent = Some(real);
                if request.method() == Method::Get {
                    prop_assert!(last_list.is_none_or(|last| real - last >= ms(1000)));
                    last_list = Some(real);
                } else {
                    let lamp = lamps.iter().find(|l| request.path().ends_with(&l.id().to_string())).unwrap();
                    got.push((lamp.id(), json_of(&request)["dimming"]["brightness"].as_u64().unwrap()));
                }
                bridge.no_answer(request.ticket());
            }
        }
        loop {
            match bridge.next(now) {
                Next::Wait(time) => now += time,
                Next::Nothing => break,
                Next::Send(request) => {
                    if request.method() == Method::Put {
                        let lamp = lamps.iter().find(|l| request.path().ends_with(&l.id().to_string())).unwrap();
                        got.push((lamp.id(), json_of(&request)["dimming"]["brightness"].as_u64().unwrap()));
                    }
                    bridge.no_answer(request.ticket());
                }
            }
        }
        for (lamp, wish) in lamps.iter().zip(wished) {
            prop_assert_eq!(got.iter().rfind(|(id, _)| *id == lamp.id()).map(|(_, b)| *b), wish);
        }
    }
}
