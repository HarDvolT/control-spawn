//! The pretend chip, files and sensors, which both programs share. Every fault lasts until a time, then ends by itself.

use std::cell::Cell;
use std::time::Duration;

use cs_fan_logic::CurveHeader;
use cs_guardian::{GpuKind, GpuTemp};
use cs_hw_nct67xx::{ChipId, Folder, HeaderRegs, Owner, VerifiedBoard, is_manual};
use cs_hw_sensors::{Header, Reading, Sensor, Unknown, Value};

/// Milliseconds since the run began, sleep included.
pub type Ms = u64;

pub const FULL: HeaderRegs = HeaderRegs { mode: 0, duty: 255 };
pub const PUMP: usize = 6;

/// A process with a fuse dies after so many more calls, in the middle of whatever it does. `u32::MAX`: no fuse.
pub fn lives(fuse: &Cell<u32>) -> bool {
    match fuse.get() {
        0 => false,
        u32::MAX => true,
        left => {
            fuse.set(left - 1);
            true
        }
    }
}

#[derive(Debug, Default)]
pub struct ChipFaults {
    pub busy: Ms,
    pub lose: Ms,
    /// Bit 0 is header 1.
    pub lose_headers: u64,
    pub lose_mode: bool,
    pub lose_duty: bool,
    /// Every read answers 0xFF.
    pub ones: Ms,
    pub unreadable: Ms,
    pub gone: Ms,
    /// A write lands only at the next access.
    pub late: Ms,
}

enum Bad {
    Busy,
    Failed,
}

pub struct Chip {
    pub now: Ms,
    pub regs: [HeaderRegs; 7],
    /// What the BIOS sets at every start.
    pub bios: [HeaderRegs; 7],
    /// Changed by the chip itself and not written by us since.
    pub foreign: [bool; 7],
    pub faults: ChipFaults,
    pending: Option<(usize, HeaderRegs)>,
}

impl Chip {
    pub fn new(bios: [HeaderRegs; 7]) -> Self {
        Self { now: 0, regs: bios, bios, foreign: [false; 7], faults: ChipFaults::default(), pending: None }
    }

    pub fn healthy(&self) -> bool {
        let f = &self.faults;
        [f.busy, f.lose, f.ones, f.unreadable, f.gone, f.late].iter().all(|until| *until <= self.now)
    }

    /// As after a start of the PC.
    pub fn reset(&mut self) {
        (self.regs, self.foreign, self.pending) = (self.bios, [false; 7], None);
    }

    /// A late write is late within one program's turn, never past it.
    pub fn flush(&mut self) {
        if let Some((header, regs)) = self.pending.take() {
            self.land(header, regs);
        }
    }

    pub fn change(&mut self, header: usize, regs: HeaderRegs) {
        self.regs[header] = regs;
        self.foreign[header] = true;
    }

    fn land(&mut self, header: usize, regs: HeaderRegs) {
        let lost = self.faults.lose > self.now && self.faults.lose_headers & (1 << header) != 0;
        let mode = !(lost && self.faults.lose_mode);
        let duty = !(lost && self.faults.lose_duty);
        if mode {
            self.regs[header].mode = regs.mode;
        }
        if duty {
            self.regs[header].duty = regs.duty;
        }
        if mode || duty {
            self.foreign[header] = false;
        }
    }

    fn open(&self) -> Result<(), Bad> {
        if self.faults.busy > self.now {
            Err(Bad::Busy)
        } else if self.faults.gone > self.now {
            Err(Bad::Failed)
        } else {
            Ok(())
        }
    }

    fn identify(&mut self) -> Result<(ChipId, u16), Bad> {
        self.open()?;
        Ok(if self.faults.ones > self.now { (ChipId(0xFFFF), 0xFFFF) } else { (ChipId(0xD806), 0x290) })
    }

    fn registers(&mut self) -> Result<[HeaderRegs; 7], Bad> {
        if self.faults.busy > self.now {
            return Err(Bad::Busy);
        }
        let ones = HeaderRegs { mode: 255, duty: 255 };
        let seen = if self.faults.ones > self.now { [ones; 7] } else { self.regs };
        self.flush();
        self.open()?;
        if self.faults.unreadable > self.now { Err(Bad::Failed) } else { Ok(seen) }
    }

