//! A pretend PC: a fan chip that can misbehave, the two files in memory, and a guardian that is only a pipe and a process.

use std::collections::VecDeque;
use std::time::Duration;

use cs_hw_nct67xx::{BootIdentity, ChipId, Folder, HeaderRegs, Owner, UnixMillis};
use cs_hw_sensors::Header;

use crate::{
    Chip, ChipError, Claim, Clock, FanOwner, GuardianProcess, Handback, Incoming, Looked, OldService, Pipe, Ports, Report, State,
    Store, Stored, Watchdog,
};

const BOARD: &str = "ROG STRIX B850-F GAMING WIFI";
const START: i64 = 1_798_618_140_000;
pub const STEP: Duration = Duration::from_millis(100);

pub const FULL: HeaderRegs = HeaderRegs { mode: 0, duty: 255 };
/// A fan the guardian left slow.
pub const SLOW: HeaderRegs = HeaderRegs { mode: 0, duty: 40 };

/// BIOS curves on headers 1 to 5, a fixed duty on 6, the pump manual at 100%.
pub fn bios() -> [HeaderRegs; 7] {
    let mut regs = [HeaderRegs { mode: 4 << 4, duty: 120 }; 7];
    regs[5] = HeaderRegs { mode: 0, duty: 110 };
    regs[6] = FULL;
    regs
}

/// Every header as `expected`, or at 100%. In an automatic mode the duty is the chip's own.
pub fn safe(regs: &[HeaderRegs; 7], expected: &[HeaderRegs; 7]) -> bool {
    regs.iter()
        .zip(expected)
        .all(|(got, want)| *got == FULL || (got.mode == want.mode && (want.mode != 0 || got.duty == want.duty)))
}

pub fn boot() -> BootIdentity {
    BootIdentity { id: Some(412), started_at: UnixMillis(START) }
}

pub fn baseline_bytes(regs: &[HeaderRegs; 7]) -> Vec<u8> {
    let list = |pick: fn(&HeaderRegs) -> u8| regs.iter().map(|r| pick(r).to_string()).collect::<Vec<_>>().join(",");
    format!(
        r#"{{"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00","Modes":[{}],"Duties":[{}]}}"#,
        list(|r| r.mode),
        list(|r| r.duty)
    )
    .into_bytes()
}

pub fn mark_bytes() -> Vec<u8> {
    br#"{"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00"}"#.to_vec()
}

pub struct PretendChip {
    pub regs: [HeaderRegs; 7],
    pub id: ChipId,
    /// The next so many writes are lost, then all is well.
    pub lose_next: u32,
    /// Bit 0 is header 1. Writes to these registers are lost until healed.
    pub lose_mode: u8,
    pub lose_duty: u8,
    pub unreadable: bool,
    pub busy: bool,
    pub gone: bool,
    pub calls: u32,
    /// The headers written, in order.
    pub writes: Vec<u8>,
}

impl PretendChip {
    pub fn heal(&mut self) {
        (self.lose_next, self.lose_mode, self.lose_duty) = (0, 0, 0);
        (self.unreadable, self.busy, self.gone) = (false, false, false);
        self.id = ChipId(0xD806);
    }
}

impl Chip for PretendChip {
    fn identify(&mut self) -> Result<(ChipId, u16), ChipError> {
        self.calls += 1;
        if self.busy {
            Err(ChipError::Busy)
        } else if self.gone {
            Err(ChipError::Failed)
        } else {
            Ok((self.id, 0x290))
        }
    }

    fn registers(&mut self) -> Result<[HeaderRegs; 7], ChipError> {
        self.calls += 1;
        if self.busy {
            Err(ChipError::Busy)
        } else if self.unreadable || self.gone {
            Err(ChipError::Failed)
        } else {
            Ok(self.regs)
        }
    }

    fn restore(&mut self, header: Header, to: &Handback) -> Result<(), ChipError> {
        self.calls += 1;
        if self.busy {
            return Err(ChipError::Busy);
        }
        if self.gone {
            return Err(ChipError::Failed);
        }
        let asked = to.regs(header);
        let at = usize::from(header.number() - 1);
        // The one promise no fault may break.
        if at == 6 {
            assert!(asked == FULL || asked.mode & 0x70 != 0, "the pump was given {asked:?}");
        }
        self.writes.push(header.number());
        if self.lose_next > 0 {
            self.lose_next -= 1;
            return Ok(());
        }
        if self.lose_mode & (1 << at) == 0 {
            self.regs[at].mode = asked.mode;
        }
        if self.lose_duty & (1 << at) == 0 {
            self.regs[at].duty = asked.duty;
        }
        Ok(())
    }
}

pub struct PretendStore(pub Looked);

impl Store for PretendStore {
    fn look(&mut self) -> Looked {
        self.0.clone()
    }
}

pub struct PretendOwner {
    pub claim: Claim,
}

impl FanOwner for PretendOwner {
    fn take(&mut self) -> Claim {
        self.claim
    }
}

pub struct PretendService {
    pub running: bool,
}

impl OldService for PretendService {
    fn running(&mut self) -> bool {
        self.running
    }
}

#[derive(Default)]
pub struct PretendPipe {
    pub lines: VecDeque<String>,
    pub closed: bool,
    pub said: Vec<String>,
}

