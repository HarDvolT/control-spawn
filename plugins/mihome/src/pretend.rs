//! A pretend device and a pretend network, on a clock that we move. Every number and token here is made up.

use std::collections::VecDeque;
use std::time::Duration;

use serde_json::{Value, json};

use crate::packet::{self, DeviceId, Token};
use crate::{Device, Do, Event, Moment};

pub const MS: fn(u64) -> Duration = Duration::from_millis;
pub const LAMP: &str = "yeelink.light.color5";
pub const FRYER: &str = "careli.fryer.maf10a";

pub fn id(n: u32) -> DeviceId {
    DeviceId::new(n).unwrap()
}

pub fn token() -> Token {
    Token::new([7; 16])
}

/// How the pretend device treats one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Fine,
    SaysNo,
    Silent,
    /// Answers an older question first, then this one.
    OldAnswerFirst,
    /// Answers only an older question.
    OldAnswerOnly,
    /// Does it, but answers after this many milliseconds.
    Late(u64),
    /// The right key, but not something we can read.
    Unreadable,
}

pub struct Pretend {
    pub id: DeviceId,
    pub token: Token,
    pub model: &'static str,
    pub plugged_in: bool,
    /// For the next commands, in order. After that it is fine.
    pub moods: VecDeque<Mood>,
    pub hellos: Vec<Moment>,
    /// When, the message, and the time stamp on it.
    pub asked: Vec<(Moment, Value, u32)>,
    pub power: String,
    pub bright: u64,
    pub rgb: u64,
    pub ct: u64,
    pub mode: u64,
    /// What a fryer reports for (siid, piid). Everything else is 1.
    pub values: Vec<(u64, u64, Value)>,
    /// (siid, piid) that it has no value for.
    pub missing: Vec<(u64, u64)>,
}

impl Pretend {
    pub fn new(model: &'static str, moods: &[Mood]) -> Self {
        Self {
            id: id(123),
            token: token(),
            model,
            plugged_in: true,
            moods: moods.iter().copied().collect(),
            hellos: vec![],
            asked: vec![],
            power: "on".into(),
            bright: 100,
            rgb: 1,
            ct: 4000,
            mode: 1,
            values: vec![],
            missing: vec![],
        }
    }

    pub fn methods(&self) -> Vec<&str> {
        self.asked.iter().map(|(_, ask, _)| ask["method"].as_str().unwrap()).collect()
    }

    /// Its clock started 1000 seconds before ours.
    fn stamp(&self, now: Moment) -> u32 {
        1000 + now.as_secs() as u32
    }

    fn say(&self, message: &Value, now: Moment) -> Vec<u8> {
        packet::encode(self.id, self.stamp(now), &self.token, message.to_string().as_bytes()).unwrap()
    }

    /// What it sends back, and after how long.
    pub fn hears(&mut self, packet: &[u8], now: Moment) -> Vec<(Duration, Vec<u8>)> {
        if packet == packet::hello() {
            self.hellos.push(now);
            if !self.plugged_in {
                return vec![];
            }
            let mut answer = packet::hello();
            answer[8..12].copy_from_slice(&self.id.get().to_be_bytes());
            answer[12..16].copy_from_slice(&self.stamp(now).to_be_bytes());
            return vec![(Duration::ZERO, answer.to_vec())];
        }
        // A real device says nothing at all to a wrong token.
        let Ok(message) = packet::decode(packet, &self.token) else { return vec![] };
        assert_eq!(message.last(), Some(&0));
        let ask: Value = serde_json::from_slice(&message[..message.len() - 1]).unwrap();
        self.asked.push((now, ask.clone(), packet::read_header(packet).unwrap().stamp));
        if !self.plugged_in {
            return vec![];
        }
        let number = ask["id"].as_u64().unwrap();
        let old = self.say(&json!({ "id": number - 1, "result": ["ok"] }), now);
        match self.moods.pop_front().unwrap_or(Mood::Fine) {
            Mood::Silent => vec![],
            Mood::SaysNo => {
                let no = json!({ "id": number, "error": { "code": -5000, "message": "command error" } });
                vec![(Duration::ZERO, self.say(&no, now))]
            }
            Mood::OldAnswerOnly => vec![(Duration::ZERO, old)],
            Mood::Unreadable => {
                vec![(Duration::ZERO, packet::encode(self.id, self.stamp(now), &self.token, b"{\"id\":").unwrap())]
            }
            Mood::OldAnswerFirst => vec![(Duration::ZERO, old), (Duration::ZERO, self.does(&ask, now))],
            Mood::Fine => vec![(Duration::ZERO, self.does(&ask, now))],
            Mood::Late(ms) => vec![(MS(ms), self.does(&ask, now))],
        }
    }

