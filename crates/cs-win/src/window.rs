//! Is this really our app? Both ends of the core's pipe when the core is a service.
//!
//! The core looks at which program opened the pipe: [`caller`], then [`Caller::check`]. For that, the window first lets
//! the core's account look at it: [`let_service_see_us`]. The window in turn looks at whose pipe it opened:
//! [`open_core_pipe`].
//!
//! All of this proves which program file is running. It doesn't prove that nobody put code into that program.

use std::ffi::OsString;
use std::fmt::Write;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{IntoRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer};
use windows::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, WAIT_TIMEOUT};
use windows::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, SE_KERNEL_OBJECT, SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID,
    TRUSTEE_W,
};
use windows::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, LookupAccountNameW, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_MAX_SID_SIZE, SID_NAME_USE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows_service::service::{Service, ServiceAccess, ServiceStartType};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use crate::owned::{Local, Step, own, raw, sid_text};
use crate::text;

const SYSTEM: &str = "S-1-5-18";

/// The program at the other end of a pipe. It is held open as long as this lives, so its number can't pass to a newer
/// program meanwhile.
pub struct Caller {
    process: OwnedHandle,
    id: u32,
}

/// Who opened this end. Fails when we may not look at that program, and then the answer is no.
pub fn caller(pipe: &NamedPipeServer) -> io::Result<Caller> {
    let mut id = 0;
    // SAFETY: the pipe is open, and Windows writes a number to a variable of ours.
    unsafe { GetNamedPipeClientProcessId(raw(pipe), &raw mut id) }.step("GetNamedPipeClientProcessId")?;
    let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: only numbers go in.
    let process = unsafe { OpenProcess(rights, false, id) }.step(&format!("looking at process {id}"))?;
    // SAFETY: just opened, and nobody else has it.
    let process = unsafe { own(process) };
    Ok(Caller { process, id })
}

impl Caller {
    /// Fine only when it runs from `program`, the SHA-256 of that file is a line of the file `hashes`, and it hasn't
    /// ended. Whoever may write those two files decides who gets in, so both belong where only admins can write.
    pub fn check(&self, program: &Path, hashes: &Path) -> io::Result<()> {
        let id = self.id;
        let runs = self.path()?;
        // Windows names a process by where its file really lies. A folder above ours may be a link, so ours is followed
        // to the end. Theirs isn't: opening a path that a stranger chose could lead anywhere.
        let real = fs::canonicalize(program).step("finding the window's program")?;
        let real = real.to_string_lossy();
        if !runs.to_string_lossy().eq_ignore_ascii_case(real.strip_prefix(r"\\?\").unwrap_or(&real)) {
            return Err(refused(format!("process {id} is {}, not our window", runs.display())));
        }
        let listed = fs::read_to_string(hashes).step("the list of hashes")?;
        let hash = sha256(program).step("reading the window's program")?;
        if !listed.lines().any(|line| line.trim().eq_ignore_ascii_case(&hash)) {
            return Err(refused(format!("the hash of {} isn't in the list", program.display())));
        }
        // SAFETY: the handle is open while `self` lives.
        if unsafe { WaitForSingleObject(raw(&self.process), 0) } != WAIT_TIMEOUT {
            return Err(refused(format!("process {id} has ended")));
        }
        Ok(())
    }

    /// Where its program lies, as Windows itself knows it. The program can't change what is said here.
    fn path(&self) -> io::Result<PathBuf> {
        // The longest path there is.
        let mut text = vec![0_u16; 32_768];
        let mut length = text.len() as u32;
        let at = PWSTR(text.as_mut_ptr());
        // SAFETY: the handle is open, and `length` says how much room `at` has.
        unsafe { QueryFullProcessImageNameW(raw(&self.process), PROCESS_NAME_WIN32, at, &raw mut length) }
            .step("QueryFullProcessImageName")?;
        Ok(OsString::from_wide(&text[..length as usize]).into())
    }
}

fn refused(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why)
}

/// In small letters, two for each byte.
fn sha256(file: &Path) -> io::Result<String> {
    let mut file = File::open(file)?;
    let (mut hash, mut chunk) = (Sha256::new(), vec![0; 64 * 1024]);
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
    }
    let mut text = String::new();
    for byte in hash.finalize().iter() {
        // Writing to a String can't fail.
        let _ = write!(text, "{byte:02x}");
    }
    Ok(text)
}

