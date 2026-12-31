//! The guardian and FanGuard together against one pretend chip, for days of pretend time with random faults. Nothing here
//! touches hardware, a file, a pipe or a real clock.
//!
//! - `CS_LONG_RUN=2000` runs that many days, seeds 1 to 2000. Without it, a few.
//! - `CS_LONG_RUN_FIRST=10001` starts at that seed instead of 1, so that several machines can share a long run.
//! - `CS_LONG_RUN_SEED=17` runs that one day again.
//!
//! A day is stepped every 100 ms for a while after each event and once a second otherwise.

mod check;
mod events;
mod hardware;
mod pc;
mod processes;
mod rng;

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use self::hardware::Ms;
use self::pc::{Pc, Stats};

const HOUR: Ms = 3_600_000;
const DAY: Ms = 24 * HOUR;
/// Days in the usual tests.
const USUAL: u64 = 4;

/// Events come until `length`, then every fault ends and the service is stopped for good.
fn live(pc: &mut Pc, length: Ms) -> Result<(), String> {
    let mut next = pc.gap();
    while pc.now < length {
        if pc.now >= next {
            pc.event();
            next = pc.now + pc.gap();
        }
        pc.turn();
        pc.check()?;
    }
    pc.heal();
    pass(pc, 120_000)?;
    pc.note("the service is stopped for good");
    pc.slot.due = Ms::MAX;
    pc.ask_to_stop();
    pass(pc, 60_000)?;
    pc.all_back()
}

fn pass(pc: &mut Pc, ms: Ms) -> Result<(), String> {
    let end = pc.now + ms;
    while pc.now < end {
        pc.turn();
        pc.check()?;
    }
    Ok(())
}

impl Pc {
    fn heal(&mut self) {
        self.note("every fault ends");
        self.chip.faults = Default::default();
        self.sensors = Default::default();
        let disk = &mut self.disk;
        (disk.full, disk.folder_open, disk.foreign_owner) = (0, 0, 0);
        (disk.baseline_unreadable, disk.mark_unreadable) = (0, 0);
        let guards = &mut self.guards;
        (guards.start_broken, guards.unkillable) = (0, 0);
        // Not zero: a fan left wrong before now had the longer time.
        (guards.slow_start, guards.lag_until) = (guards.slow_start.min(self.now), guards.lag_until.min(self.now));
        for guard in &mut guards.list {
            guard.frozen = 0;
            guard.fuse.set(u32::MAX);
        }
        if let Some(service) = self.slot.service.as_mut() {
            service.frozen = 0;
            service.fuse.set(u32::MAX);
        }
        (self.no_boot_id, self.slot.extra) = (0, 0);
    }
}

fn message(panic: &(dyn Any + Send)) -> &str {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    text.or_else(|| panic.downcast_ref::<&str>().copied()).unwrap_or("a panic without words")
}

/// One run. A failure, also a panic in either crate, comes back with the seed and what led to it.
fn run(seed: u64, length: Ms) -> Result<Stats, String> {
    let mut pc = Pc::new(seed);
    let why = match catch_unwind(AssertUnwindSafe(|| live(&mut pc, length))) {
        Ok(Ok(())) => return Ok(pc.stats),
        Ok(Err(why)) => why,
        Err(panic) => message(panic.as_ref()).to_string(),
    };
    Err(format!(
        "seed {seed}: {why}\nagain: CS_LONG_RUN_SEED={seed} cargo test -p cs-guardian --test long_run days\n{}",
        pc.story()
    ))
}

fn asked(name: &str) -> Option<u64> {
    let text = std::env::var(name).ok()?;
    Some(text.trim().parse().unwrap_or_else(|_| panic!("{name} must be a number, not {text:?}")))
}

