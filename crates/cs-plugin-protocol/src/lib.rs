//! What a plugin and the host say to each other.
//!
//! The list of methods is closed. There is no method for a fan, a curve, a scene or a safety limit, so a plugin
//! can't ask for one: see the fan rules in `docs/DESIGN-plugins.md`, section 2.

pub mod manifest;
pub mod messages;

/// Rises only when an old plugin could no longer talk to the host.
pub const PROTOCOL_VERSION: u32 = 1;

/// Numbers from `docs/DESIGN-plugins.md`, section 5.4.
pub mod limits {
    use std::time::Duration;

    pub const REQUESTS_PER_SECOND: u32 = 20;
    /// For the program of `local.service` alone, because colours go this way: 60 times a second to a few devices.
    pub const SERVICE_REQUESTS_PER_SECOND: u32 = 600;
    pub const REQUESTS_IN_FLIGHT: usize = 16;
    /// Notifications have no reply, so they had no limit. A log line in a tight loop would otherwise keep us busy.
    pub const NOTIFICATIONS_PER_SECOND: u32 = 100;
    pub const DEVICES: usize = 256;
    /// In bytes. More than any key or session has.
    pub const LONGEST_SECRET: usize = 4096;
    pub const REPLY_WITHIN: Duration = Duration::from_secs(5);
    pub const DISCOVER_WITHIN: Duration = Duration::from_secs(30);
    pub const START_WITHIN: Duration = Duration::from_secs(10);
    pub const STOP_WITHIN: Duration = Duration::from_secs(5);
    pub const PING_EVERY: Duration = Duration::from_secs(5);
    pub const MISSED_PINGS: u32 = 3;
}

/// Our own error codes, beside the standard ones in `cs_ipc::rpc::code`.
pub mod code {
    pub const OFFLINE: i64 = -32001;
    pub const NEEDS_SETUP: i64 = -32002;
    pub const NOT_ALLOWED: i64 = -32003;
    pub const NEEDS_CONFIRMATION: i64 = -32004;
}
