# Control Spawn 2: the Rust plan

Status: plan, 2026-12-30.
The ground work is written: the shared types and messages, the part that runs plugins (`cs-plugin-host`), the kit for plugin authors (`cs-plugin-sdk`) and the Yeelight plugin.
They work together in tests, against a pretend lamp.
Plugins for WLED strips, Govee and Nanoleaf lights and Shelly plugs are written too, and were only tried against pretend devices.
A plug can only be turned off, never on.
For LIFX bulbs and QMK keyboards only the messages are written, as libraries that nothing uses yet.
The sandbox (`cs-win`) passes its tests on GitHub's Windows machine, with a test program inside it.
The new window (`cs-app`) has all its pages: Home, Devices, Cooling, Lighting, Rules and Plugins, and a page Your PC with each reading over time.
They show what today's service knows.
Cooling only shows: temperatures, fan speeds, modes and curves.
Your PC shows up to an hour, because today's service keeps no more.
On the Lighting page each part of the PC can have a look of its own, tried with a pretend OpenRGB only.
The core checks which program is behind OpenRGB's port before it sends a colour. One that Windows hides is shown but not changed. It refuses what a device would save to its own memory, as far as OpenRGB tells ([the limits](lighting.md#what-fits)). The lights of the PC's memory are shown and left alone until they had a test of their own.
Rules shows pretend rules only, until the core keeps real ones.
The core (`cs-core`) runs the plugins and decides who controls a lamp.
It is a program that the window starts, or a low-rights service set up by an unsigned preview installer that only CI runs.
No real lamp was tried, and nothing in it touches fans.
The part that decides about the fans (`cs-guardian`) is written and was only tried against a pretend chip. Nothing runs it yet.
The same holds for the part of FanGuard that decides (`cs-fanguard`): it has no driver, pipe or program yet.
Both together passed 100,000 days of pretend time with random faults, on a pretend chip.
The part that decides about updates (`cs-updater`) is written, and nothing calls it yet.
`cs migrate` shows what would come over from today's settings, and changes nothing.
The plan moves the app, the services, sensors, fan control and FanGuard from C# to Rust, one stage at a time, with a plugin system for the PC's lights, lamps, the fryer, the router and gear on the desk.
The goal: an app open to everyone, that each person makes fit their own PC and gadgets.

**Fan safety comes first.** Fan control is verified on one board only, the ASUS ROG STRIX B850-F GAMING WIFI, and only in C#. In Rust it counts as unverified until the live tests pass on that PC.

