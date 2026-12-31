use cs_model::{Kelvin, Rgb};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;

const MS: fn(u64) -> Duration = Duration::from_millis;

/// How the pretend bulb treats one question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mood {
    Fine,
    SaysNo,
    Silent,
    /// Answers an older question first, then this one.
    LateAnswerFirst,
    HangsUp,
}

/// A pretend bulb and the plugin's network part, on a clock that we move.
struct Room {
    lamp: Lamp,
    now: Moment,
    reachable: bool,
    moods: Vec<Mood>,
    power: String,
    bright: u64,
    rgb: u64,
    asked: Vec<(Moment, Value)>,
    events: Vec<(Moment, Event)>,
}

impl Room {
    fn new(moods: &[Mood]) -> Self {
        let moods = moods.iter().rev().copied().collect();
        let (lamp, now) = (Lamp::default(), Moment::ZERO);
        Self { lamp, now, reachable: true, moods, power: "on".into(), bright: 100, rgb: 1, asked: vec![], events: vec![] }
    }

    fn keep(&mut self, events: Vec<Event>) {
        self.events.extend(events.into_iter().map(|e| (self.now, e)));
    }

    fn run_until(&mut self, end: Moment) {
        // Every step sends, connects, closes or waits, so a loop that never ends is a fault in the lamp.
        for _ in 0..100_000 {
            let (step, events) = self.lamp.next(self.now);
            self.keep(events);
            match step {
                Do::Connect if self.reachable => self.lamp.connected(self.now),
                Do::Connect => {
                    let events = self.lamp.lost(self.now);
                    self.keep(events);
                }
                Do::Send(line) => self.answer(serde_json::from_slice(&line).unwrap()),
                Do::Close => {}
                Do::WaitUntil(at) if at >= end => {
                    self.now = end;
                    return;
                }
                Do::WaitUntil(at) => {
                    assert!(at > self.now, "it waits for a moment that has passed");
                    self.now = at;
                }
                Do::WaitForConnection => unreachable!("the pretend connection is instant"),
            }
        }
        panic!("the lamp never waits");
    }

    fn answer(&mut self, ask: Value) {
        self.asked.push((self.now, ask.clone()));
        let mood = self.moods.pop().unwrap_or(Mood::Fine);
        let id = ask["id"].as_u64().unwrap();
        let mut lines = String::new();
        match mood {
            _ if !self.reachable => return,
            Mood::Silent => return,
            Mood::HangsUp => {
                let events = self.lamp.lost(self.now);
                return self.keep(events);
            }
            Mood::SaysNo => {
                lines = format!("{}\r\n", json!({"id": id, "error": {"code": -1, "message": "client quota exceeded"}}));
            }
            Mood::LateAnswerFirst | Mood::Fine => {
                if mood == Mood::LateAnswerFirst {
                    lines += &format!("{}\r\n", json!({"id": id.wrapping_sub(1), "result": ["ok"]}));
                }
                let value = &ask["params"][0];
                let result = match ask["method"].as_str().unwrap() {
                    "set_power" => {
                        self.power = value.as_str().unwrap().into();
                        json!(["ok"])
                    }
                    "set_bright" => {
                        self.bright = value.as_u64().unwrap();
                        json!(["ok"])
                    }
                    "set_rgb" => {
                        self.rgb = value.as_u64().unwrap();
                        json!(["ok"])
                    }
                    _ => json!([self.power, self.bright.to_string(), self.rgb.to_string(), "4000", "1"]),
                };
                lines += &format!("{}\r\n", json!({"id": id, "result": result}));
            }
        }
        // In two pieces, as TCP may deliver it.
        let (first, second) = lines.as_bytes().split_at(lines.len() / 2);
        for piece in [first, second] {
            let events = self.lamp.received(piece, self.now);
            self.keep(events);
        }
    }

    fn set(&mut self, state: LightState) {
        self.lamp.set(&LightSet::new(state).unwrap());
    }

    fn count(&self, wanted: &Event) -> usize {
        self.events.iter().filter(|(_, e)| e == wanted).count()
    }
}

fn bright(percent: u8) -> LightState {
    LightState { brightness: Some(percent.try_into().unwrap()), ..LightState::default() }
}

fn color(b: u8) -> LightState {
    LightState { color: Some(Rgb { r: 0, g: 0, b }), ..LightState::default() }
}

#[test]
fn it_comes_online_and_shows_what_the_bulb_shows() {
    let mut room = Room::new(&[]);
    room.run_until(MS(100));
    assert_eq!(room.events[0].1, Event::Online);
    let Event::Shows(state) = &room.events[1].1 else { panic!() };
    assert_eq!((state.on, state.color), (Some(true), Some(Rgb { r: 0, g: 0, b: 1 })));
}

