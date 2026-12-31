//! `fan-baseline.json` and `fans-written.json`, in the form C#'s `FanBaselineStore` reads and writes.
//!
//! Neither has a version number, so anything but the exact fields is refused: a changed format must not be half understood.
//! C# is looser. It ignores extra fields and fills in missing ones.

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::boot::{BootIdentity, UnixMillis, format_time, parse_time};

/// Fan headers on the chip. Index 0 is header 1.
pub const HEADERS: usize = 7;
/// Header 7.
const PUMP: usize = 6;
/// Both files are under 200 bytes. A caller need not read more than one byte past this.
pub const MAX_BYTES: usize = 4096;
/// The mode register value for "a fixed duty".
pub(crate) const MANUAL: u8 = 0;

/// A mode is a fixed duty when its bits 6:4 are clear, whatever the other bits say (Linux `show_pwm`, as in
/// `cs-hw-sensors`). The duty register is then what the fan gets.
pub fn is_manual(mode: u8) -> bool {
    mode & 0x70 == 0
}

/// The two registers of one header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderRegs {
    pub mode: u8,
    pub duty: u8,
}

pub(crate) const FULL: HeaderRegs = HeaderRegs { mode: MANUAL, duty: 255 };

/// Why a file, or a reading of the chip, is not trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Distrust {
    #[error("the file is not there")]
    Missing,
    #[error("the file could not be read")]
    Unreadable,
    #[error("accounts other than SYSTEM and the administrators may write to the folder")]
    FolderOpen,
    #[error("who may write to the folder is not known")]
    FolderUnknown,
    #[error("the file does not belong to SYSTEM or the administrators")]
    Owner,
    #[error("who owns the file is not known")]
    OwnerUnknown,
    #[error("the file is too big")]
    TooBig,
    #[error("the file is damaged, or not in the form we write")]
    Damaged,
    #[error("the boot time in the file can't be read")]
    Time,
    #[error("the file is from another boot")]
    OtherBoot,
    #[error("the file is from the future: a later boot, or a time that hasn't come yet")]
    Future,
    #[error("there are not exactly 7 modes and 7 duties")]
    Headers,
    #[error("a mode or duty is not between 0 and 255")]
    Value,
    #[error("every value is 0, or every value is 255, as from a chip that gives no data")]
    NoData,
    #[error("a mode is 255, as from a chip that gives no data")]
    Mode,
    #[error("the pump would be set to stand still")]
    Pump,
    #[error("it holds 100% on every header: the BIOS values were lost earlier in this boot")]
    FullSpeed,
    #[error("there is no boot counter to compare, and the times don't match, so it may or may not be from this boot")]
    CantTell,
    #[error("Windows gives no boot counter, so this boot can't be told from others")]
    NoBootId,
    #[error("the chip may hold our own speeds, so it isn't read as the BIOS")]
    ChipNotBios,
}

/// The mode and duty of every header, as the BIOS left them in one boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Baseline {
    boot: BootIdentity,
    regs: [HeaderRegs; HEADERS],
}

impl Baseline {
    /// From values just read off the chip, or from a file. Refuses what a chip that can't be read gives.
    /// Not public: a caller gets one from a [`crate::Verdict`], which knows when the chip may be read.
    pub(crate) fn new(boot: BootIdentity, regs: [HeaderRegs; HEADERS]) -> Result<Self, Distrust> {
        let all = |byte| regs.iter().all(|r| r.mode == byte && r.duty == byte);
        if all(0) || all(255) {
            Err(Distrust::NoData)
        } else if regs.iter().any(|r| r.mode == 255) {
            Err(Distrust::Mode)
        } else if is_manual(regs[PUMP].mode) && regs[PUMP].duty == 0 {
            // C# takes this, but handing it back would stop the pump.
            Err(Distrust::Pump)
        } else {
            Ok(Self { boot, regs })
        }
    }

    /// Every header manual at 100%: saved when the real values were lost after we had written.
    pub(crate) fn full_speed(boot: BootIdentity) -> Self {
        Self { boot, regs: [FULL; HEADERS] }
    }

    pub fn is_full_speed(&self) -> bool {
        self.regs == [FULL; HEADERS]
    }

    pub fn boot(&self) -> BootIdentity {
        self.boot
    }

    pub fn regs(&self) -> [HeaderRegs; HEADERS] {
        self.regs
    }

