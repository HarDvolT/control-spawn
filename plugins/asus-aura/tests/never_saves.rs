//! Walks the messages that the public API can make, and checks each against a second, separately written copy of the list
//! in section 8 of docs/devices/asus-aura-19af.md. It uses nothing from the crate's own message code.

mod common;

use common::*;
use controlspawn_asus_aura::*;
use proptest::prelude::*;
use std::time::Duration;

/// `lights`: how many lights zones 0 to 4 have. `channels`: those that may be switched to direct mode.
fn check(bytes: &[u8; 65], lights: [usize; 5], channels: &[u8]) -> Result<(), String> {
    let rest_is_zero = |from: usize| bytes[from..].iter().all(|b| *b == 0);
    let fine = bytes[0] == 0xEC
        && match bytes[1] {
            0x82 | 0xB0 | 0xB1 => rest_is_zero(2),
            0x31 => bytes[2] <= 0x0F && rest_is_zero(3),
            0x35 => channels.contains(&bytes[2]) && bytes[3..6] == [0, 0, 0xFF] && rest_is_zero(6),
            0x40 => {
                let zone = usize::from(bytes[2] & 0x0F);
                let first = usize::from(bytes[3]) + if bytes[2] & 0x10 != 0 { 256 } else { 0 };
                let (count, show) = (usize::from(bytes[4]), bytes[2] & 0x80 != 0);
                matches!(zone, 0 | 1 | 2 | 4)
                    && bytes[2] & 0x60 == 0
                    && (1..=20).contains(&count)
                    && first + count <= lights[zone]
                    && show == (first + count == lights[zone])
                    && rest_is_zero(5 + 3 * count)
            }
            _ => false,
        };
    if fine { Ok(()) } else { Err(format!("not on the list: {bytes:02X?}")) }
}

fn check_all(sent: &[[u8; 65]], lights: [usize; 5], channels: &[u8]) {
    sent.iter().for_each(|bytes| check(bytes, lights, channels).unwrap());
}

/// The checker has to catch what it is there for.
#[test]
fn the_checker_refuses_everything_that_saves() {
    let lights = [48, 36, 0, 0, 7];
    for command in 0..=0xFF {
        let allowed = [0x82, 0xB0, 0xB1, 0x31].contains(&command);
        assert_eq!(check(&report(&[0xEC, command]), lights, &[0]).is_ok(), allowed, "{command:02X}");
    }
    let bad: [&[u8]; 14] = [
        &[0xEC, 0x3F, 0x55],
        &[0xEC, 0x3F, 0xAA],
        &[0xEC, 0x3E, 0x52, 0x53],
        &[0xEC, 0x52, 0x53, 0x00, 0x01],
        &[0xEC, 0x35, 0, 0, 1, 0xFF], // the look for when the PC is off
        &[0xEC, 0x35, 0, 0, 0, 1],    // a built-in effect
        &[0xEC, 0x35, 9, 0, 0, 0xFF], // a channel nobody named
        &[0xEC, 0x31, 0x10],
        &[0xEC, 0x40, 0x03, 0, 20], // there is no zone 3
        &[0xEC, 0x40, 0x00, 0, 21],
        &[0xEC, 0x40, 0x80, 40, 9], // one past the end
        &[0xEC, 0x40, 0x80, 0, 20], // "show" too early
        &[0xEC, 0x40, 0x00, 40, 8], // "show" missing
        &[0xEB, 0x82],
    ];
    for bytes in bad {
        assert!(check(&report(bytes), lights, &[0, 1]).is_err(), "{bytes:02X?}");
    }
}

#[test]
fn every_question() {
    let questions =
        [Question::FirmwareName, Question::LayoutTable].into_iter().chain(ChannelNumber::all().map(Question::Channel));
    let sent: Vec<_> = questions.flat_map(|q| ask(q, &[&[]]).1).collect();
    assert_eq!(sent.len(), 2 + 16 * 2);
    check_all(&sent, [0; 5], &[]);
}

