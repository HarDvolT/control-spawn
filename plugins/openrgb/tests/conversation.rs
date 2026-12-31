//! Whole conversations with a pretend OpenRGB. Ported from `OpenRgbTests.cs` where the C# version has the same test.

mod common;
use std::time::Duration;

use common::*;
use openrgb::*;

#[test]
fn greets_lists_and_colours_with_a_server_that_sends_byte_by_byte() {
    let (mut client, mut sent) = Client::connect();
    assert_eq!(sent, hex("4F524742 00000000 28000000 04000000 03000000"));
    let mut events = Vec::new();
    for byte in [speaks(6), count(1), packet(0, 1, &board(&[DIRECT], 0, &[(1, 1, 1)]))].concat() {
        let received = client.receive(&[byte]).unwrap();
        sent.extend(received.send);
        events.extend(received.events);
    }
    assert_eq!((client.version(), events), (3, vec![Event::Devices]));
    sent.extend(client.set_direct_mode(0).unwrap());
    sent.extend(client.set_colors(0, &[rgb(1, 2, 3)]).unwrap());
    let sent = split(&sent);
    assert_eq!(sent.iter().map(|packet| packet.1).collect::<Vec<_>>(), [40, 50, 0, 1, 1100, 1050]);
    assert_eq!(sent[1].2, b"Control Spawn\0");
    assert_eq!(sent[3].2, [3, 0, 0, 0]); // the version we agreed on
}

#[test]
fn takes_the_lower_version_of_the_two() {
    for (server, agreed) in [(0, 0), (1, 1), (2, 2), (3, 3), (4, 3), (6, 3), (u32::MAX, 3)] {
        assert_eq!(try_connected(server, &[]).unwrap().version(), agreed);
    }
}

#[test]
fn the_oldest_server_gets_a_second_connection() {
    let mut client = Client::connect().0;
    assert_eq!(client.reply_timeout(), Some(Duration::from_secs(2)));
    assert_eq!(client.no_answer(), Err(Error::NoGreeting));
    let (mut client, sent) = Client::connect_oldest();
    assert_eq!(ids(&sent), [50, 0]);
    let received = client.receive(&count(1)).unwrap();
    assert_eq!(received.send, packet(0, 1, &[])); // no version field: it wouldn't know it
    assert_eq!(client.version(), 0);
}

#[test]
fn a_changed_list_stops_every_command_until_it_is_read_again() {
    let device = board(&[DIRECT], 0, &[(1, 1, 1)]);
    let mut client = connected(std::slice::from_ref(&device));
    assert_eq!(client.reply_timeout(), None);
    // Three in a row are one piece of news.
    let received = client.receive(&packet(0, 100, &[]).repeat(3)).unwrap();
    assert_eq!(received, Received { send: vec![], events: vec![Event::ListChanged], changed: true });
    assert!(client.devices().is_empty());
    assert_eq!(client.set_direct_mode(0), Err(Error::NoDeviceList));
    assert_eq!(client.set_colors(0, &[rgb(0, 0, 0)]), Err(Error::NoDeviceList));

    assert_eq!(ids(&client.refresh().unwrap()), [0]);
    assert_eq!(client.refresh(), Err(Error::Busy));
    let _ = client.receive(&[count(1), packet(0, 1, &device)].concat()).unwrap();
    assert!(client.set_direct_mode(0).is_ok());
}

