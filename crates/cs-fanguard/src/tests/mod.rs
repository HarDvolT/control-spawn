mod pretend;
mod props;

use std::time::Duration;

use cs_hw_nct67xx::{ChipId, Distrust, Folder, HeaderRegs, NotVerified, Owner};

use crate::{Cause, Claim, Report, State, Stored, Trouble};
use pretend::{FULL, SLOW, World, baseline_bytes, bios};

/// Steps until the state is `Done`, a minute at most.
fn finish(world: &mut World) -> Report {
    for _ in 0..600 {
        let report = world.step();
        if report.state == State::Done {
            return report;
        }
    }
    panic!("never done: {:?}", world.watchdog);
}

#[test]
fn ready_once_the_mutex_and_the_baseline_are_held_and_nothing_is_written_over_a_good_chip() {
    let mut world = World::new();
    let report = world.step();
    assert_eq!((report.state, report.cause, report.trouble), (State::Watching, None, None));
    assert_eq!(world.pipe.said, ["ready"]);
    assert_eq!(world.chip.writes, [0; 0]);
}

#[test]
fn a_taken_or_refused_mutex_means_no_ready_and_no_write() {
    for (claim, why) in [(Claim::Held, Trouble::OwnerHeld), (Claim::Refused, Trouble::OwnerRefused)] {
        let mut world = World::new();
        world.owner.claim = claim;
        world.drive();
        for _ in 0..600 {
            assert_eq!(world.step().trouble, Some(why));
        }
        assert!(!world.said_ready() && world.chip.writes.is_empty());
        // The old holder let go.
        world.owner.claim = Claim::Ours;
        world.step();
        assert!(world.said_ready() && world.safe());
    }
}

#[test]
fn an_abandoned_mutex_is_ours_and_old_speeds_go_before_ready() {
    let mut world = World::new();
    world.owner.claim = Claim::Abandoned;
    world.drive();
    world.step();
    assert!(world.said_ready());
    assert_eq!(world.chip.regs, bios());
    assert_eq!(world.chip.writes, [7, 6, 5, 4, 3, 2, 1], "the pump first");
}

#[test]
fn a_guardian_that_goes_while_another_program_owns_the_fans_leaves_them_alone() {
    let mut world = World::new();
    world.owner.claim = Claim::Held;
    world.step();
    world.drive();
    world.pipe.closed = true;
    finish(&mut world);
    assert!(world.chip.writes.is_empty());
}

#[test]
fn no_baseline_means_no_ready_until_there_is_one() {
    let mut world = World::new();
    world.store.0.baseline = Stored::Missing;
    world.store.0.mark = Stored::Missing;
    assert_eq!(world.run(20).trouble, Some(Trouble::NoBaseline(Distrust::Missing)));
    assert!(!world.said_ready() && world.chip.writes.is_empty());
    world.store.0.baseline = Stored::Bytes(baseline_bytes(&bios()));
    world.step();
    assert!(world.said_ready());
}

#[test]
fn a_lost_baseline_means_full_speed() {
    let damage: [fn(&mut World); 4] = [
        |w| w.store.0.baseline = Stored::Bytes(b"{ broken".to_vec()),
        |w| w.store.0.baseline = Stored::Missing,
        |w| w.store.0.baseline_owner = Owner::Other,
        |w| w.store.0.folder = Folder::Open,
    ];
    for damage in damage {
        let mut world = World::new();
        damage(&mut world);
        world.step();
        assert!(world.said_ready());
        assert_eq!(world.chip.regs, [FULL; 7]);
    }
}

#[test]
fn a_fixed_slow_pump_in_the_file_is_written_as_full() {
    let mut world = World::new();
    let mut saved = bios();
    saved[6] = HeaderRegs { mode: 0, duty: 100 };
    world.store.0.baseline = Stored::Bytes(baseline_bytes(&saved));
    world.chip.regs[6] = saved[6];
    world.step();
    assert_eq!(world.chip.regs[6], FULL);
}

