//! One bulb: what to send next, when it counts as gone, and when to look for it again.
//!
//! Today's app marks a lamp offline for 30 seconds after one odd answer. Here only silence does that:
//! - A "no" from the bulb is asked once more, then reported. The lamp stays online.
//! - An answer to an older question, or a line we don't understand, is skipped.
//! - A lost bulb is looked for after 2, 5, 10 and then every 30 seconds. A short gap is never shown.

use std::time::Duration;

use cs_model::{Brightness, LightSet, LightState};

use super::message::{Command, Message, Reading, Tone, read_line};
use crate::Moment;
use crate::pace::Pace;

const ANSWER_WITHIN: Duration = Duration::from_secs(5);
const READ_EVERY: Duration = Duration::from_secs(5);
/// Changes go before readings, but a lamp that follows the PC all day must still be read now and then.
const READ_AT_LEAST: Duration = Duration::from_secs(20);
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(2);
const LOOK_AGAIN: [Duration; 4] =
    [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(30)];
const LONGEST_LINE: usize = 64 * 1024;

/// What the plugin has to do now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    /// Open the connection, then call `connected` or `lost`.
    Connect,
    Send(Vec<u8>),
    /// Close the connection. No call back needed.
    Close,
    /// Nothing before this moment, unless something arrives or a change is asked for.
    WaitUntil(Moment),
    /// The connection is being opened.
    WaitForConnection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Online,
    Offline,
    /// What the bulb shows now. Only sent when it changed.
    Shows(LightState),
    /// The bulb said no twice.
    Refused {
        method: &'static str,
        why: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Down {
        again: Moment,
    },
    Connecting,
    Up,
    /// Still open, but not to be trusted any more.
    Broken {
        again: Moment,
    },
}

#[derive(Debug, Clone)]
struct Asked {
    id: u64,
    command: Command,
    until: Moment,
    second_time: bool,
}

/// The newest wish for each value. Older ones are never sent: a lamp can't catch up with every step of a slider.
#[derive(Debug, Clone, Default)]
struct Wanted {
    on: Option<bool>,
    tone: Option<Tone>,
    brightness: Option<Brightness>,
}

impl Wanted {
    /// Power first: a bulb that is off refuses the rest.
    fn take(&mut self) -> Option<Command> {
        self.on
            .take()
            .map(Command::Power)
            .or_else(|| self.tone.take().map(Command::Tone))
            .or_else(|| self.brightness.take().map(Command::Brightness))
    }

    fn is_empty(&self) -> bool {
        self.on.is_none() && self.tone.is_none() && self.brightness.is_none()
    }

    /// Whether this command is still what the user wants.
    fn still_wants(&self, command: Command) -> bool {
        let going_off = self.on == Some(false);
        match command {
            Command::Power(_) => self.on.is_none(),
            Command::Tone(_) => self.tone.is_none() && !going_off,
            Command::Brightness(_) => self.brightness.is_none() && !going_off,
            Command::Read => false,
        }
    }