/// OpenRGB 1.1 really does this: the answer about a device can come before or after the count we asked for later, or
/// not at all.
#[test]
fn late_and_lost_answers_do_no_harm() {
    let device = |lights| packet(0, 1, &board(&[DIRECT], 0, &[(lights, lights, lights)]));
    let (old, new) = (device(1), device(5));
    for answers in [
        vec![old.clone(), count(1), new.clone()],
        vec![count(1), new.clone()],
        vec![count(1), new.clone(), new.clone()], // the first was late, but nothing had changed
    ] {
        // The list changes while device 0 is on its way.
        let mut client = Client::connect().0;
        let _ = client.receive(&[speaks(3), count(2)].concat()).unwrap();
        assert_eq!(client.receive(&packet(0, 100, &[])).unwrap().events, [Event::ListChanged]);
        assert_eq!(client.reply_timeout(), None);
        let _ = client.refresh().unwrap();
        assert_eq!(client.receive(&answers.concat()).unwrap().events, [Event::Devices]);
        assert_eq!(client.devices()[0].colors.len(), 5);
    }

    // The old answer comes in the place of the new one. When the new one follows, we notice.
    let mut client = Client::connect().0;
    let _ = client.receive(&[speaks(3), count(1), packet(0, 100, &[])].concat()).unwrap();
    let _ = client.refresh().unwrap();
    assert_eq!(client.receive(&[count(1), old].concat()).unwrap().events, [Event::Devices]);
    let _ = client.set_colors(0, &[rgb(1, 2, 3)]).unwrap();
    assert_eq!(client.receive(&new).unwrap().events, [Event::ListChanged]);
    assert!(client.devices().is_empty());

    // The list changes while the count is on its way: the first count is old, the second is ours.
    let mut client = Client::connect().0;
    let _ = client.receive(&[speaks(3), packet(0, 100, &[])].concat()).unwrap();
    let _ = client.refresh().unwrap();
    assert_eq!(client.receive(&count(7)).unwrap(), Received::default());
    assert_eq!(split(&client.receive(&count(1)).unwrap().send), [(0, 1, vec![3, 0, 0, 0])]);
}

#[test]
fn a_lost_answer_is_asked_for_once_more() {
    let device = packet(0, 1, &board(&[], 0, &[(1, 1, 1)]));
    let mut client = Client::connect().0;
    let _ = client.receive(&[speaks(3), count(1)].concat()).unwrap();
    assert_eq!(client.no_answer().unwrap(), packet(0, 0, &[]));
    assert_eq!(client.receive(&[count(1), device.clone()].concat()).unwrap().events, [Event::Devices]);
    assert_eq!(client.no_answer(), Ok(vec![])); // a clock that ran out too late

    // The next list gets its own second chance, but not a third.
    let _ = client.refresh().unwrap();
    assert!(client.no_answer().is_ok());
    assert_eq!(client.no_answer(), Err(Error::NoAnswer));
    assert_eq!(client.receive(&device), Err(Error::Broken));
}

#[test]
fn a_connector_is_resized_then_read_again() {
    let mut client = connected(&[board(&[], 0, &[(0, 120, 0)])]);
    assert!(client.devices()[0].colors.is_empty());
    assert_eq!(client.resize_zone(0, 0, 121), Err(Error::WrongZoneSize { min: 0, max: 120 }));
    assert_eq!(client.resize_zone(0, 1, 30), Err(Error::NoSuchZone));
    assert_eq!(client.resize_zone(1, 0, 30), Err(Error::NoSuchDevice));

    let mut sent = client.resize_zone(0, 0, 30).unwrap();
    assert_eq!(split(&sent)[0].2, hex("00000000 1E000000"));
    // The old list has the wrong number of lights now.
    assert_eq!(client.set_direct_mode(0), Err(Error::NoDeviceList));
    sent.extend(client.refresh().unwrap());
    let answer = [count(1), packet(0, 1, &board(&[], 0, &[(0, 120, 30)]))].concat();
    sent.extend(client.receive(&answer).unwrap().send);
    sent.extend(client.set_direct_mode(0).unwrap());
    sent.extend(client.set_colors(0, &[rgb(1, 2, 3); 30]).unwrap());
    assert_eq!(ids(&sent), [1000, 0, 1, 1100, 1050]);
}

