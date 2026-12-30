//! A plugin may read its own program files, and only those.

use std::io;
use std::path::Path;

use windows::Win32::Foundation::{GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ};
use windows::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_W,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce, INHERIT_ONLY_ACE, PSECURITY_DESCRIPTOR,
    PSID, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
};
use windows::Win32::Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
use windows::core::{HSTRING, PWSTR};

use crate::container::{Container, Known};
use crate::owned::{Local, Step};

const NEEDED: u32 = FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0;
/// The one kind of entry that `SetEntriesInAcl` and the installer make for us.
const ALLOWED: u8 = 0;

/// Lets the plugin read and run what is in its folder: adds one entry to the folder's own list, which Windows passes
/// on to the files inside. Nothing outside the folder changes, and the plugin still can't write there.
///
/// Folders under Program Files let every AppContainer read already. Those stay as they are, which is needed too: the
/// low-rights core may not change them.
pub fn let_in(folder: &Path, plugin: &Container) -> io::Result<()> {
    let name = HSTRING::from(folder);
    let (mut list, mut descriptor) = (std::ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
    // SAFETY: the name lives through the call, and Windows writes to two variables of ours.
    let got = unsafe {
        let list = Some(&raw mut list);
        GetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, list, None, &raw mut descriptor)
    };
    got.ok().step("reading who may use the plugin's folder")?;
    // `list` points into this, so it stays until the end.
    let _descriptor = Local(descriptor.0);
    // No list at all, as on a FAT disk: everyone may do anything. A list with only our entry would lock all others out.
    if list.is_null() {
        return Ok(());
    }
    let any = Known::any_container()?;
    // SAFETY: Windows just gave us the list, `_descriptor` keeps it, and both SIDs are whole and alive.
    if unsafe { may_read(list, &[plugin.sid(), any.sid()]) }? {
        return Ok(());
    }

    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: NEEDED,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        // With TRUSTEE_IS_SID the "name" is a pointer to the SID.
        Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, ptstrName: PWSTR(plugin.sid().0.cast()), ..Default::default() },
    };
    let mut longer = std::ptr::null_mut::<ACL>();
    // SAFETY: the entry's SID and the old list are alive, and the new list goes to a variable of ours.
    unsafe { SetEntriesInAclW(Some(&[entry]), Some(list), &raw mut longer) }.ok().step("SetEntriesInAcl")?;
    let _longer = Local(longer.cast());
    // SAFETY: the name and the new list live through the call.
    unsafe { SetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, None, None, Some(longer), None) }
        .ok()
        .step("letting the plugin read its own folder")
}

/// True when the list lets one of `who` read and run the folder itself and what is in it. An entry that forbids
/// something isn't looked at: then the plugin doesn't start, and nothing worse.
///
/// # Safety
/// `list` and every SID have to be whole and alive.
unsafe fn may_read(list: *const ACL, who: &[PSID]) -> io::Result<bool> {
    // The folder itself and its contents often have an entry each.
    let (mut here, mut inside) = (0, 0);
    // SAFETY: the caller promises a whole list.
    for index in 0..u32::from(unsafe { (*list).AceCount }) {
        let mut entry = std::ptr::null_mut();
        // SAFETY: the index is below the count, and Windows writes a pointer into the list to a variable of ours.
        unsafe { GetAce(list, index, &raw mut entry) }.step("GetAce")?;
        // SAFETY: every entry starts with this header.
        let header = unsafe { *entry.cast::<ACE_HEADER>() };
        if header.AceType != ALLOWED {
            continue;
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: this kind of entry has this shape, with its SID from `SidStart` on. `entry` comes from the whole list, so
        // it may be read past the end of the struct.
        let (mask, sid) = unsafe { ((*entry).Mask, PSID((&raw mut (*entry).SidStart).cast())) };
        // SAFETY: whole SIDs, see above.
        if !who.iter().any(|w| unsafe { EqualSid(*w, sid) }.is_ok()) {
            continue;
        }
        let flags = u32::from(header.AceFlags);
        if flags & INHERIT_ONLY_ACE.0 == 0 {
            here |= in_full(mask);
        }
        if flags & SUB_CONTAINERS_AND_OBJECTS_INHERIT.0 == SUB_CONTAINERS_AND_OBJECTS_INHERIT.0 {
            inside |= in_full(mask);
        }
    }
    Ok(here & inside & NEEDED == NEEDED)
}

/// An entry that is passed on may hold the short forms "read", "execute" and "all".
fn in_full(mask: u32) -> u32 {
    let short = |short: u32, full: u32| if mask & short == 0 { 0 } else { full };
    mask | short(GENERIC_READ.0, FILE_GENERIC_READ.0)
        | short(GENERIC_EXECUTE.0, FILE_GENERIC_EXECUTE.0)
        | short(GENERIC_ALL.0, NEEDED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::forget;

    /// The entries in the folder's list, and whether the plugin may read.
    fn look(folder: &Path, plugin: &Container) -> (u16, bool) {
        let (mut list, mut descriptor) = (std::ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
        // SAFETY: as in `let_in`.
        unsafe {
            let (name, list_at) = (HSTRING::from(folder), Some(&raw mut list));
            let what = DACL_SECURITY_INFORMATION;
            GetNamedSecurityInfoW(&name, SE_FILE_OBJECT, what, None, None, list_at, None, &raw mut descriptor).ok().unwrap();
            let _descriptor = Local(descriptor.0);
            ((*list).AceCount, may_read(list, &[plugin.sid()]).unwrap())
        }
    }

    #[test]
    fn one_entry_and_only_once() {
        let id = "com.controlspawn.test-folder".parse().unwrap();
        let plugin = Container::new(&id).unwrap();
        let folder = std::env::temp_dir().join(format!("cs-win-folder-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (before, could) = look(&folder, &plugin);
        assert!(!could, "nobody let it in yet");
        let_in(&folder, &plugin).unwrap();
        assert_eq!(look(&folder, &plugin), (before + 1, true));
        let_in(&folder, &plugin).unwrap();
        assert_eq!(look(&folder, &plugin), (before + 1, true));
        std::fs::remove_dir_all(&folder).unwrap();
        forget(&id).unwrap();
    }
}
