//! What goes wrong, and what the user does, drawn from the seed.
//!
//! Some things are held back, because docs/rust/fans.md makes no promise about them:
//! - Both files are never deleted ("the cure is a restart"). One is deleted only once this boot's mark was saved, so the
//!   other one is from this boot too.
//! - The chip changes by itself only after the mark, so its own change is never saved as the BIOS value.
//! - A missing boot counter, an unreadable file, an open folder and a foreign owner also wait for the mark. Before it
//!   they lead to writes of 100% with nothing saved, and lost writes on top of that are not tried here.

use cs_fan_logic::{CurveHeader, FanSettings};
use cs_guardian::{FanSetting, StopSpeed};
use cs_hw_nct67xx::{HeaderRegs, is_manual};

use crate::hardware::Ms;
use crate::pc::{FINE_FOR, Pc};

#[derive(Debug, Clone, Copy)]
enum Event {
    LostWrites,
    AllOnes,
    BusyBus,
    LateWrites,
    Unreadable,
    ChipGone,
    ChipChangesItself,
    DutyDrifts,
    Sleep,
    ClockJumps,
    GuardianDies,
    GuardianHangs,
    ServiceStops,
    GuardDies,
    GuardHangs,
    BothDie,
    LateStart,
    Unkillable,
    LateLines,
    GuardWontStart,
    DiskFull,
    DamagedFile,
    DeletedFile,
    UnreadableFile,
    FolderWrong,
    NoBootId,
    CpuFails,
    CpuLeftOut,
    Hot,
    SensorsSilent,
    SensorsStandStill,
    GpuGone,
    BoardSensorGone,
    PcRestarts,
    UserSetsAFan,
    UserTestsAFan,
    UserStopsTheTest,
    UserSetsAStopSpeed,
}

/// Each event and how often it comes, next to the others.
const EVENTS: &[(Event, u64)] = &[
    (Event::LostWrites, 6),
    (Event::AllOnes, 4),
    (Event::BusyBus, 6),
    (Event::LateWrites, 4),
    (Event::Unreadable, 3),
    (Event::ChipGone, 2),
    (Event::ChipChangesItself, 6),
    (Event::DutyDrifts, 3),
    (Event::Sleep, 3),
    (Event::ClockJumps, 5),
    (Event::GuardianDies, 6),
    (Event::GuardianHangs, 6),
    (Event::ServiceStops, 2),
    (Event::GuardDies, 6),
    (Event::GuardHangs, 5),
    (Event::BothDie, 3),
    (Event::LateStart, 3),
    (Event::Unkillable, 2),
    (Event::LateLines, 3),
    (Event::GuardWontStart, 2),
    (Event::DiskFull, 3),
    (Event::DamagedFile, 3),
    (Event::DeletedFile, 2),
    (Event::UnreadableFile, 2),
    (Event::FolderWrong, 2),
    (Event::NoBootId, 2),
    (Event::CpuFails, 3),
    (Event::CpuLeftOut, 1),
    (Event::Hot, 3),
    (Event::SensorsSilent, 2),
    (Event::SensorsStandStill, 2),
    (Event::GpuGone, 2),
    (Event::BoardSensorGone, 1),
    (Event::PcRestarts, 1),
    (Event::UserSetsAFan, 4),
    (Event::UserTestsAFan, 3),
    (Event::UserStopsTheTest, 1),
    (Event::UserSetsAStopSpeed, 2),
];

impl Pc {
    /// How long until the next event: most come close together, so that they pile up.
    pub fn gap(&mut self) -> Ms {
        if self.rng.chance(70) { self.rng.between(100, 5_000) } else { self.rng.between(30_000, 600_000) }
    }

    /// How long a fault lasts.
    fn spell(&mut self) -> Ms {
        match self.rng.below(100) {
            0..60 => self.rng.between(200, 5_000),
            60..95 => self.rng.between(5_000, 60_000),
            _ => self.rng.between(60_000, 600_000),
        }
    }