#[test]
fn days_of_random_faults_leave_no_fan_behind() {
    if let Some(seed) = asked("CS_LONG_RUN_SEED") {
        if let Err(story) = run(seed, DAY) {
            panic!("{story}");
        }
        return;
    }
    let days = asked("CS_LONG_RUN").unwrap_or(USUAL);
    let first = asked("CS_LONG_RUN_FIRST").unwrap_or(1);
    let (next, failed) = (AtomicU64::new(first), AtomicBool::new(false));
    let results = Mutex::new((Stats::default(), Vec::new()));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u64).min(days);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, Ordering::Relaxed);
                    if seed >= first + days || failed.load(Ordering::Relaxed) {
                        break;
                    }
                    let done = run(seed, DAY);
                    let mut results = results.lock().unwrap_or_else(PoisonError::into_inner);
                    match done {
                        Ok(stats) => {
                            results.0.driven += stats.driven;
                            results.0.takeovers += stats.takeovers;
                            results.0.events += stats.events;
                            results.0.sleeps += stats.sleeps;
                            results.0.reboots += stats.reboots;
                            for (longest, day) in results.0.longest.iter_mut().zip(stats.longest) {
                                *longest = day.max(*longest);
                            }
                        }
                        Err(story) => {
                            failed.store(true, Ordering::Relaxed);
                            results.1.push((seed, story));
                        }
                    }
                }
            });
        }
    });
    let (total, mut failures) = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    failures.sort();
    if let Some((_, story)) = failures.first() {
        panic!("{story}");
    }
    // A run that never drives, or never loses a guardian, would prove nothing.
    println!("{days} days from seed {first}: {total:?}");
    assert!(total.driven > days * 86_400 / 10, "driven too seldom: {total:?}");
    assert!(total.takeovers > 0 && total.sleeps > 0 && total.reboots > 0, "{total:?}");
}

// The days below were found wrong once. What a guardian and FanGuard do changes which random numbers are drawn when, so
// after a change to either, a seed's day may no longer hold what it showed. Each has a small test of its own as well.

/// A day the check once called wrong. The guardian hung at 1889.6 s while lines took 3.7 s: its last beat, sent at 1889.0 s,
/// came at 1892.7 s, and 3 s later FanGuard gave the fans back. They were slowed without a guardian for 6.0 s. Since lines
/// carry their time this is `a_beat_that_is_older_than_three_seconds_gives_no_more_time` in cs-fanguard.
#[test]
fn a_guardian_that_hangs_behind_a_late_beat() {
    if let Err(story) = run(7584, DAY) {
        panic!("{story}");
    }
}

/// A guardian that restored an earlier run's speeds without having armed FanGuard. One write was lost, it hung, and its fan
/// stayed on manual with nobody to finish it. Also `a_restore_waits_for_the_answer_to_armed`.
#[test]
fn a_guardian_that_hangs_while_it_restores() {
    if let Err(story) = run(35821, DAY) {
        panic!("{story}");
    }
}

/// The chip took no write for 7 minutes. When it did again, the guardian was in a wait of 30 s, its next FanGuard hung, and it
/// waited 30 s again, with a fan of an earlier run at 40%. Also `the_wait_stays_short_while_an_earlier_runs_speeds_may_be_on_the_chip`,
/// `a_guard_that_says_waiting_is_left_alone` and `a_chip_that_takes_no_writes_is_waited_for_aloud`.
#[test]
fn a_guardian_that_waits_while_a_fan_is_left_slow() {
    if let Err(story) = run(45364, DAY) {
        panic!("{story}");
    }
}

/// A FanGuard died in its first handback, with one write lost. The guardian took the chip for handed back, and without a CPU
/// reading it never looked again.
#[test]
fn a_fanguard_that_dies_before_it_is_ready() {
    if let Err(story) = run(66278, DAY) {
        panic!("{story}");
    }
}

#[test]
fn an_hour_with_nothing_wrong_is_driven_and_nobody_takes_over() {
    let mut pc = Pc::new(1);
    assert_eq!(pass(&mut pc, HOUR), Ok(()), "{}", pc.story());
    assert!(pc.stats.driven > 3_590, "{:?}\n{}", pc.stats, pc.story());
    assert_eq!(pc.stats.takeovers, 0, "{}", pc.story());
}

#[test]
fn the_check_notices_a_fan_left_slow() {
    let mut pc = Pc::new(1);
    assert_eq!(pass(&mut pc, 60_000), Ok(()), "{}", pc.story());
    // A FanGuard with a fault of its own: it believes it writes, and nothing lands.
    pc.deaf_guard = true;
    pc.slot.due = Ms::MAX;
    pc.kill_service("the guardian is killed");
    let found = pass(&mut pc, 60_000);
    assert!(found.as_ref().is_err_and(|why| why.contains("has been wrong")), "{found:?}\n{}", pc.story());
}

#[test]
fn a_seed_gives_the_same_run_again() {
    let again = |seed| {
        let mut pc = Pc::new(seed);
        let done = live(&mut pc, HOUR);
        (done, pc.stats, pc.story())
    };
    assert_eq!(again(7), again(7));
}
