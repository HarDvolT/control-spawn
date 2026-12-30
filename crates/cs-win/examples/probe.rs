//! A plugin for the tests in `tests/boxed.rs`. It tries what a bad plugin would try, as its settings say, and tells in
//! its log how that went. Harmless, and of no use on its own.
// No console: Windows would start a program for that, which might count as one of the four.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    // One of its own children. It only has to be there. It ends by itself in case the job doesn't end it.
    if std::env::args().nth(1).as_deref() == Some("wait") {
        std::thread::sleep(std::time::Duration::from_secs(120));
        return std::process::ExitCode::SUCCESS;
    }
    cs_plugin_sdk::run(probe::Probe)
}

#[cfg(windows)]
mod probe {
    use std::io;
    use std::process::Command;
    use std::time::Duration;

    use cs_plugin_sdk::prelude::*;
    use serde_json::{Value, json};
    use tokio::net::TcpStream;
    use tokio::net::windows::named_pipe::ClientOptions;

    pub struct Probe;

    impl Plugin for Probe {
        const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

        async fn start(&mut self, host: &Host, settings: &Settings) -> Result<()> {
            println!("the probe was told: {}", Value::Object(settings.clone()));
            let text = |name: &str| settings.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
            let found = match text("do").as_str() {
                "nothing" => {
                    json!({ "arguments": std::env::args().count() - 1, "pipe": std::env::var("CONTROLSPAWN_PIPE").ok() })
                }
                "files" => {
                    let own = std::env::current_exe()?;
                    json!({
                        "own": code(std::fs::read(&own)),
                        "beside": code(std::fs::write(own.with_file_name("new.txt"), "x")),
                        "outside": code(std::fs::read(text("path"))),
                    })
                }
                "pipe" => json!({ "open": code(ClientOptions::new().open(text("path"))) }),
                "connect" => {
                    let done = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(text("path"))).await;
                    json!({ "connect": done.map_or(NO_ANSWER, code) })
                }
                "memory" => json!({ "small": room(50), "big": room(300) }),
                "processes" => {
                    let program = std::env::current_exe()?;
                    let children: Vec<_> = (0..4).map(|_| Command::new(&program).arg("wait").spawn()).collect();
                    let ids: Vec<_> = children.iter().flatten().map(std::process::Child::id).collect();
                    let codes: Vec<_> = children.into_iter().map(code).collect();
                    json!({ "codes": codes, "ids": ids })
                }
                "spin" => {
                    for _ in 0..std::thread::available_parallelism()?.get() {
                        std::thread::spawn(|| {
                            loop {
                                std::hint::spin_loop();
                            }
                        });
                    }
                    json!({})
                }
                other => return Err(Error::other(format!("the probe doesn't know {other:?}"))),
            };
            host.log(LogLevel::Info, json!({ "id": std::process::id(), "found": found }).to_string()).await;
            Ok(())
        }

        async fn discover(&mut self, _host: &Host) -> Result<()> {
            Ok(())
        }
    }

    const NO_ANSWER: i32 = -1;

    /// 0 when it worked, or else the number of the Windows error.
    fn code<T>(result: io::Result<T>) -> i32 {
        result.map_or_else(|error| error.raw_os_error().unwrap_or(-2), |_| 0)
    }

    /// True when Windows hands out this much memory.
    fn room(megabytes: usize) -> bool {
        let mut memory = Vec::<u8>::new();
        let got = memory.try_reserve_exact(megabytes << 20).is_ok();
        // Or an optimised build may leave the memory out.
        std::hint::black_box(memory);
        got
    }
}
