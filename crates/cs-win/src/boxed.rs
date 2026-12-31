//! Starts a plugin in its box, step by step.

use std::fmt;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cs_model::PluginId;
use cs_plugin_host::runner::Launcher;
use cs_plugin_protocol::manifest::Manifest;
use tokio::net::windows::named_pipe::NamedPipeServer;

use crate::container::{Container, Known};
use crate::job::Job;
use crate::log::Clean;
use crate::owned::Step;
use crate::process::{Child, Start};
use crate::{folder, log, pipe, text};

const SYSTEM: &str = "S-1-5-18";
/// Sockets need the first. The other three have to be there for an AppContainer: Windows points them at the plugin's own
/// folder, and others saw error 203 when they were missing.
const NEEDED_BY_WINDOWS: [&str; 4] = ["SystemRoot", "LOCALAPPDATA", "TEMP", "TMP"];

/// Starts one plugin with nothing but what its manifest declares.
///
/// Its folder has to be readable for it. Under Program Files it is. Anywhere else, starting it adds an entry for this
/// plugin to the folder's permissions, with read and execute and nothing more, so we have to be allowed to do that.
#[derive(Clone)]
pub struct Boxed {
    id: PluginId,
    lan: bool,
    internet: bool,
    folder: PathBuf,
    program: PathBuf,
    log: PathBuf,
    clean: Clean,
}

// Written by hand: a function can't be printed.
impl fmt::Debug for Boxed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Boxed").field("id", &self.id).field("folder", &self.folder).finish_non_exhaustive()
    }
}

impl Boxed {
    /// `folder` is the one the manifest was found in. What the plugin prints goes to the file `log`, which may not be in
    /// that folder. Each line goes through `clean` first.
    pub fn new(manifest: &Manifest, folder: &Path, log: &Path, clean: Clean) -> io::Result<Self> {
        // The plugin starts in its own folder, so a relative path would mean something else there.
        let folder = std::path::absolute(folder)?;
        // Checked with the manifest: plain names with a slash between them.
        let program = folder.join(manifest.backend.run.split('/').collect::<PathBuf>());
        Ok(Self {
            id: manifest.id.clone(),
            lan: manifest.permissions.network_lan,
            internet: manifest.permissions.network_internet,
            folder,
            program,
            log: std::path::absolute(log)?,
            clean,
        })
    }

    /// Everything until the plugin runs. Has to be called inside a Tokio runtime.
    fn start(&self) -> io::Result<(NamedPipeServer, Process)> {
        let account = pipe::account()?;
        if account == SYSTEM {
            // The plugin would still be SYSTEM underneath, and some things let SYSTEM and every AppContainer in.
            return Err(io::Error::other("plugins may not be started by SYSTEM"));
        }
        let container = Container::new(&self.id)?;
        let mut permissions = Vec::new();
        if self.lan {
            permissions.push(Known::lan()?);
        }
        if self.internet {
            permissions.push(Known::internet()?);
        }
        folder::let_in(&self.folder, &container)?;
        let job = Job::new()?;
        // The pipe is there before the plugin is, so nobody can make one in its place.
        let (name, pipe) = pipe::make(&account, &container)?;

        let mut variables = vec![
            ("CONTROLSPAWN_PIPE", name.encode_utf16().collect()),
            ("CONTROLSPAWN_PLUGIN_ID", self.id.as_str().encode_utf16().collect()),
        ];
        for name in NEEDED_BY_WINDOWS {
            if let Some(value) = std::env::var_os(name) {
                variables.push((name, value.encode_wide().collect()));
            }
        }
        let (printed, prints) = io::pipe()?;
        let start = Start {
            program: &self.program,
            folder: &self.folder,
            container: &container,
            permissions: &permissions,
            job: &job,
            environment: &text::environment(variables),
        };
        let child = start.run(prints)?;
        let process = Process { job, child };
        let (log, clean) = (self.log.clone(), self.clean.clone());
        // It ends by itself when the last process that can print has gone.
        std::thread::Builder::new().name("plugin log".into()).spawn(move || log::keep(printed, &log, &*clean))?;
        Ok((pipe, process))
    }
}

impl Launcher for Boxed {
    type Pipe = NamedPipeServer;
    type Process = Process;

    async fn launch(&mut self) -> io::Result<(NamedPipeServer, Process)> {
        let this = self.clone();
        // A virus scanner can hold up CreateProcess for seconds. The other plugins shouldn't wait for that. If nobody
        // waits for us any more, the result is dropped, and that ends the process.
        let (pipe, process) = tokio::task::spawn_blocking(move || this.start()).await.map_err(io::Error::other)??;
        tokio::select! {
            opened = pipe.connect() => opened.step("ConnectNamedPipe")?,
            code = process.ended() => {
                let what = format!("it ended before it said anything (code {:#010x}). Its log: {}", code?, self.log.display());
                return Err(io::Error::other(what));
            }
        }
        pipe::check_client(&pipe, process.id())?;
        Ok((pipe, process))
    }
}

/// A running plugin and everything it started. Dropping it ends them all.
pub struct Process {
    job: Job,
    child: Child,
}

impl Process {
    pub fn id(&self) -> u32 {
        self.child.id
    }

    async fn ended(&self) -> io::Result<u32> {
        while !self.child.wait(Duration::ZERO) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.child.exit_code()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.job.end();
        // Usually a few milliseconds. A restart shouldn't meet the old process, but a stuck one may not hold us up either.
        self.child.wait(Duration::from_secs(1));
    }
}
