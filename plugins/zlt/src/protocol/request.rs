//! The only four messages this plugin can send.
//!
//! Other commands on this router can restart it or change its settings. [`Request`] has no way to
//! express them, so they can't be sent by mistake.

use std::fmt;

use serde::Serialize;
use sha2::{Digest, Sha256};

// Fixed names of the router's commands, the same on every ZLT X17M. They are not secrets.
const CMD_GET_TOKEN: &str = "3830c61a-620d-47da-ae47-33d8401401c4";
const CMD_LOGIN: &str = "d2aa9843-494b-4947-9621-a46ec652ecd9";
const CMD_SIGNAL: &str = "89af35c9-b448-4fc7-a477-828a3e9467f8";
const CMD_DEVICES: &str = "5332f5ee-5be9-4843-b85f-1b251aa5f4ff";

#[derive(Clone, PartialEq, Eq)]
pub enum Request {
    /// Ask for the one-time token that goes into the login.
    GetToken,
    Login {
        username: String,
        password_hash: String,
        token: String,
    },
    /// Read the signal.
    Signal {
        session: String,
    },
    /// Read the list of connected devices.
    Devices {
        session: String,
    },
}

/// The fields in the order the C# version sends them.
#[derive(Serialize)]
struct Body<'a> {
    cmd: &'static str,
    method: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    passwd: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<&'a str>,
    #[serde(rename = "sessionId")]
    session: &'a str,
    #[serde(rename = "isSingleLogin", skip_serializing_if = "Option::is_none")]
    single_login: Option<&'static str>,
}

impl Request {
    pub fn login(username: &str, password: &str, token: &str) -> Self {
        Self::Login {
            username: username.to_owned(),
            password_hash: hash_password(token, password),
            token: token.to_owned(),
        }
    }

    /// The JSON body. All four messages go out as an HTTP POST; `method` is the router's own field.
    pub fn to_json(&self) -> Vec<u8> {
        let read = |cmd, session| Body {
            cmd,
            method: "GET",
            username: None,
            passwd: None,
            token: None,
            session,
            single_login: None,
        };
        let body = match self {
            Self::GetToken => read(CMD_GET_TOKEN, ""),
            Self::Signal { session } => read(CMD_SIGNAL, session),
            Self::Devices { session } => read(CMD_DEVICES, session),
            Self::Login { username, password_hash, token } => Body {
                method: "POST",
                username: Some(username),
                passwd: Some(password_hash),
                token: Some(token),
                single_login: Some("1"),
                ..read(CMD_LOGIN, "")
            },
        };
        serde_json::to_vec(&body).expect("a struct of plain strings always becomes JSON")
    }
}

/// Only the name, so a log line can't leak a session, a token or a password hash.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GetToken => "GetToken",
            Self::Login { .. } => "Login",
            Self::Signal { .. } => "Signal",
            Self::Devices { .. } => "Devices",
        })
    }
}

/// SHA-256 of the token followed by the password, in lowercase hex.
fn hash_password(token: &str, password: &str) -> String {
    hex(&Sha256::new().chain_update(token).chain_update(password).finalize())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_hash_is_sha256_of_token_then_password() {
        // The published SHA-256 test value for "abc".
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hash_password("a", "bc"), abc);
        assert_eq!(hash_password("ab", "c"), abc);
    }

    #[test]
    fn bodies_match_the_csharp_version() {
        let json = |request: Request| String::from_utf8(request.to_json()).unwrap();
        assert_eq!(
            json(Request::GetToken),
            r#"{"cmd":"3830c61a-620d-47da-ae47-33d8401401c4","method":"GET","sessionId":""}"#
        );
        assert_eq!(
            json(Request::Signal { session: "s".into() }),
            r#"{"cmd":"89af35c9-b448-4fc7-a477-828a3e9467f8","method":"GET","sessionId":"s"}"#
        );
        assert_eq!(
            json(Request::Devices { session: "s".into() }),
            r#"{"cmd":"5332f5ee-5be9-4843-b85f-1b251aa5f4ff","method":"GET","sessionId":"s"}"#
        );
        assert_eq!(
            json(Request::Login { username: "admin".into(), password_hash: "h".into(), token: "t".into() }),
            r#"{"cmd":"d2aa9843-494b-4947-9621-a46ec652ecd9","method":"POST","username":"admin","passwd":"h","token":"t","sessionId":"","isSingleLogin":"1"}"#
        );
    }

    #[test]
    fn debug_text_hides_secrets() {
        let text = format!(
            "{:?} {:?}",
            Request::login("admin", "made-up-password", "made-up-token"),
            Request::Signal { session: "made-up-session".into() }
        );
        assert_eq!(text, "Login Signal");
    }
}
