//! Finds devices: who gets asked, and what the answers say. Needs no token.

use std::collections::BTreeMap;
use std::fmt;
use std::net::Ipv4Addr;

use crate::packet::{DeviceId, read_hello};

/// The port every miIO device listens on.
pub const PORT: u16 = 54321;

#[derive(Clone, PartialEq, Eq)]
pub struct Found {
    pub device: DeviceId,
    pub address: Ipv4Addr,
}

/// Both parts belong to the owner's home, so they aren't printed by accident.
impl fmt::Debug for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Found(hidden)")
    }
}

/// Where to send a hello so that everybody hears it: the whole network of each of this PC's own addresses, given with
/// its netmask. The addresses in `known` are asked directly as well.
pub fn targets(own: &[(Ipv4Addr, Ipv4Addr)], known: &[Ipv4Addr]) -> Vec<Ipv4Addr> {
    let mut targets = vec![Ipv4Addr::BROADCAST];
    let networks = own.iter().filter(|(address, mask)| !address.is_loopback() && mask.to_bits().count_ones() < 31);
    let everybody = networks.map(|(address, mask)| Ipv4Addr::from_bits(address.to_bits() | !mask.to_bits()));
    for target in everybody.chain(known.iter().copied()) {
        if !targets.contains(&target) {
            targets.push(target);
        }
    }
    targets
}

/// One entry for each device, in a fixed order. If one answered twice, its last answer counts.
pub fn read_answers<'a>(answers: impl IntoIterator<Item = (Ipv4Addr, &'a [u8])>) -> Vec<Found> {
    let found: BTreeMap<_, _> =
        answers.into_iter().filter_map(|(address, packet)| Some((read_hello(packet)?.0, address))).collect();
    found.into_iter().map(|(device, address)| Found { device, address }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::hello;

    fn ip(text: &str) -> Ipv4Addr {
        text.parse().unwrap()
    }

    fn answer(device: u32) -> Vec<u8> {
        let mut packet = hello();
        packet[8..12].copy_from_slice(&device.to_be_bytes());
        packet.to_vec()
    }

    #[test]
    fn two_devices_are_found_and_doubles_and_nonsense_are_ignored() {
        let packets = [
            ("192.0.2.75", answer(2002)),
            ("192.0.2.46", answer(1001)),
            ("192.0.2.46", answer(1001)),
            ("192.0.2.3", vec![0; 32]),
            ("192.0.2.4", hello().to_vec()),
            ("192.0.2.5", answer(0)),
            ("192.0.2.6", answer(3003)[..31].to_vec()),
        ];
        let found = read_answers(packets.iter().map(|(address, packet)| (ip(address), &packet[..])));
        let found: Vec<_> = found.iter().map(|f| (f.device.get(), f.address)).collect();
        assert_eq!(found, [(1001, ip("192.0.2.46")), (2002, ip("192.0.2.75"))]);
    }

    #[test]
    fn everybody_on_each_network_is_asked_once() {
        let mask = ip("255.255.255.0");
        let own = [
            (ip("192.0.2.5"), mask),
            (ip("192.0.2.6"), mask),
            (ip("127.0.0.1"), ip("255.0.0.0")),
            // A network of another size, and a tunnel with nobody else in it.
            (ip("198.51.100.20"), ip("255.255.254.0")),
            (ip("203.0.113.9"), ip("255.255.255.255")),
        ];
        let wanted = ["255.255.255.255", "192.0.2.255", "198.51.101.255", "192.0.2.8"].map(ip);
        assert_eq!(targets(&own, &[ip("192.0.2.8"), ip("192.0.2.8")]), wanted);
    }
}
