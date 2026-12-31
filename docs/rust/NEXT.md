# What comes next

The short version of the [Rust plan](README.md). Updated 2026-12-31. Change this page with every release.

| | The preview window | The first Rust version (stage 1) |
|---|---|---|
| **What you get** | The new look with your real temperatures, fan speeds, lamps, fryer and router. Today's app keeps running and does the work. The one thing this window changes itself are Yeelight lamps with "LAN Control" switched on, through the first plugin | Your Yeelight lamp runs through the first plugin. Everything else stays as it is, and C# still drives the fans |
| **State** | Home, Devices, Cooling, Lighting and Plugins are there. Cooling only shows temperatures, fan speeds and curves. A Logitech PRO X Superlight 2 shows its battery and speed on the Desk half of Devices, for reading only. The ZLT router can come through a plugin too: press Set up on the Plugins page and type in its address and password. It was tried with a pretend router only. Mi Home lamps and the fryer's readings can come through a plugin as well, once their keys are pasted there. That was tried with pretend devices only. The Lighting page lists the parts whose lights OpenRGB knows, by their own names. A switch there lets the new app set their colours, one look for all of them. That was tried with a pretend OpenRGB only, and it waits as long as the service of today's app runs. Lamps that today's app drives change only on the pretend PC. The other pages say that they come next. GitHub's Windows machine builds it and tries it on today's service with a pretend PC | The Yeelight plugin, the sandbox, and the core that runs plugins and knows who controls a lamp are written and tested, against a pretend lamp. The core comes with the unpacked preview as a normal program. It can also run as a low-rights service, with an unsigned preview installer that only GitHub's Windows machine runs. Still to do: check who the window is and the plugins' signatures, the bridge to today's service, an upgrade on a real Windows 11 |
| **What you test** | Unpack the whole folder and open `ControlSpawn-Preview.exe` beside today's app. Say what looks wrong. If you like, switch on "LAN Control" for one lamp and change it on the Devices page. Compare what it says about your mouse with G HUB. For the router, turn it off in the settings of today's app first, because it lets in one program at a time | An upgrade and a "Go back". One lamp with "LAN Control" switched on |
| **How to go back** | Close it. It installs nothing, and its plugins end with it | "Go back" in the installer |

The window is built at the same time as the plugin part. Rust drives no fan before stage 6, and only after the [live tests](fans.md#live-tests-on-the-owners-pc).

1.0.8, the small C# version with safer fans, is parked since 2026-12-30: the owner wants all work in Rust. Its code is in `main` and passed its live tests on the owner's PC, except a long sleep. Nobody should go back to 1.0.7: after a crash it leaves the fans at their last speed.

**Needed from the owner now:** a look at the preview window, and the merge of each pull request.