/// Whether this PC has a service with this name.
pub fn service_installed(service: &str) -> io::Result<bool> {
    Ok(find_service(service, ServiceAccess::QUERY_STATUS)?.is_some())
}

/// Whether this service is disabled: then nothing starts it, not even the next start of Windows. None when there is no
/// such service. Asks only to read its settings, which a normal user may.
pub fn service_disabled(service: &str) -> io::Result<Option<bool>> {
    let Some(found) = find_service(service, ServiceAccess::QUERY_CONFIG)? else { return Ok(None) };
    let config = found.query_config().map_err(io::Error::other).step("reading the service's settings")?;
    Ok(Some(config.start_type == ServiceStartType::Disabled))
}

/// The service, opened with these rights and no more. None when there is no such service.
fn find_service(service: &str, rights: ServiceAccess) -> io::Result<Option<Service>> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(io::Error::other)
        .step("asking Windows for its services")?;
    match manager.open_service(service, rights) {
        Ok(found) => Ok(Some(found)),
        Err(windows_service::Error::Winapi(error)) if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.0 as i32) => {
            Ok(None)
        }
        Err(error) => Err(io::Error::other(error)).step("looking for the service"),
    }
}

/// The SID of a service's own account. `u32`, because a SID wants that alignment.
struct Sid([u32; SECURITY_MAX_SID_SIZE as usize / 4]);

impl Sid {
    /// Only good while `self` lives.
    fn pointer(&mut self) -> PSID {
        PSID(self.0.as_mut_ptr().cast())
    }
}

/// None when there is no such service.
fn service_sid(service: &str) -> io::Result<Option<Sid>> {
    if !service_installed(service)? {
        return Ok(None);
    }
    let name = HSTRING::from(format!(r"NT SERVICE\{service}"));
    let mut sid = Sid([0; _]);
    let mut room = size_of::<Sid>() as u32;
    // Windows insists on somewhere to put the domain.
    let mut domain = [0_u16; 256];
    let mut letters = domain.len() as u32;
    let mut kind = SID_NAME_USE::default();
    // SAFETY: the name lives through the call, and each buffer is as big as the number next to it says.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            &name,
            Some(sid.pointer()),
            &raw mut room,
            Some(PWSTR(domain.as_mut_ptr())),
            &raw mut letters,
            &raw mut kind,
        )
    }
    .step("finding the service's account")?;
    Ok(Some(sid))
}

/// Lets the account of this service ask which program we are and whether we still run, and nothing more. Does nothing
/// when there is no such service.
pub fn let_service_see_us(service: &str) -> io::Result<()> {
    let Some(mut sid) = service_sid(service)? else { return Ok(()) };
    let (mut list, mut descriptor) = (std::ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
    // SAFETY: the first handle always means this process, and Windows writes to two variables of ours.
    unsafe {
        let (process, list) = (GetCurrentProcess(), Some(&raw mut list));
        let what = DACL_SECURITY_INFORMATION;
        GetSecurityInfo(process, SE_KERNEL_OBJECT, what, None, None, list, None, Some(&raw mut descriptor))
    }
    .ok()
    .step("reading who may look at us")?;
    // `list` points into this, so it stays until the end.
    let _descriptor = Local(descriptor.0);
    // No list at all means that everyone may do anything already. A list with only our entry would lock all others out.
    if list.is_null() {
        return Ok(());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: (PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).0,
        grfAccessMode: GRANT_ACCESS,
        // With TRUSTEE_IS_SID the "name" is a pointer to the SID.
        Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, ptstrName: PWSTR(sid.pointer().0.cast()), ..Default::default() },
        ..Default::default()
    };
    let mut longer = std::ptr::null_mut::<ACL>();
    // SAFETY: the entry's SID and the old list are alive, and the new list goes to a variable of ours.
    unsafe { SetEntriesInAclW(Some(&[entry]), Some(list), &raw mut longer) }.ok().step("SetEntriesInAcl")?;
    let _longer = Local(longer.cast());
    // SAFETY: the handle means this process, and the new list lives through the call.
    unsafe {
        let what = DACL_SECURITY_INFORMATION;
        SetSecurityInfo(GetCurrentProcess(), SE_KERNEL_OBJECT, what, None, None, Some(longer), None)
    }
    .ok()
    .step("letting the service look at us")
}

