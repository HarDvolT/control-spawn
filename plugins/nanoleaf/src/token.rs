use std::fmt;

/// The longest token we take. Our own limit: Nanoleaf's pages don't say what a token looks like.
pub const LONGEST_TOKEN: usize = 128;

/// The key that pairing with the panels gives. Whoever has it can control them, so it is never printed.
#[derive(Clone)]
pub struct Token(String);

/// Holds nothing of what was given, so it is safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadToken;

impl fmt::Display for BadToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a token is 1 to {LONGEST_TOKEN} letters and digits")
    }
}

impl std::error::Error for BadToken {}

impl Token {
    /// Takes only the letters A to Z and digits, so a token can't carry other text into a message later.
    /// Unconfirmed: real tokens may use other characters.
    pub fn new(text: &str) -> Result<Self, BadToken> {
        let plain = (1..=LONGEST_TOKEN).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric());
        if plain { Ok(Self(text.to_owned())) } else { Err(BadToken) }
    }

    /// The token itself, for the app's secret store. Never for a log.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(hidden)")
    }
}
