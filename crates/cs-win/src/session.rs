//! What the user's rules need to know about this PC: the running programs, whether it is locked, and the time. All of
//! it only reads.

use std::io;

use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSFreeMemory, WTSGetActiveConsoleSessionId,
    WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::PWSTR;

use crate::Running;
use crate::owned::{Step, own, raw};

/// Every running program: its path, or only its file name when Windows doesn't let us open it, as with those of other
/// accounts.
pub fn programs() -> io::Result<Vec<String>> {
    // SAFETY: no pointers of ours.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.step("CreateToolhelp32Snapshot")?;
    // SAFETY: just made, and nobody else has it.
    let snapshot = unsafe { own(snapshot) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    // SAFETY: the snapshot is open, and `entry` says its own size.
    unsafe { Process32FirstW(raw(&snapshot), &raw mut entry) }.step("Process32First")?;
    let mut programs = Vec::new();
    loop {
        let path = Running::open(entry.th32ProcessID).and_then(|running| running.path()).ok();
        let name = || {
            let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            String::from_utf16_lossy(&entry.szExeFile[..end])
        };
        programs.push(path.map_or_else(name, |path| path.to_string_lossy().into_owned()));
        // SAFETY: as above. It fails after the last one.
        if unsafe { Process32NextW(raw(&snapshot), &raw mut entry) }.is_err() {
            return Ok(programs);
        }
    }
}

/// Whether the user's session is locked. A service has no session of its own to speak of, so it asks about the one at
/// the screen.
pub fn locked() -> io::Result<bool> {
    let mut session = 0;
    // SAFETY: `session` is ours to write to.
    unsafe { ProcessIdToSessionId(std::process::id(), &raw mut session) }.step("ProcessIdToSessionId")?;
    if session == 0 {
        // SAFETY: no pointers.
        session = unsafe { WTSGetActiveConsoleSessionId() };
    }
    let mut buffer = PWSTR::null();
    let mut bytes = 0;
    // SAFETY: both are ours to write to. No server handle means this PC.
    unsafe { WTSQuerySessionInformationW(None, session, WTSSessionInfoEx, &raw mut buffer, &raw mut bytes) }
        .step("WTSQuerySessionInformation")?;
    let whole = !buffer.is_null() && bytes as usize >= size_of::<WTSINFOEXW>();
    let flags = whole.then(|| {
        // SAFETY: Windows filled at least a whole WTSINFOEXW. Level 1 is the only one there is, and it is checked
        // before the union is read.
        unsafe {
            let info = buffer.0.cast::<WTSINFOEXW>().read_unaligned();
            // Not `then_some`: that would read the union before the level is looked at.
            if info.Level == 1 { Some(info.Data.WTSInfoExLevel1.SessionFlags) } else { None }
        }
    });
    if !buffer.is_null() {
        // SAFETY: the call gave us this memory, and nothing else frees it.
        unsafe { WTSFreeMemory(buffer.0.cast()) };
    }
    match flags.flatten() {
        Some(flags) if flags == WTS_SESSIONSTATE_LOCK as i32 => Ok(true),
        Some(flags) if flags == WTS_SESSIONSTATE_UNLOCK as i32 => Ok(false),
        _ => Err(io::Error::other("Windows doesn't say whether the session is locked")),
    }
}

/// The user's own date and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    /// Days since 1970, so it goes up by one each day.
    pub day: u32,
    pub hour: u8,
    pub minute: u8,
}

pub fn local_time() -> LocalTime {
    // SAFETY: no pointers of ours.
    let now = unsafe { GetLocalTime() };
    let day = days_since_1970(now.wYear.into(), now.wMonth.into(), now.wDay.into());
    LocalTime { day, hour: now.wHour as u8, minute: now.wMinute as u8 }
}

/// For dates from 1970 on. Counts years from March, so that the leap day is the last of one.
fn days_since_1970(year: u32, month: u32, day: u32) -> u32 {
    let year = if month <= 2 { year - 1 } else { year };
    let month = (month + 9) % 12;
    let of_year = (153 * month + 2) / 5 + day - 1;
    (year * 365 + year / 4 - year / 100 + year / 400 + of_year).saturating_sub(719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_days_over_leap_years() {
        for (date, days) in [((1970, 1, 1), 0), ((1970, 3, 1), 59), ((2000, 3, 1), 11017), ((2024, 2, 29), 19782)] {
            assert_eq!(days_since_1970(date.0, date.1, date.2), days, "{date:?}");
        }
        assert_eq!(days_since_1970(2027, 1, 1), days_since_1970(2026, 12, 31) + 1);
    }

    #[test]
    fn lists_this_test_among_the_programs() {
        let this = std::env::current_exe().unwrap().to_string_lossy().to_lowercase();
        assert!(programs().unwrap().iter().any(|program| program.to_lowercase() == this));
        assert!(local_time().day > 20_000 && local_time().hour < 24);
    }
}