    fn put(&mut self, header: usize, regs: HeaderRegs) -> Result<(), Bad> {
        self.flush();
        self.open()?;
        // The one promise no fault may break: what the pump is ever asked to do.
        if header == PUMP {
            let curve = !is_manual(regs.mode) && regs.mode == self.bios[PUMP].mode;
            assert!(regs == FULL || curve, "the pump was given {regs:?}");
        }
        if self.faults.late > self.now {
            self.pending = Some((header, regs));
        } else {
            self.land(header, regs);
        }
        Ok(())
    }
}

/// The chip as one process sees it.
pub struct ChipPort<'a> {
    pub chip: &'a mut Chip,
    pub fuse: &'a Cell<u32>,
    /// FanGuard's writes go nowhere without an error. Only to show that the check notices.
    pub deaf: bool,
}

impl ChipPort<'_> {
    fn call<T>(&mut self, run: impl FnOnce(&mut Chip) -> Result<T, Bad>) -> Result<T, Bad> {
        if lives(self.fuse) { run(self.chip) } else { Err(Bad::Failed) }
    }
}

fn guardian_error(bad: Bad) -> cs_guardian::ChipError {
    match bad {
        Bad::Busy => cs_guardian::ChipError::Busy,
        Bad::Failed => cs_guardian::ChipError::Failed,
    }
}

fn watchdog_error(bad: Bad) -> cs_fanguard::ChipError {
    match bad {
        Bad::Busy => cs_fanguard::ChipError::Busy,
        Bad::Failed => cs_fanguard::ChipError::Failed,
    }
}

impl cs_guardian::Chip for ChipPort<'_> {
    fn identify(&mut self) -> Result<(ChipId, u16), cs_guardian::ChipError> {
        self.call(Chip::identify).map_err(guardian_error)
    }

    fn registers(&mut self) -> Result<[HeaderRegs; 7], cs_guardian::ChipError> {
        self.call(Chip::registers).map_err(guardian_error)
    }

    fn drive(&mut self, _: VerifiedBoard, header: CurveHeader, duty: u8) -> Result<(), cs_guardian::ChipError> {
        self.call(|chip| chip.put(header.index(), HeaderRegs { mode: 0, duty })).map_err(guardian_error)
    }

    fn pump_full(&mut self, _: VerifiedBoard) -> Result<(), cs_guardian::ChipError> {
        self.call(|chip| chip.put(PUMP, FULL)).map_err(guardian_error)
    }

    fn restore(&mut self, header: Header, to: &cs_guardian::Handback) -> Result<(), cs_guardian::ChipError> {
        let regs = to.regs(header);
        self.call(|chip| chip.put(usize::from(header.number() - 1), regs)).map_err(guardian_error)
    }
}

impl cs_fanguard::Chip for ChipPort<'_> {
    fn identify(&mut self) -> Result<(ChipId, u16), cs_fanguard::ChipError> {
        self.call(Chip::identify).map_err(watchdog_error)
    }

    fn registers(&mut self) -> Result<[HeaderRegs; 7], cs_fanguard::ChipError> {
        self.call(Chip::registers).map_err(watchdog_error)
    }

    fn restore(&mut self, header: Header, to: &cs_fanguard::Handback) -> Result<(), cs_fanguard::ChipError> {
        let regs = to.regs(header);
        if self.deaf {
            return Ok(());
        }
        self.call(|chip| chip.put(usize::from(header.number() - 1), regs)).map_err(watchdog_error)
    }
}

/// The `fans` folder.
#[derive(Debug, Default)]
pub struct Disk {
    pub now: Ms,
    pub baseline: Option<Vec<u8>>,
    pub mark: Option<Vec<u8>>,
    pub foreign_owner: Ms,
    pub folder_open: Ms,
    pub full: Ms,
    pub baseline_unreadable: Ms,
    pub mark_unreadable: Ms,
    /// The mark was saved in this boot.
    pub marked: bool,
}

impl Disk {
    fn folder(&self) -> Folder {
        if self.folder_open > self.now { Folder::Open } else { Folder::Locked }
    }

    fn owner(&self) -> Owner {
        if self.foreign_owner > self.now { Owner::Other } else { Owner::SystemOrAdmins }
    }
}

pub struct DiskPort<'a> {
    pub disk: &'a mut Disk,
    pub fuse: &'a Cell<u32>,
}

/// Each program has its own type for a file as it was found, with the same three cases.
macro_rules! stored {
    ($program:ident, $file:expr, $unreadable:expr) => {
        match $file {
            _ if $unreadable => $program::Stored::Unreadable,
            Some(bytes) => $program::Stored::Bytes(bytes.clone()),
            None => $program::Stored::Missing,
        }
    };
}

