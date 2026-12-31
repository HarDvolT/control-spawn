//! The part of the updater that decides (docs/rust/crates-and-ci.md, "Installer and updates").
//!
//! It opens no connection, starts no program and writes no file. The caller does that behind four traits: [`Server`],
//! [`Installer`], [`Memory`] and [`Pc`]. The order is [`Updater::look`], [`Updater::download`], [`Updater::start`].
//! A step that fails leaves no half: the state is what it was, or an earlier one. [`Updater::stop`] drops everything.
//!
//! **What the caller has to do.**
//! - **The key.** Give the update key, which is not the plugin key. It is built into the program, never downloaded.
//! - **The installer can't be swapped.** The check is worth only as much as this. [`Server::installer`] writes a new file
//!   into a new, empty folder that the signed-in user and the plugins can't write to (nor the folders above it). It then
//!   opens the file so that others may read it but not write, rename or delete it (on Windows: share mode "read" only),
//!   and keeps that handle in the [`Installer`]. [`Installer::read_at`] reads through that handle, and
//!   [`Installer::start`] starts that file, by the same full path, while the handle is still open. The empty folder also
//!   keeps a planted DLL from being loaded by the installer. Once the installer runs, the handle is let go, and from
//!   then on only the folder's permissions protect the file.
//! - **What it remembers.** [`Memory`] keeps one [`Seen`]: the version and date of the newest manifest. Keep it where the
//!   user can't write, across restarts, upgrades and "Go back". If it is there but can't be read, say so with an error,
//!   not with `None`.
//! - **Leftovers.** A download may be cut off or dropped. The caller removes old download folders.
//!
//! **What this can't do.**
//! - Someone who controls the connection can keep showing the newest manifest this PC has seen, or nothing at all, and
//!   the user never hears of a newer one. A PC that has seen nothing accepts any signed manifest newer than itself.
//! - A manifest signed with a date far in the future by mistake makes this PC refuse every later one with a true date.
//! - It doesn't know if an installer it started succeeded. The installed version at the next run tells.

mod manifest;

use std::cmp::Ordering;
use std::io;

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use manifest::{Date, InstallerFile, MAX_INSTALLER, MAX_MANIFEST, MAX_NOTES, Manifest};

/// Minisign 2's default kind of signature is almost 8 KB, and a third longer as text.
pub const MAX_SIGNATURE: usize = 16 * 1024;

/// Why there is no update, or why it didn't start. In words for the user.
#[derive(Debug, Error)]
pub enum NotUpdated {
    #[error("the key that updates are checked with can't be read")]
    BadKey,
    #[error("the update can't be fetched: {0}")]
    Fetch(io::Error),
    #[error("the update's description or its signature is too long")]
    TooBig,
    #[error("the update isn't signed by us")]
    BadSignature,
    #[error("this update is described in a way this version of Control Spawn doesn't know; install it by hand")]
    UnknownSchema,
    #[error("the update's description isn't accepted: {0}")]
    BadManifest(&'static str),
    #[error("what this PC remembers about updates can't be read or saved: {0}")]
    Memory(io::Error),
    #[error("an older update was offered than one this PC has already seen")]
    Stale,
    #[error("there is no newer version")]
    NotNewer,
    #[error("this version is too old for the update; install version {0} or newer first")]
    TooOldHere(Version),
    #[error("there is no update to download")]
    NothingFound,
    #[error("there is no downloaded update to start")]
    NothingReady,
    #[error("the installer can't be read: {0}")]
    Unreadable(io::Error),
    #[error("the installer doesn't have the size that was signed")]
    WrongSize,
    #[error("the installer isn't the file that was signed")]
    Changed,
    #[error("the update waits, because a fan is being driven")]
    FanDriven,
    #[error("the update waits, because the PC is asleep")]
    Asleep,
    #[error("the installer didn't start: {0}")]
    Start(io::Error),
}

/// The newest manifest seen so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub version: Version,
    pub date: Date,
}

