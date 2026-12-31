//! The promise, checked after every turn: each fan is at the BIOS's value, at 100%, or driven by a guardian that is alive
//! with a fresh reading, and the pump is at 100% or on the BIOS's curve. Nothing may stay otherwise longer than allowed.
//!
//! The time doesn't run while the chip can't take or show a write, nor while nothing that could act is running: both
//! programs dead or hung, which fans.md says nothing covers until Windows starts the service again. A hung FanGuard that
//! still holds the mutex, with a guardian that isn't driving, counts as the same.

use cs_guardian::{FanSetting, State};
use cs_hw_nct67xx::is_manual;

use crate::hardware::{FULL, Ms, PUMP};
use crate::pc::Pc;

/// A guardian that drives or hands back, or a FanGuard whose job it is: fans.md, 5 s at the worst.
const SOON: Ms = 5_000;
/// A guardian that starts over, from when the chip takes writes again: 5 s of waiting while a fan is left wrong, and
/// maybe 5 s more to find that a FanGuard hangs and another 5 s before the next.
const LATER: Ms = 15_000;
/// A step of the guardian is this old at most while it runs.
const FRESH: Ms = 1_500;

impl Pc {
    /// Is this header at the BIOS's value or at 100%?
    fn at_rest(&self, header: usize) -> bool {
        let (got, bios) = (self.chip.regs[header], self.chip.bios[header]);
        got == FULL || (got.mode == bios.mode && (!is_manual(bios.mode) || got.duty == bios.duty))
    }

    pub fn check(&mut self) -> Result<(), String> {
        let now = self.now;
        let service = self.slot.service.as_ref().filter(|s| s.frozen <= now && s.dying.is_none());
        let holder = self.guards.list.iter().find(|g| Some(g.id) == self.guards.mutex);
        let rescuer = holder.filter(|g| g.runs_from <= now && g.frozen <= now);
        let state = service.map(|s| s.guardian.state());
        let soon = matches!(state, Some(State::Driving | State::HandingBack))
            || rescuer.is_some_and(|g| service.is_none() || g.watchdog.state() == cs_fanguard::State::HandingBack);
        // A FanGuard that takes 8 s to start is one that hangs after 5: while they all do, none comes up.
        let none_comes = now < self.guards.start_broken.max(self.guards.slow_start);
        let stuck = !soon && ((holder.is_some() && rescuer.is_none()) || none_comes);
        if !self.chip.healthy() || (service.is_none() && rescuer.is_none()) || stuck {
            self.since = [None; 7];
            return Ok(());
        }
        // Late lines get no allowance: each says when it was sent.
        let allowed = if soon { SOON } else { LATER };
        let driving = state == Some(State::Driving);
        let wrong: [bool; 7] = std::array::from_fn(|header| {
            // What the chip changed by itself is nobody's to answer for, but a guardian that drives watches the pump.
            let not_ours = self.chip.foreign[header] && !(header == PUMP && driving);
            let tended = header != PUMP
                && driving
                && service.is_some_and(|s| {
                    now - s.last_step <= FRESH && s.saw_good && s.guardian.settings().fans[header] != FanSetting::Bios
                });
            !(self.at_rest(header) || not_ours || tended)
        });
        for (header, (since, wrong)) in self.since.iter_mut().zip(wrong).enumerate() {
            if !wrong {
                *since = None;
            } else if now - *since.get_or_insert(now) > allowed {
                return Err(format!(
                    "header {} has been wrong for more than {allowed} ms: {:?}, the BIOS has {:?}; guardian {state:?}, \
                     FanGuard {:?}",
                    header + 1,
                    self.chip.regs[header],
                    self.chip.bios[header],
                    rescuer.map(|g| g.watchdog.state()),
                ));
            }
        }
        Ok(())
    }

    /// With the service stopped for good, nothing of ours may be left.
    pub fn all_back(&self) -> Result<(), String> {
        match (0..7).find(|&header| !self.at_rest(header) && !self.chip.foreign[header]) {
            None => Ok(()),
            Some(header) => Err(format!("after the stop header {} is left at {:?}", header + 1, self.chip.regs[header])),
        }
    }
}
