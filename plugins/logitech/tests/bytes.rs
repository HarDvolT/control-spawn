//! Example bytes written by hand from the documented layouts. **None were recorded from a real mouse.**
//! The number unique to one mouse is a made-up 11 22 33 44.
#![allow(clippy::unwrap_used)] // Clippy lets #[test] functions unwrap, but not the helpers beside them.

use logitech::*;

const WIRELESS: u8 = 1; // receiver slot
const ID: u8 = 0xA; // our software id

fn mouse() -> Target {
    Target::receiver(WIRELESS, ID).unwrap()
}

/// A long report: header, then parameters padded with zeros.
fn long(feature_index: u8, function: u8, params: &[u8]) -> [u8; 20] {
    let mut report = [0; 20];
    report[..4].copy_from_slice(&[0x11, WIRELESS, feature_index, function << 4 | ID]);
    report[4..4 + params.len()].copy_from_slice(params);
    report
}

fn at(feature: Feature, index: u8) -> Location {
    locate(mouse(), feature).read(&long(0, 0, &[index])).unwrap().unwrap()
}

/// Checks the bytes we send, then reads the example answer.
fn ask<A>(request: Request<A>, index: u8, function: u8, sent: &[u8], answer: &[u8]) -> Result<A, Error> {
    assert_eq!(request.bytes(), &long(index, function, sent));
    request.read(&long(index, function, answer)).map(|a| a.expect("this is our answer"))
}

fn dpi_choices(axis: Axis, pages: &[&[u8]]) -> Result<Option<DpiChoices>, Error> {
    let mut list = DpiList::new(axis);
    for (number, page) in (0u8..).zip(pages) {
        let head = [0, axis as u8, number];
        let request = list.next(mouse(), at(Feature::Dpi, 9)).unwrap();
        if let Some(done) = list.add(ask(request, 9, 2, &head, &[&head[..], page].concat())?)? {
            return Ok(Some(done));
        }
    }
    Ok(None)
}

#[test]
fn whole_messages_byte_by_byte() {
    let mut expected = [0; 20];
    expected[..6].copy_from_slice(&[0x11, 0x01, 0x00, 0x0A, 0x22, 0x02]);
    assert_eq!(locate(mouse(), Feature::Dpi).bytes(), &expected);
    let mut expected = [0; 20];
    expected[..7].copy_from_slice(&[0x11, 0xFF, 0x00, 0x13, 0, 0, 0x5A]);
    assert_eq!(ping(Target::cable(3).unwrap(), 0x5A).bytes(), &expected);
}

#[test]
fn finds_only_the_right_usb_devices() {
    assert_eq!(connection(0x046D, 0xC54D, 0xFF00), Some(Connection::Wireless));
    assert_eq!(connection(0x046D, 0xC09B, 0xFF00), Some(Connection::Cable));
    assert_eq!(connection(0x046D, 0xC54D, 0x0001), None); // the ordinary mouse part
    assert_eq!(connection(0x258A, 0xC54D, 0xFF00), None);
}

#[test]
fn bad_slots_and_software_ids_make_no_target() {
    assert!(Target::receiver(0, 1).is_none() && Target::receiver(7, 1).is_none());
    assert!(Target::receiver(1, 0).is_none() && Target::cable(16).is_none());
}

#[test]
fn ping_gives_the_version_and_checks_the_mark() {
    assert_eq!(ask(ping(mouse(), 0x5A), 0, 1, &[0, 0, 0x5A], &[4, 2, 0x5A]), Ok((4, 2)));
    assert!(matches!(ask(ping(mouse(), 0x5A), 0, 1, &[0, 0, 0x5A], &[4, 2, 0x5B]), Err(Error::Unexpected(_))));
}

#[test]
fn a_missing_feature_is_an_error() {
    let answer = locate(mouse(), Feature::Battery).read(&long(0, 0, &[0]));
    assert_eq!(answer, Err(Error::Missing(Feature::Battery)));
}

