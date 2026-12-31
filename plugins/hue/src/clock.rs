use std::time::Duration;

/// Counts how much time has passed, from the moments the caller names. When those jump back, no time has passed, and
/// it goes on counting from there. So a clock that is set back can't open the gate early, or close it for hours.
#[derive(Debug, Default)]
pub struct Clock {
    seen: Option<Duration>,
    passed: Duration,
}

impl Clock {
    /// The time since the first call.
    pub fn at(&mut self, now: Duration) -> Duration {
        let step = now.saturating_sub(self.seen.unwrap_or(now));
        self.seen = Some(now);
        // Capped far below the end of the scale, so adding a pause to it never overflows.
        self.passed = self.passed.saturating_add(step).min(Duration::MAX / 2);
        self.passed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jump_back_takes_no_time() {
        let mut clock = Clock::default();
        let s = Duration::from_secs;
        let times = [s(5000), s(5002), s(10), s(13), Duration::MAX, s(0), s(1)].map(|now| clock.at(now));
        assert_eq!(times[..4], [s(0), s(2), s(2), s(5)]);
        assert_eq!(times[4..], [Duration::MAX / 2; 3]);
    }
}
