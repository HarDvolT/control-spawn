//! For `installer/rust/Test-Installer.ps1`: opens the core's pipe the way the window does, without being the window.
//! The test puts it where the core expects the window, which only an admin can, and elsewhere, to see it refused. It is
//! never installed.
//!
//! Its input: a text to wait for on the first line, then the lines to send. It prints the first answer holding that
//! text. It ends with 0 then, with 2 when the core closed the pipe instead, and with 1 for anything else.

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
        runtime.block_on(async { timeout(Duration::from_secs(15), talk()).await })?
    }

    /// None when the core closed the pipe.
    async fn talk() -> io::Result<Option<String>> {
        let mut input = io::stdin().lines();
        let wanted = input.next().ok_or_else(|| io::Error::other("nothing to wait for"))??;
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
            if answer.contains(&wanted) {
                return Ok(Some(answer));
            }
        }
        Ok(None)
    }

    /// The next end of the pipe may not be there for a moment.
    async fn open() -> io::Result<NamedPipeClient> {
        let mut tries = 0;
        loop {
            match cs_win::open_pipe(r"\\.\pipe\controlspawn-core") {
                Ok(pipe) => return Ok(pipe),
                Err(error) if tries >= 20 => return Err(error),
                Err(_) => sleep(Duration::from_millis(250)).await,
            }
            tries += 1;
        }
    }
}
