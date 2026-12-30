use std::fmt;

/// Everything that can go wrong. No variant ever carries the password, the token or the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouterError {
    /// The address isn't a plain host name or IPv4 address, with an optional port.
    InvalidAddress,
    EmptyPassword,
    /// No usable answer from the network. The text is a fixed reason, never an address.
    Unreachable(&'static str),
    HttpStatus(u16),
    /// The router showed another certificate than the one we remember. Nothing was sent to it.
    CertificateChanged,
    NotJson,
    UnexpectedReply,
    NoToken,
    /// The router refused the login, usually because of a wrong password. Carries its reason.
    LoginRefused(String),
    /// Another session, such as the router's web page, holds the single login.
    LoggedInElsewhere,
    /// The router dropped our session straight after a login that worked.
    SessionRejected,
    /// The router answered with an error of its own.
    Router(String),
    /// The operating system gave us no random numbers.
    NoRandomness,
}

impl fmt::Display for RouterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidAddress => write!(f, "That isn't a valid router address"),
            Self::EmptyPassword => write!(f, "The password is empty"),
            Self::Unreachable(reason) => write!(f, "Router unreachable: {reason}"),
            Self::HttpStatus(code) => write!(f, "Router unreachable: HTTP {code}"),
            Self::CertificateChanged => write!(f, "The router's certificate changed, so nothing was sent"),
            Self::NotJson => write!(f, "Router sent a non-JSON reply"),
            Self::UnexpectedReply => write!(f, "Unexpected router reply"),
            Self::NoToken => write!(f, "No token in router reply"),
            Self::LoginRefused(reason) if reason.is_empty() => write!(f, "Login refused: unknown reason"),
            Self::LoginRefused(reason) => write!(f, "Login refused: {reason}"),
            Self::LoggedInElsewhere => write!(f, "Router is logged in elsewhere"),
            Self::SessionRejected => write!(f, "Session rejected right after login"),
            Self::Router(message) => write!(f, "Router error: {message}"),
            Self::NoRandomness => write!(f, "The system gave no random numbers"),
        }
    }
}

impl std::error::Error for RouterError {}
