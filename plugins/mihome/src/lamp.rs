//! One Yeelight bulb, through Mi Home's protocol: what to send next, and what it shows.

use std::time::Duration;

use serde_json::{Value, json};

use crate::packet::{DeviceId, Token};
use crate::session::{Method, Outcome, Session, Status, Step};
use crate::{Device, Do, Event, Info, Moment, models};

/// How long a change takes to fade, in milliseconds. Same as the C# app over this protocol.
const FADE: u32 = 500;
const READ_EVERY: Duration = Duration::from_secs(5);
/// Changes go before readings, but a lamp that follows the PC all day must still be read now and then.
const READ_AT_LEAST: Duration = Duration::from_secs(20);
const INFO_AGAIN_AFTER: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the lamp can't show that value")]
pub struct OutOfRange;

/// 1 to 100 percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Brightness(u8);

impl Brightness {
    pub fn new(percent: u8) -> Result<Self, OutOfRange> {
        if (1..=100).contains(&percent) { Ok(Self(percent)) } else { Err(OutOfRange) }
    }
}

/// A white between 1700 (warm) and 6500 (cool) kelvin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kelvin(u16);

impl Kelvin {
    pub fn new(kelvin: u16) -> Result<Self, OutOfRange> {
        if (1700..=6500).contains(&kelvin) { Ok(Self(kelvin)) } else { Err(OutOfRange) }
    }

    pub fn get(self) -> u16 {
        self.0
    }

    /// The white that looks closest to a colour, or None when it isn't a white.
    ///
    /// A white mixed from red, green and blue is much dimmer than the bulb's own white LEDs, so the C# app sends a
    /// chosen near-white this way. It doesn't do that while the lamp follows the PC.
    pub fn closest_to(color: Rgb) -> Option<Self> {
        const MOST_SATURATION: f64 = 0.24;
        // Black-body white points (Tanner Helland's fit).
        const WHITES: [(u16, [f64; 3]); 12] = [
            (1700, [255.0, 121.0, 0.0]),
            (2000, [255.0, 137.0, 14.0]),
            (2500, [255.0, 159.0, 70.0]),
            (2700, [255.0, 167.0, 87.0]),
            (3000, [255.0, 177.0, 110.0]),
            (3500, [255.0, 196.0, 137.0]),
            (4000, [255.0, 209.0, 163.0]),
            (4500, [255.0, 219.0, 186.0]),
            (5000, [255.0, 228.0, 206.0]),
            (5500, [255.0, 236.0, 224.0]),
            (6000, [255.0, 243.0, 239.0]),
            (6500, [255.0, 249.0, 253.0]),
        ];
        let parts = [color.r, color.g, color.b].map(f64::from);
        let (most, least) = (parts.iter().copied().fold(0.0, f64::max), parts.iter().copied().fold(255.0, f64::min));
        // Dark colours aren't whites to light a room with, and a strong tint must stay a colour.
        if most < 128.0 || (most - least) / most > MOST_SATURATION {
            return None;
        }
        // Compare the tint only: scale so the brightest part is 255, as in the table.
        let distance = |white: &[f64; 3]| -> f64 { white.iter().zip(parts).map(|(w, p)| (w - p * 255.0 / most).powi(2)).sum() };
        WHITES.iter().min_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1))).map(|(kelvin, _)| Self(*kelvin))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Color(Rgb),
    White(Kelvin),
}

/// What to change. Whatever is None stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Change {
    pub on: Option<bool>,
    pub brightness: Option<Brightness>,
    pub tone: Option<Tone>,
}

/// What the bulb says it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub on: bool,
    pub brightness: u32,
    /// 1 colour, 2 white, 3 hue and saturation.
    pub mode: u32,
    /// The last white. The bulb remembers it while it shows a colour.
    pub kelvin: u32,
    /// The last colour, as 0xRRGGBB. The bulb remembers it while it shows a white.
    pub rgb: u32,
}

impl Reading {
    pub fn is_white(&self) -> bool {
        self.mode == 2
    }

