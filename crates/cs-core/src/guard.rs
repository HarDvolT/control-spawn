//! Checks what a plugin says to a USB device, and what it gets to hear. No I/O.
//!
//! These are lists of what may pass, never of what may not. A maker's settings channel can also carry typed keys, new
//! firmware and a reset, and there is no complete list of those.

use std::collections::BTreeMap;

const LONG_REPORT: u8 = 0x11;
const LONG: usize = 20;
const SHORT_REPORT: u8 = 0x10;
const SHORT: usize = 7;
/// The feature that says where the others are. It is always first.
const ROOT: u8 = 0;
/// What the receiver says when a mouse comes or goes.
const CONNECTION: u8 = 0x41;

/// Logitech's features that may be used, and their functions that only read. Nothing that changes a mouse is here yet.
const READS: [(u16, &[u8]); 6] = [
    (0x0003, &[0]),       // model numbers
    (0x0005, &[0, 1]),    // name
    (0x1004, &[0, 1]),    // battery
    (0x2202, &[1, 2, 5]), // DPI: what it can do, the values it has, the value now
    (0x8061, &[0, 2]),    // report rate: the values it has, the value now
    (0x8100, &[2]),       // whether the mouse follows its saved profile. The others here reach its memory
];

/// The guard for Logitech's HID++ 2.0. A mouse gives every feature a number of its own, so the guard learns those from
/// the mouse's answers. A plugin that says "this one is the battery" isn't believed.
#[derive(Debug, Default)]
pub struct Hidpp20 {
    /// By device behind the receiver, and the number it gave the feature.
    places: BTreeMap<(u8, u8), u16>,
    waiting: Option<Waiting>,
}

#[derive(Debug, Clone, Copy)]
struct Waiting {
    device: u8,
    place: u8,
    /// The function, and the mark that comes back with the answer.
    call: u8,
    /// The feature whose place it asks for.
    looks_for: Option<u16>,
}