#[test]
fn model_numbers() {
    let request = || model_ids(mouse(), at(Feature::ModelIds, 2)).unwrap();
    let read = |params: &[u8]| ask(request(), 2, 0, &[], params);
    let ours = read(&[3, 0x11, 0x22, 0x33, 0x44, 0, 0b1100, 0x40, 0xA9, 0xC0, 0x9B]).unwrap();
    assert_eq!(ours, ModelIds { wireless: Some(0x40A9), usb: Some(0xC09B) });
    assert!(ours.is_superlight_2());
    // The PRO X2 Superstrike's model numbers, from Solaar's device notes.
    assert!(!read(&[3, 0x11, 0x22, 0x33, 0x44, 0, 0b1100, 0x40, 0xBD, 0xC0, 0xA8]).unwrap().is_superlight_2());
    // Bluetooth LE comes before the receiver number.
    let bluetooth = read(&[3, 0x11, 0x22, 0x33, 0x44, 0, 0b0110, 0xB0, 0x01, 0x40, 0xA9]).unwrap();
    assert_eq!(bluetooth, ModelIds { wireless: Some(0x40A9), usb: None });
    assert!(matches!(read(&[3, 0, 0, 0, 0, 0, 0b1111, 1, 1, 2, 2, 3, 3, 4, 4]), Err(Error::Unexpected(_))));
}

#[test]
fn name_in_two_parts() {
    let name = b"PRO X SUPERLIGHT 2";
    let here = at(Feature::Name, 3);
    let length = ask(name_length(mouse(), here).unwrap(), 3, 0, &[], &[name.len() as u8]).unwrap();
    let mut read = ask(name_part(mouse(), here, 0).unwrap(), 3, 1, &[0], &name[..16]).unwrap();
    read.extend(ask(name_part(mouse(), here, 16).unwrap(), 3, 1, &[16], &name[16..]).unwrap());
    read.truncate(length.into());
    assert_eq!(read, name);
}

#[test]
fn battery_level_and_charging() {
    let here = at(Feature::Battery, 6);
    let abilities = ask(battery_abilities(mouse(), here).unwrap(), 6, 0, &[], &[0x0F, 0b11]).unwrap();
    assert_eq!(abilities, BatteryAbilities { percent: true, rechargeable: true });
    let read = |abilities, params: &[u8]| ask(battery(mouse(), here, abilities).unwrap(), 6, 1, &[], params).unwrap();
    assert_eq!(read(abilities, &[83, 4, 0]), Battery { percent: Some(83), charging: Charging::No });
    assert_eq!(read(abilities, &[40, 4, 2]), Battery { percent: Some(40), charging: Charging::Yes });
    assert_eq!(read(abilities, &[100, 8, 3]).charging, Charging::Full);
    assert_eq!(read(abilities, &[255, 8, 9]), Battery { percent: None, charging: Charging::Unknown });
    // A mouse that doesn't measure percent sends 0. That must not look like an empty battery.
    let no_percent = BatteryAbilities { percent: false, rechargeable: true };
    assert_eq!(read(no_percent, &[0, 4, 0]).percent, None);
}

#[test]
fn current_dpi() {
    let here = at(Feature::Dpi, 9);
    let abilities = ask(dpi_abilities(mouse(), here).unwrap(), 9, 1, &[0], &[0, 5, 0b11]).unwrap();
    assert_eq!(abilities, DpiAbilities { separate_y: true, lift_off: true });
    let read = |abilities, params: &[u8]| ask(dpi(mouse(), here, abilities).unwrap(), 9, 5, &[0], params);
    // 1600 and 1200, defaults 800, lift-off 2
    let params = [0, 0x06, 0x40, 0x03, 0x20, 0x04, 0xB0, 0x03, 0x20, 2];
    assert_eq!(read(abilities, &params), Ok(Dpi { x: 1600, y: 1200, lift_off: 2 }));
    let plain = DpiAbilities { separate_y: false, lift_off: false };
    assert_eq!(read(plain, &params), Ok(Dpi { x: 1600, y: 1600, lift_off: 0 }));
    assert!(matches!(read(abilities, &[0; 10]), Err(Error::Unexpected(_))));
    assert!(matches!(read(abilities, &[1, 0x06, 0x40]), Err(Error::Unexpected(_)))); // sensor 1
}

