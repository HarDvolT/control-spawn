//! Whether a file can only be changed with admin rights, from Windows' own lists of who may do what.

use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_APPEND_DATA, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, GetDriveTypeW, GetFileInformationByHandle,
    OPEN_EXISTING, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
};
use windows::core::{BOOL, HSTRING};

use crate::owned::{Local, Step, own, raw, sid_text};

/// SYSTEM, admins, TrustedInstaller, and "whoever owns this", as the owner has to be one of the first three.
const TRUSTED: [&str; 4] =
    ["S-1-5-18", "S-1-5-32-544", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464", "S-1-3-4"];
/// A drive inside this PC, to `GetDriveType`.
const FIXED: u32 = 3;

/// What a place is to the file we ask about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    File,
    /// Its own folder. A file added here can be loaded by the program.
    Folder,
    /// A folder further up. New things beside our way don't matter, only moving or replacing what is on it.
    Above,
}

impl Place {
    /// The rights that let somebody change what we rely on.
    fn risky(self) -> u32 {
        let take_over = DELETE.0 | WRITE_DAC.0 | WRITE_OWNER.0 | GENERIC_ALL.0;
        // For a folder, the first two mean "add a file" and "add a folder".
        let write = FILE_WRITE_DATA.0 | FILE_APPEND_DATA.0 | FILE_WRITE_EA.0 | FILE_WRITE_ATTRIBUTES.0 | GENERIC_WRITE.0;
        match self {
            Self::File => take_over | write,
            Self::Folder => take_over | write | FILE_DELETE_CHILD.0,
            Self::Above => take_over | FILE_DELETE_CHILD.0,
        }
    }
}

/// The first of the file and the folders above it that somebody without admin rights could change, or that is a link.
/// None when only admins, SYSTEM and TrustedInstaller can. An error means that we couldn't find out.
pub fn changeable(file: &Path) -> io::Result<Option<PathBuf>> {
    let on_a_drive = matches!(file.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    if !on_a_drive || !file.is_absolute() || file.components().any(|part| part == Component::ParentDir) {
        return Err(io::Error::other("it isn't a plain path on a drive"));
    }
    let drive = file.ancestors().last().unwrap_or(file);
    // The lists on a share or a stick say nothing about this PC.
    // SAFETY: the name lives through the call.
    if unsafe { GetDriveTypeW(&HSTRING::from(drive)) } != FIXED {
        return Err(io::Error::other("it isn't on a drive inside this PC"));
    }
    for (up, path) in file.ancestors().enumerate() {
        let place = match up {
            0 => Place::File,
            1 => Place::Folder,
            _ => Place::Above,
        };
        if !only_admins(path, place)? {
            return Ok(Some(path.to_path_buf()));
        }
    }
    Ok(None)
}

fn only_admins(path: &Path, place: Place) -> io::Result<bool> {
    let access = (READ_CONTROL | FILE_READ_ATTRIBUTES).0;
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    // The first lets a folder be opened. The second opens a link itself, not what it points to.
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    // SAFETY: the name lives through the call.
    let handle =
        unsafe { CreateFileW(&HSTRING::from(path), access, share, None, OPEN_EXISTING, flags, None) }.step("opening it")?;
    // SAFETY: just opened, and nobody else has it.
    let handle = unsafe { own(handle) };
    let mut about = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an open handle, and a struct of ours.
    unsafe { GetFileInformationByHandle(raw(&handle), &raw mut about) }.step("GetFileInformationByHandle")?;
    if about.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Ok(false);
    }
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let what = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    // SAFETY: an open handle, and Windows writes a pointer to a variable of ours.
    unsafe { GetSecurityInfo(raw(&handle), SE_FILE_OBJECT, what, None, None, None, None, Some(&raw mut descriptor)) }
        .ok()
        .step("reading who may change it")?;
    let descriptor_memory = Local(descriptor.0);
    // SAFETY: Windows just gave us the whole descriptor, and `descriptor_memory` keeps it until after the call.
    let fine = unsafe { allows_only_admins(descriptor, place) };
    drop(descriptor_memory);
    fine
}

