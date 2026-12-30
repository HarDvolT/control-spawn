//! Colours, order and speed.

mod common;

use common::*;
use controlspawn_asus_aura::*;
use std::time::Duration;

const ONE: Zone = HEADERS[0];
const TWO: Zone = HEADERS[1];
const RED: Rgb = Rgb::new(255, 0, 0);
const BLUE: Rgb = Rgb::new(0, 0, 255);

/// A sender that already switched to direct mode for good: the first 30 s are over and `colour` is shown on header 1.
fn settled(colour: Rgb) -> (Sender, Duration) {
    let mut sender = Sender::new(Duration::ZERO);
    sender.drive(board(5, [48, 36, 0]), ms(0));
    let mut now = ms(40_000);
    let _ = sender.next(now);
    sender.show(&[(ONE, &[colour; 48])]).unwrap();
    drain(&mut sender, &mut now);
    (sender, now)
}

fn commands(sent: &[[u8; 65]]) -> Vec<[u8; 5]> {
    sent.iter().map(|m| [m[0], m[1], m[2], m[3], m[4]]).collect()
}

/// The example on the page: 48 lights on header 1.
#[test]
fn forty_eight_lights_are_three_messages() {
    let colours: Vec<Rgb> = (0..48).map(|n| Rgb::new(n + 1, n + 101, n + 201)).collect();
    let mut sender = Sender::new(Duration::ZERO);
    sender.drive(board(0, [48, 0, 0]), ms(0));
    sender.show(&[(ONE, &colours)]).unwrap();
    let sent = drain(&mut sender, &mut ms(0));
    let colour_bytes =
        |from: usize, to: usize| colours[from..to].iter().flat_map(|c| [c.red, c.green, c.blue]).collect::<Vec<_>>();
    assert_eq!(
        sent,
        [
            report(&[0xEC, 0x35, 1, 0, 0, 0xFF]),
            report(&[&[0xEC, 0x40, 0x00, 0x00, 0x14][..], &colour_bytes(0, 20)].concat()),
            report(&[&[0xEC, 0x40, 0x00, 0x14, 0x14][..], &colour_bytes(20, 40)].concat()),
            report(&[&[0xEC, 0x40, 0x80, 0x28, 0x08][..], &colour_bytes(40, 48)].concat()),
        ]
    );
}

#[test]
fn one_picture_for_the_owners_board_is_six_messages() {
    let mut sender = Sender::new(Duration::ZERO);
    sender.drive(board(5, [48, 36, 0]), ms(0));
    sender.show(&[(Zone::Board, &[RED; 5]), (TWO, &[RED; 36]), (ONE, &[RED; 48])]).unwrap();
    assert_eq!(
        commands(&drain(&mut sender, &mut ms(0))),
        [
            [0xEC, 0x35, 0, 0, 0],
            [0xEC, 0x35, 1, 0, 0],
            [0xEC, 0x35, 2, 0, 0],
            [0xEC, 0x40, 0x00, 0, 20],
            [0xEC, 0x40, 0x00, 20, 20],
            [0xEC, 0x40, 0x80, 40, 8],
            [0xEC, 0x40, 0x01, 0, 20],
            [0xEC, 0x40, 0x81, 20, 16],
            [0xEC, 0x40, 0x84, 0, 5],
        ]
    );
}

#[test]
fn only_whole_known_zones() {
    let mut sender = Sender::new(Duration::ZERO);
    assert_eq!(sender.show(&[(ONE, &[RED; 48])]), Err(ShowError::NoBoard));
    sender.drive(board(5, [48, 0, 0]), ms(0));
    for got in [0, 47, 49] {
        let error = ShowError::WrongCount { zone: ONE, expected: 48, got };
        assert_eq!(sender.show(&[(ONE, &vec![RED; got])]), Err(error));
    }
    // A good zone next to a bad one isn't taken over either.
    assert_eq!(sender.show(&[(ONE, &[RED; 48]), (TWO, &[RED])]), Err(ShowError::NoSuchZone(TWO)));
    assert_eq!(sender.next(ms(1000)), Next::Idle);
}

#[test]
fn never_more_than_250_messages_in_any_second() {
    let mut sender = Sender::new(Duration::ZERO);
    sender.drive(board(255, [120, 120, 120]), ms(0));
    let (mut now, mut times) = (Duration::ZERO, vec![]);
    for step in 0..12_000u32 {
        // New colours all the time, and an app that asks far too often.
        let colour = Rgb::new(step as u8, (step >> 8) as u8, 0);
        sender.show(&[(ONE, &[colour; 120]), (Zone::Board, &[colour; 255])]).unwrap();
        if let Next::Send(_) = sender.next(now) {
            times.push(now);
            sender.sent();
        }
        now += Duration::from_micros(250);
    }
    assert!(times[0] >= MESSAGE_GAP);
    assert!(times.windows(2).all(|t| t[1] - t[0] >= ms(4)));
    for (i, start) in times.iter().enumerate() {
        assert!(times[i..].iter().filter(|t| **t < *start + ms(1000)).count() <= 250);
    }
    // And it isn't slower than it has to be: one message every 4 ms for 3 s.
    assert_eq!(times.len(), 749);
}

