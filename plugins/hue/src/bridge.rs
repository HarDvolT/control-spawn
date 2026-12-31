//! One paired bridge: what still has to be sent, how fast, and what the answers mean.

use std::collections::VecDeque;
use std::time::Duration;

use crate::change::Change;
use crate::clock::Clock;
use crate::facts::{self, Meaning};
use crate::json::MAX_ITEMS;
use crate::lamp::{self, Connections, Devices, LampId, LampList};
use crate::{AppKey, Error, Request, Ticket};

/// After this long without an answer we go on. [`Bridge::no_answer`] does it at once.
const ANSWER_TIME: Duration = Duration::from_secs(10);
/// A change the bridge was too busy for is offered this many times in all. Later than that, nobody expects it any more.
const TRIES: u8 = 3;
const LONGEST_REST: Duration = Duration::from_secs(30);

/// Keeps the pace for the whole bridge. The numbers are fixed here and can't be changed from outside.
///
/// - One message at a time, at most 10 a second. The next one waits for the answer to the last.
/// - Lists (all lamps, all devices, all connections) at most once a second.
/// - One waiting change per lamp. A newer one goes on top of it and keeps its place, so no lamp can push others back.
/// - Too busy: rest 1 second, then 2, 4 and so on, up to 30.
///
/// Make one of these for each bridge and keep it. Two for the same bridge would send twice as fast.
#[derive(Debug)]
pub struct Bridge {
    key: AppKey,
    clock: Clock,
    changes: VecDeque<Waiting>,
    lists: VecDeque<List>,
    /// What the last message was about, and when we stop waiting for its answer.
    asked: Option<(Ticket, Asked, Duration)>,
    tickets: u64,
    /// Nothing goes out before this.
    due: Duration,
    list_due: Duration,
    busy: u32,
}

#[derive(Debug, Clone, Copy)]
struct Waiting {
    change: Change,
    tries: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum List {
    Lamps,
    Devices,
    Connections,
}

#[derive(Debug, Clone, Copy)]
enum Asked {
    List(List),
    Change(Waiting),
}

/// What to do now.
#[derive(Debug)]
pub enum Next {
    /// Send it now, once. Then give the answer to [`Bridge::answer`], or call [`Bridge::no_answer`].
    Send(Request),
    /// Nothing for this long. Ask again earlier when an answer came.
    Wait(Duration),
    /// Nothing is waiting to be sent.
    Nothing,
}

/// A good answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    Lamps(LampList),
    Devices(Devices),
    Connections(Connections),
    /// The bridge took the change. `sure` is `false` when it had a remark, for example that the lamp may be
    /// unreachable. Read the lamps again to know.
    Changed {
        lamp: LampId,
        sure: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("too many lamps are waiting for a change")]
pub struct TooMany;

impl Bridge {
    pub fn new(key: AppKey) -> Self {
        Self {
            key,
            clock: Clock::default(),
            changes: VecDeque::new(),
            lists: VecDeque::new(),
            asked: None,
            tickets: 0,
            // Also before the first message, so making a new Bridge for every change isn't faster.
            due: facts::LIGHT_PAUSE,
            list_due: Duration::ZERO,
            busy: 0,
        }
    }

    /// Ask for all lamps and what they show.
    pub fn ask_lamps(&mut self) {
        self.ask(List::Lamps);
    }

    /// Ask for the names of all devices.
    pub fn ask_devices(&mut self) {
        self.ask(List::Devices);
    }

    /// Ask which lamps the bridge can reach.
    pub fn ask_connections(&mut self) {
        self.ask(List::Connections);
    }

    fn ask(&mut self, list: List) {
        if !self.lists.contains(&list) {
            self.lists.push_back(list);
        }
    }

    /// Puts a change in the queue, on top of an older one for the same lamp.
    pub fn set(&mut self, change: Change) -> Result<(), TooMany> {
        if let Some(waiting) = self.changes.iter_mut().find(|w| w.change.lamp == change.lamp) {
            *waiting = Waiting { change: waiting.change.then(change), tries: 0 };
        } else if self.changes.len() < MAX_ITEMS {
            self.changes.push_back(Waiting { change, tries: 0 });
        } else {
            return Err(TooMany);
        }
        Ok(())
    }