/// # Safety
/// `descriptor` has to be a whole security descriptor.
unsafe fn allows_only_admins(descriptor: PSECURITY_DESCRIPTOR, place: Place) -> io::Result<bool> {
    let (mut owner, mut defaulted) = (PSID::default(), BOOL::default());
    // SAFETY: a whole descriptor, and two variables of ours.
    unsafe { GetSecurityDescriptorOwner(descriptor, &raw mut owner, &raw mut defaulted) }.step("GetSecurityDescriptorOwner")?;
    // The owner may always change the list, whatever it says.
    // SAFETY: not null, so it points at a SID inside the descriptor.
    if owner.0.is_null() || !unsafe { trusted(owner) }? {
        return Ok(false);
    }
    let (mut present, mut list) = (BOOL::default(), std::ptr::null_mut::<ACL>());
    // SAFETY: a whole descriptor, and three variables of ours.
    unsafe { GetSecurityDescriptorDacl(descriptor, &raw mut present, &raw mut list, &raw mut defaulted) }
        .step("GetSecurityDescriptorDacl")?;
    // No list at all, as on a FAT disk: everyone may do anything.
    if !present.as_bool() || list.is_null() {
        return Ok(false);
    }
    // SAFETY: the list is part of the whole descriptor.
    for index in 0..u32::from(unsafe { (*list).AceCount }) {
        let mut entry = std::ptr::null_mut();
        // SAFETY: the index is below the count, and Windows writes a pointer into the list to a variable of ours.
        unsafe { GetAce(list, index, &raw mut entry) }.step("GetAce")?;
        // SAFETY: every entry starts with this header.
        let header = unsafe { *entry.cast::<ACE_HEADER>() };
        // Only passed on to what is inside, so it says nothing about this one.
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE.0 != 0 {
            continue;
        }
        match header.AceType {
            // Forbids something. Not counted, so we may say no once too often.
            1 | 6 | 10 | 12 => continue,
            // Allows, the second kind under a condition.
            0 | 9 => {}
            // A kind we can't read.
            _ => return Ok(false),
        }
        let entry = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: both kinds of entry start with this shape, with the SID from `SidStart` on. `entry` comes from the whole
        // list, so it may be read past the end of the struct.
        let (mask, sid) = unsafe { ((*entry).Mask, PSID((&raw mut (*entry).SidStart).cast())) };
        // SAFETY: a whole SID, see above.
        if mask & place.risky() != 0 && !unsafe { trusted(sid) }? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// # Safety
/// It has to point at a whole SID.
unsafe fn trusted(sid: PSID) -> io::Result<bool> {
    // SAFETY: the caller promises it.
    let text = unsafe { sid_text(sid) }?;
    Ok(TRUSTED.contains(&text.as_str()))
}

#[cfg(test)]
mod tests {
    use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};

    use super::*;

    /// Windows builds the list from its short form, so no file is needed.
    fn fine(sddl: &str, place: Place) -> bool {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let text = HSTRING::from(sddl);
        // SAFETY: the text lives through the call, and Windows writes a pointer to a variable of ours.
        unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&text, SDDL_REVISION_1, &raw mut descriptor, None) }
            .unwrap();
        let _memory = Local(descriptor.0);
        // SAFETY: just made, and `_memory` keeps it.
        unsafe { allows_only_admins(descriptor, place) }.unwrap()
    }

    #[test]
    fn only_admins_may_change() {
        const EVERY: [Place; 3] = [Place::File, Place::Folder, Place::Above];
        for place in EVERY {
            // Admins and SYSTEM do anything, users read and run. An entry that is only passed on doesn't count.
            assert!(fine("O:BAD:(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;BU)(A;OICIIO;GA;;;CO)", place));
            assert!(fine("O:SYD:(D;;FA;;;WD)(A;;FA;;;OW)", place));
            for bad in [
                "O:BAD:(A;;FA;;;WD)",
                "O:BAD:(A;;GA;;;BU)",
                // The owner is a user.
                "O:S-1-5-21-1-2-3-1001D:(A;;FA;;;BA)",
                // No list, and no list at all.
                "O:BAD:NO_ACCESS_CONTROL",
                "O:BA",
                // May delete it, or give itself more.
                "O:BAD:(A;;SD;;;AU)",
                "O:BAD:(A;;WD;;;AU)",
                "O:BAD:(A;;WO;;;AU)",
                // Allowed under a condition is still allowed.
                "O:BAD:(XA;;FA;;;WD;(@User.pretend==1))",
            ] {
                assert!(!fine(bad, place), "{bad} {place:?}");
            }
        }
        // Adding: it matters in the file's own folder, not further up. The root of a drive allows it.
        for add in ["O:BAD:(A;;0x2;;;AU)", "O:BAD:(A;;0x4;;;AU)"] {
            assert!(!fine(add, Place::File) && !fine(add, Place::Folder) && fine(add, Place::Above), "{add}");
        }
        // Deleting what is inside.
        assert!(!fine("O:BAD:(A;;0x40;;;AU)", Place::Folder) && !fine("O:BAD:(A;;0x40;;;AU)", Place::Above));
    }

    #[test]
    fn windows_own_programs_are_protected_and_ours_are_not() {
        let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        assert_eq!(changeable(&windows.join(r"System32\cmd.exe")).unwrap(), None);
        // Built into a folder that the user who built it may change.
        assert!(changeable(&std::env::current_exe().unwrap()).unwrap().is_some());
        let own = std::env::temp_dir().join(format!("cs-win-protected-{}", std::process::id()));
        std::fs::write(&own, b"made up").unwrap();
        assert_eq!(changeable(&own).unwrap(), Some(own.clone()));
        std::fs::remove_file(own).unwrap();
    }

    #[test]
    fn links_and_odd_paths_are_refused() {
        let drive = std::env::var("SystemDrive").unwrap();
        // Windows keeps this link for old programs. Its list is as strict as the one of the folder it points to.
        let link = PathBuf::from(format!(r"{drive}\Documents and Settings"));
        assert!(!only_admins(&link, Place::Above).unwrap());
        assert!(only_admins(&PathBuf::from(format!(r"{drive}\Users")), Place::Above).unwrap());
        for odd in [r"\\server\share\a.exe", r"a.exe", r"C:a.exe", r"C:\Windows\..\a.exe"] {
            assert!(changeable(Path::new(odd)).is_err(), "{odd}");
        }
        assert!(changeable(&PathBuf::from(format!(r"{drive}\Windows\nothing here.exe"))).is_err());
    }
}