    /// The bytes of `fan-baseline.json`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let list = |pick: fn(&HeaderRegs) -> u8| self.regs.iter().map(|r| pick(r).to_string()).collect::<Vec<_>>().join(",");
        let (modes, duties) = (list(|r| r.mode), list(|r| r.duty));
        format!(r#"{{{},"Modes":[{modes}],"Duties":[{duties}]}}"#, boot_fields(self.boot)).into_bytes()
    }
}

/// The bytes of `fans-written.json`.
pub(crate) fn mark_bytes(boot: BootIdentity) -> Vec<u8> {
    format!("{{{}}}", boot_fields(boot)).into_bytes()
}

fn boot_fields(boot: BootIdentity) -> String {
    let id = boot.id.map_or_else(|| "null".into(), |id| id.to_string());
    format!(r#""BootId":{id},"BootStartedAt":"{}""#, format_time(boot.started_at))
}

// `deserialize_with` makes a missing "BootId" an error. Written as null it is fine, as C# does that.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct StoredMark {
    #[serde(deserialize_with = "Option::deserialize")]
    boot_id: Option<i64>,
    boot_started_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct StoredBaseline {
    #[serde(deserialize_with = "Option::deserialize")]
    boot_id: Option<i64>,
    boot_started_at: String,
    modes: Vec<i64>,
    duties: Vec<i64>,
}

fn object<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Distrust> {
    if bytes.len() > MAX_BYTES {
        return Err(Distrust::TooBig);
    }
    // serde would also take a list of the values in order. C# wouldn't.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(Distrust::Damaged);
    }
    serde_json::from_slice(bytes).map_err(|_| Distrust::Damaged)
}

fn identity(id: Option<i64>, started_at: &str) -> Result<BootIdentity, Distrust> {
    let started_at: UnixMillis = parse_time(started_at).ok_or(Distrust::Time)?;
    Ok(BootIdentity { id, started_at })
}

pub(crate) fn read_mark(bytes: &[u8]) -> Result<BootIdentity, Distrust> {
    let stored: StoredMark = object(bytes)?;
    identity(stored.boot_id, &stored.boot_started_at)
}

/// The boot and the two lists as the file has them. [`values`] checks the lists, after the caller has checked the boot.
pub(crate) fn read_baseline(bytes: &[u8]) -> Result<(BootIdentity, Vec<i64>, Vec<i64>), Distrust> {
    let stored: StoredBaseline = object(bytes)?;
    Ok((identity(stored.boot_id, &stored.boot_started_at)?, stored.modes, stored.duties))
}