/// Opens the core's pipe. Where the core is a service, only its account or SYSTEM may own the pipe: anybody else who
/// made one with this name is left at once. Without the service, the core is a program of the user's, and its pipe is
/// opened as any other.
///
/// Has to be called inside a Tokio runtime.
pub fn open_core_pipe(name: &str, service: &str) -> io::Result<NamedPipeClient> {
    let Some(mut sid) = service_sid(service)? else { return ClientOptions::new().open(name) };
    // SAFETY: Windows filled in a whole SID, and `sid` lives through the call.
    let core = unsafe { sid_text(sid.pointer()) }?;
    let pipe = open_pipe(name)?;
    check_owner(&pipe, &core)?;
    Ok(pipe)
}

/// Opens a pipe to read and write, without asking for the right to add an end to it, which the core's pipe and the
/// guardian's don't give. Tokio's client asks for "all of writing", which stands for that right too. Windows 11 let it in all the same,
/// but we ask only for what the list gives, so that we don't lean on that. It doesn't look at whose pipe it is: the
/// window uses [`open_core_pipe`].
///
/// Has to be called inside a Tokio runtime.
pub fn open_pipe(name: &str) -> io::Result<NamedPipeClient> {
    // As Tokio does: whoever owns the pipe may learn who we are, but not act as us.
    let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
    let name = HSTRING::from(name);
    // SAFETY: the name lives through the call.
    let handle = unsafe { CreateFileW(&name, text::CLIENT_ACCESS, Default::default(), None, OPEN_EXISTING, flags, None) }
        .step("opening a pipe")?;
    // SAFETY: just opened, and nobody else has it.
    let handle = unsafe { own(handle) };
    // SAFETY: a pipe's client end, opened for overlapped use, that we give away.
    unsafe { NamedPipeClient::from_raw_handle(handle.into_raw_handle()) }
}

