//! How old is a reading when the PC's own clock can be wrong?
//!
//! An empty BIOS battery or a bad time server can send the clock to 2099 and back. If age were simply "now minus then",
//! that one moment would delete 90 days. So a big jump is only believed after the PC ran for a day on the new time.
//! Until then there are two clocks, the old and the new one, and age is the distance to the nearer of the two.
//!
//! - The clock goes back to normal: the readings from "2099" are now far away from the only clock left, and go.
//! - The jump was real, such as after a long holiday: the old readings go a day of use later than they should.
//! - What this can't save: a clock that stays wrong by more than a week for a full day of use.

use crate::Seconds;

pub(crate) const HOUR: Seconds = 3600;
pub(crate) const DAY: Seconds = 24 * HOUR;
/// A smaller step is normal: a weekend away, a clock being set.
const BIG_JUMP: Seconds = 7 * DAY;
/// So much use on the new time makes it the real one.
const PROOF: Seconds = DAY;
/// Readings closer together than this mean that the PC was running in between.
const RUNNING: Seconds = 60;
/// Time off that a new clock survives, so somebody who starts the PC once a month gets there too.
const LONGEST_REST: Seconds = 90 * DAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NewTime {
    pub last: Seconds,
    /// Seconds of use on this time so far.
    pub used: Seconds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Clock {
    pub trusted: Seconds,
    pub new: Option<NewTime>,
}

impl Clock {
    pub fn at(now: Seconds) -> Self {
        Self { trusted: now, new: None }
    }

    pub fn tick(&mut self, now: Seconds) {
        if now.abs_diff(self.trusted) <= BIG_JUMP {
            *self = Self::at(now);
            return;
        }
        let used = match self.new {
            Some(new) if now >= new.last && now - new.last <= RUNNING => new.used.saturating_add(now - new.last),
            Some(new) if now.abs_diff(new.last) <= BIG_JUMP || (now > new.last && now - new.last <= LONGEST_REST) => new.used,
            _ => 0,
        };
        *self = if used >= PROOF { Self::at(now) } else { Self { new: Some(NewTime { last: now, used }), ..*self } };
    }

    /// From the nearest edge of a stretch of time to the nearer clock. 0 when a clock is inside it.
    pub fn nearest(&self, start: Seconds, end: Seconds) -> Seconds {
        self.min(|now| start.saturating_sub(now).max(now.saturating_sub(end)))
    }

    /// From the farthest edge of a stretch of time to the nearer clock. Readings from the future have an age as well.
    pub fn farthest(&self, start: Seconds, end: Seconds) -> Seconds {
        self.min(|now| now.abs_diff(start).max(end.saturating_sub(now)))
    }

    fn min(&self, distance: impl Fn(Seconds) -> Seconds) -> Seconds {
        let trusted = distance(self.trusted);
        self.new.map_or(trusted, |new| trusted.min(distance(new.last)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Seconds = 1_800_000_000;
    const YEAR_2099: Seconds = 4_070_908_800;

    #[test]
    fn a_jump_to_2099_is_not_believed_at_once() {
        let mut clock = Clock::at(NOW);
        clock.tick(YEAR_2099);
        assert_eq!(clock.farthest(NOW - DAY, NOW), DAY, "still a day old, not 73 years");
        assert_eq!(clock.nearest(YEAR_2099, YEAR_2099 + 600), 0);
        clock.tick(NOW + 5);
        assert_eq!(clock, Clock::at(NOW + 5));
        assert!(clock.nearest(YEAR_2099, YEAR_2099 + 600) > 90 * DAY);
    }

    #[test]
    fn a_day_of_use_proves_the_new_time() {
        let mut clock = Clock::at(NOW);
        let back = NOW + 100 * DAY;
        for second in 0..DAY {
            clock.tick(back + second);
        }
        assert_eq!(clock.trusted, NOW);
        clock.tick(back + DAY);
        assert_eq!(clock, Clock::at(back + DAY));
    }

    #[test]
    fn time_switched_off_is_no_proof_but_does_not_start_over() {
        let mut clock = Clock::at(NOW);
        for month in 4..28 {
            for minute in 0..=60 {
                clock.tick(NOW + month * 30 * DAY + minute * 60);
            }
            assert_eq!(clock.new.is_none(), month == 27, "month {month}");
        }
    }

    #[test]
    fn small_steps_are_followed_both_ways() {
        let mut clock = Clock::at(NOW);
        for now in [NOW - 2 * HOUR, NOW + 6 * DAY, NOW] {
            clock.tick(now);
            assert_eq!(clock, Clock::at(now));
        }
    }
}