impl Pipe for PretendPipe {
    fn read(&mut self) -> Incoming {
        match self.lines.pop_front() {
            Some(line) => Incoming::Line(line),
            None if self.closed => Incoming::Closed,
            None => Incoming::Nothing,
        }
    }

    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }
}

pub struct PretendProcess {
    pub ended: bool,
    pub unkillable: bool,
    pub kills: u32,
}

impl GuardianProcess for PretendProcess {
    fn end(&mut self) {
        self.kills += 1;
        self.ended |= !self.unkillable;
    }

    fn ended(&mut self) -> bool {
        self.ended
    }
}

pub struct PretendClock {
    pub awake: Duration,
    pub total: Duration,
}

impl Clock for PretendClock {
    fn awake(&mut self) -> Duration {
        self.awake
    }

    fn total(&mut self) -> Duration {
        self.total
    }

    fn wall(&mut self) -> UnixMillis {
        UnixMillis(START + 3_600_000)
    }
}

pub struct World {
    pub watchdog: Watchdog,
    pub chip: PretendChip,
    pub store: PretendStore,
    pub owner: PretendOwner,
    pub old_service: PretendService,
    pub pipe: PretendPipe,
    pub process: PretendProcess,
    pub clock: PretendClock,
    beat: u64,
}

impl World {
    /// The guardian has saved the baseline and the mark, and started FanGuard. No step was taken.
    pub fn new() -> Self {
        Self::on(BOARD)
    }

    pub fn on(board: &str) -> Self {
        Self {
            watchdog: Watchdog::new(board.to_string(), boot()),
            chip: PretendChip {
                regs: bios(),
                id: ChipId(0xD806),
                lose_next: 0,
                lose_mode: 0,
                lose_duty: 0,
                unreadable: false,
                busy: false,
                gone: false,
                calls: 0,
                writes: Vec::new(),
            },
            store: PretendStore(Looked {
                folder: Folder::Locked,
                baseline: Stored::Bytes(baseline_bytes(&bios())),
                baseline_owner: Owner::SystemOrAdmins,
                mark: Stored::Bytes(mark_bytes()),
            }),
            owner: PretendOwner { claim: Claim::Ours },
            old_service: PretendService { running: false },
            pipe: PretendPipe::default(),
            process: PretendProcess { ended: false, unkillable: false, kills: 0 },
            clock: PretendClock { awake: Duration::from_secs(100), total: Duration::from_secs(100) },
            beat: 0,
        }
    }

    pub fn ready() -> Self {
        let mut world = Self::new();
        world.step();
        assert!(world.said_ready());
        world
    }

    /// Armed, with two fans left slow, as a guardian that drives would have them.
    pub fn armed() -> Self {
        let mut world = Self::ready();
        world.send_armed();
        world.step();
        world.drive();
        assert_eq!(world.watchdog.state(), State::Armed);
        world
    }

    pub fn said_ready(&self) -> bool {
        self.pipe.said.iter().any(|line| line == "ready")
    }

    pub fn said(&self, what: &str) -> usize {
        self.pipe.said.iter().filter(|line| *line == what).count()
    }

    /// When a line sent now is stamped: just before the step that reads it.
    pub fn stamp(&self) -> u128 {
        (self.clock.awake + STEP).as_millis()
    }

    /// `{t}` in the line becomes [`World::stamp`].
    pub fn send(&mut self, line: &str) {
        let line = line.replace("{t}", &self.stamp().to_string());
        self.pipe.lines.push_back(line);
    }

    pub fn send_armed(&mut self) {
        self.send("armed {t}");
    }

    pub fn send_beat(&mut self) {
        self.beat += 1;
        let line = format!("beat {} {{t}}", self.beat);
        self.send(&line);
    }

    /// The guardian's own writes, which don't pass through FanGuard.
    pub fn drive(&mut self) {
        self.chip.regs[1] = SLOW;
        self.chip.regs[2] = SLOW;
    }

    /// One step, 100 ms after the one before.
    pub fn step(&mut self) -> Report {
        self.clock.awake += STEP;
        self.clock.total += STEP;
        self.step_now()
    }

    /// A step on the clocks as they stand.
    pub fn step_now(&mut self) -> Report {
        let before = self.chip.calls;
        let report = self.watchdog.step(&mut Ports {
            chip: &mut self.chip,
            store: &mut self.store,
            owner: &mut self.owner,
            old_service: &mut self.old_service,
            pipe: &mut self.pipe,
            guardian: &mut self.process,
            clock: &mut self.clock,
        });
        // One try of a handback at most, so a beat is never kept waiting by many.
        assert!(self.chip.calls - before <= 27, "{} chip calls in a step", self.chip.calls - before);
        report
    }

    /// So many tenths of a second.
    pub fn run(&mut self, steps: u32) -> Report {
        for _ in 1..steps {
            self.step();
        }
        self.step()
    }

    /// The PC sleeps: only the clock that runs through sleep moves.
    pub fn sleep(&mut self, seconds: u64) {
        self.clock.total += Duration::from_secs(seconds);
    }

    pub fn safe(&self) -> bool {
        safe(&self.chip.regs, &bios())
    }
}
