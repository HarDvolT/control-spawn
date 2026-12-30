//! `docs/DESIGN-plugins.md`, section 5.4. A plugin that goes over a limit gets an error first.

use std::collections::VecDeque;
use std::time::Duration;

use cs_ipc::rpc::RpcError;
use cs_plugin_protocol::{code, limits};

use crate::lifecycle::Moment;

/// 20 requests in each second, counted like `ClientCommandLimiter` does today.
#[derive(Debug, Clone)]
pub struct RateLimit {
    most: u32,
    second: Option<(Moment, u32)>,
}

impl Default for RateLimit {
    fn default() -> Self {
        Self::new(limits::REQUESTS_PER_SECOND)
    }
}

impl RateLimit {
    pub fn new(most: u32) -> Self {
        Self { most, second: None }
    }

    pub fn allow(&mut self, now: Moment) -> Result<(), RpcError> {
        let (start, count) = match self.second {
            Some((start, count)) if now.saturating_sub(start).as_secs() < 1 => (start, count),
            _ => (now, 0),
        };
        self.second = Some((start, count.saturating_add(1)));
        if count < self.most { Ok(()) } else { Err(RpcError::new(code::NOT_ALLOWED, "Too many requests in one second.")) }
    }
}

/// How many of a plugin's requests we are working on at the same time.
#[derive(Debug, Clone, Default)]
pub struct InFlight(usize);

impl InFlight {
    pub fn begin(&mut self) -> Result<(), RpcError> {
        if self.0 >= limits::REQUESTS_IN_FLIGHT {
            return Err(RpcError::new(code::NOT_ALLOWED, "Too many requests at the same time."));
        }
        self.0 += 1;
        Ok(())
    }
    pub fn end(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }
}

/// "Gets an error first. If it keeps going, it's restarted." Keeping going means trouble in five different seconds of
/// one minute: one burst is forgiven, however big, and a plugin that never learns isn't.
#[derive(Debug, Clone, Default)]
pub struct Patience(VecDeque<Moment>);

impl Patience {
    const WINDOW: Duration = Duration::from_secs(60);

    /// The plugin did something wrong. True when it has done so too often.
    #[must_use]
    pub fn is_lost(&mut self, now: Moment) -> bool {
        self.0.retain(|at| now.saturating_sub(*at) < Self::WINDOW);
        if self.0.back().is_none_or(|last| now.saturating_sub(*last).as_secs() >= 1) {
            self.0.push_back(now);
        }
        self.0.len() >= 5
    }
}

/// One ping every 5 seconds. Three without an answer mean the plugin is frozen.
#[derive(Debug, Clone, Default)]
pub struct Liveness {
    last_ping: Option<Moment>,
    unanswered: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pulse {
    Fine,
    PingNow,
    Frozen,
}

impl Liveness {
    /// Ask often. When it says `PingNow`, send one.
    pub fn check(&mut self, now: Moment) -> Pulse {
        if self.last_ping.is_some_and(|at| now.saturating_sub(at) < limits::PING_EVERY) {
            return Pulse::Fine;
        }
        if self.unanswered >= limits::MISSED_PINGS {
            return Pulse::Frozen;
        }
        self.last_ping = Some(now);
        self.unanswered += 1;
        Pulse::PingNow
    }

    /// When the next ping is due.
    pub fn next_check(&self) -> Moment {
        self.last_ping.map_or(Moment::ZERO, |at| at + limits::PING_EVERY)
    }

    pub fn answered(&mut self) {
        self.unanswered = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Moment {
        Duration::from_millis(n)
    }

    #[test]
    fn twenty_a_second_and_then_an_error() {
        let mut rate = RateLimit::default();
        assert_eq!((0..100).filter(|i| rate.allow(ms(5000 + i)).is_ok()).count(), 20);
        assert!(rate.allow(ms(5999)).is_err());
        assert!(rate.allow(ms(6000)).is_ok());
    }

    #[test]
    fn one_burst_is_forgiven_and_a_habit_is_not() {
        let mut patience = Patience::default();
        assert!((0..500).all(|i| !patience.is_lost(ms(i))), "half a second of trouble");
        assert!((2..5).all(|s| !patience.is_lost(ms(s * 1000))));
        assert!(patience.is_lost(ms(5000)));
        let mut patience = Patience::default();
        assert!((0..100).all(|i| !patience.is_lost(ms(i * 15_000))), "four times a minute");
    }

    #[test]
    fn sixteen_at_once() {
        let mut open = InFlight::default();
        assert_eq!((0..20).filter(|_| open.begin().is_ok()).count(), 16);
        open.end();
        assert!(open.begin().is_ok() && open.begin().is_err());
    }

    #[test]
    fn three_missed_pings_mean_frozen() {
        let mut alive = Liveness::default();
        let mut seen = Vec::new();
        for second in 0..=15 {
            match alive.check(ms(second * 1000)) {
                Pulse::Fine => {}
                pulse => seen.push((second, pulse)),
            }
        }
        assert_eq!(seen, [(0, Pulse::PingNow), (5, Pulse::PingNow), (10, Pulse::PingNow), (15, Pulse::Frozen)]);
    }

    #[test]
    fn a_late_answer_still_counts() {
        let mut alive = Liveness::default();
        for second in (0..500).step_by(5) {
            assert_eq!(alive.check(ms(second * 1000)), Pulse::PingNow, "{second}");
            if second % 10 == 0 {
                alive.answered();
            }
        }
    }
}
