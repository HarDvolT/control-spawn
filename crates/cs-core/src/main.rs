//! `controlspawn-core`: runs the plugins beside it, for the window. A normal program that the user starts, or the window
//! does, or the service `ControlSpawnCore` that installer/rust sets up.
//!
//! `--while-watched` ends it when the program that started it does. `--plugins <folder>` and `--data <folder>` choose
//! other folders than the usual ones. `--service` is for Windows' service manager, and needs `--data`. As a service, it
//! talks only to the window beside it, `ControlSpawn-Preview.exe`, with its hash in `window-hashes.txt`.

use std::process::ExitCode;

#[cfg(windows)]
mod windows;

fn main() -> ExitCode {
    #[cfg(windows)]
    let done = windows::run();
    #[cfg(not(windows))]
    let done: std::io::Result<()> = Err(std::io::Error::other("plugins only run in their box, and only Windows has that box"));
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
