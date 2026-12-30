//! Reading a raw reply, and the router's ways of saying "no".

use serde_json::Value;

use super::value::{Reply, is_false, printable, scalar_text, text};
use crate::error::RouterError;

/// Parses a reply. The router sometimes puts junk before the first `{`, which its own web page
/// skips too.
pub fn parse(bytes: &[u8]) -> Result<Reply, RouterError> {
    let text = String::from_utf8_lossy(bytes);
    let json = text.find('{').map_or(&*text, |start| &text[start..]);
    match serde_json::from_str(json) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(RouterError::UnexpectedReply),
        Err(_) => Err(RouterError::NotJson),
    }
}

/// The one-time login token.
pub fn token(reply: &Reply) -> Result<String, RouterError> {
    filled(reply, "token").ok_or(RouterError::NoToken)
}

/// Checks a login reply. `Ok(None)` means the login worked but no session id came back.
pub fn login(reply: &Reply) -> Result<Option<String>, RouterError> {
    if says_already_logged_in(reply) {
        return Err(RouterError::LoggedInElsewhere);
    }
    let failed = |key| reply.get(key).and_then(Value::as_str) == Some("fail");
    if is_false(reply, "success") || failed("login_fail") || failed("login_fail2") {
        return Err(RouterError::LoginRefused(message(reply)));
    }
    Ok(filled(reply, "sessionId"))
}

/// Our session is no longer valid, or somebody else holds the login.
pub fn session_lost(reply: &Reply) -> bool {
    matches!(text(reply, "message").as_str(), "NO_AUTH" | "LOGIN_TIMEOUT") || says_already_logged_in(reply)
}

pub fn message(reply: &Reply) -> String {
    printable(&text(reply, "message"))
}

fn filled(reply: &Reply, key: &str) -> Option<String> {
    reply.get(key).map(scalar_text).filter(|value| !value.is_empty())
}

/// The reply says "alreadyLogin" or "already_login" anywhere, as a name or as a value.
fn says_already_logged_in(reply: &Reply) -> bool {
    fn marked(text: &str) -> bool {
        let text = text.to_lowercase();
        text.contains("alreadylogin") || text.contains("already_login")
    }
    fn search(value: &Value) -> bool {
        match value {
            Value::String(text) => marked(text),
            Value::Array(items) => items.iter().any(search),
            Value::Object(map) => says_already_logged_in(map),
            _ => false,
        }
    }
    reply.iter().any(|(key, value)| marked(key) || search(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply(value: Value) -> Reply {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn leading_junk_is_skipped() {
        let parsed = parse("\u{feff}xx{\"success\": true}".as_bytes()).unwrap();
        assert_eq!(parsed["success"], json!(true));
    }

    #[test]
    fn bad_replies_are_errors() {
        assert_eq!(parse(b"<html>busy</html>"), Err(RouterError::NotJson));
        assert_eq!(parse(b""), Err(RouterError::NotJson));
        assert_eq!(parse(b"{\"cut\": "), Err(RouterError::NotJson));
        assert_eq!(parse(b"[1, 2]"), Err(RouterError::UnexpectedReply));
        assert_eq!(parse(b"\xff\xfe{\"a\": \"\xff\"}").unwrap().len(), 1);
    }

    #[test]
    fn already_logged_in_is_found_anywhere() {
        for value in [
            json!({"message": "alreadyLogin"}),
            json!({"ALREADY_LOGIN": 1}),
            json!({"data": [{"why": "user alreadylogin"}]}),
        ] {
            assert_eq!(login(&reply(value)), Err(RouterError::LoggedInElsewhere));
        }
    }

    #[test]
    fn login_replies() {
        assert_eq!(login(&reply(json!({"success": true, "sessionId": "abc"}))), Ok(Some("abc".into())));
        assert_eq!(login(&reply(json!({"success": true}))), Ok(None));
        for key in ["login_fail", "login_fail2"] {
            assert_eq!(login(&reply(json!({key: "fail"}))), Err(RouterError::LoginRefused(String::new())));
        }
    }

    #[test]
    fn token_must_have_a_value() {
        assert_eq!(token(&reply(json!({"token": "t"}))), Ok("t".into()));
        assert_eq!(token(&reply(json!({"token": ""}))), Err(RouterError::NoToken));
        assert_eq!(token(&reply(json!({}))), Err(RouterError::NoToken));
    }
}
