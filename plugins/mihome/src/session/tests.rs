use super::*;
use crate::packet::{decode, encode, hello, read_header};
use crate::pretend::{MS, id, token};

const SILENT: Status = Status::Offline(WhyOffline::Silent);

fn hello_from(device: u32, stamp: u32) -> Vec<u8> {
    let mut packet = hello();
    packet[8..12].copy_from_slice(&device.to_be_bytes());
    packet[12..16].copy_from_slice(&stamp.to_be_bytes());
    packet.to_vec()
}

fn answer(stamp: u32, message: Value) -> Vec<u8> {
    encode(id(123), stamp, &token(), message.to_string().as_bytes()).unwrap()
}

/// Sends the next packet, which has to be a command, and gives its number and time stamp.
fn sends_command(session: &mut Session, now: Moment) -> (u64, u32) {
    let Step::Send(packet) = session.next(now) else { panic!("no packet") };
    let message = decode(&packet, &token()).unwrap();
    let message: Value = serde_json::from_slice(&message[..message.len() - 1]).unwrap();
    (message["id"].as_u64().unwrap(), read_header(&packet).unwrap().stamp)
}

fn sends_hello(session: &mut Session, now: Moment) {
    assert_eq!(session.next(now), Step::Send(hello().to_vec()));
}

/// Has asked its first question at 0 s. The device's clock says 1000.
fn asked() -> Session {
    let mut session = Session::new(id(123), token());
    assert_eq!(session.next(MS(0)), Step::Ready);
    session.ask(Method::LampRead, json!([]));
    sends_hello(&mut session, MS(0));
    session.received(&hello_from(123, 1000), MS(0));
    assert_eq!(sends_command(&mut session, MS(0)), (1, 1000));
    session
}

#[test]
fn an_older_number_is_skipped_and_the_right_answer_still_counts() {
    let mut session = asked();
    session.received(&answer(1000, json!({ "id": 0, "result": ["old"] })), MS(100));
    session.received(&answer(1000, json!({ "id": 99, "result": ["other"] })), MS(100));
    assert_eq!(session.next(MS(100)), Step::WaitUntil(MS(2000)));
    session.received(&answer(1000, json!({ "id": 1, "result": ["new"] })), MS(200));
    assert_eq!(session.next(MS(200)), Step::Done(Outcome::Answer(json!(["new"]))));
    assert_eq!(session.changed(), Some(Status::Online));
}

#[test]
fn silence_is_tried_three_times_with_the_same_number_and_a_new_hello() {
    let mut session = asked();
    for (at, stamp) in [(2000, 1002), (4000, 1004)] {
        sends_hello(&mut session, MS(at));
        session.received(&hello_from(123, stamp), MS(at));
        assert_eq!(sends_command(&mut session, MS(at)), (1, stamp));
    }
    session.received(&answer(1004, json!({ "id": 1, "result": [] })), MS(4100));
    assert_eq!(session.next(MS(4100)), Step::Done(Outcome::Answer(json!([]))));
}

#[test]
fn a_late_answer_to_the_first_try_counts_while_the_second_says_hello() {
    let mut session = asked();
    sends_hello(&mut session, MS(2000));
    session.received(&answer(1002, json!({ "id": 1, "result": ["late"] })), MS(2500));
    assert_eq!(session.next(MS(2500)), Step::Done(Outcome::Answer(json!(["late"]))));
}

#[test]
fn a_device_that_disappears_is_looked_for_after_2_5_10_and_30_seconds() {
    let mut session = asked();
    sends_hello(&mut session, MS(2000));
    sends_hello(&mut session, MS(4000));
    assert_eq!(session.next(MS(6000)), Step::Done(Outcome::Unanswered));
    assert_eq!(session.changed(), Some(SILENT));
    let mut now = MS(6000);
    for wait in [2, 5, 10, 30, 30] {
        assert_eq!(session.next(now), Step::WaitUntil(now + MS(wait * 1000)));
        now += MS(wait * 1000);
        assert_eq!(session.next(now), Step::Ready);
        session.ask(Method::LampRead, json!([]));
        sends_hello(&mut session, now);
        now += ANSWER_WITHIN;
        assert_eq!(session.next(now), Step::Done(Outcome::Unanswered));
        assert_eq!(session.changed(), None, "it is told once");
    }
}