impl cs_guardian::Store for DiskPort<'_> {
    fn look(&mut self) -> cs_guardian::Looked {
        let alive = lives(self.fuse);
        let d = &*self.disk;
        cs_guardian::Looked {
            folder: d.folder(),
            baseline: stored!(cs_guardian, &d.baseline, !alive || d.baseline_unreadable > d.now),
            baseline_owner: d.owner(),
            mark: stored!(cs_guardian, &d.mark, !alive || d.mark_unreadable > d.now),
        }
    }

    fn save_baseline(&mut self, bytes: &[u8]) -> Result<(), cs_guardian::SaveFailed> {
        if !lives(self.fuse) || self.disk.full > self.disk.now {
            return Err(cs_guardian::SaveFailed);
        }
        self.disk.baseline = Some(bytes.to_vec());
        // A file we write is our own.
        self.disk.foreign_owner = 0;
        Ok(())
    }

    fn save_mark(&mut self, bytes: &[u8]) -> Result<(), cs_guardian::SaveFailed> {
        if !lives(self.fuse) || self.disk.full > self.disk.now {
            return Err(cs_guardian::SaveFailed);
        }
        self.disk.mark = Some(bytes.to_vec());
        self.disk.marked = true;
        Ok(())
    }
}

impl cs_fanguard::Store for DiskPort<'_> {
    fn look(&mut self) -> cs_fanguard::Looked {
        let alive = lives(self.fuse);
        let d = &*self.disk;
        cs_fanguard::Looked {
            folder: d.folder(),
            baseline: stored!(cs_fanguard, &d.baseline, !alive || d.baseline_unreadable > d.now),
            baseline_owner: d.owner(),
            mark: stored!(cs_fanguard, &d.mark, !alive || d.mark_unreadable > d.now),
        }
    }
}

/// What the guardian's readers say.
#[derive(Debug, Default)]
pub struct Sensors {
    pub cpu_fails: Ms,
    pub cpu_left_out: Ms,
    pub hot: Ms,
    /// Nothing at all comes.
    pub silent: Ms,
    /// The readers hang: what they give is old.
    pub stale: Ms,
    pub gpu_gone: Ms,
    pub board_gone: Ms,
}

pub struct Round {
    pub readings: Vec<Reading>,
    pub gpu: Vec<GpuTemp>,
    /// Fresh and cool: the guardian may slow a fan on these.
    pub good: bool,
}

impl Sensors {
    /// `at` is now on the guardian's clock.
    pub fn read(&self, now: Ms, at: Duration, regs: &[HeaderRegs; 7]) -> Round {
        let [no_cpu, left_out, hot, silent, stale, no_gpu, no_board] =
            [self.cpu_fails, self.cpu_left_out, self.hot, self.silent, self.stale, self.gpu_gone, self.board_gone]
                .map(|until| until > now);
        let good = ![no_cpu, left_out, hot, silent, stale, no_gpu].contains(&true);
        if silent {
            return Round { readings: Vec::new(), gpu: Vec::new(), good };
        }
        let at = if stale { at.saturating_sub(Duration::from_secs(10)) } else { at };
        let reading = |sensor, value| Reading { sensor, value, at };
        let mut readings = Vec::with_capacity(17);
        if !left_out {
            let celsius = if hot { 95.0 } else { 45.0 };
            let cpu = if no_cpu { Err(Unknown::ReadFailed) } else { Ok(Value::Celsius(celsius)) };
            readings.extend([reading(Sensor::CpuTctl, cpu), reading(Sensor::CpuCcd1, cpu)]);
        }
        if !no_board {
            readings.push(reading(Sensor::BoardTemperature { slot: 1, source: None }, Ok(Value::Celsius(35.0))));
        }
        for (header, regs) in Header::ALL.into_iter().zip(regs) {
            let speed = match header.number() {
                7 => Value::Rpm(2800.0),
                _ if is_manual(regs.mode) && regs.duty < 70 => Value::StillOrTooSlow,
                _ => Value::Rpm(900.0),
            };
            readings.push(reading(Sensor::FanSpeed(header), Ok(speed)));
            readings.push(reading(Sensor::FanDuty(header), Ok(Value::Duty(regs.duty))));
        }
        let core = GpuTemp { id: 0, kind: GpuKind::Core, celsius: Some(40.0), at };
        Round { readings, gpu: if no_gpu { Vec::new() } else { vec![core] }, good }
    }
}
