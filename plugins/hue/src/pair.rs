//! Pairing: ask the bridge for a key, until somebody has pressed its button.

use std::time::Duration;

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::clock::Clock;
use crate::facts::{self, Meaning};
use crate::json::{self, Raw};
use crate::{AppKey, Error, Request};

/// One try to pair: a question every 2 seconds, for a minute at most.
#[derive(Debug)]
pub struct Pairing {
    clock: Clock,
    due: Duration,
    over: bool,
}

/// What to do now.
#[derive(Debug)]
pub enum PairStep {
    Send(Request),
    /// Nothing to do for this long. Show "press the button on the bridge".
    Wait(Duration),
    /// Paired, refused, or a minute went by. To try again, start a new [`Pairing`] when the user asks for it.
    Over,
}

/// The bridge's answer.
#[derive(Debug)]
pub enum Paired {
    /// Not an error: nobody pressed the button yet.
    PressButton,
    /// Save it with [`AppKey::reveal_for_secret_store`], then give it to [`Bridge::new`](crate::Bridge::new).
    Yes(AppKey),
}

impl Pairing {
    #[expect(clippy::new_without_default, reason = "starting to pair is something to do on purpose")]
    pub fn new() -> Self {
        Self { clock: Clock::default(), due: Duration::ZERO, over: false }
    }

    /// `now` is the time since any fixed moment, for example the app's start.
    pub fn next(&mut self, now: Duration) -> PairStep {
        let time = self.clock.at(now);
        if self.over || time >= facts::PAIR_TIME {
            return PairStep::Over;
        }
        if time < self.due {
            return PairStep::Wait(self.due - time);
        }
        self.due = time + facts::PAIR_PAUSE;
        PairStep::Send(Request::pair())
    }

    /// Takes the answer away from the caller and wipes it, because the key is in it. A key that comes late still
    /// counts: the bridge has made it already.
    pub fn answer(&mut self, now: Duration, status: u16, body: Vec<u8>) -> Result<Paired, Error> {
        let body = Zeroizing::new(body);
        let time = self.clock.at(now);
        let answer = read(status, &body);
        match answer {
            Ok(Paired::Yes(_)) | Err(Error::PairingRefused(_)) => self.over = true,
            // Three times the usual pause is plenty for something that ends after a minute.
            Err(Error::Busy { .. }) => self.due = self.due.max(time + facts::PAIR_PAUSE * 3),
            _ => {}
        }
        answer
    }
}

#[derive(Deserialize)]
struct Reply<'a> {
    #[serde(borrow)]
    success: Raw<'a>,
    #[serde(borrow)]
    error: Raw<'a>,
}

/// A client key for entertainment isn't asked for. If it comes anyway, it isn't read.
#[derive(Deserialize)]
struct Success<'a> {
    #[serde(borrow)]
    username: Raw<'a>,
}

#[derive(Deserialize)]
struct Refusal<'a> {
    #[serde(borrow, rename = "type")]
    number: Raw<'a>,
}

/// Works on pieces of `body` only, so the key exists nowhere but in there and in the `AppKey`.
fn read(status: u16, body: &[u8]) -> Result<Paired, Error> {
    match facts::meaning(status) {
        Meaning::Fine => {}
        Meaning::Busy => return Err(Error::Busy { kept: false }),
        Meaning::NotFound => return Err(Error::NotFound),
        Meaning::KeyRefused | Meaning::Other => return Err(Error::Status(status)),
    }
    if body.len() > json::MAX_BYTES {
        return Err(Error::TooBig);
    }
    let list = json::text(body).and_then(json::list).ok_or(Error::Unreadable)?;
    let [only] = list.kept[..] else { return Err(Error::Unreadable) };
    let reply: Reply = json::part(Some(only)).ok_or(Error::Unreadable)?;
    match (reply.success, reply.error) {
        (Some(success), None) => {
            let success: Success = json::part(Some(success)).ok_or(Error::Unreadable)?;
            // Cut out of the text as it is: a real key has no signs that JSON would have to escape.
            let quoted = success.username.ok_or(Error::Unreadable)?.get();
            let key = quoted.strip_prefix('"').and_then(|k| k.strip_suffix('"')).ok_or(Error::Unreadable)?;
            AppKey::from_secret_store(key).map(Paired::Yes).map_err(|_| Error::Unreadable)
        }
        (None, Some(error)) => {
            let refusal: Refusal = json::part(Some(error)).ok_or(Error::Unreadable)?;
            match json::whole(refusal.number).ok_or(Error::Unreadable)? {
                facts::PRESS_BUTTON => Ok(Paired::PressButton),
                number => Err(Error::PairingRefused(number)),
            }
        }
        _ => Err(Error::Unreadable),
    }
}
