//! What only Windows can do for us. One of the three crates that may use `unsafe`.
//!
//! [`Boxed`] starts a plugin inside an AppContainer and a job, with a pipe that nobody else can
//! open. Windows then keeps it away from files, other programs and pipes, and from the network unless its manifest
//! asks for it. The order of the steps is in `docs/rust/core-and-plugins.md`, section 3.
//!
//! [`hid`] opens the settings channels of USB devices, and [`secret`] locks passwords, both for the core. So do
//! [`service`], for when it runs as a Windows service, and [`window_pipe`], the pipe it has then. Who is at each end of
//! that pipe is checked with [`caller`] and [`open_core_pipe`].
//!
//! [`tcp`], [`Running`] and [`protected`] tell it which program is behind a port, and who could have changed that
//! program.
//!
//! [`guardian_pipe`] makes the pipe between the guardian and the core, and each asks who is at the other end.
//! [`session`] reads what the user's rules go by: the programs, the lock and the time. [`internet`] sends the core's
//! pings and says whether the connection is metered.
//!
//! On other systems the crate is empty.

#[cfg(windows)]
mod boxed;
#[cfg(windows)]
mod container;
#[cfg(windows)]
mod folder;
#[cfg(windows)]
pub mod hid;
#[cfg(windows)]
pub mod internet;
#[cfg(windows)]
mod job;
// Plain text and files, so these two are tested on every system.
#[cfg(any(windows, test))]
mod log;
#[cfg(windows)]
mod owned;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
mod process;
#[cfg(windows)]
pub mod protected;
#[cfg(windows)]
mod running;
#[cfg(windows)]
pub mod secret;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
pub mod session;
#[cfg(windows)]
pub mod tcp;
#[cfg(any(windows, test))]
mod text;
#[cfg(windows)]
mod window;

#[cfg(windows)]
pub use boxed::{Boxed, Process};
#[cfg(windows)]
pub use container::forget;
#[cfg(windows)]
pub use pipe::window_pipe;
#[cfg(windows)]
pub use pipe::{account, client_process, guardian_pipe, guardian_pipe_as, server_process};
#[cfg(windows)]
pub use running::Running;
#[cfg(windows)]
pub use window::{Caller, caller, let_service_see_us, open_core_pipe, open_pipe, service_disabled, service_installed};
