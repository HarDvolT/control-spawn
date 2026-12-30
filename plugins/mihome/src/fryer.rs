//! One air fryer. **Read only.**
//!
//! Nothing here can start, stop, heat or change anything: the messages for that (`set_properties` and `action`) don't
//! exist in this library. The app gets those later, with its own confirmation.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use serde_json::{Value, json};

use crate::packet::{DeviceId, Token};
use crate::session::{Method, Outcome, Session, Step};
use crate::{Device, Do, Event, Info, Moment};

mod tables;

const READ_EVERY: Duration = Duration::from_secs(5);
/// Settings like the mode rarely change, so only every sixth reading asks for everything.
const WHOLE_READING_EVERY: u32 = 6;
const INFO_AGAIN_AFTER: Duration = Duration::from_secs(30);
/// How many values fit in one question.
const AT_ONCE: usize = 10;
/// What changes while it cooks.
const LIVE: [&str; 7] = ["status", "fault", "target-time", "target-temperature", "left-time", "turn-pot", "turn-pot-config"];

/// One thing a fryer can report.
#[derive(Debug, PartialEq, Eq)]
pub struct Property {
    pub siid: u32,
    pub piid: u32,
    pub name: &'static str,
    pub unit: Option<&'static str>,
    /// What the numbers 0, 1, 2 and so on mean. Empty for a plain value.
    pub labels: &'static [&'static str],
}

/// Only for a model we know exactly. Another fryer may use the same numbers for something else.
pub fn properties(model: &str) -> Option<&'static [Property]> {
    match model {
        "careli.fryer.maf10a" => Some(tables::MAF10A),
        "careli.fryer.maf02" => Some(tables::MAF02),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Scheduled,
    Preheating,
    Cooking,
    Paused,
    Done,
    Fault,
    Unknown,
}

/// What the fryer reports. A value it didn't send is None, never a guess. Neither model reports the temperature it has
/// now, only the one it was set to.
#[derive(Debug, Clone, PartialEq)]
pub struct FryerState {
    pub phase: Phase,
    /// In °C.
    pub target_temperature: Option<f64>,
    pub target_minutes: Option<f64>,
    pub minutes_left: Option<f64>,
    /// The fryer asks to turn the food.
    pub turn_food: bool,
    pub values: Vec<Reported>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reported {
    pub property: &'static Property,
    pub value: Option<Value>,
}

impl Reported {
    /// The value in words, for example "keeping-warm".
    pub fn label(&self) -> Option<&'static str> {
        let number = usize::try_from(self.value.as_ref()?.as_u64()?).ok()?;
        self.property.labels.get(number).copied()
    }
}

type Values = BTreeMap<(u32, u32), Value>;

