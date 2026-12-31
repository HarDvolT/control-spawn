//! A plugin with one pretend lamp. Put your own device where the comments say so.

use cs_plugin_sdk::prelude::*;

#[derive(Default)]
struct Demo {
    /// What the pretend lamp shows. Nothing is known until somebody changes it.
    lamp: LightState,
}

impl Plugin for Demo {
    // The same as in plugin.json.
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn discover(&mut self, host: &Host) -> Result<()> {
        // Look for your devices here, and add each one.
        host.add(Device::light("demo", "Demo lamp")).await?;
        host.online("demo").await;
        Ok(())
    }

    async fn light(&mut self, host: &Host, device: &str, set: LightSet) -> Result<()> {
        if device != "demo" {
            return Err(Error::Offline);
        }
        // Tell your real lamp here. Remember and report the change only when it says yes.
        self.lamp = changed(&self.lamp, set.get());
        host.shows(device, &self.lamp).await;
        Ok(())
    }
}

/// The lamp after a change. What the change doesn't mention stays as it was, and a colour ends a
/// white tone, as a white tone ends a colour.
fn changed(before: &LightState, change: &LightState) -> LightState {
    let mut after = before.clone();
    after.on = change.on.or(after.on);
    after.brightness = change.brightness.or(after.brightness);
    if change.color.is_some() || change.kelvin.is_some() {
        after.color = change.color;
        after.kelvin = change.kelvin;
    }
    after
}

fn main() -> std::process::ExitCode {
    cs_plugin_sdk::run(Demo::default())
}

#[cfg(test)]
mod tests;
