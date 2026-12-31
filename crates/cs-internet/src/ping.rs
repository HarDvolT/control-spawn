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
// The spike rule of the C# `SpikeEvidence.cs`. Slow is measured against this line's own normal: a fixed limit would
// call nearly every answer of a 5G or satellite line a spike.
/// What is normal is the middle one of the answers of this long that weren't slow.
const NORMAL_FOR: Duration = Duration::from_secs(60);
/// With fewer, nobody knows what is normal yet.
const NORMAL_ANSWERS: usize = 10;
/// A slow answer is above this many times normal, and above normal plus [`SPIKE_EXTRA_MS`].
const SPIKE_FACTOR: f64 = 2.5;
const SPIKE_EXTRA_MS: f64 = 40.0;
/// This many normal answers in a row end a spike.
const CALM_ENDS: u32 = 2;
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
    /// For a slow answer, when the spike it is part of began.
    pub spike: Option<Duration>,
}

/// Finds the spikes, one ping at a time.
#[derive(Debug, Default)]
struct Spikes {
    /// When, and how long: the answers that weren't slow.
    normal: VecDeque<(Duration, f64)>,
    /// When the spike that is still going on began.
    open: Option<Duration>,
    /// Normal answers in a row since its last slow one.
    calm: u32,
}

impl Spikes {
    /// An answer above this is slow. `None` while nobody knows what is normal.
    fn limit(&self) -> Option<f64> {
        if self.normal.len() < NORMAL_ANSWERS {
            return None;
        }
        let mut times: Vec<f64> = self.normal.iter().map(|&(_, ms)| ms).collect();
        times.sort_by(f64::total_cmp);
        let middle = times.len() / 2;
        let normal = if times.len() % 2 == 1 { times[middle] } else { (times[middle - 1] + times[middle]) / 2.0 };
        Some((SPIKE_FACTOR * normal).max(normal + SPIKE_EXTRA_MS))
    }

    /// Takes the next ping, and says which spike it is a slow answer of.
    fn take(&mut self, at: Duration, ms: Option<f64>) -> Option<Duration> {
        while self.normal.front().is_some_and(|&(then, _)| at.saturating_sub(then) > NORMAL_FOR) {
            self.normal.pop_front();
        }
        // A lost ping is no spike, and no normal answer either: it breaks the row, as in C#.
        let Some(ms) = ms else {
            self.calm = 0;
            return None;
        };
        if self.limit().is_some_and(|limit| ms > limit) {
            self.calm = 0;
            return Some(*self.open.get_or_insert(at));
        }
        self.normal.push_back((at, ms));
        if self.open.is_some() {
            self.calm += 1;
            if self.calm >= CALM_ENDS {
                self.open = None;
            }
        }
        None
    }
}

/// What the pings of a stretch of time add up to. A value is `None` when there is nothing to make it from.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub count: usize,
    pub lost: usize,
    pub loss_percent: Option<f64>,
    pub average: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Mean change from one answer to the next. Lost pings are skipped over.
    pub jitter: Option<f64>,
    /// Spikes with at least one slow answer in this stretch. One that began before it counts too: the line was slow in
    /// the stretch that was asked about.
    pub spikes: usize,
}

impl Stats {
    pub fn is_high(&self) -> bool {
        self.average.is_some_and(|ms| ms > HIGH_MS)
    }

