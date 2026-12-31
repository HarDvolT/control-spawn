//! The states of FanGuard.
//!
//! Starting: take the fan owner mutex, load the BIOS values, hand back, say `ready`, and `waiting` until then. Watching:
//! answer `armed` and beats, and count silence while the guardian is armed. Taking over: end the guardian and hand back.
//! Stopping: the guardian is done, so hand back if the chip differs. Taking over and stopping end only when the chip was
//! read back.

use std::time::Duration;

use cs_hw_nct67xx::{BootIdentity, Distrust, NotVerified, State as Files, judge};

use crate::handback::{Handback, check_board, give_back, trouble};
use crate::{Claim, Incoming, Ports, Stored};

/// Armed, and no beat for this long: the guardian hangs.
const SILENT: Duration = Duration::from_secs(3);
/// How long a killed guardian gets to end before we write all the same.
const END_WAIT: Duration = Duration::from_secs(1);
/// One step never counts for more, so a clock that jumps, or our own stall, isn't a missed beat. A line's own age is
/// counted in full.
const LONGEST_COUNTED: Duration = Duration::from_secs(1);
/// A sleep longer than this makes the guardian's clock jump, so it hands back by itself (`cs-guardian`, `LONGEST_GAP`).
const SLEPT: Duration = Duration::from_secs(5);
/// Lines read on one step, so that a flood can't keep us from the rest of it.
const LINES_A_STEP: usize = 64;
/// A line stamped further ahead than this is nonsense.
const AHEAD: Duration = Duration::from_secs(1);
/// A baseline that can't be read is asked for this long, so that one busy moment doesn't mean 100% until a restart.
const BUSY_FILE: Duration = Duration::from_secs(2);
/// How often the guardian hears that we live, until `ready`.
const WAITING_EVERY: Duration = Duration::from_secs(1);

const READY: &str = "ready";
const WAITING: &str = "waiting";
const ARMED: &str = "armed";

/// Why the fans are being taken from the guardian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    PipeClosed,
    GuardianEnded,
    /// Armed, and no beat for 3 s.
    Silent,
    /// A line we don't know, or one out of turn.
    Nonsense,
    /// It slept while armed, and didn't hand back within 3 s of waking.
    Slept,
    /// It said `released`, and the chip says otherwise.
    NotReleased,
}

/// What stood in the way on a step, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    OwnerHeld,
    OwnerRefused,
    /// Nothing is written without the bus lock. If it stays, Windows' event log should hear of it.
    BusBusy,
    ChipUnreachable,
    /// Today's service runs, so nothing is written before `ready`.
    OldServiceRuns,
    /// Asked again for a moment before it counts as lost.
    BaselineUnreadable,
    NotVerified(NotVerified),
    /// The files hold nothing to hand back.
    NoBaseline(Distrust),
    NotHandedBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not `ready` yet.
    Starting,
    /// Ready, and the guardian isn't armed.
    Watching,
    /// The guardian may be driving: beats are counted.
    Armed,
    /// Taking over, or checking after `stop`.
    HandingBack,
    /// End the process. That lets go of the fan owner mutex.
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub state: State,
    /// Stays once set.
    pub cause: Option<Cause>,
    pub trouble: Option<Trouble>,
}

/// What the guardian may be doing with the fans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    Idle,
    Armed,
    /// It said `released`. `doubted`: the chip read otherwise once.
    Releasing {
        doubted: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Watching(Grip),
    /// `waited`: how long the guardian has had to end.
    TakingOver {
        waited: Option<Duration>,
    },
    Stopping,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    /// With when it was sent.
    Armed(Duration),
    Beat(u64, Duration),
    Released,
    Stop,
    Nonsense,
}

/// Digits only: `parse` alone would also take "+5".
fn number(text: &str) -> Option<u64> {
    text.bytes().all(|b| b.is_ascii_digit()).then(|| text.parse().ok()).flatten()
}

fn sent(text: &str) -> Option<Duration> {
    number(text).map(Duration::from_millis)
}

fn parse(line: &str) -> Said {
    let said = match line.split_once(' ') {
        None if line == "released" => Some(Said::Released),
        None if line == "stop" => Some(Said::Stop),
        Some(("armed", at)) => sent(at).map(Said::Armed),
        Some(("beat", rest)) => rest.split_once(' ').and_then(|(n, at)| Some(Said::Beat(number(n)?, sent(at)?))),
        _ => None,
    };
    said.unwrap_or(Said::Nonsense)
}

