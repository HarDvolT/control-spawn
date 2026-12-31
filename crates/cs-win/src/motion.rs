//! Windows' own wish for less motion: "Animation effects" under Accessibility. It is only read, never set.

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::BOOL;

/// Whether Windows asks programs to hold still. None when it doesn't answer.
pub fn less_motion() -> Option<bool> {
    let mut animates = BOOL::default();
    let value = (&raw mut animates).cast();
    // No flags: nothing is written to the user's profile, and nobody is told of a change.
    let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    // SAFETY: a "get" action, which writes one BOOL to `value`. That is ours and outlives the call.
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(value), flags) }.ok()?;
    Some(!animates.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_answers() {
        // Either answer is fine: it is the machine's own choice.
        assert!(less_motion().is_some());
    }
}
