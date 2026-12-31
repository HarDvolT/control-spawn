//! Write a plugin for Control Spawn.
//!
//! Say what your devices can do and answer when the user changes one. The pipe, the pings, the limits and the shutdown
//! are done for you.
//!
//! ```no_run
//! use cs_plugin_sdk::prelude::*;
//!
//! struct Demo;
//!
//! impl Plugin for Demo {
//!     const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];
//!
//!     async fn discover(&mut self, host: &Host) -> Result<()> {
//!         host.add(Device::light("demo", "Demo lamp")).await?;
//!         host.online("demo").await;
//!         Ok(())
//!     }
//!
//!     async fn light(&mut self, host: &Host, device: &str, set: LightSet) -> Result<()> {
//!         // Tell the real lamp here. Then say what it shows.
//!         host.shows(device, set.get()).await;
//!         Ok(())
//!     }
//! }
//!
//! fn main() -> std::process::ExitCode {
//!     cs_plugin_sdk::run(Demo)
//! }
//! ```

mod host;
mod serve;

use std::future::Future;

use cs_ipc::rpc::{self, RpcError};
use cs_model::{CapabilityKind, LightSet, Rgb};
use cs_plugin_protocol::code;
use serde_json::{Map, Value};
use thiserror::Error;

pub use host::{Device, Host};
pub use serve::{Broken, run, serve};

pub mod prelude {
    pub use crate::{Device, Error, Host, Plugin, Result, Settings};
    pub use cs_model::{
        Appliance, Battery, Brightness, CapabilityKind, Kelvin, LightSet, LightState, Network, PartKind, Phase, Pointer, Rgb,
        Switch, Zone, Zones,
    };
    pub use cs_plugin_protocol::messages::{HealthState, HidDevice, LogLevel};
}

/// This plugin's settings, as the user left them.
pub type Settings = Map<String, Value>;
pub type Result<T> = std::result::Result<T, Error>;

/// The text is shown to the user, so write it for them: "The lamp didn't answer."
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    #[error("The device didn't answer.")]
    Offline,
    /// Such as a missing key.
    #[error("{0}")]
    NeedsSetup(String),
    #[error("This device can't do that.")]
    Unsupported,
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn other(text: impl Into<String>) -> Self {
        Self::Other(text.into())
    }

    fn into_rpc(self) -> RpcError {
        let code = match self {
            Error::Offline => code::OFFLINE,
            Error::NeedsSetup(_) => code::NEEDS_SETUP,
            Error::Unsupported => code::NOT_ALLOWED,
            Error::Other(_) => rpc::code::INTERNAL,
        };
        RpcError::new(code, self.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Other(error.to_string())
    }
}

/// What your plugin does. The calls come one at a time, so a slow one holds up the next. For a device that needs a
/// lasting connection, start a task in `discover` and only hand it the work in `light`.
pub trait Plugin: Send + 'static {
    /// The same as in `plugin.json`.
    const CAPABILITIES: &'static [CapabilityKind];

    /// Once, before anything else.
    fn start(&mut self, _host: &Host, _settings: &Settings) -> impl Future<Output = Result<()>> + Send {
        async { Ok(()) }
    }

    /// After the start, and when the user presses Find devices. You have 30 seconds.
    fn discover(&mut self, host: &Host) -> impl Future<Output = Result<()>> + Send;

    /// Change a lamp. You have 5 seconds. Fields that are missing stay as they are.
    fn light(&mut self, _host: &Host, _device: &str, _set: LightSet) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Unsupported) }
    }

    /// Show these colours: one for each light, zone after zone, as you told the app with [`Host::zones`]. This comes up to
    /// 60 times a second for each device, and the next one waits until you are done.
    fn colors(&mut self, _host: &Host, _device: &str, _colors: &[Rgb]) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Unsupported) }
    }

    /// A person pressed "Turn off" for a `switch@1` plug. Turn it off once, and say what it shows with
    /// [`Host::switch`]. Don't try again later: an error is shown to them, and that is the end of it. You have 5
    /// seconds. Nothing in the app can turn a plug on, and your plugin mustn't either.
    fn switch_off(&mut self, _host: &Host, _device: &str) -> impl Future<Output = Result<()>> + Send {
        async { Err(Error::Unsupported) }
    }

    /// The user pressed Save in your form. Read your secrets again: one of them may be new. If nothing is, they want you
    /// to try again.
    fn settings_changed(&mut self, _host: &Host, _settings: &Settings) -> impl Future<Output = ()> + Send {
        async {}
    }

    /// The last call. You have a few seconds, then the process is ended.
    fn stop(&mut self) -> impl Future<Output = ()> + Send {
        async {}
    }
}
