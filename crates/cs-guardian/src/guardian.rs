//! The states of docs/rust/fans.md section 3.
//!
//! One rule holds them together: this run's speeds are on the chip only in `Driving` and `HandingBack`. Every way out of
//! `Driving` goes through [`give_back`], and `HandingBack` is left only once the chip was read back.
//!
//! An earlier run's speeds are restored by the first probe that knows the board, and not before our FanGuard is `ready`.
//! Restoring is a fan write, and only the holder of the fan owner mutex writes: FanGuard holds it from `ready`
//! (fans.md: "An abandoned mutex counts as taken. Then rule 9 runs"). Without it another program may be driving.
//!
//! Before the first write of a restore or a drive, `armed` is sent and its answer waited for, in `WaitingForGuard`.

use std::time::Duration;

use cs_fan_logic::{
    BadFloor, CurveHeader, FanId, LogicState, NotArmed, SafetyStatus, SensorKind, StallWatch, TestRefused, TestStatus, TickInput,
    stall::UNMEASURED_FLOOR, tick,
};
use cs_hw_nct67xx::{Distrust, NotVerified, State as Files, judge, unconfirmed, verify};

use crate::handback::{Handback, Held, NotWritten, give_back, holds, reads_right, write};
use crate::input::{Input, rpm, speeds, temps};
use crate::ports::one_call;
use crate::{ChipError, FanSetting, GuardNews, Ports, Settings, StopSpeed, Stored};

/// The clock moved further than this between two steps: the PC slept, or stood still. The same as in `cs-fan-logic`.
const LONGEST_GAP: Duration = Duration::from_secs(5);
/// FanGuard answers every `armed` and beat. This long without an answer and it is stuck.
const GUARD_SILENT: Duration = Duration::from_secs(3);
/// Until `ready`, FanGuard says `waiting` about once a second. This long without a word and it hangs. For its first word
/// the limit doubles, up to [`LONGEST_FIRST_WORD`], with each FanGuard that never said one: on a slow PC a fixed limit
/// would end every one of them, and the fans would never be given back.
const GUARD_HUNG: Duration = Duration::from_secs(5);
const LONGEST_FIRST_WORD: Duration = Duration::from_secs(30);
/// A baseline that can't be read is asked for again for so long, as FanGuard does: one busy moment must not mean 100%
/// until a restart.
const BUSY_FILE: Duration = Duration::from_secs(2);
/// So many FanGuards in a row that never got ready, and the user should be told.
const GUARDS_FAILED: u32 = 3;
/// Before looking again at something that rarely changes, such as the board.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
const SOON: Duration = Duration::from_secs(1);
const LONGEST_BACKOFF: Duration = Duration::from_secs(30);
/// The longest wait while speeds of ours may still be on the chip.
const LONGEST_WITH_OURS: Duration = Duration::from_secs(5);
/// Driving this long without trouble, and the next error waits 1 s again.
const STEADY: Duration = Duration::from_secs(60);

/// Why no fan is driven.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reason {
    /// Told to only look. Nothing is written or saved.
    Observe,
    NotVerified(NotVerified),
    /// What the shared files, their folder or the chip's values don't allow.
    Files(Distrust),
    /// No header is confirmed.
    NoHeaders,
    /// A temperature that is needed hasn't been read.
    NoReading(SensorKind),
    Asleep,
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Probing,
    ReadOnly(Reason),
    WaitingForGuard,
    Driving,
    /// The chip wouldn't take its values yet. Tried again every step, with no beat.
    HandingBack,
    /// Waits this long, then probes again.
    Backoff(Duration),
}

/// What went wrong on a step, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    ChipUnreachable,
    ChipUnreadable,
    /// A header no longer read as we left it.
    ChipChanged,
    WriteNotHeld,
    /// The chip didn't read back as handed back.
    NotHandedBack,
    SaveFailed,
    GuardNotReady,
    GuardLost,
    GuardSilent,
    /// The clock jumped or went back.
    Woke,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub state: State,
    /// From the fan rules, on a step that drove.
    pub safety: Option<SafetyStatus>,
    pub fault: Option<Fault>,
    /// Fans that were seen to stop on this step.
    pub stalled: Vec<FanId>,
    /// The BIOS values of this boot are lost, so handing back means 100% until a restart.
    pub restart_needed: bool,
    /// An earlier run's speeds may still be on the chip. Normal for a moment after a start. If it stays, the user must be
    /// told: "The fans may be stuck at an old speed. Restart the PC."
    pub earlier_speeds: bool,
    /// Three FanGuards in a row ended, were ended or wouldn't start, before one was ready. The user should be told.
    pub guard_keeps_failing: bool,
}