impl FryerState {
    fn from(properties: &'static [Property], values: &Values) -> Self {
        let value = |p: &Property| values.get(&(p.siid, p.piid));
        let number = |name| properties.iter().find(|p| p.name == name).and_then(value).and_then(Value::as_f64);
        let whole = |name| number(name).filter(|n| n.fract() == 0.0).map(|n| n as i64);
        let phase = match whole("status") {
            _ if number("fault").is_some_and(|fault| fault > 0.0) => Phase::Fault,
            Some(0 | 1) => Phase::Idle,
            Some(2 | 8 | 9 | 11) => Phase::Paused,
            Some(3) => Phase::Scheduled,
            // Keeping warm, roasting crisp and degreasing count as cooking.
            Some(4 | 10 | 13 | 14) => Phase::Cooking,
            Some(5) => Phase::Preheating,
            Some(6 | 7 | 12) => Phase::Done,
            _ => Phase::Unknown,
        };
        Self {
            phase,
            target_temperature: number("target-temperature"),
            target_minutes: number("target-time"),
            minutes_left: number("left-time"),
            turn_food: whole("turn-pot") == Some(2),
            values: properties.iter().map(|property| Reported { property, value: value(property).cloned() }).collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Fryer {
    session: Session,
    /// None until the fryer has told us its model.
    properties: Option<&'static [Property]>,
    finished: bool,
    next_info: Moment,
    next_read: Moment,
    readings: u32,
    /// The questions left in this reading.
    to_ask: VecDeque<Vec<&'static Property>>,
    asked: Vec<&'static Property>,
    values: Values,
    shown: Option<FryerState>,
}

impl Fryer {
    pub fn new(device: DeviceId, token: Token) -> Self {
        Self {
            session: Session::new(device, token),
            properties: None,
            finished: false,
            next_info: Moment::ZERO,
            next_read: Moment::ZERO,
            readings: 0,
            to_ask: VecDeque::new(),
            asked: vec![],
            values: Values::new(),
            shown: None,
        }
    }

    /// Reads soon instead of at the next turn, for example after somebody pressed a button.
    pub fn read_now(&mut self) {
        self.next_read = Moment::ZERO;
    }

    /// Looks for a lost fryer now, for example because a search found its new address.
    pub fn look_now(&mut self) {
        self.session.look_now();
    }

    /// The next question, or when there will be one.
    fn choose(&mut self, now: Moment) -> Result<(Method, Value), Moment> {
        let Some(properties) = self.properties else {
            return if now >= self.next_info { Ok((Method::Info, json!([]))) } else { Err(self.next_info) };
        };
        if self.to_ask.is_empty() {
            if now < self.next_read {
                return Err(self.next_read);
            }
            self.next_read = now + READ_EVERY;
            let whole = self.readings.is_multiple_of(WHOLE_READING_EVERY);
            let wanted: Vec<_> = properties.iter().filter(|p| whole || LIVE.contains(&p.name)).collect();
            self.to_ask = wanted.chunks(AT_ONCE).map(<[_]>::to_vec).collect();
        }
        self.asked = self.to_ask.pop_front().unwrap_or_default();
        let device = self.session.device().get().to_string();
        let params = self.asked.iter().map(|p| json!({ "did": device, "siid": p.siid, "piid": p.piid })).collect();
        Ok((Method::GetProperties, Value::Array(params)))
    }

    fn done(&mut self, outcome: Outcome, now: Moment, events: &mut Vec<Event<FryerState>>) {
        let Some(properties) = self.properties else {
            self.next_info = now + INFO_AGAIN_AFTER;
            match outcome {
                Outcome::Answer(answer) => {
                    if let Some(info) = Info::read(&answer) {
                        let model = info.model.clone();
                        events.push(Event::Info(info));
                        self.properties = self::properties(&model);
                        self.finished = self.properties.is_none();
                        if self.finished {
                            events.push(Event::NotSupported { model });
                        }
                    }
                }
                Outcome::Refused(why) => events.push(Event::Refused { method: Method::Info.name(), why }),
                Outcome::Missed => {}
                // The session waits by itself before it looks again.
                Outcome::Unanswered => self.next_info = now,
            }
            return;
        };
        match outcome {
            Outcome::Answer(answer) => {
                // A value it leaves out this time is unknown now, not the same as before.
                for p in self.asked.drain(..) {
                    self.values.remove(&(p.siid, p.piid));
                }
                for item in answer.as_array().into_iter().flatten() {
                    let number = |name| item.get(name).and_then(Value::as_i64);
                    let place = |name| number(name).and_then(|n| u32::try_from(n).ok());
                    if let (Some(0), Some(siid), Some(piid), Some(value)) =
                        (number("code"), place("siid"), place("piid"), item.get("value"))
                    {
                        self.values.insert((siid, piid), value.clone());
                    }
                }
                // Half a reading could show a new time beside an old status.
                if self.to_ask.is_empty() {
                    self.readings = self.readings.wrapping_add(1);
                    let state = FryerState::from(properties, &self.values);
                    if self.shown.as_ref() != Some(&state) {
                        self.shown = Some(state.clone());
                        events.push(Event::Shows(state));
                    }
                }
            }
            Outcome::Refused(why) => {
                self.start_over();
                events.push(Event::Refused { method: Method::GetProperties.name(), why });
            }
            // It reads again at its usual time.
            Outcome::Missed => self.start_over(),
            Outcome::Unanswered => {
                self.start_over();
                self.next_read = now;
            }
        }
    }

    /// The next reading asks for everything.
    fn start_over(&mut self) {
        self.to_ask.clear();
        self.readings = 0;
    }
}

impl Device for Fryer {
    type State = FryerState;

    fn next(&mut self, now: Moment) -> (Do, Vec<Event<FryerState>>) {
        let mut events = vec![];
        loop {
            if self.finished {
                return (Do::Finished, events);
            }
            let step = self.session.next(now);
            events.extend(self.session.changed().map(Event::Status));
            match step {
                Step::Send(packet) => return (Do::Send(packet), events),
                Step::WaitUntil(at) => return (Do::WaitUntil(at), events),
                Step::Done(outcome) => self.done(outcome, now, &mut events),
                Step::Ready => match self.choose(now) {
                    Ok((method, params)) => self.session.ask(method, params),
                    Err(at) => return (Do::WaitUntil(at), events),
                },
            }
        }
    }

    fn received(&mut self, packet: &[u8], now: Moment) -> Vec<Event<FryerState>> {
        self.session.received(packet, now);
        self.session.changed().map(Event::Status).into_iter().collect()
    }
}

#[cfg(test)]
mod tests;
