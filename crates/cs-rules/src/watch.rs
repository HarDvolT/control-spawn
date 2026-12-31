//! Watches one trigger: is it true now, and since when.

use std::time::Duration;

use cs_model::control::Moment;
use cs_model::rules::{TimeOfDay, find_game};

use crate::engine::Facts;
use crate::rule::{TimeText, When, program_name};

const MINUTES_A_DAY: u64 = 24 * 60;
/// A PC that wakes up at 8:00 must not do what was planned for 23:00.
const LATE_BY: u64 = 5;
/// A gap this long between two readings proves nothing about the time between them.
const GAP: Duration = Duration::from_secs(60);
/// Without a reading for this long, nobody can say that it's still over the limit.
const LOST_AFTER: Duration = Duration::from_secs(5 * 60);
/// A reading that dips under its limit for a moment doesn't end the rule. Otherwise lamps would flicker.
const CALM_FOR: Duration = Duration::from_secs(60);

/// The user's own date and time. The day keeps a daily rule from running twice when the clock is set back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClock {
    day: u32,
    minute: u16,
}

impl LocalClock {
    /// `day` counts up by one each day. Where it starts doesn't matter.
    pub fn new(day: u32, hour: u8, minute: u8) -> Option<Self> {
        TimeOfDay::new(hour, minute).map(|_| Self { day, minute: u16::from(hour) * 60 + u16::from(minute) })
    }
    fn total(self) -> u64 {
        u64::from(self.day) * MINUTES_A_DAY + u64::from(self.minute)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Signal {
    /// The trigger began just now.
    Began,
    /// It was already true when we first looked, for example after a restart.
    WasTrue,
    Ended,
    /// The reading has been missing too long.
    Lost,
    Same,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Watch {
    pub was: Option<bool>,
    pub done_on: Option<u32>,
    timer: Timer,
}

impl Watch {
    pub fn look(&mut self, when: &When, facts: &Facts, last_clock: Option<LocalClock>) -> Signal {
        let is = match when {
            When::Time(at) => return self.time(*at, facts.clock, last_clock),
            When::Device(e) => return if facts.events.contains(e) { Signal::Began } else { Signal::Same },
            When::PcLocked => facts.locked,
            When::GameRuns => facts.programs.map(|p| find_game(p, facts.extra_games).is_some()),
            When::ProgramRuns(name) => facts.programs.map(|p| runs(p, program_name(name))),
            When::ReadingOver { reading, limit, minutes, .. } => {
                let value = facts.readings.get(reading).copied().filter(|v| v.is_finite());
                let needed = Duration::from_secs(u64::from(*minutes) * 60);
                let was = self.was == Some(true);
                match self.timer.look(value.map(|v| v > *limit), was, needed, facts.now) {
                    Some(is) => Some(is),
                    None if was => {
                        self.was = Some(false);
                        return Signal::Lost;
                    }
                    None => Some(false),
                }
            }
        };
        // Unknown is not "no": a list of programs that didn't arrive doesn't end a game.
        let Some(is) = is else { return Signal::Same };
        match (self.was.replace(is), is) {
            (Some(false), true) => Signal::Began,
            (None, true) => Signal::WasTrue,
            (Some(true), false) => Signal::Ended,
            _ => Signal::Same,
        }
    }

    fn time(&mut self, at: TimeText, now: LocalClock, last: Option<LocalClock>) -> Signal {
        let Some(last) = last else { return Signal::Same };
        // Shortly after midnight, 23:59 still belongs to yesterday.
        for day in [Some(now.day), now.day.checked_sub(1)].into_iter().flatten() {
            let due = u64::from(day) * MINUTES_A_DAY + u64::from(at.minutes());
            let passed = last.total() < due && due <= now.total() && now.total() - due <= LATE_BY;
            if passed && self.done_on != Some(day) {
                self.done_on = Some(day);
                return Signal::Began;
            }
        }
        Signal::Same
    }
}

/// `find_game` also finds every installed game, so its answer must be the program we asked about.
fn runs(programs: &[String], wanted: &str) -> bool {
    let list = [format!("{wanted}.exe")];
    programs.iter().any(|p| find_game([p], &list).is_some_and(|found| found.to_lowercase() == wanted.to_lowercase()))
}

/// Counts only time that readings prove. A missing reading stops the count and doesn't clear it, until it is lost.
#[derive(Debug, Clone, Default)]
struct Timer {
    /// The newest real reading: when, and if it was over.
    last: Option<(Moment, bool)>,
    over: Duration,
    calm: Duration,
    /// When readings stopped.
    missing: Option<Moment>,
}

impl Timer {
    /// Is the trigger true? `None` when the reading is lost.
    fn look(&mut self, over: Option<bool>, was: bool, needed: Duration, now: Moment) -> Option<bool> {
        let Some(over) = over else {
            let since = *self.missing.get_or_insert(now);
            // The time next to a hole isn't proven either.
            self.last = None;
            if now.saturating_sub(since) < LOST_AFTER {
                return Some(was);
            }
            *self = Self { missing: self.missing, ..Self::default() };
            return None;
        };
        self.missing = None;
        let step = match self.last {
            Some((at, before)) if before == over => now.saturating_sub(at),
            _ => Duration::ZERO,
        };
        if step > GAP {
            (self.over, self.calm) = (Duration::ZERO, Duration::ZERO);
        } else if over {
            (self.over, self.calm) = (self.over.saturating_add(step), Duration::ZERO);
        } else {
            (self.over, self.calm) = (Duration::ZERO, self.calm.saturating_add(step));
        }
        self.last = Some((now, over));
        Some(if was { over || self.calm < CALM_FOR } else { self.over >= needed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32, hour: u8, minute: u8) -> LocalClock {
        LocalClock::new(day, hour, minute).unwrap()
    }
    /// Which steps start a rule for this time of day.
    fn starts(time: &str, clocks: &[LocalClock]) -> Vec<usize> {
        let (mut w, mut last, mut hits) = (Watch::default(), None, vec![]);
        for (i, now) in clocks.iter().enumerate() {
            if w.time(time.parse().unwrap(), *now, last) == Signal::Began {
                hits.push(i);
            }
            last = Some(*now);
        }
        hits
    }

    #[test]
    fn a_time_comes_once_a_day() {
        assert_eq!(
            starts("23:00", &[at(5, 22, 59), at(5, 23, 0), at(5, 23, 0), at(5, 23, 1), at(6, 22, 59), at(6, 23, 0)]),
            [1, 5]
        );
        assert!(starts("23:00", &[at(5, 23, 0), at(5, 23, 1)]).is_empty(), "the app started at that very minute");
        assert_eq!(starts("23:59", &[at(5, 23, 58), at(6, 0, 1)]), [1], "a slow check over midnight");
        assert_eq!(starts("0:00", &[at(5, 23, 59), at(6, 0, 0)]), [1]);
    }

    #[test]
    fn a_clock_that_jumps_does_not_confuse_it() {
        assert!(starts("23:00", &[at(5, 22, 50), at(6, 8, 0)]).is_empty(), "the PC slept past it");
        assert_eq!(starts("2:30", &[at(5, 2, 29), at(5, 2, 30), at(5, 2, 59), at(5, 2, 0), at(5, 2, 30)]), [1], "winter time");
        assert!(starts("2:30", &[at(5, 1, 59), at(5, 3, 0)]).is_empty(), "summer time skips this one");
        assert!(starts("12:00", &[at(5, 13, 0), at(5, 11, 0)]).is_empty(), "going back passes nothing");
        assert_eq!(starts("23:59", &[at(0, 0, 0), at(0, 0, 1)]), [0usize; 0], "there is no day before day 0");
    }

    /// `+` over, `-` under, `.` missing, one each 10 s. The rule needs one minute.
    fn timer(script: &str) -> Vec<Option<bool>> {
        let (mut t, mut was) = (Timer::default(), false);
        let mut out = vec![];
        for (i, c) in script.chars().enumerate() {
            let over = match c {
                '+' => Some(true),
                '-' => Some(false),
                _ => None,
            };
            let is = t.look(over, was, Duration::from_secs(60), Duration::from_secs(i as u64 * 10));
            was = is == Some(true);
            out.push(is);
        }
        out
    }

    #[test]
    fn a_reading_must_stay_over_the_limit() {
        assert_eq!(timer("+++++++").last(), Some(&Some(true)));
        assert!(!timer("++++++-++++++").contains(&Some(true)), "one dip starts the minutes again");
        assert_eq!(timer("+++++++------").last(), Some(&Some(true)), "under it for 50 s only");
        assert_eq!(timer("+++++++-------").last(), Some(&Some(false)));
        assert_eq!(timer("+++++++-----+------").last(), Some(&Some(true)), "a new peak starts the calm minute again");
    }

    #[test]
    fn a_missing_reading_is_neither_over_nor_under() {
        assert!(!timer(&".".repeat(60)).contains(&Some(true)));
        assert!(!timer("+++...+++").contains(&Some(true)), "40 s proven, whatever happened between");
        assert_eq!(timer("++++...++++").last(), Some(&Some(true)), "60 s proven, the hole only stopped the count");
        let long = format!("++++++{}++", ".".repeat(31));
        assert!(!timer(&long).contains(&Some(true)), "after five minutes the count starts again");
        let running = timer(&format!("+++++++{}", ".".repeat(31)));
        assert_eq!(running[36], Some(true), "a running rule waits");
        assert_eq!(running[37], None, "and then the reading is lost");
    }

    #[test]
    fn a_long_gap_proves_nothing() {
        let mut t = Timer::default();
        let needed = Duration::from_secs(60);
        assert_eq!(t.look(Some(true), false, needed, Duration::ZERO), Some(false));
        assert_eq!(t.look(Some(true), false, needed, Duration::from_secs(3600)), Some(false), "the PC slept");
        assert_eq!(t.look(Some(true), true, needed, Duration::from_secs(10)), Some(true), "a clock that goes back is no panic");
    }

    #[test]
    fn a_program_is_found_by_its_whole_name() {
        let list = [r"C:\Tools\Demo.Tool.exe".to_owned(), r"D:\steamapps\common\Other\other.exe".to_owned()];
        assert!(runs(&list, "demo.tool"));
        assert!(runs(&list, "Other"));
        assert!(!runs(&list, "demo"));
        assert!(!runs(&list, "tool"), "an installed game must not match another name");
    }
}
