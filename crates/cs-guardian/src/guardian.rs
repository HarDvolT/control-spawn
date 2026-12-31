//! The states of docs/rust/fans.md section 3.
//!
//! One rule holds them together: this run's speeds are on the chip only in `Driving` and `HandingBack`. Every way out of
//! `Driving` goes through [`give_back`], and `HandingBack` is left only once the chip was read back. An earlier run's
//! speeds are restored by the first probe that knows the board.

use std::time::Duration;

use cs_fan_logic::{
    CurveHeader, FanId, LogicState, NotArmed, SafetyStatus, SensorKind, StallWatch, TestRefused, TestStatus, TickInput,
    stall::UNMEASURED_FLOOR, tick,
};
use cs_hw_nct67xx::{Distrust, NotVerified, State as Files, judge, unconfirmed, verify};

use crate::handback::{Handback, Held, NotWritten, give_back, holds, write};
use crate::input::{Input, rpm, speeds, temps};
use crate::{ChipError, FanSetting, Ports, Settings, StopSpeed};

/// The clock moved further than this between two steps: the PC slept, or stood still. The same as in `cs-fan-logic`.
const LONGEST_GAP: Duration = Duration::from_secs(5);
/// FanGuard answers every beat. This long without an answer and it is stuck.
const GUARD_SILENT: Duration = Duration::from_secs(3);
const GUARD_START: Duration = Duration::from_secs(30);
/// Before looking again at something that rarely changes, such as the board.
const LOOK_AGAIN: Duration = Duration::from_secs(30);
const SOON: Duration = Duration::from_secs(1);
const LONGEST_BACKOFF: Duration = Duration::from_secs(30);
/// Driving this long without trouble, and the next error waits 1 s again.
const STEADY: Duration = Duration::from_secs(60);

/// Why no fan is driven.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reason {
    /// Told to only look. Nothing is written or saved.
    Observe,
    NotVerified(NotVerified),
    /// What the shared files or their folder don't allow.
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
    ReadOnly { why: Reason, retry: Option<Duration> },
    Waiting { to: Handback, mark: Option<Vec<u8>>, since: Duration },
    Driving(Box<Drive>),
    HandingBack { to: Handback, then: Then },
    Backoff { delay: Duration, until: Duration },
}

#[derive(Debug)]
pub struct Guardian {
    observe: bool,
    settings: Settings,
    phase: Phase,
    /// The chip may hold speeds from before: restore at the next probe.
    restore_due: bool,
    restart_needed: bool,
    /// The number of the running FanGuard.
    guard: Option<u32>,
    generation: u32,
    /// `armed` was sent and `released` wasn't.
    armed: bool,
    beat: u64,
    answered: u64,
    /// When the guard last answered a new beat, or got one with none outstanding.
    heard: Duration,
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
            restart_needed: false,
            guard: None,
            generation: 0,
            armed: false,
            beat: 0,
            answered: 0,
            heard: Duration::ZERO,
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

    /// Call once a second.
    pub fn step(&mut self, input: &Input, ports: &mut Ports) -> Report {
        let jumped = self.stepped && input.now.checked_sub(self.now).is_none_or(|gap| gap > LONGEST_GAP);
        (self.now, self.stepped) = (input.now, true);
        (self.safety, self.fault) = (None, None);
        if jumped {
            self.wake(ports);
        }
        self.check_guard(input, ports);
        match std::mem::replace(&mut self.phase, Phase::Probing) {
            Phase::Probing => self.probe(input, ports),
            Phase::ReadOnly { why, retry } => {
                if retry.is_some_and(|at| input.now >= at) {
                    self.probe(input, ports);
                } else {
                    self.phase = Phase::ReadOnly { why, retry };
                }
            }
            Phase::Waiting { to, mark, since } => self.wait(to, mark, since, input, ports),
            Phase::Driving(drive) => self.drive(drive, input, ports),
            Phase::HandingBack { to, then } => self.hand_back(to, then, ports),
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
        }
    }

