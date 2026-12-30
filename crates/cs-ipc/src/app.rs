//! Today's app pipe, `\\.\pipe\controlspawn`, exactly as the C# service speaks it. The new app talks to that service
//! first, so nothing here may change on its own: `tests/csharp_contract.rs` compares it with `PipeContract.cs`.
//!
//! The big `state` message is left as plain JSON for now. Its types come with the new app, in stage 3.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

pub const PIPE_NAME: &str = "controlspawn";
pub const PROTOCOL_VERSION: u32 = 1;

macro_rules! commands {
    ($($name:ident = $text:literal),+ $(,)?) => {
        /// Everything a client may ask today's service.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Command { $($name),+ }
        impl Command {
            pub const ALL: &[Command] = &[$(Command::$name),+];
            pub fn as_str(self) -> &'static str {
                match self { $(Command::$name => $text),+ }
            }
        }
    };
}

commands! {
    FindDevices = "findDevices", DismissDevice = "dismissDevice", SetupDevice = "setupDevice", RenameDevice = "renameDevice",
    ImportTokens = "importTokens", AddToken = "addToken", SetDiscoveryOptions = "setDiscoveryOptions",
    ApplianceProperties = "applianceProperties", PrepareApplianceStart = "prepareApplianceStart",
    ConfirmApplianceStart = "confirmApplianceStart", ApplianceAction = "applianceAction",
    Hello = "hello", Subscribe = "subscribe", GetState = "getState",
    SetFanMode = "setFanMode", SetFanTuning = "setFanTuning", MeasureFan = "measureFan", SetSceneFans = "setSceneFans",
    SetFanProfile = "setFanProfile", SetFanCurve = "setFanCurve", SetSensorBinding = "setSensorBinding",
    SetLighting = "setLighting", SetPartLook = "setPartLook", SetDeviceSync = "setDeviceSync", SetLamp = "setLamp",
    ApplyScene = "applyScene", SetAutomations = "setAutomations", SetSessionLocked = "setSessionLocked", SaveScene = "saveScene",
    SetEffectParams = "setEffectParams", SetLightingMap = "setLightingMap", SetEventEffects = "setEventEffects",
    NotifyLighting = "notifyLighting", SaveLightingScene = "saveLightingScene", StartSpeedTest = "startSpeedTest",
    SetLedColors = "setLedColors", ClearLedColors = "clearLedColors", IdentifyZone = "identifyZone",
    SetAllLighting = "setAllLighting", ResizeZone = "resizeZone", DiscoverLamps = "discoverLamps", RemoveLamp = "removeLamp",
    SetLampToken = "setLampToken", SetRouterPassword = "setRouterPassword", SetServiceOptions = "setServiceOptions",
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: i32,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

impl Request {
    pub fn new(id: i32, command: Command, args: Option<Value>) -> Self {
        Self { id, command: command.as_str().to_owned(), args }
    }

    /// The first message on every connection. The service closes it if nothing arrives within 5 seconds.
    pub fn hello(id: i32, client: Client) -> Self {
        Self::new(id, Command::Hello, Some(json!({ "version": PROTOCOL_VERSION, "client": client })))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    App,
    Widget,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: i32,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// What the service sends: an answer, or the state it pushes about once a second.
#[derive(Debug, Clone, PartialEq)]
pub enum FromService {
    Response(Response),
    State(Value),
}

#[derive(Debug, Error)]
pub enum BadServiceMessage {
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("the service sent a message of an unknown type")]
    UnknownType,
}

impl FromService {
    pub fn parse(line: &str) -> Result<Self, BadServiceMessage> {
        let value: Value = serde_json::from_str(line)?;
        match value.get("type").and_then(Value::as_str) {
            Some("response") => Ok(Self::Response(serde_json::from_value(value)?)),
            Some("state") => Ok(Self::State(value)),
            _ => Err(BadServiceMessage::UnknownType),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_is_what_the_service_expects() {
        assert_eq!(
            serde_json::to_value(Request::hello(1, Client::App)).unwrap(),
            json!({ "id": 1, "command": "hello", "args": { "version": 1, "client": "app" } })
        );
        assert_eq!(serde_json::to_string(&Request::new(2, Command::GetState, None)).unwrap(), r#"{"id":2,"command":"getState"}"#);
    }

    #[test]
    fn tells_answers_from_state_pushes() {
        let answer = FromService::parse(r#"{"id":4,"ok":false,"error":"Send hello first.","type":"response"}"#).unwrap();
        let expected = Response { id: 4, ok: false, error: Some("Send hello first.".into()), data: None };
        assert_eq!(answer, FromService::Response(expected));
        assert!(matches!(FromService::parse(r#"{"type":"state","fans":[]}"#), Ok(FromService::State(_))));
        assert!(matches!(FromService::parse(r#"{"type":"news"}"#), Err(BadServiceMessage::UnknownType)));
        assert!(FromService::parse("nonsense").is_err());
    }
}