#[test]
fn a_wrong_number_of_colours_is_refused() {
    let mut client = connected(&[board(&[], 0, &[(2, 2, 2)])]);
    for colors in [&[][..], &[rgb(1, 1, 1)], &[rgb(1, 1, 1); 3]] {
        assert_eq!(client.set_colors(0, colors), Err(Error::WrongColorCount { expected: 2 }));
    }
}

#[test]
fn nothing_is_sent_that_a_device_would_save() {
    let light = [rgb(1, 2, 3)];
    let with = |modes: &[(&str, u32)], active| connected(&[board(modes, active, &[(1, 1, 1)])]);
    let static_saves = ("Static", 1 << 6 | SAVES);

    // It is in a mode that saves. Direct doesn't, so after the switch colours are fine.
    let mut client = with(&[static_saves, DIRECT], 0);
    assert_eq!(client.set_colors(0, &light), Err(Error::SavesToDevice));
    assert_eq!(client.set_zone_colors(0, 0, &light), Err(Error::SavesToDevice));
    let settings = client.devices()[0].modes[0].settings.clone();
    assert_eq!(client.set_mode(0, 0, settings), Err(Error::SavesToDevice));
    assert_eq!(client.set_direct_mode(0).unwrap(), packet(0, 1100, &[]));
    // Only OpenRGB itself can say that it switched.
    for (active, colours) in [(0, Err(Error::SavesToDevice)), (1, Ok(()))] {
        assert_eq!(client.set_colors(0, &light), Err(Error::SavesToDevice));
        assert_eq!(client.check(0).unwrap(), packet(0, 1, &3u32.to_le_bytes()));
        assert_eq!(client.set_colors(0, &light), Err(Error::NoDeviceList), "the answer isn't there yet");
        let answer = packet(0, 1, &board(&[static_saves, DIRECT], active, &[(1, 1, 1)]));
        assert_eq!(client.receive(&answer).unwrap().events, [Event::Checked { device: 0 }]);
        assert_eq!(client.set_colors(0, &light).map(drop), colours);
    }

    // An older OpenRGB says that it switched, and the device stays in its mode.
    let mut client = try_connected(5, &[board(&[static_saves, DIRECT], 0, &[(1, 1, 1)])]).unwrap();
    assert_eq!(client.set_direct_mode(0), Err(Error::SavesToDevice));

    // OpenRGB would pick a mode that saves.
    for modes in [&[static_saves][..], &[("Direct", 1 << 5 | SAVES), DIRECT], &[("Direct", SAVES), static_saves]] {
        assert_eq!(with(modes, 0).set_direct_mode(0), Err(Error::SavesToDevice));
    }
    // OpenRGB names a mode that isn't there, and one of them saves.
    assert_eq!(with(&[DIRECT, static_saves], 9).set_colors(0, &light), Err(Error::SavesToDevice));
    // None of the three modes: OpenRGB leaves the device in the one that saves.
    let mut client = with(&[("Rainbow", SAVES)], 0);
    let _ = client.set_direct_mode(0).unwrap();
    assert_eq!(client.set_colors(0, &light), Err(Error::SavesToDevice));
}

#[test]
fn a_device_is_looked_at_again() {
    let one = |lights| packet(0, 1, &board(&[DIRECT], 0, &[(lights, lights, lights)]));
    let mut client = connected(&[board(&[DIRECT], 0, &[(1, 1, 1)])]);
    let _ = client.check(0).unwrap();
    assert!(client.reply_timeout().is_some());
    assert_eq!(client.check(0), Err(Error::NoDeviceList), "one at a time");
    assert_eq!(client.receive(&one(1)).unwrap().events, [Event::Checked { device: 0 }]);
    assert_eq!((client.devices().len(), client.reply_timeout()), (1, None));
    // Another device has the number now, so nothing of the list is right.
    let _ = client.check(0).unwrap();
    assert_eq!(client.receive(&one(2)).unwrap().events, [Event::ListChanged]);
    assert!(client.devices().is_empty());

    // The list changes while we wait. The answer that is still to come is about the old one.
    let mut client = connected(&[board(&[DIRECT], 0, &[(1, 1, 1)])]);
    let _ = client.check(0).unwrap();
    assert_eq!(client.receive(&packet(0, 100, &[])).unwrap().events, [Event::ListChanged]);
    assert!(client.receive(&one(1)).unwrap().events.is_empty());

    // No answer comes: the whole list is read again.
    let mut client = connected(&[board(&[DIRECT], 0, &[(1, 1, 1)])]);
    let _ = client.check(0).unwrap();
    assert_eq!(client.no_answer().unwrap(), packet(0, 0, &[]));
}

