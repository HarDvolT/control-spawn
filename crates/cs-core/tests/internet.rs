//! The ping and the speed test in the core, with a pretend echo, network and connection. Nothing here sends anything.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::sleep;
use std::time::Duration;

use cs_core::core::{Core, Door};
use cs_core::internet::{METERED, Means};
use cs_core::serve;
use cs_internet::ping::Ping;
use cs_internet::speed::{Ask as Request, Event, NetError, Network};
use cs_ipc::core::{Ask, Internet, PingTarget, Snapshot, Speed, SpeedPhase};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{sleep as pause, timeout};

/// Far longer than anything here takes, also on a busy machine.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct World {
    pings: AtomicU32,
    google: AtomicU32,
    networks: AtomicU32,
    metered: AtomicBool,
    /// The network never ends a download, so a test runs until it is stopped.
    endless: AtomicBool,
}

struct Echo(Arc<World>);

impl Ping for Echo {
    fn ping(&mut self, to: Ipv4Addr, _: Duration) -> Option<Duration> {
        self.0.pings.fetch_add(1, Ordering::SeqCst);
        if to == Ipv4Addr::new(8, 8, 8, 8) {
            self.0.google.fetch_add(1, Ordering::SeqCst);
        }
        Some(Duration::from_millis(20))
    }
}

/// Answers every request in one piece, a little later.
struct Server {
    world: Arc<World>,
    asked: VecDeque<(u64, Request)>,
    moved: Option<u64>,
    /// Told when the test gives up its requests.
    stopped: mpsc::Sender<()>,
}

impl Network for Server {
    fn start(&mut self, id: u64, _: usize, ask: Request) -> Result<(), NetError> {
        self.asked.push_back((id, ask));
        Ok(())
    }

    fn wait(&mut self, limit: Duration) -> Option<(u64, Event)> {
        if let Some(id) = self.moved.take() {
            return Some((id, Event::Done));
        }
        let &(id, ask) = self.asked.front()?;
        let ping = ask.bytes() == 0;
        sleep(limit.min(Duration::from_millis(if ping { 5 } else { 40 })));
        if !ping && self.world.endless.load(Ordering::SeqCst) {
            return Some((id, Event::Moved(1000)));
        }
        self.asked.pop_front();
        if ping {
            return Some((id, Event::Done));
        }
        self.moved = Some(id);
        Some((id, Event::Moved(ask.bytes())))
    }

    fn stop_all(&mut self) {
        self.asked.clear();
        self.moved = None;
        let _ = self.stopped.send(());
    }
}

struct Running {
    world: Arc<World>,
    door: Door,
    stopped: mpsc::Receiver<()>,
}

fn start() -> Running {
    let world = Arc::new(World::default());
    let (stop, stopped) = mpsc::channel();
    let (mut core, door) = Core::new();
    let (its, cost) = (world.clone(), world.clone());
    core.use_internet(Means {
        pinger: Box::new(Echo(world.clone())),
        network: Arc::new(move || {
            its.networks.fetch_add(1, Ordering::SeqCst);
            let server = Server { world: its.clone(), asked: VecDeque::new(), moved: None, stopped: stop.clone() };
            Ok(Box::new(server) as Box<dyn Network>)
        }),
        metered: Arc::new(move || cost.metered.load(Ordering::SeqCst)),
        time: Arc::new(|| "14:05".into()),
    });
    tokio::spawn(core.run(std::future::pending()));
    Running { world, door, stopped }
}

async fn until(door: &Door, wanted: impl Fn(&Internet) -> bool) -> Internet {
    let mut snapshots = door.snapshots();
    let found = snapshots.wait_for(|snapshot: &Arc<Snapshot>| snapshot.internet.as_ref().is_some_and(&wanted));
    let found = timeout(PATIENCE, found).await.expect("it never came").unwrap();
    found.internet.clone().unwrap()
}

#[tokio::test]
async fn it_pings_only_while_a_window_shows_it() {
    let Running { world, door, .. } = start();
    let line = until(&door, |_| true).await;
    assert_eq!((line.ping.running, line.ping.pings, line.speed), (false, None, Speed::Never));
    pause(Duration::from_millis(200)).await;
    assert_eq!(world.pings.load(Ordering::SeqCst), 0);

    let (first, second) = (door.look(), door.look());
    let line = until(&door, |line| line.ping.pings.is_some()).await;
    let pings = line.ping.pings.unwrap();
    assert_eq!((pings.last_ms, pings.average_ms, pings.lost), (Some(20.0), Some(20.0), 0));
    drop(first);
    let sent = world.pings.load(Ordering::SeqCst);
    let goes_on = async {
        while world.pings.load(Ordering::SeqCst) < sent + 2 {
            pause(Duration::from_millis(100)).await;
        }
    };
    timeout(PATIENCE, goes_on).await.expect("one window still shows it");

    drop(second);
    let line = until(&door, |line| !line.ping.running).await;
    assert_eq!(line.ping.pings, None);
    let sent = world.pings.load(Ordering::SeqCst);
    // One may have been on its way. Had it gone on, there would be two by now.
    pause(Duration::from_millis(2500)).await;
    assert!(world.pings.load(Ordering::SeqCst) <= sent + 1);
}