#[derive(Debug)]
pub struct Watchdog {
    board: String,
    boot: BootIdentity,
    owned: bool,
    /// Loaded once, before `ready`. What happens to the files later doesn't change it.
    to: Option<Handback>,
    phase: Phase,
    cause: Option<Cause>,
    /// `ready` was said.
    ready: bool,
    last_beat: Option<u64>,
    /// When the guardian's last line with a time was sent.
    last_sent: Duration,
    /// Awake time since the guardian sent the last thing that showed it is well.
    quiet: Duration,
    /// Awake time since the baseline was first found unreadable.
    unreadable: Option<Duration>,
    /// Awake time since `waiting` was said.
    unsaid: Duration,
    /// Awake time since a sleep that the guardian hasn't handed back after.
    owes_release: Option<Duration>,
    /// The two clocks on the step before.
    clocks: Option<(Duration, Duration)>,
}

impl Watchdog {
    /// `board` is the motherboard's name as the firmware gives it.
    pub fn new(board: String, boot: BootIdentity) -> Self {
        Self {
            board,
            boot,
            owned: false,
            to: None,
            phase: Phase::Starting,
            cause: None,
            ready: false,
            last_beat: None,
            last_sent: Duration::ZERO,
            quiet: Duration::ZERO,
            unreadable: None,
            // So that the first step says it.
            unsaid: WAITING_EVERY,
            owes_release: None,
            clocks: None,
        }
    }

    pub fn state(&self) -> State {
        match self.phase {
            Phase::Starting => State::Starting,
            Phase::Watching(Grip::Idle) => State::Watching,
            Phase::Watching(_) => State::Armed,
            Phase::TakingOver { .. } | Phase::Stopping => State::HandingBack,
            Phase::Done => State::Done,
        }
    }

    /// Call about every 100 ms until the state is [`State::Done`]. One step tries the chip once.
    pub fn step(&mut self, ports: &mut Ports) -> Report {
        let trouble = if self.phase == Phase::Done { None } else { self.advance(ports) };
        Report { state: self.state(), cause: self.cause, trouble }
    }

    fn advance(&mut self, ports: &mut Ports) -> Option<Trouble> {
        let (passed, slept) = self.time(ports);
        let mut trouble = None;
        // Before the pipe is read: a guardian that is gone already still leaves us the fans to hand back.
        if self.phase == Phase::Starting && !self.owned {
            match ports.owner.take() {
                Claim::Ours | Claim::Abandoned => self.owned = true,
                Claim::Held => trouble = Some(Trouble::OwnerHeld),
                Claim::Refused => trouble = Some(Trouble::OwnerRefused),
            }
        }
        // Counted before the pipe is read, so that a line read now sets it to that line's own age.
        self.quiet = self.quiet.saturating_add(passed);
        self.owes_release = self.owes_release.map(|owed| owed.saturating_add(passed));
        self.unreadable = self.unreadable.map(|waited| waited.saturating_add(passed));
        self.unsaid = self.unsaid.saturating_add(passed);
        if slept && self.phase == Phase::Watching(Grip::Armed) {
            self.owes_release.get_or_insert(Duration::ZERO);
        }
        self.listen(ports);
        if matches!(self.phase, Phase::Starting | Phase::Watching(_)) && ports.guardian.ended() {
            self.take_over(Cause::GuardianEnded);
        }
        let seen = match self.phase {
            Phase::Watching(grip) => self.watch(grip, ports),
            _ => None,
        };
        let acted = match self.phase {
            Phase::Starting => self.start(ports),
            Phase::TakingOver { waited } => self.take(waited, passed, ports),
            Phase::Stopping => self.leave(ports),
            Phase::Watching(_) | Phase::Done => None,
        };
        // After the work of the step: one that is stuck in it says nothing.
        if self.phase == Phase::Starting && self.unsaid >= WAITING_EVERY {
            ports.pipe.say(WAITING);
            self.unsaid = Duration::ZERO;
        }
        acted.or(seen).or(trouble)
    }