| File | What it holds |
|---|---|
| [NEXT.md](NEXT.md) | **Start here.** What comes next, what the owner tests, how to go back |
| [fans.md](fans.md) | Sensors, fan logic, BIOS handback, live tests L0 to L8 |
| [core-and-plugins.md](core-and-plugins.md) | Services, pipes, who's in control, rules, plugin sandbox, SDK, handover from C# |
| [lighting.md](lighting.md) | The PC's lights as plugins: OpenRGB first, then our own, one driver for each device |
| [first-plugin.md](first-plugin.md) | Write your first plugin, and test it |
| [plugins-for-users.md](plugins-for-users.md) | For people who use the plugins: what each one does, and what to type in |
| [make-a-case.md](make-a-case.md) | Make a picture of your own case for the app, and share it |
| [peripherals.md](peripherals.md) | Mice, keyboards, headsets: what the app draws, USB access, safety, brands in order |
| [other-pcs.md](other-pcs.md) | What works on any PC, readings, verified boards, the picture of the user's PC, plugins from others |
| [app.md](app.md) | UI toolkit, 3D scene, design system, UX rules, budgets |
| [crates-and-ci.md](crates-and-ci.md) | Workspace, crates, `unsafe` rules, CI, installer, updates, release |
| [parity.md](parity.md) | Checklist of everything today's version does, and what we drop |
| [DESIGN-plugins.md](../DESIGN-plugins.md) | The plugin design this builds on. Its [fan rules](../DESIGN-plugins.md#2-fan-safety-the-rules-this-design-cant-break) stay word for word |

## Decisions

1. Everything becomes Rust, fans and FanGuard included. The look is "Night scene". The owner has seen the mockups and likes the look.
2. The UI toolkit is Slint, if the stage 0 spike passes. Tauri 2 is the fallback, and the owner decides that switch.
3. Fans and safety run in a small SYSTEM service. Everything else runs with low rights. Each plugin runs in its own sandbox.
4. Release builds use `panic = "abort"`. A guardian error hands the fans back itself. A guardian panic ends the process at once, and FanGuard hands them back.
5. The BIOS gets the fans back within 1 s after a panic or kill, and within 5 s after a freeze. These are budgets until L4 measures them.
6. Every fan goes to 100% at 90 °C. For GPU hotspot and memory junction the limit is 105 °C. The pump is always at 100%.
7. C# and Rust share the saved BIOS fan values (PR 60's file), the mark that says "we wrote this boot" (PR 61's file `fans-written.json`), and from stage 4 a mutex, so only one of them can drive. If the values are lost while the mark is set, the fans go to 100%.
8. `unsafe` is allowed only in `cs-hw-pawnio`, `cs-hw-adl` and `cs-win`.
9. A change by hand lasts until the user presses Give back, picks a scene, or a rule changes the scene.
10. Only lock, game and night rules may change the fan mode. This is fan rule 9.
11. Screen and sound capture, notifications and the tray live in the app, never in a service.
12. We drop unused old code, the duplicate "Gradient flow" effect and the Prism migration. All six scenes show everywhere.
13. Pull requests go into `main`. The owner merges and releases.
14. **Any PC gets readings, lights, scenes and plugins. Fan control stays off on every board but the verified one.** Another board needs a read-only report, a supervised test by its owner and a reviewed profile. Never automatic.
15. Nobody loses a reading. PCs that Rust can't read yet keep today's C# reader as a read-only helper.
16. The picture can look like the user's PC: a drawn case, their own photo (it stays on the PC), or a shared case file.
17. The Devices page has two halves, Desk and Room. PC parts live in Cooling and Lighting. Home shows only what exists.
18. Plugins never open a USB device. Core does, and checks every message. No plugin sees keys. No firmware updates, ever.
19. Buttons and keys are changed on the device. No key hooks in 2.0.
20. Proposed: the reviewed list of plugins from others opens with 2.0, if its checklist is done.
21. **The PC's lights go through plugins.** Effects, colours and scenes stay in the app. OpenRGB is the first lighting plugin and is optional. Later our own Rust plugin drives the devices it knows, starting with the owner's board, and OpenRGB keeps the rest. One plugin drives a device at a time. Agreed with the owner on 2026-12-30.
22. **One last small C# release, 1.0.8**: fan safety and the secrets folder, nothing else. Everything else the two reviews found is solved in Rust, and writing Rust doesn't wait for it. Agreed with the owner on 2026-12-30. Later that day the owner parked the release: all work goes into Rust. Its code is in `main`.
23. We drive only the fan headers the user confirmed. The BIOS keeps the rest, on the verified board too.
24. Core lets a plugin send OpenRGB lighting messages only, never its other commands.

## Processes

| Process | Rights | Job |
|---|---|---|
| `controlspawn-guardian` | SYSTEM service, keeps the key `ControlSpawn` | Sensors, fans, fan safety. One read-only job, `programs` (which programs run). `client.identify` (is this really our app?) only if core can't check that itself (spike C1) |
| `controlspawn-fanguard` | Child of the guardian, SYSTEM | Hands the fans to the BIOS when the guardian dies or freezes |
| `controlspawn-gpusensors` | Child of the guardian, SYSTEM | Reads AMD GPU sensors through ADL, and NVIDIA's through NVML, so a driver fault can't stop the fans |
| `controlspawn-readings` | Child of the guardian, SYSTEM, only on PCs Rust can't read fully yet | Today's C# reader, with no fan write in it ([why](other-pcs.md#2-the-hole-in-the-first-plan-readings)) |
| `controlspawn-core` | Low-rights service `ControlSpawnCore` | Devices, scenes, rules, who's in control, light effects, history, plugins, app pipe |
| `controlspawn` | The signed-in user, no admin | Window, tray, widgets, notifications, screen and sound capture |
| One per plugin | AppContainer, 256 MB, 10% CPU, 4 processes at most | One brand or protocol |
| OpenRGB, optional | Its own background service (spike C4) | RGB hardware, unchanged program. Reached only through the OpenRGB plugin |

## Stages

Stage 0 has two halves side by side: the C# release 1.0.8, and the Rust ground work. Each stage from 1 on is a release too, except 5, which only runs on test builds. A stage is **released** when its exit gate and the ones before it are met. Its code can be written earlier. Fans have [their own release checklist](fans.md#4-test-plan), and lamps, desk gear and other people's plugins never hold it up. 4b, 4c, 4d and 5b may run beside the stages after them. "Go back" is the installer's return to the `previous` folder.

| Stage | What ships | Exit gate | Rollback |
|---|---|---|---|
| **0. Ground work** | C# 1.0.8: safer fans and a locked secrets folder ([list](fans.md#what-c-still-needs-in-stage-0)). Workspace, CI, contracts, unsigned installer built in CI. Spikes: Slint, sandbox (S1), rights (C1), memory (S4), PawnIO read | CI green on Windows and Linux. The 1.0.8 list is done, or what is left is written down as a known gap. Every jump to 100% is read back. Reading back every normal write waits for Rust. L0 passed after a restart, Fast Startup and sleep. Toolkit chosen, with SignPath's answer about its licence. S1 passed, or its fallback chosen. PawnIO read matches C# once | **Not 1.0.7**: its handback after a crash does nothing. Uninstall and restart the PC, and the BIOS has the fans until a fixed version |
| **1. Plugin host, Yeelight** | `ControlSpawnCore` service, plugin host, Yeelight plugin. Installer with `previous` folder and Go back | Upgrade test C2, also once on real Windows 11. A real lamp works. Killing core or the plugin doesn't touch the fans | Setting `yeelight: builtin`, or Go back |
| **2. Mi Home, fryer, router** | Two more plugins, secrets moved. New secrets go to both stores until stage 4 | C3 (secrets), with Go back. The fryer starts only after the confirmation. Lamps, fryer and router work for a week | The same setting per plugin. Old secrets stay in place |
| **3. The new app** | Rust app over today's pipe. Search that runs commands, ten-second undo. First start shows the readings and sets up the lights. The WPF app stays for one release | Budgets in app.md. Narrator and keyboard. Stage 3 rows in parity.md | Start the WPF app |
| **4. Core** | Scenes, sentence rules with "go back when it ends", Who's in control with Give back, light effects, the OpenRGB plugin, history (90 days or 50 MB), backup file, Plugins page, Xiaomi sign-in, signed updater. C# shrinks to a guardian | S3, S5, C4 and C5. No light flicker in 1 h. Settings survive upgrade and Go back. Fan rule tests pass | Go back, with settings exported in today's format |
| **4b. Your own plugins** | Plugins loaded from a folder | S1 passed on the owner's PC, sandbox tests | Switch local plugins off |
| **4c. Desk gear** | Logitech plugin, the Desk half, USB access through core. Lights of other gear through OpenRGB | S2, then H1 to H6 on the owner's mouse. No plugin sees a key | Switch the plugin off. "Put back" restores the mouse |
| **4d. Our own board lights** | A Rust plugin for the owner's ASUS board and its light connectors. OpenRGB keeps RAM and the graphics card | S2, then [R1 to R4](lighting.md#8-tests) | "Driven by: OpenRGB" for that device |
| **5. Sensors, read only** | Nothing for users. On test builds, Rust sensors run beside C# to compare. They drive nothing. 5a: the owner's PC. 5b: volunteers with Intel, NVIDIA and other boards | 5a: L1 and L2. 5b: three PCs for each [hardware family](other-pcs.md#2-the-hole-in-the-first-plan-readings), or that family stays on the C# reader | Stop the comparison |
| **6. Fans** | Rust guardian and FanGuard, guided fan test at first start on the verified board. Other PCs: readings only, no fan control, no reading lost | Before release, on a test build only the owner has: L3 to L8, one week of normal use included | One script points `ControlSpawn` back at the C# guardian, then a PC restart. Tested before L3 |
| **7. Release 2.0** | C# removed, or only the read-only readings helper left. The picture of the PC in all three ways. The plugin list, if ready | Every parity row done or dropped by the owner. No [owner-specific default](other-pcs.md#6-home-shows-only-what-exists) left. A start with no hardware shows zero devices. Signed build, if a certificate was granted | Uninstall, then the last 1.x installer |

Code signing: apply to SignPath Foundation first, then buy a certificate if that fails. Do it before the first public 2.0 build.

## How the work is done

All code, Windows builds and automatic tests run on GitHub's runners: `windows-2025` and Linux. The owner's PC is used only for live hardware tests, with the owner present for anything that drives fans.

The cloud can't test:
- PawnIO
- Fans
- AMD GPU sensors
- RAM, GPU and case lights, through OpenRGB or our own plugin
- Real lamps, the fryer and the router on the home network
- Sleep and wake on real hardware
- Frame rate on the owner's GPU
- Mice, keyboards and headsets
- Any other PC: Intel, NVIDIA, other boards and laptops need volunteers

## What is known

- Today's behaviour and limits, read from the code at 67c4c74.
- In 1.0.7, FanGuard's handback after a crash writes nothing. This is from source, not seen on the PC. PR 60 and PR 61 fix it and were merged on 2026-12-30. Neither is live-tested or released, and 1.0.8 adds a few more fixes.
- Two reviews on 2026-12-30, by a fresh Claude and by Astra 6.3, read the app and this plan. What held up against the code is in the files above.
- The Home look can be drawn in Slint 1.19 on Linux, on the CPU.
- The owner's mouse is the Logitech PRO X Superlight 2. Its settings protocol is known, and an open libratbag change was tested on that model by others.
- OpenRGB switched off two keyboard detectors because they broke Redragon keyboards. So we send nothing to the owner's keyboard before we know the exact model.
- A sandboxed program can't reach another program on the same PC by default. So core makes the connection for the OpenRGB plugin.
- RAM lights need administrator rights, which no plugin gets. They stay with OpenRGB.
- The licences we checked allow the plan. This is not legal advice.

## What is unproven

- Everything about Rust on the real hardware: PawnIO, fan writes, sensors, bus sharing with OpenRGB.
- Starting a sandboxed plugin from a low-rights service (S1). There is a fallback, without community plugins.
- Slint's memory, frame rate and text on Windows.
- Everything on PCs other than the owner's.
- Opening a USB device from a low-rights service (S2).
- What the owner's Redragon keyboard and headset can do.
- BIOS fan values after Fast Startup and sleep (L2).
- What today's app does when the PC wakes. From the code, FanGuard may stop a healthy service (L0).
- Why the lamps drop out. We have a [likely cause](parity.md#dropped), not a proven one.
- Light writes and sensor reads from two programs on one bus without flicker (S5).
- OpenRGB as its own service (C4). Smooth light frames through a sandboxed plugin while a game runs (S3).
- Our own plugin driving the board's lights while OpenRGB drives the rest (R1 to R4).
- Signing in to Xiaomi in the browser (C5).
- Free code signing for a project that uses Slint's royalty-free licence.

## Open questions for the owner

1. When can live test L0 run, on the 1.0.8 build? It needs a restart, a Fast Startup and a sleep, with a short test after each. Later, L3 to L7 need about 3 hours at the PC.
2. If the BIOS values are ever lost, the app uses 100% fans until a restart. Is that fine?
3. Is Fast Startup on? Does the PC sleep, or only shut down?
4. Do you play on FACEIT or anything else with strict anti-cheat? It may block PawnIO.
5. Is the home network set to Private in Windows? On Public, sandboxed plugins can't find lamps.
6. Can "LAN Control" be switched on for one bulb? Stage 1 can't be tested on a real lamp without it.
7. Is it fine to install OpenRGB as its own background service, for people who choose the OpenRGB plugin?
8. Who keeps the plugin and update signing keys, and where?
9. If Slint fails its test, web screens (Tauri) or a plainer look in Rust?
10. The mockups have 6 widget kinds, today's app has 11. Which of the rest do you use?
11. Which languages come first?
12. Which Redragon keyboard and headset are they? We need the model on the label, the USB number, and how the headset is plugged in ([how to find them](peripherals.md#9-redragon)).
13. Is G HUB installed, and do you want to keep it? Both programs would change the mouse.
14. Open the list of plugins from others with 2.0? It needs at least two people who can review and block.
15. Do you know people with an Intel or NVIDIA PC, a laptop or another board who would run a read-only test build?
