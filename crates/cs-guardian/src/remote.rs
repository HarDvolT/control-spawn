//! What the pipe may ask of the guardian, and what it may see. [`FanSide`] belongs to the fan thread and
//! [`PipeSide`] to the pipe's. Requests cross a short queue, and the picture goes out through a slot. The fan thread
//! never waits for either.
//!
//! A request changes the curve of headers that are confirmed already, and nothing else. It can't confirm a header, and
//! writes nothing to the chip: the next [`Guardian::step`] does that, under all its rules.

use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};

use cs_fan_logic::{Curve, CurveHeader, FanSettings, Profile};
use cs_ipc::guardian::{CAUSE_REFUSED, FanGroup, FanMode, NOT_VERIFIED, SetMode};
use cs_ipc::rpc::{RpcError, code};
use serde::Serialize;
use tokio::sync::oneshot;

use crate::{FanSetting, Guardian, Input, Ports, Reason, Report, State};

/// Requests waiting for the next step. The pipe has one connection and asks one thing at a time.
const QUEUE: usize = 4;

const PRESETS: [(FanMode, Profile); 4] = [
    (FanMode::Silent, Profile::Silent),
    (FanMode::Standard, Profile::Standard),
    (FanMode::Turbo, Profile::Turbo),
    (FanMode::Full, Profile::Full),
];

/// From the guardian's own settings, never from the pipe.
#[derive(Debug, Clone, Copy, Default)]
pub struct Groups {
    /// Which group each of headers 1 to 6 belongs to.
    pub of: [Option<FanGroup>; 6],
    /// The user's own curve of a header, for [`FanMode::Custom`].
    pub custom: [Option<Curve>; 6],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Shows {
    Probing,
    Observing,
    NotVerified,
    Files,
    NoHeaders,
    NoReading,
    Asleep,
    Stopped,
    Waiting,
    Driving,
    HandingBack,
    Backoff,
}

impl From<State> for Shows {
    fn from(state: State) -> Self {
        match state {
            State::Probing => Self::Probing,
            State::ReadOnly(Reason::Observe) => Self::Observing,
            State::ReadOnly(Reason::NotVerified(_)) => Self::NotVerified,
            State::ReadOnly(Reason::Files(_)) => Self::Files,
            State::ReadOnly(Reason::NoHeaders) => Self::NoHeaders,
            State::ReadOnly(Reason::NoReading(_)) => Self::NoReading,
            State::ReadOnly(Reason::Asleep) => Self::Asleep,
            State::ReadOnly(Reason::Stopped) => Self::Stopped,
            State::WaitingForGuard => Self::Waiting,
            State::Driving => Self::Driving,
            State::HandingBack => Self::HandingBack,
            State::Backoff(_) => Self::Backoff,
        }
    }
}

/// The answer to `fans.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    pub state: Shows,
    pub failsafe: bool,
    pub restart_needed: bool,
    pub earlier_speeds: bool,
    pub guard_keeps_failing: bool,
    /// The confirmed headers. The others are the BIOS's, and the pump is always at 100%.
    pub headers: Vec<HeaderPicture>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeaderPicture {
    pub header: u8,
    pub group: Option<FanGroup>,
    /// None: its curve can't be read, so it runs at full speed.
    pub mode: Option<FanMode>,
}

type Answer = oneshot::Sender<Result<(), RpcError>>;
type Slot = Arc<Mutex<Option<Arc<Picture>>>>;

/// The two ends, for the two threads.
pub fn link(groups: Groups) -> (FanSide, PipeSide) {
    let (ask, asks) = sync_channel(QUEUE);
    let slot = Slot::default();
    (FanSide { asks, slot: slot.clone(), groups }, PipeSide { ask, slot })
}

#[derive(Debug)]
pub struct FanSide {
    asks: Receiver<(SetMode, Answer)>,
    slot: Slot,
    groups: Groups,
}

impl FanSide {
    /// One step of the guardian, then what was asked, then the new picture. What was asked counts from the next step.
    pub fn step(&mut self, guardian: &mut Guardian, input: &Input, ports: &mut Ports) -> Report {
        let report = guardian.step(input, ports);
        // Not `while`: a pipe that keeps asking must not keep this thread here.
        for _ in 0..QUEUE {
            let Ok((ask, answer)) = self.asks.try_recv() else { break };
            // Given up on: a change after "it didn't answer" would surprise whoever asked.
            if !answer.is_closed() {
                let _ = answer.send(self.set_mode(guardian, &ask));
            }
        }
        self.show(guardian, &report);
        report
    }

