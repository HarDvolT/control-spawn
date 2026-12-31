//! "Start service": asks Windows to start today's service. Windows asks the user first, and nothing here runs as
//! admin by itself.

use std::path::PathBuf;
use std::process::Command;

/// Single quotes only, so nothing has to be escaped on the way to PowerShell.
const ASK: &str = "Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\\sc.exe') \
                   -ArgumentList 'start','ControlSpawn' -Verb RunAs -WindowStyle Hidden";

/// Built apart from being run, so a test can read it. By its full path: no other `powershell` on the way counts.
pub fn command(system_root: &str) -> Command {
    let shell: PathBuf = [system_root, "System32", "WindowsPowerShell", "v1.0", "powershell.exe"].iter().collect();
    let mut command = Command::new(shell);
    command.args(["-NoProfile", "-NonInteractive", "-Command", ASK]);
    command
}

/// False when Windows couldn't even be asked.
pub fn service() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(root) = std::env::var("SystemRoot") else { return false };
        command(&root).creation_flags(CREATE_NO_WINDOW).spawn().is_ok()
    }
    #[cfg(not(windows))]
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_for_that_one_service_and_for_permission() {
        let command = command("C:\\Windows");
        assert!(command.get_program().to_string_lossy().ends_with("powershell.exe"));
        let script = command.get_args().last().unwrap().to_string_lossy().into_owned();
        assert!(script.contains("'start','ControlSpawn' -Verb RunAs"), "{script}");
        assert!(!script.contains('"'));
    }
}