#[test]
fn an_answer_after_we_gave_up_brings_it_back_at_once() {
    let mut session = asked();
    sends_hello(&mut session, MS(2000));
    sends_hello(&mut session, MS(4000));
    assert_eq!(session.next(MS(6000)), Step::Done(Outcome::Unanswered));
    session.received(&answer(1006, json!({ "id": 1, "result": [] })), MS(6500));
    assert_eq!((session.changed(), session.next(MS(6500))), (Some(Status::Online), Step::Ready));
}

#[test]
fn a_no_is_asked_again_after_two_seconds_with_a_new_number() {
    let no = |number| answer(1000, json!({ "id": number, "error": { "message": "command\nerror" } }));
    let mut session = asked();
    session.received(&no(1), MS(100));
    assert_eq!(session.changed(), Some(Status::Online));
    assert_eq!(session.next(MS(100)), Step::WaitUntil(MS(2100)));
    session.received(&no(1), MS(200)); // The same "no" twice is one "no".
    assert_eq!(session.next(MS(200)), Step::WaitUntil(MS(2100)));
    assert_eq!(sends_command(&mut session, MS(2100)), (2, 1002));
    session.received(&no(2), MS(2200));
    assert_eq!(session.next(MS(2200)), Step::Done(Outcome::Refused("commanderror".into())));
    assert_eq!(session.changed(), None);
}

#[test]
fn another_device_at_the_address_never_gets_a_command() {
    let mut session = Session::new(id(123), token());
    session.next(MS(0));
    session.ask(Method::LampPower, json!([]));
    for at in [0, 2000, 4000] {
        sends_hello(&mut session, MS(at));
        session.received(&hello_from(456, 1000), MS(at));
    }
    assert_eq!(session.next(MS(6000)), Step::Done(Outcome::Unanswered));
    assert_eq!(session.changed(), Some(Status::Offline(WhyOffline::AnotherDeviceAnswered)));
}

#[test]
fn damaged_and_foreign_packets_are_skipped() {
    let mut session = asked();
    let good = answer(1000, json!({ "id": 1, "result": [] }));
    let mut damaged = good.clone();
    damaged[40] ^= 1;
    let foreign = encode(id(456), 1000, &token(), b"{\"id\":1,\"result\":[]}").unwrap();
    for packet in [&damaged[..], &foreign, b"", b"hello", &hello()] {
        session.received(packet, MS(10));
    }
    assert_eq!((session.changed(), session.next(MS(10))), (None, Step::WaitUntil(MS(2000))));
}

#[test]
fn the_time_stamp_keeps_up_and_never_runs_back() {
    let mut session = asked();
    let next = |session: &mut Session, stamp, at| {
        let number = session.last_number;
        session.received(&answer(stamp, json!({ "id": number, "result": [] })), MS(at - 500));
        assert!(matches!(session.next(MS(at - 500)), Step::Done(_)));
        session.ask(Method::LampRead, json!([]));
        sends_command(session, MS(at)).1
    };
    // An older or equal stamp doesn't throw away our half seconds. A newer one is taken over.
    assert_eq!(next(&mut session, 1000, 1500), 1001);
    assert_eq!(next(&mut session, 1001, 3000), 1003);
    assert_eq!(next(&mut session, 5000, 4500), 5000);
}

#[test]
fn a_time_stamp_over_the_edge_starts_at_zero() {
    assert_eq!(device_time((u32::MAX, MS(0)), MS(2000)), 1);
}

#[test]
fn a_dropped_second_try_leaves_room_for_the_next_question() {
    let mut session = asked();
    assert!(!session.drop_second_try(), "the first try is still on its way");
    session.received(&answer(1000, json!({ "id": 1, "error": {} })), MS(100));
    assert!(session.drop_second_try());
    assert_eq!(session.next(MS(1000)), Step::Ready);
}
