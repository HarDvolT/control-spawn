//! Checks a plugin's folder before the plugin starts (docs/rust/core-and-plugins.md, "Trust").
//!
//! Beside the plugin's files lie [`LIST`], which names every one of them with its size and SHA-256, and [`SIGNATURE`],
//! our minisign signature over that list. [`Verifier::check`] says yes only when the signature is ours, the folder holds
//! exactly the listed files, and the list is for this plugin and this version. Everything else is a no.
//!
//! **What this can't cover, and the caller has to.** It says what was in the folder while it looked, and nothing about a
//! moment later.
//! - A file can be changed or added between the check and the start, or while the plugin runs and loads more files. So
//!   only admins (or, for plugins from others, only core) may be able to write to the folder, everything in it and the
//!   folders above it, never the user or the plugin. Check at every start, right before it, and start
//!   [`Checked::program`] and nothing else.
//! - Permissions aren't looked at. A file that was moved or hard linked into the folder can keep the permissions it had,
//!   and a program that opened it earlier can still write to it. So install by writing new files into a new folder.
//! - NTFS alternate data streams aren't seen. Never load or read one.
//! - DLLs that Windows loads from outside the folder aren't checked.
//! - An older plugin that we once signed still passes, unless it is on the block list.
//! - Which key is which. The key for [`Verifier::official`] must never sign a plugin from others, and only the folder
//!   that admins alone can write to should be checked with it.
//! - Two plugins with one id. A plugin from others must not get the id of one of ours, or it would get that plugin's
//!   settings and secrets. Nothing here knows which ids are ours.

mod folder;
mod list;

use std::io;
use std::path::{Path, PathBuf};

use cs_model::PluginId;
use cs_plugin_protocol::manifest::{BadManifest, MAX_MANIFEST, Manifest, Trust};
use semver::Version;
use thiserror::Error;

pub use list::{MAX_FILE, MAX_FILES, MAX_LIST, MAX_TOTAL};

/// The list of the plugin's files, in the top of its folder.
pub const LIST: &str = "files.json";
/// The signature over the list's bytes, as `minisign -S` writes it.
pub const SIGNATURE: &str = "files.json.minisig";
/// The manifest. It has to be on the list like every other file.
const MANIFEST: &str = "plugin.json";
/// Minisign 2's default kind of signature is almost 8 KB, and a third longer as text.
const MAX_SIGNATURE: u64 = 16 * 1024;

/// Why a plugin isn't trusted. Each says which check failed, in words for the user.
#[derive(Debug, Error)]
pub enum NotTrusted {
    #[error("the key that plugins are checked with can't be read")]
    BadKey,
    #[error("the plugin's folder isn't an ordinary folder with a full path")]
    BadFolder,
    #[error("the plugin isn't signed: {0} is missing")]
    NotSigned(&'static str),
    #[error("{0:?} can't be read: {1}")]
    Unreadable(String, io::Error),
    #[error("{0:?} is bigger than a plugin's file may be")]
    TooBig(String),
    #[error("the signature doesn't match the list of the plugin's files")]
    BadSignature,
    #[error("the list of the plugin's files can't be read")]
    BadList,
    #[error("the list of the plugin's files is of a kind this app doesn't know")]
    UnknownFormat,
    #[error("the list of the plugin's files is too long")]
    TooManyFiles,
    #[error("the files together are bigger than a plugin may be")]
    TooBigTogether,
    #[error("the list names a file in a way that isn't safe on Windows: {0:?}")]
    UnsafePath(String),
    #[error("the list uses one name twice, or two names that differ only in capital letters: {0:?}")]
    SameName(String),
    #[error("this version of the plugin has been blocked")]
    Blocked,
    #[error("the folder holds something that isn't on the signed list: {0:?}")]
    NotListed(String),
    #[error("the folder holds a link, which a plugin may not: {0:?}")]
    Link(String),
    #[error("a file on the signed list is missing: {0:?}")]
    Missing(String),
    #[error("a file doesn't have the size on the signed list: {0:?}")]
    WrongSize(String),
    #[error("a file has been changed since it was signed: {0:?}")]
    Changed(String),
    #[error("plugin.json isn't on the signed list")]
    ManifestNotListed,
    #[error("plugin.json isn't text")]
    ManifestNotText,
    #[error("the manifest isn't accepted: {0}")]
    Manifest(#[from] BadManifest),
    #[error("the signed list belongs to another plugin")]
    OtherPlugin,
    #[error("the signed list is for another version of the plugin")]
    OtherVersion,
    #[error("the plugin's program isn't on the signed list")]
    ProgramNotListed,
}

/// A plugin, or one version of it, that may not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub id: PluginId,
    /// `None` blocks every version. A version without build metadata (`+...`) blocks all its builds.
    pub version: Option<Version>,
}

impl Blocked {
    fn covers(&self, id: &PluginId, version: &Version) -> bool {
        // `==` would let `1.0.0+2` past a block of `1.0.0`.
        let same = |v: &Version| v.cmp_precedence(version).is_eq() && (v.build.is_empty() || v.build == version.build);
        self.id == *id && self.version.as_ref().is_none_or(same)
    }
}

/// A plugin that passed every check, at the time of the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// Read from the same bytes that were hashed. Use this one, and don't read the file again.
    pub manifest: Manifest,
    pub program: PathBuf,
}