fn check_owner(pipe: &NamedPipeClient, core: &str) -> io::Result<()> {
    let (mut owner, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
    // SAFETY: the pipe is open, and Windows writes to two variables of ours.
    unsafe {
        let (owner, what) = (Some(&raw mut owner), OWNER_SECURITY_INFORMATION);
        GetSecurityInfo(raw(pipe), SE_KERNEL_OBJECT, what, owner, None, None, None, Some(&raw mut descriptor))
    }
    .ok()
    .step("reading whose pipe this is")?;
    // `owner` points into this.
    let _descriptor = Local(descriptor.0);
    // SAFETY: the call worked, so `owner` is a whole SID, and `_descriptor` keeps it.
    let owner = unsafe { sid_text(owner) }?;
    if owner != core && owner != SYSTEM {
        return Err(refused(format!("the pipe belongs to {owner}, not to the core")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::net::windows::named_pipe::ServerOptions;

    use super::*;
    use crate::pipe::{account, create, window_pipe};

    fn pipe_name(what: &str) -> String {
        format!(r"\\.\pipe\cs-win-test-{what}-{}", std::process::id())
    }

    fn file(what: &str) -> PathBuf {
        std::env::temp_dir().join(format!("cs-win-{what}-{}.txt", std::process::id()))
    }

    #[test]
    fn hashes_as_setup_does() {
        let abc = file("abc");
        fs::write(&abc, "abc").unwrap();
        assert_eq!(sha256(&abc).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        fs::remove_file(&abc).unwrap();
    }

    /// We stand in for the window: our program, and our hash.
    #[tokio::test]
    async fn only_the_listed_window_is_let_in() {
        let name = pipe_name("caller");
        let pipe = window_pipe(&name, true).unwrap();
        let _client = open_pipe(&name).unwrap();
        pipe.connect().await.unwrap();
        let caller = caller(&pipe).unwrap();
        let (us, list) = (std::env::current_exe().unwrap(), file("hashes"));
        let _ = fs::remove_file(&list);
        assert!(caller.check(&us, &list).is_err(), "without a list nobody gets in");

        fs::write(&list, "0000\r\n").unwrap();
        let wrong = caller.check(&us, &list).unwrap_err();
        assert!(wrong.to_string().contains("isn't in the list"), "{wrong}");

        // As PowerShell writes it: capitals, and Windows' line ends.
        fs::write(&list, format!("{}\r\n", sha256(&us).unwrap().to_uppercase())).unwrap();
        caller.check(&us, &list).unwrap();

        // Any other file that is there.
        let other = caller.check(&list, &list).unwrap_err();
        assert!(other.to_string().contains("not our window"), "{other}");

        // Named through a link to its folder, as where Program Files was moved. A junction needs no rights.
        let link = std::env::temp_dir().join(format!("cs-win-link-{}", std::process::id()));
        let mut make = std::process::Command::new("cmd");
        make.args(["/c", "mklink", "/J"]).arg(&link).arg(us.parent().unwrap());
        assert!(make.status().unwrap().success());
        let through = caller.check(&link.join(us.file_name().unwrap()), &list);
        // Only the link goes, not what it points at.
        fs::remove_dir(&link).unwrap();
        through.unwrap();
        fs::remove_file(&list).unwrap();
    }

    /// The service's own list, with some other account as the service. What is left for us is what any signed-in user
    /// gets, by `IU`, or by `BA` where we run as an administrator, as on CI's machine.
    #[tokio::test]
    async fn the_signed_in_user_may_open_the_pipe_but_not_add_an_end() {
        let list = text::window_security("S-1-5-80-1");
        // Without the owner: Windows doesn't let us hand a pipe to an account that isn't ours.
        let list = &list[list.find("D:").unwrap()..];
        let mut first = ServerOptions::new();
        first.first_pipe_instance(true);

        let name = pipe_name("ends");
        let pipe = create(&name, list, &first).unwrap();
        // 5 is "access denied".
        assert_eq!(ServerOptions::new().create(&name).unwrap_err().raw_os_error(), Some(5));
        let _client = open_pipe(&name).unwrap();
        pipe.connect().await.unwrap();

        // With that one bit more we can add an end, so it is the bit that stopped us, and nothing else.
        let name = pipe_name("ends-with-the-bit");
        let _pipe = create(&name, &list.replace("0x12019b", "0x12019f"), &first).unwrap();
        ServerOptions::new().create(&name).unwrap();
    }

    #[tokio::test]
    async fn a_pipe_of_somebody_else_is_refused() {
        let name = pipe_name("owner");
        let _pipe = window_pipe(&name, true).unwrap();
        let client = open_pipe(&name).unwrap();
        check_owner(&client, &account().unwrap()).unwrap();
        let error = check_owner(&client, "S-1-5-80-1").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");

        // Through the whole way in: every Windows has the event log's service, and this pipe isn't its own.
        let _next = window_pipe(&name, false).unwrap();
        let error = open_core_pipe(&name, "EventLog").unwrap_err();
        assert!(error.to_string().contains("not to the core"), "{error}");
    }

    #[tokio::test]
    async fn without_the_service_nothing_is_asked_of_the_pipe() {
        let service = "cs-win-no-such-service";
        assert!(!service_installed(service).unwrap());
        assert_eq!(service_disabled(service).unwrap(), None);
        let_service_see_us(service).unwrap();
        let name = pipe_name("no-service");
        let _pipe = window_pipe(&name, true).unwrap();
        open_core_pipe(&name, service).unwrap();
    }

    /// Every Windows has both. Routing and Remote Access comes disabled, but somebody may have switched it on, so the
    /// registry says what to expect. Both are only read.
    #[test]
    fn a_disabled_service_is_told_from_one_that_is_not() {
        assert_eq!(service_disabled("EventLog").unwrap(), Some(false));
        let key = r"HKLM\SYSTEM\CurrentControlSet\Services\RemoteAccess";
        let said = std::process::Command::new("reg").args(["query", key, "/v", "Start"]).output().unwrap();
        assert!(said.status.success());
        let disabled = String::from_utf8_lossy(&said.stdout).split_whitespace().last() == Some("0x4");
        assert_eq!(service_disabled("RemoteAccess").unwrap(), Some(disabled));
    }

    #[test]
    fn a_service_may_be_let_look() {
        assert!(service_installed("EventLog").unwrap());
        let_service_see_us("EventLog").unwrap();
    }
}