    pub fn event(&mut self) {
        let mut pick = self.rng.below(EVENTS.iter().map(|(_, weight)| weight).sum());
        let Some(&(event, _)) = EVENTS.iter().find(|(_, weight)| {
            let here = pick < *weight;
            pick = pick.saturating_sub(*weight);
            here
        }) else {
            return;
        };
        self.stats.events += 1;
        self.fine_until = self.now + FINE_FOR;
        let spell = self.spell();
        let until = self.now + spell;
        self.note(format_args!("{event:?} ({spell} ms where it lasts)"));
        self.apply(event, until);
    }

    fn apply(&mut self, event: Event, until: Ms) {
        match event {
            Event::LostWrites => {
                let f = &mut self.chip.faults;
                f.lose = until;
                f.lose_headers = self.rng.below(128);
                let part = self.rng.below(3);
                (f.lose_mode, f.lose_duty) = (part != 1, part != 0);
            }
            Event::AllOnes => self.chip.faults.ones = until,
            Event::BusyBus => self.chip.faults.busy = until,
            Event::LateWrites => self.chip.faults.late = until,
            Event::Unreadable => self.chip.faults.unreadable = until,
            Event::ChipGone => self.chip.faults.gone = until,
            Event::ChipChangesItself if self.disk.marked => {
                let header = self.rng.below(7) as usize;
                let mode = if self.rng.chance(70) { 0 } else { 4 << 4 };
                let duty = self.rng.below(256) as u8;
                self.chip.change(header, HeaderRegs { mode, duty });
            }
            Event::DutyDrifts => {
                for regs in self.chip.regs.iter_mut().filter(|regs| !is_manual(regs.mode)) {
                    regs.duty = self.rng.below(256) as u8;
                }
            }
            Event::Sleep => {
                // Now and then a night. More of them and the run would mostly sleep.
                let ms = if self.rng.chance(5) { 28_800_000 } else { self.rng.between(10_000, 600_000) };
                self.sleep(ms);
            }
            Event::ClockJumps => self.jump(),
            Event::GuardianDies => {
                // Now, or after some more calls, which lands anywhere from the probe to the beat.
                let fuse = self.rng.below(30) as u32;
                match self.slot.service.as_ref() {
                    Some(service) if self.rng.chance(50) => service.fuse.set(fuse),
                    _ => self.kill_service("the guardian is killed"),
                }
            }
            Event::GuardianHangs => {
                if let Some(service) = self.slot.service.as_mut() {
                    service.frozen = until;
                    self.since = [None; 7];
                }
            }
            Event::ServiceStops => self.ask_to_stop(),
            Event::GuardDies => self.hurt_a_guard(None),
            Event::GuardHangs => self.hurt_a_guard(Some(until)),
            Event::BothDie => {
                self.kill_service("the guardian is killed");
                while let Some(id) = self.guards.list.first().map(|guard| guard.id) {
                    self.guards.kill(id);
                }
            }
            Event::LateStart => {
                self.slot.extra = self.rng.below(60_000);
                self.guards.slow_start = until;
            }
            Event::Unkillable => self.guards.unkillable = until,
            Event::LateLines => (self.guards.lag_until, self.guards.lag) = (until, self.rng.between(200, 4_000)),
            Event::GuardWontStart => {
                self.guards.start_broken = until;
                self.since = [None; 7];
            }
            Event::DiskFull => self.disk.full = until,
            Event::DamagedFile => self.damage(),
            Event::DeletedFile if self.disk.marked => {
                if self.rng.chance(50) && self.disk.mark.is_some() {
                    self.disk.baseline = None;
                } else if self.disk.baseline.is_some() {
                    self.disk.mark = None;
                }
            }
            Event::UnreadableFile if self.disk.marked => {
                if self.rng.chance(50) {
                    self.disk.baseline_unreadable = until;
                } else {
                    self.disk.mark_unreadable = until;
                }
            }
            Event::FolderWrong if self.disk.marked => {
                if self.rng.chance(50) {
                    self.disk.folder_open = until;
                } else {
                    self.disk.foreign_owner = until;
                }
            }
            Event::NoBootId if self.disk.marked => self.no_boot_id = until,
            Event::CpuFails => self.sensors.cpu_fails = until,
            Event::CpuLeftOut => self.sensors.cpu_left_out = until,
            Event::Hot => self.sensors.hot = until,
            Event::SensorsSilent => self.sensors.silent = until,
            Event::SensorsStandStill => self.sensors.stale = until,
            Event::GpuGone => self.sensors.gpu_gone = until,
            Event::BoardSensorGone => self.sensors.board_gone = until,
            Event::PcRestarts => self.reboot(),
            Event::UserSetsAFan => {
                let header = self.header();
                let setting = match self.rng.below(8) {
                    0 | 1 => FanSetting::Bios,
                    2 => FanSetting::Damaged,
                    _ => FanSetting::Curve(FanSettings::default()),
                };
                // Refused only for a sensor never read, and the setting is kept either way.
                self.with_guardian(|guardian, _| _ = guardian.set_fan(header, setting));
            }
            Event::UserTestsAFan => {
                let header = self.header();
                // Refused unless that header is driven.
                self.with_guardian(|guardian, _| _ = guardian.start_test(header));
            }
            Event::UserStopsTheTest => {
                self.with_guardian(|guardian, _| guardian.stop_test());
            }
            Event::UserSetsAStopSpeed => {
                let header = self.header();
                let stop = match self.rng.below(4) {
                    0 => StopSpeed::NotMeasured,
                    1 => StopSpeed::Unreadable,
                    _ => StopSpeed::At(self.rng.between(15, 60) as f64),
                };
                self.with_guardian(|guardian, _| _ = guardian.set_stop_speed(header, stop));
            }
            // Held back until the mark is saved.
            Event::ChipChangesItself | Event::DeletedFile | Event::UnreadableFile | Event::FolderWrong | Event::NoBootId => {}
        }
    }

