//! The live ping: one a second to a fixed address, and what the last ones add up to.

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::time::Duration;

use crate::Clock;

/// From the start of one ping to the start of the next.
pub const INTERVAL: Duration = Duration::from_secs(1);
/// The rest after a ping that used up the whole interval.
const SHORTEST_GAP: Duration = Duration::from_millis(50);
/// An answer later than this is a lost one.
pub const TIMEOUT: Duration = Duration::from_secs(1);
/// How many answers are kept: five minutes of them.
pub const KEEP: usize = 300;
/// An answer slower than this is a spike.
pub const SPIKE_MS: f64 = 40.0;
/// An average above this is what makes the lights flash.
pub const HIGH_MS: f64 = 100.0;
pub const NO_REPLIES: &str = "No replies";

/// Where the pings go. A short list, so no setting or message can send them elsewhere.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Cloudflare,
    Google,
}

impl Target {
    pub fn address(self) -> Ipv4Addr {
        match self {
            Self::Cloudflare => Ipv4Addr::new(1, 1, 1, 1),
            Self::Google => Ipv4Addr::new(8, 8, 8, 8),
        }
    }
}

/// Sends one ping.
pub trait Ping {
    /// Waits for the echo, no longer than `timeout`. `None` when none came, whatever the reason.
    fn ping(&mut self, to: Ipv4Addr, timeout: Duration) -> Option<Duration>;
}

/// One ping: when it was sent, and the round trip in milliseconds (`None` = lost).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub at: Duration,
    pub ms: Option<f64>,
}

/// What the pings of a stretch of time add up to. A value is `None` when there is nothing to make it from.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub count: usize,
    pub lost: usize,
    pub loss_percent: Option<f64>,
    pub average: Option<f64>,
    pub min: Option<f64>,
    /// With any spike at all, this is the worst one.
    pub max: Option<f64>,
    /// Mean change from one answer to the next. Lost pings are skipped over.
    pub jitter: Option<f64>,
    pub spikes: usize,
}

impl Stats {
    pub fn is_high(&self) -> bool {
        self.average.is_some_and(|ms| ms > HIGH_MS)
    }

