//! One miIO packet, as it comes off the network. The token is all zeros, so seeds can carry real packets.

#![no_main]

use std::net::Ipv4Addr;

use control_spawn_fuzz::unhex;
use libfuzzer_sys::fuzz_target;
use md5::{Digest, Md5};
use mihome::packet::{self, DeviceId, Token};
use mihome::search::read_answers;

const HEADER: usize = 32;

fuzz_target!(|data: &[u8]| {
    let data = unhex(data);
    let token = Token::new([0; 16]);
    if packet::read_hello(&data).is_some() {
        assert_eq!(data.len(), HEADER);
    }
    let address = Ipv4Addr::new(192, 0, 2, 10);
    assert!(read_answers([(address, &data[..]), (address, &data[..])]).len() <= 1);
    if let Ok(message) = packet::decode(&data, &token) {
        let header = packet::read_header(&data).expect("a packet that decodes has a header");
        assert!(message.len() < data.len() - HEADER);
        if let Some(device) = header.device {
            let again = packet::encode(device, header.stamp, &token, &message).expect("it fitted before");
            assert_eq!(packet::read_header(&again), Ok(header));
            assert_eq!(packet::decode(&again, &token).expect("what we write, we can read"), message);
        }
    }

    // A fuzzer can't guess a checksum, so make it right and let the bytes reach the decryption.
    let mut signed = data.to_vec();
    if signed.len() >= HEADER
        && let Ok(length) = u16::try_from(signed.len())
    {
        signed[..2].copy_from_slice(&[0x21, 0x31]);
        signed[2..4].copy_from_slice(&length.to_be_bytes());
        let mut hash = Md5::new();
        hash.update(&signed[..16]);
        hash.update([0; 16]);
        hash.update(&signed[HEADER..]);
        signed[16..HEADER].copy_from_slice(&hash.finalize());
        let _ = packet::decode(&signed, &token);
    }

    // The same bytes as a message of our own.
    let device = DeviceId::new(1001).expect("a device number");
    if let Ok(ours) = packet::encode(device, 1, &token, &data) {
        assert_eq!(packet::decode(&ours, &token).expect("what we write, we can read"), &data[..]);
    }
    if let Ok(text) = std::str::from_utf8(&data) {
        let _ = Token::from_hex(text);
    }
});
