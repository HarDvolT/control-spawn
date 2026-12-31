use proptest::prelude::*;

use super::*;
use crate::WhyOffline;
use crate::pretend::{FRYER, LAMP, MS, Mood, Pretend, Room, id, token};

fn room(moods: &[Mood]) -> Room<Lamp> {
    Room::new(Lamp::new(id(123), token()), Pretend::new(LAMP, moods))
}

/// Has said who it is and what it shows.
fn ready(moods: &[Mood]) -> Room<Lamp> {
    let mut room = room(&[]);
    room.run_until(MS(3000));
    room.theirs.moods = moods.iter().copied().collect();
    room.theirs.asked.clear();
    room
}

fn bright(percent: u8) -> Change {
    Change { brightness: Some(Brightness::new(percent).unwrap()), ..Change::default() }
}

fn color(b: u8) -> Change {
    Change { tone: Some(Tone::Color(Rgb { r: 0, g: 0, b })), ..Change::default() }
}

fn power(on: bool) -> Change {
    Change { on: Some(on), ..Change::default() }
}

const OFFLINE: Status = Status::Offline(WhyOffline::Silent);

#[test]
fn it_says_who_it_is_and_what_it_shows_before_anything_changes() {
    let mut room = room(&[]);
    room.ours.set(bright(40));
    room.run_until(MS(2500));
    assert_eq!(room.theirs.methods(), ["miIO.info", "get_prop", "set_bright"]);
    let [(_, Event::Status(Status::Online)), (_, Event::Info(info)), (_, Event::Shows(shown))] = &room.events[..] else {
        panic!("{:?}", room.events)
    };
    assert_eq!((info.model.as_str(), info.firmware.as_deref()), (LAMP, Some("1.0")));
    assert!(!format!("{info:?}").contains("5E"), "the hardware address isn't printed");
    assert_eq!(*shown, Reading { on: true, brightness: 100, mode: 1, kelvin: 4000, rgb: 1 });
}

#[test]
fn commands_say_the_same_as_the_c_sharp_app() {
    let mut room = ready(&[]);
    let white = Some(Tone::White(Kelvin::new(3500).unwrap()));
    room.ours.set(Change { on: Some(true), tone: Some(Tone::Color(Rgb { r: 255, g: 77, b: 26 })), ..bright(60) });
    room.run_for(MS(3500));
    room.ours.set(Change { tone: white, ..Change::default() });
    room.run_for(MS(2000));
    let sent: Vec<_> = room.theirs.asked.iter().map(|(_, a, _)| (a["method"].as_str().unwrap(), &a["params"])).collect();
    assert_eq!(sent[0], ("set_power", &json!(["on", "smooth", 500])));
    assert_eq!(sent[1], ("set_bright", &json!([60, "smooth", 500])));
    assert_eq!(sent[2], ("set_rgb", &json!([0xFF4D1A, "smooth", 500])));
    assert!(sent.contains(&("set_ct_abx", &json!([3500, "smooth", 500]))));
    assert!(sent.contains(&("get_prop", &json!(["power", "bright", "rgb", "ct", "color_mode"]))));
}

#[test]
fn values_a_bulb_cannot_show_are_not_accepted() {
    assert!(Brightness::new(0).is_err() && Brightness::new(101).is_err());
    assert!(Kelvin::new(1699).is_err() && Kelvin::new(6501).is_err());
}

/// The known bug of the C# app.
#[test]
fn a_no_or_a_late_or_strange_answer_never_makes_it_offline() {
    for mood in [Mood::SaysNo, Mood::OldAnswerFirst, Mood::OldAnswerOnly, Mood::Late(1900), Mood::Late(3500), Mood::Unreadable] {
        let mut room = ready(&[Mood::Fine, mood, Mood::Fine, mood, mood, mood, mood, mood, mood, mood]);
        room.ours.set(bright(40));
        room.run_until(MS(90_000));
        assert_eq!(room.statuses(), [Status::Online], "{mood:?}");
        assert_eq!(room.theirs.bright, 40);
    }
}

#[test]
fn a_change_refused_once_is_asked_again_after_two_seconds() {
    let mut room = ready(&[Mood::SaysNo]);
    room.ours.set(bright(40));
    room.run_until(MS(10_000));
    assert_eq!((room.theirs.bright, room.refused()), (40, vec![]));
    assert_eq!(room.theirs.methods()[..2], ["set_bright"; 2]);
    assert_eq!(room.theirs.asked[1].0 - room.theirs.asked[0].0, MS(2000));
}

