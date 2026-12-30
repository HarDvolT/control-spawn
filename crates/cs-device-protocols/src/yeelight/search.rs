//! Finding bulbs. We ask everyone on the network, and each bulb answers with its address.

use std::net::{IpAddr, SocketAddr};

use thiserror::Error;

pub const SEARCH_ADDRESS: &str = "239.255.255.250:1982";
pub const SEARCH: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1982\r\nMAN: \"ssdp:discover\"\r\nST: wifi_bulb\r\n\r\n";
const LONGEST_REPLY: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub model: String,
    pub address: SocketAddr,
    pub supports: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BadReply {
    #[error("not an answer from a bulb")]
    NotABulb,
    #[error("no usable bulb number")]
    Id,
    #[error("no usable address")]
    Address,
    #[error("it points to another device than the one that answered")]
    SomebodyElse,
}

/// `from` is who really sent it. A reply may only speak for its own sender: otherwise any program on the network could
/// make us connect to an address of its choice.
pub fn read_reply(reply: &[u8], from: IpAddr) -> Result<Found, BadReply> {
    let text = std::str::from_utf8(reply).ok().filter(|t| t.len() <= LONGEST_REPLY).ok_or(BadReply::NotABulb)?;
    let mut lines = text.split("\r\n");
    if lines.next() != Some("HTTP/1.1 200 OK") {
        return Err(BadReply::NotABulb);
    }
    let (mut id, mut model, mut location, mut supports) = ("", "", "", "");
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        let field = match name.trim().to_ascii_lowercase().as_str() {
            "id" => &mut id,
            "model" => &mut model,
            "location" => &mut location,
            "support" => &mut supports,
            _ => continue,
        };
        *field = value.trim();
    }
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(BadReply::Id);
    }
    let address: SocketAddr =
        location.strip_prefix("yeelight://").and_then(|a| a.trim_end_matches('/').parse().ok()).ok_or(BadReply::Address)?;
    if address.port() == 0 {
        return Err(BadReply::Address);
    }
    if address.ip() != from {
        return Err(BadReply::SomebodyElse);
    }
    let model = model.chars().filter(|c| c.is_ascii_graphic()).take(32).collect();
    Ok(Found { id: id.to_owned(), model, address, supports: supports.split_ascii_whitespace().map(str::to_owned).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPLY: &str = "HTTP/1.1 200 OK\r\nCache-Control: max-age=3600\r\nLOCATION: yeelight://192.0.2.1:55443\r\nid: 0x00000000abc\r\nmodel: color5\r\nsupport: get_prop set_rgb\r\n\r\n";

    fn bulb() -> IpAddr {
        "192.0.2.1".parse().unwrap()
    }

    #[test]
    fn reads_a_bulb() {
        let found = read_reply(REPLY.as_bytes(), bulb()).unwrap();
        assert_eq!((found.id.as_str(), found.model.as_str(), found.address.port()), ("0x00000000abc", "color5", 55443));
        assert_eq!(found.supports, ["get_prop", "set_rgb"]);
    }

    #[test]
    fn a_reply_speaks_only_for_its_sender() {
        assert_eq!(read_reply(REPLY.as_bytes(), "192.0.2.66".parse().unwrap()), Err(BadReply::SomebodyElse));
    }

    #[test]
    fn refuses_what_is_not_a_bulb() {
        for (from, to, why) in [
            ("HTTP/1.1 200 OK", "NOTIFY * HTTP/1.1", BadReply::NotABulb),
            ("yeelight://", "http://", BadReply::Address),
            ("192.0.2.1:", "bulb.example:", BadReply::Address),
            (":55443", ":0", BadReply::Address),
            ("0x00000000abc", "..\\up", BadReply::Id),
            ("id: 0x00000000abc", "x: y", BadReply::Id),
        ] {
            assert_eq!(read_reply(REPLY.replace(from, to).as_bytes(), bulb()), Err(why), "{to}");
        }
        assert_eq!(read_reply(&[0xFF; 40], bulb()), Err(BadReply::NotABulb));
    }
}
