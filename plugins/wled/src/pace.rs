//! How fast a controller may be asked something. Nothing here has a clock: the app passes the time since it started.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::{Change, ChangeError, Done, Light, Request, Target};

/// From one answer to the next request. The docs name no limit, so this is **our own, gentle choice**: at most four
/// requests a second.
pub const PAUSE: Duration = Duration::from_millis(250);
/// After "busy". The docs only say "after a moment", so this is our own choice too.
pub const BUSY_PAUSE: Duration = Duration::from_secs(1);
/// How often in a row [`Changes::put_back`] keeps a change. Our own choice.
pub const MAX_REPEATS: u8 = 3;

/// One request at a time, as the docs ask, with a pause in between. One `Pace` per controller, for reading and changing.
#[derive(Debug, Clone, Default)]
pub struct Pace {
    waiting: bool,
    free_from: Duration,
}

impl Pace {
    pub fn new() -> Self {
        Self::default()
    }

    /// The first moment, not before `now`, when a request may go. `None` while an answer is still awaited.
    pub fn due(&self, now: Duration) -> Option<Duration> {
        (!self.waiting).then(|| self.free_from.max(now))
    }

    pub fn sent(&mut self) {
        self.waiting = true;
    }

    /// The answer came, or the app gave up on it. Without this call nothing is ever sent again.
    pub fn finished(&mut self, now: Duration) {
        self.wait(now, PAUSE);
    }

    /// Instead of [`Pace::finished`] when the answer was [`ReplyError::Busy`](crate::ReplyError::Busy).
    pub fn busy(&mut self, now: Duration) {
        self.wait(now, BUSY_PAUSE);
    }

    fn wait(&mut self, now: Duration, pause: Duration) {
        self.waiting = false;
        self.free_from = now.saturating_add(pause);
    }
}

/// Changes that wait for their turn. The latest one wins, so dragging a slider sends its last place and not every step.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    /// Sorted: the whole light goes first. A segment's change that waits is always the newer one.
    waiting: BTreeMap<Target, Change>,
    sent: Option<(Target, Change)>,
    repeats: u8,
}

impl Changes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, target: Target, change: Change) {
        if target == Target::WholeLight {
            for older in self.waiting.values_mut() {
                *older = older.under_whole(&change);
            }
            // A change that was just sent may still be put back, and is older as well.
            if let Some((Target::Segment(_), older)) = &mut self.sent {
                *older = older.under_whole(&change);
            }
        }
        let waiting = self.waiting.entry(target).or_default();
        *waiting = waiting.then(change);
        self.waiting.retain(|_, change| !change.is_empty());
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// The next message. Call it when [`Pace::due`] says so. A change the light can't do gives an error and is gone.
    pub fn take(&mut self, light: &Light) -> Option<Result<Request<Done>, ChangeError>> {
        let (target, change) = self.waiting.pop_first()?;
        let request = light.set(target, &change);
        self.sent = request.is_ok().then_some((target, change));
        Some(request)
    }

    /// The last message was accepted, or shouldn't be tried again.
    pub fn done(&mut self) {
        (self.sent, self.repeats) = (None, 0);
    }

    /// The controller was busy: keeps the last message's change for another try, under anything newer. False when it was
    /// tried often enough and is dropped.
    pub fn put_back(&mut self) -> bool {
        let Some((target, older)) = self.sent.take().filter(|_| self.repeats < MAX_REPEATS) else {
            self.done();
            return false;
        };
        self.repeats += 1;
        if !older.is_empty() {
            self.waiting.entry(target).and_modify(|newer| *newer = older.then(*newer)).or_insert(older);
        }
        true
    }
}
