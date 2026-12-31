//! What the Plugins page says.

use std::collections::BTreeMap;

use cs_ipc::core::{Answers, Device, Field, Filled, Health, Plugin, PluginState};
use cs_model::PluginId;

use crate::health::CoreLink;
use crate::state::State;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: PluginId,
    pub name: String,
    pub words: String,
    /// Whether the switch is on: somebody wants it to run, also while it is starting again.
    pub on: bool,
    pub trouble: bool,
    /// What it asks the user to type in. Often nothing.
    pub setup: Vec<Field>,
    /// It can't work before something is typed in.
    pub waits: bool,
    /// It was turned off for failing, and "Retry" turns it on again.
    pub retry: bool,
}

pub fn rows(state: &State) -> Vec<Row> {
    let Some(core) = &state.core else { return Vec::new() };
    let devices = |id: &PluginId| core.devices.iter().filter(|d| d.id.plugin() == id).collect::<Vec<_>>();
    core.plugins.iter().map(|plugin| row(plugin, &devices(&plugin.id))).collect()
}

fn row(plugin: &Plugin, devices: &[&Device]) -> Row {
    let empty: Vec<&str> = plugin.setup.iter().filter(|f| f.is_missing()).map(|f| f.label.as_str()).collect();
    let waits = !empty.is_empty() || devices.iter().any(|d| d.health == Health::NeedsSetup);
    let why = |words: &str| match &plugin.why {
        Some(why) => format!("{words} {why}"),
        None => words.to_owned(),
    };
    let words = match (plugin.state, devices.len()) {
        (PluginState::Running, _) if !empty.is_empty() => {
            format!("Press Set up and type in: {}.", empty.join(", ").to_lowercase())
        }
        // The one thing everybody trips over, so it is said right here.
        (PluginState::Running, 0) if plugin.id.as_str() == "com.controlspawn.yeelight" => {
            why("Running. Nothing found yet. A lamp only answers when LAN Control is on in the Yeelight app.")
        }
        (PluginState::Running, 0) if plugin.id.as_str() == "com.controlspawn.logitech" => {
            why("Running. Nothing found yet. It knows the PRO X Superlight 2, and a sleeping mouse shows up when you move it.")
        }
        (PluginState::Running, 0) if plugin.id.as_str() == "com.controlspawn.mihome" => {
            why("Running. A device shows up after you paste its key.")
        }
        // The reason says whether it is OpenRGB that is missing, or its lights.
        (PluginState::Running, 0) if plugin.id.as_str() == "com.controlspawn.openrgb" && plugin.why.is_some() => why("Running."),
        (PluginState::Running, 0) => why("Running. Nothing found yet."),
        (PluginState::Running, n)
            if plugin.id.as_str() == "com.controlspawn.openrgb" && devices.iter().all(|d| d.reason.is_none()) =>
        {
            let found = if n == 1 { "One device".to_owned() } else { format!("{n} devices") };
            format!("Running. {found} with lights.")
        }
        // What went wrong with something that was just typed in.
        (PluginState::Running, 1) if !plugin.setup.is_empty() && plugin.why.is_some() => why("Running. One device."),
        (PluginState::Running, 1) => match &devices[0].reason {
            Some(reason) => format!("Running. {reason}"),
            None => "Running. One device.".into(),
        },
        (PluginState::Running, n) => match plugin.setup.is_empty() {
            true => format!("Running. {n} devices."),
            false => why(&format!("Running. {n} devices.")),
        },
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
        setup: plugin.setup.clone(),
        waits,
        retry: plugin.state == PluginState::GaveUp,
    }
}

/// The line under the title of the page.
pub fn intro(state: &State) -> &'static str {
    match (&state.core, state.core_link) {
        (Some(_), _) => "Each one brings a kind of device. They run in a box of their own, away from your files.",
        (None, CoreLink::Fine) => "Looking for the part that runs plugins.",
        // The banner says what is wrong. This says only what isn't known.
        (None, CoreLink::Gone | CoreLink::Waits | CoreLink::Disabled) => "Your plugins show here once it runs again.",
        (None, CoreLink::Differs) => "Your plugins show here once both are the same version.",
    }
}

