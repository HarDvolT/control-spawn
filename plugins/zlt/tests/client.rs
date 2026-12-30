//! The client and the poller against a pretend router. All data is made up.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zlt::client::{RouterClient, Transport};
use zlt::error::RouterError;
use zlt::poll::Poller;
use zlt::protocol::request::Request;

const PASSWORD: &str = "made-up";
const TOKEN: &str = "example-token";

#[derive(Default)]
struct State {
    sent: Vec<Request>,
    login_reply: Option<Value>,
    signal_replies: VecDeque<Value>,
    devices_reply: Option<Result<Value, RouterError>>,
}

impl State {
    fn logins(&self) -> usize {
        self.sent.iter().filter(|r| matches!(r, Request::Login { .. })).count()
    }
}

#[derive(Clone, Default)]
struct FakeRouter(Rc<RefCell<State>>);

impl Transport for FakeRouter {
    fn send(&mut self, request: &Request) -> Result<Vec<u8>, RouterError> {
        let mut state = self.0.borrow_mut();
        state.sent.push(request.clone());
        let reply = match request {
            Request::GetToken => json!({"token": TOKEN}),
            Request::Login { .. } => match &state.login_reply {
                Some(reply) => reply.clone(),
                None if *request == Request::login("admin", PASSWORD, TOKEN) => {
                    json!({"success": true, "sessionId": "S".repeat(64)})
                }
                None => json!({"success": false, "message": "PASSWD_ERR"}),
            },
            Request::Signal { .. } => state.signal_replies.pop_front().unwrap_or_else(good_signal),
            Request::Devices { .. } => state.devices_reply.clone().unwrap_or(Ok(json!({"dhcp_list_info": []})))?,
        };
        Ok(reply.to_string().into_bytes())
    }
}

fn good_signal() -> Value {
    json!({"success": true, "RSRP_5G": "-95", "SINR_5G": "6", "signal_lvl": "3"})
}

fn failed(message: &str) -> Value {
    json!({"success": false, "message": message})
}

fn setup(password: &str) -> (Rc<RefCell<State>>, RouterClient<FakeRouter>) {
    let fake = FakeRouter::default();
    (fake.0.clone(), RouterClient::new(fake, password.to_owned().into()).unwrap())
}

#[test]
fn logs_in_once_and_reuses_the_session() {
    let (state, mut client) = setup(PASSWORD);
    assert_eq!(client.status().unwrap().summary.nr.rsrp, Some(-95.0));
    client.status().unwrap();
    let session = "S".repeat(64);
    assert_eq!(client.session(), session);
    assert_eq!(
        state.borrow().sent,
        [
            Request::GetToken,
            Request::login("admin", PASSWORD, TOKEN),
            Request::Signal { session: session.clone() },
            Request::Signal { session },
        ]
    );
}

#[test]
fn logs_in_again_when_the_session_ends() {
    for message in ["NO_AUTH", "LOGIN_TIMEOUT", "alreadyLogin"] {
        let (state, client) = setup(PASSWORD);
        state.borrow_mut().signal_replies.push_back(failed(message));
        let mut client = client.with_session("old".into());
        assert_eq!(client.status().unwrap().summary.bars, 3);
        assert_eq!(state.borrow().logins(), 1, "{message}");
    }
}

#[test]
fn saved_session_is_tried_first() {
    let (state, client) = setup(PASSWORD);
    client.with_session("saved".into()).status().unwrap();
    assert_eq!(state.borrow().sent, [Request::Signal { session: "saved".into() }]);
}

#[test]
fn session_lost_right_after_login_is_dropped() {
    for message in ["NO_AUTH", "alreadyLogin"] {
        let (state, mut client) = setup(PASSWORD);
        state.borrow_mut().signal_replies.extend([failed(message), failed(message)]);
        assert_eq!(client.status().unwrap_err(), RouterError::SessionRejected);
        assert_eq!(client.session(), "");
        assert_eq!(state.borrow().logins(), 2); // no endless loop
    }
}

#[test]
fn login_errors() {
    let (_, mut client) = setup("wrong");
    assert_eq!(client.status().unwrap_err(), RouterError::LoginRefused("PASSWD_ERR".into()));

    let (state, mut client) = setup(PASSWORD);
    state.borrow_mut().login_reply = Some(json!({"login_fail": "fail", "login_times": "1"}));
    assert_eq!(client.login().unwrap_err(), RouterError::LoginRefused(String::new()));

    state.borrow_mut().login_reply = Some(failed("alreadyLogin"));
    assert_eq!(client.login().unwrap_err(), RouterError::LoggedInElsewhere);

    let empty = RouterClient::new(FakeRouter::default(), String::new().into());
    assert_eq!(empty.err(), Some(RouterError::EmptyPassword));
}

#[test]
fn other_router_errors_are_passed_on() {
    let (state, mut client) = setup(PASSWORD);
    state.borrow_mut().signal_replies.push_back(failed("BUSY"));
    assert_eq!(client.status().unwrap_err(), RouterError::Router("BUSY".into()));
}

#[test]
fn makes_its_own_session_id_when_the_router_sends_none() {
    let (state, mut client) = setup(PASSWORD);
    state.borrow_mut().login_reply = Some(json!({"success": true}));
    client.login().unwrap();
    let first = client.session().to_owned();
    assert_eq!(first.len(), 64);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    client.login().unwrap();
    assert_ne!(client.session(), first);
}

#[test]
fn device_list_never_logs_in() {
    let (state, mut client) = setup(PASSWORD);
    assert_eq!(client.devices(), Ok(None));
    assert!(state.borrow().sent.is_empty());

    let mut client = client.with_session("old".into());
    state.borrow_mut().devices_reply = Some(Ok(failed("NO_AUTH")));
    assert_eq!(client.devices(), Ok(None));
    assert_eq!(state.borrow().logins(), 0);
}

#[test]
fn poller_reads_devices_once_a_minute() {
    let (state, client) = setup(PASSWORD);
    let (mut poller, start) = (Poller::new(client), Instant::now());
    let mut fresh_at = Vec::new();
    for second in (0..=120).step_by(2) {
        let update = poller.poll(start + Duration::from_secs(second));
        assert_eq!(update.next, Duration::from_secs(2));
        if update.devices.is_some() {
            fresh_at.push(second);
        }
    }
    assert_eq!(fresh_at, [0, 60, 120]);
    assert_eq!(state.borrow().logins(), 1);
}

#[test]
fn failed_device_list_keeps_the_signal() {
    let (state, client) = setup(PASSWORD);
    state.borrow_mut().devices_reply = Some(Err(RouterError::Unreachable("no answer in time")));
    let update = Poller::new(client).poll(Instant::now());
    assert!(update.status.is_ok());
    assert_eq!(update.devices, None);
}

#[test]
fn poller_backs_off_after_a_refused_password() {
    let (_, client) = setup("wrong");
    let (mut poller, now) = (Poller::new(client), Instant::now());
    let waits: Vec<_> = (0..7).map(|_| poller.poll(now).next.as_secs()).collect();
    assert_eq!(waits, [30, 60, 120, 240, 480, 600, 600]);
}
