//! A pretend PC: a fan chip that can misbehave, the two files in memory and a FanGuard that only takes notes.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use cs_fan_logic::{CurveHeader, FanSettings};
use cs_hw_nct67xx::{BootIdentity, ChipId, Folder, HeaderRegs, Owner, UnixMillis, VerifiedBoard};
use cs_hw_sensors::{Header, Reading, Sensor, Unknown, Value};

use crate::{
    Chip, ChipError, Clock, FanSetting, GpuKind, GpuTemp, GuardLink, GuardNews, Guardian, Handback, Input, Looked, Ports, Report,
    SaveFailed, Settings, State, Store, Stored,
};

pub const BOARD: &str = "ROG STRIX B850-F GAMING WIFI";
const START: i64 = 1_798_618_140_000;

pub const FULL: HeaderRegs = HeaderRegs { mode: 0, duty: 255 };

/// BIOS curves on the first six headers, the pump manual at 100%.
pub fn bios() -> [HeaderRegs; 7] {
    let mut regs = [HeaderRegs { mode: 4 << 4, duty: 120 }; 7];
    regs[6] = FULL;
    regs
}

/// Every header as `expected`, or at 100%. In an automatic mode the duty is the chip's own.
pub fn safe(regs: &[HeaderRegs; 7], expected: &[HeaderRegs; 7]) -> bool {
    regs.iter()
        .zip(expected)
        .all(|(got, want)| *got == FULL || (got.mode == want.mode && (want.mode != 0 || got.duty == want.duty)))
}

/// What happened, in order.
pub type Log = Rc<RefCell<Vec<String>>>;

fn note(log: &Log, what: impl Into<String>) {
    log.borrow_mut().push(what.into());
}

#[derive(Debug, Clone, Copy)]
struct Write {
    header: usize,
    mode: u8,
    duty: u8,
}

pub struct PretendChip {
    pub regs: [HeaderRegs; 7],
    /// What the pump may be handed besides 100%.
    pub bios_pump: HeaderRegs,
    pub id: ChipId,
    /// The next so many writes are lost, then all is well.
    pub lose_next: u32,
    /// Bit 0 is header 1. Writes to these registers are lost until healed.
    pub lose_mode: u8,
    pub lose_duty: u8,
    /// Every read answers 0xFF.
    pub all_ones: bool,
    pub unreadable: bool,
    pub busy: bool,
    /// A write lands only at the next access, so the read after it sees the old value.
    pub late: bool,
    pub gone: bool,
    /// Header 1's mode is different at every read.
    pub flicker: bool,
    /// How often it was asked for anything.
    pub calls: u32,
    pending: Vec<Write>,
    log: Log,
}

impl PretendChip {
    fn new(log: Log) -> Self {
        Self {
            regs: bios(),
            bios_pump: FULL,
            id: ChipId(0xD806),
            lose_next: 0,
            lose_mode: 0,
            lose_duty: 0,
            all_ones: false,
            unreadable: false,
            busy: false,
            late: false,
            gone: false,
            flicker: false,
            calls: 0,
            pending: Vec::new(),
            log,
        }
    }

    pub fn flush(&mut self) {
        for write in std::mem::take(&mut self.pending) {
            self.apply(write);
        }
    }

    pub fn heal(&mut self) {
        self.flush();
        (self.lose_next, self.lose_mode, self.lose_duty) = (0, 0, 0);
        (self.all_ones, self.unreadable, self.busy, self.late, self.gone) = (false, false, false, false, false);
    }

    fn apply(&mut self, write: Write) {
        if self.lose_next > 0 {
            self.lose_next -= 1;
            return;
        }
        let bit = 1 << write.header;
        if self.lose_mode & bit == 0 {
            self.regs[write.header].mode = write.mode;
        }
        if self.lose_duty & bit == 0 {
            self.regs[write.header].duty = write.duty;
        }
    }

    fn put(&mut self, header: usize, mode: u8, duty: u8) -> Result<(), ChipError> {
        self.calls += 1;
        if self.busy {
            return Err(ChipError::Busy);
        }
        // The one promise no fault may break.
        if header == 6 {
            let asked = HeaderRegs { mode, duty };
            assert!(asked == FULL || (asked == self.bios_pump && mode & 0x70 != 0), "the pump was given {asked:?}");
        }
        note(&self.log, format!("write {}", header + 1));
        self.flush();
        let write = Write { header, mode, duty };
        if self.late {
            self.pending.push(write);
        } else {
            self.apply(write);
        }
        Ok(())
    }
}

impl Chip for PretendChip {
    fn identify(&mut self) -> Result<(ChipId, u16), ChipError> {
        self.calls += 1;
        if self.gone { Err(ChipError::Failed) } else { Ok((self.id, 0x290)) }
    }

    fn registers(&mut self) -> Result<[HeaderRegs; 7], ChipError> {
        self.calls += 1;
        if self.busy {
            return Err(ChipError::Busy);
        }
        if self.flicker {
            self.regs[0].mode ^= 0x10;
        }
        let seen = if self.all_ones { [HeaderRegs { mode: 255, duty: 255 }; 7] } else { self.regs };
        self.flush();
        if self.unreadable { Err(ChipError::Failed) } else { Ok(seen) }
    }