    fn does(&mut self, ask: &Value, now: Moment) -> Vec<u8> {
        let params = &ask["params"];
        let ok = json!(["ok"]);
        let result = match ask["method"].as_str().unwrap() {
            "miIO.info" => json!({ "model": self.model, "fw_ver": "1.0", "mac": "00:00:5E:00:53:01" }),
            "get_prop" => json!([self.power, self.bright.to_string(), self.rgb, self.ct.to_string(), self.mode]),
            "set_power" => {
                self.power = params[0].as_str().unwrap().into();
                ok
            }
            "set_bright" => {
                self.bright = params[0].as_u64().unwrap();
                ok
            }
            "set_rgb" => {
                (self.rgb, self.mode) = (params[0].as_u64().unwrap(), 1);
                ok
            }
            "set_ct_abx" => {
                (self.ct, self.mode) = (params[0].as_u64().unwrap(), 2);
                ok
            }
            "get_properties" => params.as_array().unwrap().iter().map(|p| self.property(p)).collect(),
            other => panic!("nobody may send {other}"),
        };
        self.say(&json!({ "id": ask["id"], "result": result }), now)
    }

    fn property(&self, asked: &Value) -> Value {
        assert_eq!(asked["did"], self.id.get().to_string());
        let place = (asked["siid"].as_u64().unwrap(), asked["piid"].as_u64().unwrap());
        if self.missing.contains(&place) {
            return json!({ "siid": place.0, "piid": place.1, "code": -4001 });
        }
        let value = self.values.iter().find(|v| (v.0, v.1) == place).map_or(json!(1), |v| v.2.clone());
        json!({ "siid": place.0, "piid": place.1, "code": 0, "value": value })
    }
}

/// A device of ours, the pretend one, and the packets on their way back.
pub struct Room<D: Device> {
    pub ours: D,
    pub theirs: Pretend,
    pub now: Moment,
    pub events: Vec<(Moment, Event<D::State>)>,
    on_the_way: Vec<(Moment, Vec<u8>)>,
}

impl<D: Device> Room<D> {
    pub fn new(ours: D, theirs: Pretend) -> Self {
        Self { ours, theirs, now: Moment::ZERO, events: vec![], on_the_way: vec![] }
    }

    fn keep(&mut self, events: Vec<Event<D::State>>) {
        self.events.extend(events.into_iter().map(|e| (self.now, e)));
    }

    pub fn run_until(&mut self, end: Moment) {
        for _ in 0..200_000 {
            if let Some(i) = self.on_the_way.iter().position(|(at, _)| *at <= self.now) {
                let (_, packet) = self.on_the_way.remove(i);
                let events = self.ours.received(&packet, self.now);
                self.keep(events);
                continue;
            }
            let (step, events) = self.ours.next(self.now);
            self.keep(events);
            match step {
                Do::Send(packet) => {
                    let answers = self.theirs.hears(&packet, self.now);
                    self.on_the_way.extend(answers.into_iter().map(|(after, p)| (self.now + after, p)));
                }
                Do::WaitUntil(at) => {
                    assert!(at > self.now, "it waits for a moment that has passed");
                    let next = self.on_the_way.iter().map(|(at, _)| *at).fold(at, Ord::min);
                    self.now = next.min(end);
                    if next >= end {
                        return;
                    }
                }
                Do::Finished => {
                    self.now = end;
                    return;
                }
            }
        }
        panic!("it never waits");
    }

    pub fn run_for(&mut self, time: Duration) {
        self.run_until(self.now + time);
    }

    pub fn statuses(&self) -> Vec<crate::Status> {
        self.events.iter().filter_map(|(_, e)| if let Event::Status(s) = e { Some(*s) } else { None }).collect()
    }

    pub fn refused(&self) -> Vec<&'static str> {
        self.events.iter().filter_map(|(_, e)| if let Event::Refused { method, .. } = e { Some(*method) } else { None }).collect()
    }

    /// Hellos and commands together.
    pub fn most_in_a_minute(&self) -> usize {
        let mut times: Vec<_> = self.theirs.asked.iter().map(|a| a.0).chain(self.theirs.hellos.iter().copied()).collect();
        times.sort();
        (0..times.len()).map(|i| times[i..].iter().filter(|t| **t < times[i] + MS(60_000)).count()).max().unwrap_or(0)
    }
}
