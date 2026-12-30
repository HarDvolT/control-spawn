//! A server that lies, breaks off or never stops talking.

mod common;
use common::*;
use controlspawn_openrgb::*;

fn after(parts: &[Vec<u8>]) -> Result<Received, Error> {
    Client::connect().0.receive(&parts.concat())
}

#[test]
fn broken_messages_end_the_connection() {
    let huge = hex("4F524742 00000000 00000000 FFFFFFFF");
    for (parts, error) in [
        (vec![vec![0; 16]], Error::NotOpenRgb),
        (vec![b"HTTP/1.1 400 Bad Request".to_vec()], Error::NotOpenRgb),
        (vec![huge], Error::TooLarge),
        (vec![packet(0, 40, &[3])], Error::Malformed("it is cut off")),
        (vec![packet(0, 40, &[3, 0, 0, 0, 0])], Error::Malformed("it is longer than it should be")),
        (vec![count(1)], Error::Unexpected { id: 0, device: 0 }),
        (vec![speaks(3), speaks(3)], Error::Unexpected { id: 40, device: 0 }),
        (vec![speaks(3), count(MAX_DEVICES + 1)], Error::TooLarge),
        (vec![speaks(3), count(1), count(1)], Error::Unexpected { id: 0, device: 0 }),
        (vec![speaks(3), count(2), packet(1, 1, &board(&[], 0, &[]))], Error::Unexpected { id: 1, device: 1 }),
        (vec![speaks(3), count(1), packet(0, 1, &[])], Error::Malformed("it is cut off")),
    ] {
        assert_eq!(after(&parts), Err(error));
    }
    let mut client = connected(&[board(&[], 0, &[])]);
    assert!(client.receive(&[0; 16]).is_err());
    assert_eq!(client.receive(&speaks(3)), Err(Error::Broken));
    assert_eq!(client.refresh(), Err(Error::Broken));
    assert_eq!(client.set_colors(0, &[]), Err(Error::Broken));
    assert!(client.devices().is_empty());
}

#[test]
fn a_list_that_is_too_large_as_a_whole_is_refused() {
    // Each device alone is fine: 65,535 lights, 1.3 MB.
    let device = board(&[], 0, &[(0, 65_535, 65_535)]);
    assert!(device.len() < MAX_MESSAGE);
    let devices = vec![device; 14];
    assert!(matches!(try_connected(3, &devices), Err(Error::TooLarge)));
    assert!(try_connected(3, &devices[..2]).is_ok());
}

#[test]
fn messages_from_newer_versions_are_skipped() {
    let news = [10, 51, 53, 101, 102, 103, 157, 304, 1102, 1150, 9999].map(|id| packet(7, id, &[0xEE; 40])).concat();
    let device = packet(0, 1, &board(&[], 0, &[(1, 1, 1)]));
    let received = after(&[news.clone(), speaks(6), news.clone(), count(1), news.clone(), device, news]).unwrap();
    assert_eq!(received.events, [Event::Devices]);
    assert_eq!(ids(&received.send), [50, 0, 1]);
}

#[test]
fn a_server_that_only_says_changed_is_given_up_on() {
    let mut client = connected(&[]);
    for _ in 0..8 {
        let _ = client.receive(&packet(0, 100, &[])).unwrap();
        assert!(client.refresh().is_ok());
    }
    let _ = client.receive(&packet(0, 100, &[])).unwrap();
    assert_eq!(client.refresh(), Err(Error::NoAnswer));
    assert_eq!(client.refresh(), Err(Error::Broken));
}

/// Repeatable random numbers (xorshift), so a failure can be run again.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

/// Talks to a client with damaged bytes and tries every command after it. The tests are built with overflow checks,
/// so a wrong sum counts as a crash too.
#[test]
fn damaged_conversations_never_crash_and_never_send_anything_else() {
    let modes = [DIRECT, ("Static", 1 << 6 | SAVES), ("Breathing", 1 << 6)];
    let devices = [board(&modes, 0, &[(0, 120, 3), (2, 2, 2)]), board(&modes, 2, &[(1, 1, 1)])];
    let good = [
        speaks(3),
        packet(0, 101, &[]),
        count(2),
        packet(0, 1, &devices[0]),
        packet(1, 1, &devices[1]),
        packet(0, 100, &[]),
        count(1),
        packet(0, 1, &devices[1]),
    ];
    let mut random = Random(0x5EED);
    let (mut lists, mut errors) = (0, 0);
    for _ in 0..20_000 {
        let mut parts = good.to_vec();
        for _ in 0..random.below(3) {
            let part = random.below(parts.len());
            if parts[part].is_empty() {
                continue; // cut off entirely by an earlier round
            }
            let at = random.below(parts[part].len());
            match random.below(5) {
                0 => parts[part][at] = random.below(256) as u8,
                1 => parts[part][at] = 0xFF,
                2 => parts[part].truncate(at),
                3 => parts.swap(part, 0),
                _ => parts.insert(part, good[random.below(good.len())].clone()),
            }
        }
        // Each message arrives in one to three pieces, never two in one: an answer can't come before its question.
        let pieces = parts.iter().flat_map(|part| {
            let (start, end) = part.split_at(random.below(part.len() + 1));
            let (middle, end) = end.split_at(random.below(end.len() + 1));
            [start, middle, end]
        });
        let pieces: Vec<&[u8]> = pieces.collect();
        let (mut client, mut sent) = Client::connect();
        for piece in pieces {
            match client.receive(piece) {
                Ok(received) => {
                    sent.extend(received.send);
                    lists += usize::from(received.events.contains(&Event::Devices));
                    if received.events.contains(&Event::ListChanged) {
                        sent.extend(client.refresh().unwrap_or_default());
                    }
                }
                Err(_) => {
                    errors += 1;
                    break;
                }
            }
            for device in 0..client.devices().len() {
                let all = client.devices()[device].clone();
                sent.extend(client.set_colors(device, &all.colors).unwrap_or_default());
                sent.extend(client.set_direct_mode(device).unwrap_or_default());
                sent.extend(client.set_colors(device, &all.colors).unwrap_or_default());
                for zone in 0..all.zones.len() {
                    let colors = &all.colors[all.zone_lights(zone).unwrap_or_default()];
                    sent.extend(client.set_zone_colors(device, zone, colors).unwrap_or_default());
                }
                for (index, mode) in all.modes.into_iter().enumerate() {
                    sent.extend(client.set_mode(device, index, mode.settings).unwrap_or_default());
                }
            }
            if random.below(20) == 0 {
                sent.extend(client.no_answer().unwrap_or_default());
            }
            if random.below(8) == 0 {
                sent.extend(client.resize_zone(0, 0, random.below(200) as u32).unwrap_or_default());
            }
        }
        for id in ids(&sent) {
            assert!([0, 1, 40, 50, 1000, 1050, 1051, 1100, 1101].contains(&id), "sent {id}");
        }
    }
    // The damage has to reach both outcomes, or this test proves little.
    assert!(lists > 5_000 && errors > 5_000, "{lists} lists, {errors} errors");
}