/// The line at the bottom of the page. Without the core, Lighting has no such switch.
pub fn lighting_hint(state: &State) -> &'static str {
    match state.core {
        Some(_) => "Lighting has a switch that lets this app set the colours of the PC's lights.",
        None => "",
    }
}

/// What to know before filling in the form. The core locks what is typed in for the account it runs as: the user's own,
/// or the service's where that is installed.
pub fn note(plugin: &PluginId) -> &'static str {
    match plugin.as_str() {
        "com.controlspawn.zlt" => {
            "The router lets in one program at a time. So first turn the router off in the settings of today's app, or \
             the two throw each other out. The password stays on this PC, locked for the account that runs the plugins: \
             yours, or the preview service's own."
        }
        "com.controlspawn.mihome" => {
            "Paste one key and press Save. The plugin finds out by itself which device it opens. Then do the next one. \
             The keys stay on this PC, locked for the account that runs the plugins: yours, or the preview service's own."
        }
        _ => "Passwords stay on this PC, locked for the account that runs the plugins: yours, or the preview service's own.",
    }
}

/// Only what is new. A secret that was left empty stays the one it was.
pub fn answers(setup: &[Field], typed: &[String]) -> Answers {
    let new = setup.iter().zip(typed).filter(|(field, typed)| match &field.filled {
        Filled::Text(old) => old != *typed,
        Filled::Secret(_) => !typed.is_empty(),
    });
    Answers(new.map(|(field, typed)| (field.name.clone(), typed.clone())).collect::<BTreeMap<_, _>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    #[test]
    fn without_the_core_the_page_says_only_what_is_not_known() {
        for (name, words) in [
            ("no-core", "Your plugins show here once it runs again."),
            ("core-waits", "Your plugins show here once it runs again."),
            ("setup-cut-off", "Your plugins show here once it runs again."),
            ("versions", "Your plugins show here once both are the same version."),
        ] {
            let state = demo::in_state(name, "Gaming").unwrap();
            assert_eq!((intro(&state), lighting_hint(&state)), (words, ""));
        }
        assert!(!lighting_hint(&demo::state("Gaming")).is_empty());
    }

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

    #[test]
    fn a_plugin_says_what_it_waits_for() {
        let mut state = demo::state("Gaming");
        let router = |state: &State| rows(state).into_iter().find(|row| row.id.as_str() == "com.controlspawn.zlt").unwrap();
        assert!(!router(&state).waits);
        let core = state.core.as_mut().unwrap();
        let device = core.devices.iter_mut().find(|d| d.id.plugin().as_str() == "com.controlspawn.zlt").unwrap();
        (device.health, device.reason) = (Health::NeedsSetup, Some("The router refused the password.".into()));
        let row = router(&state);
        assert_eq!((row.words.as_str(), row.waits), ("Running. The router refused the password.", true));
        for plugin in &mut state.core.as_mut().unwrap().plugins {
            for field in &mut plugin.setup {
                field.filled = if field.name == "password" { Filled::Secret(false) } else { Filled::Text(String::new()) };
            }
        }
        assert_eq!(router(&state).words, "Press Set up and type in: address, password.");
    }

    #[test]
    fn only_what_is_new_is_sent() {
        let field = |name: &str, filled| Field { name: name.into(), label: name.into(), hint: None, filled, optional: false };
        let form = [field("address", Filled::Text("192.0.2.1".into())), field("password", Filled::Secret(true))];
        let new = |address: &str, password: &str| answers(&form, &[address.to_owned(), password.to_owned()]).0;
        assert!(new("192.0.2.1", "").is_empty());
        assert_eq!(new("", "").into_iter().collect::<Vec<_>>(), [("address".to_owned(), String::new())]);
        assert_eq!(new("192.0.2.1", "x").into_keys().collect::<Vec<_>>(), ["password"]);
    }

    #[test]
    fn a_start_with_nothing_has_no_plugin_to_name() {
        for state in crate::nothing::states() {
            assert_eq!(rows(&state), []);
        }
    }
}
