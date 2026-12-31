//! The texts Windows wants from us, each in its own odd format.

use std::fmt::Write;

/// Everything a pipe client may ask for: `FILE_GENERIC_READ | FILE_GENERIC_WRITE`. Tokio's client asks for all of it.
const READ_AND_WRITE: &str = "0x12019f";

/// Who may open a plugin's pipe: the account we run as, and that one plugin. Both are SIDs in text form.
///
/// Windows checks a boxed program twice, once as its user and once as its box, so it needs both entries. A box also
/// has a low integrity level, which may not write to something of a normal level. The last part marks the pipe low.
/// That lets nobody else in: the first part has no entry for them.
pub fn pipe_security(account: &str, plugin: &str) -> String {
    format!("D:P(A;;FA;;;{account})(A;;{READ_AND_WRITE};;;{plugin})S:(ML;;NW;;;LW)")
}

/// What a client of the core's pipe gets when it is a service: [`READ_AND_WRITE`] without the bit 4,
/// `FILE_CREATE_PIPE_INSTANCE`. Adding an end to a pipe takes that bit, and with an end of its own a program could pose
/// as the core.
pub const CLIENT_ACCESS: u32 = 0x0012_019b;

/// Who may open the core's pipe when it is a service: its own account and SYSTEM in full, and to read and write, admins
/// and whoever is signed in at this PC (`IU`). No plugin: a box needs an entry of its own. The account is also named as
/// the owner, which the window looks at.
pub fn window_security(account: &str) -> String {
    format!("O:{account}D:P(A;;FA;;;{account})(A;;FA;;;SY)(A;;{CLIENT_ACCESS:#x};;;BA)(A;;{CLIENT_ACCESS:#x};;;IU)")
}

/// Who may open the guardian's pipe: SYSTEM, which makes it, and the core's service, which can't add an end of its own.
/// SYSTEM is also named as the owner, which the core looks at.
pub fn guardian_security(core: &str) -> String {
    format!("O:SYD:P(A;;FA;;;SY)(A;;{CLIENT_ACCESS:#x};;;{core})")
}

pub fn pipe_name(random: [u8; 16]) -> String {
    let mut name = String::from(r"\\.\pipe\controlspawn-plugin-");
    for byte in random {
        // Writing to a String can't fail.
        let _ = write!(name, "{byte:02x}");
    }
    name
}

/// `NAME=value` lines, each ending in a zero, with one more zero after the last. Windows wants them sorted by name.
pub fn environment(mut variables: Vec<(&str, Vec<u16>)>) -> Vec<u16> {
    variables.sort_by_key(|(name, _)| name.to_ascii_uppercase());
    let mut block = Vec::new();
    for (name, value) in variables {
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        // A zero inside a value would end it early and start a variable of its own.
        block.extend(value.into_iter().take_while(|unit| *unit != 0));
        block.push(0);
    }
    block.push(0);
    block
}

/// Texts one after the other, each ending in a zero, and an empty one at the end.
pub fn list(units: &[u16]) -> Vec<String> {
    units.split(|unit| *unit == 0).take_while(|text| !text.is_empty()).map(String::from_utf16_lossy).collect()
}

/// Whether this is Windows' name for a part of this USB device, such as `\\\\?\\hid#vid_046d&pid_c54d&mi_02&col01#9&1a2b&0&0000#{...}`.
pub fn is_usb_device(path: &str, vendor: u16, product: u16) -> bool {
    path.to_ascii_lowercase().contains(&format!("#vid_{vendor:04x}&pid_{product:04x}&"))
        || path.to_ascii_lowercase().contains(&format!("#vid_{vendor:04x}&pid_{product:04x}#"))
}

/// The name without what tells the parts of one channel apart: `&col01` in the second field, and the last number of the
/// third.
pub fn channel(path: &str) -> String {
    let path = path.to_ascii_lowercase();
    let mut fields = path.split('#');
    let (Some(start), Some(device), Some(place)) = (fields.next(), fields.next(), fields.next()) else { return path };
    let device: Vec<&str> = device.split('&').filter(|part| !part.starts_with("col")).collect();
    let place = place.rsplit_once('&').map_or(place, |(place, _)| place);
    format!("{start}#{}#{place}", device.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_one_channel_have_one_name() {
        let path = |interface: u8, part: u8, place: &str| {
            format!(
                r"\\?\HID#VID_046D&PID_C54D&MI_0{interface}&Col0{part}#9&1A2B3C4&0&000{place}#{{4d1e55b2-f16f-11cf-88cb-001111000030}}"
            )
        };
        let ours = path(2, 1, "0");
        assert!(is_usb_device(&ours, 0x046D, 0xC54D) && !is_usb_device(&ours, 0x046D, 0xC54));
        assert!(is_usb_device(r"\\?\hid#vid_046d&pid_c54d#7&1&0&0000#{}", 0x046D, 0xC54D));
        assert_eq!(channel(&ours), r"\\?\hid#vid_046d&pid_c54d&mi_02#9&1a2b3c4&0");
        assert_eq!(channel(&ours), channel(&path(2, 2, "1")));
        assert_ne!(channel(&ours), channel(&path(1, 1, "0")));
        assert_eq!(channel("odd"), "odd");
        let units: Vec<u16> = "one\0two\0\0rest".encode_utf16().collect();
        assert_eq!((list(&units), list(&[0])), (vec!["one".to_owned(), "two".to_owned()], vec![]));
    }

    #[test]
    fn only_two_may_open_the_pipe() {
        assert_eq!(pipe_security("S-1-5-21-1", "S-1-15-2-7"), "D:P(A;;FA;;;S-1-5-21-1)(A;;0x12019f;;;S-1-15-2-7)S:(ML;;NW;;;LW)");
        assert_eq!(guardian_security("S-1-5-80-7"), "O:SYD:P(A;;FA;;;SY)(A;;0x12019b;;;S-1-5-80-7)");
    }

    #[test]
    fn the_window_pipe_lets_in_nobody_from_outside_and_no_plugin() {
        let list = window_security("S-1-5-80-1");
        assert_eq!(list, "O:S-1-5-80-1D:P(A;;FA;;;S-1-5-80-1)(A;;FA;;;SY)(A;;0x12019b;;;BA)(A;;0x12019b;;;IU)");
        assert_eq!(CLIENT_ACCESS & 4, 0, "no adding an end");
    }

    #[test]
    fn the_name_has_128_random_bits() {
        let mut random = [0; 16];
        (random[0], random[15]) = (0xAB, 1);
        assert_eq!(pipe_name(random), r"\\.\pipe\controlspawn-plugin-ab000000000000000000000000000001");
    }

    #[test]
    fn the_environment_is_sorted_and_ends_twice() {
        let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let block = environment(vec![("SystemRoot", wide(r"C:\Windows")), ("CONTROLSPAWN_PIPE", wide("a\0B=c"))]);
        assert_eq!(String::from_utf16(&block).unwrap(), "CONTROLSPAWN_PIPE=a\0SystemRoot=C:\\Windows\0\0");
    }
}