    fn set_mode(&mut self, guardian: &mut Guardian, ask: &SetMode) -> Result<(), RpcError> {
        if !ask.cause.may_change_fans() {
            let why = "Only you, a scene you picked and the lock, game and night rules may change the fans.";
            return Err(RpcError::new(CAUSE_REFUSED, why));
        }
        match guardian.state() {
            State::ReadOnly(Reason::NotVerified(_)) => {
                return Err(RpcError::new(NOT_VERIFIED, "This board isn't verified, so the BIOS keeps the fans."));
            }
            State::ReadOnly(Reason::Observe) => {
                return Err(RpcError::new(code::INVALID_REQUEST, "The guardian only looks for now. It changes no fan."));
            }
            State::ReadOnly(Reason::Stopped) => {
                return Err(RpcError::new(code::INVALID_REQUEST, "The guardian is stopping."));
            }
            _ => {}
        }
        let settings = guardian.settings().fans;
        // All of the group or none of it, so every header is looked at before any is changed.
        let mut changes = Vec::new();
        for header in CurveHeader::ALL {
            let i = header.index();
            // Not confirmed stays with the BIOS, and damaged stays at full speed.
            let (true, FanSetting::Curve(now)) = (self.groups.of[i] == Some(ask.group), settings[i]) else { continue };
            let curve = match PRESETS.iter().find(|(mode, _)| *mode == ask.mode) {
                Some((_, profile)) => profile.curve(),
                None if mode_of(now.curve) == FanMode::Custom => now.curve,
                None => self.groups.custom[i]
                    .ok_or_else(|| RpcError::new(code::INVALID_PARAMS, "There is no curve of your own for these fans yet."))?,
            };
            changes.push((header, now, FanSettings { curve, ..now }));
        }
        if changes.is_empty() {
            return Err(RpcError::new(code::INVALID_PARAMS, "No confirmed fan is in that group."));
        }
        for (header, now, next) in changes {
            if mode_of(now.curve) == FanMode::Custom {
                self.groups.custom[header.index()] = Some(now.curve);
            }
            if next != now {
                // An error names a sensor the curve follows that was never read. The source is the same as before,
                // and the setting is taken either way.
                let _ = guardian.set_fan(header, FanSetting::Curve(next));
            }
        }
        Ok(())
    }

    fn show(&mut self, guardian: &Guardian, report: &Report) {
        let headers = CurveHeader::ALL.into_iter().zip(guardian.settings().fans).filter_map(|(header, fan)| {
            let mode = match fan {
                FanSetting::Bios => return None,
                FanSetting::Curve(settings) => Some(mode_of(settings.curve)),
                FanSetting::Damaged => None,
            };
            Some(HeaderPicture { header: header.number(), group: self.groups.of[header.index()], mode })
        });
        let picture = Arc::new(Picture {
            state: guardian.state().into(),
            failsafe: report.safety.is_some_and(|safety| safety.failsafe.is_some()),
            restart_needed: report.restart_needed,
            earlier_speeds: report.earlier_speeds,
            guard_keeps_failing: report.guard_keeps_failing,
            headers: headers.collect(),
        });
        // Never `lock`: if the pipe's thread has it, the next step shows a newer one anyway.
        match self.slot.try_lock() {
            Ok(mut slot) => *slot = Some(picture),
            Err(TryLockError::Poisoned(slot)) => *slot.into_inner() = Some(picture),
            Err(TryLockError::WouldBlock) => {}
        }
    }
}

fn mode_of(curve: Curve) -> FanMode {
    PRESETS.iter().find(|(_, profile)| profile.curve() == curve).map_or(FanMode::Custom, |(mode, _)| *mode)
}

#[derive(Debug, Clone)]
pub struct PipeSide {
    ask: SyncSender<(SetMode, Answer)>,
    pub(crate) slot: Slot,
}

impl PipeSide {
    /// None until the first step.
    pub(crate) fn picture(&self) -> Option<Arc<Picture>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Queues a request. The answer comes after the next step.
    pub(crate) fn set_mode(&self, ask: SetMode) -> Result<oneshot::Receiver<Result<(), RpcError>>, RpcError> {
        if self.picture().is_none() {
            return Err(RpcError::new(code::INTERNAL, "The guardian is still starting."));
        }
        let (answer, answered) = oneshot::channel();
        self.ask.try_send((ask, answer)).map_err(|error| {
            let why = match error {
                TrySendError::Full(_) => "The guardian is busy.",
                TrySendError::Disconnected(_) => "The guardian is stopping.",
            };
            RpcError::new(code::INTERNAL, why)
        })?;
        Ok(answered)
    }
}