    /// Before Windows sleeps.
    pub fn suspend(&mut self, ports: &mut Ports) {
        self.let_go(Then::Asleep, ports);
    }

    pub fn resume(&mut self) {
        match &mut self.phase {
            Phase::ReadOnly { why: Reason::Asleep, .. } => self.phase = Phase::Probing,
            Phase::HandingBack { then, .. } if *then == Then::Asleep => *then = Then::Probe,
            _ => return,
        }
        // Sleep can change the chip.
        self.restore_due = true;
    }

    /// Before the service ends. False: the chip hasn't taken its values. Keep calling [`Guardian::step`], or end the
    /// process without telling FanGuard to stop, so that it restores.
    ///
    /// It hands back what this run drives. What an earlier run left is restored by [`Guardian::step`], so call that once
    /// before stopping.
    pub fn stop(&mut self, ports: &mut Ports) -> bool {
        self.let_go(Then::Stopped, ports);
        !matches!(self.phase, Phase::HandingBack { .. })
    }

    /// The user confirmed a header, changed its curve, or gave it back to the BIOS.
    pub fn set_fan(&mut self, header: CurveHeader, setting: FanSetting) {
        self.settings.fans[header.index()] = setting;
        match &mut self.phase {
            // A curve on a sensor never read runs every fan at full speed until it is read, and the status says so.
            Phase::Driving(drive) => {
                let _ = drive.logic.set_fan(header, setting.logic());
            }
            Phase::ReadOnly { why: Reason::NoHeaders | Reason::NoReading(_), .. } => self.phase = Phase::Probing,
            _ => {}
        }
    }

