//! Every packet here is made up from LIFX's public documentation. None was recorded from a device.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use lifx::*;
use proptest::prelude::*;

const SERIAL: [u8; 6] = [0x02, 0x00, 0x00, 0x12, 0x34, 0x56];
const SEQUENCE: u8 = 9;

fn serial() -> Serial {
    Serial::new(SERIAL).unwrap()
}

fn source() -> Source {
    Source::new(0x0403_0201).unwrap()
}

/// An answer to a question with our source and sequence, written out byte by byte.
fn answer(kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut packet = vec![
        (36 + payload.len()) as u8,
        0, // size
        0x00,
        0x14, // protocol 1024, addressable
        0x01,
        0x02,
        0x03,
        0x04, // source
        0x02,
        0x00,
        0x00,
        0x12,
        0x34,
        0x56,
        0,
        0, // target
        0,
        0,
        0,
        0,
        0,
        0, // reserved
        0, // flags
        SEQUENCE,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0, // reserved
        kind as u8,
        (kind >> 8) as u8,
        0,
        0, // reserved
    ];
    packet.extend(payload);
    packet
}

/// Green at half brightness, 3500 K, on, named "Desk".
fn state_payload() -> Vec<u8> {
    let mut payload = vec![
        0x55, 0x55, // hue
        0xff, 0xff, // saturation
        0x00, 0x80, // brightness
        0xac, 0x0d, // kelvin
        0, 0, // reserved
        0xff, 0xff, // power
    ];
    let mut label = [0; 32];
    label[..4].copy_from_slice(b"Desk");
    payload.extend(label);
    payload.extend([0; 8]);
    payload
}

fn state_from(payload: &[u8]) -> Result<LightState, ReplyError> {
    read_light(serial(), source(), SEQUENCE).read(&answer(107, payload))
}

fn state() -> LightState {
    state_from(&state_payload()).unwrap()
}

fn sent(state: &mut LightState, change: Change, ability: Ability) -> Vec<u8> {
    state.set(source(), SEQUENCE, &change, ability, Duration::ZERO).unwrap().bytes()[36..].to_vec()
}

fn kind_of(packet: &[u8]) -> u16 {
    u16::from_le_bytes([packet[32], packet[33]])
}

#[test]
fn the_search_is_a_tagged_broadcast() {
    let request = find_lights(source(), SEQUENCE);
    let mut expected = vec![36, 0, 0x00, 0x34, 1, 2, 3, 4];
    expected.extend([0; 15]);
    expected.push(SEQUENCE);
    expected.extend([0; 8]);
    expected.extend([2, 0, 0, 0]);
    assert_eq!(request.bytes(), expected);
}

#[test]
fn questions_go_to_one_light_and_ask_for_no_acknowledgement() {
    let model = read_model(serial(), source(), SEQUENCE);
    let light = read_light(serial(), source(), SEQUENCE);
    for (bytes, kind) in [(model.bytes(), 32), (light.bytes(), 101)] {
        assert_eq!(bytes.len(), 36);
        assert_eq!(bytes[..4], [36, 0, 0x00, 0x14]);
        assert_eq!(bytes[8..16], [0x02, 0, 0, 0x12, 0x34, 0x56, 0, 0]);
        assert_eq!((bytes[22], bytes[23], kind_of(bytes)), (0, SEQUENCE, kind));
    }
}

/// The worked example of the docs' page "Encoding a LIFX packet": its bytes, its source 2, sequence 1 and serial.
#[test]
fn a_colour_change_matches_the_worked_example_of_the_docs() {
    #[rustfmt::skip]
    let example: [u8; 49] = [
        0x31, 0x00, 0x00, 0x14, 0x02, 0x00, 0x00, 0x00,
        0xd0, 0x73, 0xd5, 0x00, 0x13, 0x37, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x01,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x66, 0x00, 0x00, 0x00,
        0x00, 0x55, 0x55, 0xff, 0xff, 0xff, 0xff, 0xac, 0x0d, 0x00, 0x00, 0x00, 0x00,
    ];
    let light = Serial::new([0xd0, 0x73, 0xd5, 0x00, 0x13, 0x37]).unwrap();
    let source = Source::new(2).unwrap();
    // The light's own answer, which gives the kelvin that is kept.
    let mut reply = answer(107, &state_payload());
    reply[4..8].copy_from_slice(&[2, 0, 0, 0]);
    reply[8..14].copy_from_slice(&light.bytes());
    reply[23] = 1;
    let mut state = read_light(light, source, 1).read(&reply).unwrap();

    let change = Change::new().colour(Colour::new(120, 100).unwrap()).brightness(Brightness::from_percent(100).unwrap());
    let request = state.set(source, 1, &change, Ability::Colour, Duration::ZERO).unwrap();
    assert_eq!(request.bytes(), example);
}

