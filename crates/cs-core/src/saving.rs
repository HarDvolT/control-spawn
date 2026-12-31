//! Devices that may write their own memory each time they are changed, without saying so with the mark that the guard
//! looks for (`1 << 9`). Nothing that changes a light goes to them. No I/O, and only `std`: the OpenRGB plugin builds
//! this same file, so there is one list.
//!
//! **From** OpenRGB 1.1, commit 8e16de2, the release in `build/dependencies.json`. A driver's note at the top of its
//! `RGBController_*.cpp` says `@save :robot:` when it saves by itself. 69 drivers have that note, and the code of each
//! was read. Nothing was tried on a device.
//!
//! - 19 of them are here: their code shows that direct mode saves, or doesn't show that it doesn't.
//! - 23 are not, because every mode carries the mark, so the guard sees it.
//! - 27 are not, because their direct mode is apart from saving. Some of those save once when direct mode is switched
//!   on. That is fine as long as the core doesn't switch over and over.
//! - 3 more are here that save without the note.
//!
//! **What stays invisible:** a driver that saves with no word about it in its code.
//!
//! **What a client can go by:** the kind of device, its maker and the start of its description. The driver's name isn't
//! sent.
//!
//! **To make it again** for a newer release:
//! 1. Take the tag of the new release from `build/dependencies.json`.
//! 2. In its source, find every `RGBController_*.cpp` whose note says `@save :robot:`. OpenRGB's own job
//!    "Supported Devices" makes a table of the notes (`scripts/build-supported-devices-md.sh`), but it leaves out every
//!    driver that isn't USB, I2C or SMBus, so search the source too.
//! 3. The note alone isn't enough. For every other driver, follow what its colour functions call, and look for save,
//!    persist, flash and EEPROM. That is how the three without a note were found.
//! 4. In each driver found, look at the modes. It stays off the list only if **every** mode carries
//!    `MODE_FLAG_AUTOMATIC_SAVE`, or its direct mode is shown not to save, by its code or by a test on that device.
//! 5. Note the maker and description it sets. Look whether another driver sets the same ones: `MSIMonitor` and
//!    `MSIMonitor72` do, and so do three drivers for Razer.

/// What the window says about a device on the list.
pub const KEEPS: &str = "Left alone: each new colour may wear out its memory";

/// OpenRGB's numbers for kinds of device.
const LED_STRIP: u32 = 4;
const KEYBOARD: u32 = 5;
const MOUSEMAT: u32 = 7;

/// A driver, and how a device of it is recognised. Every clue that is given has to fit.
#[derive(Debug)]
pub struct Saver {
    /// The driver's name in its note.
    pub driver: &'static str,
    /// Under `Controllers/` in OpenRGB's source. Only a folder, or nothing, where the file wasn't noted.
    pub file: &'static str,
    /// Where its note says that it saves, if that was noted.
    pub line: Option<u32>,
    /// Given where the description is the device's own name.
    pub kind: Option<u32>,
    /// Exactly the maker. Empty: it comes from the device.
    pub vendor: &'static str,
    /// How the description starts. Empty: it is the device's own name.
    pub description: &'static str,
}