    pub fn set_stop_speed(&mut self, header: CurveHeader, stop: StopSpeed) {
        self.settings.stops[header.index()] = stop;
        if let Phase::Driving(drive) = &mut self.phase {
            // A damaged value already means full speed for this fan.
            let _ = drive.logic.set_stops_below(header, stop.percent());
        }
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
            _ => self.settle(then, ports),
        }
    }

    /// On wake: check chip and board again, then arm again.
    fn wake(&mut self, ports: &mut Ports) {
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
            _ => {}
        }
        self.restore_due = true;
    }

    fn check_guard(&mut self, input: &Input, ports: &mut Ports) {
        let news = input.guard;
        if !self.guard.is_some_and(|running| news.generation == running && !news.alive) {
            return;
        }
        (self.guard, self.armed) = (None, false);
        self.fault = Some(Fault::GuardLost);
        match std::mem::replace(&mut self.phase, Phase::Probing) {
            Phase::Driving(drive) => self.hand_back(drive.to, Then::Backoff, ports),
            Phase::Waiting { .. } => self.back_off(),
            other => self.phase = other,
        }
    }

    fn read_only(&mut self, why: Reason, again: Duration) {
        self.phase = Phase::ReadOnly { why, retry: Some(self.now.saturating_add(again)) };
    }

    fn back_off(&mut self) {
        let delay = self.backoff;
        self.backoff = (delay * 2).min(LONGEST_BACKOFF);
        self.phase = Phase::Backoff { delay, until: self.now.saturating_add(delay) };
    }

    fn fail(&mut self, fault: Fault) {
        self.fault = Some(fault);
        self.back_off();
    }

    fn end_guard(&mut self, ports: &mut Ports) {
        ports.guard.end();
        (self.guard, self.armed) = (None, false);
    }

    fn hand_back(&mut self, to: Handback, then: Then, ports: &mut Ports) {
        if give_back(ports.chip, &to) {
            self.restore_due = false;
            if self.armed {
                ports.guard.released();
                self.armed = false;
            }
            self.settle(then, ports);
        } else {
            self.phase = Phase::HandingBack { to, then };
        }
    }

    /// The chip holds nothing of ours here.
    fn settle(&mut self, then: Then, ports: &mut Ports) {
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

    /// Board, files, restore, and everything that must be true before FanGuard is asked for.
    fn probe(&mut self, input: &Input, ports: &mut Ports) {
        let Ok((id, base)) = ports.chip.identify() else { return self.fail(Fault::ChipUnreachable) };
        let board = match verify(input.board, id, base) {
            Ok(board) => board,
            Err(why) => return self.read_only(Reason::NotVerified(why), LOOK_AGAIN),
        };
        let looked = ports.store.look();
        let verdict = judge(board, looked.files(), input.boot, input.wall);
        self.restart_needed = matches!(verdict.state(), Files::Lost(_));
        if self.observe {
            return self.read_only(Reason::Observe, LOOK_AGAIN);
        }
        // Rule 9: what an earlier run left on the chip goes first.
        if let Some(bios) = verdict.handback().filter(|_| self.restore_due) {
            // Save what rules 6 and 7 ask for. Should that fail, the BIOS values or 100% are written all the same.
            if let Some(full) = verdict.save_first() {
                let _ = ports.store.save_baseline(&full.to_bytes());
            }
            if let Some(mark) = verdict.mark_first() {
                let _ = ports.store.save_mark(&mark);
            }
            self.hand_back(Handback::from_bios(bios), Then::Probe, ports);
            if self.restore_due {
                return;
            }
        }
        self.restore_due = false;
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
            Files::Saved(baseline) => Handback::from_bios(baseline.regs()),
            Files::Lost(_) => {
                if let Some(full) = verdict.save_first()
                    && ports.store.save_baseline(&full.to_bytes()).is_err()
                {
                    return self.fail(Fault::SaveFailed);
                }
                Handback::full()
            }
            Files::Untouched(_) => {
                // Read twice: a chip that answers two ways isn't saved as the BIOS.
                let (Ok(regs), Ok(again)) = (ports.chip.registers(), ports.chip.registers()) else {
                    return self.fail(Fault::ChipUnreadable);
                };
                if !unconfirmed(&regs, &again).is_empty() {
                    return self.fail(Fault::ChipUnreadable);
                }
                let Ok((baseline, bytes)) = verdict.capture(regs) else { return self.fail(Fault::ChipUnreadable) };
                if ports.store.save_baseline(&baseline.to_bytes()).is_err() {
                    return self.fail(Fault::SaveFailed);
                }
                mark = Some(bytes);
                Handback::from_bios(baseline.regs())
            }
        };
        if self.guard.is_none() {
            self.generation = self.generation.wrapping_add(1);
            if !ports.guard.start(self.generation) {
                return self.fail(Fault::GuardNotReady);
            }
            self.guard = Some(self.generation);
        }
        self.phase = Phase::Waiting { to, mark, since: self.now };
    }

    fn wait(&mut self, to: Handback, mark: Option<Vec<u8>>, since: Duration, input: &Input, ports: &mut Ports) {
        let news = input.guard;
        if !(self.guard == Some(news.generation) && news.alive && news.ready) {
            if input.now.saturating_sub(since) >= GUARD_START {
                self.end_guard(ports);
                return self.fail(Fault::GuardNotReady);
            }
            self.phase = Phase::Waiting { to, mark, since };
            return;
        }
        // Fresh: the readings of the probe may be half a minute old.
        let mut logic = match self.logic_state(input) {
            Ok(logic) => logic,
            Err(NotArmed(kind)) => return self.read_only(Reason::NoReading(kind), SOON),
        };
        for header in CurveHeader::ALL {
            // A damaged value means full speed for that fan.
            let _ = logic.set_stops_below(header, self.settings.stops[header.index()].percent());
        }
        if let Some(mark) = &mark
            && ports.store.save_mark(mark).is_err()
        {
            return self.fail(Fault::SaveFailed);
        }
        if !ports.guard.armed() {
            self.end_guard(ports);
            return self.fail(Fault::GuardNotReady);
        }
        self.armed = true;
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
            self.end_guard(ports);
            self.fault = Some(Fault::GuardSilent);
            return self.hand_back(drive.to, Then::Backoff, ports);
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
                    ports.guard.beat(self.beat);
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
