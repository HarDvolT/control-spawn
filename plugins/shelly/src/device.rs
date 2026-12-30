use serde_json::Value;

use crate::text::clean;
use crate::{ReplyError, Request, Status};

const LONGEST_ID: usize = 64;
const LONGEST_TEXT: usize = 32;

/// Asks who is at this address. The docs: it works without a password.
///
/// The app compares [`Device::id`] with the one it saved. An address can move to another plug.
pub fn read_device_info() -> Request<Device> {
    Request::new("Shelly.GetDeviceInfo", None, None, Device::from_json)
}

/// One Shelly, as it described itself. Commands come from here, so that their answers are checked against its id.
/// A `None` means unknown. The hardware address is never kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    id: String,
    generation: u8,
    model: Option<String>,
    version: Option<String>,
    password_on: Option<bool>,
}

impl Device {
    fn from_json(info: &Value) -> Result<Self, ReplyError> {
        let id = info.get("id").and_then(Value::as_str).filter(|id| usable_id(id)).ok_or(ReplyError::NotShelly)?;
        let generation = info.get("gen").and_then(Value::as_u64).ok_or(ReplyError::NotShelly)?;
        if generation < 2 {
            return Err(ReplyError::TooOld);
        }
        let text = |key| info.get(key).and_then(Value::as_str).and_then(|t| clean(t, LONGEST_TEXT));
        Ok(Self {
            id: id.to_owned(),
            generation: u8::try_from(generation).map_err(|_| ReplyError::NotShelly)?,
            model: text("model"),
            version: text("ver"),
            password_on: info.get("auth_en").and_then(Value::as_bool),
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn generation(&self) -> u8 {
        self.generation
    }

    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// With a password on, only [`read_device_info`] works.
    pub fn password_on(&self) -> Option<bool> {
        self.password_on
    }

    /// The outputs and what they do now.
    pub fn read_status(&self) -> Request<Status> {
        Request::new("Shelly.GetStatus", None, Some(&self.id), Status::from_json)
    }
}

/// An id is compared and shown, so it is taken whole or not at all.
fn usable_id(id: &str) -> bool {
    (1..=LONGEST_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