#[test]
fn the_files_are_loaded_once() {
    let mut world = World::armed();
    world.store.0.baseline = Stored::Bytes(b"{ broken".to_vec());
    world.store.0.mark = Stored::Missing;
    world.pipe.closed = true;
    finish(&mut world);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn every_beat_is_answered_and_a_beating_guardian_is_left_alone() {
    let mut world = World::armed();
    for _ in 0..60 {
        world.send_beat();
        world.run(10);
    }
    assert_eq!(world.watchdog.state(), State::Armed);
    assert_eq!((world.process.kills, world.chip.writes.len()), (0, 0));
    let answers: Vec<String> = (1..=60).map(|n| format!("beat {n}")).collect();
    assert_eq!(world.pipe.said[..2], ["ready", "armed"]);
    assert_eq!(world.pipe.said[2..], answers);
}

#[test]
fn three_seconds_without_a_beat_ends_the_guardian_and_hands_back() {
    let mut world = World::armed();
    world.send_beat();
    world.step();
    let report = world.run(29);
    assert_eq!((report.state, world.process.kills), (State::Armed, 0));
    let report = world.step();
    assert_eq!((report.state, report.cause), (State::Done, Some(Cause::Silent)));
    assert!(world.process.ended);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn the_three_seconds_start_at_armed() {
    let mut world = World::armed();
    assert_eq!(world.run(28).state, State::Armed);
    assert_eq!(world.run(3).cause, Some(Cause::Silent));
}

#[test]
fn a_guardian_that_isnt_armed_may_be_silent_for_ever() {
    let mut world = World::ready();
    assert_eq!(world.run(36_000).state, State::Watching);
    assert_eq!((world.process.kills, world.chip.writes.len()), (0, 0));
}

#[test]
fn a_guardian_that_wont_end_gets_a_second_and_is_overruled() {
    let mut world = World::armed();
    world.process.unkillable = true;
    world.run(30);
    assert!(world.process.kills > 0);
    world.run(9);
    assert!(world.chip.writes.is_empty(), "it may still be writing");
    world.run(2);
    assert_eq!(world.chip.regs, bios());
    // Not done while it lives, and what it writes is taken back.
    world.drive();
    assert_eq!(world.step().state, State::HandingBack);
    assert_eq!(world.chip.regs, bios());
    world.process.unkillable = false;
    assert_eq!(world.step().state, State::Done);
}

#[test]
fn a_closed_pipe_or_an_ended_process_hands_back_at_once() {
    type Way = (fn(&mut World), Cause);
    let ways: [Way; 2] = [(|w| w.pipe.closed = true, Cause::PipeClosed), (|w| w.process.ended = true, Cause::GuardianEnded)];
    for (gone, cause) in ways {
        for mut world in [World::ready(), World::armed()] {
            world.drive();
            gone(&mut world);
            let report = world.step();
            assert_eq!((report.state, report.cause), (State::Done, Some(cause)));
            assert_eq!(world.chip.regs, bios());
        }
    }
}

#[test]
fn a_guardian_that_dies_before_the_first_step_still_gets_the_chip_put_back() {
    let mut world = World::new();
    world.drive();
    world.pipe.closed = true;
    assert_eq!(world.step().state, State::Done);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn nonsense_and_words_out_of_turn_end_the_guardian() {
    type Case = (fn() -> World, &'static [&'static str]);
    let cases: [Case; 10] = [
        (World::new, &["armed {t}"]),
        (World::ready, &["beat 1 {t}"]),
        (World::ready, &["released"]),
        (World::ready, &["hello"]),
        (World::armed, &["armed {t}"]),
        (World::armed, &["beat 5 {t}", "beat 5 {t}"]),
        (World::armed, &["beat 5 {t}", "beat 4 {t}"]),
        (World::armed, &["stop"]),
        (World::armed, &["released", "beat 1 {t}"]),
        (World::armed, &["released", "released"]),
    ];
    for (start, lines) in cases {
        let mut world = start();
        for line in lines {
            world.send(line);
        }
        let report = world.step();
        assert_eq!(report.cause, Some(Cause::Nonsense), "{lines:?}");
        assert!(world.process.ended, "{lines:?}");
        assert_eq!(finish(&mut world).state, State::Done);
        assert!(world.safe(), "{lines:?}");
    }
}

#[test]
fn a_late_guardian_cant_talk_it_out_of_handing_back() {
    let mut world = World::armed();
    world.process.unkillable = true;
    world.run(31);
    assert_eq!(world.watchdog.state(), State::HandingBack);
    let said = world.pipe.said.len();
    for line in ["released", "armed {t}", "beat 9 {t}", "stop"] {
        world.send(line);
        assert_eq!(world.step().state, State::HandingBack, "{line}");
    }
    world.run(20);
    assert_eq!(world.chip.regs, bios());
    assert_eq!(world.pipe.said.len(), said, "no beat is answered any more");
}

#[test]
fn released_and_read_back_ends_the_counting() {
    let mut world = World::armed();
    world.chip.regs = bios();
    world.send("released");
    assert_eq!(world.step().state, State::Watching);
    assert_eq!(world.run(600).state, State::Watching);
    // And it may arm again.
    world.send_armed();
    assert_eq!(world.step().state, State::Armed);
}

#[test]
fn full_speed_is_as_good_as_the_bios_after_released() {
    let mut world = World::armed();
    world.chip.regs = [FULL; 7];
    world.send("released");
    assert_eq!(world.step().state, State::Watching);
}

#[test]
fn released_over_a_chip_that_is_still_driven_is_not_believed() {
    let mut world = World::armed();
    world.send("released");
    assert_eq!(world.step().state, State::Armed, "one look isn't enough");
    let report = world.step();
    assert_eq!(report.cause, Some(Cause::NotReleased));
    finish(&mut world);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn armed_again_before_the_second_look_is_no_false_release() {
    let mut world = World::armed();
    // The chip reads as driven, and the `armed` that follows arrives a step later.
    world.send("released");
    world.step();
    world.send_armed();
    let report = world.step();
    assert_eq!((report.state, report.cause), (State::Armed, None));
}

#[test]
fn released_on_a_chip_that_cant_be_read_is_not_believed_for_ever() {
    let mut world = World::armed();
    world.chip.regs = bios();
    world.chip.unreadable = true;
    world.send("released");
    assert_eq!(world.step().trouble, Some(Trouble::ChipUnreachable));
    let report = world.run(40);
    assert_eq!((report.state, report.cause), (State::HandingBack, Some(Cause::Silent)));
}

#[test]
fn stop_checks_the_chip_and_leaves_without_killing() {
    for drifted in [false, true] {
        let mut world = World::armed();
        world.chip.regs = bios();
        if drifted {
            world.chip.regs[3] = SLOW;
        }
        world.send("released");
        world.send("stop");
        world.pipe.closed = true;
        let report = world.step();
        assert_eq!((report.state, report.cause), (State::Done, None));
        assert_eq!(world.process.kills, 0);
        assert_eq!(world.chip.regs, bios());
        assert_eq!(world.chip.writes.is_empty(), !drifted);
    }
}

#[test]
fn stop_keeps_trying_until_the_chip_reads_right() {
    let mut world = World::ready();
    world.drive();
    world.chip.busy = true;
    world.send("stop");
    assert_eq!(world.run(100).state, State::HandingBack);
    world.chip.busy = false;
    assert_eq!(world.step().state, State::Done);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn words_after_stop_end_the_guardian() {
    let mut world = World::ready();
    world.chip.busy = true;
    world.send("stop");
    world.step();
    world.send_armed();
    assert_eq!(world.step().cause, Some(Cause::Nonsense));
    assert!(world.process.ended);
}

#[test]
fn a_sleep_after_released_is_nothing() {
    let mut world = World::armed();
    world.chip.regs = bios();
    world.send("released");
    world.step();
    world.sleep(8 * 3600);
    assert_eq!(world.run(100).state, State::Watching);
    assert_eq!(world.process.kills, 0);
}

#[test]
fn a_guardian_that_hands_back_on_waking_is_not_killed() {
    let mut world = World::armed();
    world.send_beat();
    world.step();
    world.sleep(8 * 3600);
    world.run(10);
    world.chip.regs = bios();
    world.send("released");
    world.step();
    world.send_armed();
    world.step();
    for _ in 0..10 {
        world.send_beat();
        world.run(10);
    }
    assert_eq!((world.watchdog.state(), world.process.kills), (State::Armed, 0));
}

#[test]
fn a_guardian_that_drives_on_through_a_sleep_is_taken_over_despite_its_beats() {
    let mut world = World::armed();
    world.sleep(8 * 3600);
    for _ in 0..30 {
        world.send_beat();
        assert_eq!(world.step().cause, None);
    }
    world.send_beat();
    assert_eq!(world.step().cause, Some(Cause::Slept));
    finish(&mut world);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_sleep_too_short_for_the_guardian_to_notice_asks_nothing_of_it() {
    let mut world = World::armed();
    world.sleep(5);
    for _ in 0..10 {
        world.send_beat();
        world.run(10);
    }
    assert_eq!(world.process.kills, 0);
}

#[test]
fn a_guardian_that_hangs_over_a_sleep_is_taken_over_after_waking() {
    let mut world = World::armed();
    world.run(20);
    world.sleep(8 * 3600);
    assert_eq!(world.run(9).cause, None, "waking isn't a hang");
    assert_eq!(world.run(2).cause, Some(Cause::Silent));
}

#[test]
fn a_clock_that_jumps_is_no_missed_beat() {
    let mut world = World::armed();
    // Both clocks, as when we stood still ourselves.
    world.clock.awake += Duration::from_secs(8 * 3600);
    world.clock.total += Duration::from_secs(8 * 3600);
    let report = world.step_now();
    assert_eq!((report.state, report.cause), (State::Armed, None));
    world.send_beat();
    assert_eq!(world.run(20).cause, None);
}

#[test]
fn a_write_that_is_lost_once_is_written_again() {
    let mut world = World::armed();
    world.chip.lose_next = 7;
    world.pipe.closed = true;
    assert_eq!(world.step().state, State::Done);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_header_that_wont_take_its_bios_value_goes_to_full_and_is_tried_without_end() {
    let mut world = World::armed();
    // Header 2 keeps its manual mode, so its BIOS curve can't be set.
    world.chip.lose_mode = 0b10;
    world.pipe.closed = true;
    assert_eq!(world.step().trouble, Some(Trouble::NotHandedBack));
    assert_eq!(world.chip.regs[1], FULL);
    assert_eq!(world.run(600).state, State::HandingBack);
    assert!(world.safe());
    world.chip.heal();
    assert_eq!(world.step().state, State::Done);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_chip_that_cant_be_read_is_written_and_then_set_to_full() {
    let mut world = World::armed();
    world.chip.unreadable = true;
    world.pipe.closed = true;
    assert_eq!(world.step().state, State::HandingBack);
    assert_eq!(world.chip.regs, [FULL; 7]);
}

#[test]
fn a_taken_bus_lock_means_no_write_and_the_mutex_is_kept() {
    let mut world = World::armed();
    world.chip.busy = true;
    world.pipe.closed = true;
    for _ in 0..100 {
        let report = world.step();
        assert_eq!((report.state, report.trouble), (State::HandingBack, Some(Trouble::BusBusy)));
    }
    assert!(world.chip.writes.is_empty());
    world.chip.busy = false;
    assert_eq!(world.step().state, State::Done);
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn another_boards_chip_is_never_written() {
    let mut world = World::on("ROG STRIX B850-G GAMING WIFI");
    assert_eq!(world.run(20).trouble, Some(Trouble::NotVerified(NotVerified::Board)));
    assert!(!world.said_ready());
    world.drive();
    world.pipe.closed = true;
    finish(&mut world);
    assert!(world.chip.writes.is_empty());
}

#[test]
fn a_chip_that_answers_as_another_is_not_written_and_is_asked_again() {
    // Both before the files were loaded and after.
    for mut world in [World::new(), World::armed()] {
        world.drive();
        world.chip.id = ChipId(0xFFFF);
        world.pipe.closed = true;
        assert_eq!(world.run(50).trouble, Some(Trouble::NotVerified(NotVerified::Chip)));
        assert_eq!(world.watchdog.state(), State::HandingBack);
        assert!(world.chip.writes.is_empty());
        world.chip.heal();
        finish(&mut world);
        assert_eq!(world.chip.regs, bios());
    }
}

#[test]
fn a_chip_that_is_gone_is_given_up_only_when_nothing_was_ever_written() {
    for wrote in [false, true] {
        let mut world = World::new();
        world.chip.gone = true;
        if !wrote {
            world.store.0.baseline = Stored::Missing;
            world.store.0.mark = Stored::Missing;
        }
        world.pipe.closed = true;
        let report = world.run(100);
        assert_eq!(report.state, if wrote { State::HandingBack } else { State::Done });
    }
}

/// A beat stamped so long before the step that reads it, as behind a late pipe.
fn late_beat(world: &mut World, number: u64, ago: u128) {
    let line = format!("beat {number} {}", world.stamp() - ago);
    world.send(&line);
}

#[test]
fn a_line_counts_from_when_it_was_sent() {
    let mut world = World::armed();
    world.run(25);
    late_beat(&mut world, 1, 2_000);
    // 2 s old when read, so 1 s is left.
    assert_eq!(world.step().cause, None);
    assert_eq!(world.run(9).cause, None);
    assert_eq!(world.step().cause, Some(Cause::Silent));
}

/// What seed 7584 of the long run showed: the last beat came 3.7 s late, and the 3 s started again when it did.
#[test]
fn a_beat_that_is_older_than_three_seconds_gives_no_more_time() {
    let mut world = World::armed();
    world.run(28);
    late_beat(&mut world, 1, 2_900);
    assert_eq!(world.step().cause, None, "2.9 s old");
    assert_eq!(world.step().cause, Some(Cause::Silent));

    let mut world = World::armed();
    world.run(20);
    // Stamped before the `armed` that was read: a clock that goes back.
    late_beat(&mut world, 1, 3_700);
    assert_eq!(world.step().cause, Some(Cause::Nonsense));
}

#[test]
fn an_armed_that_is_too_old_is_not_answered() {
    for (ago, answered) in [(2_900, true), (3_000, false)] {
        let mut world = World::ready();
        let line = format!("armed {}", world.stamp() - ago);
        world.send(&line);
        let report = world.step();
        assert_eq!(world.said("armed"), usize::from(answered), "{ago}");
        assert_eq!(report.cause, (!answered).then_some(Cause::Silent), "{ago}");
    }
}

#[test]
fn a_time_ahead_of_ours_or_going_back_is_nonsense() {
    // A step ahead counts as now: the 3 s start at the step that reads it.
    let mut world = World::armed();
    let line = format!("beat 1 {}", world.stamp() + 1_000);
    world.send(&line);
    assert_eq!(world.step().cause, None);
    assert_eq!(world.run(29).cause, None);
    assert_eq!(world.step().cause, Some(Cause::Silent));

    let mut world = World::armed();
    let line = format!("beat 1 {}", world.stamp() + 1_001);
    world.send(&line);
    assert_eq!(world.step().cause, Some(Cause::Nonsense));

    let mut world = World::armed();
    let at = world.stamp();
    for (number, at, cause) in [(1, at, None), (2, at, None), (3, at - 1, Some(Cause::Nonsense))] {
        world.send(&format!("beat {number} {at}"));
        assert_eq!(world.step().cause, cause, "{number}");
    }

    // Also from one arming to the next.
    let mut world = World::armed();
    world.send_beat();
    world.step();
    world.chip.regs = bios();
    world.send("released");
    world.step();
    world.send("armed 1");
    assert_eq!(world.step().cause, Some(Cause::Nonsense));
}

#[test]
fn a_beat_sent_before_a_sleep_and_read_after_it_is_no_hang() {
    let mut world = World::armed();
    world.send_beat();
    world.sleep(8 * 3600);
    assert_eq!(world.step().cause, None);
    assert_eq!(world.run(10).cause, None);
}

#[test]
fn waiting_is_said_about_once_a_second_until_ready() {
    let mut world = World::new();
    world.owner.claim = Claim::Held;
    world.step();
    assert_eq!(world.pipe.said, ["waiting"], "at once");
    world.run(100);
    assert!((10..=12).contains(&world.said("waiting")), "{:?}", world.pipe.said);
    world.owner.claim = Claim::Ours;
    world.step();
    let waits = world.said("waiting");
    world.run(100);
    assert_eq!((world.said("ready"), world.said("waiting")), (1, waits));
}

#[test]
fn a_chip_that_takes_no_writes_is_waited_for_aloud() {
    let mut world = World::new();
    world.drive();
    world.chip.busy = true;
    world.run(100);
    assert!(!world.said_ready() && world.said("waiting") >= 10);
    world.chip.busy = false;
    world.step();
    assert!(world.said_ready() && world.safe());
}

#[test]
fn a_baseline_that_cant_be_read_for_a_moment_is_not_lost() {
    let mut world = World::new();
    world.drive();
    world.store.0.baseline = Stored::Unreadable;
    assert_eq!(world.run(20).trouble, Some(Trouble::BaselineUnreadable));
    assert!(!world.said_ready() && world.chip.writes.is_empty());
    world.store.0.baseline = Stored::Bytes(baseline_bytes(&bios()));
    world.step();
    assert!(world.said_ready());
    assert_eq!(world.chip.regs, bios());
}

#[test]
fn a_baseline_that_stays_unreadable_for_two_seconds_is_lost() {
    let mut world = World::new();
    world.store.0.baseline = Stored::Unreadable;
    assert_eq!(world.run(20).trouble, Some(Trouble::BaselineUnreadable));
    assert!(world.chip.writes.is_empty());
    world.step();
    assert!(world.said_ready());
    assert_eq!(world.chip.regs, [FULL; 7]);
}

#[test]
fn a_guardian_that_dies_while_the_baseline_is_unreadable_still_gets_the_chip_put_back() {
    let mut world = World::new();
    world.drive();
    world.store.0.baseline = Stored::Unreadable;
    world.pipe.closed = true;
    assert_eq!(world.run(10).state, State::HandingBack);
    assert!(world.chip.writes.is_empty());
    finish(&mut world);
    assert_eq!(world.chip.regs, [FULL; 7]);
}

#[test]
fn nothing_is_written_while_todays_service_runs() {
    let mut world = World::new();
    world.old_service.running = true;
    world.drive();
    assert_eq!(world.run(100).trouble, Some(Trouble::OldServiceRuns));
    assert!(!world.said_ready() && world.chip.writes.is_empty());
    world.old_service.running = false;
    world.step();
    assert!(world.said_ready() && world.safe());
}

#[test]
fn a_guardian_that_goes_while_todays_service_runs_leaves_the_fans_alone() {
    type Gone = fn(&mut World);
    let ways: [Gone; 3] = [|w| w.pipe.closed = true, |w| w.process.ended = true, |w| w.send("stop")];
    for gone in ways {
        let mut world = World::new();
        world.old_service.running = true;
        world.drive();
        gone(&mut world);
        finish(&mut world);
        assert!(world.chip.writes.is_empty());
    }
}

#[test]
fn done_does_nothing_more() {
    let mut world = World::armed();
    world.pipe.closed = true;
    finish(&mut world);
    world.drive();
    let calls = world.chip.calls;
    world.run(100);
    assert_eq!(world.chip.calls, calls);
}
