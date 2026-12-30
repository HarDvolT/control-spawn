//! How fast a lamp may be asked something.

use std::collections::VecDeque;
use std::time::Duration;

use crate::Moment;

const MINUTE: Duration = Duration::from_secs(60);

/// At most `per_minute` messages in any 60 seconds, with a pause between two. A Yeelight bulb that gets more starts
/// refusing them.
#[derive(Debug, Clone)]
pub struct Pace {
    per_minute: usize,
    pause: Duration,
    sent: VecDeque<Moment>,
}

impl Pace {
    pub fn new(per_minute: usize, pause: Duration) -> Self {
        Self { per_minute: per_minute.max(1), pause, sent: VecDeque::new() }
    }

    /// The first moment, not before `now`, when a message may go.
    pub fn due(&self, now: Moment) -> Moment {
        let after_last = self.sent.back().map_or(now, |last| *last + self.pause);
        // The message that has to be a minute old before the next one fits.
        let oldest = self.sent.len().checked_sub(self.per_minute).and_then(|i| self.sent.get(i));
        now.max(after_last).max(oldest.map_or(now, |t| *t + MINUTE))
    }

    pub fn sent(&mut self, now: Moment) {
        self.sent.push_back(now);
        while self.sent.len() > self.per_minute {
            self.sent.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_more_than_the_limit_in_any_minute() {
        let mut pace = Pace::new(60, Duration::from_millis(500));
        let (mut now, mut times) = (Moment::ZERO, vec![]);
        for _ in 0..200 {
            now = pace.due(now);
            pace.sent(now);
            times.push(now);
        }
        for (i, start) in times.iter().enumerate() {
            assert!(times[i..].iter().filter(|t| **t < *start + MINUTE).count() <= 60);
        }
        // The first sixty may go at the short pause. Nothing is held back that didn't have to be.
        assert_eq!(times[59], Duration::from_millis(500 * 59));
        assert_eq!(times[60], MINUTE);
    }
}
