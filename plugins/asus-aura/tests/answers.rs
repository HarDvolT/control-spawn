//! Reading answers and setting up a board. All answers are made up.

mod common;

use common::*;
use controlspawn_asus_aura::*;
use proptest::prelude::*;
use std::time::Duration;

fn channel(n: u8) -> Question {
    Question::Channel(ChannelNumber::new(n).unwrap())
}

#[test]
fn questions_look_like_on_the_page() {
    assert_eq!(ask(Question::FirmwareName, &[&[]]).1, [report(&[0xEC, 0x82])]);
    assert_eq!(ask(Question::LayoutTable, &[&[]]).1, [report(&[0xEC, 0xB0])]);
    assert_eq!(ask(channel(7), &[&[]]).1, [report(&[0xEC, 0x31, 7]), report(&[0xEC, 0xB1])]);
    assert_eq!((ChannelNumber::new(0x0F).map(ChannelNumber::get), ChannelNumber::new(0x10)), (Some(0x0F), None));
}

#[test]
fn firmware_name() {
    let name = |text: &[u8]| ask(Question::FirmwareName, &[&report(&[&[0xEC, 0x02], text].concat())]).0;
    let read = |text| match name(text) {
        Ok(Some(Answer::FirmwareName(name))) => name.as_str().to_owned(),
        other => panic!("{other:?}"),
    };
    assert_eq!(read(b"TEST0-AB12-0000"), "TEST0-AB12-0000");
    // All sixteen letters used. What follows isn't part of the name.
    assert_eq!(read(b"0123456789ABCDEFxyz"), "0123456789ABCDEF");
    assert_eq!(read(b"TEST  "), "TEST");
    for bad in [&b""[..], b"   ", b"TE\nST", b"TEST\xFF", b"\x1B[2J"] {
        assert_eq!(name(bad), Err(AnswerError::BadFirmwareName), "{bad:?}");
    }
}

#[test]
fn layout_table() {
    let table = layout(&layout_report(2, 7, 3, [0, 2, 9], [0x78, 0x50, 9]));
    assert_eq!((table.header_count(), table.board_lights(), table.twelve_volt_headers()), (2, 7, 3));
    assert_eq!(Header::ALL.map(|h| table.header_mode(h)), [Some(HeaderMode::Gen1), Some(HeaderMode::Gen2), None]);
    assert_eq!(Header::ALL.map(|h| table.header_maximum(h).map(HeaderMaximum::get)), [Some(120), Some(80), None]);
    assert_eq!((table.table()[0x02], table.table()[0x0C]), (2, 0x50));
    let bad = |r: [u8; 65]| ask(Question::LayoutTable, &[&r]).0.unwrap_err();
    assert_eq!(bad(layout_report(4, 7, 3, [0; 3], [0x78; 3])), AnswerError::TooManyHeaders(4));
    assert_eq!(bad(layout_report(3, 2, 3, [0; 3], [0x78; 3])), AnswerError::ImpossibleBoardLights { lights: 2, twelve_volt: 3 });
}

#[test]
fn channel_kinds() {
    assert_eq!(listed(0, 0x11).kind(), ListedKind::BoardLight);
    assert_eq!(listed(5, 0x20).kind(), ListedKind::Header);
    assert_eq!(listed(5, 0x20).number().get(), 5);
    assert_eq!(listed(5, 0x00).kind(), ListedKind::Other(0));
    assert_eq!(listed(5, 0xF1).kind(), ListedKind::Other(0xF1));
}

#[test]
fn only_the_answer_to_the_open_question_counts() {
    let mut sender = Sender::new(Duration::ZERO);
    let answer = report(&[0xEC, 0x31, 5, 0x20]);
    assert_eq!(sender.receive(&answer), Ok(None), "nothing was asked");
    assert_eq!(sender.receive(&[1, 2, 3]), Ok(None), "nothing was asked");
    sender.ask(channel(5)).unwrap();
    assert_eq!(sender.receive(&answer), Ok(None), "the question hasn't gone out yet");
    assert!(matches!(sender.next(ms(4)), Next::Send(_)));
    sender.sent();
    assert_eq!(sender.receive(&answer), Ok(None), "only half of the question has gone out");
    assert!(matches!(sender.next(ms(8)), Next::Send(_)));
    sender.sent();
    assert_eq!(sender.ask(Question::LayoutTable), Err(AlreadyAsking));
    // A late answer about another channel, answers of other kinds, and something with another start.
    for other in [&[0xEC, 0x31, 4, 0x10][..], &[0xEC, 0x02, b'A'], &[0xEC, 0x30], &[0xEB, 0x31, 5, 0x20]] {
        assert_eq!(sender.receive(&report(other)), Ok(None));
    }
    // Something of the wrong length doesn't close the question.
    assert_eq!(sender.receive(&answer[..64]), Err(AnswerError::WrongLength(64)));
    assert!(matches!(sender.receive(&answer), Ok(Some(Answer::Channel(_)))));
    assert_eq!(sender.receive(&answer), Ok(None), "it was answered already");
    assert_eq!(sender.ask(Question::LayoutTable), Ok(()));
}

#[test]
fn connected_lights_come_from_the_user() {
    assert_eq!([0, 121, 256 + 48].map(ConnectedLights::told_by_user), [0, 121, 304].map(|n| Err(SetupError::BadCount(n))));
    assert_eq!([1, 120].map(|n| ConnectedLights::told_by_user(n).unwrap().get()), [1, 120]);
}