    fn drive(&mut self, _board: VerifiedBoard, header: CurveHeader, duty: u8) -> Result<(), ChipError> {
        self.put(header.index(), 0, duty)
    }

    fn pump_full(&mut self, _board: VerifiedBoard) -> Result<(), ChipError> {
        self.put(6, 0, 255)
    }

    fn restore(&mut self, header: Header, to: &Handback) -> Result<(), ChipError> {
        let regs = to.regs(header);
        self.put(usize::from(header.number() - 1), regs.mode, regs.duty)
    }
}

pub struct PretendStore {
    pub folder: Folder,
    pub baseline: Stored,
    pub owner: Owner,
    pub mark: Stored,
    pub baseline_fails: bool,
    pub mark_fails: bool,
    log: Log,
}

impl Store for PretendStore {
    fn look(&mut self) -> Looked {
        Looked { folder: self.folder, baseline: self.baseline.clone(), baseline_owner: self.owner, mark: self.mark.clone() }
    }

    fn save_baseline(&mut self, bytes: &[u8]) -> Result<(), SaveFailed> {
        if self.baseline_fails {
            return Err(SaveFailed);
        }
        note(&self.log, "save baseline");
        self.baseline = Stored::Bytes(bytes.to_vec());
        Ok(())
    }

    fn save_mark(&mut self, bytes: &[u8]) -> Result<(), SaveFailed> {
        if self.mark_fails {
            return Err(SaveFailed);
        }
        note(&self.log, "save mark");
        self.mark = Stored::Bytes(bytes.to_vec());
        Ok(())
    }
}

pub struct PretendGuard {
    pub generation: u32,
    pub alive: bool,
    /// It says `ready` as soon as it runs.
    pub gets_ready: bool,
    /// Until then it says `waiting`, once a step.
    pub says_waiting: bool,
    /// It answers `armed`.
    pub answers_armed: bool,
    pub answers: bool,
    pub last_beat: Option<u64>,
    /// The times on the last `armed` and beat.
    pub armed_at: Option<Duration>,
    pub beat_at: Option<Duration>,
    pub refuses_armed: bool,
    pub refuses_start: bool,
    waiting: u32,
    armed: u32,
    log: Log,
}

impl PretendGuard {
    fn news(&mut self) -> GuardNews {
        if self.alive && !self.gets_ready && self.says_waiting {
            self.waiting += 1;
        }
        GuardNews {
            generation: self.generation,
            alive: self.alive,
            waiting: self.waiting,
            ready: self.alive && self.gets_ready,
            armed: self.armed,
            answered: self.last_beat.filter(|_| self.answers),
        }
    }
}

impl GuardLink for PretendGuard {
    fn start(&mut self, generation: u32) -> bool {
        if self.refuses_start {
            return false;
        }
        note(&self.log, "start");
        (self.generation, self.alive, self.last_beat) = (generation, true, None);
        (self.waiting, self.armed) = (0, 0);
        true
    }

    fn armed(&mut self, at: Duration) -> bool {
        note(&self.log, "armed");
        self.armed_at = Some(at);
        if self.answers_armed && !self.refuses_armed {
            self.armed += 1;
        }
        !self.refuses_armed
    }

    fn beat(&mut self, number: u64, at: Duration) {
        note(&self.log, "beat");
        (self.last_beat, self.beat_at) = (Some(number), Some(at));
    }

    fn released(&mut self) {
        note(&self.log, "released");
    }

    fn stop(&mut self) {
        note(&self.log, "stop");
        self.alive = false;
    }

    fn end(&mut self) {
        note(&self.log, "end");
        self.alive = false;
    }
}

/// The guardian's clock for its lines. Each look is noted, to see when the times are taken.
struct PretendClock {
    now: Duration,
    log: Log,
}

impl Clock for PretendClock {
    fn awake(&mut self) -> Duration {
        note(&self.log, "time");
        self.now
    }
}

pub struct World {
    pub guardian: Guardian,
    pub chip: PretendChip,
    pub store: PretendStore,
    pub guard: PretendGuard,
    pub log: Log,
    pub now: Duration,
    pub boot: BootIdentity,
    pub board: String,
    /// None: the read fails.
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    /// The readers gave nothing at all.
    pub silent: bool,
    /// The readers hang: what they gave is old.
    pub stale: bool,
    /// The processor's sensors aren't in the list.
    pub cpu_left_out: bool,
    pub board_sensor: bool,
    /// The last report's `earlier_speeds`.
    pub earlier_speeds: bool,
    pub pump_rpm: f64,
    /// A fan in manual mode stands still below this duty byte.
    pub stands_below: u8,
}

/// Headers 2 and 3, on the standard curve.
pub fn two_fans() -> Settings {
    let mut settings = Settings::default();
    settings.fans[1] = FanSetting::Curve(FanSettings::default());
    settings.fans[2] = FanSetting::Curve(FanSettings::default());
    settings
}