/// Where the updates are.
pub trait Server {
    type Installer: Installer;

    /// The bytes at `address`. Stop reading after `most + 1` bytes.
    fn small(&mut self, address: &str, most: usize) -> io::Result<Vec<u8>>;

    /// Downloads the file `name` that lies beside the manifest at `address`, stopping after `size + 1` bytes, and holds
    /// it as the crate's notes say.
    fn installer(&mut self, address: &str, name: &str, size: u64) -> io::Result<Self::Installer>;
}

/// The downloaded installer, held so that nobody can change it. Dropping it lets go.
pub trait Installer {
    /// Reads from `offset`. 0 means the file ends there.
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<usize>;

    /// Starts the very file that [`Installer::read_at`] reads. `Ok` once the program runs.
    fn start(&mut self) -> io::Result<()>;
}

/// What this PC remembers between runs.
pub trait Memory {
    /// `None` only if nothing was ever remembered.
    fn seen(&mut self) -> io::Result<Option<Seen>>;
    fn remember(&mut self, seen: &Seen) -> io::Result<()>;
}

/// How the PC is right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Now {
    Good,
    FanDriven,
    Asleep,
}

pub trait Pc {
    fn now(&mut self) -> Now;
}

/// Who wants the update to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// The user just pressed the button. A driven fan doesn't stop them.
    User,
    /// Nobody asked. Only at a good moment.
    Itself,
}

/// How far the updater has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Idle,
    Found,
    Ready,
}

struct Offer {
    address: String,
    manifest: Manifest,
}

enum State<I> {
    Idle,
    Found(Offer),
    Ready(Offer, I),
}

pub struct Updater<I> {
    key: minisign_verify::PublicKey,
    installed: Version,
    state: State<I>,
}

impl<I: Installer> Updater<I> {
    /// `public_key` is the base64 line of a minisign public key. `installed` is the version that runs now.
    pub fn new(public_key: &str, installed: Version) -> Result<Self, NotUpdated> {
        let key = minisign_verify::PublicKey::from_base64(public_key).map_err(|_| NotUpdated::BadKey)?;
        Ok(Self { key, installed, state: State::Idle })
    }

    pub fn step(&self) -> Step {
        match self.state {
            State::Idle => Step::Idle,
            State::Found(_) => Step::Found,
            State::Ready(..) => Step::Ready,
        }
    }

    /// Forgets the update in hand and lets go of its file. What was remembered stays.
    pub fn stop(&mut self) {
        self.state = State::Idle;
    }

    /// Fetches the manifest at `address` and its signature at `address` with `.minisig` added, and decides. If it can't
    /// be fetched or trusted, an update found earlier stays. A trusted one that isn't for this PC drops it.
    pub fn look(
        &mut self,
        server: &mut impl Server<Installer = I>,
        memory: &mut impl Memory,
        address: &str,
    ) -> Result<Manifest, NotUpdated> {
        let signed = server.small(address, MAX_MANIFEST).map_err(NotUpdated::Fetch)?;
        let signature = server.small(&format!("{address}.minisig"), MAX_SIGNATURE).map_err(NotUpdated::Fetch)?;
        let manifest = self.trusted(&signed, &signature)?;

        let seen = memory.seen().map_err(NotUpdated::Memory)?;
        let older = |s: &Seen| manifest.version.cmp_precedence(&s.version) == Ordering::Less || manifest.date < s.date;
        if seen.as_ref().is_some_and(older) {
            return Err(NotUpdated::Stale);
        }
        let newest = Seen { version: manifest.version.clone(), date: manifest.date.clone() };
        // Saved before anything comes of it, and also when this PC has no use for the update.
        if seen.as_ref() != Some(&newest) {
            memory.remember(&newest).map_err(NotUpdated::Memory)?;
        }

        if manifest.version.cmp_precedence(&self.installed) != Ordering::Greater {
            self.stop();
            return Err(NotUpdated::NotNewer);
        }
        if self.installed.cmp_precedence(&manifest.oldest_from) == Ordering::Less {
            self.stop();
            return Err(NotUpdated::TooOldHere(manifest.oldest_from));
        }
        let held = match &self.state {
            State::Idle => None,
            State::Found(offer) | State::Ready(offer, _) => Some(offer),
        };
        // The same news again keeps the download that is already there.
        if !held.is_some_and(|offer| offer.address == address && offer.manifest == manifest) {
            self.state = State::Found(Offer { address: address.to_owned(), manifest: manifest.clone() });
        }
        Ok(manifest)
    }