    fn header(&mut self) -> CurveHeader {
        CurveHeader::ALL[self.rng.below(6) as usize]
    }

    /// Kills a FanGuard, or hangs it until then. Also one whose guardian is gone.
    fn hurt_a_guard(&mut self, hang_until: Option<Ms>) {
        if self.guards.list.is_empty() {
            return;
        }
        let at = self.rng.below(self.guards.list.len() as u64) as usize;
        let id = self.guards.list[at].id;
        if let Some(until) = hang_until {
            self.guards.list[at].frozen = until;
        } else if self.rng.chance(50) {
            self.guards.list[at].fuse.set(self.rng.below(40) as u32);
            return;
        } else {
            self.guards.kill(id);
        }
        self.since = [None; 7];
    }

    fn jump(&mut self) {
        let by = self.rng.between(6_000, 3_600_000);
        match self.rng.below(5) {
            0 => self.wall_skew += by as i64 * 24,
            1 => self.wall_skew -= by as i64 * 24,
            2 => self.guardian_skew += by as i64,
            3 => self.guardian_skew -= by as i64,
            // To FanGuard this looks like a sleep the guardian never saw.
            _ if self.rng.chance(50) => self.total_skew += by,
            _ => {
                self.awake_skew += by;
                self.total_skew += by;
            }
        }
    }

    fn damage(&mut self) {
        let kind = self.rng.below(4);
        let file = if self.rng.chance(50) { &mut self.disk.baseline } else { &mut self.disk.mark };
        let bytes = match (kind, file.take()) {
            (0, _) => Vec::new(),
            (1, _) => vec![b' '; 5_000],
            (2, Some(mut old)) => {
                old.truncate(old.len() / 2);
                old
            }
            _ => b"{ broken".to_vec(),
        };
        *file = Some(bytes);
    }
}