#[test]
fn a_no_or_a_late_answer_never_makes_it_offline() {
    let mut room = Room::new(&[Mood::Fine, Mood::SaysNo, Mood::LateAnswerFirst, Mood::SaysNo, Mood::LateAnswerFirst]);
    room.set(bright(40));
    room.run_until(MS(30_000));
    assert_eq!((room.count(&Event::Online), room.count(&Event::Offline)), (1, 0));
    assert_eq!(room.bright, 40);
}

#[test]
fn a_command_refused_once_is_asked_again() {
    let mut room = Room::new(&[Mood::SaysNo]);
    room.set(bright(40));
    room.run_until(MS(10_000));
    assert_eq!(room.bright, 40);
    assert!(!room.events.iter().any(|(_, e)| matches!(e, Event::Refused { .. })));
}

#[test]
fn a_command_refused_twice_is_reported_once_and_dropped() {
    let mut room = Room::new(&[Mood::SaysNo; 2]);
    room.set(bright(40));
    // The reading in between takes the second no, so say no to everything for a while.
    room.moods = vec![Mood::SaysNo; 6];
    room.run_until(MS(20_000));
    let why = "client quota exceeded".to_owned();
    assert_eq!(room.count(&Event::Refused { method: "set_bright", why }), 1);
    assert_eq!((room.bright, room.count(&Event::Offline)), (100, 0));
}

#[test]
fn a_short_gap_is_not_shown_and_the_change_still_arrives() {
    let mut room = Room::new(&[Mood::Fine, Mood::HangsUp]);
    room.run_until(MS(500));
    room.set(bright(40));
    room.run_until(MS(10_000));
    assert_eq!((room.bright, room.count(&Event::Offline)), (40, 0));
}

#[test]
fn short_gaps_hours_apart_do_not_add_up() {
    let mut room = Room::new(&[]);
    for hour in 1..=5 {
        room.run_until(MS(hour * 3_600_000));
        room.moods = vec![Mood::HangsUp];
    }
    room.run_until(MS(6 * 3_600_000));
    assert_eq!(room.count(&Event::Offline), 0);
}

#[test]
fn an_answer_to_an_older_question_says_nothing_about_this_one() {
    let mut lamp = Lamp::default();
    lamp.next(MS(0));
    lamp.connected(MS(0));
    let (Do::Send(_), _) = lamp.next(MS(0)) else { panic!() };
    let old = b"{\"id\":0,\"result\":[\"on\",\"1\",\"1\",\"4000\",\"1\"]}\r\n";
    assert_eq!(lamp.received(old, MS(10)), vec![]);
    // Still waiting for the real one.
    assert_eq!(lamp.next(MS(10)).0, Do::WaitUntil(ANSWER_WITHIN));
}

#[test]
fn a_silent_bulb_goes_offline_and_is_looked_for_after_2_5_10_and_30_seconds() {
    let mut room = Room::new(&[]);
    room.run_until(MS(1_000));
    room.reachable = false;
    room.run_until(MS(300_000));
    assert_eq!(room.count(&Event::Offline), 1);
    // Asked at 5 s, no answer by 10 s, looked for at 12 s: that failed too.
    assert_eq!(room.events.last(), Some(&(MS(12_000), Event::Offline)));
    room.reachable = true;
    room.run_until(MS(331_000));
    let events = &room.events;
    assert!(matches!(events[..], [.., (_, Event::Online), (_, Event::Shows(_))]), "{events:?}");
}

#[test]
fn a_bulb_that_was_gone_says_what_it_shows_again_and_gets_nothing_from_before() {
    let mut room = Room::new(&[]);
    room.run_until(MS(1_000));
    room.reachable = false;
    room.set(bright(40));
    room.run_until(MS(60_000));
    room.reachable = true;
    room.run_until(MS(120_000));
    assert_eq!((room.count(&Event::Online), room.count(&Event::Offline)), (2, 1));
    let shown: Vec<_> = room.events.iter().filter_map(|(_, e)| if let Event::Shows(s) = e { Some(s) } else { None }).collect();
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert_eq!(shown[0], shown[1]);
    assert_eq!(room.bright, 100, "the change from before it was gone");
}

#[test]
fn a_change_that_arrives_after_the_bulb_was_lost_is_forgotten() {
    let mut room = Room::new(&[]);
    room.run_until(MS(1_000));
    room.reachable = false;
    room.run_until(MS(60_000));
    assert_eq!(room.count(&Event::Offline), 1);
    room.set(bright(40));
    room.reachable = true;
    room.run_until(MS(120_000));
    assert_eq!((room.count(&Event::Online), room.bright), (2, 100));
}

#[test]
fn a_bulb_that_lets_us_in_and_says_nothing_is_not_back() {
    let mut room = Room::new(&[Mood::Silent; 30]);
    room.run_until(MS(120_000));
    assert_eq!((room.count(&Event::Online), room.count(&Event::Offline)), (0, 1));
    assert!(room.asked.len() < 8, "it must wait longer each time, but asked {} times", room.asked.len());
}

