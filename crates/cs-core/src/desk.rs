//! A plugin's question that needs waiting for, on its way to the thread that answers it.

use cs_plugin_host::session::Ask;

pub struct Question {
    /// Both as in [`Order::Answer`](cs_plugin_host::runner::Order::Answer).
    pub run: u64,
    pub id: u64,
    pub ask: Ask,
}
