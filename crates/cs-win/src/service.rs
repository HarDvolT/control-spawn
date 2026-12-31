//! Running as a Windows service: what Windows expects to hear from one, and a file for what it would print.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::windows::io::IntoRawHandle;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
use windows_service::service::{ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle};
use windows_service::{define_windows_service, service_dispatcher};

use crate::owned::Step;

/// How long Windows may wait for the next word while we start or stop.
const PENDING: Duration = Duration::from_secs(30);

type Work = Box<dyn FnOnce(Service) -> io::Result<()> + Send>;

/// Windows calls the entry with nothing of ours, so the work waits here.
static WORK: Mutex<Option<(&'static str, Work)>> = Mutex::new(None);

/// The work's side of the service.
pub struct Service {
    status: ServiceStatusHandle,
    stop: watch::Receiver<bool>,
}

impl Service {
    /// Tells Windows that we are up. Whoever starts the service waits for this.
    pub fn running(&self) -> io::Result<()> {
        report(self.status, ServiceState::Running, 0)
    }

    /// Done when Windows wants us to end.
    pub async fn stopped(&mut self) {
        // An error means that nobody can tell us any more, and then ending is right too.
        let _ = self.stop.wait_for(|stop| *stop).await;
        // Only to be polite. We end either way.
        let _ = report(self.status, ServiceState::StopPending, 0);
    }
}

/// Runs `work` as the service `name`, and returns when it has stopped. Fails at once when Windows didn't start us as a
/// service. When `work` fails, Windows hears that the service failed, and its recovery settings decide what next.
pub fn run(name: &'static str, work: impl FnOnce(Service) -> io::Result<()> + Send + 'static) -> io::Result<()> {
    *WORK.lock().unwrap_or_else(PoisonError::into_inner) = Some((name, Box::new(work)));
    service_dispatcher::start(name, entry).map_err(io::Error::other).step("starting as a service")
}

define_windows_service!(entry, serve);

fn serve(_: Vec<OsString>) {
    let Some((name, work)) = WORK.lock().unwrap_or_else(PoisonError::into_inner).take() else { return };
    if let Err(error) = host(name, work) {
        eprintln!("{error}");
    }
}

fn host(name: &str, work: Work) -> io::Result<()> {
    let (tell, told) = watch::channel(false);
    let handler = move |control: ServiceControl| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            tell.send_replace(true);
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let status = service_control_handler::register(name, handler).map_err(io::Error::other).step("the service's handler")?;
    report(status, ServiceState::StartPending, 0)?;
    let done = work(Service { status, stop: told });
    // Printed before the last report: after it, Windows may end us at any moment.
    if let Err(error) = &done {
        eprintln!("{error}");
    }
    report(status, ServiceState::Stopped, u32::from(done.is_err()))
}

fn report(status: ServiceStatusHandle, state: ServiceState, failed: u32) -> io::Result<()> {
    let pending = matches!(state, ServiceState::StartPending | ServiceState::StopPending);
    let accepts = match state {
        ServiceState::Running => ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        _ => ServiceControlAccept::empty(),
    };
    let news = ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accepts,
        exit_code: if failed == 0 { ServiceExitCode::Win32(0) } else { ServiceExitCode::ServiceSpecific(failed) },
        checkpoint: 0,
        wait_hint: if pending { PENDING } else { Duration::ZERO },
        process_id: None,
    };
    status.set_service_status(news).map_err(io::Error::other).step("telling Windows how the service is")
}

/// A service has no screen. From here on, what we print goes to this file. The one from the start before is kept, with
/// the ending `.old`.
pub fn print_to(file: &Path) -> io::Result<()> {
    // There may be none yet, or somebody is reading it. Neither is a reason not to start.
    let _ = fs::rename(file, file.with_extension("old"));
    // Never closed: it is in use until the process ends.
    let handle = HANDLE(File::create(file)?.into_raw_handle());
    for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: an open handle that stays open as long as the process does.
        unsafe { SetStdHandle(which, handle) }.step("SetStdHandle")?;
    }
    Ok(())
}
