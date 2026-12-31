//! A program that runs now.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::OwnedHandle;
use std::path::PathBuf;

use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::PWSTR;

use crate::owned::{Step, own, raw};

/// Held open. Until it is dropped, Windows gives its number to no newer process.
pub struct Running(OwnedHandle);

impl Running {
    /// Fails for a process of another account, such as a service, unless we are an admin.
    pub fn open(id: u32) -> io::Result<Self> {
        // SAFETY: no pointers of ours.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) }.step("OpenProcess")?;
        // SAFETY: just opened, and nobody else has it.
        Ok(Self(unsafe { own(handle) }))
    }

    /// The file it was started from.
    pub fn path(&self) -> io::Result<PathBuf> {
        // The longest path Windows has.
        let mut text = vec![0_u16; 32 * 1024];
        let mut length = text.len() as u32;
        let name = PWSTR(text.as_mut_ptr());
        // SAFETY: the handle is open, and `length` says how much room `name` has.
        unsafe { QueryFullProcessImageNameW(raw(&self.0), PROCESS_NAME_WIN32, name, &raw mut length) }
            .step("QueryFullProcessImageName")?;
        text.truncate(length as usize);
        Ok(OsString::from_wide(&text).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_where_this_test_is() {
        let path = Running::open(std::process::id()).unwrap().path().unwrap();
        let expected = std::env::current_exe().unwrap();
        assert!(path.as_os_str().eq_ignore_ascii_case(expected.as_os_str()), "{}", path.display());
        // 0 is Windows' idle process, which nobody can open.
        assert!(Running::open(0).is_err());
    }
}