#[test]
fn a_change_refused_twice_is_told_once_and_dropped() {
    let mut room = ready(&[Mood::SaysNo, Mood::SaysNo]);
    room.ours.set(bright(40));
    room.run_until(MS(30_000));
    assert_eq!((room.refused(), room.theirs.bright), (vec!["set_bright"], 100));
    assert_eq!(room.theirs.methods().iter().filter(|m| **m == "set_bright").count(), 2);
    assert_eq!(room.statuses(), [Status::Online]);
}

#[test]
fn a_newer_wish_replaces_a_refused_one() {
    let mut room = ready(&[Mood::SaysNo]);
    room.ours.set(bright(40));
    room.run_for(MS(500));
    room.ours.set(bright(70));
    room.run_for(MS(5000));
    let sent: Vec<_> =
        room.theirs.asked.iter().filter(|a| a.1["method"] == "set_bright").map(|a| a.1["params"][0].clone()).collect();
    assert_eq!(sent, [40, 70]);
}

#[test]
fn a_short_gap_is_not_shown_and_the_change_still_arrives() {
    let mut room = ready(&[Mood::Silent, Mood::Silent]);
    room.ours.set(bright(40));
    room.run_until(MS(20_000));
    assert_eq!((room.theirs.bright, room.statuses()), (40, vec![Status::Online]));
}

/// The answer to the first question arrives while the bulb is silent about the change.
#[test]
fn a_late_answer_to_an_old_question_does_not_lose_the_change() {
    let mut room = room(&[Mood::Late(4001), Mood::Fine, Mood::Fine, Mood::Silent, Mood::Silent, Mood::Silent]);
    room.ours.set(bright(1));
    room.run_until(MS(60_000));
    assert_eq!((room.theirs.bright, room.refused()), (1, vec![]));
    assert_eq!(room.statuses(), [Status::Online]);
}

#[test]
fn an_unplugged_lamp_goes_offline_and_gets_nothing_from_before_when_it_is_back() {
    let mut room = ready(&[]);
    room.theirs.plugged_in = false;
    room.ours.set(bright(40));
    room.run_until(MS(120_000));
    assert_eq!(room.statuses(), [Status::Online, OFFLINE]);
    room.theirs.plugged_in = true;
    room.theirs.asked.clear();
    room.run_for(MS(36_000));
    assert_eq!((room.statuses().last(), room.theirs.bright), (Some(&Status::Online), 100));
    assert!(!room.theirs.methods().contains(&"set_bright"));
    let shown = room.events.iter().filter(|(_, e)| matches!(e, Event::Shows(_))).count();
    assert_eq!(shown, 2, "it shows the same as before, and says so again");
}

#[test]
fn a_wrong_token_is_not_offline() {
    let mut room = room(&[]);
    room.theirs.token = Token::new([8; 16]);
    room.run_until(MS(120_000));
    assert_eq!(room.statuses(), [Status::TokenNotAccepted]);
}

#[test]
fn something_that_is_not_a_lamp_gets_no_lamp_command() {
    let mut room = Room::new(Lamp::new(id(123), token()), Pretend::new(FRYER, &[]));
    room.ours.set(power(true));
    room.run_until(MS(60_000));
    assert_eq!(room.theirs.methods(), ["miIO.info"]);
    assert_eq!(room.events.last().unwrap().1, Event::NotSupported { model: FRYER.into() });
}

#[test]
fn off_drops_what_was_waiting_and_on_goes_first() {
    let mut room = ready(&[]);
    room.ours.set(color(9));
    room.ours.set(power(false));
    room.run_for(MS(6000));
    assert_eq!((room.theirs.power.as_str(), room.theirs.rgb), ("off", 1));
    room.theirs.asked.clear();
    room.ours.set(color(9));
    room.ours.set(power(true));
    room.run_for(MS(1500));
    assert_eq!(room.theirs.methods()[..2], ["set_power", "set_rgb"]);
}

#[test]
fn a_lamp_that_follows_the_pc_stays_under_sixty_a_minute_and_is_still_read() {
    let mut room = ready(&[]);
    for step in 0..3000u32 {
        room.ours.set(color((step % 250) as u8));
        room.run_for(MS(100));
    }
    assert!(room.most_in_a_minute() <= 60, "{}", room.most_in_a_minute());
    let count = |method| room.theirs.methods().iter().filter(|m| **m == method).count();
    assert!(count("get_prop") >= 10 && count("set_rgb") >= 200, "{} {}", count("get_prop"), count("set_rgb"));
}

