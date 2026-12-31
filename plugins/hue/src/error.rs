/// What went wrong with an answer. Never holds anything the bridge wrote, except the number of an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the bridge's answer is too big")]
    TooBig,
    #[error("the bridge's answer makes no sense")]
    Unreadable,
    #[error("the bridge doesn't accept the key (any more): pair again")]
    KeyRefused,
    /// Nothing is sent for a while. `kept`: a refused change is still waiting and goes out again by itself.
    #[error("the bridge is too busy")]
    Busy { kept: bool },
    #[error("the bridge doesn't know this lamp or this address")]
    NotFound,
    /// Pairing: another error than "press the button first".
    #[error("the bridge refused to pair (error {0})")]
    PairingRefused(u64),
    #[error("the bridge answered with HTTP status {0}")]
    Status(u16),
    /// The answer came too late, twice, or for another message.
    #[error("nobody is waiting for this answer")]
    NotAsked,
}