#[test]
fn off_drops_what_was_waiting() {
    let mut room = Room::new(&[]);
    room.set(color(9));
    room.set(LightState { on: Some(false), ..LightState::default() });
    room.run_until(MS(10_000));
    assert_eq!((room.power.as_str(), room.rgb), ("off", 1));
}

#[test]
fn on_goes_before_colour_and_brightness() {
    let mut room = Room::new(&[]);
    room.set(LightState { on: Some(true), ..color(9) });
    room.set(bright(40));
    room.run_until(MS(3_500));
    let methods: Vec<_> = room.asked.iter().map(|(_, ask)| ask["method"].as_str().unwrap()).collect();
    assert_eq!(methods[..3], ["set_power", "set_rgb", "set_bright"]);
}

#[test]
fn a_lamp_that_follows_the_pc_is_still_read() {
    let mut room = Room::new(&[]);
    for step in 1..=600 {
        room.set(color((step % 250) as u8));
        room.run_until(MS(step * 100));
    }
    let reads = room.asked.iter().filter(|(_, ask)| ask["method"] == "get_prop").count();
    assert!((2..=5).contains(&reads), "{reads}");
}

#[test]
fn a_change_from_the_phone_shows_at_once() {
    let mut room = Room::new(&[]);
    room.run_until(MS(100));
    let events = room.lamp.received(b"{\"method\":\"props\",\"params\":{\"color_mode\":\"2\",\"ct\":\"2700\"}}\r\n", MS(120));
    let [Event::Shows(state)] = &events[..] else { panic!("{events:?}") };
    assert_eq!((state.color, state.kelvin.map(Kelvin::get)), (None, Some(2700)));
}

#[test]
fn what_the_bulb_says_unasked_waits_until_it_counts_as_there() {
    let mut lamp = Lamp::default();
    lamp.next(MS(0));
    lamp.connected(MS(0));
    lamp.next(MS(0));
    let unasked = b"{\"method\":\"props\",\"params\":{\"power\":\"on\"}}\r\n";
    assert_eq!(lamp.received(unasked, MS(10)), vec![]);
    let events = lamp.received(b"{\"id\":1,\"result\":[\"on\",\"1\",\"1\",\"4000\",\"1\"]}\r\n", MS(20));
    assert!(matches!(events[..], [Event::Online, Event::Shows(_)]), "{events:?}");
}

#[test]
fn a_line_without_an_end_closes_the_connection() {
    let mut lamp = Lamp::default();
    lamp.next(MS(0));
    lamp.connected(MS(0));
    for _ in 0..70 {
        lamp.received(&[b'x'; 1024], MS(1));
    }
    assert_eq!(lamp.next(MS(1)).0, Do::Close);
    assert!(matches!(lamp.next(MS(1)).0, Do::WaitUntil(_)));
}

proptest! {
    #[test]
    fn whatever_the_bulb_does_the_last_wish_arrives_within_the_limits(
        moods in prop::collection::vec(prop_oneof![
            4 => Just(Mood::Fine), 1 => Just(Mood::Silent), 1 => Just(Mood::LateAnswerFirst), 1 => Just(Mood::HangsUp)
        ], 0..40),
        wishes in prop::collection::vec((0u64..4000, 1u8..=100), 1..60),
    ) {
        let mut room = Room::new(&moods);
        let mut at_the_last = 0;
        for (wait, percent) in &wishes {
            at_the_last = room.events.len();
            room.set(bright(*percent));
            room.run_until(room.now + MS(*wait));
        }
        room.run_until(room.now + MS(1_500_000));
        // A bulb that was gone then, or went after, drops the wish. Sending it again is the core's choice.
        let (before, after) = room.events.split_at(at_the_last);
        let state = before.iter().rev().find(|(_, e)| matches!(e, Event::Online | Event::Offline));
        let gone = state.is_some_and(|(_, e)| *e == Event::Offline) || after.iter().any(|(_, e)| *e == Event::Offline);
        prop_assert!(gone || room.bright == u64::from(wishes[wishes.len() - 1].1));
        for (i, (start, _)) in room.asked.iter().enumerate() {
            let in_a_minute = room.asked[i..].iter().filter(|(t, _)| *t < *start + MS(60_000)).count();
            prop_assert!(in_a_minute <= 60);
            prop_assert!(room.asked.get(i + 1).is_none_or(|(next, _)| *next >= *start + MS(1_000)));
        }
    }

    #[test]
    fn no_bytes_can_make_it_panic(bytes in prop::collection::vec(any::<u8>(), 0..400), line in "\\PC{0,80}") {
        let mut lamp = Lamp::default();
        lamp.next(MS(0));
        lamp.connected(MS(0));
        lamp.next(MS(0));
        lamp.received(&bytes, MS(1));
        lamp.received(format!("{line}\r\n").as_bytes(), MS(2));
        super::super::read_reply(&bytes, "192.0.2.1".parse().unwrap()).ok();
        super::super::read_reply(format!("HTTP/1.1 200 OK\r\n{line}").as_bytes(), "192.0.2.1".parse().unwrap()).ok();
    }
}
