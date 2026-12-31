//! Devices that may write their own memory each time they are changed, without saying so with the mark that the guard
//! looks for (`1 << 9`). Nothing that changes a light goes to them. No I/O, and only `std`: the OpenRGB plugin builds
//! this same file, so there is one list.
//!
//! **From** OpenRGB 1.1, commit 8e16de2, the release in `build/dependencies.json`. A driver's note at the top of its
//! `RGBController_*.cpp` says `@save :robot:` when it saves by itself.
//!
//! **What a client can go by:** the kind of device, its maker, the start of its description and its name. Its place
//! (`location`) isn't used: every driver that was read takes it from its controller, and those weren't read.
//!
//! **To make it again** for a newer release:
//! 1. Take the tag of the new release from `build/dependencies.json`.
//! 2. In its source, find every `RGBController_*.cpp` whose note says `@save :robot:`. OpenRGB's own job
//!    "Supported Devices" makes a table of the notes (`scripts/build-supported-devices-md.sh`), but it leaves out every
//!    driver that isn't USB, I2C or SMBus, so search the source too.
//! 3. In each, look at the modes. A driver stays off only if **every** mode carries `MODE_FLAG_AUTOMATIC_SAVE`, or its
//!    direct mode is shown not to save, by its code or by a test on that device.
//! 4. Note the maker and description it sets, and the line of the note. What you can't read stays on the list, with
//!    `line: None` and a wide clue.
//!
//! **Off the list, because every mode carries the mark**, so the guard sees them (file under `Controllers/`, line of the
//! note): `ASRockSMBusController/…/RGBController_ASRockASRRGBSMBus.cpp:21`, `…PolychromeV1SMBus.cpp:30`,
//! `…PolychromeV2SMBus.cpp:29`, `AsusLegacyUSBController/…/RGBController_AsusCerberusKeyboard.cpp:21`,
//! `…AsusSagarisKeyboard.cpp:20`, `…AsusStrixClaw.cpp:18`, `CherryKeyboardController/RGBController_CherryKeyboard.cpp:35`.
//! Their keyboards and mice are still caught by the wide entries below.
//!
//! **None is off because its direct mode was shown not to save.** No controller's code was read for that, and nothing
//! was tried on a device.

/// What the window says about a device on the list.
pub const KEEPS: &str = "Keeps its own colours: it may save each change";

/// OpenRGB's numbers for kinds of device.
const MEMORY: u32 = 1;
const LED_STRIP: u32 = 4;
const KEYBOARD: u32 = 5;
const MOUSE: u32 = 6;
const MOUSEMAT: u32 = 7;

/// A driver, and how a device of it is recognised. Every clue that is given has to fit.
#[derive(Debug)]
pub struct Saver {
    /// The driver's name in its note.
    pub driver: &'static str,
    /// Under `Controllers/` in OpenRGB's source. Only a folder, or nothing, where the file isn't known.
    pub file: &'static str,
    /// Where the note says that it saves. None: **the source wasn't read**. Then it is on the list by OpenRGB's table of
    /// the notes, and the clue is wide: it wasn't seen what the driver puts in.
    pub line: Option<u32>,
    pub kind: Option<u32>,
    /// Exactly the maker. Empty: any.
    pub vendor: &'static str,
    /// How the description starts. Empty: any.
    pub description: &'static str,
    /// A word in the maker, the description or the name, in any case. Empty: none. Never counts for the PC's memory,
    /// which no driver found this way drives.
    pub word: &'static str,
}

const fn says(driver: &'static str, file: &'static str, line: u32, vendor: &'static str, description: &'static str) -> Saver {
    Saver { driver, file, line: Some(line), kind: None, vendor, description, word: "" }
}

/// For a driver whose description is the device's own name.
const fn of_kind(driver: &'static str, file: &'static str, line: u32, vendor: &'static str, kind: u32) -> Saver {
    Saver { driver, file, line: Some(line), kind: Some(kind), vendor, description: "", word: "" }
}

