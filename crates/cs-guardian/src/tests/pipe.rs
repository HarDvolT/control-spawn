//! The pipe with a pretend PC behind it, and either a core that says whatever it likes or the real core's end.
//! Tokio's clock is paused, so waits take no real time and don't depend on a fast PC.

use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use cs_core::guardian::{Connect, link as core_link};
use cs_fan_logic::{Curve, CurveHeader, FanSettings, Point, Profile};
use cs_hw_nct67xx::HeaderRegs;
use cs_ipc::guardian::{CAUSE_REFUSED, Cause, FanGroup, FanMode, NOT_VERIFIED, SetMode};
use cs_ipc::line::LineDecoder;
use cs_ipc::rpc::{Message, RpcError, code};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, duplex};
use tokio::time::{Instant, sleep, timeout};

use super::pretend::{FULL, World, bios, two_fans};
use crate::pipe::{Pace, serve};
use crate::{CoreService, FanSetting, FanSide, Groups, Guardian, Pipe, PipeSide, State, link, listen};

const HELLO: &str = r#"{"protocol":1,"version":"0.0.0"}"#;

/// Header 2 is the radiator and header 3 the case, both confirmed. Header 4 is in the case group and nobody
/// confirmed it.
fn groups() -> Groups {
    let case = Some(FanGroup::CaseFans);
    Groups { of: [None, Some(FanGroup::Radiator), case, case, None, None], ..Groups::default() }
}

/// A core's end that sends what it is told to.
struct Raw {
    pipe: DuplexStream,
    lines: LineDecoder,
    last: u64,
}

impl Raw {
    fn open(side: &PipeSide) -> Self {
        let (pipe, mut theirs) = duplex(1 << 16);
        let side = side.clone();
        tokio::spawn(async move { serve(&mut theirs, &side, &mut Pace::default()).await });
        Self { pipe, lines: LineDecoder::default(), last: 0 }
    }

    async fn send(&mut self, text: &str) {
        self.pipe.write_all(format!("{text}\n").as_bytes()).await.unwrap();
    }

    async fn request(&mut self, method: &str, params: &str) {
        self.last += 1;
        let id = self.last;
        self.send(&format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#)).await;
    }

    /// None when the guardian has hung up.
    async fn reply(&mut self) -> Option<Result<Value, RpcError>> {
        let mut chunk = [0; 4096];
        loop {
            if let Some(line) = self.lines.next_line().unwrap() {
                let Ok(Message::Reply { result, .. }) = Message::parse(&line) else { panic!("{line}") };
                return Some(result);
            }
            match self.pipe.read(&mut chunk).await.unwrap() {
                0 => return None,
                n => self.lines.push(&chunk[..n]),
            }
        }
    }
}

/// The guardian with its pipe and a core that has said hello.
struct Rig {
    world: World,
    fans: FanSide,
    side: PipeSide,
    core: Raw,
}

impl Rig {
    async fn new(world: World, groups: Groups) -> Self {
        let (fans, side) = link(groups);
        let core = Raw::open(&side);
        let mut rig = Self { world, fans, side, core };
        rig.step();
        rig.ask("hello", HELLO).await.unwrap();
        rig
    }

    async fn driving() -> Self {
        Self::new(World::driving(), groups()).await
    }

    fn step(&mut self) {
        let fans = &mut self.fans;
        self.world.step_by(|guardian, input, ports| fans.step(guardian, input, ports));
    }

    fn run(&mut self, steps: u32) {
        for _ in 0..steps {
            self.step();
        }
    }

    /// Sends a request, and lets the guardian step once a second until the answer is there.
    async fn ask(&mut self, method: &str, params: &str) -> Result<Value, RpcError> {
        self.core.request(method, params).await;
        for _ in 0..20 {
            tokio::select! {
                biased;
                reply = self.core.reply() => return reply.expect("the guardian hung up"),
                () = sleep(Duration::from_secs(1)) => self.step(),
            }
        }
        panic!("no answer to {method}");
    }

