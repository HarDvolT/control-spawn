//! Random orders of events, faults and times. Whatever happened, an end leaves the BIOS values or 100%.
//! The pretend chip itself fails a test the moment the pump is given anything else.

use std::time::Duration;

use cs_fan_logic::{CurveHeader, FanSettings};
use cs_hw_nct67xx::HeaderRegs;
use proptest::prelude::*;

use super::pretend::{World, bios, safe, two_fans};
use crate::{FanSetting, State, Stored};

#[derive(Debug, Clone, Copy)]
enum Event {
    Steps(u32),
    Jump(u64),
    Cpu(Option<f64>),
    Silent(bool),
    LoseNext(u32),
    LoseMode(u8),
    LoseDuty(u8),
    AllOnes,
    Unreadable,
    Busy(bool),
    Late,
    ChipGone,
    Heal,
    Tamper(usize, u8),
    GuardDies,
    GuardSilent,
    GuardSlow,
    GuardMute,
    GuardDeaf,
    Suspend,
    Resume,
    Restart,
    Fan(u8, bool),
    Test(u8),
    BreakBaseline,
}

#[derive(Debug, Clone, Copy)]
enum End {
    Stop,
    Sleep,
    Error,
    GuardCrash,
}

fn event() -> impl Strategy<Value = Event> {
    let temperature = prop_oneof![Just(None), (20.0..110.0_f64).prop_map(Some)];
    prop_oneof![
        8 => (1..20_u32).prop_map(Event::Steps),
        1 => (0..10_000_u64).prop_map(Event::Jump),
        1 => temperature.prop_map(Event::Cpu),
        1 => any::<bool>().prop_map(Event::Silent),
        1 => (1..30_u32).prop_map(Event::LoseNext),
        1 => (0..128_u8).prop_map(Event::LoseMode),
        1 => (0..128_u8).prop_map(Event::LoseDuty),
        1 => Just(Event::AllOnes),
        1 => Just(Event::Unreadable),
        1 => any::<bool>().prop_map(Event::Busy),
        1 => Just(Event::Late),
        1 => Just(Event::ChipGone),
        2 => Just(Event::Heal),
        1 => (0..6_usize, any::<u8>()).prop_map(|(h, duty)| Event::Tamper(h, duty)),
        1 => Just(Event::GuardDies),
        1 => Just(Event::GuardSilent),
        1 => Just(Event::GuardSlow),
        1 => Just(Event::GuardMute),
        1 => Just(Event::GuardDeaf),
        1 => Just(Event::Suspend),
        1 => Just(Event::Resume),
        1 => Just(Event::Restart),
        1 => (0..6_u8, any::<bool>()).prop_map(|(h, on)| Event::Fan(h, on)),
        1 => (0..6_u8).prop_map(Event::Test),
        1 => Just(Event::BreakBaseline),
    ]
}

fn apply(world: &mut World, event: Event) {
    let header = |i: u8| CurveHeader::ALL[usize::from(i)];
    match event {
        Event::Steps(n) => {
            world.run(n);
        }
        Event::Jump(seconds) => world.now += Duration::from_secs(seconds),
        Event::Cpu(celsius) => world.cpu = celsius,
        Event::Silent(silent) => world.silent = silent,
        Event::LoseNext(n) => world.chip.lose_next = n,
        Event::LoseMode(mask) => world.chip.lose_mode = mask,
        Event::LoseDuty(mask) => world.chip.lose_duty = mask,
        Event::AllOnes => world.chip.all_ones = true,
        Event::Unreadable => world.chip.unreadable = true,
        Event::Busy(busy) => world.chip.busy = busy,
        Event::Late => world.chip.late = true,
        Event::ChipGone => world.chip.gone = true,
        Event::Heal => world.chip.heal(),
        // Only while we drive is it ours to notice.
        Event::Tamper(at, duty) => {
            if world.guardian.state() == State::Driving {
                world.chip.heal();
                world.chip.regs[at] = HeaderRegs { mode: 0, duty };
                world.step();
            }
        }
        Event::GuardDies => world.guard.alive = false,
        Event::GuardSilent => world.guard.answers = false,
        Event::GuardSlow => world.guard.gets_ready = !world.guard.gets_ready,
        Event::GuardMute => world.guard.says_waiting = !world.guard.says_waiting,
        Event::GuardDeaf => world.guard.answers_armed = !world.guard.answers_armed,
        Event::Suspend => world.suspend(),
        Event::Resume => world.guardian.resume(),
        // A service that starts takes its first step at once. FanGuard of the dead one covers a chip it can't identify.
        Event::Restart => {
            world.chip.gone = false;
            world.restart();
            world.step();
        }
        Event::Fan(at, on) => {
            let setting = if on { FanSetting::Curve(FanSettings::default()) } else { FanSetting::Bios };
            // Every sensor is read here, or nothing is driven yet.
            let _ = world.guardian.set_fan(header(at), setting);
        }
        Event::Test(at) => {
            // Refused unless that header is driven.
            let _ = world.guardian.start_test(header(at));
        }
        Event::BreakBaseline => world.store.baseline = Stored::Bytes(b"{ broken".to_vec()),
    }
}

fn end(world: &mut World, end: End) {
    match end {
        // Not done at once: it is stepped until it is.
        End::Stop => {
            for _ in 0..100 {
                if world.stop() {
                    break;
                }
                world.step();
            }
        }
        End::Sleep => world.suspend(),
        // The chip takes and says nothing. One step sees it, then the chip is well again. Lost writes alone are no error
        // when the fans are at 100% already.
        End::Error => {
            world.chip.lose_next = 100;
            world.chip.unreadable = true;
            world.step();
        }
        End::GuardCrash => {
            world.guard.alive = false;
            world.step();
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn every_end_leaves_the_bios_values_or_full_speed(
        events in prop::collection::vec(event(), 0..40),
        how in prop_oneof![Just(End::Stop), Just(End::Sleep), Just(End::Error), Just(End::GuardCrash)],
    ) {
        let mut world = World::new(two_fans());
        world.run(3);
        for event in events {
            apply(&mut world, event);
            prop_assert!(world.count("write") == 0 || world.store.mark != Stored::Missing);
            prop_assert!(world.count("write") == 0 || world.store.baseline != Stored::Missing);
        }
        world.chip.heal();
        (world.guard.gets_ready, world.guard.answers_armed) = (true, true);
        end(&mut world, how);
        world.chip.heal();
        // A handback that is still waiting gets its chance. Nothing else may follow an error or a lost guard.
        if world.guardian.state() == State::HandingBack {
            world.step();
        }
        // An earlier run's speeds are restored once the new FanGuard is ready.
        for _ in 0..100 {
            if !world.earlier_speeds {
                break;
            }
            world.step();
        }
        world.chip.flush();
        prop_assert!(safe(&world.chip.regs, &bios()), "{how:?} {:?} {:?}", world.guardian.state(), world.chip.regs);
    }

    /// With a chip that works, whatever else happens, the pump is at 100% whenever we drive.
    #[test]
    fn the_pump_is_full_on_every_driving_step(events in prop::collection::vec(event(), 0..30)) {
        let mut world = World::new(two_fans());
        for event in events {
            apply(&mut world, event);
            world.chip.heal();
            if world.step().state == State::Driving {
                prop_assert_eq!(world.chip.regs[6], super::pretend::FULL);
            }
        }
    }
}