/// Where to go once the chip is handed back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Probe,
    Backoff,
    NoHeaders,
    Asleep,
    Stopped,
}

#[derive(Debug)]
struct Drive {
    logic: LogicState,
    to: Handback,
    driven: [bool; 6],
    /// What the chip should still read at the next step. None: not known.
    held: Option<Held>,
    since: Duration,
}

#[derive(Debug)]
enum Phase {
    Probing,
    ReadOnly {
        why: Reason,
        retry: Option<Duration>,
    },
    /// For `ready`, and once `armed` is sent for its answer.
    Waiting {
        to: Handback,
        mark: Option<Vec<u8>>,
    },
    Driving(Box<Drive>),
    HandingBack {
        to: Handback,
        then: Then,
    },
    Backoff {
        delay: Duration,
        until: Duration,
    },
}

#[derive(Debug)]
pub struct Guardian {
    observe: bool,
    settings: Settings,
    phase: Phase,
    /// The chip may hold speeds from before: restore at the next probe.
    restore_due: bool,
    /// Whether the files say something of ours may be on the chip. None: not looked yet.
    found: Option<bool>,
    /// A sleep or a stop that waits for that restore.
    leaving: Option<Then>,
    restart_needed: bool,
    /// The number of the running FanGuard.
    guard: Option<u32>,
    generation: u32,
    /// `armed` was sent and `released` wasn't: when it was sent, on the clock of `now`.
    armed: Option<Duration>,
    /// `armed` lines sent to the running FanGuard.
    asked: u32,
    /// Its `waiting` lines seen so far.
    waits_seen: u32,
    /// When it last said one, or the wait for it began.
    spoke: Duration,
    /// How long the next FanGuard may take for its first word.
    first_word: Duration,
    /// It said `ready`.
    was_ready: bool,
    /// FanGuards in a row that were gone before they said `ready`.
    unready: u32,
    beat: u64,
    answered: u64,
    /// When the guard last answered a new beat, or got one with none outstanding.
    heard: Duration,
    /// When the baseline was first found unreadable, and when last. None: it could be read.
    unreadable: Option<(Duration, Duration)>,
    now: Duration,
    stepped: bool,
    backoff: Duration,
    stall: StallWatch,
    safety: Option<SafetyStatus>,
    fault: Option<Fault>,
}

impl Guardian {
    /// `observe` never writes a fan, saves a file or starts FanGuard.
    pub fn new(settings: Settings, observe: bool) -> Self {
        Self {
            observe,
            settings,
            phase: Phase::Probing,
            restore_due: true,
            found: None,
            leaving: None,
            restart_needed: false,
            guard: None,
            generation: 0,
            armed: None,
            asked: 0,
            waits_seen: 0,
            spoke: Duration::ZERO,
            first_word: GUARD_HUNG,
            was_ready: false,
            unready: 0,
            beat: 0,
            answered: 0,
            heard: Duration::ZERO,
            unreadable: None,
            now: Duration::ZERO,
            stepped: false,
            backoff: SOON,
            stall: StallWatch::default(),
            safety: None,
            fault: None,
        }
    }

