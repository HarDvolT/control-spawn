use std::fmt;

use zeroize::Zeroizing;

use crate::facts;

/// The secret the bridge hands out after the button was pressed. Who has it can control the lamps.
///
/// It is wiped from memory when dropped, never printed, and can't be copied, compared or written out by accident.
pub struct AppKey(Zeroizing<String>);

/// Never repeats what was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("that is not a Hue key: it has a wrong length or a sign that doesn't belong in one")]
pub struct BadKey;

impl AppKey {
    /// The key as it came out of the app's secret store.
    pub fn from_secret_store(saved: &str) -> Result<Self, BadKey> {
        // Only plain letters, digits, "-" and "_": nothing in it can end the header or start a new one.
        let fine = facts::KEY_LENGTH.contains(&saved.len()) && saved.bytes().all(facts::key_character);
        if fine { Ok(Self(Zeroizing::new(saved.to_owned()))) } else { Err(BadKey) }
    }

    /// The key itself, **only** to put it in the app's secret store. Never log it or show it.
    pub fn reveal_for_secret_store(&self) -> &str {
        &self.0
    }

    pub(crate) fn for_header(&self) -> Zeroizing<String> {
        self.0.clone()
    }
}

impl fmt::Debug for AppKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AppKey(hidden)")
    }
}
