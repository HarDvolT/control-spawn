//! Questions and answers with one device: hello, message numbers, second tries, and when a device counts as gone.
//!
//! The C# app marks a device offline for 30 seconds after one late answer or one "no". Here only silence does that:
//! - An answer with another number is skipped, and we keep listening for the right one.
//! - A "no" is asked once more after 2 seconds, then reported. The device stays online.
//! - A device that only answers something else, three times, stays online. A change is then asked again later.
//! - Silence is tried three times, 2 seconds each. Then the device is offline, and we look for it again after 2, 5, 10
//!   and then every 30 seconds.
//! - A device that says hello but never answers a command is there. It just doesn't accept our token.

use std::time::Duration;

use serde_json::{Value, json};

use crate::pace::Pace;
use crate::packet::{self, DeviceId, Token};
use crate::{Moment, clean};

const ANSWER_WITHIN: Duration = Duration::from_secs(2);
const TRIES: u32 = 3;
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(2);
/// The device's clock is asked again after this long.
const HELLO_LASTS: Duration = Duration::from_secs(60);
const LOOK_AGAIN: [Duration; 4] =
    [Duration::from_secs(2), Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(30)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Online,
    /// The device is there, but it doesn't answer commands. Nearly always the token is wrong or out of date: it changes
    /// when a device is added to Mi Home again.
    TokenNotAccepted,
    Offline(WhyOffline),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyOffline {
    Silent,
    /// Our device is silent, but another one answers at its address. The router gave that address away, so search again.
    AnotherDeviceAnswered,
}

/// Everything this library can say to a device. There is deliberately nothing here that writes to an air fryer
/// (`set_properties`, `action`). `fryer.rs` uses the first two only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Method {
    Info,
    GetProperties,
    LampRead,
    LampPower,
    LampColor,
    LampWhite,
    LampBrightness,
}

