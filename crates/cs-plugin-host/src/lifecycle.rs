//! `docs/DESIGN-plugins.md`, section 8.

use std::collections::VecDeque;
use std::time::Duration;

/// Time since the host started.
pub type Moment = Duration;

const LONGEST_WAIT: u64 = 30;
/// This long without trouble, and the waits start from one second again.
const GOOD_RUN: Duration = Duration::from_secs(60);
const FAILURES: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Installed,
    /// The process runs, but it hasn't answered `initialize` yet.
    Starting,
    Running {
        since: Moment,
    },
    /// It failed. Start it again at this time.
    Failed {
        retry_at: Moment,
    },
    Stopping,
    Stopped,
    /// It failed too often. The user sees "turned off", with a Try again button.
    Disabled,
}

/// What the host should do after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    RetryAt(Moment),
    Disabled,
    /// We asked it to stop, so its end isn't a failure.
    Nothing,
}

#[derive(Debug, Clone)]
pub struct Lifecycle {
    state: State,
    attempts: u32,
    failures: VecDeque<Moment>,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self { state: State::Installed, attempts: 0, failures: VecDeque::new() }
    }
}

impl Lifecycle {
    pub fn state(&self) -> State {
        self.state
    }

    /// Whether the host should start it now.
    pub fn is_due(&self, now: Moment) -> bool {
        match self.state {
            State::Installed => true,
            State::Failed { retry_at } => now >= retry_at,
            _ => false,
        }
    }

    /// The host is about to start the process. False when it may not, and then it must not.
    #[must_use]
    pub fn start(&mut self, now: Moment) -> bool {
        let may = self.is_due(now);
        if may {
            self.state = State::Starting;
        }
        may
    }

    /// It answered `initialize`.
    pub fn ready(&mut self, now: Moment) {
        if self.state == State::Starting {
            self.state = State::Running { since: now };
        }
    }

    /// It crashed, froze, broke a limit too often, or never got ready.
    pub fn failed(&mut self, now: Moment) -> Next {
        match self.state {
            State::Starting => {}
            State::Running { since } => {
                if now.saturating_sub(since) >= GOOD_RUN {
                    self.attempts = 0;
                }
            }
            State::Stopping => {
                self.state = State::Stopped;
                return Next::Nothing;
            }
            State::Installed | State::Failed { .. } | State::Stopped | State::Disabled => return Next::Nothing,
        }
        self.failures.retain(|at| now.saturating_sub(*at) < FAILURE_WINDOW);
        self.failures.push_back(now);
        if self.failures.len() >= FAILURES {
            self.state = State::Disabled;
            return Next::Disabled;
        }
        let wait = 1u64.checked_shl(self.attempts).unwrap_or(LONGEST_WAIT).min(LONGEST_WAIT);
        self.attempts += 1;
        let retry_at = now + Duration::from_secs(wait);
        self.state = State::Failed { retry_at };
        Next::RetryAt(retry_at)
    }

    /// The user or the app wants it off. True when there is a process to shut down first.
    #[must_use]
    pub fn stop(&mut self) -> bool {
        let running = matches!(self.state, State::Starting | State::Running { .. } | State::Stopping);
        self.state = if running { State::Stopping } else { State::Stopped };
        running
    }

    /// The process is gone after [`Lifecycle::stop`].
    pub fn stopped(&mut self) {
        if self.state == State::Stopping {
            self.state = State::Stopped;
        }
    }

    /// The user turned it on, or pressed Try again. The past is forgiven.
    pub fn try_again(&mut self) {
        if matches!(self.state, State::Stopped | State::Disabled | State::Failed { .. }) {
            *self = Self::default();
        }
    }
}

/// Safe mode: two crashes of the core within 5 minutes, and it starts without plugins. The times come from a file
/// the core keeps, so they are wall-clock times. Fans don't notice, because the core never had them.
#[derive(Debug, Clone, Default)]
pub struct CrashLog {
    crashes: Vec<Duration>,
}

impl CrashLog {
    pub const WINDOW: Duration = Duration::from_secs(5 * 60);

    pub fn new(crashes: impl IntoIterator<Item = Duration>) -> Self {
        Self { crashes: crashes.into_iter().collect() }
    }