/// OpenRGB goes by what a mode is set to now, not by what it could do.
#[test]
fn direct_colours_follow_the_colour_choice_a_mode_is_set_to() {
    let light = [rgb(1, 2, 3)];
    let with = |modes: &[(&str, u32, u32)]| connected(&[board_in(modes, 0, &[(1, 1, 1)])]);

    // "Custom" could take colours but is set to random ones. OpenRGB passes it over for "Static", which saves.
    let static_saves = ("Static", 1 << 6 | SAVES, 2);
    let mut client = with(&[("Custom", 1 << 5, 3), static_saves]);
    assert_eq!(client.set_direct_mode(0), Err(Error::SavesToDevice));
    assert_eq!(client.devices()[0].active_mode, Some(0)); // nothing was sent, so nothing changed

    // Set to a colour for each light, "Custom" is the pick. We can change that choice ourselves, and it counts.
    let mut client = with(&[("Custom", 1 << 5, 1), static_saves]);
    assert!(client.set_direct_mode(0).is_ok());
    let random = ModeSettings { color_mode: 3, ..client.devices()[0].modes[0].settings.clone() };
    let _ = client.set_mode(0, 0, random).unwrap();
    assert_eq!(client.set_direct_mode(0), Err(Error::SavesToDevice));

    // The flags don't matter, and a "Static" that doesn't save is fine.
    for modes in [[("Custom", 1 << 5, 3), ("Static", 0, 2)], [("Custom", 1 << 5, 0), ("Static", 1 << 6, 1)]] {
        let mut client = with(&modes);
        assert!(client.set_direct_mode(0).is_ok());
        assert_eq!(client.devices()[0].active_mode, Some(1));
        assert!(client.set_colors(0, &light).is_ok());
    }

    // Passed over by OpenRGB, but it saves: too doubtful.
    let mut client = with(&[("Custom", 1 << 5 | SAVES, 3), ("Static", 1 << 6, 2)]);
    assert_eq!(client.set_direct_mode(0), Err(Error::SavesToDevice));
}

#[test]
fn a_mode_keeps_to_what_the_device_offers() {
    let mut client = connected(&[board(&[DIRECT, ("Breathing", 1 << 6)], 0, &[(1, 1, 1)])]);
    let now = client.devices()[0].modes[1].settings.clone();
    for (settings, what) in [
        (ModeSettings { speed: 11, ..now.clone() }, "speed"),
        (ModeSettings { brightness: 101, ..now.clone() }, "brightness"),
        (ModeSettings { direction: 6, ..now.clone() }, "direction"),
        (ModeSettings { color_mode: 4, ..now.clone() }, "colour choice"),
        (ModeSettings { colors: vec![rgb(0, 0, 0); 3], ..now.clone() }, "number of colours"),
    ] {
        assert_eq!(client.set_mode(0, 1, settings), Err(Error::WrongModeSetting(what)));
    }
    assert_eq!(client.set_mode(0, 2, now.clone()), Err(Error::NoSuchMode));
    let fast = ModeSettings { speed: 1, colors: vec![rgb(9, 9, 9); 2], ..now };
    assert!(client.set_mode(0, 1, fast.clone()).is_ok());
    assert_eq!((client.devices()[0].active_mode, &client.devices()[0].modes[1].settings), (Some(1), &fast));
}