    async fn set(&mut self, group: &str, mode: &str, cause: &str) -> Result<Value, RpcError> {
        self.ask("fans.setMode", &format!(r#"{{"group":"{group}","mode":"{mode}","cause":{cause}}}"#)).await
    }

    fn fans(&self) -> [FanSetting; 6] {
        self.world.guardian.settings().fans
    }
}

const USER: &str = r#"{"by":"user"}"#;

fn code_of(result: Result<Value, RpcError>) -> i64 {
    result.unwrap_err().code
}

#[tokio::test(start_paused = true)]
async fn a_mode_changes_the_confirmed_fans_of_the_group_and_no_other_header() {
    let mut rig = Rig::driving().await;
    let case = rig.world.chip.regs[2];
    assert_eq!(rig.set("Radiator", "Full", USER).await, Ok(json!({ "group": "Radiator", "mode": "Full" })));
    rig.run(10);
    assert_eq!((rig.world.chip.regs[1], rig.world.chip.regs[2]), (FULL, case));

    rig.set("Case fans", "Silent", USER).await.unwrap();
    rig.run(10);
    assert_eq!(rig.world.chip.regs[2], HeaderRegs { mode: 0, duty: 60 }, "23.5% of the silent curve at 45 °C");
    assert_eq!(rig.fans()[3], FanSetting::Bios, "asking for its group doesn't confirm a header");
    assert_eq!(rig.world.chip.regs[3], bios()[3]);
    assert_eq!(rig.world.chip.regs[6], FULL);
}

#[tokio::test(start_paused = true)]
async fn a_message_alone_writes_nothing() {
    let mut rig = Rig::driving().await;
    let (calls, regs, settings) = (rig.world.chip.calls, rig.world.chip.regs, rig.fans());
    rig.core.request("fans.setMode", r#"{"group":"Radiator","mode":"Full","cause":{"by":"user"}}"#).await;
    sleep(Duration::from_secs(1)).await;
    assert_eq!((rig.world.chip.calls, rig.world.chip.regs, rig.fans()), (calls, regs, settings));
}

#[tokio::test(start_paused = true)]
async fn only_allowed_causes_change_fans() {
    let mut rig = Rig::driving().await;
    for cause in [r#"{"by":"plugin","id":"com.example.lamp"}"#, r#"{"by":"rule","rule":"fryer done"}"#] {
        let before = rig.fans();
        assert_eq!(code_of(rig.set("Radiator", "Full", cause).await), CAUSE_REFUSED, "{cause}");
        assert_eq!(rig.fans(), before);
    }
    for cause in [
        r#"{"by":"scene","name":"Night"}"#,
        r#"{"by":"rule","rule":"lock"}"#,
        r#"{"by":"rule","rule":"game"}"#,
        r#"{"by":"rule","rule":"night"}"#,
    ] {
        assert!(rig.set("Radiator", "Turbo", cause).await.is_ok(), "{cause}");
    }
}

#[tokio::test(start_paused = true)]
async fn everything_the_core_sends_is_checked() {
    let mut rig = Rig::driving().await;
    let before = rig.fans();
    let user = r#""cause":{"by":"user"}"#;
    for (method, params, expected) in [
        ("fans.setMode", format!(r#"{{"group":"Pump","mode":"Silent",{user}}}"#), code::INVALID_PARAMS),
        ("fans.setMode", format!(r#"{{"group":"Radiator","mode":"Off",{user}}}"#), code::INVALID_PARAMS),
        ("fans.setMode", format!(r#"{{"group":"Radiator","mode":"Silent","percent":10,{user}}}"#), code::INVALID_PARAMS),
        ("fans.setMode", r#"{"group":"Radiator","mode":"Silent"}"#.into(), code::INVALID_PARAMS),
        ("fans.get", r#"{"header":7}"#.into(), code::INVALID_PARAMS),
        ("fans.setCurve", "{}".into(), code::METHOD_NOT_FOUND),
        ("fans.measure", r#"{"header":1}"#.into(), code::METHOD_NOT_FOUND),
        ("fans.confirm", r#"{"header":4}"#.into(), code::METHOD_NOT_FOUND),
        ("hello", HELLO.into(), code::INVALID_REQUEST),
    ] {
        assert_eq!(code_of(rig.ask(method, &params).await), expected, "{method} {params}");
    }
    assert_eq!(rig.fans(), before);
}

#[tokio::test(start_paused = true)]
async fn a_group_without_a_confirmed_fan_is_refused() {
    let mut rig = Rig::new(World::driving(), Groups::default()).await;
    let before = rig.fans();
    assert_eq!(code_of(rig.set("Radiator", "Full", USER).await), code::INVALID_PARAMS);
    assert_eq!(rig.fans(), before);
}

#[tokio::test(start_paused = true)]
async fn a_damaged_fan_stays_at_full_speed() {
    let mut settings = two_fans();
    settings.fans[1] = FanSetting::Damaged;
    let mut rig = Rig::new(World::new(settings), groups()).await;
    rig.run(10);
    assert_eq!(code_of(rig.set("Radiator", "Silent", USER).await), code::INVALID_PARAMS);
    rig.run(10);
    assert_eq!((rig.fans()[1], rig.world.chip.regs[1]), (FanSetting::Damaged, FULL));
    let shown = rig.ask("fans.get", "{}").await.unwrap();
    assert_eq!(shown["headers"][0], json!({ "header": 2, "group": "Radiator", "mode": null }));
}

#[tokio::test(start_paused = true)]
async fn a_curve_of_your_own_comes_back() {
    let points: Vec<Point> = (0..8).map(|i| Point { celsius: 30.0 + 10.0 * f64::from(i), percent: 70.0 }).collect();
    let mine = FanSettings { curve: Curve::new(&points).unwrap(), ..FanSettings::default() };
    let mut settings = two_fans();
    settings.fans[1] = FanSetting::Curve(mine);
    let mut rig = Rig::new(World::new(settings), groups()).await;
    rig.set("Radiator", "Silent", USER).await.unwrap();
    assert_ne!(rig.fans()[1], FanSetting::Curve(mine));
    rig.set("Radiator", "Custom", USER).await.unwrap();
    assert_eq!(rig.fans()[1], FanSetting::Curve(mine));
    // The case fan never had one.
    let before = rig.fans();
    assert_eq!(code_of(rig.set("Case fans", "Custom", USER).await), code::INVALID_PARAMS);
    assert_eq!(rig.fans(), before);
}

#[tokio::test(start_paused = true)]
async fn an_unverified_board_and_a_guardian_that_only_looks_refuse() {
    let mut other = World::new(two_fans());
    other.board.push('2');
    let mut rig = Rig::new(other, groups()).await;
    assert_eq!(code_of(rig.set("Radiator", "Full", USER).await), NOT_VERIFIED);
    assert_eq!(rig.ask("fans.get", "{}").await.unwrap()["state"], "notVerified");
    assert_eq!(rig.world.count("write"), 0);

    let mut looks = World::new(two_fans());
    looks.guardian = Guardian::new(two_fans(), true);
    let mut rig = Rig::new(looks, groups()).await;
    assert_eq!(code_of(rig.set("Radiator", "Full", USER).await), code::INVALID_REQUEST);
    assert_eq!(rig.ask("fans.get", "{}").await.unwrap()["state"], "observing");
    assert_eq!(rig.fans(), two_fans().fans);
}

/// The report's two fields for the user, and the core reads them by the same names.
#[tokio::test(start_paused = true)]
async fn what_the_user_is_to_be_told_is_shown() {
    let mut world = World::driving();
    world.restart();
    world.guard.refuses_start = true;
    let mut rig = Rig::new(world, groups()).await;
    rig.run(20);
    let shown = rig.ask("fans.get", "{}").await.unwrap();
    assert_eq!((&shown["earlierSpeeds"], &shown["guardKeepsFailing"]), (&json!(true), &json!(true)));
    let read: cs_core::guardian::Picture = serde_json::from_value(shown).unwrap();
    assert!(read.earlier_speeds && read.guard_keeps_failing);
}

#[tokio::test(start_paused = true)]
async fn another_protocol_may_only_look() {
    let (mut fans, side) = link(groups());
    let mut world = World::driving();
    world.step_by(|guardian, input, ports| fans.step(guardian, input, ports));
    let mut core = Raw::open(&side);
    core.request("hello", r#"{"protocol":2,"version":"9.0.0"}"#).await;
    assert_eq!(core.reply().await.unwrap().unwrap()["readOnly"], true);
    core.request("fans.get", "{}").await;
    assert_eq!(core.reply().await.unwrap().unwrap()["state"], "driving");
    core.request("fans.setMode", r#"{"group":"Radiator","mode":"Full","cause":{"by":"user"}}"#).await;
    assert_eq!(code_of(core.reply().await.unwrap()), code::INVALID_REQUEST);
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_does_not_start_right_is_ended() {
    let (_fans, side) = link(groups());
    for (method, params) in
        [("fans.get", "{}"), ("hello", r#"{"protocol":1}"#), ("hello", r#"{"protocol":1,"version":"0","admin":true}"#)]
    {
        let mut core = Raw::open(&side);
        core.request(method, params).await;
        assert!(core.reply().await.unwrap().is_err(), "{method} {params}");
        assert_eq!(core.reply().await, None);
    }
    let long = "x".repeat(cs_ipc::line::MAX_LINE + 1);
    for bad in ["", "not json", "[]", r#"{"jsonrpc":"2.0","method":"hello"}"#, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#, &long] {
        let mut core = Raw::open(&side);
        // It may be cut off before all of it is taken.
        let _ = core.pipe.write_all(format!("{bad}\n").as_bytes()).await;
        assert_eq!(core.reply().await, None, "{:.40}", bad);
    }
    // Says nothing at all.
    let since = Instant::now();
    assert_eq!(Raw::open(&side).reply().await, None);
    assert!(since.elapsed() >= Duration::from_secs(5));
}

#[tokio::test(start_paused = true)]
async fn before_the_first_step_there_is_nothing_to_show_or_change() {
    let (_fans, side) = link(groups());
    let mut core = Raw::open(&side);
    core.request("hello", HELLO).await;
    core.reply().await.unwrap().unwrap();
    for (method, params) in [("fans.get", "{}"), ("fans.setMode", r#"{"group":"Radiator","mode":"Full","cause":{"by":"user"}}"#)]
    {
        core.request(method, params).await;
        assert_eq!(code_of(core.reply().await.unwrap()), code::INTERNAL, "{method}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_that_was_given_up_is_not_done_later() {
    let mut rig = Rig::driving().await;
    let before = rig.fans();
    rig.core.request("fans.setMode", r#"{"group":"Radiator","mode":"Full","cause":{"by":"user"}}"#).await;
    // No step: the fan thread stands still.
    assert_eq!(code_of(rig.core.reply().await.unwrap()), code::INTERNAL);
    rig.run(3);
    assert_eq!(rig.fans(), before);
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_is_refused_at_once_and_one_step_empties_it() {
    let mut rig = Rig::driving().await;
    let ask = || SetMode { group: FanGroup::Radiator, mode: FanMode::Full, cause: Cause::User {} };
    let waiting: Vec<_> = (0..4).map(|_| rig.side.set_mode(ask()).unwrap()).collect();
    assert_eq!(rig.side.set_mode(ask()).unwrap_err().message, "The guardian is busy.");
    rig.step();
    for mut answer in waiting {
        assert_eq!(answer.try_recv(), Ok(Ok(())));
    }
}

/// As if the pipe's thread hung while it held the slot. A step that waited for it would never end.
#[tokio::test(start_paused = true)]
async fn a_pipe_that_hangs_does_not_hold_up_the_step() {
    let mut rig = Rig::driving().await;
    let slot = rig.side.slot.clone();
    let held = slot.lock().unwrap();
    rig.world.cpu = Some(95.0);
    rig.step();
    assert_eq!(rig.world.guardian.state(), State::Driving);
    assert_eq!(rig.world.chip.regs[1], FULL);
    drop(held);
}

#[tokio::test(start_paused = true)]
async fn a_core_that_reads_nothing_is_cut_off() {
    let (mut fans, side) = link(groups());
    let mut world = World::driving();
    world.step_by(|guardian, input, ports| fans.step(guardian, input, ports));
    // Too small for one reply.
    let (mut core, mut theirs) = duplex(32);
    let served = tokio::spawn(async move { serve(&mut theirs, &side, &mut Pace::default()).await });
    let hello = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"hello","params":{HELLO}}}"#);
    core.write_all(format!("{hello}\n").as_bytes()).await.unwrap();
    let ended = timeout(Duration::from_secs(60), served).await.unwrap().unwrap();
    assert_eq!(ended.unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[tokio::test(start_paused = true)]
async fn a_flood_is_taken_ten_a_second_and_the_fans_go_on() {
    let mut rig = Rig::driving().await;
    // The second in which hello was said is over.
    sleep(Duration::from_secs(2)).await;
    for _ in 0..100 {
        rig.core.request("fans.get", "{}").await;
    }
    let since = Instant::now();
    let mut answered = 0;
    while timeout(Duration::from_millis(900).saturating_sub(since.elapsed()), rig.core.reply()).await.is_ok() {
        answered += 1;
    }
    assert_eq!(answered, 10);
    rig.world.cpu = Some(95.0);
    rig.step();
    assert_eq!(rig.world.chip.regs[1], FULL);
    for _ in answered..100 {
        rig.core.reply().await.unwrap().unwrap();
    }
    assert!(since.elapsed() >= Duration::from_secs(9), "{:?}", since.elapsed());
}

/// The pipe as `listen` sees it: who comes, one after the other.
struct PretendPipe {
    coming: VecDeque<(u32, DuplexStream)>,
    now: Option<DuplexStream>,
}

impl Pipe for PretendPipe {
    async fn connect(&mut self) -> io::Result<u32> {
        let Some((process, stream)) = self.coming.pop_front() else { return std::future::pending().await };
        self.now = Some(stream);
        Ok(process)
    }

    fn disconnect(&mut self) -> io::Result<()> {
        self.now = None;
        Ok(())
    }
}

impl AsyncRead for PretendPipe {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context, buf: &mut ReadBuf) -> Poll<io::Result<()>> {
        Pin::new(self.now.as_mut().unwrap()).poll_read(cx, buf)
    }
}

impl AsyncWrite for PretendPipe {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(self.now.as_mut().unwrap()).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(self.now.as_mut().unwrap()).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(self.now.as_mut().unwrap()).poll_shutdown(cx)
    }
}

struct Service(u32);

impl CoreService for Service {
    fn process(&mut self) -> Option<u32> {
        Some(self.0)
    }
}

#[tokio::test(start_paused = true)]
async fn only_the_core_service_is_heard_and_it_may_come_back() {
    let (_fans, side) = link(groups());
    let mut ends = Vec::new();
    let mut coming = VecDeque::new();
    for process in [5, 7, 7] {
        let (mut ours, theirs) = duplex(4096);
        let hello = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"hello","params":{HELLO}}}"#);
        ours.write_all(format!("{hello}\n").as_bytes()).await.unwrap();
        // Hangs up after its hello, so that the next one gets its turn.
        ours.shutdown().await.unwrap();
        ends.push(ours);
        coming.push_back((process, theirs));
    }
    tokio::spawn(listen(PretendPipe { coming, now: None }, Service(7), side));
    let mut heard = Vec::new();
    for mut end in ends {
        let mut said = String::new();
        end.read_to_string(&mut said).await.unwrap();
        heard.push(said.contains(r#""readOnly":false"#));
    }
    assert_eq!(heard, [false, true, true]);
}

/// The real core's end, on a pipe in memory.
struct InMemory(PipeSide);

impl Connect for InMemory {
    type Pipe = DuplexStream;
    async fn connect(&mut self) -> io::Result<DuplexStream> {
        let (core, mut guardian) = duplex(4096);
        let side = self.0.clone();
        tokio::spawn(async move { serve(&mut guardian, &side, &mut Pace::default()).await });
        Ok(core)
    }
}

/// Lets the guardian step once a second until `done` gives something.
async fn stepping<T>(world: &mut World, fans: &mut FanSide, done: impl Future<Output = T>) -> T {
    tokio::pin!(done);
    for _ in 0..30 {
        tokio::select! {
            biased;
            got = &mut done => return got,
            () = sleep(Duration::from_secs(1)) => {
                world.step_by(|guardian, input, ports| fans.step(guardian, input, ports));
            }
        }
    }
    panic!("it never happened");
}

#[tokio::test(start_paused = true)]
async fn the_core_asks_and_shows() {
    let (mut fans, side) = link(groups());
    let mut world = World::driving();
    let (connection, core) = core_link();
    let running = tokio::spawn(connection.run(InMemory(side)));
    let mut shown = core.picture();

    let first = stepping(&mut world, &mut fans, async { shown.wait_for(Option::is_some).await.unwrap().clone() }).await;
    let first = first.unwrap();
    assert_eq!((first.state.as_str(), first.failsafe, first.restart_needed), ("driving", false, false));
    let headers: Vec<_> = first.headers.iter().map(|h| (h.header, h.group, h.mode)).collect();
    let standard = Some(FanMode::Standard);
    assert_eq!(headers, [(2, Some(FanGroup::Radiator), standard), (3, Some(FanGroup::CaseFans), standard)]);

    let ask = |cause| SetMode { group: FanGroup::Radiator, mode: FanMode::Turbo, cause };
    let refused = stepping(&mut world, &mut fans, core.set_mode(ask(Cause::Rule { rule: "fryer done".into() }))).await;
    assert_eq!(code_of(refused.map(|()| Value::Null)), CAUSE_REFUSED);
    stepping(&mut world, &mut fans, core.set_mode(ask(Cause::User {}))).await.unwrap();
    let turbo = |picture: &Option<std::sync::Arc<cs_core::guardian::Picture>>| {
        picture.as_ref().is_some_and(|p| p.headers[0].mode == Some(FanMode::Turbo))
    };
    stepping(&mut world, &mut fans, async { shown.wait_for(turbo).await.map(drop) }).await.unwrap();
    assert_eq!(
        world.guardian.settings().fans[CurveHeader::H2.index()],
        FanSetting::Curve(FanSettings { curve: Profile::Turbo.curve(), ..FanSettings::default() })
    );

    drop(core);
    timeout(Duration::from_secs(60), running).await.unwrap().unwrap();
}

struct NoGuardian;

impl Connect for NoGuardian {
    type Pipe = DuplexStream;
    async fn connect(&mut self) -> io::Result<DuplexStream> {
        Err(io::ErrorKind::NotFound.into())
    }
}

#[tokio::test(start_paused = true)]
async fn without_a_guardian_the_core_says_so_at_once() {
    let (connection, core) = core_link();
    tokio::spawn(connection.run(NoGuardian));
    let ask = SetMode { group: FanGroup::Radiator, mode: FanMode::Full, cause: Cause::User {} };
    let since = Instant::now();
    assert_eq!(core.set_mode(ask).await.unwrap_err().message, "The guardian isn't running.");
    assert!(since.elapsed() < Duration::from_secs(1));
    assert_eq!(*core.picture().borrow(), None);
}

/// Both real ends on a real pipe, on Windows. We are both processes, and our account stands for the core's and, as we
/// aren't SYSTEM, for the owner.
#[cfg(windows)]
#[tokio::test]
async fn both_ends_over_a_real_pipe() {
    use crate::Shows;
    use cs_core::guardian::GuardianPipe;

    let name = format!(r"\\.\pipe\controlspawn-guardian-test-both-{}", std::process::id());
    let us = cs_win::account().unwrap();
    let pipe = cs_win::guardian_pipe_as(&name, &us, &us).unwrap();
    let (mut fans, side) = link(groups());
    let mut world = World::driving();
    world.step_by(|guardian, input, ports| fans.step(guardian, input, ports));
    assert_eq!(side.picture().unwrap().state, Shows::Driving);
    tokio::spawn(listen(pipe, Service(std::process::id()), side));

    // Not the guardian's process: the core says nothing to it.
    let mut wrong = GuardianPipe { name: name.clone(), guardian: Box::new(|| Some(4)) };
    let error = wrong.connect().await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");

    let (connection, core) = core_link();
    // The one instance may still be letting the wrong one go. The link keeps trying.
    let right = GuardianPipe { name, guardian: Box::new(|| Some(std::process::id())) };
    tokio::spawn(connection.run(right));
    let mut shown = core.picture();
    let picture = timeout(Duration::from_secs(60), shown.wait_for(Option::is_some)).await.unwrap().unwrap().clone();
    assert_eq!(picture.unwrap().state, "driving");
}