#[test]
fn boards_that_are_left_to_openrgb() {
    let count = |n| ConnectedLights::told_by_user(n).ok();
    let map = ChannelMap::rog_strix_b850f_as_seen_after_openrgb_start();
    let try_board = |r: [u8; 65], connected| Board::new(&layout(&r), map, connected);
    let ours = [count(48), count(36), None];

    let good = try_board(layout_report(3, 7, 0, [0; 3], [0x78; 3]), ours).unwrap();
    assert_eq!(Zone::ALL.map(|z| good.lights(z)), [Some(48), Some(36), None, Some(7)]);

    for mode in [1, 2] {
        // Header 3 has nothing on it. OpenRGB must still have the whole chip.
        let gen2 = layout_report(3, 7, 0, [0, 0, mode], [0x78; 3]);
        assert_eq!(try_board(gen2, ours), Err(SetupError::Gen2(Header::Three)));
    }
    let unknown = layout_report(3, 7, 0, [0, 3, 0], [0x78; 3]);
    assert_eq!(try_board(unknown, ours), Err(SetupError::UnknownMode(Header::Two, 3)));
    let small = layout_report(3, 7, 0, [0; 3], [40, 0x78, 0x78]);
    assert_eq!(try_board(small, ours), Err(SetupError::AboveMaximum { header: Header::One, count: 48, maximum: 40 }));
    let one = layout_report(1, 7, 0, [0; 3], [0x78; 3]);
    assert_eq!(try_board(one, ours), Err(SetupError::NoSuchHeader(Header::Two)));
    assert_eq!(try_board(report(&[0xEC, 0x30]), [None; 3]), Err(SetupError::NoLights));
}

#[test]
fn channels_from_the_chips_own_list() {
    let table = layout(&layout_report(3, 7, 0, [0; 3], [0x78; 3]));
    let switched = |map, connected: Option<u16>| {
        let connected = connected.map(|n| ConnectedLights::told_by_user(n).unwrap());
        let mut sender = Sender::new(Duration::ZERO);
        sender.drive(Board::new(&table, map, [connected, None, None]).unwrap(), ms(0));
        sender.show(&[(Zone::Board, &[Rgb::default(); 7])]).unwrap();
        let sent = drain(&mut sender, &mut ms(0));
        sent.iter().filter(|m| m[1] == 0x35).map(|m| m[2]).collect::<Vec<_>>()
    };
    // The shape the page gives for a ROG STRIX B760-F: the board is 0 to 2, the headers are 3 to 5.
    let list = [(0, 0x10), (1, 0x11), (2, 0x12), (3, 0x20), (4, 0x21), (5, 0x22), (6, 0x00)].map(|(n, kind)| listed(n, kind));
    assert_eq!(switched(ChannelMap::from_chip_list(&list), Some(10)), [0, 1, 2, 3, 4, 5]);
    assert_eq!(switched(ChannelMap::from_chip_list(&list), None), [0, 1, 2]);
    assert_eq!(switched(ChannelMap::rog_strix_b850f_as_seen_after_openrgb_start(), Some(10)), [0, 1]);
    let no_headers = ChannelMap::from_chip_list(&list[..3]);
    let connected = [ConnectedLights::told_by_user(10).ok(), None, None];
    assert_eq!(Board::new(&table, no_headers, connected), Err(SetupError::NoChannel(Zone::Header(Header::One))));
    assert_eq!(Board::new(&table, ChannelMap::from_chip_list(&[]), [None; 3]), Err(SetupError::NoChannel(Zone::Board)));
}

#[test]
fn only_the_chips_own_page() {
    assert!(is_light_controller(0x0B05, 0x19AF, 0xFF72));
    // Windows' lighting standard on the same chip.
    assert!(!is_light_controller(0x0B05, 0x19AF, 0x0059));
    assert!(!is_light_controller(0x0B05, 0x1939, 0xFF72));
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, failure_persistence: None, ..ProptestConfig::default() })]

    /// Whatever a device sends: no panic, and a board made from it stays inside the limits.
    #[test]
    fn anything_a_device_sends(
        question in 0..3u8,
        body in prop::collection::vec(any::<u8>(), 0..80),
        right_start in any::<bool>(),
        connected in 0..130u16,
    ) {
        let (question, start) = match question {
            0 => (Question::FirmwareName, [0xEC, 0x02]),
            1 => (Question::LayoutTable, [0xEC, 0x30]),
            _ => (channel(3), [0xEC, 0x31]),
        };
        let mut body = body;
        if right_start {
            body.resize(65, 0);
            body[..2].copy_from_slice(&start);
            // Keep some of them close enough to be a table.
            body[4 + 0x02] %= 5;
            for mode in [0x04, 0x0A, 0x10] { body[4 + mode] %= 4; }
        }
        let result = ask(question, &[&body]).0;
        if body.len() != 65 {
            prop_assert_eq!(&result, &Err(AnswerError::WrongLength(body.len())));
        }
        match result {
            Ok(Some(Answer::FirmwareName(name))) => prop_assert!((1..=16).contains(&name.as_str().len())),
            Ok(Some(Answer::Layout(table))) => {
                let map = ChannelMap::rog_strix_b850f_as_seen_after_openrgb_start();
                if let Ok(board) = Board::new(&table, map, [ConnectedLights::told_by_user(connected).ok(); 3]) {
                    for zone in HEADERS {
                        prop_assert!(board.lights(zone).is_none_or(|n| n <= 120));
                    }
                }
            }
            _ => {}
        }
    }
}