#[test]
fn a_new_sender_is_no_way_around_the_pause() {
    for start in [Duration::ZERO, ms(5000), Duration::MAX] {
        let mut sender = Sender::new(start);
        sender.ask(Question::FirmwareName).unwrap();
        assert_eq!(sender.next(start), Next::Wait(ms(4)));
    }
}

#[test]
fn a_clock_that_goes_back_or_wild_changes_nothing() {
    let mut sender = Sender::new(ms(50_000));
    sender.drive(board(0, [48, 0, 0]), ms(50_000));
    sender.show(&[(ONE, &[RED; 48])]).unwrap();
    let Next::Send(_) = sender.next(ms(50_004)) else { panic!() };
    sender.sent();
    assert_eq!(sender.next(ms(50_001)), Next::Wait(ms(4)), "going back is no time at all");
    assert_eq!(sender.next(ms(50_003)), Next::Wait(ms(2)), "and it runs on from there");
    assert!(matches!(sender.next(ms(50_005)), Next::Send(_)));
    sender.sent();
    assert!(matches!(sender.next(Duration::MAX), Next::Send(_)));
    sender.sent();
    assert_eq!(sender.next(Duration::MAX), Next::Wait(ms(4)));
    assert_eq!(sender.next(Duration::ZERO), Next::Wait(ms(4)));
    assert!(matches!(sender.next(ms(4)), Next::Send(_)));
}

#[test]
fn nothing_goes_out_before_the_last_one_is_through() {
    let (mut sender, now) = settled(RED);
    sender.show(&[(ONE, &[BLUE; 48])]).unwrap();
    assert!(matches!(sender.next(now + ms(4)), Next::Send(_)));
    assert_eq!(sender.next(now + ms(500)), Next::Unfinished);
    sender.sent();
    assert!(matches!(sender.next(now + ms(500)), Next::Send(_)));
}

#[test]
fn the_newest_picture_wins_and_none_is_cut() {
    let (mut sender, mut now) = settled(RED);
    let green = Rgb::new(0, 255, 0);
    sender.show(&[(ONE, &[BLUE; 48]), (TWO, &[BLUE; 36])]).unwrap();
    now += ms(4);
    let Next::Send(first) = sender.next(now) else { panic!() };
    sender.sent();
    // Two more arrive while the blue one is going out. The green one is never seen, and blue is finished on both headers.
    sender.show(&[(ONE, &[green; 48]), (TWO, &[green; 36])]).unwrap();
    sender.show(&[(ONE, &[RED; 48]), (TWO, &[RED; 36])]).unwrap();
    let sent = drain(&mut sender, &mut now);
    let colours: Vec<_> = [vec![*first.as_bytes()], sent].concat().iter().map(|m| (m[2], [m[5], m[6], m[7]])).collect();
    let (red, blue) = ([255, 0, 0], [0, 0, 255]);
    let picture = |c| [(0x00, c), (0x00, c), (0x80, c), (0x01, c), (0x81, c)];
    assert_eq!(colours, [picture(blue), picture(red)].concat());
}

#[test]
fn an_unchanged_zone_is_skipped_and_a_still_picture_is_repeated_after_two_seconds() {
    let (mut sender, mut now) = settled(RED);
    sender.show(&[(TWO, &[RED; 36])]).unwrap();
    now += ms(500);
    sender.show(&[(ONE, &[RED; 48]), (TWO, &[BLUE; 36])]).unwrap();
    assert!(drain(&mut sender, &mut now).iter().all(|m| m[2] & 0x0F == 1));
    let Next::Wait(wait) = sender.next(now) else { panic!() };
    assert!(wait > ms(1400) && wait < ms(1500), "header 1 is the older one: {wait:?}");
    now += wait;
    let repeat = drain(&mut sender, &mut now);
    assert_eq!(repeat.len(), 3);
    assert!(repeat.iter().all(|m| m[2] & 0x0F == 0));
}

