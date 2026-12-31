//! `cs`: the tool for plugin authors.
//!
//! It ends with 0 when all is well, 1 when a plugin failed its test, and 2 when it couldn't do what was asked.

mod new;
mod test;

use std::ffi::OsString;
use std::process::ExitCode;

/// The made plugin's own tests, run with ours.
#[cfg(test)]
#[path = "../template/main.rs"]
#[allow(dead_code)]
mod made;

const HELP: &str = "\
cs: the tool for Control Spawn plugin authors

  cs plugin new <id> [--in <folder>] [--sdk <folder>]
      Makes the folder <id> with a small working plugin in it. The id looks like com.example.lamp.
      --in    where to make it. Without it: here.
      --sdk   a local copy of crates/cs-plugin-sdk. Without it, Cargo fetches the kit with git.

  cs plugin test <folder> [--change] [--official]
      Checks plugin.json, starts the plugin and talks to it the way the app does.
      The plugin runs as a normal program with your rights, so only test code you trust.
      --change    switch one lamp it reports on, at 40%. That may be a real lamp.
      --official  check plugin.json as one that ships with the app.
";

/// Wrong use, or something that stopped us before we began.
const UNABLE: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let words: Vec<&str> = args.iter().map(|a| a.to_str().unwrap_or_default()).collect();
    match words[..] {
        ["plugin", "new", ..] => new::command(&args[2..]),
        ["plugin", "test", ..] => test::command(&args[2..]),
        [] | ["help" | "--help" | "-h", ..] => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        _ => wrong_use(),
    }
}

fn wrong_use() -> ExitCode {
    eprint!("{HELP}");
    ExitCode::from(UNABLE)
}