// 100, step 1 to 200, step 2 to 500, step 5 to 1000, step 50 to 44000. The third range starts on
// page 0 and ends on page 1, in the middle of a value.
const PAGES: [&[u8]; 2] =
    [&[0x00, 0x64, 0xE0, 0x01, 0x00, 0xC8, 0xE0, 0x02, 0x01, 0xF4, 0xE0, 0x05, 0x03], &[0xE8, 0xE0, 0x32, 0xAB, 0xE0, 0, 0]];

#[test]
fn dpi_list_across_two_pages() {
    let choices = dpi_choices(Axis::X, &PAGES).unwrap().unwrap();
    assert_eq!(choices.ranges().last(), Some(&DpiRange { from: 1000, to: 44000, step: 50 }));
    for good in [100, 101, 200, 202, 500, 505, 1000, 1600, 44000] {
        assert!(choices.offers(good), "{good}");
    }
    for bad in [0, 99, 203, 501, 1001, 1601, 44050, u16::MAX] {
        assert!(!choices.offers(bad), "{bad}");
    }
}

#[test]
fn odd_dpi_lists() {
    // The end isn't a whole number of steps away: the last step before it counts.
    let uneven = dpi_choices(Axis::X, &[&[0, 100, 0xE0, 30, 0, 200, 0, 0]]).unwrap().unwrap();
    assert_eq!(uneven.ranges().last(), Some(&DpiRange { from: 100, to: 190, step: 30 }));
    let refused = |page: &[u8]| matches!(dpi_choices(Axis::X, &[page]), Err(Error::Unexpected(_)));
    assert!(refused(&[0, 0])); // empty
    assert!(refused(&[0xE0, 1, 0, 200, 0, 0])); // a range without a start
    assert!(refused(&[0, 100, 0xE0, 0, 0, 200, 0, 0])); // step 0
    assert!(refused(&[0, 200, 0xE0, 1, 0, 100, 0, 0])); // backwards
    let endless = [&[1u8; 13][..]; 20];
    assert!(matches!(dpi_choices(Axis::X, &endless), Err(Error::Unexpected(_))));
}

#[test]
fn set_dpi_keeps_lift_off_and_refuses_values_the_mouse_lacks() {
    let here = at(Feature::Dpi, 9);
    let x = dpi_choices(Axis::X, &PAGES).unwrap().unwrap();
    let y = dpi_choices(Axis::Y, &PAGES).unwrap().unwrap();
    let now = Dpi { x: 800, y: 800, lift_off: 1 };
    let request = set_dpi(mouse(), here, now, &x, Some(&y), 1600).unwrap();
    assert!(request.changes_mouse());
    assert_eq!(ask(request, 9, 6, &[0, 0x06, 0x40, 0x06, 0x40, 1], &[]), Ok(()));
    assert_eq!(set_dpi(mouse(), here, now, &x, Some(&y), 1601).err(), Some(Error::NotOffered));
    assert_eq!(set_dpi(mouse(), here, now, &y, Some(&x), 1600).err(), Some(Error::NotOffered)); // swapped
    let narrow = dpi_choices(Axis::Y, &[&[0x03, 0x20, 0, 0]]).unwrap().unwrap(); // 800 only
    assert_eq!(set_dpi(mouse(), here, now, &x, Some(&narrow), 1600).err(), Some(Error::NotOffered));
}

#[test]
fn polling_rates() {
    let here = at(Feature::ReportRate, 13);
    let request = rate_choices(mouse(), here, Connection::Wireless).unwrap();
    let wireless = ask(request, 13, 0, &[1], &[0x00, 0x7F]).unwrap();
    assert_eq!(wireless.hz, [125, 250, 500, 1000, 2000, 4000, 8000]);
    let request = rate_choices(mouse(), here, Connection::Cable).unwrap();
    let cable = ask(request, 13, 0, &[0], &[0xFF, 0x8F]).unwrap(); // unknown bits are left out
    assert_eq!(cable.hz, [125, 250, 500, 1000]);

    let read = |code| ask(rate(mouse(), here, Connection::Wireless).unwrap(), 13, 2, &[1], &[code]);
    assert_eq!((read(0), read(3), read(6)), (Ok(125), Ok(1000), Ok(8000)));
    assert!(matches!(read(7), Err(Error::Unexpected(_))));

    let request = set_rate(mouse(), here, &wireless, 2000).unwrap();
    assert!(request.changes_mouse());
    assert_eq!(ask(request, 13, 3, &[4], &[]), Ok(()));
    assert_eq!(set_rate(mouse(), here, &cable, 2000).err(), Some(Error::NotOffered));
    assert_eq!(set_rate(mouse(), here, &wireless, 1001).err(), Some(Error::NotOffered));
}

