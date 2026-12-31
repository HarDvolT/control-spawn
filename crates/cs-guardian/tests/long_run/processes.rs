//! The two programs as Windows sees them: processes, the pipe between them and the fan owner mutex.

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

use cs_fanguard::{Claim, Incoming, Watchdog};
use cs_guardian::{GuardLink, GuardNews, Guardian, State};
use cs_hw_nct67xx::{BootIdentity, UnixMillis};

use crate::hardware::{Ms, lives};

pub const BOARD: &str = "ROG STRIX B850-F GAMING WIFI";
/// Lines on their way, each with the time it arrives.
type Lines = VecDeque<(Ms, String)>;

/// The guardian's process.
pub struct Service {
    pub id: u64,
    pub guardian: Guardian,
    pub child: Option<u64>,
    pub generation: u32,
    pub next_step: Ms,
    pub last_step: Ms,
    /// Its last step had fresh, cool readings.
    pub saw_good: bool,
    pub frozen: Ms,
    /// Killed, but not gone yet. It runs no more.
    pub dying: Option<Ms>,
    /// Asked to stop: it gives up at this time.
    pub stopping: Option<Ms>,
    pub fuse: Cell<u32>,
    pub shown: Option<State>,
}

/// Windows' service entry: at most one guardian, started again after it ends.
pub struct Slot {
    pub service: Option<Service>,
    pub due: Ms,
    /// The next start is this much later.
    pub extra: Ms,
}

impl Slot {
    pub fn kill(&mut self, now: Ms) {
        self.service = None;
        self.due = self.due.max(now + 5_000 + self.extra);
        self.extra = 0;
    }
}

/// One FanGuard process.
pub struct Guard {
    pub id: u64,
    pub parent: u64,
    pub watchdog: Watchdog,
    pub runs_from: Ms,
    pub frozen: Ms,
    pub fuse: Cell<u32>,
    /// From the guardian.
    pub orders: Lines,
    /// To the guardian.
    pub replies: Lines,
    waiting: u32,
    ready: bool,
    armed: u32,
    answered: Option<u64>,
    /// Its takeover was counted.
    pub counted: bool,
}

/// Every FanGuard alive, and what Windows keeps for them.
#[derive(Default)]
pub struct Guards {
    pub now: Ms,
    pub list: Vec<Guard>,
    /// Who holds `Global\ControlSpawn.FanOwner`.
    pub mutex: Option<u64>,
    pub abandoned: bool,
    next: u64,
    pub start_broken: Ms,
    pub slow_start: Ms,
    /// Until then a line takes `lag` to arrive.
    pub lag_until: Ms,
    pub lag: Ms,
    pub unkillable: Ms,
}

impl Guards {
    pub fn kill(&mut self, id: u64) {
        self.list.retain(|guard| guard.id != id);
        if self.mutex == Some(id) {
            (self.mutex, self.abandoned) = (None, true);
        }
    }

    pub fn arrival(&self) -> Ms {
        self.now + if self.lag_until > self.now { self.lag } else { 0 }
    }

    /// What the guardian has heard of its child so far.
    pub fn news(&mut self, child: Option<u64>, generation: u32) -> GuardNews {
        let now = self.now;
        let Some(guard) = self.list.iter_mut().find(|guard| Some(guard.id) == child) else {
            return GuardNews { generation, ..GuardNews::default() };
        };
        while guard.replies.front().is_some_and(|(due, _)| *due <= now) {
            let Some((_, line)) = guard.replies.pop_front() else { break };
            match line.as_str() {
                "waiting" => guard.waiting += 1,
                "ready" => guard.ready = true,
                "armed" => guard.armed += 1,
                _ => {
                    if let Some(number) = line.strip_prefix("beat ").and_then(|n| n.parse().ok()) {
                        guard.answered = Some(number);
                    }
                }
            }
        }
        let Guard { waiting, ready, armed, answered, .. } = *guard;
        GuardNews { generation, alive: true, waiting, ready, armed, answered }
    }
}

/// The guardian's side of FanGuard.
pub struct Link<'a> {
    pub guards: &'a mut Guards,
    pub child: &'a mut Option<u64>,
    pub generation: &'a mut u32,
    pub parent: u64,
    pub boot: BootIdentity,
    pub fuse: &'a Cell<u32>,
}

impl Link<'_> {
    fn send(&mut self, line: String) -> bool {
        let due = self.guards.arrival();
        let child = *self.child;
        match self.guards.list.iter_mut().find(|guard| Some(guard.id) == child) {
            Some(guard) if lives(self.fuse) => {
                guard.orders.push_back((due, line));
                true
            }
            _ => false,
        }
    }
}

