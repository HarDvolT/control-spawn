//! What the window has Windows start. "Start service" asks for today's service: Windows asks the user first, and
//! nothing here runs as admin by itself. And the file manager, to show a folder.

use std::path::{Path, PathBuf};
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

/// The file manager showing a folder. By its full path too.
pub fn explorer(system_root: &str, folder: &Path) -> Command {
    let mut command = Command::new([system_root, "explorer.exe"].iter().collect::<PathBuf>());
    command.arg(folder);
    command
}

/// False when Windows couldn't even be asked.
pub fn folder(folder: &Path) -> bool {
    #[cfg(windows)]
    {
        let Ok(root) = std::env::var("SystemRoot") else { return false };
        explorer(&root, folder).spawn().is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = folder;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_manager_gets_the_folder_and_nothing_else() {
        let command = explorer("C:\\Windows", Path::new("C:\\Some Folder\\Control Spawn"));
        assert!(command.get_program().to_string_lossy().ends_with("explorer.exe"));
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["C:\\Some Folder\\Control Spawn"]);
    }

    #[test]
    fn asks_for_that_one_service_and_for_permission() {
        let command = command("C:\\Windows");
        assert!(command.get_program().to_string_lossy().ends_with("powershell.exe"));
        let script = command.get_args().last().unwrap().to_string_lossy().into_owned();
        assert!(script.contains("'start','ControlSpawn' -Verb RunAs"), "{script}");
        assert!(!script.contains('"'));
    }
}