    /// A crash that seems to be in the future counts. The clock was set back, and safe mode is the careful answer.
    pub fn safe_mode(&self, now: Duration) -> bool {
        self.crashes.iter().filter(|at| now.saturating_sub(**at) < Self::WINDOW).count() >= 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn s(seconds: u64) -> Moment {
        Duration::from_secs(seconds)
    }
    fn crash(life: &mut Lifecycle, at: Moment) -> Next {
        assert!(life.start(at), "not due at {at:?}");
        life.failed(at)
    }

    #[test]
    fn waits_longer_each_time_and_then_turns_it_off() {
        let (mut life, mut now) = (Lifecycle::default(), s(100));
        for wait in [1, 2, 4, 8] {
            let retry = now + s(wait);
            assert_eq!(crash(&mut life, now), Next::RetryAt(retry));
            assert!(!life.is_due(retry - Duration::from_millis(1)));
            now = retry;
        }
        assert_eq!(crash(&mut life, now), Next::Disabled);
        assert!(!life.is_due(now + s(100_000)), "it stays off until the user says so");
        life.try_again();
        assert_eq!(crash(&mut life, now), Next::RetryAt(now + s(1)));
    }

    #[test]
    fn a_good_minute_resets_the_wait_but_not_the_count() {
        let (mut life, mut now) = (Lifecycle::default(), s(0));
        for _ in 0..4 {
            assert!(life.start(now));
            life.ready(now);
            assert_eq!(life.failed(now + s(60)), Next::RetryAt(now + s(61)));
            now += s(61);
        }
        assert!(life.start(now));
        life.ready(now);
        assert_eq!(life.failed(now + s(60)), Next::Disabled, "five failures in ten minutes");
    }

    #[test]
    fn a_failure_now_and_then_never_turns_it_off() {
        let (mut life, mut now) = (Lifecycle::default(), s(0));
        for _ in 0..50 {
            assert!(life.start(now));
            life.ready(now);
            now += s(200);
            assert_eq!(life.failed(now), Next::RetryAt(now + s(1)));
            now += s(1);
        }
    }

    #[test]
    fn the_wait_stops_growing_at_thirty_seconds() {
        // Failing on start every 150 seconds stays under five in ten minutes, and never has a good run.
        let (mut life, mut now, mut waits) = (Lifecycle::default(), s(0), Vec::new());
        for _ in 0..40 {
            let Next::RetryAt(at) = crash(&mut life, now) else { panic!("turned off") };
            waits.push((at - now).as_secs());
            now += s(150);
        }
        assert_eq!(waits[..6], [1, 2, 4, 8, 16, 30]);
        assert!(waits[6..].iter().all(|w| *w == 30));
    }

    #[test]
    fn being_stopped_is_not_a_failure() {
        let mut life = Lifecycle::default();
        assert!(life.start(s(0)));
        life.ready(s(1));
        assert!(life.stop());
        assert_eq!(life.failed(s(2)), Next::Nothing);
        assert_eq!(life.state(), State::Stopped);
        assert!(!life.start(s(500)));
        life.try_again();
        assert!(life.start(s(500)));
    }

    #[test]
    fn late_news_about_an_old_process_changes_nothing() {
        let mut life = Lifecycle::default();
        crash(&mut life, s(0));
        let before = life.state();
        life.ready(s(0));
        assert_eq!(life.failed(s(0)), Next::Nothing);
        assert_eq!(life.state(), before);
    }

    #[test]
    fn two_core_crashes_in_five_minutes_mean_safe_mode() {
        assert!(!CrashLog::default().safe_mode(s(1000)));
        assert!(!CrashLog::new([s(900)]).safe_mode(s(1000)));
        assert!(CrashLog::new([s(701), s(900)]).safe_mode(s(1000)));
        assert!(!CrashLog::new([s(700), s(900)]).safe_mode(s(1000)));
        assert!(CrashLog::new([s(5000), s(5001)]).safe_mode(s(1000)), "the clock was set back");
    }

    proptest! {
        #[test]
        fn never_five_failures_in_ten_minutes_without_being_turned_off(gaps in prop::collection::vec((0..400u64, any::<bool>()), 1..200)) {
            let (mut life, mut now, mut failures) = (Lifecycle::default(), s(0), Vec::new());
            for (gap, gets_ready) in gaps {
                now += s(gap);
                if !life.start(now) { continue; }
                if gets_ready { life.ready(now); }
                failures.push(now);
                let recent = failures.iter().filter(|at| now - **at < s(600)).count();
                prop_assert_eq!(life.failed(now) == Next::Disabled, recent >= 5);
                if recent >= 5 { break; }
            }
        }
    }
}
