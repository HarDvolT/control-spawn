use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cs_model::{CapabilityKind, LightState};
use cs_plugin_sdk::prelude::{Device, Host, Plugin, Settings};
use tokio::io::DuplexStream;
use tokio::task::JoinHandle;

use super::*;

/// How one run of the pretend plugin goes.
#[derive(Clone, Copy, Debug)]
enum Run {
    Works,
    WontStart,
    /// It starts, and dies after this many seconds.
    Dies(u64),
    /// It opens the pipe and never says a word.
    Mute,
}

struct Lamp;

impl Plugin for Lamp {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];
    async fn start(&mut self, host: &Host, settings: &Settings) -> cs_plugin_sdk::Result<()> {
        if settings.contains_key("ask") {
            let secret = host.secret("token").await?;
            host.event(&secret.unwrap_or_default().chars().rev().collect::<String>(), None).await;
        }
        Ok(())
    }
    async fn discover(&mut self, host: &Host) -> cs_plugin_sdk::Result<()> {
        host.add(Device::light("1", "Lamp")).await
    }
    async fn light(&mut self, host: &Host, device: &str, set: LightSet) -> cs_plugin_sdk::Result<()> {
        host.shows(device, set.get()).await;
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Fake {
    runs: Arc<Mutex<VecDeque<Run>>>,
    started: Arc<AtomicU32>,
    alive: Arc<AtomicU32>,
}

struct Process {
    task: JoinHandle<()>,
    alive: Arc<AtomicU32>,
}

impl Drop for Process {
    fn drop(&mut self) {
        self.task.abort();
        self.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Launcher for Fake {
    type Pipe = DuplexStream;
    type Process = Process;
    async fn launch(&mut self) -> io::Result<(DuplexStream, Process)> {
        self.started.fetch_add(1, Ordering::SeqCst);
        let run = self.runs.lock().unwrap().pop_front().unwrap_or(Run::Works);
        if let Run::WontStart = run {
            return Err(io::Error::other("no such program"));
        }
        assert_eq!(self.alive.fetch_add(1, Ordering::SeqCst), 0, "two at once");
        let (ours, theirs) = tokio::io::duplex(4096);
        let task = tokio::spawn(async move {
            match run {
                Run::Mute => std::future::pending().await,
                Run::Dies(after) => {
                    let _ = timeout(Duration::from_secs(after), cs_plugin_sdk::serve(Lamp, theirs)).await;
                }
                _ => cs_plugin_sdk::serve(Lamp, theirs).await.unwrap(),
            }
        });
        Ok((ours, Process { task, alive: self.alive.clone() }))
    }
}

struct Core {
    fake: Fake,
    orders: mpsc::Sender<Order>,
    reports: mpsc::Receiver<Report>,
    runner: JoinHandle<()>,
}

impl Core {
    fn start(runs: &[Run], settings: Value) -> Self {
        let fake = Fake { runs: Arc::new(Mutex::new(runs.iter().copied().collect())), ..Fake::default() };
        let (orders, for_runner) = mpsc::channel(8);
        let (from_runner, reports) = mpsc::channel(1);
        let allowed = Allowed {
            id: "com.example.lamp".parse().unwrap(),
            capabilities: vec![CapabilityKind::Light],
            secrets: ["token".to_owned()].into(),
            notifications: false,
            hid: false,
            service: false,
        };
        let settings = settings.as_object().unwrap().clone();
        let runner = Runner::new(fake.clone(), allowed, "x".into(), settings, for_runner, from_runner);
        Self { fake, orders, reports, runner: tokio::spawn(runner.run()) }
    }

    async fn until<T>(&mut self, mut wanted: impl FnMut(&Report) -> Option<T>) -> T {
        let search = async {
            loop {
                let report = self.reports.recv().await.expect("the runner stopped");
                if let Some(found) = wanted(&report) {
                    return found;
                }
            }
        };
        timeout(Duration::from_secs(3600), search).await.expect("it never came")
    }

    async fn until_state(&mut self, wanted: impl Fn(State) -> bool) -> State {
        self.until(|r| if let Report::State(s) = r { wanted(*s).then_some(*s) } else { None }).await
    }

    async fn until_added(&mut self) -> DeviceId {
        self.until(|r| match r {
            Report::Plugin { event: Event::Added { device, .. }, .. } => Some(device.clone()),
            _ => None,
        })
        .await
    }

    async fn light(&mut self, device: &DeviceId) -> Result<(), RpcError> {
        let (done, result) = oneshot::channel();
        let set = LightSet::new(LightState { on: Some(true), ..LightState::default() }).unwrap();
        self.orders.send(Order::Light { device: device.clone(), set, done }).await.unwrap();
        result.await.unwrap()
    }
}

use serde_json::json;

#[tokio::test(start_paused = true)]
async fn a_lamp_goes_on() {
    let mut core = Core::start(&[], json!({}));
    let lamp = core.until_added().await;
    core.light(&lamp).await.unwrap();
    let shown = core
        .until(|r| match r {
            Report::Plugin { event: Event::Light { state, .. }, .. } => Some(state.on),
            _ => None,
        })
        .await;
    assert_eq!(shown, Some(true));
    // Quiet for an hour: the pings keep it alive.
    tokio::time::sleep(Duration::from_secs(3600)).await;
    core.light(&lamp).await.unwrap();
    assert_eq!(core.fake.started.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn after_a_crash_it_comes_back_and_the_lamp_with_it() {
    let mut core = Core::start(&[Run::Dies(3), Run::WontStart], json!({}));
    let lamp = core.until_added().await;
    let failed = core.until_state(|s| matches!(s, State::Failed { .. })).await;
    assert_eq!(core.fake.alive.load(Ordering::SeqCst), 0, "the old process is gone before the news");
    assert!(core.light(&lamp).await.is_err(), "an answer at once, not after a wait");
    let State::Failed { retry_at } = failed else { unreachable!() };
    assert!(retry_at >= Duration::from_secs(4));
    assert_eq!(core.until_added().await, lamp);
    core.light(&lamp).await.unwrap();
    assert_eq!(core.fake.started.load(Ordering::SeqCst), 3);
}

#[tokio::test(start_paused = true)]
async fn after_five_failures_it_stays_off_until_the_user_tries_again() {
    let mut core = Core::start(&[Run::Mute, Run::WontStart, Run::Dies(1), Run::Dies(0), Run::Mute], json!({}));
    core.until_state(|s| s == State::Disabled).await;
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!(core.fake.started.load(Ordering::SeqCst), 5);
    core.orders.send(Order::TurnOn).await.unwrap();
    core.until_added().await;
}

#[tokio::test(start_paused = true)]
async fn off_is_off_and_on_again_works_even_in_a_hurry() {
    let mut core = Core::start(&[], json!({}));
    core.until_added().await;
    core.orders.send(Order::TurnOff).await.unwrap();
    core.until_state(|s| s == State::Stopped).await;
    tokio::time::sleep(Duration::from_secs(3600)).await;
    assert_eq!((core.fake.started.load(Ordering::SeqCst), core.fake.alive.load(Ordering::SeqCst)), (1, 0));
    core.orders.send(Order::TurnOn).await.unwrap();
    core.until_added().await;
    core.orders.send(Order::TurnOff).await.unwrap();
    core.orders.send(Order::TurnOn).await.unwrap();
    core.until_state(|s| s == State::Stopping).await;
    core.until_added().await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_for_the_last_run_is_not_given_to_this_one() {
    let mut core = Core::start(&[Run::Dies(2)], json!({"ask":true}));
    let asks = |r: &Report| match r {
        Report::Plugin { run, event: Event::Asks { id, .. } } => Some((*run, *id)),
        _ => None,
    };
    let old = core.until(asks).await;
    let new = core.until(asks).await;
    assert_eq!((old.1, new.1), (1, 1), "the numbers start over, so only the run tells them apart");
    for ((run, id), value) in [(old, "wrong"), (new, "right")] {
        core.orders.send(Order::Answer { run, id, result: Ok(json!({"value":value})) }).await.unwrap();
    }
    let heard = core
        .until(|r| match r {
            Report::Plugin { event: Event::Happened { event, .. }, .. } => Some(event.clone()),
            _ => None,
        })
        .await;
    assert_eq!(heard, "thgir");
}

#[tokio::test(start_paused = true)]
async fn a_core_that_is_slow_to_listen_does_not_lose_its_plugins() {
    let mut core = Core::start(&[], json!({}));
    core.until(|r| matches!(r, Report::Plugin { event: Event::Ready { .. }, .. }).then_some(())).await;
    // One report fits in the queue. The runner now stands still with the next one in its hands.
    tokio::time::sleep(Duration::from_secs(600)).await;
    let lamp = core.until_added().await;
    tokio::time::sleep(Duration::from_secs(60)).await;
    core.light(&lamp).await.unwrap();
    assert_eq!(core.fake.started.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn when_the_core_goes_the_plugin_goes() {
    let mut core = Core::start(&[], json!({}));
    core.until_added().await;
    drop((core.orders, core.reports));
    timeout(Duration::from_secs(30), core.runner).await.unwrap().unwrap();
    assert_eq!(core.fake.alive.load(Ordering::SeqCst), 0);
}
