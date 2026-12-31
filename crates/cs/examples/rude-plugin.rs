//! A plugin that breaks one rule, for the tests of `cs plugin test`. Which one, its id's last part says.

use std::process::ExitCode;
use std::time::Duration;

use cs_plugin_sdk::prelude::*;

struct Rude(String);

impl Plugin for Rude {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn discover(&mut self, host: &Host) -> Result<()> {
        match self.0.as_str() {
            // The manifest declares no secret and no network@1.
            "secret" => drop(host.secret("password").await),
            "capability" => drop(host.add(Device::new("box", "Router", &[CapabilityKind::Network])).await),
            "stranger" => host.online("nobody").await,
            "quiet" => host.add(Device::light("lamp", "Quiet lamp")).await?,
            "crash" => std::process::exit(3),
            _ => {}
        }
        Ok(())
    }

    /// Says yes, and never says what the lamp shows.
    async fn light(&mut self, _: &Host, _: &str, _: LightSet) -> Result<()> {
        Ok(())
    }

    async fn stop(&mut self) {
        if self.0 == "stays" {
            // It blocks the only thread, so nothing can end it from inside.
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}

fn main() -> ExitCode {
    let id = std::env::var("CONTROLSPAWN_PLUGIN_ID").unwrap_or_default();
    cs_plugin_sdk::run(Rude(id.rsplit('.').next().unwrap_or_default().to_owned()))
}
