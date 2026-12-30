//! The AppContainer: a plugin's own identity, which nothing on the PC lets in unless we say so.

use std::io;

use cs_model::PluginId;
use windows::Win32::Foundation::ERROR_ALREADY_EXISTS;
use windows::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows::Win32::Security::{
    CreateWellKnownSid, FreeSid, PSID, SECURITY_MAX_SID_SIZE, WELL_KNOWN_SID_TYPE, WinBuiltinAnyPackageSid,
    WinCapabilityInternetClientSid, WinCapabilityPrivateNetworkClientServerSid,
};
use windows::core::{HSTRING, h};

use crate::owned::{Step, sid_text};

/// A plugin's identity.
pub struct Container(PSID);

impl Container {
    /// Makes the profile the first time, and finds it again after that. It belongs to the account we run as.
    ///
    /// The plugin's id is the name. Windows stops at 64 characters, and so do our ids.
    pub fn new(id: &PluginId) -> io::Result<Self> {
        let name = HSTRING::from(id.as_str());
        // The permissions aren't given here. A profile keeps its first ones, and what counts is what the process gets.
        // SAFETY: three strings that live through the call.
        let made = unsafe { CreateAppContainerProfile(&name, &name, h!("Control Spawn plugin"), None) };
        let sid = match made {
            Err(error) if error.code() == ERROR_ALREADY_EXISTS.to_hresult() => {
                // SAFETY: a string that lives through the call.
                unsafe { DeriveAppContainerSidFromAppContainerName(&name) }.step("DeriveAppContainerSidFromAppContainerName")?
            }
            made => made.step("CreateAppContainerProfile")?,
        };
        Ok(Self(sid))
    }

    /// Only good while `self` lives.
    pub fn sid(&self) -> PSID {
        self.0
    }

    pub fn text(&self) -> io::Result<String> {
        // SAFETY: both calls in `new` hand out a whole SID, and it stays until `self` is dropped.
        unsafe { sid_text(self.0) }
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: for both calls in `new`, Windows says to use FreeSid. This is the only place that does.
        unsafe { FreeSid(self.0) };
    }
}

/// Removes what Windows keeps for a plugin: its profile, with the folder and registry part in it. For a plugin that is
/// uninstalled. It may not be running.
pub fn forget(id: &PluginId) -> io::Result<()> {
    // SAFETY: a string that lives through the call.
    unsafe { DeleteAppContainerProfile(&HSTRING::from(id.as_str())) }.step("DeleteAppContainerProfile")
}

/// A SID that Windows knows by number. It lives in here, so there is nothing to free.
pub struct Known([u32; SECURITY_MAX_SID_SIZE.div_ceil(4) as usize]);

impl Known {
    /// "Programs on the local network", in and out. Windows ignores it on a network it calls Public.
    pub fn lan() -> io::Result<Self> {
        Self::new(WinCapabilityPrivateNetworkClientServerSid)
    }
    /// The internet, outward only.
    pub fn internet() -> io::Result<Self> {
        Self::new(WinCapabilityInternetClientSid)
    }
    /// Every AppContainer there is.
    pub fn any_container() -> io::Result<Self> {
        Self::new(WinBuiltinAnyPackageSid)
    }

    fn new(which: WELL_KNOWN_SID_TYPE) -> io::Result<Self> {
        let mut sid = Self([0; _]);
        let mut size = SECURITY_MAX_SID_SIZE;
        // SAFETY: there is room for the longest SID, `size` says so, and u32 has the alignment a SID needs.
        unsafe { CreateWellKnownSid(which, None, Some(PSID(sid.0.as_mut_ptr().cast())), &raw mut size) }
            .step("CreateWellKnownSid")?;
        Ok(sid)
    }

    /// Only good while `self` lives and stays where it is. Windows only reads it.
    pub fn sid(&self) -> PSID {
        PSID(self.0.as_ptr().cast_mut().cast())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_permissions_are_the_ones_the_firewall_knows() {
        for (known, text) in [
            (Known::internet().unwrap(), "S-1-15-3-1"),
            (Known::lan().unwrap(), "S-1-15-3-3"),
            (Known::any_container().unwrap(), "S-1-15-2-1"),
        ] {
            // SAFETY: `known` holds a whole SID.
            assert_eq!(unsafe { sid_text(known.sid()) }.unwrap(), text);
        }
    }

    #[test]
    fn a_plugin_keeps_its_identity() {
        let id: PluginId = "com.controlspawn.test-identity".parse().unwrap();
        let first = Container::new(&id).unwrap().text().unwrap();
        let again = Container::new(&id).unwrap().text().unwrap();
        forget(&id).unwrap();
        assert!(first.starts_with("S-1-15-2-"), "{first}");
        assert_eq!(first, again);
    }
}