/// Private, so that nothing outside this crate can put a friendlier check in the place of minisign. Tests use it because
/// minisign-verify can't sign.
trait SignatureCheck: Send + Sync {
    /// `Ok` only if `signature` is our signature over exactly these bytes.
    fn check(&self, signed: &[u8], signature: &str) -> Result<(), NotTrusted>;
}

struct Minisign(minisign_verify::PublicKey);

impl SignatureCheck for Minisign {
    fn check(&self, signed: &[u8], signature: &str) -> Result<(), NotTrusted> {
        let signature = minisign_verify::Signature::decode(signature).map_err(|_| NotTrusted::BadSignature)?;
        // `false`: no signatures of minisign's old kind.
        self.0.verify(signed, &signature, false).map_err(|_| NotTrusted::BadSignature)
    }
}

/// One key, and what a plugin signed with it may do.
pub struct Verifier {
    key: Box<dyn SignatureCheck>,
    trust: Trust,
    blocked: Vec<Blocked>,
}

impl Verifier {
    /// For our own plugins. `public_key` is the base64 line of a minisign public key.
    pub fn official(public_key: &str) -> Result<Self, NotTrusted> {
        Self::new(public_key, Trust::Official)
    }

    /// For plugins from others that we built and signed. It never gives them what only our own may do.
    pub fn community(public_key: &str) -> Result<Self, NotTrusted> {
        Self::new(public_key, Trust::Community)
    }

    fn new(public_key: &str, trust: Trust) -> Result<Self, NotTrusted> {
        let key = minisign_verify::PublicKey::from_base64(public_key).map_err(|_| NotTrusted::BadKey)?;
        Ok(Self { key: Box::new(Minisign(key)), trust, blocked: Vec::new() })
    }

    /// Adds to what is blocked, so that a second list can't undo the first. The caller must have checked where the list
    /// came from: nothing here reads or verifies a block list.
    pub fn block(mut self, blocked: Vec<Blocked>) -> Self {
        self.blocked.extend(blocked);
        self
    }

    /// `folder` is the full path of a folder named after the plugin, and `sdk` is the plugin kit the host serves. See the
    /// crate's notes for what the caller has to do so that the answer still holds when the plugin starts.
    pub fn check(&self, folder: &Path, sdk: &Version) -> Result<Checked, NotTrusted> {
        // Without a slash at the end, which would make a link look like the folder it points to.
        let folder: PathBuf = folder.components().collect();
        // A path that isn't full could mean another folder by the time the program is started.
        if !folder.is_absolute() || !folder.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(NotTrusted::BadFolder);
        }
        let name = folder.file_name().and_then(|n| n.to_str()).ok_or(NotTrusted::BadFolder)?;

        let signed = folder::small(&folder, LIST, MAX_LIST)?;
        let signature = folder::small(&folder, SIGNATURE, MAX_SIGNATURE)?;
        let signature = String::from_utf8(signature).map_err(|_| NotTrusted::BadSignature)?;
        // Before anything reads meaning into the bytes: whoever isn't us gets no say in how they are parsed.
        self.key.check(&signed, &signature)?;
        let list = list::read(&signed)?;

        if self.blocked.iter().any(|b| b.covers(&list.id, &list.version)) {
            return Err(NotTrusted::Blocked);
        }
        folder::nothing_else(&folder, &list.names)?;

        let mut manifest = None;
        for file in &list.files {
            if file.path == MANIFEST {
                if file.size > MAX_MANIFEST as u64 {
                    return Err(NotTrusted::TooBig(MANIFEST.to_owned()));
                }
                let mut bytes = Vec::new();
                folder::matches(&folder, file, |part| bytes.extend_from_slice(part))?;
                manifest = Some(bytes);
            } else {
                folder::matches(&folder, file, |_| {})?;
            }
        }
        let manifest = manifest.ok_or(NotTrusted::ManifestNotListed)?;
        let text = std::str::from_utf8(&manifest).map_err(|_| NotTrusted::ManifestNotText)?;
        let manifest = Manifest::read(text, name, sdk, self.trust)?;

        if manifest.id != list.id {
            return Err(NotTrusted::OtherPlugin);
        }
        if manifest.version != list.version {
            return Err(NotTrusted::OtherVersion);
        }
        if !list.files.iter().any(|f| f.path == manifest.backend.run) {
            return Err(NotTrusted::ProgramNotListed);
        }
        let mut program = folder;
        program.extend(manifest.backend.run.split('/'));
        Ok(Checked { manifest, program })
    }
}

#[cfg(test)]
mod tests;