pub const SAVERS: &[Saver] = &[
    Saver {
        driver: "ASrock Polychrome USB",
        file: "ASRockPolychromeUSBController/RGBController_ASRockPolychromeUSB.cpp",
        line: Some(23),
        kind: None,
        vendor: "ASRock",
        description: "ASRock Polychrome USB Device",
    },
    // Also in direct mode its fifth zone is set with the message of a normal mode, on every change.
    Saver {
        driver: "Coolermaster ARGB",
        file: "CoolerMasterController/CMARGBController/RGBController_CMARGBController.cpp",
        line: Some(18),
        kind: None,
        vendor: "Cooler Master",
        description: "Cooler Master ARGB Controller Device",
    },
    // Its "Direct" is the command that is a saving "Custom" on their desk and monitor.
    Saver {
        driver: "Coolermaster Small ARGB",
        file: "CoolerMasterController/CMSmallARGBController/RGBController_CMSmallARGBController.cpp",
        line: Some(18),
        kind: None,
        vendor: "Cooler Master",
        description: "Cooler Master Small ARGB Controller Device",
    },
    Saver {
        driver: "Coolermaster RGB",
        file: "CoolerMasterController/CMRGBController/RGBController_CMRGBController.cpp",
        line: Some(52),
        kind: Some(LED_STRIP),
        vendor: "Cooler Master",
        description: "",
    },
    Saver {
        driver: "Coolermaster Masterkeys Keyboards",
        file: "CoolerMasterController/CMKeyboardController/RGBController_CMKeyboardController.cpp",
        line: Some(19),
        kind: None,
        vendor: "",
        description: "Cooler Master Keyboard Device",
    },
    Saver {
        driver: "Coolermaster Mouse Pad",
        file: "CoolerMasterController/CMMP750Controller/RGBController_CMMP750Controller.cpp",
        line: Some(18),
        kind: Some(MOUSEMAT),
        vendor: "Cooler Master",
        description: "",
    },
    Saver {
        driver: "Corsair Vengeance",
        file: "CorsairVengeanceController/RGBController_CorsairVengeance.cpp",
        line: Some(19),
        kind: None,
        vendor: "Corsair",
        description: "Corsair Vengeance RGB Device",
    },
    Saver {
        driver: "MSI MS-1565 Mystic Light Keyboard (64 Byte)",
        file: "MSIKeyboardController/MSIKeyboard1565Controller/RGBController_MSIMysticLightKB.cpp",
        line: Some(18),
        kind: None,
        vendor: "MSI",
        description: "MSI Mystic Light MS-1565 Keyboard Device",
    },
    Saver {
        driver: "MSI GL66 Mystic Light Keyboard (64 Byte)",
        file: "MSIKeyboardController/MSIMysticLight64Controller/RGBController_MSIMysticLight64.cpp",
        line: Some(20),
        kind: None,
        vendor: "MSI",
        description: "MSI Mystic Light Device (64-byte)",
    },
    Saver {
        driver: "EK Loop Connect",
        file: "EKController/RGBController_EKController.cpp",
        line: None,
        kind: Some(LED_STRIP),
        vendor: "EK",
        description: "",
    },
    // "Custom" is written into profile 1.
    Saver {
        driver: "Laview Technology Mice",
        file: "LaviewTechnologyController",
        line: None,
        kind: None,
        vendor: "",
        description: "Glorious Device",
    },
    Saver {
        driver: "Edifier Halo Pixelbar, its screen",
        file: "EdifierHaloController",
        line: None,
        kind: None,
        vendor: "Edifier",
        description: "Edifier Halo PixelBar Pixel Display Color",
    },
    Saver { driver: "Epomaker TH80 Pro", file: "", line: None, kind: Some(KEYBOARD), vendor: "Epomaker", description: "" },
    Saver {
        driver: "Witmod Keyboard",
        file: "WitmodKeyboardController",
        line: None,
        kind: None,
        vendor: "",
        description: "Witmod Keyboard Device",
    },
    // Direct mode writes to an address, and the code doesn't say in which memory.
    Saver {
        driver: "Razer Kraken",
        file: "RazerController",
        line: None,
        kind: None,
        vendor: "Razer",
        description: "Razer Kraken Device",
    },
    Saver {
        driver: "Razer Hanbo Chroma",
        file: "RazerController",
        line: None,
        kind: None,
        vendor: "Razer",
        description: "Razer Hanbo Device",
    },
    // Probably fine: direct mode is its message for following the screen.
    Saver {
        driver: "Robobloq Monitor Light Strip",
        file: "RobobloqLightStripController",
        line: None,
        kind: None,
        vendor: "Robobloq",
        description: "Robobloq Monitor Light Strip",
    },
    // Also Kraken X3 and Elite, Smart Device V2 and the RGB & Fan Controller. Probably fine, and many people have one, so
    // it is the first to try on a real device.
    Saver {
        driver: "NZXT Hue2",
        file: "NZXTHue2Controller",
        line: None,
        kind: None,
        vendor: "NZXT",
        description: "NZXT Hue 2 Device",
    },
    Saver { driver: "NZXT Hue+", file: "", line: None, kind: None, vendor: "NZXT", description: "NZXT Hue+ Device" },
    // Three that save, and whose note doesn't say it.
    // On some of its devices every colour goes out as one to keep, and a client can't see on which. Mice, headsets,
    // keyboards, mousepads and the receivers.
    Saver {
        driver: "Logitech Lightspeed",
        file: "LogitechController",
        line: None,
        kind: None,
        vendor: "Logitech",
        description: "Logitech Wireless Lightspeed Device",
    },
    Saver {
        driver: "Logitech Lightspeed, asleep",
        file: "LogitechController",
        line: None,
        kind: None,
        vendor: "Logitech",
        description: "Idle Logitech Wireless Lightspeed Device",
    },
    // The mouse saves what it shows by itself. The Rival 3 has the same description.
    Saver {
        driver: "SteelSeries Rival 5",
        file: "",
        line: None,
        kind: None,
        vendor: "SteelSeries",
        description: "SteelSeries Mouse Device",
    },
    // Every frame ends with its command to save.
    Saver {
        driver: "Skyloong GK104 Pro",
        file: "",
        line: None,
        kind: None,
        vendor: "Skyloong",
        description: "Skyloong GK104 Pro Keyboard",
    },
];

