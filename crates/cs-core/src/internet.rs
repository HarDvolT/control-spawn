//! Joins [`cs_internet`] to the core: the live ping on a thread of its own, and a speed test on another one, so that
//! nothing waits for the network. The ping runs only while a window shows it or the user switched it on, and a speed test
//! starts only in [`Internet::test`], which only the user's request reaches.

use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self as std_mpsc, RecvTimeoutError};
use std::time::{Duration, Instant};

use cs_internet::Clock;
use cs_internet::ping::{Monitor, Ping, Target};
use cs_internet::speed::{Failure, Gate, NetError, Network, Phase, Report};
use cs_ipc::core as wire;
use cs_ipc::rpc::{self, RpcError};
use cs_plugin_protocol::code;
use serde_json::json;
use tokio::sync::mpsc;

use crate::core::Answer;

/// The stretch of time the ping's numbers are about.
const SHOWN: Duration = Duration::from_secs(60);
/// How many pings go by before Windows is asked again whether the connection is metered.
const ASKS_COST_EVERY: u32 = 30;
/// What the window shows when a test is refused for that.
pub const METERED: &str = "Windows says this connection is metered. Press Speed test again to decide.";

type Shared<T> = Arc<dyn Fn() -> T + Send + Sync>;

/// What reaches the network and Windows. Tests bring pretend ones.
pub struct Means {
    pub pinger: Box<dyn Ping + Send>,
    /// A new one for each speed test, made and used on the test's own thread.
    pub network: Shared<io::Result<Box<dyn Network>>>,
    /// Whether the connection is metered. It may block.
    pub metered: Shared<bool>,
    /// The time of day, such as "14:05".
    pub time: Shared<String>,
}

/// News from the two threads.
#[derive(Debug)]
pub(crate) enum Heard {
    Ping(wire::PingTarget, wire::Pings),
    Metered(bool),
    Speed(wire::Speed),
}

enum Order {
    Run(bool),
    Target(Target),
}

struct Since(Instant);

impl Clock for Since {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

pub(crate) struct Internet {
    /// The ping thread ends when this is dropped.
    orders: std_mpsc::Sender<Order>,
    tell: mpsc::Sender<Heard>,
    network: Shared<io::Result<Box<dyn Network>>>,
    metered: Shared<bool>,
    time: Shared<String>,
    gate: Gate,
    view: wire::Internet,
}

impl Internet {
    pub(crate) fn new(means: Means, tell: mpsc::Sender<Heard>) -> Self {
        let (orders, for_pings) = std_mpsc::channel();
        let Means { pinger, network, metered, time } = means;
        let (its, cost) = (tell.clone(), metered.clone());
        // Without a thread there is no ping: it then only says that it runs.
        let _ = std::thread::Builder::new().name("ping".into()).spawn(move || pings(pinger, &cost, &for_pings, &its));
        Self { orders, tell, network, metered, time, gate: Gate::default(), view: wire::Internet::default() }
    }

    pub(crate) fn view(&self) -> &wire::Internet {
        &self.view
    }

    /// Whether any window shows the ping now.
    pub(crate) fn looked(&mut self, looked: bool) {
        let run = looked || self.view.ping.keeps;
        if run != self.view.ping.running {
            self.view.ping.running = run;
            self.view.ping.pings = None;
            let _ = self.orders.send(Order::Run(run));
        }
    }

    pub(crate) fn keep(&mut self, on: bool) {
        self.view.ping.keeps = on;
    }

    pub(crate) fn target(&mut self, target: wire::PingTarget) {
        if target == self.view.ping.target {
            return;
        }
        self.view.ping.target = target;
        self.view.ping.pings = None;
        let to = match target {
            wire::PingTarget::Cloudflare => Target::Cloudflare,
            wire::PingTarget::Google => Target::Google,
        };
        let _ = self.orders.send(Order::Target(to));
    }

    pub(crate) fn heard(&mut self, news: Heard) {
        match news {
            // One that was on its way when the ping stopped, or changed its target, is left out.
            Heard::Ping(target, pings) if self.view.ping.running && target == self.view.ping.target => {
                self.view.ping.pings = Some(pings);
            }
            Heard::Ping(..) => {}
            Heard::Metered(metered) => self.view.metered = metered,
            Heard::Speed(speed) => self.view.speed = speed,
        }
    }