#[test]
fn power_is_full_or_nothing_with_its_time() {
    let on = set_power(serial(), source(), SEQUENCE, true, Duration::from_millis(0x0102));
    assert_eq!(on.bytes()[..4], [42, 0, 0x00, 0x14]);
    assert_eq!((on.bytes()[22], kind_of(on.bytes())), (2, 117));
    assert_eq!(on.bytes()[36..], [0xff, 0xff, 0x02, 0x01, 0, 0]);

    let off = set_power(serial(), source(), SEQUENCE, false, Duration::MAX);
    assert_eq!(off.bytes()[36..], [0, 0, 0xff, 0xff, 0xff, 0xff]);
}

#[test]
fn reads_a_light() {
    let state = state();
    assert_eq!(state.serial(), serial());
    assert_eq!(state.serial().to_string(), "020000123456");
    assert_eq!(state.label(), Some("Desk"));
    assert_eq!(state.is_on(), Some(true));
    assert_eq!((state.hue_degrees(), state.saturation_percent(), state.brightness_percent()), (120, 100, 50));
    assert_eq!(state.kelvin(), 3500);
}

#[test]
fn odd_values_are_unknown_and_labels_are_cleaned() {
    let mut payload = state_payload();
    payload[10..12].copy_from_slice(&[1, 0]);
    payload[12..44].fill(0);
    assert_eq!(state_from(&payload).unwrap().is_on(), None);
    assert_eq!(state_from(&payload).unwrap().label(), None);

    // A control character, a direction override and a broken byte.
    payload[12..20].copy_from_slice(b"a\n\xe2\x80\xaeb\xff\0");
    assert_eq!(state_from(&payload).unwrap().label(), Some("ab"));

    // A label may fill its field, with no zero at the end.
    payload[12..44].fill(b'x');
    assert_eq!(state_from(&payload).unwrap().label(), Some("x".repeat(32).as_str()));

    payload[10..12].fill(0);
    assert_eq!(state_from(&payload).unwrap().is_on(), Some(false));
}

#[test]
fn hues_survive_the_way_there_and_back() {
    for degrees in 0..360 {
        let mut state = state();
        sent(&mut state, Change::new().colour(Colour::new(degrees, 100).unwrap()), Ability::Colour);
        assert_eq!(state.hue_degrees(), degrees);
    }
}

#[test]
fn a_change_keeps_what_it_does_not_name() {
    let mut state = state();
    let dim = Change::new().brightness(Brightness::from_percent(1).unwrap());
    // Keeping a colour the light reported is fine, whatever is known about it.
    assert_eq!(sent(&mut state, dim, Ability::Unknown), [0, 0x55, 0x55, 0xff, 0xff, 0x8f, 0x02, 0xac, 0x0d, 0, 0, 0, 0]);

    // The next change does not undo this one. White takes the saturation away.
    let white = Change::new().white(Kelvin::new(2700).unwrap());
    assert_eq!(sent(&mut state, white, Ability::White), [0, 0x55, 0x55, 0, 0, 0x8f, 0x02, 0x8c, 0x0a, 0, 0, 0, 0]);
    assert_eq!((state.brightness_percent(), state.saturation_percent(), state.kelvin()), (1, 0, 2700));
}

#[test]
fn what_cannot_be_done_is_refused_and_changes_nothing() {
    let mut state = state();
    let red = Change::new().colour(Colour::new(0, 100).unwrap()).brightness(Brightness::from_percent(10).unwrap());
    let white = Change::new().white(Kelvin::new(3000).unwrap()).brightness(Brightness::from_percent(10).unwrap());
    for (change, ability, error) in [
        (red, Ability::default(), ChangeError::NoColour),
        (red, Ability::White, ChangeError::NoColour),
        (white, Ability::default(), ChangeError::NoWhite),
    ] {
        let refused = state.set(source(), SEQUENCE, &change, ability, Duration::ZERO);
        assert_eq!(refused.unwrap_err(), error);
    }
    let nothing = state.set(source(), SEQUENCE, &Change::new(), Ability::Colour, Duration::ZERO);
    assert_eq!(nothing.unwrap_err(), ChangeError::Nothing);
    assert_eq!(state, self::state());
}

