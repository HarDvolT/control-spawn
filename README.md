<div align="center">

<img src="docs/screenshots/logo.png" width="96" alt="Control Spawn logo">

# Control Spawn

**One Windows control centre for your gaming PC and the room around it.**
Fans, case RGB, Mi Home lamps, the air fryer and the 5G router, in one app.
It replaces ASUS Armoury Crate and Corsair iCUE.

[![Version](https://img.shields.io/badge/version-1.0.8-FF4D1A)](https://github.com/HarDvolT/control-spawn/releases/latest)
[![Platform](https://img.shields.io/badge/Windows%2011-x64-0078D4)](#requirements)
[![.NET](https://img.shields.io/badge/.NET-10-512BD4)](https://dotnet.microsoft.com/)
[![Licence](https://img.shields.io/badge/licence-MPL--2.0-brightgreen)](LICENSE)
[![CI](https://github.com/HarDvolT/control-spawn/actions/workflows/ci.yml/badge.svg)](https://github.com/HarDvolT/control-spawn/actions/workflows/ci.yml)

### [⬇ Download ControlSpawnSetup.exe](https://github.com/HarDvolT/control-spawn/releases/latest)

</div>

<p align="center">
  <img src="docs/screenshots/dashboard.png" alt="Dashboard: scenes, CPU and GPU, lighting, fans, lamps, internet and air fryer">
</p>

> **Early project.** It was built on one PC, an ASUS ROG STRIX B850-F, and that's the only board with fan control today. On any other board, the app reads sensors and leaves your fans to the BIOS. Some labels, such as "Radiator", still assume that PC. [Help get your board verified](CONTRIBUTING.md).

---

## Contents

- [What it does](#what-it-does)
- [Screenshots](#screenshots)
- [Install](#install)
- [Requirements](#requirements)
- [How it works](#how-it-works)
- [Safety](#safety)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Third-party software](#third-party-software)
- [Contributing](#contributing)
- [Licence](#licence)

## What it does

| | |
|---|---|
| **Fans** | Silent, Standard, Turbo and Full modes, or your own curves. Live RPM for the radiator, case fans and AIO pump. |
| **Case lighting** | Effects across every fan and strip through OpenRGB, laid out the way the fans sit in the case. Lighting can follow CPU or GPU temperature. |
| **Lamps** | Yeelight / Mi Home colour bulbs. Turn them on and off, set colour and white, or let them follow the PC lighting. |
| **Air fryer** | Careli MAF10A. Pick a preset or set time and temperature, start, pause, resume and stop. Change time and temperature while it cooks. Keeps a list of recent cooks. |
| **Internet** | Signal of the ZLT 5G router (RSRP, SINR, band), ping and speed, with a plain verdict. |
| **Monitor** | CPU, GPU, memory and drive sensors in one place. |
| **Scenes** | Gaming, Work, Night and Movie set lighting and fans together in one click. |
| **Desktop widgets** | Small always-on-top cards for CPU, GPU, fans, lighting, lamps, the modem and more. |
| **Tray** | Closing the window keeps it in the tray. The background service keeps running with no window open. |

## Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/fans.png" alt="Fans page"><p align="center"><b>Fans</b></p></td>
    <td width="50%"><img src="docs/screenshots/lighting.png" alt="Lighting page"><p align="center"><b>Lighting</b></p></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/lamps.png" alt="Lamps page"><p align="center"><b>Lamps</b></p></td>
    <td width="50%"><img src="docs/screenshots/air-fryer.png" alt="Air fryer page"><p align="center"><b>Air fryer</b></p></td>
  </tr>
  <tr>
    <td colspan="2"><img src="docs/screenshots/monitor.png" alt="Monitor page"><p align="center"><b>Monitor</b></p></td>
  </tr>
</table>

## Install

1. Download **`ControlSpawnSetup.exe`** from the [latest release](https://github.com/HarDvolT/control-spawn/releases/latest).
2. Run it and accept the administrator prompt.
3. If Armoury Crate or iCUE services are found, the installer offers to stop and disable them so they don't fight over the fans and lights. They are not uninstalled, and uninstalling Control Spawn puts them back the way they were.
4. Pick whether Control Spawn opens in the tray when you sign in. The background service always starts with Windows.
5. Open **Devices** in the app to add your lamps and air fryer (sign in with your Xiaomi account, or paste a token).

> [!TIP]
> In your BIOS, turn off **Download & Install ARMOURY CRATE app**, or Windows will put the ASUS software back.

To uninstall, use **Settings → Apps → Installed apps → Control Spawn**.

## Requirements

- Windows 11, 64-bit, desktop edition.
- Administrator rights to install (the service reads sensors and drives fans).
- Microsoft Visual C++ Runtime x64 for case lighting. Most gaming PCs already have it. The installer tells you if it's missing: [vc_redist.x64.exe](https://aka.ms/vs/17/release/vc_redist.x64.exe).
- Nothing else. .NET, OpenRGB and the PawnIO driver come in the installer.

> [!NOTE]
> Control Spawn was built for and tested on one PC: an ASUS ROG STRIX B850-F with a Ryzen 7 9800X3D and an RX 9070 XT, two Yeelight bulbs, a Careli air fryer and a ZLT 5G router. Fans and RGB on other boards work through LibreHardwareMonitor and OpenRGB, but haven't been tested. See [docs/HARDWARE.md](docs/HARDWARE.md).

## How it works

```
 ┌──────────────────────────┐        named pipe         ┌───────────────────────────┐
 │  Control Spawn app       │  ◄── state, 1 per sec ──  │  Hardware service         │
 │  window, tray, widgets   │  ── commands ──────────►  │  runs at boot, as admin   │
 │  (per user, no admin)    │    \\.\pipe\controlspawn  │                           │
 └──────────────────────────┘                           │  fans, sensors   ─ LibreHardwareMonitor + PawnIO
                                                        │  case RGB        ─ OpenRGB (TCP 6742)
                                                        │  lamps, fryer    ─ Mi Home / Yeelight on the LAN
                                                        │  router          ─ ZLT web API (read only)
                                                        └───────────────────────────┘
```

Only the service talks to hardware, so admin rights live in one place. The app and widgets just show what the service sends and pass your clicks back. Fans, lighting and automations keep running when the window is closed or nobody is signed in.

What Windows shows:

| Part | Task Manager name | File | Services tab |
|---|---|---|---|
| App | Control Spawn | `ControlSpawn.exe` | |
| Background service | Control Spawn Hardware Service | `ControlSpawn.Service.exe` | `ControlSpawn` (Control Spawn Hardware Service) |
| Fan watchdog, started by the service | Control Spawn Fan Guard | `ControlSpawn.FanGuard.exe` | |
| Case RGB server | OpenRGB | `OpenRGB.exe` (bundled, unmodified) | |

Versions before 1.0.3 used the Prism name for their exes, service key and folders. Setup moves those installs to `C:\Program Files\Control Spawn` and `C:\ProgramData\Control Spawn`, keeps your settings and removes the old folders.

## Safety

- Fan control only runs on verified boards. On other boards, the app never writes to your fans.
- The AIO pump always runs at 100%. It can't be changed from the app.
- If the CPU or GPU reaches 90 °C, or the sensors fail three times in a row, every fan goes to 100%.
- No fan setting goes below its minimum.
- If the service stops, fan control goes back to the BIOS. Before its first fan write after each PC start, the service saves the BIOS fan settings. If the service hangs or is killed, the Fan Guard, a separate small process, writes those settings back and reads them back to check. This crash path is new and not yet tested on a real PC.
- The air fryer asks before it starts or resumes, and won't start while it's offline or already cooking.
- The router is only read, never changed. Passwords and tokens are stored with Windows DPAPI.

## Build from source

You need the [.NET 10 SDK](https://dotnet.microsoft.com/download/dotnet/10.0).

```powershell
dotnet build ControlSpawn.sln -c Debug
dotnet test ControlSpawn.sln -c Debug
```

Run the service with fake hardware, then start the app and it connects to it:

```powershell
src\ControlSpawn.Service\bin\Debug\net10.0-windows\ControlSpawn.Service.exe --mock --console
```

Build the installer (needs [Inno Setup 6](https://jrsoftware.org/isinfo.php)). It downloads OpenRGB and PawnIO, checks their hashes against `build/dependencies.json`, and writes `build/out/ControlSpawnSetup.exe`:

```powershell
powershell -ExecutionPolicy Bypass -File build\publish.ps1
```

## Project layout

| Folder | What's in it |
|---|---|
| `src/ControlSpawn.Core` | Shared models and the pipe contract between app and service |
| `src/ControlSpawn.Hardware` | Sensors and fan control (LibreHardwareMonitor) |
| `src/ControlSpawn.Lighting` | OpenRGB client, effects, sensor lighting, Mi Home and Yeelight |
| `src/ControlSpawn.Router` | ZLT 5G router client |
| `src/ControlSpawn.Service` | Background service, lighting loop, automations, air fryer (`ControlSpawn.Service.exe`) |
| `src/ControlSpawn.FanGuard` | Fan watchdog the service starts as a child process; hands the fans to the BIOS if the service dies (`ControlSpawn.FanGuard.exe`) |
| `src/ControlSpawn.App` | WPF app, tray and desktop widgets (`ControlSpawn.exe`) |
| `tests/` | xUnit tests, plus an offscreen renderer for app pages |
| `installer/`, `build/` | Inno Setup installer and the publish script |
| `docs/` | Design language, hardware notes, architecture |

## Third-party software

The installer bundles, unmodified:

- **[OpenRGB 1.1](https://codeberg.org/OpenRGB/OpenRGB/releases/tag/release_1.1)**, GPL-2.0. Its licence files ship with it.
- **[PawnIO 2.2.0](https://github.com/namazso/PawnIO.Setup/releases/tag/2.2.0)**, the signed driver LibreHardwareMonitor uses for sensors and fans. It is shared with other apps, so uninstalling Control Spawn leaves it in place.

Full notices: [installer/THIRD-PARTY-NOTICES.txt](installer/THIRD-PARTY-NOTICES.txt).

## Contributing

Help is welcome, and you don't need special hardware. See [CONTRIBUTING.md](CONTRIBUTING.md). Please report security problems privately, as [SECURITY.md](SECURITY.md) explains.

## Licence

Control Spawn is licensed under the [Mozilla Public License 2.0](LICENSE). Bundled components keep their own licences.

Not affiliated with ASUS, Corsair, Xiaomi, Yeelight, Careli or ZLT.
