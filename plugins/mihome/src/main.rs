//! Started by Control Spawn, never by hand.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    cs_plugin_sdk::run(mihome::plugin::MiHome::default())
}
