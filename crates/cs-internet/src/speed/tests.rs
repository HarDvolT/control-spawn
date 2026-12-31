use proptest::prelude::*;

use super::*;
use crate::Pretend;

/// Turns what an honest server would say into something else. `None`: the request is never heard of again.
type Lie = Box<dyn FnMut(usize, Ask, Event) -> Option<Event>>;

struct Flying {
    id: u64,
    lane: usize,
    ask: Ask,
    left: u64,
    at: Duration,
}

const NAP: Duration = Duration::from_secs(4);

/// A pretend server and line. Time only passes while it is waited on.
struct Server {
    clock: Pretend,
    ping: Duration,
    /// Bytes each lane moves at a time, and how long that takes.
    chunk: u64,
    gap: Duration,
    lie: Lie,
    refuse: Option<(Phase, NetError)>,
    /// The PC sleeps for [`NAP`] during one wait of this phase: after so many of them.
    nap: Option<(Phase, u32)>,
    flying: Vec<Flying>,
    asked: Vec<(usize, Ask)>,
    moved: u64,
    stops: usize,
}

fn phase_of(ask: Ask) -> Phase {
    match ask {
        Ask::Download(0) => Phase::Ping,
        Ask::Download(_) => Phase::Download,
        Ask::Upload(_) => Phase::Upload,
    }
}

impl Server {
    /// 40 Mbit/s down, 30 up and 20 ms away.
    fn new(clock: &Pretend) -> Self {
        Self {
            clock: clock.clone(),
            ping: ms(20),
            chunk: 12_500,
            gap: ms(10),
            lie: Box::new(|_, _, event| Some(event)),
            refuse: None,
            nap: None,
            flying: Vec::new(),
            asked: Vec::new(),
            moved: 0,
            stops: 0,
        }
    }

    fn lying(clock: &Pretend, lie: impl FnMut(usize, Ask, Event) -> Option<Event> + 'static) -> Self {
        Self { lie: Box::new(lie), ..Self::new(clock) }
    }

    fn delay(&self, ask: Ask) -> Duration {
        if ask.bytes() == 0 { self.ping } else { self.gap }
    }

    fn asked_for(&self, phase: Phase) -> usize {
        self.asked.iter().filter(|(_, ask)| phase_of(*ask) == phase).count()
    }
}

impl Network for Server {
    fn start(&mut self, id: u64, lane: usize, ask: Ask) -> Result<(), NetError> {
        if let Some((phase, error)) = self.refuse
            && phase == phase_of(ask)
        {
            return Err(error);
        }
        self.asked.push((lane, ask));
        let at = self.clock.now() + self.delay(ask);
        self.flying.push(Flying { id, lane, ask, left: ask.bytes(), at });
        Ok(())
    }

    fn wait(&mut self, limit: Duration) -> Option<(u64, Event)> {
        if let Some((phase, waits)) = &mut self.nap
            && self.flying.first().is_some_and(|f| phase_of(f.ask) == *phase)
        {
            *waits -= 1;
            if *waits == 0 {
                self.clock.pass(NAP);
                self.nap = None;
            }
        }
        let now = self.clock.now();
        let next = self.flying.iter().enumerate().min_by_key(|(_, f)| f.at).map(|(i, f)| (i, f.at));
        let Some((i, at)) = next.filter(|&(_, at)| at <= now + limit) else {
            self.clock.pass(limit);
            return None;
        };
        self.clock.pass(at.saturating_sub(now));
        let delay = self.delay(self.flying[i].ask);
        let flying = &mut self.flying[i];
        let bytes = self.chunk.min(flying.left);
        flying.left -= bytes;
        // Never in no time, or a lie that keeps a request open would stop the pretend clock.
        flying.at += delay.max(ms(1));
        let (id, lane, ask) = (flying.id, flying.lane, flying.ask);
        let honest = if bytes == 0 { Event::Done } else { Event::Moved(bytes) };
        let told = (self.lie)(lane, ask, honest);
        if !matches!(told, Some(Event::Moved(_))) {
            self.flying.remove(i);
        }
        if let Some(Event::Moved(bytes)) = told {
            self.moved = self.moved.saturating_add(bytes);
        }
        told.map(|event| (id, event))
    }

    fn stop_all(&mut self) {
        self.stops += 1;
        self.flying.clear();
    }
}

fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

fn test(server: &mut Server) -> Report {
    let clock = server.clock.clone();
    Gate::default().begin().unwrap().run(server, &clock, |_| {})
}

fn lied(lie: impl FnMut(usize, Ask, Event) -> Option<Event> + 'static) -> (Report, Server, Duration) {
    let clock = Pretend::default();
    let mut server = Server::lying(&clock, lie);
    let report = test(&mut server);
    (report, server, clock.now())
}