/// Not read, and desk gear: every device of this kind.
const fn any(driver: &'static str, file: &'static str, kind: u32) -> Saver {
    Saver { driver, file, line: None, kind: Some(kind), vendor: "", description: "", word: "" }
}

/// Not read: everything that names this brand.
const fn named(driver: &'static str, file: &'static str, word: &'static str) -> Saver {
    Saver { driver, file, line: None, kind: None, vendor: "", description: "", word }
}

pub const SAVERS: &[Saver] = &[
    // Read: the driver sets no mark at all, or none on the mode in which it takes our colours.
    says(
        "ASrock Polychrome USB",
        "ASRockPolychromeUSBController/RGBController_ASRockPolychromeUSB.cpp",
        23,
        "ASRock",
        "ASRock Polychrome USB Device",
    ),
    says(
        "Coolermaster ARGB",
        "CoolerMasterController/CMARGBController/RGBController_CMARGBController.cpp",
        18,
        "Cooler Master",
        "Cooler Master ARGB Controller Device",
    ),
    // Its effects carry the mark, "Direct" doesn't.
    says(
        "Cooler Master GD160 ARGB Gaming Desk",
        "CoolerMasterController/CMGD160Controller/RGBController_CMGD160Controller.cpp",
        19,
        "Cooler Master",
        "Cooler Master GD160 Gaming Desk Device",
    ),
    // The maker comes from the device.
    says(
        "Coolermaster Masterkeys Keyboards",
        "CoolerMasterController/CMKeyboardController/RGBController_CMKeyboardController.cpp",
        19,
        "",
        "Cooler Master Keyboard Device",
    ),
    of_kind(
        "Coolermaster Master Mouse",
        "CoolerMasterController/CMMM711Controller/RGBController_CMMM711Controller.cpp",
        20,
        "Cooler Master",
        MOUSE,
    ),
    of_kind(
        "Coolermaster Master Mouse",
        "CoolerMasterController/CMMM712Controller/RGBController_CMMM712Controller.cpp",
        22,
        "Cooler Master",
        MOUSE,
    ),
    of_kind(
        "Coolermaster Mouse Pad",
        "CoolerMasterController/CMMP750Controller/RGBController_CMMP750Controller.cpp",
        18,
        "Cooler Master",
        MOUSEMAT,
    ),
    // Its effects carry the mark, "Direct" doesn't.
    says(
        "Coolermaster Gaming Monitor",
        "CoolerMasterController/CMMonitorController/RGBController_CMMonitorController.cpp",
        20,
        "CoolerMaster",
        "CoolerMaster Monitor Device",
    ),
    of_kind(
        "Coolermaster RGB",
        "CoolerMasterController/CMRGBController/RGBController_CMRGBController.cpp",
        52,
        "Cooler Master",
        LED_STRIP,
    ),
    says(
        "Coolermaster Small ARGB",
        "CoolerMasterController/CMSmallARGBController/RGBController_CMSmallARGBController.cpp",
        18,
        "Cooler Master",
        "Cooler Master Small ARGB Controller Device",
    ),
    says(
        "Corsair Peripherals V2 Hardware",
        "CorsairPeripheralV2Controller/RGBController_CorsairV2Hardware.cpp",
        22,
        "Corsair",
        "Corsair Peripheral V2 HW Device",
    ),
    says(
        "Corsair Vengeance",
        "CorsairVengeanceController/RGBController_CorsairVengeance.cpp",
        19,
        "Corsair",
        "Corsair Vengeance RGB Device",
    ),
    says(
        "Logitech G203L",
        "LogitechController/LogitechG203LController/RGBController_LogitechG203L.cpp",
        16,
        "Logitech",
        "Logitech Mouse Device",
    ),
    says(
        "Logitech G213",
        "LogitechController/LogitechG213Controller/RGBController_LogitechG213.cpp",
        38,
        "Logitech",
        "Logitech G213 Keyboard Device",
    ),
    says(
        "Logitech G815",
        "LogitechController/LogitechG815Controller/RGBController_LogitechG815.cpp",
        179,
        "Logitech",
        "Logitech G815 Keyboard Device",
    ),
    // Also the one without a number pad, "G915TKL".
    says(
        "Logitech G915",
        "LogitechController/LogitechG915Controller/RGBController_LogitechG915.cpp",
        271,
        "Logitech",
        "Logitech G915",
    ),
    says(
        "Logitech Lightsync Mouse",
        "LogitechController/LogitechGLightsyncController/RGBController_LogitechGLightsync.cpp",
        18,
        "Logitech",
        "Logitech G Lightsync Mouse",
    ),
    says(
        "Logitech Lightsync Mouse (1 Zone)",
        "LogitechController/LogitechGLightsyncController/RGBController_LogitechGLightsync1zone.cpp",
        18,
        "Logitech",
        "Logitech G Lightsync Mouse Single Zone",
    ),
    says(
        "MSI MS-1565 Mystic Light Keyboard (64 Byte)",
        "MSIKeyboardController/MSIKeyboard1565Controller/RGBController_MSIMysticLightKB.cpp",
        18,
        "MSI",
        "MSI Mystic Light MS-1565 Keyboard Device",
    ),
    says(
        "MSI GL66 Mystic Light Keyboard (64 Byte)",
        "MSIKeyboardController/MSIMysticLight64Controller/RGBController_MSIMysticLight64.cpp",
        20,
        "MSI",
        "MSI Mystic Light Device (64-byte)",
    ),
    // Some effects carry the mark, "Direct", "Static" and others don't.
    says("MSIMonitor", "MSIMonitorController/RGBController_MSIMonitor.cpp", 18, "MSI", "MSI Monitor (Gaming Controller)"),
    // Not read. Keyboards, mice and mousepads can't be told apart by what wasn't seen, so all of them are on the list.
    any("EVision Keyboard", "EVisionKeyboardController", KEYBOARD),
    any("Lenovo Legion K500 and K510", "LenovoControllers", KEYBOARD),
    any("Epomaker TH80 Pro", "", KEYBOARD),
    any("Genesis Thor 300", "", KEYBOARD),
    any("Winbond Gaming Keyboard", "WinbondGamingKeyboardController", KEYBOARD),
    any("Witmod Keyboard", "WitmodKeyboardController", KEYBOARD),
    any("MSI Vigor GK30", "MSIVigorController", KEYBOARD),
    any(
        "Roccat Vulcan Keyboard",
        "RoccatController/RoccatVulcanKeyboardController/RGBController_RoccatVulcanKeyboard.cpp",
        KEYBOARD,
    ),
    any("Lenovo Legion M300", "LenovoControllers/LenovoM300Controller/RGBController_LenovoM300.cpp", MOUSE),
    any("Sinowealth Mice", "SinowealthController", MOUSE),
    any("Redragon Mice", "RedragonController", MOUSE),
    any("Laview Technology Mice", "LaviewTechnologyController", MOUSE),
    any("Roccat Burst, Kone and Kova mice", "RoccatController", MOUSE),
    any("Roccat Sense Aimo Mousepad", "RoccatController/RoccatSenseAimoController/RGBController_RoccatSenseAimo.cpp", MOUSEMAT),
    // Not read, and not only desk gear: by the brand.
    named("Razer, Razer ARGB, Razer Hanbo Chroma and Razer Kraken", "RazerController", "razer"),
    named("Corsair Lighting Node", "CorsairLightingNodeController/RGBController_CorsairLightingNode.cpp", "corsair"),
    named("EK Loop Connect", "EKController/RGBController_EKController.cpp", "ek"),
    named("EVGA ACX 30", "EVGASMBusController/RGBController_EVGAACX30SMBus.cpp", "evga"),
    named("Edifier Halo Pixelbar", "EdifierHaloController", "edifier"),
    named("Gigabyte AORUS PC Case and Aorus Laptop", "", "aorus"),
    named("LGMonitor", "LGMonitorController", "lg"),
    named("Lenovo Legion", "LenovoControllers", "lenovo"),
    named("MSI Mystic Light boards and MSIMonitor72", "", "msi"),
    named("Manli GPU", "ManliGPUController", "manli"),
    named("NZXT Hue2", "NZXTHue2Controller", "nzxt"),
    named("Robobloq Monitor Light Strip", "RobobloqLightStripController", "robobloq"),
    named("ZOTAC RTX 30, 40 and 50 series GPU", "", "zotac"),
];

