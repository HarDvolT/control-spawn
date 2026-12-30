//! Starts a plugin as a normal program, with no sandbox and no limits on memory or processor.
//!
//! For tests, and for authors who try their own plugin. The core never uses it: a plugin that came from somebody else
//! has to run in its box.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io;
use std::path::PathBuf;
use std::process::Stdio;

use cs_model::PluginId;
use tokio::process::{Child, Command};

use crate::runner::Launcher;

pub struct Unboxed {
    pub program: PathBuf,
    pub id: PluginId,
}

impl Launcher for Unboxed {
    type Pipe = pipe::Stream;
    type Process = (Child, pipe::Name);

    async fn launch(&mut self) -> io::Result<(Self::Pipe, Self::Process)> {
        // Not secret, only different each time.
        let name = pipe::Name::new(RandomState::new().hash_one(std::process::id()));
        let waiting = pipe::Waiting::new(&name)?;
        let mut child = Command::new(&self.program)
            .env("CONTROLSPAWN_PIPE", name.as_str())
            .env("CONTROLSPAWN_PLUGIN_ID", self.id.as_str())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        tokio::select! {
            pipe = waiting.connected() => Ok((pipe?, (child, name))),
            ended = child.wait() => Err(io::Error::other(format!("it ended before it said anything ({})", ended?))),
        }
    }
}

#[cfg(windows)]
mod pipe {
    use std::io;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    pub type Stream = NamedPipeServer;

    pub struct Name(String);

    impl Name {
        pub fn new(number: u64) -> Self {
            Self(format!(r"\\.\pipe\controlspawn-plugin-test-{number:016x}"))
        }
        pub fn as_str(&self) -> &str {
            &self.0
        }
    }

    pub struct Waiting(NamedPipeServer);

    impl Waiting {
        pub fn new(name: &Name) -> io::Result<Self> {
            let mut options = ServerOptions::new();
            options.first_pipe_instance(true).reject_remote_clients(true).max_instances(1);
            options.create(name.as_str()).map(Self)
        }
        pub async fn connected(self) -> io::Result<Stream> {
            self.0.connect().await?;
            Ok(self.0)
        }
    }
}

#[cfg(unix)]
mod pipe {
    use std::io;
    use tokio::net::{UnixListener, UnixStream};

    pub type Stream = UnixStream;

    /// The socket is a file, so it goes when this does.
    pub struct Name(String);

    impl Name {
        pub fn new(number: u64) -> Self {
            Self(format!("{}/controlspawn-{number:016x}", std::env::temp_dir().display()))
        }
        pub fn as_str(&self) -> &str {
            &self.0
        }
    }

    impl Drop for Name {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    pub struct Waiting(UnixListener);

    impl Waiting {
        pub fn new(name: &Name) -> io::Result<Self> {
            UnixListener::bind(name.as_str()).map(Self)
        }
        pub async fn connected(self) -> io::Result<Stream> {
            Ok(self.0.accept().await?.0)
        }
    }
}
