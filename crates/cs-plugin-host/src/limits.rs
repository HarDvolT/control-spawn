//! `docs/DESIGN-plugins.md`, section 5.4. A plugin that goes over a limit gets an error first.

use cs_ipc::rpc::RpcError;
use cs_plugin_protocol::{code, limits};

use crate::lifecycle::Moment;

/// 20 requests in each second, counted like `ClientCommandLimiter` does today.
#[derive(Debug, Clone, Default)]
pub struct RateLimit {
    second: Option<(Moment, u32)>,
}

impl RateLimit {
    pub fn allow(&mut self, now: Moment) -> Result<(), RpcError> {
        let (start, count) = match self.second {
            Some((start, count)) if now.saturating_sub(start).as_secs() < 1 => (start, count),
            _ => (now, 0),
        };
        self.second = Some((start, count.saturating_add(1)));
        if count < limits::REQUESTS_PER_SECOND {
            Ok(())
        } else {
            Err(RpcError::new(code::NOT_ALLOWED, "Too many requests in one second."))
        }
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

    pub fn answered(&mut self) {
        self.unanswered = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