impl GuardLink for Link<'_> {
    fn start(&mut self, generation: u32) -> bool {
        if !lives(self.fuse) {
            return false;
        }
        if let Some(old) = self.child.take() {
            self.guards.kill(old);
        }
        *self.generation = generation;
        let now = self.guards.now;
        if self.guards.start_broken > now {
            return false;
        }
        self.guards.next += 1;
        let delay = if self.guards.slow_start > now { 8_000 } else { 100 };
        self.guards.list.push(Guard {
            id: self.guards.next,
            parent: self.parent,
            watchdog: Watchdog::new(BOARD.to_string(), self.boot),
            runs_from: now + delay,
            frozen: 0,
            fuse: Cell::new(u32::MAX),
            orders: Lines::new(),
            replies: Lines::new(),
            waiting: 0,
            ready: false,
            armed: 0,
            answered: None,
            counted: false,
        });
        *self.child = Some(self.guards.next);
        true
    }

    fn armed(&mut self, at: Duration) -> bool {
        self.send(format!("armed {}", at.as_millis()))
    }

    fn beat(&mut self, number: u64, at: Duration) {
        self.send(format!("beat {number} {}", at.as_millis()));
    }

    fn released(&mut self) {
        self.send("released".to_string());
    }

    fn stop(&mut self) {
        self.send("stop".to_string());
    }

    fn end(&mut self) {
        if lives(self.fuse)
            && let Some(id) = self.child.take()
        {
            self.guards.kill(id);
        }
    }
}

pub struct PipePort<'a> {
    pub orders: &'a mut Lines,
    pub replies: &'a mut Lines,
    pub parent_gone: bool,
    pub now: Ms,
    pub arrival: Ms,
    pub fuse: &'a Cell<u32>,
}

impl cs_fanguard::Pipe for PipePort<'_> {
    fn read(&mut self) -> Incoming {
        if !lives(self.fuse) {
            return Incoming::Nothing;
        }
        if self.orders.front().is_some_and(|(due, _)| *due <= self.now)
            && let Some((_, line)) = self.orders.pop_front()
        {
            return Incoming::Line(line);
        }
        if self.orders.is_empty() && self.parent_gone { Incoming::Closed } else { Incoming::Nothing }
    }

    fn say(&mut self, line: &str) {
        if lives(self.fuse) {
            self.replies.push_back((self.arrival, line.to_string()));
        }
    }
}

/// The guardian's process, as its FanGuard holds it.
pub struct ParentPort<'a> {
    pub slot: &'a mut Slot,
    pub parent: u64,
    pub now: Ms,
    pub unkillable: bool,
    pub fuse: &'a Cell<u32>,
}

impl cs_fanguard::GuardianProcess for ParentPort<'_> {
    fn end(&mut self) {
        let running = self.slot.service.as_ref().is_some_and(|s| s.id == self.parent && s.dying.is_none());
        if !running || !lives(self.fuse) {
            return;
        }
        if !self.unkillable {
            self.slot.kill(self.now);
        } else if let Some(service) = self.slot.service.as_mut() {
            service.dying = Some(self.now + 2_500);
        }
    }

    fn ended(&mut self) -> bool {
        self.slot.service.as_ref().is_none_or(|s| s.id != self.parent)
    }
}

pub struct OwnerPort<'a> {
    pub mutex: &'a mut Option<u64>,
    pub abandoned: &'a mut bool,
    pub id: u64,
    pub fuse: &'a Cell<u32>,
}

impl cs_fanguard::FanOwner for OwnerPort<'_> {
    fn take(&mut self) -> Claim {
        if !lives(self.fuse) || self.mutex.is_some_and(|holder| holder != self.id) {
            return Claim::Held;
        }
        *self.mutex = Some(self.id);
        if std::mem::take(self.abandoned) { Claim::Abandoned } else { Claim::Ours }
    }
}

/// Today's C# service, which this PC doesn't have.
pub struct NoOldService;

impl cs_fanguard::OldService for NoOldService {
    fn running(&mut self) -> bool {
        false
    }
}

/// The clocks, which both programs read: `awake` is the one the lines are stamped with.
pub struct ClockPort {
    pub awake: Duration,
    pub total: Duration,
    pub wall: UnixMillis,
}

impl cs_guardian::Clock for ClockPort {
    fn awake(&mut self) -> Duration {
        self.awake
    }
}

impl cs_fanguard::Clock for ClockPort {
    fn awake(&mut self) -> Duration {
        self.awake
    }

    fn total(&mut self) -> Duration {
        self.total
    }

    fn wall(&mut self) -> UnixMillis {
        self.wall
    }
}
