mod pipe;
mod pretend;
mod props;

use std::time::Duration;

use cs_fan_logic::{BadFloor, CurveHeader, FanId, FanSettings, FullSpeed, NotArmed, SensorKind, Source, TestStatus};
use cs_hw_nct67xx::{ChipId, Distrust, Folder, HeaderRegs, NotVerified};

use self::pretend::{FULL, World, bios, safe, two_fans};
use crate::{FanSetting, Fault, Guardian, Reason, State, StopSpeed, Stored};

/// The byte for the standard curve at 45 °C, 39.5%.
const IDLE: HeaderRegs = HeaderRegs { mode: 0, duty: 101 };

fn untouched(world: &World) {
    assert_eq!(world.count("write"), 0, "{:?}", world.log.borrow());
}

#[test]
fn saves_the_baseline_then_the_mark_and_only_then_writes() {
    let mut world = World::new(two_fans());
    // For `ready`, then for the answer to `armed`.
    for _ in 0..2 {
        assert_eq!(world.step().state, State::WaitingForGuard);
        untouched(&world);
    }
    assert_eq!(world.step().state, State::Driving);
    let log = world.log.borrow();
    assert_eq!(log[..7], ["save baseline", "start", "save mark", "time", "armed", "write 7", "write 2"], "pump first");
    assert_eq!(log.last().map(String::as_str), Some("beat"));
}

#[test]
fn drives_only_the_confirmed_headers_and_the_pump_at_full() {
    let world = World::driving();
    let mut expected = bios();
    expected[1] = IDLE;
    expected[2] = IDLE;
    assert_eq!(world.chip.regs, expected);
}

#[test]
fn no_saved_baseline_or_mark_no_write() {
    for (baseline_fails, mark_fails) in [(true, false), (false, true)] {
        let mut world = World::new(two_fans());
        (world.store.baseline_fails, world.store.mark_fails) = (baseline_fails, mark_fails);
        for _ in 0..80 {
            let report = world.step();
            assert_ne!(report.state, State::Driving);
        }
        untouched(&world);
    }
}

#[test]
fn an_unverified_board_is_never_written() {
    let mut other_board = World::new(two_fans());
    other_board.board.push('2');
    assert_eq!(other_board.run(80).state, State::ReadOnly(Reason::NotVerified(NotVerified::Board)));
    untouched(&other_board);

    let mut other_chip = World::new(two_fans());
    other_chip.chip.id = ChipId(0xD802);
    assert_eq!(other_chip.run(80).state, State::ReadOnly(Reason::NotVerified(NotVerified::Chip)));
    untouched(&other_chip);
}

#[test]
fn observe_writes_and_saves_nothing_even_after_a_run_that_drove() {
    let mut world = World::driving();
    world.guardian = Guardian::new(two_fans(), true);
    world.clear_log();
    assert_eq!(world.run(80).state, State::ReadOnly(Reason::Observe));
    world.suspend();
    assert!(world.stop());
    assert!(world.log.borrow().is_empty());
}

#[test]
fn a_folder_that_is_open_and_empty_means_no_driving() {
    let mut world = World::new(two_fans());
    world.store.folder = Folder::Open;
    assert_eq!(world.run(10).state, State::ReadOnly(Reason::Files(Distrust::FolderOpen)));
    untouched(&world);
}

#[test]
fn nothing_is_armed_until_the_temperatures_are_read() {
    let mut world = World::new(two_fans());
    world.gpu = None;
    assert!(matches!(world.run(5).state, State::ReadOnly(Reason::NoReading(_))));
    untouched(&world);
    world.gpu = Some(40.0);
    assert_eq!(world.run(3).state, State::Driving);
}

#[test]
fn a_restart_restores_first_and_never_saves_the_baseline_again() {
    let mut world = World::driving();
    let saved = world.store.baseline.clone();
    world.restart();
    world.clear_log();
    for _ in 0..2 {
        world.step();
        untouched(&world);
    }
    world.step();
    assert_eq!(world.chip.regs, bios(), "as soon as FanGuard has answered");
    assert_eq!(world.run(30).state, State::Driving);
    assert_eq!(world.count("save baseline"), 0);
    assert_eq!(world.store.baseline, saved);
}

