//! How fast one device may be asked something. After the example of `cs-device-protocols/src/pace.rs`.

use std::collections::VecDeque;
use std::time::Duration;

use crate::Moment;

const PER_MINUTE: usize = 60;
const MINUTE: Duration = Duration::from_secs(60);
/// One a second, so that a lamp following the PC changes evenly instead of racing for half a minute and then freezing.
const PAUSE: Duration = Duration::from_secs(1);

/// At most 60 packets in any 60 seconds. Hellos and second tries count too.
#[derive(Debug, Clone, Default)]
pub(crate) struct Pace {
    sent: VecDeque<Moment>,
    last_command: Option<Moment>,
}

impl Pace {
    /// The first moment, not before `now`, when a hello may go.
    pub fn hello_due(&self, now: Moment) -> Moment {
        // The packet that has to be a minute old before the next one fits.
        let oldest = self.sent.len().checked_sub(PER_MINUTE).and_then(|i| self.sent.get(i));
        oldest.map_or(now, |t| now.max(*t + MINUTE))
    }

    /// The first moment, not before `now`, when a command may go. It may follow a hello at once, but not a command.
    pub fn command_due(&self, now: Moment) -> Moment {
        self.hello_due(now).max(self.last_command.map_or(now, |last| last + PAUSE))
    }

    pub fn sent_hello(&mut self, now: Moment) {
        self.sent.push_back(now);
        while self.sent.len() > PER_MINUTE {
            self.sent.pop_front();
        }
    }

    pub fn sent_command(&mut self, now: Moment) {
        self.sent_hello(now);
        self.last_command = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_more_than_sixty_packets_in_any_minute() {
        let (mut pace, mut now, mut times) = (Pace::default(), Moment::ZERO, vec![]);
        for i in 0..300 {
            if i % 7 == 0 {
                now = pace.hello_due(now);
                pace.sent_hello(now);
            } else {
                now = pace.command_due(now);
                pace.sent_command(now);
            }
            times.push(now);
        }
        for (i, start) in times.iter().enumerate() {
            assert!(times[i..].iter().filter(|t| **t < *start + MINUTE).count() <= PER_MINUTE);
        }
    }
}