fn close(value: f64, wanted: f64) -> bool {
    (value - wanted).abs() < wanted / 50.0
}

#[test]
fn an_honest_line() {
    let clock = Pretend::default();
    let mut server = Server::new(&clock);
    let mut told = Vec::new();
    let report = Gate::default().begin().unwrap().run(&mut server, &clock, |p| told.push(p));
    let speeds = report.result.unwrap();
    assert!(close(speeds.ping_ms, 20.0), "{speeds:?}");
    assert!(speeds.jitter_ms.abs() < 1e-9);
    assert!(close(speeds.down_mbps, 40.0), "{speeds:?}");
    assert!(close(speeds.up_mbps, 30.0), "{speeds:?}");
    assert_eq!(report.used_bytes, server.moved);
    assert!((60_000_000..65_000_000).contains(&report.used_bytes), "{}", report.used_bytes);
    assert_eq!(server.asked_for(Phase::Ping), PINGS + 1);
    assert_eq!(server.stops, 3);
    for phase in [Phase::Ping, Phase::Download, Phase::Upload] {
        let of: Vec<_> = told.iter().filter(|p| p.phase == phase).collect();
        assert!(of.iter().all(|p| (0.0..=1.0).contains(&p.fraction)));
        assert!(of.windows(2).all(|pair| pair[0].fraction <= pair[1].fraction));
        assert!(of.last().unwrap().fraction > 0.9);
    }
    let last_down = told.iter().rfind(|p| p.phase == Phase::Download).unwrap();
    assert!(close(last_down.value, 40.0), "{last_down:?}");
}

#[test]
fn a_fast_line_ends_at_the_byte_limit() {
    let clock = Pretend::default();
    let mut server = Server { chunk: 1_250_000, ..Server::new(&clock) };
    let report = test(&mut server);
    let speeds = report.result.unwrap();
    // 150 MB in 0.31 s: thirty steps of 10 ms, and one lost where every lane ends a request and asks again.
    assert!(close(speeds.down_mbps, 150.0 * 8.0 / 0.31), "{speeds:?}");
    let limit = DOWNLOAD.cap + UPLOAD.cap;
    assert!((limit..=limit + 2 * 1_250_000).contains(&report.used_bytes), "{}", report.used_bytes);
    assert!(clock.now() < Duration::from_secs(2));
}

#[test]
fn every_lane_asks_again_when_its_request_is_done() {
    let clock = Pretend::default();
    let mut server = Server { chunk: 500_000, ..Server::new(&clock) };
    test(&mut server).result.unwrap();
    // 25 MB each, 150 MB in all.
    assert!(server.asked_for(Phase::Download) > DOWNLOAD.lanes);
    assert!(server.asked.iter().all(|&(lane, _)| lane < DOWNLOAD.lanes));
}

#[test]
fn a_stop_before_the_start_sends_nothing() {
    let clock = Pretend::default();
    let mut server = Server::new(&clock);
    let gate = Gate::default();
    let run = gate.begin().unwrap();
    gate.stop();
    let report = run.run(&mut server, &clock, |_| {});
    assert_eq!(report, Report { used_bytes: 0, result: Err(Failure::Stopped) });
    assert!(server.asked.is_empty());
}

#[test]
fn a_stop_in_the_middle_still_says_what_was_used() {
    for phase in [Phase::Ping, Phase::Download, Phase::Upload] {
        let clock = Pretend::default();
        let mut server = Server::new(&clock);
        let gate = Gate::default();
        let stopper = gate.clone();
        let report = gate.begin().unwrap().run(&mut server, &clock, |p| {
            if p.phase == phase {
                stopper.stop();
            }
        });
        assert_eq!(report.result, Err(Failure::Stopped));
        assert_eq!(report.used_bytes, server.moved);
        assert_eq!(report.used_bytes == 0, phase == Phase::Ping);
        assert_eq!(server.asked_for(Phase::Upload) == 0, phase != Phase::Upload);
        assert!(server.flying.is_empty());
    }
}

#[test]
fn one_at_a_time() {
    let gate = Gate::default();
    gate.stop();
    let first = gate.begin().unwrap();
    assert_eq!(gate.clone().begin().map(|_| ()), Err(Busy));
    gate.stop();
    drop(first);
    // The stop was for the first one only.
    let clock = Pretend::default();
    let report = gate.begin().unwrap().run(&mut Server::new(&clock), &clock, |_| {});
    assert!(report.result.is_ok());
    assert!(gate.begin().is_ok());
}

