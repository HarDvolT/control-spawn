//! The job: how much a plugin may use, and the way to end it with everything it started.

use std::io;
use std::os::windows::io::OwnedHandle;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PRIORITY_CLASS,
    JOBOBJECT_BASIC_LIMIT_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOBOBJECTINFOCLASS, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::BELOW_NORMAL_PRIORITY_CLASS;
use windows::core::PCWSTR;

use crate::owned::{Step, own, raw};

/// For the plugin and all it starts together.
const MEMORY: usize = 256 << 20;
const PROCESSES: u32 = 4;
/// Hundredths of a percent of the whole PC, so this is 10%.
const PROCESSOR: u32 = 1_000;

/// Closing the only handle to it ends every process inside, so a crash of ours leaves no plugin behind.
pub struct Job(OwnedHandle);

impl Job {
    /// With all its limits. If Windows refuses one, there is no job, and so no plugin.
    pub fn new() -> io::Result<Self> {
        // SAFETY: no name and default security. A child can't inherit the handle.
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.step("CreateJobObject")?;
        // SAFETY: just made, and nobody else has it.
        let job = Self(unsafe { own(job) });
        // None of the BREAKAWAY flags: nothing a plugin starts can leave.
        let basic = JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                | JOB_OBJECT_LIMIT_JOB_MEMORY
                | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
                | JOB_OBJECT_LIMIT_PRIORITY_CLASS,
            ActiveProcessLimit: PROCESSES,
            PriorityClass: BELOW_NORMAL_PRIORITY_CLASS.0,
            ..Default::default()
        };
        let limits =
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION { BasicLimitInformation: basic, JobMemoryLimit: MEMORY, ..Default::default() };
        job.set(JobObjectExtendedLimitInformation, &limits).step("the limits on memory, processes and priority")?;
        let processor = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 { CpuRate: PROCESSOR },
        };
        job.set(JobObjectCpuRateControlInformation, &processor)
            .step("the limit on the processor (Windows refuses it on some Remote Desktop servers)")?;
        Ok(job)
    }

    fn set<T>(&self, class: JOBOBJECTINFOCLASS, value: &T) -> windows::core::Result<()> {
        // SAFETY: Windows reads as many bytes as `value` has, during the call only, and refuses a size that doesn't fit
        // `class`.
        unsafe { SetInformationJobObject(raw(&self.0), class, (&raw const *value).cast(), size_of::<T>() as u32) }
    }

    /// Only good while `self` lives.
    pub fn handle(&self) -> HANDLE {
        raw(&self.0)
    }

    /// Ends every process inside.
    pub fn end(&self) {
        // If this fails, closing the handle does the same a moment later.
        // SAFETY: the handle is open while `self` lives.
        let _ = unsafe { TerminateJobObject(raw(&self.0), 1) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::JobObjects::QueryInformationJobObject;

    fn read<T: Default>(job: &Job, class: JOBOBJECTINFOCLASS) -> T {
        let mut value = T::default();
        // SAFETY: Windows writes at most as many bytes as `value` has. Both types used here are plain numbers.
        unsafe {
            QueryInformationJobObject(Some(job.handle()), class, (&raw mut value).cast(), size_of::<T>() as u32, None).unwrap();
        }
        value
    }

    #[test]
    fn windows_has_every_limit() {
        let job = Job::new().unwrap();
        let limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = read(&job, JobObjectExtendedLimitInformation);
        assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 4);
        assert_eq!(limits.JobMemoryLimit, 256 * 1024 * 1024);
        assert_eq!(limits.BasicLimitInformation.PriorityClass, BELOW_NORMAL_PRIORITY_CLASS.0);
        let processor: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = read(&job, JobObjectCpuRateControlInformation);
        assert_eq!(processor.ControlFlags, JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP);
        // SAFETY: with a hard cap, this is the field that is filled in.
        assert_eq!(unsafe { processor.Anonymous.CpuRate }, 1_000);
    }
}