    /// Awake time since the step before, and whether the PC slept in between.
    fn time(&mut self, ports: &mut Ports) -> (Duration, bool) {
        let now = (ports.clock.awake(), ports.clock.total());
        let before = self.clocks.replace(now).unwrap_or(now);
        let awake = now.0.saturating_sub(before.0);
        let total = now.1.saturating_sub(before.1);
        (awake.min(LONGEST_COUNTED), total.saturating_sub(awake) > SLEPT)
    }

    fn listen(&mut self, ports: &mut Ports) {
        for _ in 0..LINES_A_STEP {
            match ports.pipe.read() {
                Incoming::Nothing => break,
                Incoming::Closed => {
                    // After `stop` it is how the guardian leaves.
                    if self.phase != Phase::Stopping {
                        self.take_over(Cause::PipeClosed);
                    }
                    break;
                }
                Incoming::Line(line) => self.hear(parse(&line), ports),
            }
        }
    }

    fn hear(&mut self, said: Said, ports: &mut Ports) {
        match (self.phase, said) {
            // A guardian that comes back late can't talk us out of it.
            (Phase::TakingOver { .. } | Phase::Done, _) => {}
            (Phase::Starting | Phase::Watching(Grip::Idle | Grip::Releasing { .. }), Said::Stop) => {
                self.phase = Phase::Stopping;
            }
            (Phase::Watching(Grip::Idle | Grip::Releasing { .. }), Said::Armed(at)) => {
                let Some(age) = self.age(at, ports) else { return };
                self.phase = Phase::Watching(Grip::Armed);
                (self.quiet, self.owes_release) = (age, None);
                // The guardian writes once it hears this. Not when we are about to take over.
                if age < SILENT {
                    ports.pipe.say(ARMED);
                }
            }
            (Phase::Watching(Grip::Armed), Said::Beat(number, at)) if self.last_beat.is_none_or(|last| number > last) => {
                let Some(age) = self.age(at, ports) else { return };
                self.last_beat = Some(number);
                self.quiet = age;
                ports.pipe.say(&format!("beat {number}"));
            }
            (Phase::Watching(Grip::Armed), Said::Released) => {
                self.phase = Phase::Watching(Grip::Releasing { doubted: false });
                (self.quiet, self.owes_release) = (Duration::ZERO, None);
            }
            _ => self.take_over(Cause::Nonsense),
        }
    }

    /// How long ago a line was sent. None: its time can't be right, and we take over.
    fn age(&mut self, at: Duration, ports: &mut Ports) -> Option<Duration> {
        // Asked now, not at the start of the step: the line may be newer than that.
        let now = ports.clock.awake();
        if at < self.last_sent || at > now.saturating_add(AHEAD) {
            self.take_over(Cause::Nonsense);
            return None;
        }
        self.last_sent = at;
        Some(now.saturating_sub(at))
    }

    fn take_over(&mut self, cause: Cause) {
        if !matches!(self.phase, Phase::TakingOver { .. } | Phase::Done) {
            self.phase = Phase::TakingOver { waited: None };
            self.cause = Some(cause);
        }
    }

    fn watch(&mut self, grip: Grip, ports: &mut Ports) -> Option<Trouble> {
        let mut seen = None;
        if let (Grip::Releasing { doubted }, Some(to)) = (grip, self.to) {
            match ports.chip.registers() {
                Ok(got) if to.is_safe(&got) => self.phase = Phase::Watching(Grip::Idle),
                // Once more on the next step: one bad read is no proof.
                Ok(_) if !doubted => self.phase = Phase::Watching(Grip::Releasing { doubted: true }),
                Ok(_) => self.take_over(Cause::NotReleased),
                // Still armed, so the 3 s go on counting.
                Err(error) => seen = Some(trouble(error)),
            }
        }
        if !matches!(self.phase, Phase::Watching(Grip::Idle)) {
            if self.quiet >= SILENT {
                self.take_over(Cause::Silent);
            } else if self.owes_release.is_some_and(|owed| owed >= SILENT) {
                self.take_over(Cause::Slept);
            }
        }
        seen
    }

