//! What the ZLT router answers: each line of the input is the body of one reply. A pretend router, no network.

#![no_main]

use std::collections::{BTreeSet, VecDeque};

use control_spawn_fuzz::assert_shown;
use libfuzzer_sys::fuzz_target;
use serde_json::Value;
use zlt::client::{RouterClient, Transport};
use zlt::error::RouterError;
use zlt::protocol::cells::BestTracker;
use zlt::protocol::devices::{self, ConnectedDevice};
use zlt::protocol::reply;
use zlt::protocol::request::Request;
use zlt::protocol::signal::{self, Link};
use zlt::protocol::status::{self, Status};

struct Router {
    replies: VecDeque<Vec<u8>>,
    sent: Vec<Request>,
}

impl Transport for Router {
    fn send(&mut self, request: &Request) -> Result<Vec<u8>, RouterError> {
        // What the router sent may be part of what goes back, so it has to stay proper JSON.
        assert!(serde_json::from_slice::<Value>(&request.to_json()).is_ok());
        self.sent.push(request.clone());
        self.replies.pop_front().ok_or(RouterError::Unreachable("no more replies"))
    }
}

fn check_link(link: &Link) {
    assert!([link.rsrp, link.rsrq, link.sinr].into_iter().flatten().all(f64::is_finite));
    assert!(link.score().is_none_or(|score| score <= 100));
}

fn check_status(status: &Status) {
    let summary = &status.summary;
    assert!(summary.bars <= 5);
    assert!(summary.score.is_none_or(|score| score <= 100));
    check_link(&summary.lte);
    check_link(&summary.nr);
    assert!(status.scan.lte.tower.is_none_or(|(mast, _)| mast < 1 << 20));
    status.scan.neighbors.iter().for_each(|neighbor| check_link(&neighbor.link));
    let mut best = BestTracker::default();
    best.update(&status.scan, 0.0);
    best.update(&status.scan, 1.0);
    let score = summary.score.map(f64::from);
    let _ = signal::trend(&[(0.0, score), (5.0, score), (10.0, score)], 10.0);
}

fn check_devices(devices: &[ConnectedDevice]) {
    let mut seen = BTreeSet::new();
    for device in devices {
        assert!(seen.insert(&device.mac), "one device twice: {}", device.mac);
        assert_eq!(device.mac.len(), 17);
        assert!(device.mac.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F' | b':')));
        assert!(!device.ip.is_empty());
        assert!(device.name.as_deref().is_none_or(|name| !matches!(name, "" | "*" | "unknown")));
    }
}

fn check_error(error: &RouterError) {
    if let RouterError::LoginRefused(why) | RouterError::Router(why) = error {
        assert_shown(why, 120);
    }
}

fuzz_target!(|data: &[u8]| {
    // Each reader on the whole input, without the login in front of it.
    if let Ok(body) = reply::parse(data) {
        if let Ok(token) = reply::token(&body) {
            assert!(!token.is_empty());
            let login = Request::login("admin", "made-up-password", &token).to_json();
            let login: Value = serde_json::from_slice(&login).expect("our own message");
            assert_eq!(login["token"].as_str(), Some(token.as_str()));
        }
        match reply::login(&body) {
            Ok(session) => assert!(session.is_none_or(|session| !session.is_empty())),
            Err(error) => check_error(&error),
        }
        let _ = reply::session_lost(&body);
        assert_shown(&reply::message(&body), 120);
        check_status(&status::from_signal(&body));
        if let Some(devices) = devices::parse(&body) {
            check_devices(&devices);
        }
    }

    // The same lines as a conversation, with the login and session rules.
    let replies = data.split(|b| *b == b'\n').map(<[u8]>::to_vec).collect();
    let router = Router { replies, sent: Vec::new() };
    let Ok(mut client) = RouterClient::new(router, String::from("made-up-password").into()) else { return };
    if data.len() % 2 == 1 {
        client = client.with_session("made-up-session".to_owned());
    }
    for _ in 0..8 {
        let before = client.transport().sent.len();
        match client.status() {
            Ok(status) => check_status(&status),
            Err(error) => check_error(&error),
        }
        // A login, a reading, and once more if the session was lost.
        assert!(client.transport().sent.len() - before <= 6);
        let before = client.transport().sent.len();
        if let Ok(Some(devices)) = client.devices() {
            check_devices(&devices);
        }
        let asked = &client.transport().sent[before..];
        assert!(asked.len() <= 1 && asked.iter().all(|r| matches!(r, Request::Devices { .. })), "it must never log in");
        if client.transport().replies.is_empty() {
            break;
        }
    }
});
