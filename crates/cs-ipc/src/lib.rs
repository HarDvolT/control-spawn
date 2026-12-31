//! How the parts of Control Spawn talk: one JSON object per line, over a named pipe.
//!
//! This crate only turns bytes into messages and back. Opening pipes, and checking who is on the other end,
//! is the job of `cs-win`.

pub mod app;
pub mod core;
pub mod guardian;
pub mod history;
pub mod line;
pub mod rpc;
