//! The speed test: ten small requests for the ping, then downloading and uploading, several at a time.
//!
//! It only runs when somebody asks ([`Gate::begin`]), and it ends by itself: every step has a time limit, and downloading
//! and uploading have a byte limit too.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::Clock;

/// The only server. It is part of the code, so no setting or answer can send the test elsewhere.
pub const HOST: &str = "speed.cloudflare.com";
/// Timed requests. One more goes first, uncounted, because it also opens the connection.
pub const PINGS: usize = 10;
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
/// All the pings together. A line that needs longer is too poor to measure.
pub const PING_TIME: Duration = Duration::from_secs(20);
/// Left out of the speed: a connection starts slowly.
const WARMUP: Duration = Duration::from_secs(1);
/// How often progress is told, and the longest the network is waited on, so that a stop is quick.
const TICK: Duration = Duration::from_millis(150);
/// The live speed is taken over this long.
const LIVE: Duration = Duration::from_secs(1);
/// Less after the warm-up than this is too little to go by, so the whole phase is counted.
const SHORTEST_WINDOW: Duration = Duration::from_millis(500);
const SHORTEST_PHASE: Duration = Duration::from_millis(100);
/// The clock is read at least every [`TICK`]. A step this long means the test was held up, by sleep for one, and what
/// it measured across that would be wrong.
const HELD_UP: Duration = Duration::from_secs(2);
/// What the window can show before the start.
pub const DATA_WARNING: &str = "A speed test uses up to about 200 MB of data. On a mobile plan, that counts against it.";

/// How one direction is measured.
struct Plan {
    phase: Phase,
    /// Requests at the same time, as browser speed tests do.
    lanes: usize,
    time: Duration,
    /// Ends a fast line early, so a test never uses much more.
    cap: u64,
    ask: Ask,
}

const DOWNLOAD: Plan =
    Plan { phase: Phase::Download, lanes: 4, time: Duration::from_secs(8), cap: 150_000_000, ask: Ask::Download(25_000_000) };
const UPLOAD: Plan =
    Plan { phase: Phase::Upload, lanes: 3, time: Duration::from_secs(6), cap: 50_000_000, ask: Ask::Upload(2_000_000) };

/// One request to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// GET this many bytes. 0 is a ping.
    Download(u64),
    /// POST this many random bytes.
    Upload(u64),
}

impl Ask {
    /// The body's length: what comes back for a download, what is sent for an upload.
    pub fn bytes(self) -> u64 {
        match self {
            Self::Download(bytes) | Self::Upload(bytes) => bytes,
        }
    }

    pub fn url(self) -> String {
        match self {
            Self::Download(bytes) => format!("https://{HOST}/__down?bytes={bytes}"),
            Self::Upload(_) => format!("https://{HOST}/__up"),
        }
    }
}

