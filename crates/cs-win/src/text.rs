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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_two_may_open_the_pipe() {
        assert_eq!(pipe_security("S-1-5-21-1", "S-1-15-2-7"), "D:P(A;;FA;;;S-1-5-21-1)(A;;0x12019f;;;S-1-15-2-7)S:(ML;;NW;;;LW)");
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