    fn of<'a>(samples: impl Iterator<Item = &'a Sample>) -> Self {
        let all: Vec<Option<f64>> = samples.map(|sample| sample.ms).collect();
        let replies: Vec<f64> = all.iter().copied().flatten().collect();
        let lost = all.len() - replies.len();
        Self {
            count: all.len(),
            lost,
            loss_percent: (!all.is_empty()).then_some(100.0 * lost as f64 / all.len() as f64),
            average: (!replies.is_empty()).then(|| replies.iter().sum::<f64>() / replies.len() as f64),
            min: replies.iter().copied().reduce(f64::min),
            max: replies.iter().copied().reduce(f64::max),
            jitter: crate::jitter(&replies),
            spikes: replies.iter().filter(|&&ms| ms > SPIKE_MS).count(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Excellent,
    Good,
    Fair,
    Poor,
}

impl Rating {
    pub fn of(ms: f64) -> Option<Self> {
        match ms {
            _ if !ms.is_finite() || ms < 0.0 => None,
            _ if ms < 30.0 => Some(Self::Excellent),
            _ if ms < 60.0 => Some(Self::Good),
            _ if ms < 100.0 => Some(Self::Fair),
            _ => Some(Self::Poor),
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Excellent => "Excellent",
            Self::Good => "Good",
            Self::Fair => "Fair",
            Self::Poor => "Poor",
        }
    }
}

/// A rating as a sentence for people. `None` is what there is without any answer.
pub fn plain(rating: Option<Rating>) -> &'static str {
    match rating {
        Some(Rating::Excellent) => "Great for gaming and calls",
        Some(Rating::Good) => "Fine for calls and most games",
        Some(Rating::Fair) => "OK for browsing; games may feel laggy",
        Some(Rating::Poor) => "Laggy: calls and games will suffer",
        None => NO_REPLIES,
    }
}

/// Keeps the last [`KEEP`] pings and says when the next is due. It has no thread: the caller calls [`Monitor::tick`].
#[derive(Debug, Default)]
pub struct Monitor {
    target: Target,
    samples: VecDeque<Sample>,
    next: Duration,
    paused: bool,
}

impl Monitor {
    pub fn new(target: Target) -> Self {
        Self { target, ..Self::default() }
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// A new target starts an empty history: the old answers say nothing about it.
    pub fn set_target(&mut self, target: Target) {
        self.target = target;
        self.samples.clear();
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// When to call [`Monitor::tick`] next, on the caller's clock. `None` while paused.
    pub fn due(&self) -> Option<Duration> {
        (!self.paused).then_some(self.next)
    }

    /// Sends one ping if it is time, and keeps the answer. Blocks for as long as the ping takes.
    pub fn tick(&mut self, pinger: &mut impl Ping, clock: &impl Clock) -> Option<Sample> {
        let at = clock.now();
        if self.paused || at < self.next {
            return None;
        }
        // A time past the timeout can't be true, so it counts as no answer.
        let time = pinger.ping(self.target.address(), TIMEOUT).filter(|&time| time <= TIMEOUT);
        let sample = Sample { at, ms: time.map(|time| time.as_secs_f64() * 1000.0) };
        self.next = at.saturating_add(INTERVAL).max(clock.now().saturating_add(SHORTEST_GAP));
        if self.samples.len() == KEEP {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        Some(sample)
    }

    /// The kept pings, oldest first.
    pub fn samples(&self) -> impl Iterator<Item = &Sample> {
        self.samples.iter()
    }

    /// The pings sent in the last `window`.
    pub fn stats(&self, now: Duration, window: Duration) -> Stats {
        Stats::of(self.samples.iter().filter(|sample| now.saturating_sub(sample.at) <= window))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Pretend;

    const MINUTE: Duration = Duration::from_secs(60);

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// Answers from a list. Every ping takes `takes` of the pretend time.
    struct Echo {
        clock: Pretend,
        answers: VecDeque<Option<Duration>>,
        takes: Duration,
        sent: Vec<Ipv4Addr>,
    }

    impl Echo {
        fn new(clock: &Pretend, answers: impl IntoIterator<Item = Option<Duration>>) -> Self {
            Self { clock: clock.clone(), answers: answers.into_iter().collect(), takes: ms(10), sent: Vec::new() }
        }
    }

    impl Ping for Echo {
        fn ping(&mut self, to: Ipv4Addr, timeout: Duration) -> Option<Duration> {
            assert_eq!(timeout, TIMEOUT);
            self.sent.push(to);
            self.clock.pass(self.takes);
            self.answers.pop_front().flatten()
        }
    }

    /// One ping a second, one for each answer.
    fn run(answers: &[Option<Duration>]) -> (Monitor, Pretend) {
        let clock = Pretend::default();
        let mut echo = Echo::new(&clock, answers.iter().copied());
        let mut monitor = Monitor::default();
        for _ in answers {
            clock.pass(monitor.next.saturating_sub(clock.now()));
            assert!(monitor.tick(&mut echo, &clock).is_some());
        }
        (monitor, clock)
    }

    #[test]
    fn loss_average_and_jitter() {
        let (monitor, clock) = run(&[Some(ms(20)), None, Some(ms(30)), Some(ms(26)), None]);
        let stats = monitor.stats(clock.now(), MINUTE);
        assert_eq!((stats.count, stats.lost), (5, 2));
        assert_eq!(stats.loss_percent, Some(40.0));
        assert!((stats.average.unwrap() - 76.0 / 3.0).abs() < 1e-9);
        assert!((stats.min.unwrap() - 20.0).abs() < 1e-9);
        assert!((stats.max.unwrap() - 30.0).abs() < 1e-9);
        assert!((stats.jitter.unwrap() - 7.0).abs() < 1e-9);
        assert_eq!(stats.spikes, 0);
    }

    #[test]
    fn a_spike_is_slower_than_forty() {
        let (monitor, clock) = run(&[Some(ms(40)), Some(ms(41)), Some(ms(300)), None]);
        let stats = monitor.stats(clock.now(), MINUTE);
        assert_eq!(stats.spikes, 2);
        assert!((stats.max.unwrap() - 300.0).abs() < 1e-9);
        assert!(stats.is_high());
        assert!(!Stats { average: Some(100.0), ..stats }.is_high());
    }

    #[test]
    fn only_the_window_counts() {
        let (monitor, _) = run(&[Some(ms(500)), Some(ms(20)), Some(ms(22))]);
        // Sent at 0 s, 1 s and 2 s.
        let stats = monitor.stats(Duration::from_secs(61), MINUTE);
        assert_eq!(stats.count, 2);
        assert!((stats.max.unwrap() - 22.0).abs() < 1e-9);
    }

    #[test]
    fn nothing_gives_no_numbers() {
        assert_eq!(Monitor::default().stats(ms(0), MINUTE), Stats::default());
        let (monitor, clock) = run(&[None, None]);
        let stats = monitor.stats(clock.now(), MINUTE);
        assert_eq!(stats.loss_percent, Some(100.0));
        assert_eq!((stats.average, stats.min, stats.max, stats.jitter), (None, None, None, None));
    }

    #[test]
    fn a_time_past_the_timeout_is_no_answer() {
        let (monitor, _) = run(&[Some(TIMEOUT), Some(TIMEOUT + ms(1)), Some(Duration::MAX), Some(Duration::ZERO)]);
        let kept: Vec<_> = monitor.samples().map(|sample| sample.ms).collect();
        assert_eq!(kept, [Some(1000.0), None, None, Some(0.0)]);
    }

    #[test]
    fn one_ping_a_second() {
        let clock = Pretend::default();
        let mut echo = Echo::new(&clock, []);
        let mut monitor = Monitor::default();
        assert_eq!(monitor.due(), Some(Duration::ZERO));
        assert!(monitor.tick(&mut echo, &clock).is_some());
        assert_eq!(monitor.due(), Some(INTERVAL));
        assert!(monitor.tick(&mut echo, &clock).is_none());
        clock.pass(INTERVAL);
        assert!(monitor.tick(&mut echo, &clock).is_some());
        assert_eq!(echo.sent.len(), 2);
    }

    #[test]
    fn a_slow_ping_still_leaves_a_gap() {
        let clock = Pretend::default();
        let mut echo = Echo { takes: ms(1500), ..Echo::new(&clock, []) };
        let mut monitor = Monitor::default();
        monitor.tick(&mut echo, &clock);
        assert_eq!(monitor.due(), Some(ms(1550)));
    }

    #[test]
    fn pause_and_another_target() {
        let clock = Pretend::default();
        let mut echo = Echo::new(&clock, [Some(ms(12)), Some(ms(12))]);
        let mut monitor = Monitor::default();
        monitor.tick(&mut echo, &clock);
        clock.pass(MINUTE);
        monitor.set_paused(true);
        assert!(monitor.is_paused());
        assert_eq!(monitor.due(), None);
        assert!(monitor.tick(&mut echo, &clock).is_none());
        monitor.set_target(Target::Google);
        assert_eq!(monitor.samples().count(), 0);
        monitor.set_paused(false);
        monitor.tick(&mut echo, &clock);
        assert_eq!(monitor.target(), Target::Google);
        assert_eq!(echo.sent, [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)]);
    }

    #[test]
    fn only_the_last_answers_are_kept() {
        let answers: Vec<_> = (0..KEEP as u64 + 5).map(|i| Some(ms(i))).collect();
        let (monitor, _) = run(&answers);
        assert_eq!(monitor.samples().count(), KEEP);
        assert_eq!(monitor.samples().next().and_then(|sample| sample.ms), Some(5.0));
    }

    #[test]
    fn ratings_and_their_words() {
        assert_eq!(Rating::of(29.9), Some(Rating::Excellent));
        assert_eq!(Rating::of(30.0), Some(Rating::Good));
        assert_eq!(Rating::of(60.0), Some(Rating::Fair));
        assert_eq!(Rating::of(99.0), Some(Rating::Fair));
        assert_eq!(Rating::of(100.0), Some(Rating::Poor));
        for wrong in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(Rating::of(wrong), None);
        }
        assert_eq!(Rating::Fair.word(), "Fair");
        assert_eq!(plain(None), NO_REPLIES);
    }

    proptest! {
        #[test]
        fn the_counts_hold_together(times in prop::collection::vec(prop::option::of(0u64..3000), 0..400)) {
            let answers: Vec<_> = times.iter().map(|time| time.map(ms)).collect();
            let (monitor, clock) = run(&answers);
            let stats = monitor.stats(clock.now(), Duration::MAX);
            let kept = &times[times.len().saturating_sub(KEEP)..];
            let good: Vec<u64> = kept.iter().copied().flatten().filter(|&time| time <= 1000).collect();
            prop_assert_eq!(stats.count, kept.len());
            prop_assert_eq!(stats.lost, kept.len() - good.len());
            prop_assert_eq!(stats.spikes, good.iter().filter(|&&time| time > 40).count());
            prop_assert_eq!(stats.average.is_some(), !good.is_empty());
            prop_assert_eq!(stats.jitter.is_some(), good.len() > 1);
            if let Some(loss) = stats.loss_percent {
                prop_assert!((0.0..=100.0).contains(&loss));
            }
            if let (Some(min), Some(average), Some(max)) = (stats.min, stats.average, stats.max) {
                prop_assert!(min <= average + 1e-9 && average <= max + 1e-9);
                prop_assert!(stats.jitter.is_none_or(|jitter| jitter <= max - min + 1e-9));
            }
        }
    }
}