/// News about one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// More of the body arrived, or left.
    Moved(u64),
    /// The server answered "yes" and its answer has ended.
    Done,
    Failed(NetError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NetError {
    #[error("no connection")]
    Unreachable,
    #[error("the server answered {0}")]
    Status(u16),
    #[error("the server pointed somewhere else")]
    Redirected,
    #[error("the connection broke")]
    Broken,
    #[error("no answer in time")]
    Silent,
    #[error("the answer stopped too early")]
    Short,
}

/// The HTTPS side. None of these may block, except [`Network::wait`] for as long as it is told.
pub trait Network {
    /// Starts a request. `id` comes back with its news. Requests of one `lane` follow each other, on one connection.
    fn start(&mut self, id: u64, lane: usize, ask: Ask) -> Result<(), NetError>;
    /// The next news of any request, or `None` after `limit` without any.
    fn wait(&mut self, limit: Duration) -> Option<(u64, Event)>;
    /// Gives up every request still running.
    fn stop_all(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ping,
    Download,
    Upload,
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Ping => "ping",
            Self::Download => "download",
            Self::Upload => "upload",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub phase: Phase,
    /// Milliseconds for the ping, Mbit/s for the rest.
    pub value: f64,
    /// Of this phase, 0 to 1.
    pub fraction: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speeds {
    /// The middle one of the round trips.
    pub ping_ms: f64,
    pub jitter_ms: f64,
    pub down_mbps: f64,
    pub up_mbps: f64,
}

/// Why there is no result. The words are for people.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("The speed test was stopped")]
    Stopped,
    #[error("Can't reach the speed test server: {0}")]
    Unreachable(NetError),
    #[error("The {0} failed: {1}")]
    Failed(Phase, NetError),
    #[error("The speed test server sent more than was asked for")]
    TooLong,
    #[error("The {0} gave nothing that can be measured")]
    NothingMeasured(Phase),
    #[error("The {0} was held up, so its result would be wrong")]
    HeldUp(Phase),
}

/// How a test ended, and what it cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    /// Body bytes down and up, also of a test that failed or was stopped. Headers and encryption add a little.
    pub used_bytes: u64,
    pub result: Result<Speeds, Failure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("A speed test is already running")]
pub struct Busy;

/// The stop flag of the test that is running.
type Current = Arc<Mutex<Option<Arc<AtomicBool>>>>;

fn lock(current: &Current) -> MutexGuard<'_, Option<Arc<AtomicBool>>> {
    current.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets one test run at a time, and stops it. Its copies share that one.
#[derive(Debug, Clone, Default)]
pub struct Gate(Current);

impl Gate {
    pub fn begin(&self) -> Result<Run, Busy> {
        let mut current = lock(&self.0);
        if current.is_some() {
            return Err(Busy);
        }
        let stop = Arc::new(AtomicBool::new(false));
        *current = Some(stop.clone());
        Ok(Run { stop, current: self.0.clone() })
    }

    /// Ends the running test soon. Without one it does nothing.
    pub fn stop(&self) {
        if let Some(stop) = lock(&self.0).as_ref() {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// The permission to run one test. The next can begin when this is gone.
#[derive(Debug)]
pub struct Run {
    stop: Arc<AtomicBool>,
    current: Current,
}

impl Run {
    /// Runs the test, and blocks until it ends.
    pub fn run(self, network: &mut (impl Network + ?Sized), clock: &impl Clock, progress: impl FnMut(Progress)) -> Report {
        let mut test = Test { network, clock, progress, stop: &self.stop, used: 0, last_id: 0 };
        let result = test.all();
        Report { used_bytes: test.used, result }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        *lock(&self.current) = None;
    }
}

struct Test<'a, N: ?Sized, C, P> {
    network: &'a mut N,
    clock: &'a C,
    progress: P,
    stop: &'a AtomicBool,
    used: u64,
    last_id: u64,
}

/// A request on its way, and how much of its body is still to move.
#[derive(Clone, Copy)]
struct Flight {
    id: u64,
    left: u64,
}

impl<N: Network + ?Sized, C: Clock, P: FnMut(Progress)> Test<'_, N, C, P> {
    fn all(&mut self) -> Result<Speeds, Failure> {
        let pings = self.pings();
        self.network.stop_all();
        let (ping_ms, jitter_ms) = pings?;
        let down = self.transfer(&DOWNLOAD);
        self.network.stop_all();
        let down_mbps = down?;
        let up = self.transfer(&UPLOAD);
        self.network.stop_all();
        Ok(Speeds { ping_ms, jitter_ms, down_mbps, up_mbps: up? })
    }

    fn check_stop(&self) -> Result<(), Failure> {
        if self.stop.load(Ordering::Relaxed) { Err(Failure::Stopped) } else { Ok(()) }
    }

    fn start(&mut self, lane: usize, ask: Ask) -> Result<Flight, NetError> {
        self.last_id += 1;
        self.network.start(self.last_id, lane, ask)?;
        Ok(Flight { id: self.last_id, left: ask.bytes() })
    }

    /// Waits for news and counts every byte of it, also of a request that was given up.
    fn wait(&mut self, limit: Duration) -> Option<(u64, Event)> {
        let news = self.network.wait(limit);
        if let Some((_, Event::Moved(bytes))) = news {
            self.used = self.used.saturating_add(bytes);
        }
        news
    }

    /// Reads the clock, and ends the test if too long went by since `seen`.
    fn look(&self, seen: &mut Duration, phase: Phase) -> Result<Duration, Failure> {
        let now = self.clock.now();
        if now.saturating_sub(*seen) > HELD_UP {
            return Err(Failure::HeldUp(phase));
        }
        *seen = now;
        Ok(now)
    }

    /// The median round trip and the jitter.
    fn pings(&mut self) -> Result<(f64, f64), Failure> {
        let until = self.clock.now().saturating_add(PING_TIME);
        let mut times = Vec::with_capacity(PINGS);
        for i in 0..=PINGS {
            let time = self.ping(until)?;
            if i == 0 {
                continue;
            }
            // No answer crosses the internet in no time.
            if time.is_zero() {
                return Err(Failure::NothingMeasured(Phase::Ping));
            }
            let ms = time.as_secs_f64() * 1000.0;
            times.push(ms);
            (self.progress)(Progress { phase: Phase::Ping, value: ms, fraction: i as f64 / PINGS as f64 });
        }
        let jitter = crate::jitter(&times).unwrap_or(0.0);
        times.sort_by(f64::total_cmp);
        let middle = times.len() / 2;
        // An even number of them, so the middle is between two.
        Ok(((times[middle - 1] + times[middle]) / 2.0, jitter))
    }

    /// One round trip, given up after [`ANSWER_TIMEOUT`], or at `until` when all the pings took too long.
    fn ping(&mut self, until: Duration) -> Result<Duration, Failure> {
        const TOO_SLOW: Failure = Failure::Failed(Phase::Ping, NetError::Silent);
        self.check_stop()?;
        let started = self.clock.now();
        if started >= until {
            return Err(TOO_SLOW);
        }
        let mut seen = started;
        let flight = self.start(0, Ask::Download(0)).map_err(Failure::Unreachable)?;
        loop {
            self.check_stop()?;
            let now = self.look(&mut seen, Phase::Ping)?;
            let left = ANSWER_TIMEOUT.saturating_sub(now.saturating_sub(started)).min(until.saturating_sub(now));
            let news = self.wait(left.min(TICK));
            let now = self.look(&mut seen, Phase::Ping)?;
            let time = now.saturating_sub(started);
            let in_time = time <= ANSWER_TIMEOUT && now <= until;
            match news {
                Some((id, Event::Moved(bytes))) if id == flight.id && bytes > 0 => return Err(Failure::TooLong),
                Some((id, Event::Failed(error))) if id == flight.id => return Err(Failure::Unreachable(error)),
                Some((id, Event::Done)) if id == flight.id && in_time => return Ok(time),
                _ if time >= ANSWER_TIMEOUT => return Err(Failure::Unreachable(NetError::Silent)),
                _ if now >= until => return Err(TOO_SLOW),
                _ => {}
            }
        }
    }

    /// Mbit/s of one direction.
    fn transfer(&mut self, plan: &Plan) -> Result<f64, Failure> {
        self.check_stop()?;
        let start = self.clock.now();
        let end = start.saturating_add(plan.time);
        let mut seen = start;
        // What a lane said when it last gave up.
        let mut trouble = NetError::Broken;
        let mut lanes: Vec<Option<Flight>> =
            (0..plan.lanes).map(|lane| self.start(lane, plan.ask).map_err(|error| trouble = error).ok()).collect();
        let mut total = 0_u64;
        let mut warm = None;
        let mut marks = VecDeque::from([(start, 0_u64)]);
        let mut report = start.saturating_add(TICK);
        loop {
            self.check_stop()?;
            let now = self.look(&mut seen, plan.phase)?;
            if now >= end || total >= plan.cap {
                return rate(total, start, warm, now).ok_or(Failure::NothingMeasured(plan.phase));
            }
            if lanes.iter().all(Option::is_none) {
                return Err(Failure::Failed(plan.phase, trouble));
            }
            let news = self.wait(end.min(report).saturating_sub(now));
            let now = self.look(&mut seen, plan.phase)?;
            if let Some((id, event)) = news
                && let Some((lane, slot)) = lanes.iter_mut().enumerate().find(|(_, slot)| slot.is_some_and(|f| f.id == id))
                && let Some(flight) = slot
            {
                match event {
                    Event::Moved(bytes) => {
                        flight.left = flight.left.checked_sub(bytes).ok_or(Failure::TooLong)?;
                        total = total.saturating_add(bytes);
                    }
                    Event::Done if flight.left > 0 => {
                        trouble = NetError::Short;
                        *slot = None;
                    }
                    // The next one, unless the phase is over: it would only cost data.
                    Event::Done if now < end && total < plan.cap => {
                        *slot = self.start(lane, plan.ask).map_err(|error| trouble = error).ok();
                    }
                    Event::Done => *slot = None,
                    Event::Failed(error) => {
                        trouble = error;
                        *slot = None;
                    }
                }
            }
            if warm.is_none() && now.saturating_sub(start) >= WARMUP {
                warm = Some((now, total));
            }
            if now >= report {
                report = now.saturating_add(TICK);
                marks.push_back((now, total));
                while marks.front().is_some_and(|&(at, _)| now.saturating_sub(at) > LIVE) {
                    marks.pop_front();
                }
                let (at, before) = marks.front().copied().unwrap_or((now, total));
                let value = mbps(total - before, now.saturating_sub(at));
                let fraction = (now.saturating_sub(start).as_secs_f64() / plan.time.as_secs_f64()).min(1.0);
                (self.progress)(Progress { phase: plan.phase, value, fraction });
            }
        }
    }
}

fn mbps(bytes: u64, time: Duration) -> f64 {
    if time.is_zero() { 0.0 } else { bytes as f64 * 8.0 / 1e6 / time.as_secs_f64() }
}

/// The speed of a phase: after the warm-up if there is enough of it, else of all of it. `None` rather than a guess.
fn rate(total: u64, start: Duration, warm: Option<(Duration, u64)>, now: Duration) -> Option<f64> {
    let (from, before) = warm.filter(|&(at, _)| now.saturating_sub(at) >= SHORTEST_WINDOW).unwrap_or((start, 0));
    let time = now.saturating_sub(from);
    (time >= SHORTEST_PHASE && total > before).then(|| mbps(total - before, time))
}

/// What a download speed is good for.
pub fn speed_verdict(down_mbps: f64) -> &'static str {
    match down_mbps {
        v if v >= 100.0 => "Great: 4K on several screens and fast downloads",
        v if v >= 25.0 => "Good for 4K or HD streaming and video calls",
        v if v >= 8.0 => "OK for browsing and HD video on one screen",
        _ => "Slow: pages and video will lag",
    }
}

/// What a test's ping is good for.
pub fn ping_verdict(ping_ms: f64) -> &'static str {
    match ping_ms {
        v if v < 30.0 => "great for gaming",
        v if v < 60.0 => "fine for gaming and calls",
        v if v < 100.0 => "OK, games may feel laggy",
        _ => "high: calls and games will lag",
    }
}

#[cfg(test)]
mod tests;