    /// Bulbs send numbers as text or as numbers, depending on their software. Anything else is not a reading.
    fn read(answer: &Value) -> Option<Self> {
        let number = |i| match answer.get(i)? {
            Value::String(text) => text.parse().ok(),
            other => other.as_u64().and_then(|n| u32::try_from(n).ok()),
        };
        let on = match answer.get(0)?.as_str()? {
            "on" => true,
            "off" => false,
            _ => return None,
        };
        Some(Self { on, brightness: number(1)?, rgb: number(2)? & 0xFF_FFFF, kelvin: number(3)?, mode: number(4)? })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Power(bool),
    Brightness(Brightness),
    Tone(Tone),
}

impl Command {
    fn message(self) -> (Method, Value) {
        match self {
            Command::Power(on) => (Method::LampPower, json!([if on { "on" } else { "off" }, "smooth", FADE])),
            Command::Brightness(b) => (Method::LampBrightness, json!([b.0, "smooth", FADE])),
            Command::Tone(Tone::Color(c)) => (Method::LampColor, json!([u32::from_be_bytes([0, c.r, c.g, c.b]), "smooth", FADE])),
            Command::Tone(Tone::White(k)) => (Method::LampWhite, json!([k.0, "smooth", FADE])),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Info,
    Read,
    Set(Command),
}

#[derive(Debug, Clone)]
pub struct Lamp {
    session: Session,
    asked: Option<Asked>,
    /// The newest wish for each value. Older ones are never sent: a lamp can't catch up with every step of a slider.
    wanted: Change,
    known: bool,
    finished: bool,
    /// Read before the first change, so the app can see what somebody else set in the meantime.
    read_first: bool,
    next_info: Moment,
    next_read: Moment,
    shown: Option<Reading>,
}

impl Lamp {
    pub fn new(device: DeviceId, token: Token) -> Self {
        Self {
            session: Session::new(device, token),
            asked: None,
            wanted: Change::default(),
            known: false,
            finished: false,
            read_first: true,
            next_info: Moment::ZERO,
            next_read: Moment::ZERO,
            shown: None,
        }
    }

    /// Asks for a change. "Off" drops everything else that was waiting: a bulb that is off refuses it.
    pub fn set(&mut self, change: Change) {
        if change.on == Some(false) {
            self.wanted = Change { on: Some(false), ..Change::default() };
        } else {
            self.wanted.on = change.on.or(self.wanted.on);
            self.wanted.brightness = change.brightness.or(self.wanted.brightness);
            self.wanted.tone = change.tone.or(self.wanted.tone);
        }
        // A refused value isn't tried again when there is a newer one.
        if let Some(Asked::Set(command)) = self.asked
            && !self.still_wants(command)
            && self.session.drop_second_try()
        {
            self.asked = None;
        }
    }

    /// Looks for a lost lamp now, for example because a search found its new address.
    pub fn look_now(&mut self) {
        self.session.look_now();
    }

    /// Whether nothing newer has replaced this command.
    fn still_wants(&self, command: Command) -> bool {
        let going_off = self.wanted.on == Some(false);
        match command {
            Command::Power(_) => self.wanted.on.is_none(),
            Command::Brightness(_) => self.wanted.brightness.is_none() && !going_off,
            Command::Tone(_) => self.wanted.tone.is_none() && !going_off,
        }
    }

    /// Power first, because a bulb that is off refuses the rest.
    fn take_wanted(&mut self) -> Option<Command> {
        let wanted = &mut self.wanted;
        wanted
            .on
            .take()
            .map(Command::Power)
            .or_else(|| wanted.brightness.take().map(Command::Brightness))
            .or_else(|| wanted.tone.take().map(Command::Tone))
    }

    /// What to ask now, or when there will be something to ask.
    fn choose(&mut self, now: Moment) -> Result<Asked, Moment> {
        if !self.known {
            return if now >= self.next_info { Ok(Asked::Info) } else { Err(self.next_info) };
        }
        if self.read_first || now >= self.next_read + (READ_AT_LEAST - READ_EVERY) {
            return Ok(Asked::Read);
        }
        if let Some(command) = self.take_wanted() {
            return Ok(Asked::Set(command));
        }
        if now >= self.next_read { Ok(Asked::Read) } else { Err(self.next_read) }
    }

    fn done(&mut self, outcome: Outcome, now: Moment, events: &mut Vec<Event<Reading>>) {
        match (self.asked.take(), outcome) {
            (Some(Asked::Info), Outcome::Answer(answer)) => match Info::read(&answer) {
                Some(info) => {
                    let model = info.model.clone();
                    events.push(Event::Info(info));
                    // Never send lamp commands to something that isn't a lamp.
                    self.known = models::is_lamp(&model);
                    self.finished = !self.known;
                    if self.finished {
                        events.push(Event::NotSupported { model });
                    }
                }
                None => self.next_info = now + INFO_AGAIN_AFTER,
            },
            (Some(Asked::Info), Outcome::Refused(why)) => {
                self.next_info = now + INFO_AGAIN_AFTER;
                events.push(Event::Refused { method: Method::Info.name(), why });
            }
            (Some(Asked::Read), Outcome::Answer(answer)) => {
                self.read_first = false;
                self.next_read = now + READ_EVERY;
                if let Some(reading) = Reading::read(&answer).filter(|r| self.shown != Some(*r)) {
                    self.shown = Some(reading);
                    events.push(Event::Shows(reading));
                }
            }
            (Some(Asked::Read), Outcome::Refused(_)) => {
                // It comes round again by itself, so nobody needs to hear about it.
                self.read_first = false;
                self.next_read = now + READ_EVERY;
            }
            // Look soon at what the change did.
            (Some(Asked::Set(_)), Outcome::Answer(_)) => self.next_read = self.next_read.min(now + Duration::from_secs(1)),
            (Some(Asked::Set(command)), Outcome::Refused(why)) => {
                if self.still_wants(command) {
                    events.push(Event::Refused { method: command.message().0.name(), why });
                }
            }
            (Some(Asked::Info), Outcome::Missed) => self.next_info = now + INFO_AGAIN_AFTER,
            // Only silence gets here, and then the lamp counts as gone.
            (_, Outcome::Unanswered) => {
                self.read_first = true;
                // Kept, a change would come true hours later. And what it shows when it is back is news again.
                self.wanted = Change::default();
                self.shown = None;
            }
            // A late answer to an old question doesn't mean this one was heard.
            (asked, Outcome::Missed) => {
                self.read_first = true;
                // Setting a value twice does no harm. Losing it does.
                if let Some(Asked::Set(command)) = asked
                    && self.still_wants(command)
                {
                    match command {
                        Command::Power(on) => self.wanted.on = Some(on),
                        Command::Brightness(b) => self.wanted.brightness = Some(b),
                        Command::Tone(tone) => self.wanted.tone = Some(tone),
                    }
                }
            }
            (None, _) => {}
        }
    }
}

impl Device for Lamp {
    type State = Reading;

    fn next(&mut self, now: Moment) -> (Do, Vec<Event<Reading>>) {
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
                    Ok(asked) => {
                        let (method, params) = match asked {
                            Asked::Info => (Method::Info, json!([])),
                            Asked::Read => (Method::LampRead, json!(["power", "bright", "rgb", "ct", "color_mode"])),
                            Asked::Set(command) => command.message(),
                        };
                        self.session.ask(method, params);
                        self.asked = Some(asked);
                    }
                    Err(at) => return (Do::WaitUntil(at), events),
                },
            }
        }
    }

    fn received(&mut self, packet: &[u8], now: Moment) -> Vec<Event<Reading>> {
        self.session.received(packet, now);
        let status: Option<Status> = self.session.changed();
        status.map(Event::Status).into_iter().collect()
    }
}

#[cfg(test)]
mod tests;
