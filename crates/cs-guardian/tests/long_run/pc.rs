//! The pretend PC: its clocks, and one turn after another of whatever is alive.

use std::cell::Cell;
use std::collections::VecDeque;
use std::time::Duration;

use cs_fan_logic::FanSettings;
use cs_guardian::{FanSetting, Guardian, Input, Ports, Settings, State};
use cs_hw_nct67xx::{BootIdentity, HeaderRegs, UnixMillis};

use crate::hardware::{Chip, ChipPort, Disk, DiskPort, FULL, Ms, Sensors};
use crate::processes::{BOARD, ClockPort, Guards, Link, NoOldService, OwnerPort, ParentPort, PipePort, Service, Slot};
use crate::rng::Rng;

const WALL_START: i64 = 1_798_618_140_000;
/// Where the monotonic clocks start, far enough from 0 to jump back.
const CLOCK_START: i64 = 1_000_000_000_000;
/// After an event, turns come every 100 ms for this long, and then once a second.
pub const FINE_FOR: Ms = 15_000;
/// Lines of the story kept.
const STORY: usize = 40;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Steps of the guardian that ended in `Driving`.
    pub driven: u64,
    pub takeovers: u64,
    pub events: u64,
    pub sleeps: u64,
    pub reboots: u64,
    /// The longest that a fan was wrong, for each limit in `check.rs`, in their order.
    pub longest: [Ms; 4],
}

pub struct Pc {
    pub rng: Rng,
    pub now: Ms,
    boot_id: i64,
    boot_at: Ms,
    slept: Ms,
    /// How far each clock has been moved.
    pub guardian_skew: i64,
    pub awake_skew: Ms,
    pub total_skew: Ms,
    pub wall_skew: i64,
    pub no_boot_id: Ms,
    pub chip: Chip,
    pub disk: Disk,
    pub sensors: Sensors,
    pub slot: Slot,
    pub guards: Guards,
    /// The guardian's `fans.json`.
    settings: Settings,
    services: u64,
    resume_at: Option<Ms>,
    pub fine_until: Ms,
    /// Since when each header has been where it mustn't be.
    pub since: [Option<Ms>; 7],
    pub deaf_guard: bool,
    pub stats: Stats,
    story: VecDeque<String>,
}

/// Curves and fixed speeds as the seed has them. The pump is a curve or full speed.
fn bios(rng: &mut Rng) -> [HeaderRegs; 7] {
    let curve = HeaderRegs { mode: 4 << 4, duty: 120 };
    let mut regs = std::array::from_fn(|_| match rng.below(6) {
        0 => HeaderRegs { mode: 0, duty: 110 },
        1 => HeaderRegs { mode: 0x04, duty: 90 },
        _ => curve,
    });
    regs[6] = if rng.chance(60) { FULL } else { curve };
    regs
}