/// Whether a device is on the list, by what OpenRGB says about it.
pub fn keeps(kind: u32, vendor: &[u8], description: &[u8]) -> bool {
    SAVERS.iter().any(|saver| {
        saver.kind.is_none_or(|wanted| wanted == kind)
            && (saver.vendor.is_empty() || vendor == saver.vendor.as_bytes())
            && description.starts_with(saver.description.as_bytes())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: u32 = 0;
    const MEMORY: u32 = 1;
    const CARD: u32 = 2;
    const COOLER: u32 = 3;
    const MOUSE: u32 = 6;
    const HEADSET: u32 = 8;
    const SPEAKER: u32 = 12;
    const UNKNOWN: u32 = 14;

    /// Every driver on the list, with the words that OpenRGB sends for it. "Anybody" where the maker comes from the
    /// device, "Its own name" where the description does.
    #[test]
    fn every_driver_that_saves_is_caught() {
        for (kind, vendor, description) in [
            (BOARD, "ASRock", "ASRock Polychrome USB Device"),
            (LED_STRIP, "Cooler Master", "Cooler Master ARGB Controller Device"),
            (LED_STRIP, "Cooler Master", "Cooler Master Small ARGB Controller Device"),
            (LED_STRIP, "Cooler Master", "Its own name"),
            (KEYBOARD, "Anybody", "Cooler Master Keyboard Device"),
            (MOUSEMAT, "Cooler Master", "Its own name"),
            (MEMORY, "Corsair", "Corsair Vengeance RGB Device"),
            (KEYBOARD, "MSI", "MSI Mystic Light MS-1565 Keyboard Device"),
            (KEYBOARD, "MSI", "MSI Mystic Light Device (64-byte)"),
            (LED_STRIP, "EK", "Its own name"),
            (MOUSE, "Anybody", "Glorious Device"),
            (SPEAKER, "Edifier", "Edifier Halo PixelBar Pixel Display Color"),
            (KEYBOARD, "Epomaker", "Its own name"),
            (KEYBOARD, "Anybody", "Witmod Keyboard Device"),
            (HEADSET, "Razer", "Razer Kraken Device"),
            (COOLER, "Razer", "Razer Hanbo Device"),
            (LED_STRIP, "Robobloq", "Robobloq Monitor Light Strip 27"),
            (LED_STRIP, "NZXT", "NZXT Hue 2 Device"),
            (LED_STRIP, "NZXT", "NZXT Hue+ Device"),
            (MOUSE, "Logitech", "Logitech Wireless Lightspeed Device"),
            (HEADSET, "Logitech", "Logitech Wireless Lightspeed Device"),
            (UNKNOWN, "Logitech", "Idle Logitech Wireless Lightspeed Device"),
            (MOUSE, "SteelSeries", "SteelSeries Mouse Device"),
            (KEYBOARD, "Skyloong", "Skyloong GK104 Pro Keyboard"),
        ] {
            assert!(keeps(kind, vendor.as_bytes(), description.as_bytes()), "{vendor}: {description}");
        }
    }

    #[test]
    fn what_looks_alike_is_not_on_the_list() {
        for (kind, vendor, description) in [
            // The owner's board, card and memory.
            (BOARD, "ASUS", "ASUS Aura USB Mainboard Device"),
            (CARD, "ASRock", "ASRock GPU RGB Controller"),
            (MEMORY, "Corsair", "Corsair DRAM RGB Device"),
            // Drivers whose direct mode was shown not to save.
            (MOUSE, "Razer", "Razer Device"),
            (BOARD, "MSI", "MSI Mystic Light Device (185-byte)"),
            (KEYBOARD, "Logitech", "Logitech G815 Keyboard Device"),
            (MOUSE, "Cooler Master", "Its own name"),
            // The description with another maker, and nothing at all.
            (BOARD, "Nobody", "ASRock Polychrome USB Device"),
            (KEYBOARD, "", ""),
        ] {
            assert!(!keeps(kind, vendor.as_bytes(), description.as_bytes()), "{vendor}: {description}");
        }
    }

    /// An entry without a description fits by its kind and maker, or it would fit far too much.
    #[test]
    fn every_entry_has_a_clue() {
        for saver in SAVERS {
            let both = saver.kind.is_some() && !saver.vendor.is_empty();
            assert!(!saver.description.is_empty() || both, "{}", saver.driver);
        }
    }
}
