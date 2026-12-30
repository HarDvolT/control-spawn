//! Shared by the tests. All data is made up, or typed from the shapes in docs/devices/asus-aura-19af.md. Nothing here was
//! recorded from a device.
#![allow(dead_code)]

use controlspawn_asus_aura::*;
use std::time::Duration;

pub const HEADERS: [Zone; 3] = [Zone::Header(Header::One), Zone::Header(Header::Two), Zone::Header(Header::Three)];

pub const fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// A pretend answer: the given start, the rest 0.
pub fn report(start: &[u8]) -> [u8; 65] {
    let mut report = [0; 65];
    report[..start.len()].copy_from_slice(start);
    report
}

/// A pretend layout answer. Positions are the page's, which count from the table's own start.
pub fn layout_report(headers: u8, board: u8, twelve_volt: u8, modes: [u8; 3], maximum: [u8; 3]) -> [u8; 65] {
    let mut r = report(&[0xEC, 0x30]);
    (r[4 + 0x02], r[4 + 0x1B], r[4 + 0x1D]) = (headers, board, twelve_volt);
    (r[4 + 0x04], r[4 + 0x0A], r[4 + 0x10]) = (modes[0], modes[1], modes[2]);
    (r[4 + 0x06], r[4 + 0x0C], r[4 + 0x12]) = (maximum[0], maximum[1], maximum[2]);
    r
}

/// Asks, plays the chip that answers with `reports`, and gives back the last result and the messages that were sent.
pub fn ask(question: Question, reports: &[&[u8]]) -> (Result<Option<Answer>, AnswerError>, Vec<[u8; 65]>) {
    let mut sender = Sender::new(Duration::ZERO);
    sender.ask(question).unwrap();
    let sent = drain(&mut sender, &mut ms(0));
    (reports.iter().map(|r| sender.receive(r)).last().unwrap(), sent)
}

pub fn layout(report: &[u8]) -> Layout {
    match ask(Question::LayoutTable, &[report]).0 {
        Ok(Some(Answer::Layout(layout))) => layout,
        other => panic!("{other:?}"),
    }
}

pub fn listed(number: u8, kind: u8) -> ListedChannel {
    let question = Question::Channel(ChannelNumber::new(number).unwrap());
    match ask(question, &[&report(&[0xEC, 0x31, number, kind])]).0 {
        Ok(Some(Answer::Channel(channel))) => channel,
        other => panic!("{other:?}"),
    }
}

/// A board with `board` lights and the given lights on its headers, 0 for none.
pub fn board(board: u8, headers: [u8; 3]) -> Board {
    let layout = layout(&layout_report(3, board, 0, [0; 3], [0x78; 3]));
    let connected = headers.map(|n| ConnectedLights::told_by_user(n.into()).ok());
    Board::new(&layout, ChannelMap::rog_strix_b850f_as_seen_after_openrgb_start(), connected).unwrap()
}

/// Lets `now` run and takes every message until there is a wait that isn't the pause between two messages.
pub fn drain(sender: &mut Sender, now: &mut Duration) -> Vec<[u8; 65]> {
    let mut sent = vec![];
    loop {
        match sender.next(*now) {
            Next::Send(message) => {
                sent.push(*message.as_bytes());
                sender.sent();
            }
            Next::Wait(wait) if wait <= MESSAGE_GAP => *now += wait,
            Next::Wait(_) | Next::Idle => return sent,
            other => panic!("{other:?}"),
        }
    }
}