impl Pc {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let chip = Chip::new(bios(&mut rng));
        let mut settings = Settings::default();
        for (header, fan) in settings.fans.iter_mut().enumerate() {
            if header == 1 || rng.chance(50) {
                *fan = FanSetting::Curve(FanSettings::default());
            }
        }
        Self {
            rng,
            now: 0,
            boot_id: 412,
            boot_at: 0,
            slept: 0,
            guardian_skew: 0,
            awake_skew: 0,
            total_skew: 0,
            wall_skew: 0,
            no_boot_id: 0,
            chip,
            disk: Disk::default(),
            sensors: Sensors::default(),
            slot: Slot { service: None, due: 0, extra: 0 },
            guards: Guards::default(),
            settings,
            services: 0,
            resume_at: None,
            fine_until: 0,
            since: [None; 7],
            deaf_guard: false,
            stats: Stats::default(),
            story: VecDeque::new(),
        }
    }

    pub fn note(&mut self, what: impl std::fmt::Display) {
        if self.story.len() == STORY {
            self.story.pop_front();
        }
        self.story.push_back(format!("{:>9}.{}s  {what}", self.now / 1000, self.now % 1000 / 100));
    }

    pub fn story(&self) -> String {
        self.story.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    fn wall(&self) -> UnixMillis {
        UnixMillis(WALL_START + self.now as i64 + self.wall_skew)
    }

    /// Windows works the boot time out from the clock, so it moves with it.
    fn boot(&self) -> BootIdentity {
        BootIdentity {
            id: (self.no_boot_id <= self.now).then_some(self.boot_id),
            started_at: UnixMillis(WALL_START + self.boot_at as i64 + self.wall_skew),
        }
    }

    fn guardian_clock(&self) -> Duration {
        Duration::from_millis((CLOCK_START + self.now as i64 + self.guardian_skew) as u64)
    }

    fn clocks(&self) -> ClockPort {
        let ms = |value: i64| Duration::from_millis(value as u64);
        ClockPort {
            awake: ms(CLOCK_START + (self.now - self.slept + self.awake_skew) as i64),
            total: ms(CLOCK_START + (self.now + self.total_skew) as i64),
            wall: UnixMillis(WALL_START + self.now as i64 + self.wall_skew),
        }
    }

    fn pass(&mut self, ms: Ms) {
        self.now += ms;
        (self.chip.now, self.disk.now, self.guards.now) = (self.now, self.now, self.now);
    }

    /// The next moment: whatever is due runs.
    pub fn turn(&mut self) {
        self.pass(if self.now < self.fine_until { 100 } else { 1_000 });
        if self.resume_at.is_some_and(|at| at <= self.now) {
            self.resume_at = None;
            self.with_guardian(|guardian, _| guardian.resume());
        }
        if self.slot.service.as_ref().is_some_and(|s| s.dying.is_some_and(|at| at <= self.now)) {
            self.slot.kill(self.now);
        }
        if self.slot.service.is_none() && self.slot.due <= self.now {
            self.start_service();
        }
        if self.slot.service.as_ref().is_some_and(|s| s.next_step <= self.now) {
            self.step_guardian();
        }
        self.step_guards();
    }

    fn start_service(&mut self) {
        self.services += 1;
        self.slot.service = Some(Service {
            id: self.services,
            guardian: Guardian::new(self.settings, false),
            child: None,
            generation: 0,
            next_step: self.now,
            last_step: 0,
            saw_good: false,
            frozen: 0,
            dying: None,
            stopping: None,
            fuse: Cell::new(u32::MAX),
            shown: None,
        });
        self.note("the service starts");
    }

    /// Calls into the guardian with its ports, if its process can run. True: the process is still there afterwards.
    pub fn with_guardian(&mut self, what: impl FnOnce(&mut Guardian, &mut Ports)) -> bool {
        let now = self.now;
        if self.slot.service.as_ref().is_none_or(|s| s.frozen > now || s.dying.is_some()) {
            return false;
        }
        let Some(mut service) = self.slot.service.take() else { return false };
        self.chip.flush();
        let boot = self.boot();
        let mut clock = self.clocks();
        {
            let mut chip = ChipPort { chip: &mut self.chip, fuse: &service.fuse, deaf: false };
            let mut store = DiskPort { disk: &mut self.disk, fuse: &service.fuse };
            let mut link = Link {
                guards: &mut self.guards,
                child: &mut service.child,
                generation: &mut service.generation,
                parent: service.id,
                boot,
                fuse: &service.fuse,
            };
            let mut ports = Ports { chip: &mut chip, store: &mut store, guard: &mut link, clock: &mut clock };
            what(&mut service.guardian, &mut ports);
        }
        self.settings = *service.guardian.settings();
        let state = service.guardian.state();
        if service.shown != Some(state) {
            service.shown = Some(state);
            self.note(format_args!("guardian: {state:?}"));
        }
        let died = service.fuse.get() == 0;
        self.slot.service = Some(service);
        if died {
            self.kill_service("the guardian dies in the middle of a call");
        }
        !died
    }

    pub fn kill_service(&mut self, why: &str) {
        if self.slot.service.is_some() {
            self.note(why);
            self.slot.kill(self.now);
            self.since = [None; 7];
        }
    }

    fn step_guardian(&mut self) {
        let now = self.now;
        let at = self.guardian_clock();
        let (wall, boot) = (self.wall(), self.boot());
        let Some(service) = self.slot.service.as_ref() else { return };
        if service.frozen > now || service.dying.is_some() {
            return;
        }
        let news = self.guards.news(service.child, service.generation);
        let round = self.sensors.read(now, at, &self.chip.regs);
        let stopping = service.stopping;
        if let Some(service) = self.slot.service.as_mut() {
            (service.next_step, service.last_step, service.saw_good) = (now + 1_000, now, round.good);
        }
        let input = Input { now: at, wall, boot, board: BOARD, readings: &round.readings, gpu: &round.gpu, guard: news };
        let (mut stopped, mut driving) = (false, false);
        let alive = self.with_guardian(|guardian, ports| {
            stopped = stopping.is_some() && guardian.stop(ports);
            if !stopped {
                driving = guardian.step(&input, ports).state == State::Driving;
            }
        });
        self.stats.driven += u64::from(driving);
        if alive && (stopped || stopping.is_some_and(|deadline| deadline <= now)) {
            self.kill_service(if stopped { "the service has stopped" } else { "the service gives up stopping" });
        }
    }

    fn step_guards(&mut self) {
        let now = self.now;
        for mut guard in std::mem::take(&mut self.guards.list) {
            if guard.runs_from > now || guard.frozen > now {
                self.guards.list.push(guard);
                continue;
            }
            self.chip.flush();
            let parent_gone = self.slot.service.as_ref().is_none_or(|s| s.id != guard.parent);
            let arrival = self.guards.arrival();
            let mut clock = self.clocks();
            let mut chip = ChipPort { chip: &mut self.chip, fuse: &guard.fuse, deaf: self.deaf_guard };
            let mut store = DiskPort { disk: &mut self.disk, fuse: &guard.fuse };
            let mut owner = OwnerPort {
                mutex: &mut self.guards.mutex,
                abandoned: &mut self.guards.abandoned,
                id: guard.id,
                fuse: &guard.fuse,
            };
            let mut pipe =
                PipePort { orders: &mut guard.orders, replies: &mut guard.replies, parent_gone, now, arrival, fuse: &guard.fuse };
            let mut parent = ParentPort {
                slot: &mut self.slot,
                parent: guard.parent,
                now,
                unkillable: self.guards.unkillable > now,
                fuse: &guard.fuse,
            };
            let report = guard.watchdog.step(&mut cs_fanguard::Ports {
                chip: &mut chip,
                store: &mut store,
                owner: &mut owner,
                old_service: &mut NoOldService,
                pipe: &mut pipe,
                guardian: &mut parent,
                clock: &mut clock,
            });
            if let Some(cause) = report.cause
                && !guard.counted
            {
                guard.counted = true;
                self.stats.takeovers += 1;
                self.note(format_args!("FanGuard {} takes over: {cause:?}", guard.id));
            }
            let died = guard.fuse.get() == 0;
            if died || report.state == cs_fanguard::State::Done {
                self.note(format_args!("FanGuard {} {}", guard.id, if died { "dies in the middle of a step" } else { "exits" }));
                if self.guards.mutex == Some(guard.id) {
                    (self.guards.mutex, self.guards.abandoned) = (None, died);
                }
                if died {
                    self.since = [None; 7];
                }
            } else {
                self.guards.list.push(guard);
            }
        }
    }

    pub fn sleep(&mut self, ms: Ms) {
        self.stats.sleeps += 1;
        let told = self.rng.chance(90);
        if told {
            self.with_guardian(|guardian, ports| guardian.suspend(ports));
        }
        for _ in 0..self.rng.below(4) {
            self.pass(100);
            self.step_guards();
        }
        self.slept += ms;
        self.pass(ms);
        // Some boards set the chip up again on wake, some leave it.
        if self.rng.chance(50) {
            self.chip.reset();
        }
        if told && !self.rng.chance(3) {
            self.resume_at = Some(self.now + self.rng.below(3_000));
        }
        let next = self.now + self.rng.below(1_000);
        if let Some(service) = self.slot.service.as_mut() {
            service.next_step = next;
        }
        self.since = [None; 7];
    }

    pub fn reboot(&mut self) {
        self.stats.reboots += 1;
        // Half the time Windows shuts down in order, half the time the power just goes.
        if self.rng.chance(50) {
            self.ask_to_stop();
            for _ in 0..30 {
                self.turn();
            }
        }
        self.slot.service = None;
        self.slot.due = self.now + self.rng.between(5_000, 40_000);
        self.guards.list.clear();
        (self.guards.mutex, self.guards.abandoned) = (None, false);
        self.chip.reset();
        self.chip.faults = Default::default();
        // What waits for this boot's mark mustn't carry over to a boot that has none yet (events.rs).
        let disk = &mut self.disk;
        (disk.marked, disk.folder_open, disk.foreign_owner) = (false, 0, 0);
        (disk.baseline_unreadable, disk.mark_unreadable, self.no_boot_id) = (0, 0, 0);
        self.boot_id += 1;
        self.boot_at = self.now;
        self.resume_at = None;
        self.since = [None; 7];
    }

    pub fn ask_to_stop(&mut self) {
        let deadline = self.now + 20_000;
        if let Some(service) = self.slot.service.as_mut() {
            service.stopping.get_or_insert(deadline);
        }
    }
}