    fn of<'a>(samples: impl Iterator<Item = &'a Sample>) -> Self {
        let all: Vec<&Sample> = samples.collect();
        let replies: Vec<f64> = all.iter().filter_map(|sample| sample.ms).collect();
        // The answers of one spike follow each other, so each is left once.
        let mut spikes: Vec<Duration> = all.iter().filter_map(|sample| sample.spike).collect();
        spikes.dedup();
        let lost = all.len() - replies.len();
        Self {
            count: all.len(),
            lost,
            loss_percent: (!all.is_empty()).then_some(100.0 * lost as f64 / all.len() as f64),
            average: (!replies.is_empty()).then(|| replies.iter().sum::<f64>() / replies.len() as f64),
            min: replies.iter().copied().reduce(f64::min),
            max: replies.iter().copied().reduce(f64::max),
            jitter: crate::jitter(&replies),
            spikes: spikes.len(),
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
    spikes: Spikes,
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
        self.spikes = Spikes::default();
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
    pub fn tick(&mut self, pinger: &mut (impl Ping + ?Sized), clock: &impl Clock) -> Option<Sample> {
        let at = clock.now();
        if self.paused || at < self.next {
            return None;
        }
        // A time past the timeout can't be true, so it counts as no answer.
        let time = pinger.ping(self.target.address(), TIMEOUT).filter(|&time| time <= TIMEOUT);
        let ms = time.map(|time| time.as_secs_f64() * 1000.0);
        let sample = Sample { at, ms, spike: self.spikes.take(at, ms) };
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

    /// Answers in stretches: so many of so many milliseconds each. `None` = lost.
    fn line(stretches: &[(usize, Option<u64>)]) -> Vec<Option<Duration>> {
        stretches.iter().flat_map(|&(count, time)| std::iter::repeat_n(time.map(ms), count)).collect()
    }

    fn spikes(stretches: &[(usize, Option<u64>)]) -> usize {
        let (monitor, clock) = run(&line(stretches));
        monitor.stats(clock.now(), Duration::MAX).spikes
    }

    #[test]
    fn a_steady_slow_line_has_no_spikes() {
        assert_eq!(spikes(&[(100, Some(60))]), 0);
    }

    #[test]
    fn one_slow_stretch_is_one_spike() {
        assert_eq!(spikes(&[(20, Some(60)), (5, Some(300)), (20, Some(60))]), 1);
    }

    #[test]
    fn two_normal_answers_end_a_spike() {
        let between = |normal| spikes(&[(20, Some(60)), (3, Some(300)), (normal, Some(60)), (3, Some(300))]);
        assert_eq!(between(1), 1);
        assert_eq!(between(2), 2);
    }

    #[test]
    fn nothing_is_slow_before_ten_answers() {
        assert_eq!(spikes(&[(9, Some(20)), (1, Some(500))]), 0);
        assert_eq!(spikes(&[(10, Some(20)), (1, Some(500))]), 1);
        // Lost pings are no answers.
        assert_eq!(spikes(&[(9, Some(20)), (5, None), (1, Some(500))]), 0);
    }

    #[test]
    fn slow_is_far_above_normal_both_ways() {
        // At 20 ms normal, 40 more counts. At 60 ms, two and a half times.
        for (normal, limit) in [(20, 60), (60, 150)] {
            assert_eq!(spikes(&[(10, Some(normal)), (1, Some(limit))]), 0);
            assert_eq!(spikes(&[(10, Some(normal)), (1, Some(limit + 1))]), 1);
        }
    }

    #[test]
    fn a_lost_ping_is_no_spike_and_no_normal_answer() {
        assert_eq!(spikes(&[(20, Some(20)), (5, None), (5, Some(20))]), 0);
        // It does not end a spike, and it breaks the row of normal answers.
        assert_eq!(spikes(&[(20, Some(20)), (1, Some(300)), (5, None), (1, Some(300))]), 1);
        assert_eq!(spikes(&[(20, Some(20)), (1, Some(300)), (1, Some(20)), (1, None), (1, Some(20)), (1, Some(300))]), 1);
    }

    #[test]
    fn a_spike_from_before_the_window_counts_while_it_is_slow_inside_it() {
        // Sent one a second: slow from 20 s to 29 s.
        let (monitor, _) = run(&line(&[(20, Some(20)), (10, Some(300)), (10, Some(20))]));
        let since = |second: u64| monitor.stats(Duration::from_secs(40), Duration::from_secs(40 - second)).spikes;
        assert_eq!(since(0), 1);
        assert_eq!(since(29), 1);
        assert_eq!(since(30), 0);
    }

    #[test]
    fn a_line_that_stays_slower_becomes_the_normal_one() {
        let (monitor, clock) = run(&line(&[(20, Some(20)), (200, Some(200))]));
        assert_eq!(monitor.stats(clock.now(), Duration::MAX).spikes, 1);
        assert_eq!(monitor.stats(clock.now(), MINUTE).spikes, 0);
    }

    #[test]
    fn another_target_has_its_own_normal() {
        let clock = Pretend::default();
        let mut echo = Echo::new(&clock, line(&[(10, Some(20)), (1, Some(500))]));
        let mut monitor = Monitor::default();
        for i in 0..11 {
            if i == 10 {
                monitor.set_target(Target::Google);
            }
            clock.pass(INTERVAL);
            monitor.tick(&mut echo, &clock);
        }
        assert_eq!(monitor.stats(clock.now(), MINUTE).spikes, 0);
    }

    #[test]
    fn high_is_an_average_above_a_hundred() {
        let stats = Stats { average: Some(101.0), ..Stats::default() };
        assert!(stats.is_high());
        assert!(!Stats { average: Some(100.0), ..stats }.is_high());
        assert!(!Stats::default().is_high());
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
            // A slow answer is more than 40 ms, and ten answers have to come before the first.
            prop_assert!(stats.spikes <= good.iter().filter(|&&time| time > 40).count());
            if times.iter().flatten().filter(|&&time| time <= 1000).count() <= 10 {
                prop_assert_eq!(stats.spikes, 0);
            }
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