pub(crate) fn values(boot: BootIdentity, modes: &[i64], duties: &[i64]) -> Result<Baseline, Distrust> {
    if modes.len() != HEADERS || duties.len() != HEADERS {
        return Err(Distrust::Headers);
    }
    let mut regs = [FULL; HEADERS];
    for ((reg, mode), duty) in regs.iter_mut().zip(modes).zip(duties) {
        reg.mode = u8::try_from(*mode).map_err(|_| Distrust::Value)?;
        reg.duty = u8::try_from(*duty).map_err(|_| Distrust::Value)?;
    }
    Baseline::new(boot, regs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The example in docs/rust/fans.md, which is what C# writes.
    const EXAMPLE: &str =
        r#"{"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00","Modes":[0,4,0,0,0,4,0],"Duties":[0,120,0,0,0,110,255]}"#;
    const MARK: &str = r#"{"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00"}"#;

    fn boot() -> BootIdentity {
        BootIdentity { id: Some(412), started_at: UnixMillis(1_798_618_140_000) }
    }

    fn parse(text: &str) -> Result<Baseline, Distrust> {
        let (boot, modes, duties) = read_baseline(text.as_bytes())?;
        values(boot, &modes, &duties)
    }

    #[test]
    fn reads_and_writes_the_shared_format_exactly() {
        let baseline = parse(EXAMPLE).unwrap();
        assert_eq!(baseline.boot(), boot());
        assert_eq!(baseline.regs()[1], HeaderRegs { mode: 4, duty: 120 });
        assert_eq!(baseline.to_bytes(), EXAMPLE.as_bytes());
        assert_eq!(read_mark(MARK.as_bytes()), Ok(boot()));
        assert_eq!(mark_bytes(boot()), MARK.as_bytes());
    }

    #[test]
    fn a_boot_without_an_id_is_written_as_null() {
        let none = BootIdentity { id: None, ..boot() };
        let bytes = mark_bytes(none);
        assert!(bytes.starts_with(br#"{"BootId":null,"#));
        assert_eq!(read_mark(&bytes), Ok(none));
    }

    #[test]
    fn reads_what_system_text_json_may_write() {
        // Seven digits of a second, another offset, an escaped plus, and other spacing or order.
        let text = r#" {"BootStartedAt":"2026-12-30T09:09:00.0000001\u002B01:00", "BootId":412} "#;
        assert_eq!(read_mark(text.as_bytes()), Ok(boot()));
    }

    #[test]
    fn only_the_exact_fields_are_taken() {
        for text in [
            "",
            "null",
            "{}",
            "[]",
            r#"[412,"2026-12-30T08:09:00+00:00"]"#,
            "{ not json",
            &MARK[..MARK.len() - 1],
            &format!("{MARK}x"),
            &format!("\u{feff}{MARK}"),
            r#"{"BootStartedAt":"2026-12-30T08:09:00+00:00"}"#,
            r#"{"BootId":412}"#,
            r#"{"bootId":412,"bootStartedAt":"2026-12-30T08:09:00+00:00"}"#,
            r#"{"BootId":412,"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00"}"#,
            r#"{"Version":2,"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00"}"#,
            r#"{"BootId":"412","BootStartedAt":"2026-12-30T08:09:00+00:00"}"#,
            r#"{"BootId":412.0,"BootStartedAt":"2026-12-30T08:09:00+00:00"}"#,
            r#"{"BootId":412,"BootStartedAt":null}"#,
            EXAMPLE,
        ] {
            assert_eq!(read_mark(text.as_bytes()), Err(Distrust::Damaged), "{text}");
        }
        assert_eq!(parse(MARK), Err(Distrust::Damaged));
        assert_eq!(parse(&EXAMPLE.replace("[0,4,0,0,0,4,0]", "null")), Err(Distrust::Damaged));
        assert_eq!(parse(&EXAMPLE.replace("255]", "255.0]")), Err(Distrust::Damaged));
        assert_eq!(parse(&EXAMPLE.replace("2026-12-30T08:09:00+00:00", "yesterday")), Err(Distrust::Time));
    }

    #[test]
    fn a_big_file_is_refused() {
        let padded = format!("{MARK}{}", " ".repeat(MAX_BYTES - MARK.len()));
        assert!(read_mark(padded.as_bytes()).is_ok());
        assert_eq!(read_mark(format!("{padded} ").as_bytes()), Err(Distrust::TooBig));
    }

    #[test]
    fn bad_lists_are_refused() {
        for (from, to, why) in [
            ("[0,4,0,0,0,4,0]", "[0,4,0,0,0,4]", Distrust::Headers),
            ("[0,4,0,0,0,4,0]", "[0,4,0,0,0,4,0,0]", Distrust::Headers),
            ("[0,120,0,0,0,110,255]", "[]", Distrust::Headers),
            ("255]", "256]", Distrust::Value),
            ("[0,120", "[-1,120", Distrust::Value),
            ("[0,4,", "[0,255,", Distrust::Mode),
            ("110,255]", "110,0]", Distrust::Pump),
        ] {
            assert_eq!(parse(&EXAMPLE.replace(from, to)), Err(why), "{to}");
        }
    }

    #[test]
    fn a_pump_that_stands_still_in_any_manual_mode_is_refused() {
        for mode in [0x04, 0x0F, 0x80] {
            let mut regs = parse(EXAMPLE).unwrap().regs();
            regs[PUMP] = HeaderRegs { mode, duty: 0 };
            assert_eq!(Baseline::new(boot(), regs), Err(Distrust::Pump), "{mode}");
        }
    }

    #[test]
    fn a_chip_that_gives_no_data_is_refused() {
        for byte in [0, 255] {
            let regs = [HeaderRegs { mode: byte, duty: byte }; HEADERS];
            assert_eq!(Baseline::new(boot(), regs), Err(Distrust::NoData));
        }
    }

    #[test]
    fn full_speed_is_what_csharp_saves_and_passes_the_checks() {
        let full = Baseline::full_speed(boot());
        assert!(full.is_full_speed());
        assert_eq!(Baseline::new(boot(), full.regs()), Ok(full));
        let text = String::from_utf8(full.to_bytes()).unwrap();
        assert!(text.ends_with(r#""Modes":[0,0,0,0,0,0,0],"Duties":[255,255,255,255,255,255,255]}"#));
        assert!(!parse(EXAMPLE).unwrap().is_full_speed());
    }
}
