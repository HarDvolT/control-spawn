//! Single messages, byte by byte. Ported from `OpenRgbTests.cs` where the C# version has the same test.

mod common;
use common::*;
use controlspawn_openrgb::*;

/// Protocol 0, written by hand: name "A", one light, colour 1, 2, 3.
const OLDEST: &str =
    "32000000 00000000 02004100 010000010000010000010000 000000000000 0000 0100 04004C45440000000000 010001020300";

fn read(version: u32, device: &[u8]) -> Result<Controller, Error> {
    try_connected(version, &[device.to_vec()]).map(|client| client.devices()[0].clone())
}

/// One of everything, in the layout of each version.
fn full(version: u32) -> Vec<u8> {
    let mut b = Bytes::default();
    b.u32s(&[1]);
    b.text("Board");
    if version >= 1 {
        b.text("Vendor");
    }
    ["Description", "Firmware", "Serial", "USB"].iter().for_each(|text| b.text(text));
    b.u16(1);
    b.u32s(&[0]);
    b.text("Direct");
    b.u32s(&[77, 1, 1, 10]);
    if version >= 3 {
        b.u32s(&[1, 100]);
    }
    b.u32s(&[1, 1, 2]);
    if version >= 3 {
        b.u32s(&[80]);
    }
    b.u32s(&[0, 1]);
    b.u16(1);
    b.0.extend([10, 20, 30, 0]);
    b.u16(1);
    b.text("Zone");
    b.u32s(&[2, 1, 1, 1]);
    b.u16(16);
    b.u32s(&[1, 2, 0, u32::MAX]);
    b.u16(1);
    b.text("LED");
    b.u32s(&[0]);
    b.u16(1);
    b.0.extend([1, 2, 3, 0]);
    b.sized()
}

#[test]
fn colours_match_the_fixed_example() {
    let one = board(&[], 0, &[(1, 1, 1)]);
    let mut client = connected(&[one.clone(), one.clone(), one]);
    let sent = client.set_colors(2, &[rgb(0x11, 0x22, 0x33)]).unwrap();
    assert_eq!(sent, hex("4F524742 02000000 1A040000 0A000000 0A000000 0100 11223300"));
}

#[test]
fn zone_colours_name_the_zone() {
    let mut client = connected(&[board(&[], 0, &[(1, 1, 1), (2, 2, 2)])]);
    let sent = client.set_zone_colors(0, 1, &[rgb(1, 2, 3), rgb(4, 5, 6)]).unwrap();
    assert_eq!(sent, hex("4F524742 00000000 1B040000 12000000 12000000 01000000 0200 01020300 04050600"));
    assert_eq!(client.set_zone_colors(0, 1, &[rgb(1, 2, 3)]), Err(Error::WrongColorCount { expected: 2 }));
    assert_eq!(client.set_zone_colors(0, 2, &[]), Err(Error::NoSuchZone));
}

#[test]
fn reads_a_device_from_the_oldest_version() {
    let device = read(0, &hex(OLDEST)).unwrap();
    assert_eq!((device.name.as_str(), device.vendor.as_str()), ("A", ""));
    assert_eq!(device.leds, [Led { name: "LED".into(), value: 0 }]);
    assert_eq!(device.colors, [rgb(1, 2, 3)]);
    assert_eq!(device.active_mode, None);
}

#[test]
fn reads_modes_zones_and_grids_of_each_version() {
    for version in 0..=3 {
        let device = read(version, &full(version)).unwrap();
        assert_eq!(device.vendor, if version >= 1 { "Vendor" } else { "" });
        assert_eq!((kind_name(device.kind), device.location.as_str()), ("RAM", "USB"));
        assert_eq!(device.active_mode, Some(0));
        let mode = &device.modes[0];
        assert_eq!((mode.speed, mode.settings.speed), ((1, 10), 2));
        let brightness = if version >= 3 { ((1, 100), 80) } else { ((0, 0), 0) };
        assert_eq!((mode.brightness, mode.settings.brightness), brightness);
        assert_eq!(mode.settings.colors, [rgb(10, 20, 30)]);
        assert_eq!(device.zones[0].matrix, Some(Matrix { height: 1, width: 2, cells: vec![Some(0), None] }));
        assert_eq!(device.zone_lights(0), Some(0..1));
        // The layout of another version doesn't fit.
        assert!(read(if version == 3 { 2 } else { 3 }, &full(version)).is_err());
    }
}