#[test]
fn values_have_limits() {
    assert!(Colour::new(359, 100).is_some());
    assert!(Colour::new(360, 0).is_none() && Colour::new(0, 101).is_none());
    assert!(Kelvin::new(2700).is_some() && Kelvin::new(6500).is_some());
    assert!(Kelvin::new(2699).is_none() && Kelvin::new(6501).is_none());
    assert!(Brightness::from_percent(0).is_none() && Brightness::from_percent(101).is_none());
    assert!(Source::new(0).is_none() && Source::new(1).is_none() && Source::new(2).is_some());
    assert!(Serial::new([0; 6]).is_none());
}

#[test]
fn reads_the_search_answer_and_the_model() {
    let search = find_lights(source(), SEQUENCE);
    let found = search.read(&answer(3, &[1, 0x7c, 0xdd, 0, 0]));
    assert_eq!(found, Ok(Service { serial: serial(), port: PORT }));
    // Another service, port 0 and a port that is no port.
    for payload in [[2, 0x7c, 0xdd, 0, 0], [1, 0, 0, 0, 0], [1, 0, 0, 1, 0]] {
        assert_eq!(search.read(&answer(3, &payload)), Err(ReplyError::Value));
    }

    let model = read_model(serial(), source(), SEQUENCE).read(&answer(33, &[1, 0, 0, 0, 0x2c, 1, 0, 0, 0, 0, 0, 0]));
    assert_eq!(model, Ok(Model { vendor: 1, product: 300 }));
}

#[test]
fn a_change_wants_an_empty_acknowledgement() {
    let request = set_power(serial(), source(), SEQUENCE, true, Duration::ZERO);
    assert_eq!(request.read(&answer(45, &[])), Ok(Done));
    assert_eq!(request.read(&answer(45, &[0])), Err(ReplyError::Length));
    assert_eq!(request.read(&answer(118, &[0, 0])), Err(ReplyError::Type));
}

#[test]
fn a_light_can_say_it_does_not_handle_a_message() {
    let request = read_light(serial(), source(), SEQUENCE);
    assert_eq!(request.read(&answer(223, &[101, 0])), Err(ReplyError::Unhandled));
    assert_eq!(request.read(&answer(223, &[102, 0])), Err(ReplyError::NotOurs));
    assert_eq!(request.read(&answer(223, &[101])), Err(ReplyError::Length));
}

#[test]
fn the_two_questions_about_zones() {
    let zones = read_zones(serial(), source(), SEQUENCE);
    assert_eq!(zones.bytes()[..4], [38, 0, 0x00, 0x14]);
    assert_eq!((zones.bytes()[22], kind_of(zones.bytes())), (0, 502));
    assert_eq!(zones.bytes()[36..], [0, 255]);
    let chain = read_chain(serial(), source(), SEQUENCE);
    assert_eq!((chain.bytes().len(), chain.bytes()[22], kind_of(chain.bytes())), (36, 0, 701));

    // One zone, several, and a chain of tiles, which is the longest.
    assert_eq!(zones.read(&answer(503, &[0; 10])), Ok(Zoned));
    assert_eq!(zones.read(&answer(506, &[0; 66])), Ok(Zoned));
    let mut long = answer(702, &[0; 882]);
    long[..2].copy_from_slice(&(MAX_ANSWER as u16).to_le_bytes());
    assert_eq!(long.len(), MAX_ANSWER);
    assert_eq!(chain.read(&long), Ok(Zoned));
    // A length we don't know counts too.
    assert_eq!(zones.read(&answer(506, &[])), Ok(Zoned));

    assert_eq!(zones.read(&long), Err(ReplyError::Type));
    assert_eq!(chain.read(&answer(503, &[0; 10])), Err(ReplyError::Type));
    assert_eq!(zones.read(&answer(223, &[0xf6, 0x01])), Err(ReplyError::Unhandled));
}

#[test]
fn lengths_are_exact() {
    let request = read_light(serial(), source(), SEQUENCE);
    let good = answer(107, &state_payload());
    assert_eq!(good.len(), 88);
    for length in 0..good.len() {
        assert_eq!(request.read(&good[..length]), Err(ReplyError::Length), "cut to {length}");
    }
    // More than the size field says.
    let mut long = good.clone();
    long.push(0);
    assert_eq!(request.read(&long), Err(ReplyError::Length));
    // The size field agrees, but this type has another length.
    long[0] += 1;
    assert_eq!(request.read(&long), Err(ReplyError::Length));
    // A size field that claims more than came.
    let mut claims = good;
    claims[1] = 1;
    assert_eq!(request.read(&claims), Err(ReplyError::Length));
    for (kind, length) in [(3, 4), (3, 6), (33, 11), (33, 13)] {
        let packet = answer(kind, &vec![0; length]);
        let error = match kind {
            3 => find_lights(source(), SEQUENCE).read(&packet).unwrap_err(),
            _ => read_model(serial(), source(), SEQUENCE).read(&packet).unwrap_err(),
        };
        assert_eq!(error, ReplyError::Length);
    }
}

