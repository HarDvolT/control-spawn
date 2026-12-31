//! The plugin's own pipe, the guardian's, and who is at the other end of one.

use std::io;

use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::Cryptography::ProcessPrng;
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::HSTRING;

use crate::container::Container;
use crate::owned::{Local, Step, own, raw, sid_text};
use crate::text;

/// Makes the pipe and gives its name. Only `account` and the plugin can open it, only once, and only from this PC.
/// Has to be called inside a Tokio runtime.
pub fn make(account: &str, plugin: &Container) -> io::Result<(String, NamedPipeServer)> {
    let mut random = [0; 16];
    // SAFETY: Windows fills our own bytes.
    unsafe { ProcessPrng(&mut random) }.ok().step("ProcessPrng")?;
    let name = text::pipe_name(random);
    let pipe = create(&name, &text::pipe_security(account, &plugin.text()?))?;
    Ok((name, pipe))
}

/// The guardian's pipe. Only SYSTEM and `core`, the SID of the core's service in text form, can open it, only once, and
/// only from this PC. Has to be called inside a Tokio runtime.
pub fn guardian_pipe(name: &str, core: &str) -> io::Result<NamedPipeServer> {
    create(name, &text::guardian_security(core))
}

fn create(name: &str, who: &str) -> io::Result<NamedPipeServer> {
    let who = HSTRING::from(who);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the text lives through the call, and Windows writes a pointer to a variable of ours.
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(&who, SDDL_REVISION_1, &raw mut descriptor, None) }
        .step("the pipe's security")?;
    let descriptor = Local(descriptor.0);
    let mut security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let mut options = ServerOptions::new();
    // "First" makes it fail if somebody else already has a pipe with this name.
    options.first_pipe_instance(true).reject_remote_clients(true).max_instances(1);
    // SAFETY: a filled in SECURITY_ATTRIBUTES. It and the descriptor live through the call, and Windows keeps a copy.
    let pipe = unsafe { options.create_with_security_attributes_raw(name, (&raw mut security).cast()) };
    pipe.step("CreateNamedPipe")
}

/// The one who opened the pipe has to be the process we started. Another program of the same user could get past the
/// pipe's list. The caller holds the process open, so its number can't belong to a newer one.
pub fn check_client(pipe: &NamedPipeServer, expected: u32) -> io::Result<()> {
    let client = client_process(pipe)?;
    if client != expected {
        let what = format!("process {client} opened the plugin's pipe, but the plugin is process {expected}");
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, what));
    }
    Ok(())
}

/// The number of the process that opened this end.
pub fn client_process(pipe: &NamedPipeServer) -> io::Result<u32> {
    let mut client = 0;
    // SAFETY: the pipe is open, and Windows writes a number to a variable of ours.
    unsafe { GetNamedPipeClientProcessId(raw(pipe), &raw mut client) }.step("GetNamedPipeClientProcessId")?;
    Ok(client)
}

/// The number of the process that made the pipe we opened.
pub fn server_process(pipe: &NamedPipeClient) -> io::Result<u32> {
    let mut server = 0;
    // SAFETY: the pipe is open, and Windows writes a number to a variable of ours.
    unsafe { GetNamedPipeServerProcessId(raw(pipe), &raw mut server) }.step("GetNamedPipeServerProcessId")?;
    Ok(server)
}

/// The account we run as, as a SID in text form.
pub fn account() -> io::Result<String> {
    /// The struct points at the SID, which Windows puts right behind it.
    #[repr(C)]
    struct Answer {
        user: TOKEN_USER,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut token = Default::default();
    // SAFETY: the first handle always means this process, and Windows writes the second to a variable of ours.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }.step("OpenProcessToken")?;
    // SAFETY: just opened, and nobody else has it.
    let token = unsafe { own(token) };
    let mut answer = Answer { user: TOKEN_USER::default(), sid: [0; _] };
    let mut used = 0;
    let room = size_of::<Answer>() as u32;
    // SAFETY: `answer` has the right alignment and is as big as we say. The longest SID fits.
    unsafe { GetTokenInformation(raw(&token), TokenUser, Some((&raw mut answer).cast()), room, &raw mut used) }
        .step("GetTokenInformation")?;
    // SAFETY: the pointer goes into `answer`, which hasn't moved and lives until we return.
    unsafe { sid_text(answer.user.User.Sid) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::container::forget;
    use tokio::net::windows::named_pipe::ClientOptions;

    /// This test is the wrong process: the same user, so the pipe's list lets it in, but not the plugin.
    #[tokio::test]
    async fn only_the_right_process_and_only_one() {
        let id = "com.controlspawn.test-pipe".parse().unwrap();
        let (name, pipe) = make(&account().unwrap(), &Container::new(&id).unwrap()).unwrap();
        let _client = ClientOptions::new().open(&name).unwrap();
        pipe.connect().await.unwrap();
        check_client(&pipe, std::process::id()).unwrap();
        let error = check_client(&pipe, 4).unwrap_err();
        assert!(error.to_string().contains("but the plugin is process 4"), "{error}");
        let second = ClientOptions::new().open(&name).unwrap_err();
        assert_eq!(second.raw_os_error(), Some(231), "should be busy: {second}");
        assert!(ServerOptions::new().create(&name).is_err(), "nobody can add a second end for a program to fall for");
        forget(&id).unwrap();
    }

    fn test_name(what: &str) -> String {
        format!(r"\\.\pipe\controlspawn-guardian-test-{what}-{}", std::process::id())
    }

    /// We stand in for the core: our account where its service's SID goes.
    #[tokio::test]
    async fn the_guardians_pipe_has_one_end_and_says_who_is_at_each() {
        let name = test_name("one");
        let pipe = guardian_pipe(&name, &account().unwrap()).unwrap();
        assert!(guardian_pipe(&name, &account().unwrap()).is_err(), "the name is taken");
        for _ in 0..2 {
            let client = ClientOptions::new().open(&name).unwrap();
            pipe.connect().await.unwrap();
            assert_eq!(client_process(&pipe).unwrap(), std::process::id());
            assert_eq!(server_process(&client).unwrap(), std::process::id());
            assert_eq!(ClientOptions::new().open(&name).unwrap_err().raw_os_error(), Some(231), "one at a time");
            drop(client);
            pipe.disconnect().unwrap();
        }
    }

    /// Also not us, who made it: we are neither SYSTEM nor that service.
    #[tokio::test]
    async fn nobody_but_system_and_the_core_opens_the_guardians_pipe() {
        let name = test_name("other");
        let _pipe = guardian_pipe(&name, "S-1-5-80-1-2-3-4-5").unwrap();
        let error = ClientOptions::new().open(&name).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5), "should be refused: {error}");
    }
}