impl Hidpp20 {
    /// Before each message. After an error nothing may be sent.
    pub fn outgoing(&mut self, message: &[u8]) -> Result<(), &'static str> {
        self.waiting = None;
        let Ok(&[LONG_REPORT, device, place, call, high, low, ..]) = <&[u8; LONG]>::try_from(message) else {
            return Err("That isn't a message this guard knows.");
        };
        // 0 marks what a mouse says by itself, and its answer couldn't be told from that.
        if !matches!(device, 1..=6 | 0xFF) || call & 0xF == 0 {
            return Err("That isn't a message this guard knows.");
        }
        let (function, asked) = (call >> 4, u16::from_be_bytes([high, low]));
        let looks_for = (place == ROOT && function == 0).then_some(asked);
        let fine = match (looks_for, place) {
            (Some(feature), _) => READS.iter().any(|(id, _)| *id == feature),
            (None, ROOT) => function == 1, // "Are you there?"
            (None, _) => match self.places.get(&(device, place)) {
                Some(feature) => READS.iter().any(|(id, functions)| id == feature && functions.contains(&function)),
                None => return Err("Ask the device where this feature is first."),
            },
        };
        if !fine {
            return Err("Plugins may not do that to a device.");
        }
        self.waiting = Some(Waiting { device, place, call, looks_for });
        Ok(())
    }

    /// True for the answer to the last message, also when it is an error. Nothing else may reach a plugin.
    pub fn incoming(&mut self, report: &[u8]) -> bool {
        let (device, place, call, first) = match report {
            [LONG_REPORT, rest @ ..] if report.len() == LONG => (rest[0], rest[1], rest[2], rest[3]),
            [SHORT_REPORT, rest @ ..] if report.len() == SHORT => (rest[0], rest[1], rest[2], rest[3]),
            _ => return false,
        };
        if report[0] == SHORT_REPORT && place == CONNECTION {
            // Maybe another mouse is there now, with other numbers.
            self.places.retain(|(known, _), _| *known != device);
            self.waiting.take_if(|w| w.device == device);
            return false;
        }
        let Some(waiting) = self.waiting.filter(|w| w.device == device) else { return false };
        // An error names what it is about one byte later.
        if matches!(place, 0x8F | 0xFF) && (call, first) == (waiting.place, waiting.call) {
            self.waiting = None;
            return true;
        }
        if (place, call) != (waiting.place, waiting.call) {
            return false;
        }
        if let Some(feature) = waiting.looks_for {
            self.places.retain(|(known, _), id| *known != device || *id != feature);
            // 0 means that the mouse doesn't have it.
            if first != ROOT {
                self.places.insert((device, first), feature);
            }
        }
        self.waiting = None;
        true
    }

    /// Whoever else talks to this mouse gets the same reports as we do. When another program looks for a feature in
    /// the same moment with the same mark, its answer looks like ours, and then a place would have a wrong name. So
    /// every place is asked for twice, the second time with this message.
    pub fn second_look(message: &[u8]) -> Option<Vec<u8>> {
        let [LONG_REPORT, _, ROOT, call @ 1..=15, ..] = *message else { return None };
        let mut again = message.to_vec();
        again[3] = call % 15 + 1;
        Some(again)
    }

    /// The two looks didn't agree.
    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn long(start: &[u8]) -> Vec<u8> {
        let mut report = vec![LONG_REPORT];
        report.extend(start);
        report.resize(LONG, 0);
        report
    }

    /// A guard that knows where the DPI is: at 9.
    fn knows_dpi() -> Hidpp20 {
        let mut guard = Hidpp20::default();
        guard.outgoing(&long(&[1, 0, 0x01, 0x22, 0x02])).unwrap();
        assert!(guard.incoming(&long(&[1, 0, 0x01, 9])));
        guard
    }

    #[test]
    fn reading_passes_and_changing_does_not() {
        let mut guard = knows_dpi();
        for function in 0..16u8 {
            let sent = guard.outgoing(&long(&[1, 9, function << 4 | 3]));
            assert_eq!(sent.is_ok(), [1, 2, 5].contains(&function), "function {function}");
        }
    }

    #[test]
    fn dangerous_features_can_not_even_be_looked_for() {
        // Firmware, reset, hidden features, buttons, a spy on buttons, macros.
        for feature in [0x00C0u16, 0x00C2, 0x00C3, 0x00D0, 0x1802, 0x1E00, 0x1B04, 0x8110, 0x8010] {
            let [high, low] = feature.to_be_bytes();
            assert!(Hidpp20::default().outgoing(&long(&[1, 0, 0x01, high, low])).is_err(), "{feature:04X}");
        }
    }

    #[test]
    fn a_place_comes_from_the_mouse_and_only_for_that_mouse() {
        assert!(Hidpp20::default().outgoing(&long(&[1, 9, 0x51])).is_err(), "nobody asked where 9 is");
        let mut guard = knows_dpi();
        assert!(guard.outgoing(&long(&[2, 9, 0x51])).is_err(), "another mouse");
        assert!(!guard.incoming(&[SHORT_REPORT, 2, CONNECTION, 0, 0, 0, 0]));
        assert!(guard.outgoing(&long(&[1, 9, 0x51])).is_ok());
        assert!(!guard.incoming(&[SHORT_REPORT, 1, CONNECTION, 0, 0, 0, 0]));
        assert!(!guard.incoming(&long(&[1, 9, 0x51])), "the mouse that was asked is gone");
        assert!(guard.outgoing(&long(&[1, 9, 0x51])).is_err(), "maybe another mouse now");
    }

    #[test]
    fn only_the_answer_gets_through_and_only_once() {
        let mut guard = knows_dpi();
        let answer = long(&[1, 9, 0x51, 0, 6, 64]);
        assert!(!guard.incoming(&answer), "nobody asked yet");
        guard.outgoing(&long(&[1, 9, 0x51])).unwrap();
        // A button press, another program's answer, another mouse, and things of other lengths.
        for other in [long(&[1, 9, 0x00]), long(&[1, 9, 0x52]), long(&[2, 9, 0x51]), answer[..19].to_vec(), vec![], vec![0x11]] {
            assert!(!guard.incoming(&other), "{other:?}");
        }
        assert!(guard.incoming(&answer));
        assert!(!guard.incoming(&answer));
        for error in [&[SHORT_REPORT, 1, 0x8F, 9, 0x51, 9, 0][..], &long(&[1, 0xFF, 9, 0x51, 8])] {
            guard.outgoing(&long(&[1, 9, 0x51])).unwrap();
            assert!(guard.incoming(error), "{error:?}");
        }
    }

    #[test]
    fn the_second_look_differs_only_in_its_mark() {
        let first = long(&[1, 0, 0x0F, 0x22, 0x02]);
        let second = Hidpp20::second_look(&first).unwrap();
        assert_eq!((second[3], &second[4..]), (1, &first[4..]));
        assert_eq!(Hidpp20::second_look(&long(&[1, 0, 0x11])), None, "only for places");
    }

    proptest! {
        /// Whatever a plugin and a device say: only listed messages go out, and only what was asked for comes in.
        #[test]
        fn nothing_else_passes(steps in prop::collection::vec((any::<bool>(), 0..3u8, prop_oneof![0..12u8, any::<u8>()], any::<u8>(), any::<[u8; 2]>()), 1..60)) {
            let mut guard = Hidpp20::default();
            let mut open = false;
            for (ours, device, place, call, [a, b]) in steps {
                let report = long(&[device, place, call, a, b]);
                if ours {
                    let names_a_feature = place == ROOT && call >> 4 == 0;
                    open = guard.outgoing(&report).is_ok();
                    if open {
                        prop_assert!(call & 0xF != 0 && device != 0);
                        prop_assert!(!names_a_feature || READS.iter().any(|(id, _)| id.to_be_bytes() == [a, b]));
                        prop_assert!(place == ROOT || guard.places.contains_key(&(device, place)));
                        prop_assert!(call >> 4 != 6 && call >> 4 != 3, "no function that sets a value");
                    }
                } else if guard.incoming(&report) {
                    prop_assert!(open);
                    open = false;
                }
            }
        }
    }
}