    /// The BIOS values of this boot, or 100% where they are lost.
    fn load(&mut self, ports: &mut Ports) -> Result<Handback, Trouble> {
        if let Some(to) = self.to {
            return Ok(to);
        }
        let board = check_board(ports.chip, &self.board)?;
        let looked = ports.store.look();
        if looked.baseline == Stored::Unreadable && *self.unreadable.get_or_insert(Duration::ZERO) < BUSY_FILE {
            return Err(Trouble::BaselineUnreadable);
        }
        let verdict = judge(board, looked.files(), self.boot, ports.clock.wall());
        let to = match verdict.state() {
            Files::Saved(baseline) => Handback::from_bios(board, baseline.regs()),
            Files::Lost(_) => Handback::full(board),
            Files::Untouched(why) => return Err(Trouble::NoBaseline(why)),
        };
        self.to = Some(to);
        Ok(to)
    }

    fn start(&mut self, ports: &mut Ports) -> Option<Trouble> {
        if !self.owned {
            return None;
        }
        if ports.old_service.running() {
            return Some(Trouble::OldServiceRuns);
        }
        match self.load(ports).and_then(|to| give_back(ports.chip, &self.board, &to)) {
            Ok(()) => {
                ports.pipe.say(READY);
                self.ready = true;
                self.phase = Phase::Watching(Grip::Idle);
                None
            }
            Err(why) => Some(why),
        }
    }

    /// Ends the guardian, then hands back. Done only once it has ended, as until then it could write again.
    fn take(&mut self, waited: Option<Duration>, passed: Duration, ports: &mut Ports) -> Option<Trouble> {
        if !ports.guardian.ended() {
            ports.guardian.end();
        }
        let waited = waited.map_or(Duration::ZERO, |waited| waited.saturating_add(passed));
        self.phase = Phase::TakingOver { waited: Some(waited) };
        if !ports.guardian.ended() && waited < END_WAIT {
            return None;
        }
        let (done, trouble) = self.leave_the_bios_in_charge(ports);
        if done && ports.guardian.ended() {
            self.phase = Phase::Done;
        }
        trouble
    }

    fn leave(&mut self, ports: &mut Ports) -> Option<Trouble> {
        let (done, trouble) = self.leave_the_bios_in_charge(ports);
        if done {
            self.phase = Phase::Done;
        }
        trouble
    }

    /// One try. True: there is nothing more to write, now or later.
    fn leave_the_bios_in_charge(&mut self, ports: &mut Ports) -> (bool, Option<Trouble>) {
        // Without the mutex we never said `ready`, so this guardian never drove. Whoever holds it looks after the fans.
        if !self.owned {
            return (true, None);
        }
        // Likewise before `ready`: this guardian never drove, and today's service looks after the fans.
        if !self.ready && ports.old_service.running() {
            return (true, Some(Trouble::OldServiceRuns));
        }
        let to = match self.load(ports) {
            Ok(to) => to,
            // Nothing of ours is on the chip, or it is a board we never write.
            Err(why @ (Trouble::NoBaseline(_) | Trouble::NotVerified(NotVerified::Board))) => return (true, Some(why)),
            Err(why) => {
                // The chip can't be judged yet. Without either file there was never a write this boot.
                let looked = ports.store.look();
                return (looked.baseline == Stored::Missing && looked.mark == Stored::Missing, Some(why));
            }
        };
        match give_back(ports.chip, &self.board, &to) {
            Ok(()) => (true, None),
            Err(why) => (false, Some(why)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_lines_are_understood() {
        let ms = Duration::from_millis;
        for (line, said) in [
            ("armed 0", Said::Armed(ms(0))),
            ("armed 1500", Said::Armed(ms(1500))),
            ("released", Said::Released),
            ("stop", Said::Stop),
            ("beat 0 7", Said::Beat(0, ms(7))),
            ("beat 18446744073709551615 18446744073709551615", Said::Beat(u64::MAX, ms(u64::MAX))),
        ] {
            assert_eq!(parse(line), said, "{line}");
        }
        for line in [
            "",
            "beat",
            "beat ",
            "beat 1",
            "beat 1 ",
            "beat +5 1",
            "beat -1 1",
            "beat 1 +2",
            "beat 1 2 3",
            "beat  1 2",
            "beat 1  2",
            "beat 1 2\r",
            "beat 18446744073709551616 1",
            "beat 1 18446744073709551616",
            "armed",
            "Armed 1",
            "armed ",
            "armed 1 ",
            "released 1",
            "stop 1",
            " stop",
            "ready",
            "pause",
        ] {
            assert_eq!(parse(line), Said::Nonsense, "{line:?}");
        }
    }
}