#[tokio::test]
async fn the_switch_keeps_it_pinging_and_the_target_can_be_picked() {
    let Running { world, door, .. } = start();
    door.ask(Ask::KeepPinging { on: true }).await.unwrap();
    until(&door, |line| line.ping.keeps && line.ping.pings.is_some()).await;
    door.ask(Ask::SetPingTarget { target: PingTarget::Google }).await.unwrap();
    until(&door, |line| line.ping.target == PingTarget::Google && line.ping.pings.is_some()).await;
    assert!(world.google.load(Ordering::SeqCst) > 0);
    door.ask(Ask::KeepPinging { on: false }).await.unwrap();
    until(&door, |line| !line.ping.running && !line.ping.keeps).await;
    assert_eq!(world.networks.load(Ordering::SeqCst), 0, "a ping starts no speed test");
}

#[tokio::test]
async fn a_speed_test_runs_when_asked_for_and_says_what_it_found() {
    let Running { world, door, .. } = start();
    // Neither a look nor a switch nor a scene starts one.
    let _looking = door.look();
    door.ask(Ask::KeepPinging { on: true }).await.unwrap();
    door.reply(Ask::StartScene(cs_ipc::core::SceneName { name: "Night".into() })).await.unwrap();
    until(&door, |line| line.ping.pings.is_some()).await;
    assert_eq!(world.networks.load(Ordering::SeqCst), 0);

    door.ask(Ask::StartSpeedTest { metered: false }).await.unwrap();
    let line = until(&door, |line| matches!(line.speed, Speed::Done { .. } | Speed::Failed { .. })).await;
    let Speed::Done { ping_ms, down_mbps, up_mbps, used_bytes, at, .. } = line.speed else { panic!("{:?}", line.speed) };
    assert!(ping_ms > 0.0 && down_mbps > 0.0 && up_mbps > 0.0);
    assert_eq!((used_bytes, at.as_str()), (200_000_000, "14:05"));
    assert_eq!(world.networks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn one_test_at_a_time_and_it_can_be_stopped() {
    let Running { world, door, stopped } = start();
    world.endless.store(true, Ordering::SeqCst);
    door.ask(Ask::StartSpeedTest { metered: false }).await.unwrap();
    let downloads = |line: &Internet| matches!(line.speed, Speed::Running { phase: SpeedPhase::Download, .. });
    until(&door, downloads).await;
    let second = door.ask(Ask::StartSpeedTest { metered: false }).await.unwrap_err();
    assert!(second.message.contains("already running"), "{}", second.message);

    // The pings of the test gave theirs up already.
    while stopped.try_recv().is_ok() {}
    door.ask(Ask::StopSpeedTest {}).await.unwrap();
    let line = until(&door, |line| matches!(line.speed, Speed::Done { .. } | Speed::Failed { .. })).await;
    assert!(matches!(&line.speed, Speed::Failed { words, .. } if words == "Stopped."), "{:?}", line.speed);
    stopped.try_recv().expect("its requests were given up");
    assert_eq!(world.networks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_metered_connection_needs_a_second_yes() {
    let Running { world, door, .. } = start();
    world.metered.store(true, Ordering::SeqCst);
    world.endless.store(true, Ordering::SeqCst);
    let refused = door.ask(Ask::StartSpeedTest { metered: false }).await.unwrap_err();
    assert_eq!(refused.message, METERED);
    let line = until(&door, |line| line.metered).await;
    assert_eq!((line.speed, world.networks.load(Ordering::SeqCst)), (Speed::Never, 0));

    door.ask(Ask::StartSpeedTest { metered: true }).await.unwrap();
    until(&door, |line| matches!(line.speed, Speed::Running { .. })).await;
    door.ask(Ask::StopSpeedTest {}).await.unwrap();
}

#[tokio::test]
async fn a_core_without_a_network_says_so() {
    let (core, door) = Core::new();
    tokio::spawn(core.run(std::future::pending()));
    for ask in [Ask::StartSpeedTest { metered: true }, Ask::StopSpeedTest {}, Ask::KeepPinging { on: true }] {
        assert!(door.ask(ask).await.unwrap_err().message.contains("can't measure"));
    }
}

#[tokio::test]
async fn a_window_that_goes_away_no_longer_shows_it() {
    let Running { door, .. } = start();
    let (mut ours, theirs) = tokio::io::duplex(64 * 1024);
    let served = tokio::spawn(serve::serve(theirs, door.clone()));
    let lines = [
        r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"internet.show","params":{"shows":true}}"#,
    ];
    ours.write_all(format!("{}\n{}\n", lines[0], lines[1]).as_bytes()).await.unwrap();
    // Read along, or the pipe fills and the window counts as stuck.
    let (mut reader, writer) = tokio::io::split(ours);
    let reads = tokio::spawn(async move {
        let mut room = [0; 4096];
        while matches!(reader.read(&mut room).await, Ok(1..)) {}
    });
    until(&door, |line| line.ping.running).await;
    reads.abort();
    let _ = reads.await;
    drop(writer);
    until(&door, |line| !line.ping.running).await;
    timeout(PATIENCE, served).await.unwrap().unwrap().ok();
}
