//! What an OpenRGB server sends. Input: one byte (top bit: the oldest server, the rest: the size of each read), then
//! the server's bytes.

#![no_main]

use control_spawn_fuzz::unhex;
use controlspawn_openrgb::{Client, Controller, Error, Event, MAX_DEVICES, MAX_MESSAGE, kind_name};
use libfuzzer_sys::fuzz_target;

/// Everything we may say. "Save mode", 1102, is not among them and never may be.
const SENDABLE: [u32; 9] = [0, 1, 40, 50, 1000, 1050, 1051, 1100, 1101];

fn check_sent(mut bytes: &[u8]) {
    while !bytes.is_empty() {
        let (head, rest) = bytes.split_first_chunk::<16>().expect("a whole header");
        let field = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        assert_eq!(&head[..4], b"ORGB");
        assert!(SENDABLE.contains(&field(8)), "sent message {}", field(8));
        let size = field(12) as usize;
        assert!(size <= MAX_MESSAGE);
        bytes = rest.get(size..).expect("the data the header promises");
    }
}

fn check_device(device: &Controller) {
    assert!(device.active_mode.is_none_or(|mode| mode < device.modes.len()));
    for (i, zone) in device.zones.iter().enumerate() {
        if let Some(matrix) = &zone.matrix {
            assert_eq!(u64::from(matrix.height) * u64::from(matrix.width), matrix.cells.len() as u64);
            assert!(matrix.cells.iter().flatten().all(|light| *light < zone.count));
        }
        assert!(device.zone_lights(i).is_none_or(|lights| lights.end <= device.colors.len()));
    }
    let _ = kind_name(device.kind);
}

/// Whether new colours would land in the device's own memory.
fn would_save(device: &Controller) -> bool {
    match device.active_mode.and_then(|mode| device.modes.get(mode)) {
        Some(mode) => mode.saves_itself(),
        None => device.modes.iter().any(|mode| mode.saves_itself()),
    }
}

/// All we sent and were told, or why the connection broke.
type Outcome = Result<(Vec<u8>, Vec<Event>), Error>;

fn feed(oldest: bool, stream: &[u8], step: usize) -> (Client, Outcome) {
    let (mut client, mut send) = if oldest { Client::connect_oldest() } else { Client::connect() };
    let mut events = Vec::new();
    for chunk in stream.chunks(step) {
        match client.receive(chunk) {
            Ok(got) => {
                send.extend(got.send);
                events.extend(got.events);
            }
            Err(error) => {
                assert_eq!(client.receive(&[]), Err(Error::Broken));
                return (client, Err(error));
            }
        }
    }
    (client, Ok((send, events)))
}

fn use_device(client: &mut Client, d: usize, device: &Controller) {
    for (m, mode) in device.modes.iter().enumerate() {
        if let Ok(sent) = client.set_mode(d, m, mode.settings.clone()) {
            assert!(!mode.saves_itself(), "a mode that saves was set");
            check_sent(&sent);
        }
        let mut other = mode.settings.clone();
        other.speed = mode.speed.0;
        other.brightness = mode.brightness.1;
        if let Ok(sent) = client.set_mode(d, m, other) {
            assert!(!mode.saves_itself(), "a mode that saves was set");
            check_sent(&sent);
        }
    }
    if let Ok(sent) = client.set_direct_mode(d) {
        check_sent(&sent);
    }
    let saves = would_save(&client.devices()[d]);
    if let Ok(sent) = client.set_colors(d, &device.colors) {
        assert!(!saves, "colours sent to a mode that saves");
        check_sent(&sent);
    }
    for z in 0..device.zones.len().min(8) {
        let Some(lights) = device.zone_lights(z) else { continue };
        if let Ok(sent) = client.set_zone_colors(d, z, &device.colors[lights]) {
            assert!(!saves, "colours sent to a mode that saves");
            check_sent(&sent);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let data = unhex(data);
    let Some((how, stream)) = data.split_first() else { return };
    let oldest = how & 0x80 != 0;
    let (whole, expected) = feed(oldest, stream, stream.len().max(1));
    let (mut client, got) = feed(oldest, stream, usize::from(how & 0x7F).max(1));
    assert_eq!(got, expected, "the size of each read must not matter");
    assert_eq!(client.devices(), whole.devices());
    if let Ok((send, _)) = &got {
        check_sent(send);
    }

    let devices = client.devices().to_vec();
    assert!(devices.len() <= MAX_DEVICES as usize);
    for (d, device) in devices.iter().enumerate() {
        check_device(device);
        // A few are enough, and many would make each run slow.
        if d < 4 {
            use_device(&mut client, d, device);
        }
    }
    if let Some(zone) = devices.first().and_then(|device| device.zones.first())
        && let Ok(sent) = client.resize_zone(0, 0, zone.min)
    {
        check_sent(&sent);
    }

    // Starting over, with answers to the old questions still on the way.
    if let Ok(sent) = client.no_answer() {
        check_sent(&sent);
    }
    if let Ok(sent) = client.refresh() {
        check_sent(&sent);
    }
    if let Ok(received) = client.receive(stream) {
        check_sent(&received.send);
    }
    client.devices().iter().for_each(check_device);
});