#[test]
fn no_server() {
    let clock = Pretend::default();
    let mut server = Server { refuse: Some((Phase::Ping, NetError::Unreachable)), ..Server::new(&clock) };
    assert_eq!(test(&mut server).result, Err(Failure::Unreachable(NetError::Unreachable)));
}

#[test]
fn a_server_that_says_nothing_is_given_up() {
    let (report, _, took) = lied(|_, _, _| None);
    assert_eq!(report.result, Err(Failure::Unreachable(NetError::Silent)));
    assert_eq!(took, ANSWER_TIMEOUT);
}

#[test]
fn an_answer_that_never_ends_is_given_up() {
    let (report, _, took) = lied(|_, _, _| Some(Event::Moved(0)));
    assert_eq!(report.result, Err(Failure::Unreachable(NetError::Silent)));
    assert_eq!(took, ANSWER_TIMEOUT);
}

#[test]
fn a_redirect_is_no_answer() {
    let (report, _, _) = lied(|_, _, _| Some(Event::Failed(NetError::Redirected)));
    assert_eq!(report.result, Err(Failure::Unreachable(NetError::Redirected)));
}

#[test]
fn a_ping_with_a_body_is_too_long() {
    // A sign-in page, say.
    let (report, _, _) = lied(|_, _, _| Some(Event::Moved(500)));
    assert_eq!(report, Report { used_bytes: 500, result: Err(Failure::TooLong) });
}

#[test]
fn an_answer_in_no_time_is_not_believed() {
    let clock = Pretend::default();
    let mut server = Server { ping: Duration::ZERO, ..Server::new(&clock) };
    assert_eq!(test(&mut server).result, Err(Failure::NothingMeasured(Phase::Ping)));
}

#[test]
fn short_answers_give_no_speed() {
    for phase in [Phase::Download, Phase::Upload] {
        let (report, server, _) = lied(move |_, ask, event| Some(if phase_of(ask) == phase { Event::Done } else { event }));
        assert_eq!(report.result, Err(Failure::Failed(phase, NetError::Short)));
        // No second try on a lane that was cut short.
        assert_eq!(server.asked_for(phase), if phase == Phase::Download { 4 } else { 3 });
    }
}

#[test]
fn more_than_asked_ends_the_test() {
    let (report, _, _) =
        lied(|_, ask, event| Some(if phase_of(ask) == Phase::Download { Event::Moved(u64::MAX) } else { event }));
    assert_eq!(report, Report { used_bytes: u64::MAX, result: Err(Failure::TooLong) });
}

#[test]
fn a_refusal_is_told() {
    let clock = Pretend::default();
    let mut server = Server { refuse: Some((Phase::Download, NetError::Status(429))), ..Server::new(&clock) };
    assert_eq!(test(&mut server).result, Err(Failure::Failed(Phase::Download, NetError::Status(429))));
}

#[test]
fn a_silent_download_gives_no_speed() {
    let (report, _, took) = lied(|_, ask, event| (phase_of(ask) != Phase::Download).then_some(event));
    assert_eq!(report.result, Err(Failure::NothingMeasured(Phase::Download)));
    assert!(took < DOWNLOAD.time + Duration::from_secs(1));
}

#[test]
fn a_download_that_stops_in_the_warm_up_gives_no_speed() {
    let mut chunks = 0;
    let (report, _, _) = lied(move |_, ask, event| {
        chunks += u32::from(phase_of(ask) == Phase::Download);
        (phase_of(ask) != Phase::Download || chunks <= 100).then_some(event)
    });
    assert_eq!(report.result, Err(Failure::NothingMeasured(Phase::Download)));
    assert_eq!(report.used_bytes, 100 * 12_500);
}

#[test]
fn one_broken_lane_leaves_the_others() {
    let (report, _, _) = lied(|lane, ask, event| {
        let broken = lane == 0 && phase_of(ask) == Phase::Download;
        Some(if broken { Event::Failed(NetError::Broken) } else { event })
    });
    assert!(close(report.result.unwrap().down_mbps, 30.0), "{report:?}");
}

#[test]
fn all_lanes_breaking_later_gives_no_speed() {
    let mut chunks = 0;
    let (report, _, _) = lied(move |_, ask, event| {
        chunks += u32::from(phase_of(ask) == Phase::Download);
        Some(if phase_of(ask) == Phase::Download && chunks > 1000 { Event::Failed(NetError::Broken) } else { event })
    });
    assert_eq!(report.result, Err(Failure::Failed(Phase::Download, NetError::Broken)));
}