    /// The user pressed for a speed test. `agreed` says that they also said yes to a metered connection. Answered once
    /// it is known whether it starts.
    pub(crate) fn test(&self, agreed: bool, answer: Answer) {
        let run = match self.gate.begin() {
            Ok(run) => run,
            Err(busy) => return drop(answer.send(Err(RpcError::new(code::NOT_ALLOWED, busy.to_string())))),
        };
        let (network, metered, time, tell) = (self.network.clone(), self.metered.clone(), self.time.clone(), self.tell.clone());
        let test = move || {
            let costs = metered();
            let _ = tell.blocking_send(Heard::Metered(costs));
            if costs && !agreed {
                drop(run);
                return drop(answer.send(Err(RpcError::new(code::NOT_ALLOWED, METERED))));
            }
            let start = wire::Speed::Running { phase: wire::SpeedPhase::Ping, value: 0.0, fraction: 0.0 };
            let _ = tell.blocking_send(Heard::Speed(start));
            let _ = answer.send(Ok(json!({})));
            let ended = match network() {
                Ok(mut network) => {
                    let report = run.run(&mut *network, &Since(Instant::now()), |progress| {
                        let now = wire::Speed::Running {
                            phase: phase(progress.phase),
                            value: progress.value,
                            fraction: progress.fraction,
                        };
                        // The next one says more, so a full channel loses nothing.
                        let _ = tell.try_send(Heard::Speed(now));
                    });
                    ended(report, &*time)
                }
                Err(why) => wire::Speed::Failed { words: format!("The speed test couldn't be started: {why}"), used_bytes: 0 },
            };
            let _ = tell.blocking_send(Heard::Speed(ended));
        };
        // Without a thread the answer is dropped, which the window hears as a no.
        let _ = std::thread::Builder::new().name("speed".into()).spawn(test);
    }

    pub(crate) fn stop_test(&self) {
        self.gate.stop();
    }
}

impl Drop for Internet {
    fn drop(&mut self) {
        self.gate.stop();
    }
}

/// What a core without a network says to a request about it.
pub(crate) fn without() -> RpcError {
    RpcError::new(rpc::code::INTERNAL, "This core can't measure the internet.")
}

fn pings(
    mut pinger: Box<dyn Ping + Send>,
    metered: &Shared<bool>,
    orders: &std_mpsc::Receiver<Order>,
    tell: &mpsc::Sender<Heard>,
) {
    let clock = Since(Instant::now());
    let mut monitor = Monitor::default();
    monitor.set_paused(true);
    let mut sent = 0_u32;
    loop {
        let order = match monitor.due() {
            None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => orders.recv_timeout(at.saturating_sub(clock.now())),
        };
        let news = match order {
            Ok(Order::Run(run)) => {
                monitor.set_paused(!run);
                sent = 0;
                run.then(|| Heard::Metered(metered()))
            }
            Ok(Order::Target(target)) => {
                monitor.set_target(target);
                None
            }
            Err(RecvTimeoutError::Timeout) => {
                if monitor.tick(&mut *pinger, &clock).is_none() {
                    continue;
                }
                sent = sent.wrapping_add(1);
                if sent.is_multiple_of(ASKS_COST_EVERY) && tell.blocking_send(Heard::Metered(metered())).is_err() {
                    return;
                }
                Some(Heard::Ping(target_of(monitor.target()), numbers(&monitor, clock.now())))
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if news.is_some_and(|news| tell.blocking_send(news).is_err()) {
            return;
        }
    }
}

fn target_of(target: Target) -> wire::PingTarget {
    match target {
        Target::Cloudflare => wire::PingTarget::Cloudflare,
        Target::Google => wire::PingTarget::Google,
    }
}

fn numbers(monitor: &Monitor, now: Duration) -> wire::Pings {
    let stats = monitor.stats(now, SHOWN);
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    wire::Pings {
        last_ms: monitor.samples().last().and_then(|sample| sample.ms),
        average_ms: stats.average,
        jitter_ms: stats.jitter,
        sent: count(stats.count),
        lost: count(stats.lost),
        spikes: count(stats.spikes),
    }
}

fn phase(phase: Phase) -> wire::SpeedPhase {
    match phase {
        Phase::Ping => wire::SpeedPhase::Ping,
        Phase::Download => wire::SpeedPhase::Download,
        Phase::Upload => wire::SpeedPhase::Upload,
    }
}

fn ended(report: Report, time: &dyn Fn() -> String) -> wire::Speed {
    let used_bytes = report.used_bytes;
    match report.result {
        Ok(speeds) => wire::Speed::Done {
            ping_ms: speeds.ping_ms,
            jitter_ms: speeds.jitter_ms,
            down_mbps: speeds.down_mbps,
            up_mbps: speeds.up_mbps,
            used_bytes,
            at: time(),
        },
        Err(why) => wire::Speed::Failed { words: words(why), used_bytes },
    }
}

fn words(why: Failure) -> String {
    match why {
        Failure::Stopped => "Stopped.".into(),
        Failure::Unreachable(NetError::Unreachable) | Failure::Failed(_, NetError::Unreachable) => "No connection.".into(),
        Failure::Unreachable(NetError::Silent) | Failure::Failed(_, NetError::Silent) => "No answer.".into(),
        other => format!("{other}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_without_a_result_says_why_in_a_few_words() {
        let says = |why| match ended(Report { used_bytes: 7, result: Err(why) }, &String::new) {
            wire::Speed::Failed { words, used_bytes: 7 } => words,
            other => panic!("{other:?}"),
        };
        assert_eq!(says(Failure::Stopped), "Stopped.");
        assert_eq!(says(Failure::Unreachable(NetError::Unreachable)), "No connection.");
        assert_eq!(says(Failure::Failed(Phase::Upload, NetError::Silent)), "No answer.");
        assert_eq!(says(Failure::TooLong), "The speed test server sent more than was asked for.");
    }
}
