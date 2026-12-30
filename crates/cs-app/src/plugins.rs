//! What the Plugins page says.

use cs_ipc::core::{Plugin, PluginState};
use cs_model::PluginId;

use crate::state::State;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: PluginId,
    pub name: String,
    pub words: String,
    /// Whether the switch is on: somebody wants it to run, also while it is starting again.
    pub on: bool,
    pub trouble: bool,
}

pub fn rows(state: &State) -> Vec<Row> {
    let Some(core) = &state.core else { return Vec::new() };
    let devices = |id: &PluginId| core.devices.iter().filter(|d| d.id.plugin() == id).count();
    core.plugins.iter().map(|plugin| row(plugin, devices(&plugin.id))).collect()
}

fn row(plugin: &Plugin, devices: usize) -> Row {
    let why = |words: &str| match &plugin.why {
        Some(why) => format!("{words} {why}"),
        None => words.to_owned(),
    };
    let words = match (plugin.state, devices) {
        // The one thing everybody trips over, so it is said right here.
        (PluginState::Running, 0) if plugin.id.as_str() == "com.controlspawn.yeelight" => {
            why("Running. Nothing found yet. A lamp only answers when LAN Control is on in the Yeelight app.")
        }
        (PluginState::Running, 0) if plugin.id.as_str() == "com.controlspawn.logitech" => {
            why("Running. Nothing found yet. It knows the PRO X Superlight 2, and a sleeping mouse shows up when you move it.")
        }
        (PluginState::Running, 0) => why("Running. Nothing found yet."),
        (PluginState::Running, 1) => "Running. One device.".into(),
        (PluginState::Running, n) => format!("Running. {n} devices."),
        (PluginState::Starting, _) => why("Starting."),
        (PluginState::Restarting, _) => why("Starting again."),
        (PluginState::Off, _) => "Turned off.".into(),
        (PluginState::GaveUp, _) => why("It failed too often, so it was turned off."),
    };
    Row {
        id: plugin.id.clone(),
        name: plugin.name.clone(),
        words,
        on: !matches!(plugin.state, PluginState::Off | PluginState::GaveUp),
        trouble: matches!(plugin.state, PluginState::Restarting | PluginState::GaveUp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn every_state_has_words() {
        let mut state = demo::state("Gaming");
        assert!(rows(&state).iter().any(|row| row.words.contains("LAN Control")));
        let core = state.core.as_mut().unwrap();
        core.plugins[0].why = Some("Last time, it stopped answering.".into());
        for (now, words, on, trouble) in [
            (PluginState::Restarting, "Starting again. Last time, it stopped answering.", true, true),
            (PluginState::GaveUp, "It failed too often, so it was turned off. Last time, it stopped answering.", false, true),
            (PluginState::Off, "Turned off.", false, false),
        ] {
            state.core.as_mut().unwrap().plugins[0].state = now;
            let row = &rows(&state)[0];
            assert_eq!((row.words.as_str(), row.on, row.trouble), (words, on, trouble));
        }
        assert_eq!(rows(&State::default()), []);
    }
}