#[test]
fn who_is_in_control() {
    let read = |mode| ask(control(mouse(), at(Feature::OnboardProfiles, 14)).unwrap(), 14, 2, &[], &[mode]);
    assert_eq!((read(1), read(2)), (Ok(Control::SavedProfile), Ok(Control::Pc)));
    assert!(matches!(read(0), Err(Error::Unexpected(_))));
}

#[test]
fn a_location_works_for_its_own_feature_only() {
    let battery_place = at(Feature::Battery, 6);
    assert_eq!(dpi_abilities(mouse(), battery_place).err(), Some(Error::WrongFeature));
    assert_eq!(control(mouse(), battery_place).err(), Some(Error::WrongFeature));
}

#[test]
fn errors_from_mouse_and_receiver() {
    let request = rate(mouse(), at(Feature::ReportRate, 13), Connection::Wireless).unwrap();
    // Long error: FF, then our feature index, our function and id, then the code.
    let mut busy = [0; 20];
    busy[..6].copy_from_slice(&[0x11, WIRELESS, 0xFF, 13, 0x2A, 8]);
    assert_eq!(request.read(&busy), Err(Error::Refused(Refusal::Busy)));
    // Short error from the receiver when the mouse is off.
    assert_eq!(request.read(&[0x10, WIRELESS, 0x8F, 13, 0x2A, 0x09, 0]), Err(Error::Unreachable));
    // An error about someone else's message isn't ours.
    assert_eq!(request.read(&[0x10, WIRELESS, 0x8F, 13, 0x2B, 0x09, 0]), Ok(None));
}

#[test]
fn messages_that_are_not_ours_are_skipped() {
    let request = rate(mouse(), at(Feature::ReportRate, 13), Connection::Wireless).unwrap();
    let ours = long(13, 2, &[3]);
    for (byte, other) in [(0, 0x02), (1, 2), (2, 12), (3, 0x2B), (3, 0x3A), (3, 0x20)] {
        let mut report = ours;
        report[byte] = other;
        assert_eq!(request.read(&report), Ok(None), "byte {byte}");
    }
    assert_eq!(request.read(&[]), Ok(None));
    assert_eq!(request.read(&ours[..19]), Ok(None));
    assert_eq!(request.read(&ours), Ok(Some(1000)));
}

#[test]
fn a_short_answer_is_not_padded_with_zeros() {
    // Padded, this would read as the end of the DPI list.
    let request = DpiList::new(Axis::X).next(mouse(), at(Feature::Dpi, 9)).unwrap();
    assert!(matches!(request.read(&[0x10, WIRELESS, 9, 0x2A, 0, 0, 0]), Err(Error::Unexpected(_))));
}

/// Every answer shape with pseudo-random contents: errors are fine, a panic isn't.
#[test]
fn random_answers_never_panic() {
    let abilities = DpiAbilities { separate_y: true, lift_off: true };
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut byte = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u8
    };
    for _ in 0..50_000 {
        let mut params = [0; 16];
        params.fill_with(&mut byte);
        let _ = model_ids(mouse(), at(Feature::ModelIds, 2)).unwrap().read(&long(2, 0, &params));
        params[0] = 0;
        let _ = dpi(mouse(), at(Feature::Dpi, 9), abilities).unwrap().read(&long(9, 5, &params));
        params[1] = 0;
        params[2] = 0;
        let mut list = DpiList::new(Axis::X);
        let page = list.next(mouse(), at(Feature::Dpi, 9)).unwrap().read(&long(9, 2, &params));
        if let Ok(Some(choices)) = list.add(page.unwrap().unwrap()) {
            let _ = choices.offers(u16::from_be_bytes([byte(), byte()]));
        }
    }
}