/// Whether a device is on the list, by what OpenRGB says about it.
pub fn keeps(kind: u32, name: &[u8], vendor: &[u8], description: &[u8]) -> bool {
    SAVERS.iter().any(|saver| saver.fits(kind, name, vendor, description))
}

impl Saver {
    fn fits(&self, kind: u32, name: &[u8], vendor: &[u8], description: &[u8]) -> bool {
        let has_word = |text: &[u8]| {
            text.split(|letter| !letter.is_ascii_alphanumeric()).any(|word| word.eq_ignore_ascii_case(self.word.as_bytes()))
        };
        self.kind.is_none_or(|wanted| wanted == kind)
            && (self.vendor.is_empty() || vendor == self.vendor.as_bytes())
            && description.starts_with(self.description.as_bytes())
            && (self.word.is_empty() || kind != MEMORY && [name, vendor, description].into_iter().any(has_word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOARD: u32 = 0;
    const CARD: u32 = 2;

    #[test]
    fn one_device_for_each_kind_of_clue() {
        for (kind, name, vendor, description) in [
            // The maker and the description.
            (BOARD, "Pretend board", "ASRock", "ASRock Polychrome USB Device"),
            // The description alone, and only its start.
            (KEYBOARD, "Pretend keys", "Nobody", "Cooler Master Keyboard Device"),
            (BOARD, "Pretend keys", "Logitech", "Logitech G915TKL Keyboard Device"),
            // The maker and the kind.
            (LED_STRIP, "Pretend strip", "Cooler Master", "Pretend strip"),
            // The kind alone.
            (MOUSE, "Pretend mouse", "Nobody", ""),
            // A word in the name, the maker or the description.
            (CARD, "Pretend ZOTAC card", "Nobody", ""),
            (BOARD, "Pretend board", "Msi", ""),
            (CARD, "Pretend card", "Nobody", "made by manli."),
        ] {
            assert!(keeps(kind, name.as_bytes(), vendor.as_bytes(), description.as_bytes()), "{name} {vendor} {description}");
        }
    }

    #[test]
    fn what_looks_alike_is_not_on_the_list() {
        for (kind, name, vendor, description) in [
            (BOARD, "ASUS ROG STRIX B850-F GAMING WIFI", "ASUS", "ASUS Aura USB Mainboard Device"),
            (CARD, "ASRock Radeon RX 9070 XT Taichi", "ASRock", "Pretend ASRock card"),
            // The same maker, another description, and the description with another maker.
            (BOARD, "Pretend board", "ASRock", "ASRock Polychrome v2 Device"),
            (BOARD, "Pretend board", "Nobody", "ASRock Polychrome USB Device"),
            // The same maker, another kind.
            (CARD, "Pretend card", "Cooler Master", "Pretend card"),
            // Part of a word is not the word, and the memory doesn't count by a word.
            (CARD, "Pretend MSIX card", "Weeklong", "lgx"),
            (MEMORY, "Corsair Vengeance RGB DDR5", "Corsair", "Corsair DRAM Device"),
        ] {
            assert!(!keeps(kind, name.as_bytes(), vendor.as_bytes(), description.as_bytes()), "{name} {vendor} {description}");
        }
    }

    /// An entry without a clue would fit everything.
    #[test]
    fn every_entry_has_a_clue() {
        for saver in SAVERS {
            let clue = saver.kind.is_some() || !saver.description.is_empty() || !saver.word.is_empty();
            assert!(clue, "{}", saver.driver);
        }
    }
}