#[test]
fn a_restart_restores_even_with_no_header_to_drive() {
    let mut world = World::driving();
    world.restart();
    for header in CurveHeader::ALL {
        world.guardian.set_fan(header, FanSetting::Bios).unwrap();
    }
    assert_eq!(world.run(3).state, State::ReadOnly(Reason::NoHeaders));
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_lost_baseline_means_full_speed_and_a_restart_banner() {
    let mut world = World::driving();
    world.store.baseline = Stored::Missing;
    world.restart();
    let report = world.run(3);
    assert!(report.restart_needed);
    assert_eq!(world.chip.regs, [FULL; 7]);
    assert_eq!(world.run(30).state, State::Driving);
    assert!(world.stop());
    assert_eq!(world.chip.regs, [FULL; 7]);
}

#[test]
fn a_bios_pump_in_a_slow_manual_mode_is_handed_back_at_full_speed() {
    let mut world = World::new(two_fans());
    world.chip.regs[6] = HeaderRegs { mode: 4, duty: 76 };
    world.run(5);
    assert_eq!(world.chip.regs[6], FULL);
    assert!(world.stop());
    assert_eq!(world.chip.regs[6], FULL);
}

#[test]
fn an_automatic_bios_pump_is_handed_back_as_it_was() {
    let mut world = World::new(two_fans());
    let pump = HeaderRegs { mode: 4 << 4, duty: 76 };
    (world.chip.regs[6], world.chip.bios_pump) = (pump, pump);
    world.run(5);
    assert_eq!(world.chip.regs[6], FULL, "100% while we drive");
    assert!(world.stop());
    assert_eq!(world.chip.regs[6], pump);
}

#[test]
fn a_chip_that_answers_ones_or_two_ways_is_not_saved_as_the_bios() {
    for (all_ones, flicker) in [(true, false), (false, true)] {
        let mut world = World::new(two_fans());
        (world.chip.all_ones, world.chip.flicker) = (all_ones, flicker);
        world.run(20);
        assert_eq!(world.store.baseline, Stored::Missing);
        untouched(&world);
    }
}

#[test]
fn a_lost_write_is_written_again() {
    let mut world = World::driving();
    // The pump's and header 2's.
    world.chip.lose_next = 2;
    world.cpu = Some(95.0);
    let report = world.step();
    assert_eq!((report.state, report.fault), (State::Driving, None));
    assert_eq!(world.chip.regs[1], FULL);
}

#[test]
fn a_write_that_will_not_stick_hands_the_fans_back_with_no_beat() {
    // The right mode and the wrong duty counts too.
    let mut world = World::driving();
    world.chip.lose_duty = 0b10;
    world.cpu = Some(70.0);
    world.clear_log();
    let report = world.step();
    assert_eq!(report.fault, Some(Fault::WriteNotHeld));
    assert_eq!(world.count("beat"), 0);
    // Header 2 is in the BIOS's automatic mode again, where the duty is the chip's own.
    assert_eq!(report.state, State::Backoff(Duration::from_secs(1)));
    assert!(safe(&world.chip.regs, &bios()));
}

#[test]
fn a_header_that_will_not_take_the_bios_value_goes_to_full_and_is_tried_again() {
    let mut world = World::driving();
    world.chip.lose_mode = 0b10;
    world.clear_log();
    world.suspend();
    assert_eq!(world.guardian.state(), State::HandingBack);
    assert_eq!(world.chip.regs[1], FULL);
    assert_eq!(world.count("released"), 0);
    assert_eq!(world.run(5).state, State::HandingBack);
    assert_eq!(world.chip.regs[1], FULL);
    assert_eq!(world.count("beat"), 0);
    world.chip.heal();
    assert_eq!(world.step().state, State::ReadOnly(Reason::Asleep));
    assert_eq!(world.chip.regs, bios());
    assert_eq!(world.count("released"), 1);
}

#[test]
fn a_header_changed_by_something_else_ends_the_driving() {
    let mut world = World::driving();
    world.chip.regs[2] = HeaderRegs { mode: 0, duty: 40 };
    let report = world.step();
    assert_eq!(report.fault, Some(Fault::ChipChanged));
    assert_eq!(world.chip.regs, bios());
    assert_eq!(world.run(5).state, State::Driving, "armed again after the wait");
}

#[test]
fn a_chip_that_goes_blind_is_given_full_speed_until_it_answers() {
    let mut world = World::driving();
    world.chip.unreadable = true;
    assert_eq!(world.step().state, State::HandingBack);
    assert_eq!(world.chip.regs, [FULL; 7]);
    world.chip.heal();
    world.step();
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_taken_bus_lock_means_no_beat_and_nothing_else() {
    let mut world = World::driving();
    world.chip.busy = true;
    world.clear_log();
    assert_eq!(world.run(10).state, State::Driving);
    assert!(world.log.borrow().is_empty());
    world.chip.busy = false;
    assert_eq!(world.step().state, State::Driving);
    assert_eq!(world.count("beat"), 1);
}

#[test]
fn late_writes_never_leave_our_speeds_behind() {
    let mut world = World::driving();
    world.chip.late = true;
    world.cpu = Some(95.0);
    assert_eq!(world.run(20).state, State::Driving);
    assert!(world.stop());
    world.chip.flush();
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_guard_that_dies_gives_the_fans_back_and_a_new_one_is_started() {
    let mut world = World::driving();
    world.guard.alive = false;
    let report = world.step();
    assert_eq!(report.fault, Some(Fault::GuardLost));
    assert_eq!(world.chip.regs, bios());
    world.clear_log();
    assert_eq!(world.run(5).state, State::Driving);
    assert_eq!(world.count("start"), 1);
}

#[test]
fn a_guard_that_stops_answering_is_ended_within_three_seconds() {
    let mut world = World::driving();
    world.guard.answers = false;
    world.clear_log();
    let faults: Vec<_> = (0..4).filter_map(|_| world.step().fault).collect();
    assert_eq!(faults, [Fault::GuardSilent]);
    assert_eq!(world.count("end"), 1);
    let log = world.log.borrow().clone();
    let end = log.iter().position(|line| line == "end").unwrap();
    assert_eq!(log[end - 1], "released", "handed back while it still holds the mutex");
    assert_eq!(world.chip.regs, bios());
}

/// A guardian whose FanGuard says nothing at all.
fn mute() -> World {
    let mut world = World::new(two_fans());
    (world.guard.gets_ready, world.guard.says_waiting) = (false, false);
    world
}

#[test]
fn a_guard_that_says_nothing_for_five_seconds_is_ended_and_another_started() {
    let mut world = mute();
    // Started on the first step.
    assert_eq!(world.run(5).state, State::WaitingForGuard);
    assert_eq!(world.count("end"), 0);
    let report = world.step();
    assert_eq!((report.fault, world.count("end")), (Some(Fault::GuardNotReady), 1));
    world.run(3);
    assert_eq!(world.count("start"), 2);
    untouched(&world);
}

/// Seconds from the next start of a FanGuard until it is ended.
fn ended_after(world: &mut World) -> u32 {
    let (starts, ends) = (world.count("start"), world.count("end"));
    while world.count("start") == starts {
        world.step();
    }
    let mut seconds = 0;
    while world.count("end") == ends {
        world.step();
        seconds += 1;
        assert!(seconds < 60);
    }
    seconds
}

#[test]
fn the_first_word_gets_more_time_after_each_guard_that_said_nothing() {
    let mut world = mute();
    assert_eq!([(); 5].map(|()| ended_after(&mut world)), [5, 10, 20, 30, 30]);
    untouched(&world);
}

/// A PC on which each FanGuard needs 8 s for its first word. With a fixed limit of 5 s its fans would never be given back.
#[test]
fn a_slow_pc_gets_its_guard_on_the_second_try_and_stays_slow() {
    let mut world = World::driving();
    world.restart();
    (world.guard.gets_ready, world.guard.says_waiting) = (false, false);
    assert_eq!(ended_after(&mut world), 5);
    while world.count("start") < 3 {
        world.step();
    }
    world.run(8);
    world.guard.gets_ready = true;
    assert_eq!(world.run(20).state, State::Driving);
    // It was slow, so the next one gets as long at once.
    world.guard.alive = false;
    world.guard.gets_ready = false;
    assert_eq!(ended_after(&mut world), 10);
    // One that is quick puts it back.
    world.guard.gets_ready = true;
    assert_eq!(world.run(40).state, State::Driving);
    world.guard.alive = false;
    world.guard.gets_ready = false;
    assert_eq!(ended_after(&mut world), 5);
}

#[test]
fn a_guard_that_says_waiting_is_left_alone() {
    let mut world = World::new(two_fans());
    world.guard.gets_ready = false;
    assert_eq!(world.run(600).state, State::WaitingForGuard);
    assert_eq!((world.count("start"), world.count("end")), (1, 0));
    untouched(&world);
    // And once it falls silent, it has 5 s from its last word.
    world.guard.says_waiting = false;
    assert_eq!(world.run(4).state, State::WaitingForGuard);
    world.step();
    assert_eq!(world.count("end"), 1);
}

#[test]
fn a_sleep_while_waiting_for_a_guard_is_not_its_silence() {
    let mut world = mute();
    world.run(3);
    world.now += Duration::from_secs(8 * 3600);
    assert_eq!(world.run(5).state, State::WaitingForGuard);
    assert_eq!(world.count("end"), 0);
    world.step();
    assert_eq!(world.count("end"), 1);
}

#[test]
fn no_fan_is_written_before_armed_is_answered_and_the_wait_ends() {
    let mut world = World::new(two_fans());
    world.guard.answers_armed = false;
    // Start, `armed` on the second step, then 3 s.
    assert_eq!(world.run(4).state, State::WaitingForGuard);
    assert_eq!((world.count("armed"), world.count("end")), (1, 0));
    let report = world.step();
    assert_eq!(report.fault, Some(Fault::GuardSilent));
    assert_eq!(report.state, State::Backoff(Duration::from_secs(1)));
    assert_eq!(world.count("end"), 1);
    world.run(60);
    untouched(&world);
}

/// What seed 35821 of the long run showed: a restore is finished by FanGuard only if it was armed first.
#[test]
fn a_restore_waits_for_the_answer_to_armed() {
    let mut world = World::driving();
    let ours = world.chip.regs;
    world.restart();
    world.guard.answers_armed = false;
    world.clear_log();
    assert!(world.run(60).earlier_speeds);
    assert!(world.count("armed") > 1);
    untouched(&world);
    assert_eq!(world.chip.regs, ours);
    world.guard.answers_armed = true;
    assert!(!world.run(60).earlier_speeds);
    assert_eq!(world.guardian.state(), State::Driving);
}

/// FanGuard has put the BIOS values back, and the guardian finds the file busy for a moment. 100% on every fan would stay
/// until a restart.
#[test]
fn a_baseline_that_is_busy_for_a_moment_is_not_a_lost_one() {
    let mut world = World::driving();
    world.restart();
    world.chip.regs = bios();
    for header in CurveHeader::ALL {
        world.guardian.set_fan(header, FanSetting::Bios).unwrap();
    }
    world.clear_log();
    world.step();
    let saved = std::mem::replace(&mut world.store.baseline, Stored::Unreadable);
    world.run(2);
    world.store.baseline = saved;
    let report = world.run(5);
    assert_eq!((report.state, report.restart_needed), (State::ReadOnly(Reason::NoHeaders), false));
    untouched(&world);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_baseline_that_stays_unreadable_counts_as_lost_after_two_seconds() {
    let mut world = World::driving();
    world.restart();
    world.store.baseline = Stored::Unreadable;
    world.clear_log();
    assert!(!world.run(2).restart_needed);
    assert_eq!(world.count("start"), 0);
    let report = world.run(4);
    assert!(report.restart_needed);
    assert_eq!(world.chip.regs, [FULL; 7]);
    assert_eq!(world.store.baseline, Stored::Unreadable, "nothing is saved over it");
}

/// Found by the long run: a clock that went back made "two seconds" last until it had caught up, and nothing was handed
/// back. One that jumps ahead on every step mustn't start the wait again each time either.
#[test]
fn no_clock_makes_the_wait_for_the_baseline_longer() {
    for back in [true, false] {
        let mut world = World::driving();
        world.restart();
        world.now += Duration::from_secs(3600);
        world.store.baseline = Stored::Unreadable;
        for _ in 0..6 {
            world.step();
            if back { world.now -= Duration::from_secs(20) } else { world.now += Duration::from_secs(20) }
        }
        assert!(world.run(6).restart_needed);
        assert_eq!(world.chip.regs, [FULL; 7], "back: {back}");
    }
}

/// Each FanGuard that isn't ready in time would add its own two seconds.
#[test]
fn a_baseline_that_stays_unreadable_is_waited_for_once() {
    let mut world = World::driving();
    world.restart();
    world.store.baseline = Stored::Unreadable;
    (world.guard.gets_ready, world.guard.says_waiting) = (false, false);
    let mut starts = Vec::new();
    for second in 0..20 {
        let before = world.count("start");
        world.step();
        if world.count("start") > before {
            starts.push(second);
        }
    }
    // Two seconds for the file, five without a word, one of waiting.
    assert_eq!(starts[..2], [2, 8]);
}

/// The guardian was held up after it sent `armed`. FanGuard answered in time, and takes over by now.
#[test]
fn an_answer_to_armed_that_is_seen_three_seconds_late_does_not_count() {
    let mut restoring = World::driving();
    restoring.restart();
    restoring.run(2);
    let ours = restoring.chip.regs;
    for mut world in [armed_to_drive(), restoring] {
        world.clear_log();
        world.now += Duration::from_secs(2);
        assert_eq!(world.step().fault, Some(Fault::GuardSilent));
        assert_eq!(world.count("end"), 1);
        untouched(&world);
        assert_eq!(world.run(30).state, State::Driving);
    }
    assert_ne!(ours, bios());
}

/// Both files go between the `armed` of a restore and its answer.
#[test]
fn a_mark_is_saved_before_the_first_write_also_when_a_restore_armed_the_guard() {
    let mut world = World::driving();
    world.restart();
    world.run(2);
    (world.store.baseline, world.store.mark) = (Stored::Missing, Stored::Missing);
    world.clear_log();
    world.run(30);
    assert_eq!(world.guardian.state(), State::Driving);
    let log = world.log.borrow();
    let at = |what: &str| log.iter().position(|line| line.starts_with(what));
    assert!(at("save mark").is_some() && at("save mark") < at("write"), "{log:?}");
}

/// Armed to drive, and the answer hasn't been acted on.
fn armed_to_drive() -> World {
    let mut world = World::new(two_fans());
    world.run(2);
    assert_eq!((world.count("armed"), world.guardian.state()), (1, State::WaitingForGuard));
    world
}

#[test]
fn what_ends_the_wait_after_armed_releases_with_nothing_written() {
    let mut asleep = armed_to_drive();
    asleep.suspend();
    assert_eq!(asleep.guardian.state(), State::ReadOnly(Reason::Asleep));

    let mut stopped = armed_to_drive();
    assert!(stopped.stop());
    assert_eq!(stopped.count("stop"), 1);

    let mut blind = armed_to_drive();
    blind.gpu = None;
    assert!(matches!(blind.step().state, State::ReadOnly(Reason::NoReading(_))));

    for world in [&asleep, &stopped, &blind] {
        assert_eq!(world.count("released"), 1);
        untouched(world);
    }

    // A wake releases too, and arms again.
    let mut woken = armed_to_drive();
    woken.now += Duration::from_secs(3600);
    woken.step();
    assert_eq!(woken.count("released"), 1);
    untouched(&woken);
    assert_eq!(woken.run(3).state, State::Driving);
}

#[test]
fn the_times_are_when_armed_was_sent_and_when_the_tick_was_done() {
    let mut world = armed_to_drive();
    assert_eq!(world.guard.armed_at, Some(world.now));
    world.clear_log();
    world.step();
    assert_eq!(world.guard.beat_at, Some(world.now));
    let log = world.log.borrow();
    let last_write = log.iter().rposition(|line| line.starts_with("write")).unwrap();
    let time = log.iter().position(|line| line == "time").unwrap();
    assert!(last_write < time, "{log:?}");
}

/// Starts a FanGuard if none runs, and lets it end before it is ready.
fn lose_an_unready_guard(world: &mut World) -> bool {
    world.guard.gets_ready = false;
    while world.guardian.state() != State::WaitingForGuard {
        world.step();
    }
    world.guard.alive = false;
    world.step().guard_keeps_failing
}

#[test]
fn the_third_guard_in_a_row_that_never_got_ready_is_reported_and_a_ready_one_clears_it() {
    let mut world = World::new(two_fans());
    assert!(!lose_an_unready_guard(&mut world));
    assert!(!lose_an_unready_guard(&mut world));
    assert!(lose_an_unready_guard(&mut world));
    world.guard.gets_ready = true;
    assert!(!world.run(60).guard_keeps_failing);
    assert_eq!(world.guardian.state(), State::Driving);
    // Losing that one is no failure to get ready, and the count starts again.
    world.guard.alive = false;
    assert!(!world.step().guard_keeps_failing);
    assert!(!lose_an_unready_guard(&mut world));
    assert!(!lose_an_unready_guard(&mut world));
}

#[test]
fn guards_that_hang_or_wont_start_are_counted_too() {
    let mut hung = mute();
    let mut unstarted = World::new(two_fans());
    unstarted.guard.refuses_start = true;
    assert!(hung.run(60).guard_keeps_failing);
    assert!(unstarted.run(60).guard_keeps_failing);
}

#[test]
fn a_guard_that_cant_be_armed_or_started_means_no_writes() {
    for (refuses_armed, refuses_start) in [(true, false), (false, true)] {
        let mut world = World::new(two_fans());
        (world.guard.refuses_armed, world.guard.refuses_start) = (refuses_armed, refuses_start);
        world.run(80);
        untouched(&world);
    }
}

/// The waits after errors that a guardian without a chip makes in 200 seconds.
fn waits(world: &mut World) -> Vec<u64> {
    let mut waits = Vec::new();
    for _ in 0..200 {
        if let State::Backoff(wait) = world.step().state
            && waits.last() != Some(&wait.as_secs())
        {
            waits.push(wait.as_secs());
        }
    }
    waits
}

#[test]
fn the_wait_after_an_error_doubles_up_to_thirty_seconds() {
    let mut world = World::new(two_fans());
    world.chip.gone = true;
    assert_eq!(waits(&mut world), [1, 2, 4, 8, 16, 30]);
}

#[test]
fn the_wait_stays_short_while_an_earlier_runs_speeds_may_be_on_the_chip() {
    let mut world = World::driving();
    world.restart();
    world.chip.gone = true;
    assert_eq!(waits(&mut world), [1, 2, 4, 5]);

    // Handed back and then without a FanGuard: there is nothing to hurry for.
    let mut world = World::driving();
    (world.guard.alive, world.guard.refuses_start) = (false, true);
    assert_eq!(waits(&mut world), [1, 2, 4, 8, 16, 30]);
}

#[test]
fn a_clock_that_jumps_over_a_sleep_hands_back_and_arms_again() {
    let mut world = World::driving();
    world.clear_log();
    world.now += Duration::from_secs(8 * 3600);
    let report = world.step();
    assert_eq!(report.fault, Some(Fault::Woke));
    assert_eq!(world.count("released"), 1);
    assert_eq!(world.count("end"), 0, "nothing is killed");
    assert_eq!(world.run(3).state, State::Driving);
}

#[test]
fn sleep_hands_back_and_wake_arms_again() {
    let mut world = World::driving();
    world.suspend();
    assert_eq!(world.chip.regs, bios());
    assert_eq!(world.run(3).state, State::ReadOnly(Reason::Asleep));
    // The chip changes by itself over the sleep.
    world.chip.regs[1] = HeaderRegs { mode: 0, duty: 60 };
    world.guardian.resume();
    world.run(2);
    assert_eq!(world.chip.regs[1], bios()[1]);
    assert_eq!(world.run(3).state, State::Driving);
}

#[test]
fn stop_is_final_and_tells_the_guard_only_once_the_chip_is_confirmed() {
    let mut world = World::driving();
    world.chip.lose_mode = 0b100;
    world.clear_log();
    assert!(!world.stop());
    assert_eq!(world.count("stop"), 0);
    world.chip.heal();
    world.step();
    assert_eq!(world.count("stop"), 1);
    world.now += Duration::from_secs(3600);
    world.guardian.resume();
    world.suspend();
    assert_eq!(world.run(80).state, State::ReadOnly(Reason::Stopped));
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn giving_every_header_back_to_the_bios_hands_the_fans_back() {
    let mut world = World::driving();
    world.guardian.set_fan(CurveHeader::H3, FanSetting::Bios).unwrap();
    world.step();
    assert_eq!(world.chip.regs[2], bios()[2], "one header");
    assert_eq!(world.guardian.state(), State::Driving);
    world.guardian.set_fan(CurveHeader::H2, FanSetting::Bios).unwrap();
    assert_eq!(world.step().state, State::ReadOnly(Reason::NoHeaders));
    assert_eq!(world.chip.regs, bios());
    world.guardian.set_fan(CurveHeader::H2, two_fans().fans[1]).unwrap();
    assert_eq!(world.run(3).state, State::Driving);
}

#[test]
fn a_damaged_curve_or_stop_speed_runs_at_full_speed() {
    let mut settings = two_fans();
    settings.fans[1] = FanSetting::Damaged;
    settings.stops[2] = StopSpeed::Unreadable;
    let mut world = World::new(settings);
    world.run(60);
    assert_eq!((world.chip.regs[1], world.chip.regs[2]), (FULL, FULL));
    // Also after arming again.
    world.suspend();
    world.guardian.resume();
    world.run(60);
    assert_eq!(world.guardian.state(), State::Driving);
    assert_eq!((world.chip.regs[1], world.chip.regs[2]), (FULL, FULL));
}

#[test]
fn a_hot_or_missing_reading_is_full_speed_and_a_hung_reader_gets_no_beat() {
    let mut world = World::driving();
    world.cpu = Some(95.0);
    world.step();
    assert_eq!((world.chip.regs[1], world.chip.regs[2]), (FULL, FULL));
    world.cpu = None;
    let status = world.step().safety.unwrap();
    assert_eq!(status.full_speed, Some(FullSpeed::MissingReading));
    world.stale = true;
    world.clear_log();
    world.step();
    assert_eq!(world.count("beat"), 0);
    assert_eq!((world.chip.regs[1], world.chip.regs[2]), (FULL, FULL));
}

#[test]
fn a_processor_reading_that_is_not_there_is_a_failed_one() {
    // Left out of the list, or a reader that gave nothing: full speed, and still a beat, or the BIOS would take the fans.
    for silent in [false, true] {
        let mut world = World::driving();
        (world.cpu_left_out, world.silent) = (!silent, silent);
        world.clear_log();
        let status = world.step().safety.unwrap();
        assert_eq!(status.full_speed, Some(FullSpeed::MissingReading));
        assert_eq!(world.count("beat"), 1, "{silent}");
        assert_eq!((world.chip.regs[1], world.chip.regs[2]), (FULL, FULL));
    }
}

#[test]
fn a_curve_on_a_sensor_never_read_is_kept_and_named() {
    let mut world = World::new(two_fans());
    world.board_sensor = false;
    world.run(30);
    let on_board = FanSetting::Curve(FanSettings { source: Source::Board, ..FanSettings::default() });
    assert_eq!(world.guardian.set_fan(CurveHeader::H2, on_board), Err(NotArmed(SensorKind::Board)));
    assert_eq!(world.guardian.settings().fans[1], on_board);
    assert_eq!(world.step().state, State::Driving);
    assert_eq!((world.chip.regs[1], world.chip.regs[2]), (FULL, FULL));
    world.board_sensor = true;
    world.run(30);
    assert_eq!(world.chip.regs[2], IDLE);
    // Arming again without it is waited for, with the BIOS driving.
    world.suspend();
    world.guardian.resume();
    world.board_sensor = false;
    assert_eq!(world.run(5).state, State::ReadOnly(Reason::NoReading(SensorKind::Board)));
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_damaged_stop_speed_is_said_when_it_is_set() {
    for mut world in [World::new(two_fans()), World::driving()] {
        assert_eq!(world.guardian.set_stop_speed(CurveHeader::H2, StopSpeed::At(150.0)), Err(BadFloor));
        assert_eq!(world.guardian.set_stop_speed(CurveHeader::H2, StopSpeed::At(30.0)), Ok(()));
    }
}

#[test]
fn nothing_is_restored_before_our_guard_holds_the_owner_mutex() {
    let mut world = World::driving();
    let ours = world.chip.regs;
    world.restart();
    world.guard.gets_ready = false;
    world.clear_log();
    let report = world.run(80);
    untouched(&world);
    assert_eq!(world.chip.regs, ours);
    assert!(report.earlier_speeds, "the user must be told");
    world.guard.gets_ready = true;
    let report = world.run(40);
    assert!(!report.earlier_speeds);
    assert_eq!(report.state, State::Driving);
}

#[test]
fn a_stop_before_the_first_step_restores_an_earlier_runs_speeds_first() {
    let mut world = World::driving();
    world.restart();
    world.clear_log();
    assert!(!world.stop());
    assert_eq!(world.run(3).state, State::ReadOnly(Reason::Stopped));
    assert_eq!(world.chip.regs, bios());
    assert_eq!(world.count("stop"), 1);
    // Armed for the restore only: FanGuard finishes it if we hang between two of these writes.
    assert_eq!((world.count("armed"), world.count("released")), (1, 1));
    let log = world.log.borrow().clone();
    let at = |what: &str| log.iter().position(|line| line.starts_with(what));
    assert!(at("armed") < at("write") && at("write") < at("released"), "{log:?}");
    assert!(world.stop());
}

#[test]
fn a_chip_that_fanguard_handed_back_already_is_not_written_again() {
    let mut world = World::driving();
    world.restart();
    world.chip.regs = bios();
    world.clear_log();
    assert!(!world.stop());
    assert_eq!(world.run(2).state, State::ReadOnly(Reason::Stopped));
    assert_eq!((world.count("write"), world.count("armed"), world.count("released")), (0, 0, 0));
}

#[test]
fn a_fanguard_that_ends_before_it_is_ready_makes_the_guardian_look_again() {
    let mut world = World::driving();
    world.guard.alive = false;
    world.step();
    assert_eq!(world.chip.regs, bios(), "handed back");
    world.guard.gets_ready = false;
    while world.guardian.state() != State::WaitingForGuard {
        world.step();
    }
    // It wrote one header and died.
    world.chip.regs[2] = HeaderRegs { mode: 0, duty: 101 };
    world.guard.alive = false;
    world.guard.gets_ready = true;
    // Nothing that asks for a drive: the restore can't wait for a reading.
    world.cpu = None;
    world.run(10);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_sleep_before_the_first_step_still_restores() {
    for woken_first in [false, true] {
        let mut world = World::driving();
        world.restart();
        world.clear_log();
        world.suspend();
        if woken_first {
            world.guardian.resume();
            assert_eq!(world.run(5).state, State::Driving);
            assert_eq!((world.count("armed"), world.count("released")), (2, 1), "for the restore, and to drive");
        } else {
            assert_eq!(world.run(3).state, State::ReadOnly(Reason::Asleep));
            assert_eq!(world.chip.regs, bios());
            assert_eq!((world.count("armed"), world.count("released")), (1, 1));
        }
    }
}

#[test]
fn a_chip_that_cant_be_identified_at_start_is_reported_until_it_is_restored() {
    for gone in [true, false] {
        let mut world = World::driving();
        world.restart();
        world.chip.gone = gone;
        if !gone {
            world.chip.id = ChipId(0xFFFF);
        }
        world.clear_log();
        assert!(world.run(3).earlier_speeds);
        assert!(!world.stop(), "not done: something of ours may be there");
        world.run(40);
        untouched(&world);
        (world.chip.gone, world.chip.id) = (false, ChipId(0xD806));
        let report = world.run(80);
        assert_eq!(report.state, State::ReadOnly(Reason::Stopped));
        assert!(!report.earlier_speeds);
        assert_eq!(world.chip.regs, bios());
    }
}

#[test]
fn a_stop_does_not_wait_for_a_chip_that_never_had_our_speeds() {
    let mut world = World::new(two_fans());
    world.chip.gone = true;
    assert!(!world.stop(), "not looked yet");
    let report = world.step();
    assert_eq!(report.state, State::ReadOnly(Reason::Stopped));
    assert!(!report.earlier_speeds);

    let mut other_board = World::new(two_fans());
    other_board.board.push('2');
    assert!(!other_board.step().earlier_speeds);
    assert!(other_board.stop());
}

#[test]
fn a_save_that_fails_during_a_restore_is_reported_and_the_restore_goes_on() {
    let mut world = World::driving();
    world.restart();
    (world.store.mark, world.store.mark_fails) = (Stored::Missing, true);
    for _ in 0..3 {
        assert_eq!(world.step().fault, Some(Fault::SaveFailed));
    }
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_handback_that_is_not_done_is_reported_on_every_step() {
    let mut world = World::driving();
    world.chip.lose_mode = 0b10;
    world.suspend();
    assert_eq!(world.step().fault, Some(Fault::NotHandedBack));
    assert_eq!(world.step().fault, Some(Fault::NotHandedBack));
}

#[test]
fn a_bios_value_no_one_should_hand_back_is_named() {
    let mut world = World::new(two_fans());
    world.chip.regs[6] = HeaderRegs { mode: 4, duty: 0 };
    assert_eq!(world.step().state, State::ReadOnly(Reason::Files(Distrust::Pump)));
    untouched(&world);
}

/// The chip calls made by `what`.
fn calls(world: &mut World, what: impl FnOnce(&mut World)) -> u32 {
    let before = world.chip.calls;
    what(world);
    world.chip.calls - before
}

fn one_step(world: &mut World) {
    world.step();
}

#[test]
fn a_failing_handback_is_a_bounded_amount_of_work() {
    let mut world = World::driving();
    world.chip.unreadable = true;
    // The read that finds it, a look whether it is right already, then two rounds of 7 writes and a read, then 7 writes of 100%.
    assert_eq!(calls(&mut world, one_step), 25);
    assert_eq!(calls(&mut world, one_step), 24);

    // A guard that dies in the same step doesn't double it.
    let mut world = World::driving();
    world.chip.unreadable = true;
    world.guard.alive = false;
    assert_eq!(calls(&mut world, one_step), 24);
}

#[test]
fn a_taken_bus_lock_is_not_asked_for_again_and_again() {
    let mut world = World::driving();
    world.chip.busy = true;
    assert_eq!(calls(&mut world, World::suspend), 2);
    assert_eq!(calls(&mut world, one_step), 2);
    world.chip.busy = false;
    assert_eq!(world.step().state, State::ReadOnly(Reason::Asleep));
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn the_stop_speed_a_test_found_is_kept_for_the_next_arming() {
    let mut world = World::driving();
    // It turns at 40% (byte 102) and stands at 30%.
    world.stands_below = 100;
    world.guardian.start_test(CurveHeader::H2).unwrap();
    let done = (0..60).find_map(|_| match world.step().safety.map(|s| s.test) {
        Some(TestStatus::Done { header, .. }) => Some(header),
        _ => None,
    });
    assert_eq!(done, Some(CurveHeader::H2));
    assert_eq!(world.guardian.settings().stops[1], StopSpeed::At(40.0));
    world.suspend();
    world.guardian.resume();
    world.run(60);
    // 45%, five above where it stopped, though the curve asks for 39.5%.
    assert_eq!(world.chip.regs[1], HeaderRegs { mode: 0, duty: 115 });
}

#[test]
fn a_busy_bus_ends_a_fan_test() {
    let mut world = World::driving();
    world.guardian.start_test(CurveHeader::H2).unwrap();
    world.run(3);
    world.chip.busy = true;
    world.step();
    world.chip.busy = false;
    assert_eq!(world.step().safety.map(|s| s.test), Some(TestStatus::Idle));
}

#[test]
fn a_steady_minute_makes_the_next_wait_short_again() {
    let mut world = World::driving();
    for (steady, wait) in [(5, 1), (70, 2), (5, 1)] {
        world.chip.regs[2] = HeaderRegs { mode: 0, duty: 40 };
        assert_eq!(world.step().state, State::Backoff(Duration::from_secs(wait)));
        assert_eq!(world.run(steady).state, State::Driving);
    }
}

#[test]
fn a_pump_that_stops_is_warned_about() {
    let mut world = World::driving();
    world.pump_rpm = 0.0;
    let stalled: Vec<_> = (0..10).flat_map(|_| world.step().stalled).collect();
    assert_eq!(stalled, [FanId::Pump]);
}

/// Found by the random test. The wake needed both tries to hand back, and the same step then handed back once more,
/// because the baseline had been damaged in the meantime.
#[test]
fn a_wake_and_a_damaged_baseline_are_two_steps_of_work() {
    let mut world = World::driving();
    world.store.baseline = Stored::Bytes(b"{ broken".to_vec());
    world.chip.lose_next = 2;
    world.chip.lose_duty = 0b11_1011;
    world.now += Duration::from_secs(5);
    // Each step counts its own chip calls.
    world.step();
    assert!(safe(&world.chip.regs, &bios()), "handed back in the step of the wake");
    world.chip.heal();
    world.run(10);
    assert!(world.stop());
    assert!(safe(&world.chip.regs, &bios()), "{:?}", world.chip.regs);
}