    /// `now` is the time since any fixed moment, for example the app's start.
    pub fn next(&mut self, now: Duration) -> Next {
        let time = self.clock.at(now);
        if let Some((.., until)) = self.asked {
            if time < until {
                return Next::Wait(until - time);
            }
            self.asked = None;
        }
        if self.changes.is_empty() && self.lists.is_empty() {
            return Next::Nothing;
        }
        if time < self.due {
            return Next::Wait(self.due - time);
        }
        let list = if time >= self.list_due { self.lists.pop_front() } else { None };
        // A list goes first, but only once a second, so it can't hold up the changes.
        let asked = match list {
            Some(list) => Asked::List(list),
            None => match self.changes.pop_front() {
                Some(change) => Asked::Change(change),
                None => return Next::Wait(self.list_due - time),
            },
        };
        self.tickets += 1;
        let ticket = Ticket(self.tickets);
        let request = match asked {
            Asked::List(list) => {
                self.list_due = time + facts::LIST_PAUSE;
                let path = match list {
                    List::Lamps => facts::LIGHTS_PATH,
                    List::Devices => facts::DEVICES_PATH,
                    List::Connections => facts::CONNECTIONS_PATH,
                };
                Request::get(ticket, path, &self.key)
            }
            Asked::Change(Waiting { change, .. }) => Request::put(ticket, change.path(), change.body(), &self.key),
        };
        self.due = time + facts::LIGHT_PAUSE;
        self.asked = Some((ticket, asked, time + ANSWER_TIME));
        Next::Send(request)
    }

    /// What came back for the message with this ticket.
    pub fn answer(&mut self, now: Duration, ticket: Ticket, status: u16, body: &[u8]) -> Result<Answer, Error> {
        let time = self.clock.at(now);
        let Some((_, asked, _)) = self.asked.take_if(|(waiting, ..)| *waiting == ticket) else {
            return Err(Error::NotAsked);
        };
        let meaning = facts::meaning(status);
        if !matches!(meaning, Meaning::Busy) {
            self.busy = 0;
        }
        match meaning {
            Meaning::Fine => {}
            Meaning::Busy => return Err(Error::Busy { kept: self.rest(time, asked) }),
            Meaning::NotFound => return Err(Error::NotFound),
            Meaning::Other => return Err(Error::Status(status)),
            Meaning::KeyRefused => {
                // The rest would be refused as well.
                self.changes.clear();
                self.lists.clear();
                return Err(Error::KeyRefused);
            }
        }
        match asked {
            Asked::List(List::Lamps) => lamp::read_lamps(body).map(Answer::Lamps),
            Asked::List(List::Devices) => lamp::read_devices(body).map(Answer::Devices),
            Asked::List(List::Connections) => lamp::read_connections(body).map(Answer::Connections),
            Asked::Change(Waiting { change, .. }) => {
                lamp::change_went_well(status, body).map(|sure| Answer::Changed { lamp: change.lamp, sure })
            }
        }
    }

    /// The connection failed or took too long. The change isn't sent again: read the lamps to see where they are.
    pub fn no_answer(&mut self, ticket: Ticket) {
        self.asked.take_if(|(waiting, ..)| *waiting == ticket);
    }

    /// Backs off. Returns whether a refused change is still waiting.
    fn rest(&mut self, time: Duration, asked: Asked) -> bool {
        self.busy = self.busy.saturating_add(1);
        let rest = Duration::from_secs(1 << (self.busy - 1).min(5)).min(LONGEST_REST);
        self.due = self.due.max(time + rest);
        let Asked::Change(mut refused) = asked else { return false };
        refused.tries += 1;
        if let Some(newer) = self.changes.iter_mut().find(|w| w.change.lamp == refused.change.lamp) {
            // Changed again in the meantime. What is newer stays on top.
            newer.change = refused.change.then(newer.change);
            return true;
        }
        let keep = refused.tries < TRIES;
        if keep {
            self.changes.push_front(refused);
        }
        keep
    }
}
