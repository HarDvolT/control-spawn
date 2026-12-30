//! The C# service is still the one that ships, so its source is the truth. This fails when the two lists drift apart.

use std::collections::BTreeSet;

use cs_ipc::app::{Command, PIPE_NAME, PROTOCOL_VERSION};

const CSHARP: &str = include_str!("../../../src/ControlSpawn.Core/Ipc/PipeContract.cs");

/// The value of `public const <kind> <name> = <value>;`, one per line in that file.
fn constants(kind: &str) -> Vec<(&str, &str)> {
    let start = format!("public const {kind} ");
    CSHARP
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix(&start)?.split_once(" = "))
        .filter_map(|(name, rest)| Some((name, rest.split_once(';')?.0.trim_matches('"'))))
        .collect()
}

#[test]
fn the_pipe_and_its_version_match() {
    assert!(constants("string").contains(&("PipeName", PIPE_NAME)));
    assert!(constants("int").contains(&("ProtocolVersion", PROTOCOL_VERSION.to_string().as_str())));
}

#[test]
fn both_sides_know_the_same_commands() {
    let csharp: BTreeSet<_> =
        constants("string").into_iter().filter(|(name, _)| *name != "PipeName").map(|(_, text)| text).collect();
    let rust: BTreeSet<_> = Command::ALL.iter().map(|c| c.as_str()).collect();
    assert!(csharp.len() > 40, "the C# file changed its layout, so this test no longer reads it");
    assert_eq!(csharp, rust);
    assert_eq!(rust.len(), Command::ALL.len(), "a command is listed twice");
}