impl World {
    pub fn new(settings: Settings) -> Self {
        let log = Log::default();
        Self {
            guardian: Guardian::new(settings, false),
            chip: PretendChip::new(log.clone()),
            store: PretendStore {
                folder: Folder::Locked,
                baseline: Stored::Missing,
                owner: Owner::SystemOrAdmins,
                mark: Stored::Missing,
                baseline_fails: false,
                mark_fails: false,
                log: log.clone(),
            },
            guard: PretendGuard {
                generation: 0,
                alive: false,
                gets_ready: true,
                says_waiting: true,
                answers_armed: true,
                answers: true,
                last_beat: None,
                armed_at: None,
                beat_at: None,
                refuses_armed: false,
                refuses_start: false,
                waiting: 0,
                armed: 0,
                log: log.clone(),
            },
            log,
            now: Duration::from_secs(100),
            boot: BootIdentity { id: Some(412), started_at: UnixMillis(START) },
            board: BOARD.to_string(),
            cpu: Some(45.0),
            gpu: Some(40.0),
            silent: false,
            stale: false,
            cpu_left_out: false,
            board_sensor: true,
            earlier_speeds: false,
            pump_rpm: 2800.0,
            stands_below: 0,
        }
    }

    /// Driving two fans, long enough to have come down to the curve.
    pub fn driving() -> Self {
        let mut world = Self::new(two_fans());
        world.run(30);
        assert_eq!(world.guardian.state(), State::Driving);
        world
    }

    fn readings(&self) -> Vec<Reading> {
        if self.silent {
            return Vec::new();
        }
        let at = self.now - Duration::from_secs(if self.stale { 10 } else { 0 });
        let reading = |sensor, value| Reading { sensor, value, at };
        let cpu = self.cpu.map(Value::Celsius).ok_or(Unknown::ReadFailed);
        let mut readings = Vec::new();
        if !self.cpu_left_out {
            readings.extend([reading(Sensor::CpuTctl, cpu), reading(Sensor::CpuCcd1, cpu)]);
        }
        if self.board_sensor {
            readings.push(reading(Sensor::BoardTemperature { slot: 1, source: None }, Ok(Value::Celsius(35.0))));
        }
        for header in Header::ALL {
            let regs = self.chip.regs[usize::from(header.number() - 1)];
            let speed = match header.number() {
                7 => Value::Rpm(self.pump_rpm),
                _ if regs.mode == 0 && regs.duty < self.stands_below => Value::StillOrTooSlow,
                _ => Value::Rpm(900.0),
            };
            readings.push(reading(Sensor::FanSpeed(header), Ok(speed)));
            readings.push(reading(Sensor::FanDuty(header), Ok(Value::Duty(regs.duty))));
        }
        readings
    }

    /// One second later, one step.
    pub fn step(&mut self) -> Report {
        self.step_by(Guardian::step)
    }

    /// The same, with the step made by `run`.
    pub fn step_by(&mut self, run: impl FnOnce(&mut Guardian, &Input, &mut Ports) -> Report) -> Report {
        self.now += Duration::from_secs(1);
        let readings = self.readings();
        let gpu = [GpuTemp { id: 0, kind: GpuKind::Core, celsius: self.gpu, at: self.now }];
        let mut clock = PretendClock { now: self.now, log: self.log.clone() };
        let input = Input {
            now: self.now,
            wall: UnixMillis(START + 3_600_000),
            boot: self.boot,
            board: &self.board,
            readings: &readings,
            gpu: if self.silent { &[] } else { &gpu },
            guard: self.guard.news(),
        };
        let before = self.chip.calls;
        let mut ports = Ports { chip: &mut self.chip, store: &mut self.store, guard: &mut self.guard, clock: &mut clock };
        let report = run(&mut self.guardian, &input, &mut ports);
        // Whatever happens, one step is never more work than this.
        assert!(self.chip.calls - before <= 40, "{} chip calls in a step", self.chip.calls - before);
        self.earlier_speeds = report.earlier_speeds;
        report
    }

    pub fn run(&mut self, steps: u32) -> Report {
        for _ in 1..steps {
            self.step();
        }
        self.step()
    }

    pub fn suspend(&mut self) {
        let mut clock = PretendClock { now: self.now, log: self.log.clone() };
        self.guardian.suspend(&mut Ports {
            chip: &mut self.chip,
            store: &mut self.store,
            guard: &mut self.guard,
            clock: &mut clock,
        });
    }

    pub fn stop(&mut self) -> bool {
        let mut clock = PretendClock { now: self.now, log: self.log.clone() };
        self.guardian.stop(&mut Ports { chip: &mut self.chip, store: &mut self.store, guard: &mut self.guard, clock: &mut clock })
    }

    /// The guardian's process died and Windows started it again. FanGuard isn't pretended to have restored anything.
    pub fn restart(&mut self) {
        self.guardian = Guardian::new(*self.guardian.settings(), false);
        self.guard.alive = false;
    }

    pub fn count(&self, what: &str) -> usize {
        self.log.borrow().iter().filter(|line| line.starts_with(what)).count()
    }

    pub fn clear_log(&self) {
        self.log.borrow_mut().clear();
    }
}
