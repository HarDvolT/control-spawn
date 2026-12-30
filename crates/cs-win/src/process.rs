//! Starts the program in its box.

use std::io::{self, PipeWriter};
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::OwnedHandle;
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0};
use windows::Win32::Security::{SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, STARTUPINFOW, UpdateProcThreadAttribute, WaitForSingleObject,
};
use windows::core::{HSTRING, PWSTR};

use crate::container::{Container, Known};
use crate::job::Job;
use crate::owned::{Step, own, raw};

/// `SE_GROUP_ENABLED`, which the `windows` crate has with a sign.
const ENABLED: u32 = 4;

/// What a program needs to start in its box.
pub struct Start<'a> {
    pub program: &'a Path,
    /// Where it starts. It has to be able to read this.
    pub folder: &'a Path,
    pub container: &'a Container,
    pub permissions: &'a [Known],
    pub job: &'a Job,
    /// From [`crate::text::environment`].
    pub environment: &'a [u16],
}

impl Start<'_> {
    /// It is in the job and in its box before its first instruction. What it prints goes to `log`, the only handle of
    /// ours it gets.
    pub fn run(self, log: PipeWriter) -> io::Result<Child> {
        let mut allowed: Vec<_> =
            self.permissions.iter().map(|known| SID_AND_ATTRIBUTES { Sid: known.sid(), Attributes: ENABLED }).collect();
        let security = SECURITY_CAPABILITIES {
            AppContainerSid: self.container.sid(),
            Capabilities: if allowed.is_empty() { std::ptr::null_mut() } else { allowed.as_mut_ptr() },
            CapabilityCount: allowed.len() as u32,
            Reserved: 0,
        };
        let (jobs, inherited) = ([self.job.handle()], [raw(&log)]);
        // Only a handle that can be inherited may be on the list. Until `log` is dropped at the end, another program that
        // the host starts in the same moment could get it too. All it could do is write to this log.
        // SAFETY: `log` is open.
        unsafe { SetHandleInformation(raw(&log), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }.step("SetHandleInformation")?;

        let mut attributes = Attributes::new(3)?;
        // The SIDs that `security` points at live in `self`, and the list in `allowed`, until the end of this function.
        attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, std::slice::from_ref(&security)).step("the AppContainer")?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs).step("the job")?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &inherited).step("the log")?;
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                // The size of the long struct: that is how Windows knows there are attributes.
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdOutput: inherited[0],
                hStdError: inherited[0],
                ..Default::default()
            },
            lpAttributeList: attributes.list(),
        };

        // In quotes, or a space in "Program Files" would cut it in two and give the plugin arguments. Windows may write
        // to this one.
        let quote = u16::from(b'"');
        let mut command: Vec<u16> = [quote].into_iter().chain(self.program.as_os_str().encode_wide()).chain([quote, 0]).collect();
        let (program, folder) = (HSTRING::from(self.program), HSTRING::from(self.folder));
        let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW;
        let mut made = PROCESS_INFORMATION::default();
        // SAFETY: all texts end in a zero, and the environment in two. `startup` is the long struct, as `cb` and the flag
        // say. What its attributes point at is alive: `security`, `allowed`, `jobs`, `inherited` and all of `self`.
        unsafe {
            CreateProcessW(
                &program,
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                true,
                flags,
                Some(self.environment.as_ptr().cast()),
                &folder,
                (&raw const startup).cast(),
                &raw mut made,
            )
        }
        .step("CreateProcess")?;
        // SAFETY: both were just made for us, and nobody else closes them. We have no use for the thread.
        let (process, _thread) = unsafe { (own(made.hProcess), own(made.hThread)) };
        Ok(Child { process, id: made.dwProcessId })
    }
}

/// The extra settings of CreateProcess. Windows keeps only pointers to the values, so they have to outlive this: `'a`.
struct Attributes<'a> {
    /// `usize`, because Windows keeps pointers in it.
    memory: Vec<usize>,
    values: PhantomData<&'a ()>,
}

impl<'a> Attributes<'a> {
    fn new(count: u32) -> io::Result<Self> {
        let mut bytes = 0;
        // This one always "fails": it only tells how much room it wants.
        // SAFETY: without a list, Windows writes nothing but the size.
        let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &raw mut bytes) };
        let mut memory = vec![0_usize; bytes.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(memory.as_mut_ptr().cast());
        // SAFETY: the memory is as big as Windows asked for.
        unsafe { InitializeProcThreadAttributeList(Some(list), count, None, &raw mut bytes) }
            .step("InitializeProcThreadAttributeList")?;
        // Only now, because a list that wasn't made may not be deleted.
        Ok(Self { memory, values: PhantomData })
    }

    fn set<T>(&mut self, what: u32, value: &'a [T]) -> windows::core::Result<()> {
        // SAFETY: the list is ready, and `value` stays where it is for longer than the list.
        unsafe {
            let (at, size) = (value.as_ptr().cast(), size_of_val(value));
            UpdateProcThreadAttribute(self.list(), 0, what as usize, Some(at), size, None, None)
        }
    }

    /// Only good while `self` lives.
    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        LPPROC_THREAD_ATTRIBUTE_LIST(self.memory.as_mut_ptr().cast())
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: `new` made the list, and its memory goes only after this.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

pub struct Child {
    process: OwnedHandle,
    pub id: u32,
}

impl Child {
    /// True once it has ended.
    pub fn wait(&self, longest: Duration) -> bool {
        let longest = longest.as_millis().try_into().unwrap_or(u32::MAX - 1);
        // SAFETY: the handle is open while `self` lives.
        unsafe { WaitForSingleObject(raw(&self.process), longest) == WAIT_OBJECT_0 }
    }

    /// Only means something once it has ended.
    pub fn exit_code(&self) -> io::Result<u32> {
        let mut code = 0;
        // SAFETY: the handle is open, and Windows writes a number to a variable of ours.
        unsafe { GetExitCodeProcess(raw(&self.process), &raw mut code) }.step("GetExitCodeProcess")?;
        Ok(code)
    }
}