#[test]
fn a_short_sleep_in_the_middle_of_a_wait_gives_no_result() {
    for (phase, waits) in [(Phase::Ping, 5), (Phase::Download, 1000), (Phase::Upload, 1000)] {
        let clock = Pretend::default();
        let mut server = Server { nap: Some((phase, waits)), ..Server::new(&clock) };
        let report = test(&mut server);
        assert_eq!(report.result, Err(Failure::HeldUp(phase)));
        assert_eq!(report.used_bytes, server.moved);
        assert!(server.nap.is_none() && server.flying.is_empty());
    }
}

#[test]
fn slow_pings_are_given_up_after_twenty_seconds() {
    let clock = Pretend::default();
    let mut server = Server { ping: Duration::from_secs(9), ..Server::new(&clock) };
    assert_eq!(test(&mut server).result, Err(Failure::Failed(Phase::Ping, NetError::Silent)));
    assert_eq!(clock.now(), PING_TIME);
    // The one that opens the connection, one that was timed and one that was cut off.
    assert_eq!(server.asked_for(Phase::Ping), 3);
}

#[test]
fn a_pc_that_slept_gets_no_speed() {
    let clock = Pretend::default();
    let mut server = Server::new(&clock);
    let sleep = clock.clone();
    let report = Gate::default().begin().unwrap().run(&mut server, &clock, |p| {
        if p.phase == Phase::Download {
            sleep.pass(Duration::from_secs(3600));
        }
    });
    assert_eq!(report.result, Err(Failure::HeldUp(Phase::Download)));
}

#[test]
fn the_speed_leaves_out_the_warm_up_when_it_can() {
    let at = Duration::from_millis;
    // 1 MB in the slow first second, 10 MB in the second after it.
    let speed = rate(11_000_000, at(0), Some((at(1000), 1_000_000)), at(2000)).unwrap();
    assert!((speed - 80.0).abs() < 1e-9);
    // Too little after the warm-up: all of it.
    let speed = rate(11_000_000, at(0), Some((at(1000), 1_000_000)), at(1100)).unwrap();
    assert!((speed - 80.0).abs() < 1e-9);
    assert_eq!(rate(1_000_000, at(0), Some((at(1000), 1_000_000)), at(2000)), None);
    assert_eq!(rate(1_000_000, at(0), None, at(50)), None);
    assert_eq!(rate(0, at(0), None, at(5000)), None);
}

#[test]
fn the_warning_says_what_the_limits_are() {
    let megabytes = (DOWNLOAD.cap + UPLOAD.cap) / 1_000_000;
    assert!(DATA_WARNING.contains(&format!("{megabytes} MB")));
}

#[test]
fn the_address_is_fixed() {
    assert_eq!(Ask::Download(7).url(), "https://speed.cloudflare.com/__down?bytes=7");
    assert_eq!(Ask::Upload(7).url(), "https://speed.cloudflare.com/__up");
}

#[test]
fn words_for_a_result() {
    assert!(speed_verdict(150.0).starts_with("Great"));
    assert!(speed_verdict(25.0).contains("4K"));
    assert!(speed_verdict(8.0).starts_with("OK"));
    assert!(speed_verdict(3.0).starts_with("Slow"));
    assert_eq!(ping_verdict(10.0), "great for gaming");
    assert_eq!(ping_verdict(150.0), "high: calls and games will lag");
}

proptest! {
    #[test]
    fn whatever_the_server_says_the_test_ends_and_counts_right(
        lies in prop::collection::vec(prop_oneof![300 => Just(0_u8), 1 => 1_u8..6], 1..400),
        chunk in 1_u64..2_000_000,
        gap in 5_u64..50,
        ping in 0_u64..12_000,
    ) {
        let clock = Pretend::default();
        let mut next = 0;
        let mut server = Server::lying(&clock, move |_, _, honest| {
            next += 1;
            match lies[next % lies.len()] {
                0 => Some(honest),
                1 => None,
                2 => Some(Event::Done),
                3 => Some(Event::Moved(0)),
                4 => Some(Event::Moved(u64::MAX)),
                _ => Some(Event::Failed(NetError::Broken)),
            }
        });
        (server.chunk, server.gap, server.ping) = (chunk, ms(gap), ms(ping));
        let report = test(&mut server);
        prop_assert_eq!(report.used_bytes, server.moved);
        prop_assert!(server.flying.is_empty());
        let longest = PING_TIME + DOWNLOAD.time + UPLOAD.time;
        prop_assert!(clock.now() <= longest);
        if let Ok(speeds) = report.result {
            for value in [speeds.ping_ms, speeds.down_mbps, speeds.up_mbps] {
                prop_assert!(value.is_finite() && value > 0.0);
            }
            prop_assert!(speeds.jitter_ms.is_finite() && speeds.jitter_ms >= 0.0);
        }
    }
}
