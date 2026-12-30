//! `controlspawn-core`: runs the plugins beside it, for the window. For now a normal program that the user starts, or
//! the window does. It becomes the service `ControlSpawnCore` with the stage 1 installer.
//!
//! `--while-watched` ends it when the program that started it does. `--plugins <folder>` and `--data <folder>` choose other folders than the usual ones.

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
