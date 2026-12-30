//! Locks a text with Windows' own key for the account we run as (DPAPI). A copy of the file is useless on another PC
//! and to another account. Any program of the same account can still open it, so it is no wall against those.

use std::io;

use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

use crate::owned::{Local, Step};

/// `purpose` has to be the same again to open it. So one plugin's password can't be passed off as another's.
pub fn seal(text: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
    let (text, purpose) = (blob(text)?, blob(purpose)?);
    let mut sealed = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the first two point at slices that live through the call and are only read. `sealed` is ours to write to.
    unsafe {
        CryptProtectData(
            &raw const text,
            PCWSTR::null(),
            Some(&raw const purpose),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut sealed,
        )
    }
    .step("CryptProtectData")?;
    // SAFETY: the call worked, so it filled `sealed`, and nobody else has it.
    Ok(unsafe { take(sealed) })
}

/// An error when the file was changed, comes from another account, or was made for something else.
pub fn open(sealed: &[u8], purpose: &[u8]) -> io::Result<Vec<u8>> {
    let (sealed, purpose) = (blob(sealed)?, blob(purpose)?);
    let mut text = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the first two point at slices that live through the call and are only read. `text` is ours to write to.
    unsafe {
        CryptUnprotectData(
            &raw const sealed,
            None,
            Some(&raw const purpose),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &raw mut text,
        )
    }
    .step("CryptUnprotectData")?;
    // SAFETY: the call worked, so it filled `text`, and nobody else has it.
    Ok(unsafe { take(text) })
}

/// Windows only reads through it. It must not outlive the slice.
fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let length = u32::try_from(bytes.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    Ok(CRYPT_INTEGER_BLOB { cbData: length, pbData: bytes.as_ptr().cast_mut() })
}

/// Copies what a call handed out, wipes that and gives it back to Windows.
///
/// # Safety
/// One of the two calls above filled it, and this is the only use of it.
unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let _free = Local(blob.pbData.cast());
    if blob.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: the caller promises that this is a whole block of that length and that nobody else uses it.
    let bytes = unsafe { std::slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize) };
    let copy = bytes.to_vec();
    for byte in bytes {
        // SAFETY: a byte of the block above. Volatile, or the compiler leaves it out: nobody reads it again.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    copy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_for_the_same_purpose_and_unchanged() {
        let sealed = seal(b"pretend password", b"com.example.router/password").unwrap();
        assert!(!sealed.windows(7).any(|part| part == b"pretend"));
        assert_eq!(open(&sealed, b"com.example.router/password").unwrap(), b"pretend password");
        assert!(open(&sealed, b"com.example.other/password").is_err());
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(open(&changed, b"com.example.router/password").is_err());
        assert!(open(b"nonsense", b"").is_err());
        assert_eq!(open(&seal(b"", b"").unwrap(), b"").unwrap(), b"");
    }
}
