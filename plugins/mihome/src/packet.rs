//! One packet in, one packet out. All numbers are big-endian.
//!
//! ```text
//! 0  magic 0x2131      2  length of everything
//! 4  unused            8  device number
//! 12 the device's own clock, in seconds
//! 16 MD5 over the packet, with the token in this place while counting
//! 32 the message, AES-128-CBC. Key = MD5(token), start value = MD5(key + token)
//! ```

use std::fmt;

use aes::Aes128;
use aes::cipher::block_padding::Pkcs7;
use aes::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use md5::{Digest, Md5};
use zeroize::Zeroizing;

const HEADER: usize = 32;
const MAGIC: u16 = 0x2131;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PacketError {
    #[error("not a miIO packet")]
    NotMiio,
    #[error("the checksum is wrong: damaged, or made with another token")]
    Checksum,
    #[error("the message can't be decrypted")]
    Encryption,
    #[error("the message is too long for one packet")]
    TooLong,
}

/// The secret that Mi Home shares with one device. It is wiped from memory when dropped, and never printed.
#[derive(Clone)]
pub struct Token(Zeroizing<[u8; 16]>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a token is 32 characters, 0 to 9 and a to f")]
pub struct BadToken;

impl Token {
    pub fn new(bytes: [u8; 16]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Reads the usual way of writing a token. The error never repeats what was typed.
    pub fn from_hex(text: &str) -> Result<Self, BadToken> {
        let text = text.trim().as_bytes();
        let mut token = Zeroizing::new([0; 16]);
        if text.len() != 32 {
            return Err(BadToken);
        }
        for (byte, [high, low]) in token.iter_mut().zip(text.as_chunks::<2>().0) {
            let digit = |c: &u8| char::from(*c).to_digit(16).ok_or(BadToken);
            *byte = (digit(high)? * 16 + digit(low)?) as u8;
        }
        Ok(Self(token))
    }

    fn key_and_start(&self) -> (Zeroizing<[u8; 16]>, Zeroizing<[u8; 16]>) {
        let key = Zeroizing::new(md5(&[&self.0[..]]));
        let start = Zeroizing::new(md5(&[&key[..], &self.0[..]]));
        (key, start)
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(hidden)")
    }
}

/// The number Xiaomi gave one device. It belongs to the owner, so it isn't printed by accident either.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(u32);

impl DeviceId {
    /// None for 0 and the highest number: those mean "nobody".
    pub fn new(id: u32) -> Option<Self> {
        (id != 0 && id != u32::MAX).then_some(Self(id))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceId(hidden)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// None when the packet names nobody, as our own hello does.
    pub device: Option<DeviceId>,
    /// The device's own clock, in seconds. A command has to carry about the right time.
    pub stamp: u32,
}

/// The one packet that needs no token: "who is there, and what time do you have?"
pub fn hello() -> [u8; HEADER] {
    let mut packet = [0xFF; HEADER];
    packet[..4].copy_from_slice(&[0x21, 0x31, 0, 32]);
    packet
}

pub fn read_header(packet: &[u8]) -> Result<Header, PacketError> {
    let half = |at: usize| u16::from_be_bytes([packet[at], packet[at + 1]]);
    let whole = |at: usize| u32::from_be_bytes([packet[at], packet[at + 1], packet[at + 2], packet[at + 3]]);
    if packet.len() < HEADER || half(0) != MAGIC || usize::from(half(2)) != packet.len() {
        return Err(PacketError::NotMiio);
    }
    Ok(Header { device: DeviceId::new(whole(8)), stamp: whole(12) })
}

/// The answer to a hello is a header and nothing else.
pub fn read_hello(packet: &[u8]) -> Option<(DeviceId, u32)> {
    let header = read_header(packet).ok().filter(|_| packet.len() == HEADER)?;
    Some((header.device?, header.stamp))
}

pub fn encode(device: DeviceId, stamp: u32, token: &Token, message: &[u8]) -> Result<Vec<u8>, PacketError> {
    let (key, start) = token.key_and_start();
    let secret = cbc::Encryptor::<Aes128>::new(&(*key).into(), &(*start).into()).encrypt_padded_vec::<Pkcs7>(message);
    let length = u16::try_from(HEADER + secret.len()).map_err(|_| PacketError::TooLong)?;
    let mut packet = Vec::with_capacity(length.into());
    packet.extend_from_slice(&MAGIC.to_be_bytes());
    packet.extend_from_slice(&length.to_be_bytes());
    packet.extend_from_slice(&[0; 4]);
    packet.extend_from_slice(&device.get().to_be_bytes());
    packet.extend_from_slice(&stamp.to_be_bytes());
    let checksum = md5(&[&packet, &token.0[..], &secret]);
    packet.extend_from_slice(&checksum);
    packet.extend_from_slice(&secret);
    Ok(packet)
}

pub fn decode(packet: &[u8], token: &Token) -> Result<Vec<u8>, PacketError> {
    read_header(packet)?;
    let (head, secret) = packet.split_at(HEADER);
    let wanted = md5(&[&head[..16], &token.0[..], secret]);
    // Compares every byte, so the time it takes says nothing about where the first difference is.
    if wanted.iter().zip(&head[16..]).fold(0, |all, (a, b)| all | (a ^ b)) != 0 {
        return Err(PacketError::Checksum);
    }
    let (key, start) = token.key_and_start();
    cbc::Decryptor::<Aes128>::new(&(*key).into(), &(*start).into())
        .decrypt_padded_vec::<Pkcs7>(secret)
        .map_err(|_| PacketError::Encryption)
}

fn md5(parts: &[&[u8]]) -> [u8; 16] {
    let mut hash = Md5::new();
    parts.iter().for_each(|part| hash.update(part));
    hash.finalize().into()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    // Same check packet as the C# tests: the inputs are python-miio's published ones (no token, device 0x01234567,
    // time 0), and the bytes were made with a third program, not with this code.
    const KNOWN: &str = "21310030000000000123456700000000dbcfd26369cf65a172b5737cc131f6de754865dce4359d961e1bfee48e12817e";

    fn bytes(hex: &str) -> Vec<u8> {
        hex.as_bytes().chunks(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap()).collect()
    }

    fn id(n: u32) -> DeviceId {
        DeviceId::new(n).unwrap()
    }

    #[test]
    fn hello_and_its_answer_have_a_fixed_layout() {
        assert_eq!(hello()[..], bytes("21310020ffffffffffffffffffffffffffffffffffffffffffffffffffffffff"));
        let answer = bytes("21310020000000000123456701020304ffffffffffffffffffffffffffffffff");
        assert_eq!(read_hello(&answer), Some((id(0x0123_4567), 0x0102_0304)));
        assert_eq!(read_hello(&hello()), None, "our own hello, heard back, is nobody");
    }

    #[test]
    fn the_published_inputs_make_the_known_packet() {
        let token = Token::new([0; 16]);
        assert_eq!(encode(id(0x0123_4567), 0, &token, b"{\"id\": 123456}").unwrap(), bytes(KNOWN));
        assert_eq!(decode(&bytes(KNOWN), &token).unwrap(), b"{\"id\": 123456}");
    }

    #[test]
    fn a_changed_byte_is_noticed() {
        for at in [8, 16, 32, 47] {
            let mut packet = bytes(KNOWN);
            packet[at] ^= 1;
            assert_eq!(decode(&packet, &Token::new([0; 16])), Err(PacketError::Checksum), "byte {at}");
        }
        assert_eq!(decode(&bytes(KNOWN), &Token::new([1; 16])), Err(PacketError::Checksum), "another token");
    }

    #[test]
    fn lengths_are_checked() {
        assert_eq!(read_header(&[0; 31]), Err(PacketError::NotMiio));
        let mut packet = bytes(KNOWN);
        packet[3] += 1;
        assert_eq!(decode(&packet, &Token::new([0; 16])), Err(PacketError::NotMiio));
        assert_eq!(encode(id(1), 0, &Token::new([0; 16]), &[0; 65_536]), Err(PacketError::TooLong));
    }

    #[test]
    fn a_token_is_read_from_text_and_never_shown() {
        let token = Token::from_hex(" 00112233445566778899AABBccddeeff\n").unwrap();
        assert_eq!(token.0[..], bytes("00112233445566778899aabbccddeeff"));
        assert_eq!(format!("{token:?} {:?}", id(123)), "Token(hidden) DeviceId(hidden)");
        for wrong in ["", "0011", "0011223344556677889900112233445g", "ééééééééééééééééé", "+0112233445566778899aabbccddeeff"]
        {
            assert!(Token::from_hex(wrong).is_err(), "{wrong}");
        }
    }

    proptest! {
        #[test]
        fn what_goes_in_comes_out(token: [u8; 16], device in 1..u32::MAX, stamp: u32, message in "\\PC{0,200}") {
            let token = Token::new(token);
            let packet = encode(id(device), stamp, &token, message.as_bytes()).unwrap();
            prop_assert_eq!(read_header(&packet).unwrap(), Header { device: Some(id(device)), stamp });
            prop_assert_eq!(decode(&packet, &token).unwrap(), message.as_bytes());
        }

        #[test]
        fn no_bytes_can_make_it_panic(mut packet in prop::collection::vec(any::<u8>(), 0..200)) {
            decode(&packet, &Token::new([0; 16])).ok();
            if packet.len() >= 32 {
                let length = packet.len() as u16;
                packet[..2].copy_from_slice(&MAGIC.to_be_bytes());
                packet[2..4].copy_from_slice(&length.to_be_bytes());
                decode(&packet, &Token::new([0; 16])).ok();
                // The right checksum over nonsense.
                let checksum = md5(&[&packet[..16], &[0; 16], &packet[32..]]);
                packet[16..32].copy_from_slice(&checksum);
                decode(&packet, &Token::new([0; 16])).ok();
            }
        }
    }
}