    /// Puts back a command that may not have arrived, unless something newer replaced it.
    fn put_back(&mut self, command: Command) {
        if self.still_wants(command) {
            match command {
                Command::Power(on) => self.on = Some(on),
                Command::Tone(tone) => self.tone = Some(tone),
                Command::Brightness(b) => self.brightness = Some(b),
                Command::Read => {}
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Lamp {
    link: Link,
    /// Failures in a row. Only an answer clears it: a bulb that lets us in and then says nothing isn't back.
    failures: usize,
    online: Option<bool>,
    wanted: Wanted,
    asked: Option<Asked>,
    ask_again: Option<(Command, Moment)>,
    next_read: Moment,
    pace: Pace,
    next_id: u64,
    unread: Vec<u8>,
    reading: Reading,
    told: LightState,
}

impl Default for Lamp {
    fn default() -> Self {
        Self {
            link: Link::Down { again: Moment::ZERO },
            failures: 0,
            online: None,
            wanted: Wanted::default(),
            asked: None,
            ask_again: None,
            next_read: Moment::ZERO,
            // A bulb takes 60 commands a minute from one connection. Readings count too.
            pace: Pace::new(60, Duration::from_secs(1)),
            next_id: 1,
            unread: Vec::new(),
            reading: Reading::default(),
            told: LightState::default(),
        }
    }
}

impl Lamp {
    /// Asks for a change. "Off" drops everything else that was waiting: a bulb that is off can't take it.
    pub fn set(&mut self, set: &LightSet) {
        // A change asked for before the loss may only get here now, out of a queue.
        if self.online == Some(false) {
            return;
        }
        let set = set.get();
        if set.on == Some(false) {
            self.wanted = Wanted { on: Some(false), ..Wanted::default() };
        } else {
            self.wanted.on = set.on.or(self.wanted.on);
            self.wanted.tone = set.color.map(Tone::Color).or(set.kelvin.map(Tone::Kelvin)).or(self.wanted.tone);
            self.wanted.brightness = set.brightness.or(self.wanted.brightness);
        }
        if self.ask_again.is_some_and(|(command, _)| !self.wanted.still_wants(command)) {
            self.ask_again = None;
        }
    }

    /// What to do now. Call it again after every call here, and when the time it names has come.
    pub fn next(&mut self, now: Moment) -> (Do, Vec<Event>) {
        match self.link {
            Link::Down { again } if now >= again => {
                self.link = Link::Connecting;
                (Do::Connect, vec![])
            }
            Link::Down { again } => (Do::WaitUntil(again), vec![]),
            Link::Connecting => (Do::WaitForConnection, vec![]),
            Link::Broken { again } => {
                self.link = Link::Down { again };
                (Do::Close, vec![])
            }
            Link::Up => match &self.asked {
                Some(asked) if now >= asked.until => {
                    let events = self.lost(now);
                    (Do::Close, events)
                }
                Some(asked) => (Do::WaitUntil(asked.until), vec![]),
                None => (self.ask(now), vec![]),
            },
        }
    }

    fn ask(&mut self, now: Moment) -> Do {
        let again = self.ask_again.filter(|(_, at)| now >= *at);
        let overdue = now >= self.next_read + (READ_AT_LEAST - READ_EVERY);
        if again.is_none() && self.wanted.is_empty() && now < self.next_read {
            return Do::WaitUntil(self.ask_again.map_or(self.next_read, |(_, at)| at.min(self.next_read)));
        }
        let due = self.pace.due(now);
        if due > now {
            return Do::WaitUntil(due);
        }
        let command = if overdue {
            Command::Read
        } else if let Some((command, _)) = again {
            self.ask_again = None;
            command
        } else {
            self.wanted.take().unwrap_or(Command::Read)
        };
        let id = self.next_id;
        self.next_id += 1;
        self.pace.sent(now);
        self.asked = Some(Asked { id, command, until: now + ANSWER_WITHIN, second_time: again.is_some() && !overdue });
        Do::Send(command.encode(id))
    }

    pub fn connected(&mut self, now: Moment) {
        self.link = Link::Up;
        self.unread.clear();
        // The first question tells us whether the bulb is really there, and what it shows.
        self.next_read = now;
    }

    /// The connection couldn't be opened, or it closed.
    pub fn lost(&mut self, now: Moment) -> Vec<Event> {
        if matches!(self.link, Link::Down { .. } | Link::Broken { .. }) {
            return vec![];
        }
        let wait = LOOK_AGAIN[self.failures.min(LOOK_AGAIN.len() - 1)];
        self.failures += 1;
        self.link = Link::Down { again: now + wait };
        self.unread.clear();
        // Setting a value twice does no harm. Losing it does.
        if let Some(asked) = self.asked.take() {
            self.wanted.put_back(asked.command);
        }
        if let Some((command, _)) = self.ask_again.take() {
            self.wanted.put_back(command);
        }
        // The first failure after a good time may be a short gap, so it isn't shown yet.
        let gone = self.online != Some(false) && (self.online.is_none() || self.failures > 1);
        if gone {
            self.online = Some(false);
            // What it shows when it is back is news again, even if it is the same. Nothing from before goes with it.
            self.told = LightState::default();
            self.reading = Reading::default();
        }
        if self.online == Some(false) {
            // Kept, a change would come true hours later, over what somebody did at the switch.
            self.wanted = Wanted::default();
        }
        if gone { vec![Event::Offline] } else { vec![] }
    }

    pub fn received(&mut self, bytes: &[u8], now: Moment) -> Vec<Event> {
        let mut events = vec![];
        if self.link != Link::Up {
            return events;
        }
        self.unread.extend_from_slice(bytes);
        while let Some(end) = self.unread.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.unread.drain(..=end).collect();
            if let Some(message) = read_line(&line) {
                self.heard(message, now, &mut events);
            }
        }
        if self.unread.len() > LONGEST_LINE {
            // No bulb talks like this. Start over with a clean connection.
            events.extend(self.lost(now));
            if let Link::Down { again } = self.link {
                self.link = Link::Broken { again };
            }
        }
        events
    }

    fn heard(&mut self, message: Message, now: Moment, events: &mut Vec<Event>) {
        let id = match &message {
            Message::Changed(reading) => {
                self.shows(&reading.clone(), events);
                return;
            }
            Message::Done { id, .. } | Message::Refused { id, .. } => *id,
        };
        let Some(asked) = self.asked.take_if(|asked| asked.id == id) else { return };
        self.failures = 0;
        if self.online != Some(true) {
            self.online = Some(true);
            events.push(Event::Online);
        }
        if asked.command == Command::Read {
            self.next_read = now + READ_EVERY;
        }
        match message {
            Message::Done { reading: Some(reading), .. } if asked.command == Command::Read => self.shows(&reading, events),
            // Look soon at what the change did.
            Message::Done { .. } => self.next_read = self.next_read.min(now + Duration::from_secs(1)),
            Message::Refused { .. } if asked.command == Command::Read => {}
            Message::Refused { .. } if !asked.second_time && self.wanted.still_wants(asked.command) => {
                self.ask_again = Some((asked.command, now + ASK_AGAIN_AFTER));
            }
            // Nobody needs to hear about a value they have changed again since.
            Message::Refused { why, .. } if self.wanted.still_wants(asked.command) => {
                events.push(Event::Refused { method: asked.command.method(), why })
            }
            Message::Refused { .. } | Message::Changed(_) => {}
        }
    }

    fn shows(&mut self, reading: &Reading, events: &mut Vec<Event>) {
        self.reading.merge(reading);
        // Health first: a bulb that isn't counted as back yet says it with its first answer.
        if self.online != Some(true) {
            return;
        }
        let state = self.reading.state();
        if state != self.told {
            self.told = state.clone();
            events.push(Event::Shows(state));
        }
    }
}

#[cfg(test)]
mod tests;