#[test]
fn setting_a_mode_keeps_its_inner_value_and_length() {
    // Protocol 0: a mode "D" with inner value 77 and nothing else, in a device without lights.
    let mut b = Bytes::default();
    b.u32s(&[0]);
    (0..5).for_each(|_| b.text(""));
    b.u16(1);
    b.u32s(&[0]);
    b.text("D");
    b.u32s(&[77, 0, 0, 0, 0, 0, 0, 0, 0]);
    (0..4).for_each(|_| b.u16(0));
    let mut client = try_connected(0, &[b.sized()]).unwrap();
    let settings = client.devices()[0].modes[0].settings.clone();
    let sent = split(&client.set_mode(0, 0, settings).unwrap());
    let expected = "32000000 00000000 0200 4400 4D000000".to_string() + &"0".repeat(68);
    assert_eq!(sent, [(0, 1101, hex(&expected))]);
}

#[test]
fn setting_a_mode_sends_back_what_the_server_described() {
    let device = full(3);
    let mut client = connected(std::slice::from_ref(&device));
    let settings = client.devices()[0].modes[0].settings.clone();
    let sent = split(&client.set_mode(0, 0, settings).unwrap()).remove(0).2;
    let start = device.windows(7).position(|bytes| bytes == b"Direct\0").unwrap() - 2;
    let mode = &sent[8..];
    assert_eq!(mode, &device[start..start + mode.len()]);
    assert_eq!(mode[mode.len() - 6..], [1, 0, 10, 20, 30, 0]);
}

#[test]
fn broken_devices_are_refused() {
    let good = hex(OLDEST);
    assert!(read(0, &good).is_ok());
    assert_eq!(read(0, &good[..good.len() - 1]), Err(Error::Malformed("its size field is wrong")));
    let mut no_end_mark = good.clone();
    no_end_mark[11] = 1;
    assert_eq!(read(0, &no_end_mark), Err(Error::Malformed("a text without its end mark")));
    let mut longer = [good.as_slice(), &[0]].concat();
    longer[0] += 1;
    assert_eq!(read(0, &longer), Err(Error::Malformed("it is longer than it should be")));

    // A grid that claims 0xFFFFFFFF rows of 2.
    let mut grid = full(3);
    let at = grid.windows(12).position(|bytes| bytes == [1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]).unwrap();
    grid[at..at + 4].fill(0xFF);
    assert_eq!(read(3, &grid), Err(Error::Malformed("a grid of the wrong size")));
}

#[test]
fn a_zone_can_promise_more_lights_than_the_device_has() {
    let mut device = board(&[], 0, &[(0, 9, 1), (0, 9, 1)]);
    // The first zone now says it has 0xFFFFFFFF lights.
    let at = device.windows(8).position(|bytes| bytes == [9, 0, 0, 0, 1, 0, 0, 0]).unwrap() + 4;
    device[at..at + 4].fill(0xFF);
    let mut client = connected(&[device]);
    assert_eq!((client.devices()[0].zone_lights(0), client.devices()[0].zone_lights(1)), (None, None));
    assert_eq!(client.set_zone_colors(0, 0, &[]), Err(Error::NoSuchZone));
}

#[test]
fn kinds_have_the_names_of_todays_app() {
    let names = [-1, 0, 2, 4, 18, 19, i32::MAX].map(kind_name);
    assert_eq!(names, ["Other", "Motherboard", "GPU", "LED strip", "Keypad", "Other", "Other"]);
}
