//! The plugin's side of its pipe: what the host sends, through the kit plugin authors use. The pipe is one in memory.

#![no_main]

use cs_ipc::line::MAX_LINE;
use cs_ipc::rpc::Message;
use cs_plugin_sdk::prelude::*;
use cs_plugin_sdk::{Broken, serve};
use libfuzzer_sys::fuzz_target;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Does nothing and says nothing by itself, so every line that comes out is an answer.
struct Quiet;

impl Plugin for Quiet {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn discover(&mut self, _host: &Host) -> Result<()> {
        Ok(())
    }

    async fn light(&mut self, _host: &Host, _device: &str, _set: LightSet) -> Result<()> {
        Ok(())
    }
}

fuzz_target!(|data: &[u8]| {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().expect("a runtime");
    runtime.block_on(async {
        let (app, plugin) = tokio::io::duplex(1 << 20);
        let (mut reader, mut writer) = tokio::io::split(app);
        let say = async move {
            // The plugin may stop before it has read everything.
            let _ = writer.write_all(data).await;
            let _ = writer.shutdown().await;
        };
        let hear = async {
            let mut said = Vec::new();
            reader.read_to_end(&mut said).await.map(|_| said)
        };
        let ((), end, said) = tokio::join!(say, serve(Quiet, plugin), hear);
        if let Err(broken) = end {
            assert!(matches!(broken, Broken::Unreadable(_)), "{broken}");
        }
        let said = said.expect("a pipe in memory can be read");
        for line in said.split_inclusive(|b| *b == b'\n') {
            assert!(line.len() <= MAX_LINE + 1);
            let Some((&b'\n', text)) = line.split_last() else { panic!("a line has to end") };
            let text = std::str::from_utf8(text).expect("a plugin sends text");
            assert!(matches!(Message::parse(text), Ok(Message::Reply { .. })), "{text}");
        }
    });
});
