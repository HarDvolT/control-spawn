//! Random events, faults and times. Whenever the guardian has been silent long enough and the chip answers, the fans read
//! as the BIOS values or 100%. The pretend chip itself fails a test the moment the pump is given anything else.

use cs_hw_nct67xx::{ChipId, HeaderRegs};
use proptest::prelude::*;

use super::pretend::{World, bios};
use crate::Stored;

/// Ten seconds: more than the 3 s of silence and the 1 s for a guardian to end.
const LONG_ENOUGH: u32 = 100;

#[derive(Debug, Clone, Copy)]
enum Event {
    Steps(u32),
    Sleep(u64),
    Jump(u64),
    Arm,
    Drive(usize, u8),
    Beat,
    Release,
    /// Says `released` and leaves its speeds on the chip.
    FalseRelease,
    Stop,
    Nonsense(u8),
    Die,
    ClosePipe,
    Unkillable(bool),
    LoseNext(u32),
    LoseMode(u8),
    LoseDuty(u8),
    Unreadable,
    Busy(bool),
    ChipGone,
    WrongChip,
    Heal,
    BreakBaseline,
    Silence,
}

fn event() -> impl Strategy<Value = Event> {
    prop_oneof![
        8 => (1..50_u32).prop_map(Event::Steps),
        1 => (1..10_000_u64).prop_map(Event::Sleep),
        1 => (1..10_000_u64).prop_map(Event::Jump),
        4 => Just(Event::Arm),
        4 => (0..6_usize, any::<u8>()).prop_map(|(h, duty)| Event::Drive(h, duty)),
        4 => Just(Event::Beat),
        2 => Just(Event::Release),
        1 => Just(Event::FalseRelease),
        1 => Just(Event::Stop),
        1 => (0..6_u8).prop_map(Event::Nonsense),
        1 => Just(Event::Die),
        1 => Just(Event::ClosePipe),
        1 => any::<bool>().prop_map(Event::Unkillable),
        1 => (1..30_u32).prop_map(Event::LoseNext),
        1 => (0..128_u8).prop_map(Event::LoseMode),
        1 => (0..128_u8).prop_map(Event::LoseDuty),
        1 => Just(Event::Unreadable),
        1 => any::<bool>().prop_map(Event::Busy),
        1 => Just(Event::ChipGone),
        1 => Just(Event::WrongChip),
        2 => Just(Event::Heal),
        1 => Just(Event::BreakBaseline),
        1 => Just(Event::Silence),
    ]
}

/// A guardian that keeps to the order of things: it writes speeds only after `ready` and `armed`, and none after `stop`.
#[derive(Default)]
struct Guardian {
    armed: bool,
    stopped: bool,
}

impl Guardian {
    fn may_act(&self, world: &World) -> bool {
        !self.stopped && !world.process.ended
    }

    fn apply(&mut self, world: &mut World, event: Event) -> Result<(), TestCaseError> {
        let acts = self.may_act(world);
        match event {
            Event::Steps(n) => {
                world.run(n);
            }
            Event::Sleep(seconds) => world.sleep(seconds),
            Event::Jump(seconds) => {
                world.sleep(seconds);
                world.clock.awake += std::time::Duration::from_secs(seconds);
            }
            Event::Arm if acts && !self.armed && world.said_ready() => {
                world.send_armed();
                self.armed = true;
            }
            Event::Drive(header, duty) if acts && self.armed => {
                world.chip.regs[header] = HeaderRegs { mode: 0, duty };
            }
            Event::Beat if acts && self.armed => world.send_beat(),
            Event::Release if acts && self.armed => {
                world.chip.regs = bios();
                world.send("released");
                self.armed = false;
            }
            Event::FalseRelease if acts && self.armed => {
                world.send("released");
                self.armed = false;
            }
            Event::Stop if acts && !self.armed => {
                world.send("stop");
                self.stopped = true;
            }
            Event::Nonsense(which) if acts => {
                let line = ["", "armed", "armed 0", "ready", "beat 0 {t}", "released"][usize::from(which)];
                world.send(line);
                // "released" out of turn is nonsense. In turn it is a false release.
                self.armed &= line != "released";
            }
            Event::Die => world.process.ended = true,
            Event::ClosePipe => world.pipe.closed = true,
            Event::Unkillable(unkillable) => world.process.unkillable = unkillable,
            Event::LoseNext(n) => world.chip.lose_next = n,
            Event::LoseMode(mask) => world.chip.lose_mode = mask,
            Event::LoseDuty(mask) => world.chip.lose_duty = mask,
            Event::Unreadable => world.chip.unreadable = true,
            Event::Busy(busy) => world.chip.busy = busy,
            Event::ChipGone => world.chip.gone = true,
            Event::WrongChip => world.chip.id = ChipId(0xFFFF),
            Event::Heal => world.chip.heal(),
            Event::BreakBaseline => world.store.0.baseline = Stored::Bytes(b"{ broken".to_vec()),
            Event::Silence => silence(world)?,
            Event::Arm
            | Event::Drive(..)
            | Event::Beat
            | Event::Release
            | Event::FalseRelease
            | Event::Stop
            | Event::Nonsense(_) => {}
        }
        Ok(())
    }
}

/// Nothing from the guardian for long enough, and a chip that answers.
fn silence(world: &mut World) -> Result<(), TestCaseError> {
    world.chip.heal();
    world.run(LONG_ENOUGH);
    // A file broken before FanGuard read it means 100%, which is safe too.
    prop_assert!(world.safe(), "{:?} {:?}", world.watchdog, world.chip.regs);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn a_silent_guardian_never_leaves_a_fan_driven(
        events in prop::collection::vec(event(), 0..60),
        old_speeds: bool,
    ) {
        let mut world = World::new();
        if old_speeds {
            world.drive();
        }
        let mut guardian = Guardian::default();
        for event in events {
            guardian.apply(&mut world, event)?;
        }
        silence(&mut world)?;
    }
}
