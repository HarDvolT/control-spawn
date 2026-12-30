//! What Windows hands out has to be given back, each with its own function. These do it on every path.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::PSID;
use windows::core::PWSTR;

/// Says which step failed. The text ends up in the log and in CI, and often it is all we have.
pub trait Step<T> {
    fn step(self, what: &str) -> io::Result<T>;
}

impl<T, E: Into<io::Error>> Step<T> for Result<T, E> {
    fn step(self, what: &str) -> io::Result<T> {
        self.map_err(|error| {
            let error = error.into();
            io::Error::new(error.kind(), format!("{what}: {error}"))
        })
    }
}

/// Memory that has to go back with `LocalFree`.
pub struct Local(pub *mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: every `Local` holds memory that a call told us to give to LocalFree, and nothing else frees it. Null is
        // allowed.
        unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// Takes over a handle.
///
/// # Safety
/// It has to be a real, open handle for `CloseHandle`, and nobody else may close it.
pub unsafe fn own(handle: HANDLE) -> OwnedHandle {
    // SAFETY: the caller promises it.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

/// The handle for one call. It is only good while the owner lives.
pub fn raw(handle: &impl AsRawHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// A SID as text, such as `S-1-5-18`.
///
/// # Safety
/// It has to point at a whole SID.
pub unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: the caller promises a whole SID, and `text` is ours to write to.
    unsafe { ConvertSidToStringSidW(sid, &raw mut text) }.step("ConvertSidToStringSid")?;
    let _free = Local(text.0.cast());
    // SAFETY: the call worked, so `text` is a string that ends in a zero, and `_free` keeps it until we return.
    unsafe { text.to_string() }.map_err(io::Error::other)
}