    fn trusted(&self, signed: &[u8], signature: &[u8]) -> Result<Manifest, NotUpdated> {
        if signed.len() > MAX_MANIFEST || signature.len() > MAX_SIGNATURE {
            return Err(NotUpdated::TooBig);
        }
        let signature = std::str::from_utf8(signature).map_err(|_| NotUpdated::BadSignature)?;
        let signature = minisign_verify::Signature::decode(signature).map_err(|_| NotUpdated::BadSignature)?;
        // Before anything reads meaning into the bytes. `false`: no signatures of minisign's old kind.
        self.key.verify(signed, &signature, false).map_err(|_| NotUpdated::BadSignature)?;
        manifest::read(signed)
    }

    /// Downloads the found update and checks it. Does nothing if that is done already.
    pub fn download(&mut self, server: &mut impl Server<Installer = I>) -> Result<(), NotUpdated> {
        let offer = match &self.state {
            State::Idle => return Err(NotUpdated::NothingFound),
            State::Ready(..) => return Ok(()),
            State::Found(offer) => offer,
        };
        let file = &offer.manifest.file;
        let mut installer = server.installer(&offer.address, &file.name, file.size).map_err(NotUpdated::Fetch)?;
        check(&mut installer, file)?;
        if let State::Found(offer) = std::mem::replace(&mut self.state, State::Idle) {
            self.state = State::Ready(offer, installer);
        }
        Ok(())
    }

    /// Checks the installer once more and starts it, if `pc` says the moment allows it.
    pub fn start(&mut self, pc: &mut impl Pc, by: By) -> Result<(), NotUpdated> {
        let State::Ready(offer, installer) = &mut self.state else {
            return Err(NotUpdated::NothingReady);
        };
        may_start(pc, by)?;
        if let Err(error) = check(installer, &offer.manifest.file) {
            // The file is no good, the news still is: it can be downloaded again.
            if let State::Ready(offer, _) = std::mem::replace(&mut self.state, State::Idle) {
                self.state = State::Found(offer);
            }
            return Err(error);
        }
        // Again: reading a big file takes a while.
        may_start(pc, by)?;
        installer.start().map_err(NotUpdated::Start)?;
        self.stop();
        Ok(())
    }
}

fn may_start(pc: &mut impl Pc, by: By) -> Result<(), NotUpdated> {
    match (pc.now(), by) {
        (Now::Asleep, _) => Err(NotUpdated::Asleep),
        (Now::FanDriven, By::Itself) => Err(NotUpdated::FanDriven),
        (Now::FanDriven, By::User) | (Now::Good, _) => Ok(()),
    }
}

/// The held file has the signed size and hash.
fn check(installer: &mut impl Installer, file: &InstallerFile) -> Result<(), NotUpdated> {
    let mut hash = Sha256::new();
    let mut part = vec![0; 64 * 1024];
    let mut length = 0u64;
    loop {
        let read = installer.read_at(length, &mut part).map_err(NotUpdated::Unreadable)?;
        if read == 0 {
            break;
        }
        length += read as u64;
        // Also the end of a file that never stops.
        if length > file.size {
            return Err(NotUpdated::WrongSize);
        }
        hash.update(part.get(..read).ok_or(NotUpdated::WrongSize)?);
    }
    if length != file.size {
        return Err(NotUpdated::WrongSize);
    }
    let hash: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    if hash != file.sha256 {
        return Err(NotUpdated::Changed);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