impl Method {
    pub fn name(self) -> &'static str {
        match self {
            Method::Info => "miIO.info",
            Method::GetProperties => "get_properties",
            Method::LampRead => "get_prop",
            Method::LampPower => "set_power",
            Method::LampColor => "set_rgb",
            Method::LampWhite => "set_ct_abx",
            Method::LampBrightness => "set_bright",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    Answer(Value),
    /// It said no twice.
    Refused(String),
    /// The device spoke, but never about this question. It is there, and it may or may not have done what we asked.
    Missed,
    Unanswered,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Send(Vec<u8>),
    WaitUntil(Moment),
    /// Nothing is open and a question may go out right now.
    Ready,
    /// The open question is over.
    Done(Outcome),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waiting {
    Hello,
    Answer,
}

#[derive(Debug, Clone)]
struct Open {
    method: Method,
    params: Value,
    number: u32,
    tries: u32,
    allowed: u32,
    second_time: bool,
    not_before: Moment,
    /// The device sent something that only it can have made, so it isn't silent and the token is right.
    heard: bool,
    another_device: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct Session {
    device: DeviceId,
    token: Token,
    /// The device's clock, and when we read it.
    clock: Option<(u32, Moment)>,
    open: Option<Open>,
    waiting: Option<(Waiting, Moment)>,
    done: Option<Outcome>,
    pace: Pace,
    last_number: u32,
    status: Option<Status>,
    changed: Option<Status>,
    /// Rounds without an answer, in a row.
    failures: usize,
    look_again: Moment,
}

impl Session {
    pub fn new(device: DeviceId, token: Token) -> Self {
        Self {
            device,
            token,
            clock: None,
            open: None,
            waiting: None,
            done: None,
            pace: Pace::default(),
            last_number: 0,
            status: None,
            changed: None,
            failures: 0,
            look_again: Moment::ZERO,
        }
    }

    pub fn device(&self) -> DeviceId {
        self.device
    }

    /// The new status, once after it changed.
    pub fn changed(&mut self) -> Option<Status> {
        self.changed.take()
    }

    /// Only after `Step::Ready`.
    pub fn ask(&mut self, method: Method, params: Value) {
        debug_assert!(self.open.is_none());
        // While it is gone, one hello is enough to look for it. If it answers, it gets the full three tries.
        let allowed = if self.failures == 0 { TRIES } else { 1 };
        let number = self.new_number();
        self.open = Some(Open {
            method,
            params,
            number,
            tries: 0,
            allowed,
            second_time: false,
            not_before: Moment::ZERO,
            heard: false,
            another_device: false,
        });
    }

    fn new_number(&mut self) -> u32 {
        // Devices read it as a signed number.
        self.last_number = if self.last_number >= i32::MAX as u32 { 1 } else { self.last_number + 1 };
        self.last_number
    }

    /// Drops a question that was refused once and waits for its second try. False if there is none.
    pub fn drop_second_try(&mut self) -> bool {
        // Once it is on its way, its answer still has to come in.
        self.open.take_if(|open| open.second_time && self.waiting.is_none() && open.tries == 0).is_some()
    }

    /// Looks for a lost device now instead of later, for example at a new address.
    pub fn look_now(&mut self) {
        self.look_again = Moment::ZERO;
        self.failures = self.failures.min(1);
    }

    pub fn next(&mut self, now: Moment) -> Step {
        if let Some((waiting, until)) = self.waiting {
            if now < until {
                return Step::WaitUntil(until);
            }
            self.nothing_came(waiting, now);
        }
        if let Some(done) = self.done.take() {
            return Step::Done(done);
        }
        if now < self.look_again {
            return Step::WaitUntil(self.look_again);
        }
        let Some(open) = &self.open else {
            let due = self.pace.command_due(now);
            return if due > now { Step::WaitUntil(due) } else { Step::Ready };
        };
        let clock = self.clock.filter(|(_, read)| now.saturating_sub(*read) <= HELLO_LASTS);
        let due = if clock.is_some() { self.pace.command_due(now) } else { self.pace.hello_due(now) }.max(open.not_before);
        if due > now {
            return Step::WaitUntil(due);
        }
        let Some(clock) = clock else {
            self.pace.sent_hello(now);
            self.waiting = Some((Waiting::Hello, now + ANSWER_WITHIN));
            return Step::Send(packet::hello().to_vec());
        };
        let mut message =
            json!({ "id": open.number, "method": open.method.name(), "params": open.params }).to_string().into_bytes();
        message.push(0);
        match packet::encode(self.device, device_time(clock, now), &self.token, &message) {
            Ok(packet) => {
                self.pace.sent_command(now);
                self.waiting = Some((Waiting::Answer, now + ANSWER_WITHIN));
                Step::Send(packet)
            }
            // Our questions are far too short for this.
            Err(error) => {
                self.open = None;
                Step::Done(Outcome::Refused(error.to_string()))
            }
        }
    }

    fn nothing_came(&mut self, waiting: Waiting, now: Moment) {
        self.waiting = None;
        // Its clock may have started over, so begin the next try with a hello.
        self.clock = None;
        let Some(open) = &mut self.open else { return };
        open.tries += 1;
        if open.tries < open.allowed {
            return;
        }
        if let Some(Open { heard, another_device, .. }) = self.open.take() {
            if heard {
                self.done = Some(Outcome::Missed);
                return;
            }
            self.done = Some(Outcome::Unanswered);
            self.look_again = now + LOOK_AGAIN[self.failures.min(LOOK_AGAIN.len() - 1)];
            self.failures += 1;
            self.is_now(match waiting {
                Waiting::Answer => Status::TokenNotAccepted,
                Waiting::Hello if another_device => Status::Offline(WhyOffline::AnotherDeviceAnswered),
                Waiting::Hello => Status::Offline(WhyOffline::Silent),
            });
        }
    }

    fn is_now(&mut self, status: Status) {
        if self.status != Some(status) {
            self.status = Some(status);
            self.changed = Some(status);
        }
    }

    /// A packet arrived. Anything strange is skipped: it is no reason to drop a device.
    pub fn received(&mut self, packet: &[u8], now: Moment) {
        if let Some((device, stamp)) = packet::read_hello(packet) {
            if device != self.device {
                // Never send this one a command: it would get our packet for another device.
                if let Some(open) = &mut self.open {
                    open.another_device = true;
                }
                return;
            }
            self.look_again = self.look_again.min(now);
            if matches!(self.waiting, Some((Waiting::Hello, _))) {
                self.waiting = None;
                self.clock = Some((stamp, now));
                if let Some(open) = &mut self.open {
                    open.allowed = TRIES;
                }
            }
            return;
        }
        let Ok(header) = packet::read_header(packet) else { return };
        if header.device != Some(self.device) {
            return;
        }
        let Ok(message) = packet::decode(packet, &self.token) else { return };
        // Only our device can have made this. So it is there and the token is right, whatever the message says.
        self.look_again = self.look_again.min(now);
        self.failures = 0;
        self.is_now(Status::Online);
        let Some(open) = &mut self.open else { return };
        open.heard = true;
        open.allowed = TRIES;
        let end = message.iter().rposition(|b| *b != 0).map_or(0, |last| last + 1);
        let Ok(answer) = serde_json::from_slice::<Value>(&message[..end]) else { return };
        // An answer to an older question says nothing about this one. A second try has the same number, so a late answer
        // to the first try does count. Before the first try there is nothing to answer.
        let asked = open.tries > 0 || matches!(self.waiting, Some((Waiting::Answer, _)));
        if !asked || answer.get("id").and_then(Value::as_u64) != Some(u64::from(open.number)) {
            return;
        }
        // The device's clock may have run ahead of our guess. It never runs back because of rounding.
        if self.clock.is_none_or(|clock| (header.stamp.wrapping_sub(device_time(clock, now)) as i32) > 0) {
            self.clock = Some((header.stamp, now));
        }
        self.waiting = None;
        let why = match (answer.get("error"), answer.get("result")) {
            (Some(error), _) => clean(error.get("message").and_then(Value::as_str).unwrap_or("no reason given")),
            (None, Some(result)) => {
                self.done = Some(Outcome::Answer(result.clone()));
                self.open = None;
                return;
            }
            (None, None) => "the answer was empty".into(),
        };
        if open.second_time {
            self.done = Some(Outcome::Refused(why));
            self.open = None;
        } else {
            open.second_time = true;
            open.tries = 0;
            open.heard = false;
            open.not_before = now + ASK_AGAIN_AFTER;
            // A new number, or a repeated first "no" would count as the second one.
            let number = self.new_number();
            if let Some(open) = &mut self.open {
                open.number = number;
            }
        }
    }
}

fn device_time((stamp, read): (u32, Moment), now: Moment) -> u32 {
    stamp.wrapping_add(now.saturating_sub(read).as_secs() as u32)
}

#[cfg(test)]
mod tests;
