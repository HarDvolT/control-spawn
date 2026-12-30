# What comes next

The short version of the [Rust plan](README.md). Updated 2026-12-30. Change this page with every release.

| | 1.0.8, the last small C# version | The first Rust version (stage 1) |
|---|---|---|
| **What you get** | Safer fans: they go back to the BIOS after a crash, and sleep doesn't upset them. Lamp and router passwords stay locked during an install | Your Yeelight lamp runs through the first plugin. Everything else stays as it is, and C# still drives the fans |
| **State** | Crash fix merged, the rest waits in [PR 63](https://github.com/HarDvolT/control-spawn/pull/63). Nothing tested on the real PC yet | The Yeelight plugin and the part that runs plugins are written and work against a pretend lamp. Still to do: the sandbox, the service, the installer. No fan or screen code yet |
| **What you test** | About 30 minutes at the PC. A crash test after a restart, after Fast Startup and after sleep, then one sleep and wake | An upgrade and a "Go back". One lamp with "LAN Control" switched on |
| **It ships when** | Those tests pass, and you say yes | 1.0.8 is out, its own tests pass, and you say yes |
| **How to go back** | Uninstall and restart the PC. The BIOS has the fans, and there is no fan control until a fixed version. Never go back to 1.0.7: after a crash it leaves the fans at their last speed | "Go back" in the installer brings 1.0.8 back |

The two are worked on at the same time. Rust drives no fan before stage 6, and only after the [live tests](fans.md#live-tests-on-the-owners-pc).

**Needed from the owner now:** a time for the 1.0.8 tests, and the merge of each pull request.
