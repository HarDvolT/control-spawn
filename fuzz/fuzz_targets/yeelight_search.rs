//! A bulb's answer to the search, one UDP datagram.

#![no_main]

use std::net::{IpAddr, Ipv4Addr};

use cs_device_protocols::yeelight::read_reply;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let from = IpAddr::from(Ipv4Addr::new(192, 0, 2, 1));
    // Seeds are kept with plain line ends, and a bulb sends Windows ones. Try both.
    let windows = data.split(|b| *b == b'\n').collect::<Vec<_>>().join(&b"\r\n"[..]);
    for reply in [data, &windows[..]] {
        let Ok(found) = read_reply(reply, from) else { continue };
        assert!(reply.len() <= 4096);
        assert!((1..=64).contains(&found.id.len()) && found.id.bytes().all(|b| b.is_ascii_alphanumeric()));
        assert!(found.model.len() <= 32 && found.model.bytes().all(|b| b.is_ascii_graphic()));
        assert_eq!(found.address.ip(), from, "a reply speaks only for its sender");
        assert_ne!(found.address.port(), 0);
        // No spaces after the names, so that this is never longer than what was read.
        let written = format!(
            "HTTP/1.1 200 OK\r\nid:{}\r\nmodel:{}\r\nlocation:yeelight://{}\r\nsupport:{}",
            found.id,
            found.model,
            found.address,
            found.supports.join(" ")
        );
        assert_eq!(read_reply(written.as_bytes(), from), Ok(found));
    }
});
