//! For `installer/rust/Test-Installer.ps1`: opens the core's pipe the way the window does, without being the window.
//! The test puts it where the core expects the window, which only an admin can, and elsewhere, to see it refused. It is
//! never installed.
//!
//! Its input: a text to wait for on the first line, then the lines to send. It prints the first answer holding that
//! text. It ends with 0 then, with 2 when the core closed the pipe instead, and with 1 for anything else. When the time
//! runs out, it says what did arrive.
//!
//! The text isn't an argument, because Windows PowerShell loses the quotes inside one.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    probe::run()
}

#[cfg(windows)]
mod probe {
    use std::io;
    use std::process::ExitCode;
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::NamedPipeClient;
    use tokio::time::{sleep, timeout};

    pub fn run() -> ExitCode {
        match answer() {
            Ok(Some(answer)) => {
                println!("{answer}");
                ExitCode::SUCCESS
            }
            Ok(None) => ExitCode::from(2),
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        }
    }

    fn answer() -> io::Result<Option<String>> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let mut wanted = String::new();
        let mut seen = Vec::new();
        let done = runtime.block_on(async { timeout(Duration::from_secs(15), talk(&mut wanted, &mut seen)).await });
        done.unwrap_or_else(|_| {
            eprintln!("waited for {wanted:?}, and {} lines came:", seen.len());
            seen.iter().for_each(|line| eprintln!("{}", shown(line)));
            Err(io::Error::other("timed out"))
        })
    }

    /// The start of a line for the log, which everybody can read. Nothing of a line that may hold a secret.
    fn shown(line: &str) -> String {
        let lower = line.to_lowercase();
        if ["password", "secret", "token", "key"].iter().any(|word| lower.contains(word)) {
            return format!("(left out, it may hold a secret: {} bytes)", line.len());
        }
        line.chars().take(200).collect()
    }

    /// None when the core closed the pipe.
    async fn talk(wanted: &mut String, seen: &mut Vec<String>) -> io::Result<Option<String>> {
        let mut input = io::stdin().lines();
        let first = input.next().ok_or_else(|| io::Error::other("nothing to wait for"))??;
        // Windows PowerShell can put a byte order mark before what it pipes. Only ever here, at the very start.
        *wanted = first.trim_start_matches('\u{feff}').to_owned();
        let send = input.collect::<io::Result<Vec<String>>>()?;
        cs_win::let_service_see_us("ControlSpawnCore")?;
        let mut pipe = BufReader::new(open().await?);
        for line in send {
            if pipe.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                return Ok(None);
            }
        }
        let mut answers = pipe.lines();
        // An error here is the closed pipe too.
        while let Ok(Some(answer)) = answers.next_line().await {
            if answer.contains(wanted.as_str()) {
                return Ok(Some(answer));
            }
            seen.push(answer);
        }
        Ok(None)
    }

    /// The next end of the pipe may not be there for a moment, and a core that just started needs some more.
    async fn open() -> io::Result<NamedPipeClient> {
        let mut tries = 0;
        loop {
            match cs_win::open_pipe(r"\\.\pipe\controlspawn-core") {
                Ok(pipe) => return Ok(pipe),
                Err(error) if tries >= 40 => return Err(error),
                Err(_) => sleep(Duration::from_millis(250)).await,
            }
            tries += 1;
        }
    }
}