/// Every light count a header or a board can have, each with both ways to choose channels and with the loudest colours.
#[test]
fn every_light_count() {
    let list: Vec<_> = (0..=0x0F).map(|n| listed(n, if n < 8 { 0x10 } else { 0x2F })).collect();
    let maps = [ChannelMap::rog_strix_b850f_as_seen_after_openrgb_start(), ChannelMap::from_chip_list(&list)];
    for (map, channels) in maps.into_iter().zip([vec![0, 1, 2, 3], (0..=0x0F).collect()]) {
        for count in 0..=255u8 {
            let layout = layout(&layout_report(3, count, 0, [0; 3], [0xFF; 3]));
            // 121 and up can't be given, so those rounds only test the board's own lights.
            let connected = ConnectedLights::told_by_user(count.into()).ok();
            assert_eq!(connected.is_some(), (1..=120).contains(&count));
            let Ok(board) = Board::new(&layout, map, [connected; 3]) else {
                assert_eq!(count, 0);
                continue;
            };
            let on_header = connected.map_or(0, |c| c.get().into());
            let lights = [on_header, on_header, on_header, 0, usize::from(count)];
            let mut sender = Sender::new(Duration::ZERO);
            sender.drive(board.clone(), ms(0));
            for zone in Zone::ALL {
                if let Some(n) = board.lights(zone) {
                    sender.show(&[(zone, &vec![Rgb::new(0x3F, 0x55, 0xFF); n])]).unwrap();
                }
            }
            let sent = drain(&mut sender, &mut ms(0));
            check_all(&sent, lights, &channels);
            // Everything arrived: each channel once, and each light once.
            let switched: Vec<u8> = sent.iter().filter(|m| m[1] == 0x35).map(|m| m[2]).collect();
            assert!(switched.iter().all(|c| channels.contains(c)) && !switched.is_empty());
            let coloured: usize = sent.iter().filter(|m| m[1] == 0x40).map(|m| usize::from(m[4])).sum();
            assert_eq!(coloured, lights.iter().sum::<usize>());
        }
    }
}

#[derive(Debug, Clone)]
enum Act {
    Ask(u8),
    Show(usize, Rgb),
    Drive,
    Stop,
    Wake,
    Hear(Vec<u8>),
    /// Move the clock, backwards too, and take what comes. `false`: say that writing failed.
    Next(i64, bool),
}

fn act() -> impl Strategy<Value = Act> {
    prop_oneof![
        1 => (0..18u8).prop_map(Act::Ask),
        1 => (0..4usize, any::<[u8; 3]>()).prop_map(|(z, [r, g, b])| Act::Show(z, Rgb::new(r, g, b))),
        1 => Just(Act::Drive),
        1 => Just(Act::Stop),
        1 => Just(Act::Wake),
        1 => prop::collection::vec(any::<u8>(), 0..70).prop_map(Act::Hear),
        6 => (-3..9i64, prop::bool::weighted(0.95)).prop_map(|(t, ok)| Act::Next(t, ok)),
        2 => (0..40_000i64, Just(true)).prop_map(|(t, ok)| Act::Next(t, ok)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, failure_persistence: None, ..ProptestConfig::default() })]

    /// Any use of the sender, in any order: only allowed messages, 4 ms apart, and no zone is ever cut.
    #[test]
    fn any_order_of_calls(acts in prop::collection::vec(act(), 1..400)) {
        let board = board(5, [48, 36, 0]);
        let mut sender = Sender::new(Duration::ZERO);
        sender.drive(board.clone(), ms(0));
        // Time that really passed since the last message. Steps back don't count.
        let (mut now, mut passed, mut open_zone) = (0i64, 0i64, None);
        for act in acts {
            match act {
                Act::Ask(n) => {
                    let _ = sender.ask(match n {
                        16 => Question::FirmwareName,
                        17 => Question::LayoutTable,
                        n => Question::Channel(ChannelNumber::new(n).unwrap()),
                    });
                }
                Act::Show(zone, colour) => {
                    let zone = Zone::ALL[zone];
                    let _ = sender.show(&[(zone, &vec![colour; board.lights(zone).unwrap_or(1)])]);
                }
                Act::Drive => sender.drive(board.clone(), ms(now as u64)),
                Act::Stop => sender.stop(),
                Act::Wake => sender.woke_up(ms(now as u64)),
                Act::Hear(bytes) => { let _ = sender.receive(&bytes); }
                Act::Next(step, ok) => {
                    now = (now + step).max(0);
                    passed += step.max(0);
                    let Next::Send(message) = sender.next(ms(now as u64)) else { continue };
                    let bytes = message.as_bytes();
                    prop_assert!(check(bytes, [48, 36, 0, 0, 5], &[0, 1, 2]).is_ok(), "{bytes:02X?}");
                    prop_assert!(passed >= 4);
                    passed = 0;
                    if let Some((zone, next)) = open_zone {
                        prop_assert_eq!((bytes[1], bytes[2] & 0x0F, bytes[3]), (0x40, zone, next));
                    } else if bytes[1] == 0x40 {
                        prop_assert_eq!(bytes[3], 0);
                    }
                    open_zone = (ok && bytes[1] == 0x40 && bytes[2] & 0x80 == 0).then(|| (bytes[2], bytes[3] + bytes[4]));
                    if ok { sender.sent() } else { sender.failed() }
                }
            }
        }
    }
}
