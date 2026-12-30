//! JSON-RPC 2.0, as used on the plugin pipes and the guardian pipe. No batches, and ids are whole numbers.

use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::{Map, Value};
use thiserror::Error;

pub mod code {
    pub const PARSE: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
}

/// `message` is written for the user, such as "The lamp didn't answer."
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{message} ({code})")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request { id: u64, method: String, params: Value },
    Notification { method: String, params: Value },
    Reply { id: u64, result: Result<Value, RpcError> },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BadMessage {
    #[error("that isn't JSON")]
    NotJson,
    /// The id is here when we could read it, so the sender can be told which request was wrong.
    #[error("that isn't a JSON-RPC 2.0 message: {why}")]
    Invalid { id: Option<u64>, why: &'static str },
}

impl BadMessage {
    pub fn to_error(&self) -> RpcError {
        RpcError::new(if *self == BadMessage::NotJson { code::PARSE } else { code::INVALID_REQUEST }, self.to_string())
    }
}

impl Message {
    pub fn parse(line: &str) -> Result<Self, BadMessage> {
        let value: Value = serde_json::from_str(line).map_err(|_| BadMessage::NotJson)?;
        let Value::Object(mut m) = value else { return Err(BadMessage::Invalid { id: None, why: "it must be one object" }) };
        let id = m.remove("id");
        let number = id.as_ref().and_then(Value::as_u64);
        let bad = |why| Err(BadMessage::Invalid { id: number, why });
        if m.remove("jsonrpc") != Some(Value::from("2.0")) {
            return bad("jsonrpc must be \"2.0\"");
        }
        if id.is_some() && number.is_none() {
            return bad("the id must be a whole number");
        }
        let (method, result, error) = (m.remove("method"), m.remove("result"), m.remove("error"));
        match (method, result, error) {
            (Some(Value::String(method)), None, None) => {
                let params = m.remove("params").unwrap_or_else(|| Value::Object(Map::new()));
                if !params.is_object() {
                    return bad("params must be an object");
                }
                Ok(match number {
                    Some(id) => Message::Request { id, method, params },
                    None => Message::Notification { method, params },
                })
            }
            (None, result, error) => {
                let Some(id) = number else { return bad("a reply needs an id") };
                match (result, error) {
                    (Some(value), None) => Ok(Message::Reply { id, result: Ok(value) }),
                    (None, Some(e)) => match (e.get("code").and_then(Value::as_i64), e.get("message").and_then(Value::as_str)) {
                        (Some(code), Some(message)) => Ok(Message::Reply { id, result: Err(RpcError::new(code, message)) }),
                        _ => bad("an error needs a code and a message"),
                    },
                    _ => bad("a reply has either a result or an error"),
                }
            }
            _ => bad("the method must be text, without a result or an error"),
        }
    }
}

impl Serialize for Message {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("jsonrpc", "2.0")?;
        match self {
            Message::Request { id, method, params } => {
                m.serialize_entry("id", id)?;
                m.serialize_entry("method", method)?;
                m.serialize_entry("params", params)?;
            }
            Message::Notification { method, params } => {
                m.serialize_entry("method", method)?;
                m.serialize_entry("params", params)?;
            }
            Message::Reply { id, result } => {
                m.serialize_entry("id", id)?;
                match result {
                    Ok(value) => m.serialize_entry("result", value)?,
                    Err(e) => m.serialize_entry("error", &serde_json::json!({ "code": e.code, "message": e.message }))?,
                }
            }
        }
        m.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_and_writes_the_examples_in_the_design() {
        for line in [
            r#"{"jsonrpc":"2.0","id":7,"method":"device.command","params":{"device":"0x1a2b3c"}}"#,
            r#"{"jsonrpc":"2.0","method":"state.update","params":{"device":"0x1a2b3c"}}"#,
            r#"{"jsonrpc":"2.0","id":7,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":7,"result":null}"#,
            r#"{"jsonrpc":"2.0","id":10,"error":{"code":-32010,"message":"This board isn't verified, so the BIOS keeps the fans."}}"#,
        ] {
            let message = Message::parse(line).unwrap();
            assert_eq!(serde_json::to_string(&message).unwrap(), line);
        }
        let ping = Message::parse(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#).unwrap();
        assert_eq!(ping, Message::Request { id: 1, method: "ping".into(), params: json!({}) });
    }

    #[test]
    fn refuses_what_it_cannot_answer_and_says_which_request_it_was() {
        assert_eq!(Message::parse("{"), Err(BadMessage::NotJson));
        assert_eq!(BadMessage::NotJson.to_error().code, code::PARSE);
        for (line, id) in [
            ("[]", None),
            ("7", None),
            (r#"{"id":3,"method":"ping"}"#, Some(3)),
            (r#"{"jsonrpc":"1.0","id":3,"method":"ping"}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":3,"method":5}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":3,"method":"ping","params":[1]}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":3,"method":"ping","result":1}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":3,"result":1,"error":{"code":1,"message":"x"}}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":3,"error":{"code":1}}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":3}"#, Some(3)),
            (r#"{"jsonrpc":"2.0","id":"3","method":"ping"}"#, None),
            (r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#, None),
            (r#"{"jsonrpc":"2.0","id":-1,"method":"ping"}"#, None),
            (r#"{"jsonrpc":"2.0","result":1}"#, None),
        ] {
            match Message::parse(line) {
                Err(e @ BadMessage::Invalid { id: got, .. }) => {
                    assert_eq!((got, e.to_error().code), (id, code::INVALID_REQUEST), "{line}")
                }
                other => panic!("{line} gave {other:?}"),
            }
        }
    }

    #[test]
    fn a_deeply_nested_message_is_an_error_and_not_a_crash() {
        let line = format!(r#"{{"jsonrpc":"2.0","method":"log","params":{}1{}}}"#, "[".repeat(20_000), "]".repeat(20_000));
        assert_eq!(Message::parse(&line), Err(BadMessage::NotJson));
    }
}
