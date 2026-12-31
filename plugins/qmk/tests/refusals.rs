//! Who is refused. The ids are written out again here, so a change to the list in the crate doesn't change the test.

use controlspawn_qmk::{Keyboard, Refused};
use proptest::prelude::*;

/// The Redragon K632 of docs/devices/redragon-k632nb.md: on its cable, and its wireless receiver.
const K632: [(u16, u16); 2] = [(0x258A, 0x0049), (0x25A7, 0xFA70)];

/// Also with the right page and usage, and the never list is the reason given even with wrong ones.
#[test]
fn the_redragon_k632_is_never_talked_to() {
    for (vendor, product) in K632 {
        for (page, usage) in [(0xFF60, 0x61), (0xFF00, 0x01), (0x0001, 0x06), (0, 0)] {
            assert_eq!(Keyboard::accept(vendor, product, page, usage), Err(Refused::NeverTalkTo));
        }
    }
}

#[test]
fn every_other_usage_page_and_usage_is_refused() {
    let accept = |page, usage| Keyboard::accept(0x1234, 0x0001, page, usage);
    for other in 0..=u16::MAX {
        assert_eq!(accept(other, 0x61).is_ok(), other == 0xFF60, "page {other:04X}");
        assert_eq!(accept(0xFF60, other).is_ok(), other == 0x61, "usage {other:04X}");
    }
}

proptest! {
    #[test]
    fn any_device(vendor: u16, product: u16, page: u16, usage: u16) {
        // Random numbers would almost never be the right ones, so each case is also tried on the right channel.
        for (page, usage) in [(page, usage), (0xFF60, 0x61)] {
            let expected = if K632.contains(&(vendor, product)) {
                Err(Refused::NeverTalkTo)
            } else if (page, usage) != (0xFF60, 0x61) {
                Err(Refused::NotRawHid)
            } else {
                Ok((vendor, product))
            };
            let got = Keyboard::accept(vendor, product, page, usage).map(|k| (k.vendor(), k.product()));
            prop_assert_eq!(got, expected);
        }
    }
}
