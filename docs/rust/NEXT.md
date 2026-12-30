# What comes next

The short version of the [Rust plan](README.md). Updated 2026-12-30. Change this page with every release.

| | The preview window | The first Rust version (stage 1) |
|---|---|---|
| **What you get** | The new look with your real temperatures, fan speeds, lamps, fryer and router. It only looks: today's app keeps running and does the work | Your Yeelight lamp runs through the first plugin. Everything else stays as it is, and C# still drives the fans |
| **State** | Home, Lighting and Devices are there. Lights and lamps change only on the pretend PC. The other pages say that they come next. GitHub's Windows machine builds it and tries it on today's service with a pretend PC | The Yeelight plugin, the part that runs plugins and the sandbox are written and tested, against a pretend lamp. Still to do: the service, the installer |
| **What you test** | Open it beside today's app and say what looks wrong | An upgrade and a "Go back". One lamp with "LAN Control" switched on |
| **How to go back** | Close it. It installs nothing | "Go back" in the installer |

The window is built at the same time as the plugin part. Rust drives no fan before stage 6, and only after the [live tests](fans.md#live-tests-on-the-owners-pc).

1.0.8, the small C# version with safer fans, is parked since 2026-12-30: the owner wants all work in Rust. Its code is in `main` and passed its live tests on the owner's PC, except a long sleep. Nobody should go back to 1.0.7: after a crash it leaves the fans at their last speed.

**Needed from the owner now:** a look at the preview window, and the merge of each pull request.
