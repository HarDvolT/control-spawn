//! What can be sent and what is believed. The numbers are written out again here, so a change in the crate doesn't
//! change the test.

use controlspawn_qmk::{Keyboard, ReplyError, VersionQuestion};
use proptest::prelude::*;

/// Every first byte of a report that may ever be sent to a keyboard: the protocol version question.
const ALLOWED: [u8; 1] = [0x01];

fn question() -> VersionQuestion {
    Keyboard::accept(0x1234, 0x0001, 0xFF60, 0x61).expect("a made-up keyboard").version_question()
}

/// Report id 0, an allowed first byte, then nothing.
fn may_be_sent(message: &[u8]) -> bool {
    message.len() == 33 && message[0] == 0 && ALLOWED.contains(&message[1]) && message[2..].iter().all(|b| *b == 0)
}

/// An answer: report id, first byte of the report, the two bytes of the version, then zeros.
fn answer(first: u8, version: u16) -> [u8; 33] {
    let mut bytes = [0; 33];
    bytes[1] = first;
    bytes[2..4].copy_from_slice(&version.to_be_bytes());
    bytes
}

/// The rules again, said another way.
fn expected(bytes: &[u8]) -> Result<u16, ReplyError> {
    if bytes.len() != 33 {
        return Err(ReplyError::Length(bytes.len()));
    }
    if bytes[0] != 0 {
        return Err(ReplyError::ReportId(bytes[0]));
    }
    let version = u16::from(bytes[2]) * 256 + u16::from(bytes[3]);
    let rest_is_zero = bytes[4..].iter().all(|b| *b == 0);
    match bytes[1] {
        0x01 if rest_is_zero && (1..256).contains(&version) => Ok(version),
        0x01 if rest_is_zero => Err(ReplyError::Version(version)),
        0xFF if rest_is_zero && version == 0 => Err(ReplyError::Unhandled),
        _ => Err(ReplyError::NotTheAnswer),
    }
}

/// The library has one way to make a message. The check is tried with every first byte, so that it can't pass by
/// letting everything through.
#[test]
fn every_first_byte() {
    for first in 0..=255u8 {
        let mut message = [0; 33];
        message[1] = first;
        assert_eq!(may_be_sent(&message), first == 0x01, "{first:02X}");
    }
    assert!(may_be_sent(question().as_bytes()));
}

#[test]
fn every_version_number() {
    for version in 0..=u16::MAX {
        let wanted = if (1..=255).contains(&version) { Ok(version) } else { Err(ReplyError::Version(version)) };
        assert_eq!(question().read(&answer(0x01, version)), wanted);
    }
}

#[test]
fn an_unhandled_answer_is_read_as_such() {
    assert_eq!(question().read(&answer(0xFF, 0)), Err(ReplyError::Unhandled));
    assert_eq!(question().read(&answer(0xFF, 12)), Err(ReplyError::NotTheAnswer));
}

#[test]
fn only_the_exact_length_is_read() {
    let mut long = answer(0x01, 12).to_vec();
    long.resize(80, 0);
    for length in (0..=80).filter(|length| *length != 33) {
        assert_eq!(question().read(&long[..length]), Err(ReplyError::Length(length)));
    }
    // A report without its id in front.
    assert_eq!(question().read(&answer(0x01, 12)[1..]), Err(ReplyError::Length(32)));
}

#[test]
fn an_answer_to_something_else_is_not_believed() {
    for first in 0..=255u8 {
        if first != 0x01 && first != 0xFF {
            assert_eq!(question().read(&answer(first, 12)), Err(ReplyError::NotTheAnswer), "{first:02X}");
        }
    }
    for position in 4..33 {
        let mut bytes = answer(0x01, 12);
        bytes[position] = 1;
        assert_eq!(question().read(&bytes), Err(ReplyError::NotTheAnswer), "{position}");
    }
    let mut bytes = answer(0x01, 12);
    bytes[0] = 1;
    assert_eq!(question().read(&bytes), Err(ReplyError::ReportId(1)));
}

proptest! {
    #[test]
    fn any_accepted_keyboard_gets_only_the_allowed_question(vendor: u16, product: u16) {
        if let Ok(keyboard) = Keyboard::accept(vendor, product, 0xFF60, 0x61) {
            prop_assert!(may_be_sent(keyboard.version_question().as_bytes()));
        }
    }

    #[test]
    fn any_bytes(bytes in prop::collection::vec(any::<u8>(), 0..100)) {
        prop_assert_eq!(question().read(&bytes), expected(&bytes));
    }

    /// Random bytes are almost never near a good answer, so these start from one and change a few.
    #[test]
    fn nearly_good_answers(
        version in any::<u16>(),
        changes in prop::collection::vec((0..33usize, prop_oneof![Just(0u8), Just(1), Just(0xFF), any::<u8>()]), 0..4),
    ) {
        let mut bytes = answer(0x01, version);
        for (position, value) in changes {
            bytes[position] = value;
        }
        prop_assert_eq!(question().read(&bytes), expected(&bytes));
    }
}