#[test]
fn a_change_from_the_phone_shows_up() {
    let mut room = ready(&[]);
    (room.theirs.ct, room.theirs.mode) = (2700, 2);
    room.run_for(MS(6000));
    let Some((_, Event::Shows(shown))) = room.events.last() else { panic!() };
    assert!(shown.is_white() && shown.kelvin == 2700);
    let told = room.events.len();
    room.run_for(MS(60_000));
    assert_eq!(room.events.len(), told, "the same reading isn't told twice");
}

#[test]
fn readings_come_as_text_or_as_numbers_and_nonsense_is_no_reading() {
    let wanted = Reading { on: true, brightness: 40, mode: 1, kelvin: 4000, rgb: 0xFF_0000 };
    assert_eq!(Reading::read(&json!(["on", "40", "16711680", "4000", "1"])), Some(wanted));
    assert_eq!(Reading::read(&json!(["on", 40, 16711680, 4000, 1])), Some(wanted));
    for wrong in [json!(["maybe", 1, 1, 1, 1]), json!(["on", 1, 1, 1]), json!(["on", "", 1, 1, 1]), json!({}), json!("ok")] {
        assert_eq!(Reading::read(&wrong), None);
    }
}

#[test]
fn whites_become_a_white_and_colours_stay() {
    let closest = |r, g, b| Kelvin::closest_to(Rgb { r, g, b }).map(Kelvin::get);
    assert_eq!(closest(0xFF, 0xE6, 0xC7), Some(5000));
    assert_eq!(closest(0xFF, 0xFF, 0xFF), Some(6500));
    assert_eq!(closest(0xFF, 0xF3, 0xEF), Some(6000));
    assert_eq!(closest(0xF0, 0xD7, 0xBB), Some(5000));
    for (r, g, b) in [(0xFF, 0x4D, 0x1A), (0x36, 0xD6, 0xFF), (0xFF, 0xC0, 0xCB), (0x30, 0x30, 0x30), (0, 0, 0)] {
        assert_eq!(closest(r, g, b), None);
    }
}

proptest! {
    #[test]
    fn whatever_the_bulb_does_the_last_wish_arrives_within_the_limit(
        moods in prop::collection::vec(prop_oneof![
            4 => Just(Mood::Fine), 1 => Just(Mood::Silent), 1 => Just(Mood::OldAnswerFirst), 1 => (0u64..9000).prop_map(Mood::Late)
        ], 0..40),
        wishes in prop::collection::vec((0u64..4000, 1u8..=100), 1..40),
    ) {
        let mut room = room(&moods);
        let mut at_the_last = 0;
        for (wait, percent) in &wishes {
            at_the_last = room.events.len();
            room.ours.set(bright(*percent));
            room.run_for(MS(*wait));
        }
        room.run_for(MS(900_000));
        // A lamp that was gone then, or went after, drops the wish. Sending it again is the core's choice.
        let (before, after) = room.events.split_at(at_the_last);
        let state = before.iter().rev().find_map(|(_, e)| if let Event::Status(s) = e { Some(*s) } else { None });
        let gone = state.is_some_and(|s| s != Status::Online)
            || after.iter().any(|(_, e)| matches!(e, Event::Status(s) if *s != Status::Online));
        prop_assert!(gone || room.theirs.bright == u64::from(wishes[wishes.len() - 1].1));
        prop_assert!(room.most_in_a_minute() <= 60);
        prop_assert!(room.theirs.asked.windows(2).all(|pair| pair[1].0 - pair[0].0 >= MS(1000)));
    }

    #[test]
    fn no_packet_can_make_it_panic(bytes in prop::collection::vec(any::<u8>(), 0..200), text in "\\PC{0,80}", n in 0u32..3) {
        let mut room = ready(&[]);
        room.ours.set(bright(5));
        room.ours.next(room.now);
        for message in [text.clone(), format!("{{\"id\":{n},\"result\":{text:?}}}"), format!("{{\"id\":{n},\"error\":{text:?}}}")] {
            let packet = crate::packet::encode(id(123), n, &token(), message.as_bytes()).unwrap();
            room.ours.received(&packet, room.now);
        }
        room.ours.received(&bytes, room.now);
        room.run_for(MS(10_000));
    }
}