#[test]
fn a_wrong_header_is_refused() {
    let request = read_light(serial(), source(), SEQUENCE);
    let good = answer(107, &state_payload());
    let with = |at: usize, value: u8| {
        let mut packet = good.clone();
        packet[at] = value;
        request.read(&packet).map(|_| ())
    };
    // Protocol 1025, protocol 0, another high part of the protocol, not addressable.
    for (at, value) in [(2, 1), (3, 0x10), (3, 0x15), (3, 0x04)] {
        assert_eq!(with(at, value), Err(ReplyError::Format), "byte {at} {value:#x}");
    }
    // Source, the whole target, sequence.
    for (at, value) in [(4, 9), (7, 9), (8, 9), (13, 9), (14, 1), (15, 1), (23, SEQUENCE + 1)] {
        assert_eq!(with(at, value), Err(ReplyError::NotOurs), "byte {at}");
    }
    assert_eq!(with(32, 22), Err(ReplyError::Type));

    // A broadcast takes any light, but not "every device".
    let mut nobody = answer(3, &[1, 0x7c, 0xdd, 0, 0]);
    nobody[8..14].fill(0);
    assert_eq!(find_lights(source(), SEQUENCE).read(&nobody), Err(ReplyError::NotOurs));
}

/// Whatever stands in the reserved parts, the tagged and origin bits and the flags, the answer reads the same.
#[test]
fn odd_reserved_bytes_in_an_answer_are_ignored() {
    let mut payload = state_payload();
    payload[8..10].fill(0xa5);
    payload[44..].fill(0xa5);
    let mut packet = answer(107, &payload);
    packet[3] = 0xf4; // origin 3 and tagged
    packet[16..23].fill(0xa5); // reserved and flags
    packet[24..32].fill(0xa5);
    packet[34..36].fill(0xa5);
    assert_eq!(read_light(serial(), source(), SEQUENCE).read(&packet), Ok(state()));

    let model = read_model(serial(), source(), SEQUENCE);
    let read = model.read(&answer(33, &[1, 0, 0, 0, 27, 0, 0, 0, 0xa5, 0xa5, 0xa5, 0xa5]));
    assert_eq!(read, Ok(Model { vendor: 1, product: 27 }));
}

/// Hands a packet to every kind of request. Only a panic fails.
fn read_all(packet: &[u8]) {
    let _ = find_lights(source(), SEQUENCE).read(packet);
    let _ = read_model(serial(), source(), SEQUENCE).read(packet);
    let _ = read_zones(serial(), source(), SEQUENCE).read(packet);
    let _ = read_chain(serial(), source(), SEQUENCE).read(packet);
    let _ = set_power(serial(), source(), SEQUENCE, true, Duration::ZERO).read(packet);
    if let Ok(mut state) = read_light(serial(), source(), SEQUENCE).read(packet) {
        let _ = (state.label(), state.is_on(), state.hue_degrees(), state.saturation_percent());
        let _ = state.brightness_percent();
        let change = Change::new().brightness(Brightness::from_percent(50).unwrap());
        let _ = state.set(source(), SEQUENCE, &change, Ability::Unknown, Duration::ZERO);
    }
}

proptest! {
    #[test]
    fn no_bytes_cause_a_panic(packet in proptest::collection::vec(any::<u8>(), 0..200)) {
        read_all(&packet);
    }

    /// A good header and size, so that the payload readers are reached.
    #[test]
    fn no_payload_causes_a_panic(
        kind in prop_oneof![Just(3u16), Just(33), Just(45), Just(107), Just(223), Just(503), Just(702), any::<u16>()],
        payload in proptest::collection::vec(any::<u8>(), 0..80),
    ) {
        read_all(&answer(kind, &payload));
    }

    /// Any values a light could report.
    #[test]
    fn any_reported_state_can_be_read(values in any::<[u16; 5]>(), label in any::<[u8; 32]>()) {
        let mut payload = state_payload();
        for (at, value) in [0, 2, 4, 6, 10].into_iter().zip(values) {
            payload[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        payload[12..44].copy_from_slice(&label);
        let packet = answer(107, &payload);
        prop_assert!(read_light(serial(), source(), SEQUENCE).read(&packet).is_ok());
        read_all(&packet);
    }
}