    pub fn state(&self) -> State {
        match &self.phase {
            Phase::Probing => State::Probing,
            Phase::ReadOnly { why, .. } => State::ReadOnly(*why),
            Phase::Waiting { .. } => State::WaitingForGuard,
            Phase::Driving(_) => State::Driving,
            Phase::HandingBack { .. } => State::HandingBack,
            Phase::Backoff { delay, .. } => State::Backoff(*delay),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Call once a second. It makes 40 chip calls at most.
    pub fn step(&mut self, input: &Input, ports: &mut Ports) -> Report {
        one_call(ports, |ports| self.advance(input, ports))
    }

    fn advance(&mut self, input: &Input, ports: &mut Ports) -> Report {
        let jumped = self.stepped && input.now.checked_sub(self.now).is_none_or(|gap| gap > LONGEST_GAP);
        (self.now, self.stepped) = (input.now, true);
        (self.safety, self.fault) = (None, None);
        let pending = matches!(self.phase, Phase::HandingBack { .. });
        let drove = matches!(self.phase, Phase::Driving(_));
        if jumped {
            self.wake(ports);
        }
        self.check_guard(input, ports);
        match std::mem::replace(&mut self.phase, Phase::Probing) {
            // One handback a step. A wake that has just done one may find another to do, with other values in the files.
            Phase::Probing if drove => {}
            Phase::Probing => self.probe(input, ports),
            Phase::ReadOnly { why, retry } => {
                if retry.is_some_and(|at| input.now >= at) {
                    self.probe(input, ports);
                } else {
                    self.phase = Phase::ReadOnly { why, retry };
                }
            }
            Phase::Waiting { to, mark } => self.wait(to, mark, input, ports),
            Phase::Driving(drive) => self.drive(drive, input, ports),
            // What a wake or a lost guard has just tried waits for the next step too.
            Phase::HandingBack { to, then } if pending => self.hand_back(to, then, ports),
            just_tried @ Phase::HandingBack { .. } => self.phase = just_tried,
            Phase::Backoff { delay, until } => {
                if input.now >= until {
                    self.probe(input, ports);
                } else {
                    self.phase = Phase::Backoff { delay, until };
                }
            }
        }
        Report {
            state: self.state(),
            safety: self.safety,
            fault: self.fault,
            stalled: self.watch_stalls(input),
            restart_needed: self.restart_needed,
            earlier_speeds: !self.observe && self.restore_due && self.found == Some(true),
            guard_keeps_failing: self.unready >= GUARDS_FAILED,
        }
    }

    /// Before Windows sleeps. An earlier run's speeds that aren't restored yet are restored by [`Guardian::step`], before
    /// the sleep or after [`Guardian::resume`].
    pub fn suspend(&mut self, ports: &mut Ports) {
        one_call(ports, |ports| self.let_go(Then::Asleep, ports));
    }

    pub fn resume(&mut self) {
        self.forget_sleep();
        match &mut self.phase {
            Phase::ReadOnly { why: Reason::Asleep, .. } => self.phase = Phase::Probing,
            Phase::HandingBack { then, .. } if *then == Then::Asleep => *then = Then::Probe,
            _ => return,
        }
        // Sleep can change the chip.
        self.restore_due = true;
    }

    /// Before the service ends. False: not done, so keep calling [`Guardian::step`] until the state is
    /// `ReadOnly(Stopped)`. A caller that gives up ends the process without telling FanGuard to stop, so that it restores.
    ///
    /// Before the first step it is false: an earlier run's speeds may be on the chip.
    pub fn stop(&mut self, ports: &mut Ports) -> bool {
        one_call(ports, |ports| self.let_go(Then::Stopped, ports));
        self.leaving.is_none() && !matches!(self.phase, Phase::HandingBack { .. })
    }

    /// The user confirmed a header, changed its curve, or gave it back to the BIOS. The setting is kept either way.
    ///
    /// An error names a sensor the curve follows that was never read: every fan runs at 100% until it is. When no fan is
    /// driven, the next arming checks instead, and waits with [`Reason::NoReading`].
    pub fn set_fan(&mut self, header: CurveHeader, setting: FanSetting) -> Result<(), NotArmed> {
        self.settings.fans[header.index()] = setting;
        match &mut self.phase {
            Phase::Driving(drive) => return drive.logic.set_fan(header, setting.logic()),
            Phase::ReadOnly { why: Reason::NoHeaders | Reason::NoReading(_), .. } => self.phase = Phase::Probing,
            _ => {}
        }
        Ok(())
    }

    /// An error: the value is damaged, and the fan runs at full speed until a good one is set.
    pub fn set_stop_speed(&mut self, header: CurveHeader, stop: StopSpeed) -> Result<(), BadFloor> {
        self.settings.stops[header.index()] = stop;
        if let Phase::Driving(drive) = &mut self.phase {
            return drive.logic.set_stops_below(header, stop.percent());
        }
        if stop.percent().is_none_or(|p| (0.0..=100.0).contains(&p)) { Ok(()) } else { Err(BadFloor) }
    }

    pub fn start_test(&mut self, header: CurveHeader) -> Result<(), TestRefused> {
        match &mut self.phase {
            Phase::Driving(drive) => drive.logic.start_test(header),
            _ => Err(TestRefused::NotDriven),
        }
    }

    pub fn stop_test(&mut self) {
        if let Phase::Driving(drive) = &mut self.phase {
            drive.logic.stop_test();
        }
    }

    /// For sleep and stop. Stopped is final.
    fn let_go(&mut self, then: Then, ports: &mut Ports) {
        match std::mem::replace(&mut self.phase, Phase::Probing) {
            Phase::Driving(drive) => self.hand_back(drive.to, then, ports),
            Phase::HandingBack { to, then: before } => {
                let then = if before == Then::Stopped { before } else { then };
                self.hand_back(to, then, ports);
            }
            stopped @ Phase::ReadOnly { why: Reason::Stopped, .. } => self.phase = stopped,
            // Something of ours may be on the chip and nothing has restored it: that comes first.
            other if !self.observe && self.restore_due && self.found != Some(false) => {
                if self.leaving != Some(Then::Stopped) {
                    self.leaving = Some(then);
                }
                // Go on waiting. From anywhere else, look on the next step.
                if matches!(other, Phase::Waiting { .. } | Phase::Backoff { .. }) {
                    self.phase = other;
                }
            }
            _ => self.settle(then, ports),
        }
    }

    /// The PC is awake again, so a sleep that was still waiting is over.
    fn forget_sleep(&mut self) {
        if self.leaving == Some(Then::Asleep) {
            self.leaving = None;
        }
    }

    /// On wake: check chip and board again, then arm again.
    fn wake(&mut self, ports: &mut Ports) {
        self.forget_sleep();
        match std::mem::replace(&mut self.phase, Phase::Probing) {
            Phase::Driving(drive) => {
                self.fault = Some(Fault::Woke);
                self.hand_back(drive.to, Then::Probe, ports);
            }
            Phase::HandingBack { to, then } => {
                let then = if then == Then::Stopped { then } else { Then::Probe };
                self.phase = Phase::HandingBack { to, then };
            }
            stopped @ Phase::ReadOnly { why: Reason::Stopped, .. } => self.phase = stopped,
            // Armed to drive, and nothing written yet. After a sleep FanGuard expects `released`.
            Phase::Waiting { .. } if !self.restore_due => self.disarm(ports),
            _ => {}
        }
        self.restore_due = true;
    }

    fn check_guard(&mut self, input: &Input, ports: &mut Ports) {
        let news = input.guard;
        if self.guard != Some(news.generation) {
            return;
        }
        let silent = !self.has_spoken();
        if news.ready {
            (self.was_ready, self.unready) = (true, 0);
        }
        if silent && (news.ready || news.waiting > 0) && input.now.saturating_sub(self.spoke) <= GUARD_HUNG {
            self.first_word = GUARD_HUNG;
        }
        if news.waiting != self.waits_seen {
            (self.waits_seen, self.spoke) = (news.waiting, input.now);
        }
        if news.alive {
            return;
        }
        if !self.was_ready {
            self.count_unready();
        }
        (self.guard, self.armed) = (None, None);
        self.fault = Some(Fault::GuardLost);
        self.may_have_written();
        match std::mem::replace(&mut self.phase, Phase::Probing) {
            Phase::Driving(drive) => self.hand_back(drive.to, Then::Backoff, ports),
            Phase::Waiting { .. } => self.back_off(),
            other => self.phase = other,
        }
    }

    /// Nobody else can hand back speeds of ours while we wait, so that wait is short.
    fn at_most(&self, wait: Duration) -> Duration {
        let ours = !self.observe && self.restore_due && self.found != Some(false);
        if ours { wait.min(LONGEST_WITH_OURS) } else { wait }
    }

    fn read_only(&mut self, why: Reason, again: Duration) {
        self.phase = Phase::ReadOnly { why, retry: Some(self.now.saturating_add(self.at_most(again))) };
    }

    fn back_off(&mut self) {
        let delay = self.at_most(self.backoff);
        self.backoff = (self.backoff * 2).min(LONGEST_BACKOFF);
        self.phase = Phase::Backoff { delay, until: self.now.saturating_add(delay) };
    }

    fn fail(&mut self, fault: Fault) {
        self.fault = Some(fault);
        self.back_off();
    }

    /// Our FanGuard is ready, so the fan owner mutex is ours.
    fn guard_holds(&self, news: GuardNews) -> bool {
        self.guard == Some(news.generation) && news.alive && news.ready
    }

    /// Starts FanGuard if none runs, and waits for it.
    fn await_guard(&mut self, to: Handback, mark: Option<Vec<u8>>, ports: &mut Ports) {
        if self.guard.is_none() {
            self.generation = self.generation.wrapping_add(1);
            if !ports.guard.start(self.generation) {
                self.count_unready();
                return self.fail(Fault::GuardNotReady);
            }
            self.guard = Some(self.generation);
            (self.asked, self.waits_seen, self.was_ready) = (0, 0, false);
        }
        // Also for one that runs already: a sleep in between is no silence of its.
        self.spoke = self.now;
        self.phase = Phase::Waiting { to, mark };
    }

    /// The running FanGuard has said something.
    fn has_spoken(&self) -> bool {
        self.was_ready || self.waits_seen > 0
    }

    fn count_unready(&mut self) {
        self.unready = self.unready.saturating_add(1);
    }

    /// Sends `armed`. False: it couldn't be, and that FanGuard is ended.
    fn arm(&mut self, ports: &mut Ports) -> bool {
        let at = ports.clock.awake();
        if !ports.guard.armed(at) {
            self.end_guard(ports);
            self.fail(Fault::GuardNotReady);
            return false;
        }
        self.armed = Some(self.now);
        self.asked = self.asked.wrapping_add(1);
        true
    }

    /// Has our FanGuard answered the last `armed`?
    fn answered_armed(&self, news: GuardNews) -> bool {
        self.armed.is_some() && self.guard_holds(news) && news.armed >= self.asked
    }

    /// `armed` was sent too long ago, answered or not: FanGuard counts from when it was sent, so it is taking over by now.
    /// An answer seen late, because we were held up, is no leave to write. True: that FanGuard is ended.
    fn armed_too_long(&mut self, ports: &mut Ports) -> bool {
        let late = self.armed.is_some_and(|sent| self.now.saturating_sub(sent) >= GUARD_SILENT);
        if late {
            self.end_guard(ports);
            self.may_have_written();
            self.fail(Fault::GuardSilent);
        }
        late
    }

    /// Whether to ask for the baseline again before judging it.
    fn baseline_is_busy(&mut self, baseline: &Stored) -> bool {
        if *baseline != Stored::Unreadable {
            self.unreadable = None;
            return false;
        }
        // Another one much later is a new moment.
        let first = self
            .unreadable
            .filter(|(_, last)| self.now.saturating_sub(*last) <= LONGEST_GAP)
            .map_or(self.now, |(first, _)| first);
        self.unreadable = Some((first, self.now));
        self.now.saturating_sub(first) < BUSY_FILE
    }

    /// Only with nothing of ours on the chip: FanGuard may stop counting.
    fn disarm(&mut self, ports: &mut Ports) {
        if self.armed.take().is_some() {
            ports.guard.released();
        }
    }

    /// FanGuard hands back before it is ready, and one that ends in the middle of that leaves the chip half written. So
    /// look at it again, and soon.
    fn may_have_written(&mut self) {
        self.restore_due = true;
        // What is known to be there stays known, for the user's warning.
        if self.found == Some(false) {
            self.found = None;
        }
        let soon = self.now.saturating_add(LONGEST_WITH_OURS);
        if let Phase::ReadOnly { retry: Some(at), .. } | Phase::Backoff { until: at, .. } = &mut self.phase {
            *at = (*at).min(soon);
        }
    }

    fn end_guard(&mut self, ports: &mut Ports) {
        ports.guard.end();
        (self.guard, self.armed) = (None, None);
    }

    fn hand_back(&mut self, to: Handback, then: Then, ports: &mut Ports) {
        if give_back(ports.chip, &to) {
            self.handed_back(then, ports);
        } else {
            // What led here says more, when there is something.
            self.fault = self.fault.or(Some(Fault::NotHandedBack));
            self.phase = Phase::HandingBack { to, then };
        }
    }

    fn handed_back(&mut self, then: Then, ports: &mut Ports) {
        (self.restore_due, self.found) = (false, Some(false));
        self.settle(then, ports);
    }

    /// The chip holds nothing of ours here, or there never was anything.
    fn settle(&mut self, then: Then, ports: &mut Ports) {
        self.disarm(ports);
        match then {
            Then::Probe => self.phase = Phase::Probing,
            Then::Backoff => self.back_off(),
            Then::NoHeaders => self.read_only(Reason::NoHeaders, LOOK_AGAIN),
            Then::Asleep => self.phase = Phase::ReadOnly { why: Reason::Asleep, retry: None },
            Then::Stopped => {
                if self.guard.take().is_some() {
                    ports.guard.stop();
                }
                self.phase = Phase::ReadOnly { why: Reason::Stopped, retry: None };
            }
        }
    }

    fn logic_state(&self, input: &Input) -> Result<LogicState, NotArmed> {
        LogicState::arm(self.settings.fans.map(FanSetting::logic), &temps(input))
    }

    /// The chip can't be trusted with a write. Only the files can say whether an earlier run may have left speeds on it.
    fn no_chip(&mut self, why: Option<NotVerified>, ports: &mut Ports) {
        // Once it is known that nothing of ours is there, the files don't change that: after a handback they stay.
        if self.found != Some(false) {
            let looked = ports.store.look();
            self.found = Some(looked.baseline != Stored::Missing || looked.mark != Stored::Missing);
        }
        // Nothing of ours to restore: a sleep or a stop need not wait for the chip.
        if self.found == Some(false)
            && let Some(then) = self.leaving.take()
        {
            return self.settle(then, ports);
        }
        match why {
            Some(why) => self.read_only(Reason::NotVerified(why), LOOK_AGAIN),
            None => self.fail(Fault::ChipUnreachable),
        }
    }

    /// Board, files, restore, and everything that must be true before FanGuard is asked for.
    fn probe(&mut self, input: &Input, ports: &mut Ports) {
        let Ok((id, base)) = ports.chip.identify() else { return self.no_chip(None, ports) };
        let board = match verify(input.board, id, base) {
            Ok(board) => board,
            Err(why) => return self.no_chip(Some(why), ports),
        };
        let looked = ports.store.look();
        if !self.observe && self.baseline_is_busy(&looked.baseline) {
            // Looked at again on the next step.
            self.phase = Phase::Probing;
            return;
        }
        let verdict = judge(board, looked.files(), input.boot, input.wall);
        self.restart_needed = matches!(verdict.state(), Files::Lost(_));
        if self.observe {
            return self.read_only(Reason::Observe, LOOK_AGAIN);
        }
        // Rule 9: what an earlier run left on the chip goes first.
        if self.restore_due {
            self.found = Some(verdict.handback().is_some());
        }
        if let Some(bios) = verdict.handback().filter(|_| self.restore_due) {
            // Save what rules 6 and 7 ask for. Should that fail, the BIOS values or 100% are written all the same.
            if let Some(full) = verdict.save_first()
                && ports.store.save_baseline(&full.to_bytes()).is_err()
            {
                self.fault = Some(Fault::SaveFailed);
            }
            if let Some(mark) = verdict.mark_first()
                && ports.store.save_mark(&mark).is_err()
            {
                self.fault = Some(Fault::SaveFailed);
            }
            let to = Handback::from_bios(board, bios);
            if !self.guard_holds(input.guard) {
                return self.await_guard(to, None, ports);
            }
            // Mostly FanGuard has handed the chip back already. If not, these are fan writes too, and some can get lost.
            // Should we hang after that, FanGuard has to finish it, and it counts our silence only while armed.
            let right = reads_right(ports.chip, &to);
            if !right {
                if self.armed_too_long(ports) || self.armed.is_none() && !self.arm(ports) {
                    return;
                }
                if !self.answered_armed(input.guard) {
                    self.phase = Phase::Waiting { to, mark: None };
                    return;
                }
            }
            let leaving = self.leaving.take();
            let then = leaving.unwrap_or(Then::Probe);
            if right {
                self.handed_back(then, ports);
            } else {
                self.hand_back(to, then, ports);
            }
            if self.restore_due || leaving.is_some() {
                return;
            }
        }
        self.restore_due = false;
        if let Some(then) = self.leaving.take() {
            return self.settle(then, ports);
        }
        if self.settings.fans.iter().all(|fan| *fan == FanSetting::Bios) {
            return self.read_only(Reason::NoHeaders, LOOK_AGAIN);
        }
        if let Some(why) = verdict.no_drive() {
            return self.read_only(Reason::Files(why), LOOK_AGAIN);
        }
        if let Err(NotArmed(kind)) = self.logic_state(input) {
            return self.read_only(Reason::NoReading(kind), SOON);
        }
        let mut mark = verdict.mark_first();
        let to = match verdict.state() {
            Files::Saved(baseline) => Handback::from_bios(board, baseline.regs()),
            Files::Lost(_) => {
                if let Some(full) = verdict.save_first()
                    && ports.store.save_baseline(&full.to_bytes()).is_err()
                {
                    return self.fail(Fault::SaveFailed);
                }
                Handback::full(board)
            }
            Files::Untouched(_) => {
                // Read twice: a chip that answers two ways isn't saved as the BIOS.
                let (Ok(regs), Ok(again)) = (ports.chip.registers(), ports.chip.registers()) else {
                    return self.fail(Fault::ChipUnreadable);
                };
                if !unconfirmed(&regs, &again).is_empty() {
                    return self.fail(Fault::ChipUnreadable);
                }
                let (baseline, bytes) = match verdict.capture(regs) {
                    Ok(captured) => captured,
                    Err(why) => return self.read_only(Reason::Files(why), LOOK_AGAIN),
                };
                if ports.store.save_baseline(&baseline.to_bytes()).is_err() {
                    return self.fail(Fault::SaveFailed);
                }
                mark = Some(bytes);
                Handback::from_bios(board, baseline.regs())
            }
        };
        self.await_guard(to, mark, ports);
    }

    fn wait(&mut self, to: Handback, mark: Option<Vec<u8>>, input: &Input, ports: &mut Ports) {
        let news = input.guard;
        if !self.guard_holds(news) {
            let spoken = self.has_spoken();
            // One that says `waiting` may be at a chip that takes no writes, or behind an older FanGuard: left alone.
            if input.now.saturating_sub(self.spoke) >= if spoken { GUARD_HUNG } else { self.first_word } {
                if !spoken {
                    self.first_word = (self.first_word * 2).min(LONGEST_FIRST_WORD);
                }
                self.end_guard(ports);
                self.may_have_written();
                self.count_unready();
                return self.fail(Fault::GuardNotReady);
            }
            self.phase = Phase::Waiting { to, mark };
            return;
        }
        if self.armed_too_long(ports) {
            return;
        }
        if self.armed.is_some() && !self.answered_armed(news) {
            self.phase = Phase::Waiting { to, mark };
            return;
        }
        // It was waited for to restore: judge the files afresh, and do that.
        if self.restore_due {
            return self.probe(input, ports);
        }
        // Fresh: the readings of the probe may be half a minute old.
        let mut logic = match self.logic_state(input) {
            Ok(logic) => logic,
            Err(NotArmed(kind)) => {
                self.disarm(ports);
                return self.read_only(Reason::NoReading(kind), SOON);
            }
        };
        for header in CurveHeader::ALL {
            // A damaged value means full speed for that fan.
            let _ = logic.set_stops_below(header, self.settings.stops[header.index()].percent());
        }
        // Also when a restore armed it: baseline, mark, first write, whatever happened to the files in between.
        if let Some(mark) = &mark
            && ports.store.save_mark(mark).is_err()
        {
            return self.fail(Fault::SaveFailed);
        }
        if self.armed.is_none() {
            if self.arm(ports) {
                self.phase = Phase::Waiting { to, mark: None };
            }
            return;
        }
        (self.answered, self.heard) = (self.beat, input.now);
        let drive = Drive { logic, to, driven: [false; 6], held: None, since: input.now };
        self.drive(Box::new(drive), input, ports);
    }

    /// One tick: rules, chip, read-back, beat.
    fn drive(&mut self, mut drive: Box<Drive>, input: &Input, ports: &mut Ports) {
        let news = input.guard;
        if let Some(answered) = news.answered.filter(|n| self.guard == Some(news.generation) && *n > self.answered) {
            (self.answered, self.heard) = (answered.min(self.beat), input.now);
        }
        if self.beat > self.answered && input.now.saturating_sub(self.heard) >= GUARD_SILENT {
            self.fault = Some(Fault::GuardSilent);
            // Handed back first, then ended: until then it holds the owner mutex.
            self.hand_back(drive.to, Then::Backoff, ports);
            return self.end_guard(ports);
        }
        if self.settings.fans.iter().all(|fan| *fan == FanSetting::Bios) {
            return self.hand_back(drive.to, Then::NoHeaders, ports);
        }
        let temps = temps(input);
        let (frame, status) = tick(&mut drive.logic, &TickInput { now: input.now, temps: &temps, rpm: rpm(input) });
        self.safety = Some(status);
        if let TestStatus::Done { header, map } = status.test {
            self.settings.stops[header.index()] = map.stops_below.map_or(StopSpeed::NotMeasured, StopSpeed::At);
        }
        // Did anything else change the chip since the last tick?
        if let Some(held) = &drive.held {
            let fault = match ports.chip.registers() {
                Ok(got) if holds(held, &got) => None,
                Ok(_) => Some(Fault::ChipChanged),
                Err(ChipError::Failed) => Some(Fault::ChipUnreadable),
                // A taken bus lock: no write and no beat. FanGuard's 3 s cover a bus that stays stuck.
                Err(ChipError::Busy) => return self.miss(drive),
            };
            if fault.is_some() {
                self.fault = fault;
                return self.hand_back(drive.to, Then::Backoff, ports);
            }
        }
        drive.held = None;
        match write(ports.chip, &frame, &mut drive.driven, &drive.to) {
            Ok(held) => {
                drive.held = Some(held);
                if status.may_beat {
                    if self.beat == self.answered {
                        self.heard = input.now;
                    }
                    self.beat += 1;
                    // Read now, with the tick written and read back.
                    ports.guard.beat(self.beat, ports.clock.awake());
                }
                if input.now.saturating_sub(drive.since) >= STEADY {
                    self.backoff = SOON;
                }
            }
            Err(NotWritten::Busy) => return self.miss(drive),
            Err(NotWritten::NotHeld) => {
                self.fault = Some(Fault::WriteNotHeld);
                return self.hand_back(drive.to, Then::Backoff, ports);
            }
        }
        self.phase = Phase::Driving(drive);
    }

    /// A tick that didn't reach the chip. A fan test ends: it would measure a speed that was never written.
    fn miss(&mut self, mut drive: Box<Drive>) {
        drive.logic.stop_test();
        self.phase = Phase::Driving(drive);
    }

    /// Warnings only, in every state: the pump can die while the BIOS drives.
    fn watch_stalls(&mut self, input: &Input) -> Vec<FanId> {
        let (testing, floors) = match &self.phase {
            Phase::Driving(drive) => (drive.logic.testing(), drive.logic.stall_floors()),
            _ => (None, self.settings.stops.map(|stop| stop.percent().unwrap_or(UNMEASURED_FLOOR))),
        };
        self.stall.observe(input.now, speeds(input).as_ref(), testing, floors)
    }
}