/// When direct mode was switched on, in seconds, with the app looking every 4 ms.
fn switches(sender: &mut Sender, now: &mut Duration, seconds: u64) -> Vec<u64> {
    let (start, mut found) = (*now, vec![]);
    while *now < start + ms(seconds * 1000) {
        if let Next::Send(message) = sender.next(*now) {
            if message.as_bytes()[1] == 0x35 {
                found.push((*now - start).as_secs());
            }
            sender.sent();
        }
        *now += ms(4);
    }
    found
}

#[test]
fn direct_mode_again_in_the_first_30_seconds_and_after_waking_up() {
    let mut sender = Sender::new(Duration::ZERO);
    sender.drive(board(0, [48, 0, 0]), ms(0));
    sender.show(&[(ONE, &[RED; 48])]).unwrap();
    let mut now = Duration::ZERO;
    assert_eq!(switches(&mut sender, &mut now, 100), [0, 5, 10, 15, 20, 30]);
    // Eight hours of sleep, and nobody called `next` in between.
    now += ms(8 * 3_600_000);
    sender.woke_up(now);
    assert_eq!(switches(&mut sender, &mut now, 100), [0, 5, 10, 15, 20, 30]);
    // Colours follow each switch right away, also if they didn't change.
    sender.woke_up(now);
    assert_eq!(commands(&drain(&mut sender, &mut now)).iter().map(|m| m[1]).collect::<Vec<_>>(), [0x35, 0x40, 0x40, 0x40]);
}

#[test]
fn missed_switches_do_not_pile_up() {
    let (mut sender, now) = settled(RED);
    // `settled` gave its first colours after 40 s: one switch then, and none left.
    assert_eq!(switches(&mut sender, &mut { now }, 60), [0; 0]);
}

#[test]
fn no_direct_mode_without_colours() {
    let mut sender = Sender::new(Duration::ZERO);
    sender.drive(board(5, [48, 0, 0]), ms(0));
    assert_eq!(sender.next(ms(5000)), Next::Idle, "the lights would only go dark");
}

#[test]
fn after_a_failure_a_pause_and_then_everything_again() {
    let (mut sender, mut now) = settled(RED);
    sender.show(&[(ONE, &[BLUE; 48])]).unwrap();
    now += ms(4);
    assert!(matches!(sender.next(now), Next::Send(_)));
    sender.failed();
    assert_eq!(sender.next(now), Next::Wait(ms(1000)));
    now += ms(1000);
    let sent = commands(&drain(&mut sender, &mut now));
    assert_eq!(
        sent.iter().map(|m| (m[1], m[3])).collect::<Vec<_>>(),
        [(0x35, 0), (0x35, 0), (0x35, 0), (0x40, 0), (0x40, 20), (0x40, 40)]
    );
}

#[test]
fn a_question_waits_for_the_zone_and_gives_up_after_a_second() {
    let (mut sender, mut now) = settled(RED);
    sender.show(&[(ONE, &[BLUE; 48]), (TWO, &[BLUE; 36])]).unwrap();
    now += ms(4);
    assert!(matches!(sender.next(now), Next::Send(_)));
    sender.sent();
    let question = Question::Channel(ChannelNumber::new(2).unwrap());
    sender.ask(question).unwrap();
    let order: Vec<_> = drain(&mut sender, &mut now).iter().map(|m| m[1]).collect();
    assert_eq!(order, [0x40, 0x40, 0x31, 0xB1, 0x40, 0x40], "after header 1, and its two halves stay together");
    let Next::Wait(wait) = sender.next(now) else { panic!() };
    now += wait;
    assert_eq!(sender.next(now), Next::NoAnswer(question));
    assert_eq!(sender.receive(&report(&[0xEC, 0x31, 2, 0x20])), Ok(None), "too late");
    assert_eq!(sender.ask(question), Ok(()));
}

#[test]
fn a_question_that_could_not_be_written_can_be_asked_again() {
    let mut sender = Sender::new(Duration::ZERO);
    sender.ask(Question::LayoutTable).unwrap();
    assert!(matches!(sender.next(ms(4)), Next::Send(_)));
    sender.failed();
    assert_eq!(sender.ask(Question::LayoutTable), Ok(()));
}

#[test]
fn stopping_finishes_the_zone_first() {
    let (mut sender, mut now) = settled(RED);
    sender.show(&[(ONE, &[BLUE; 48]), (TWO, &[BLUE; 36])]).unwrap();
    now += ms(4);
    assert!(matches!(sender.next(now), Next::Send(_)));
    sender.sent();
    sender.stop();
    assert_eq!(commands(&drain(&mut sender, &mut now)), [[0xEC, 0x40, 0x00, 20, 20], [0xEC, 0x40, 0x80, 40, 8]]);
    assert_eq!(sender.next(now + ms(9000)), Next::Idle);
}
