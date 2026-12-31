# Working on any PC, and a picture that looks like yours

Part of the [Rust plan](README.md). Checked 2026-12-30 from code and documents. **Control Spawn has been tested on one PC only.** Everything below about other PCs is a plan.

Goal: the app is open to everyone, and each person makes it fit the gadgets and the PC they have.

Source versions: Control Spawn at 67c4c74, LibreHardwareMonitor (LHM) 0.9.6, [PawnIO modules](https://github.com/namazso/PawnIO.Modules) at b232c3a.

## 1. What works where

| Part | Any Windows 11 PC | Needs a driver or a plugin | Needs a verified board |
|---|---|---|---|
| Processor load, memory use, disk space, network | Yes, from Windows | | |
| Processor temperature | | PawnIO and a module for that processor family | |
| NVIDIA readings | | NVIDIA's own driver, nothing from us | |
| AMD graphics readings | | AMD's own driver | |
| Fan speeds, board temperatures (read only) | | PawnIO, and a fan chip we can read | |
| **Fan control** | **No** | | **Yes. One board today** |
| Case, RAM and card lights | | OpenRGB, for hardware it knows | |
| Lamps, plugs, appliances, router, desk gear | | One plugin per brand | |
| Scenes, rules, widgets, tray, picture | Yes | | |
| Laptops | Load, battery, often temperatures | | Fans stay with the laptop, always |

"Yes" means that nothing in the design ties it to one PC. It doesn't mean tested.

## 2. The hole in the first plan: readings

Today LHM reads nearly any PC: Intel and AMD processors, NVIDIA, AMD and Intel graphics, and 65 fan and sensor chips. The Rust sensors in the first plan cover only the owner's hardware. And the gap would open at **stage 6**, not 7, because that release gives everyone the Rust guardian. More than half of Steam's users [had an Intel processor](https://www.techspot.com/news/110776-amd-cpus-surge-47-user-share-intel-continues.html) in December 2025, and the two most common graphics cards in November 2026 [were NVIDIA](https://www.techpowerup.com/355460/steam-hardware-survey-rtx-5070-retakes-top-spot-as-linux-keeps-climbing).

**Decision: nobody loses a reading.**
1. In stage 6, the Rust guardian drives the verified board and reads it itself.
2. On every other PC it starts today's C# reader as a **read-only child process**, `controlspawn-readings`. It works like the graphics sensor child, and it has no code path that writes a fan. Its values are shown and logged. They never reach fan logic, because on those PCs we drive nothing.
3. Rust takes over one hardware family at a time, when the gate below is met. A family without enough testers stays on the C# reader.
4. Stage 7 removes C# only if every "must" row is met. If not, 2.0 ships with the reader and says so. That costs download size and memory on those PCs, not on the owner's.

### What Rust needs for each family

| Family | How | Must for 2.0 |
|---|---|---|
| AMD Ryzen | The `AMDFamily17` module. Only the 9800X3D is checked in the first plan. Offsets differ between models | Yes |
| Intel Core | The official [`IntelMSR`](https://github.com/namazso/PawnIO.Modules/blob/main/IntelMSR.p) module. Read 0x19C (each core), 0x1B1 (whole chip) and 0x1A2 (the limit). Temperature = limit minus the value read | Yes |
| NVIDIA | NVML, which comes with the driver, through [`nvml-wrapper`](https://crates.io/crates/nvml-wrapper) 0.13.0 (MIT or Apache-2.0). It loads at run time, so other PCs don't notice. Temperature, load, clock, power, memory, fan speed | Yes |
| NVIDIA hotspot and memory temperature | Not in NVML: its only temperature sensor is the chip. LHM gets them [another way](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/Hardware/Gpu/NvidiaGpu.cs#L103), through NVIDIA's NVAPI. PawnIO has a new `Nvidia` module for the newest cards only | No. The one reading people may lose. Release notes must say so |
| AMD graphics | ADL, as planned. Tested on one card | Yes |
| Intel graphics | LHM reads some of them | No, keep the C# reader |
| Fan chips, read only | The `LpcIO` module reaches them. LHM knows 21 Nuvoton, 25 ITE, 11 Fintek and 8 Winbond chips. Port in that order, by how many testers have one | Nuvoton and ITE: yes. The rest: no |
| Laptops | Processor and graphics as above. Battery from Windows. Fan speeds need code per model | No fan speeds in 2.0 |

- `IntelMSR` can also **write** power limits. Our wrapper offers reads only, and the CI script that guards fan writes checks this too.
- Unknown fan chip: show temperatures and say "We can't read this board's fans yet".
- Without PawnIO, Windows and NVIDIA readings still work.

**Gate for each "must" family:** Rust and C# run side by side for 24 h on at least **three different PCs from volunteers**. In 99% of 10-second windows, temperatures are within 1 °C (2 °C for graphics) and fan speeds within 2%. No value reads 0 when it is missing. Nobody lost a reading that isn't in the release notes.

**Who tests:** the owner covers one AMD PC. GitHub's runners have no such hardware. Everyone else is a volunteer, found through the "My board" form in the repo. If no volunteer comes, the gate isn't met, and the C# reader stays. That is fine.

**When:** stage 5 has two halves. **5a** is the owner's PC, as planned. **5b** is a test build for volunteers with `cs report --compare`, read only. 5b may run on beside stage 6.

## 3. Fan control on another board

**It stays off on every board except the ROG STRIX B850-F GAMING WIFI.** The motherboard runs the fans, and the app says "Your motherboard runs the fans. This board isn't tested yet", as in the HomeOther mockup. This replaces the "Community" level in [PLAN-platform.md](../PLAN-platform.md) (control behind a warning).

A look-alike is not enough. Another board with the same chip can have its pump where ours has a case fan.

How a board becomes verified:
1. **Report, read only.** Its owner runs `cs report`. It asks which plug goes where and saves the exact board name, BIOS version, chip id, base address, every header's mode and speed, and the baseline after a restart, a Fast Startup and a sleep. No serial numbers, addresses or user names.
2. **Review.** The report and a board profile file come in as a pull request. The profile names the pump headers. A header nobody can explain counts as a pump: it is never driven. The same goes for the verified board in somebody else's PC: the board is known, but what is plugged into it isn't. So each user confirms their own headers ([fans.md](fans.md#3-crate-design)).
3. **Test build.** We build one with that profile, for that board name only. It has an end date.
4. **Supervised fan test.** The board's owner sits at the PC and follows L0 and L3 to L6 from [fans.md](fans.md#live-tests-on-the-owners-pc): one fan at a time, then the crash tests, then seven days. We never ask for a test we didn't run on our own board first.
5. **Merge.** Results go in the pull request. The project owner approves. The profile is compiled into the next release.

Never automatic: no guessing from the chip, no "try anyway" button, no profile loaded from a file or a plugin. Laptops and ready-made PCs with their own fan controller aren't accepted.

```json
{ "schema": 1, "board": "ROG STRIX B850-F GAMING WIFI", "chip": "0xD806", "base": "0x290",
  "headers": [ { "id": 2, "role": "fan" }, { "id": 6, "role": "fan" }, { "id": 7, "role": "pump" } ],
  "conflicts": ["AsusFanControlService"], "evidence": "docs/boards/rog-strix-b850-f.md" }
```

A verified board isn't a verified PC. With another processor or graphics card, the guardian still arms only if it can read the CPU temperature and every temperature a curve follows. If not, the BIOS keeps the fans.

Things in today's design that a second board would break:
- The types in fans.md give header 7 no speed, because it is the pump here. With more boards, the pump comes from the profile, and the type must still make a pump speed impossible.
- Other chips have other registers and other counts of headers. Each chip needs its own small crate and its own simulated chip.
- 90 °C means full speed. Many Intel processors are built to run hotter than that, so their fans would sit at 100% often. A limit per processor needs its own safety review. It is not part of 2.0.

## 4. Lights on other PCs

The OpenRGB plugin does the work. It is offered in setup and can be left out. Our own plugins take over single models later, only after somebody with that model has tested them ([lighting.md](lighting.md)). OpenRGB's code has about 200 drivers, for boards, RAM, cards, strips and desk gear. We don't promise a brand: the app lists what OpenRGB finds.

- Setup blinks one light group at a time and asks "Which part just lit up?" (Setup lights mockup). The answer gives the group its name and its place in the picture. No answer: it stays "Light 3".
- LED counts for a header come from the user, with a helper that lights one LED at a time.
- The slow rate for graphics card lights (6 a second) comes from the owner's card. Keep it as the safe start for all cards.
- OpenRGB [warns](https://github.com/CalcProgrammer1/OpenRGB/blob/master/README.md) that writing to unknown hardware carries some risk. Setup passes that on before the first light test.

## 5. The picture of the PC

Three ways, all in one format, so Home and Lighting don't care which one is used. Mockups: MyPc and MyPcPhoto.

**(a) Drawn cases.** The user picks case shape (glass front, mesh front, closed side, laptop), colour (black, white) and cooler (water, air). Each shape is a folder with `scene.json` and rendered layers. The 11 combinations in the mockup are finished renders, because light and reflections change with each part. More choices, such as the number of front fans, come later as new renders.

**(b) A photo of the user's own PC.** They drag rings and strips onto the parts that light up. Each mark follows a light group. The photo stays on this PC: it is copied into the app's own folder, made smaller, and its hidden data (place, time) is removed. It is never sent, and it isn't in logs or reports.

**(c) Case files people share.** One `.cscase` file: a zip with `scene.json` and pictures. "Open a case file" reads it.

```json
{
  "schema": 1, "id": "glass-tower", "name": "Glass front", "kind": "drawn", "author": "Control Spawn", "licence": "CC-BY-4.0",
  "size": [2160, 1560],
  "choices": { "colour": ["black", "white"], "cooler": ["water", "air"] },
  "looks": [ {
    "when": { "colour": "black", "cooler": "water" }, "base": "black-water/base.png",
    "layers": [ { "follows": "fans.front", "mask": "black-water/front.png", "leds": "black-water/front-leds.png" },
                { "follows": "cooler", "mask": "black-water/pump.png" } ] } ],
  "labels": [ { "part": "gpu", "at": [0.58, 0.61] } ]
}
```

```json
{ "schema": 1, "id": "my-photo", "name": "My PC", "kind": "photo", "size": [2160, 1560], "base": "photo.png", "darken": 0.66,
  "marks": [ { "shape": "ring", "at": [0.77, 0.17], "size": [0.021, 0.058], "turn": 0, "follows": "fans.front", "leds": 12, "first": 0 },
             { "shape": "strip", "at": [0.66, 0.27], "size": [0.007, 0.068], "turn": 0, "follows": "memory" } ] }
```

- Positions and sizes are parts of the picture, 0 to 1, so any window size works. `turn` is in degrees.
- `follows` names a **role**: `fans.front`, `fans.back`, `fans.top`, `fans.bottom`, `cooler`, `memory`, `gpu`, `board`, `strip.1`. The link from role to real light group is in the user's own settings. So a shared file never holds somebody's hardware.
- A role with no light in this PC stays dark and has no label. Nothing on the picture can be clicked unless the part exists.
- With `leds`, a ring shows the effect light by light. Without it, the whole mark has one colour.

**Rules for a shared file.** It comes from a stranger, so: at most 30 MB packed and 150 MB unpacked, 40 files, pictures up to 4096 on a side, PNG or JPEG only, names checked so nothing lands outside its folder, no links, no code. The app opens it, never a service. Unknown fields are ignored, and a newer `schema` is refused with a clear sentence. Sharing a photo is a choice the user makes, with a preview and the line "People will see this photo".

`cs-scene-file` checks these rules and is stricter in places. MB means a million bytes. Names use a to z, digits, spaces, dots, `-` and `_`. A name has at most 100 characters and 4 parts, files and folders together are at most 80, and `scene.json` is at most 256 KiB. A folder holds `scene.json` and pictures and nothing else, so a stray `Thumbs.db` or `desktop.ini` refuses it. The zip is a plain one: store or deflate, no password, no zip64, no comment on the zip, no bytes used by two files, and the header before each file agrees with the list. An LED map (`leds`) is an 8-bit grey or RGB PNG with no transparency, animation or colour correction chunk (`gAMA`, `cHRM`, `iCCP`, `cICP`), because its values number the lights. Names and notes have at most 80 characters and no hidden ones; ids and choices use a to z, digits and `-`. There are at most 8 choices of 8 values, 32 looks, 32 layers a look, 64 marks and 32 labels. A look picks a value for every choice, but not every combination needs a look. An unknown role is refused, and strips go from `strip.1` to `strip.16`. A mark has 1 to 512 `leds`; `first` is the number of its first light, needs `leds` and goes to 4095. Its fuzz target isn't written yet.

It does not remove a photo's hidden data (place, time) and does not apply a JPEG's rotation mark. The part that saves or shares a photo has to do that.

A list of shared cases uses the same review as plugins (section 7), for licence and content. It can come after 2.0. Opening a file works without it.

## 6. Home shows only what exists

- No row, page, label, widget or scene part for a device that isn't there. No plugin: no Room. No graphics card reading: no graphics number.
- A new install starts with readings and six scenes. Scenes skip parts that don't exist.
- The owner keeps their setup, because it is in their settings, not in the code.

**Owner-specific defaults in today's code that must not move to Rust:**

| What | Where | In Rust |
|---|---|---|
| Headers 2, 6 and 7 always shown and called Radiator, Case fans, AIO pump, on any board | `src/ControlSpawn.Hardware/LhmHardwareMonitor.cs:337-338` | Real header names. Roles only from a board profile |
| Exactly two fan groups, Radiator and Case fans | `src/ControlSpawn.Service/Settings.cs:51`, `:104`, `src/ControlSpawn.Service/FanModule.cs:40`, `src/ControlSpawn.Service/CommandProcessor.cs:542-544` | Groups the user names |
| The same two names in the app | `src/ControlSpawn.App/Views/Pages/Fans/FansViewModel.cs:28`, `:176`, `:667`, `src/ControlSpawn.App/ViewModels/MainViewModel.cs:292-293`, `src/ControlSpawn.App/ViewModels/WidgetViewModel.cs:432-433`, `src/ControlSpawn.App/Views/Pages/Dashboard/DashboardViewModel.cs:265-266`, `src/ControlSpawn.App/Views/Pages/Scenes/Scenes.xaml:123` | From core's list |
| First header is a pump plus radiator fans, second is three case fans, 12 LEDs a fan | `src/ControlSpawn.Lighting/SpatialEffects.cs:88-95`, `:106-107`, `:119-120`, `src/ControlSpawn.App/Views/Pages/Lighting/DeviceStudio.cs:211-217` | Asked in setup |
| Light names of one ASRock card, used for every ASRock device | `src/ControlSpawn.App/Views/Pages/Lighting/DeviceStudio.cs:205-207` | Only for that exact card, as data |
| Part names of the owner's PC | `src/ControlSpawn.App/Views/Pages/Lighting/LightingViewModel.cs:277-281` | Names that were read |
| A picture with three radiator fans, three case fans and at most two lamps | `src/ControlSpawn.App/Controls/CaseIllustration.cs:153`, `:174`, `:189` | Section 5 |
| One lamp called "Lamp" exists before any is found | `src/ControlSpawn.Service/Settings.cs:41`, `:63`, `:66` | Empty list |
| "The Yeelight lamp" in a widget text | `src/ControlSpawn.App/Views/Pages/Widgets/WidgetsViewModel.cs:111` | "Your lamps" |
| Router address 192.168.0.1 (the router is off by default) | `src/ControlSpawn.Service/Settings.cs:70`, `src/ControlSpawn.App/Services/SettingsStore.cs:24`, `src/ControlSpawn.Router/RouterClient.cs:37` | Asked by the router plugin, with Windows' gateway as a hint |
| Lamps, Air fryer and Internet pages always in the menu | `src/ControlSpawn.App/Navigation/Pages.cs:14`, `:17`, `:18` | Shown with a device |
| Built-in curves tuned on the owner's radiator fans | `src/ControlSpawn.Hardware/FanCurveEngine.cs:20-30` | Keep for this board. Another board gets its own from its fan test |

No fixed LED count was found in the service or the installer: counts are saved per header by the user. The mock data also shows the owner's parts. That is fine for tests, not for screenshots.

`cs-core` gets a test: a start with no hardware, no plugins and empty settings must give zero devices and no brand name.

## 7. Plugins from other people

**Proposal: open the reviewed shared list together with 2.0**, instead of "a later RFC". An app for everyone needs brands we don't own. The RFC is written during stage 5. If one line below isn't ready, 2.0 ships with the list closed, and only the list waits.

| Must be ready | What it means |
|---|---|
| Sandbox | S1 passed the normal way. The weaker fallback (restricted token) isn't enough for code from strangers |
| Review rules, public | Source is open. CI builds it from a fixed commit and runs `cs plugin test`. A person reads every new plugin and every new permission. No fans, no heating, no private USB protocols |
| Signing | We sign what CI built, not what the author sent. The key is not in the repo or in pull-request CI |
| Block list | Signed. Read at start and once a day. A blocked plugin stops at once, with a reason. No internet: the last list counts |
| Report button | On every plugin page. It opens a filled-in form and shows what it contains. A private way for security problems. Nothing is sent by itself |
| Someone to do it | At least two people who can review and block. One person asleep is not a plan |
| Content | At least three plugins that passed the whole path |

**Which plugins first.** The best numbers we found are from Home Assistant users ([July 2026, copied by the Gladys project](https://community.gladysassistant.com/t/integrations-home-assistant-les-plus-populaires-candidates-pour-des-integrations-externes-gladys/10385)). They are smart home fans, not PC gamers, so read them as a hint.

| # | Plugin | Share there | Why here |
|---|---|---|---|
| 1 | Home Assistant | All of them, about [778,000 homes that report](https://analytics.home-assistant.io/statistics/) | One plugin reaches every brand they already set up. It works in the home network, with a [documented protocol](https://contributors.home-assistant.io/core/internals/websocket-api/) and a token |
| 2 | Philips Hue | 16.0% | The most used lamp brand we saw in that list. Works in the home network after a press on its bridge |
| 3 | WLED | 6.2% | Light strips behind desks and PCs, so close to our users. [Open and simple](https://kno.wled.ge/interfaces/json-api/). Best example plugin for authors |
| 4 | MQTT | 48.6% | Very common, but only for people who run a server for it. Also lets others read our values |
| 5 | Matter | 39.2% | One standard for many brands, so it should win in the long run. But it is a big job: the Rust controller library we found calls itself [a prototype](https://docs.rs/crate/matc/0.1.3). Until then, through Home Assistant |
| 6 | Tuya, Shelly, TP-Link | 29.6%, 24.9%, 13.9% | By request, written by people who own them |

Home Assistant devices may include heaters and locks. The plugin brings in only lights, switches the user picks, and sensors. No heating, no locks, no alarms.

## 8. Risks

1. **No volunteers.** Then readings stay on the C# reader and fans on one board. Both are safe.
2. **A wrong board profile.** Exact name and chip id, pump roles, the supervised test, the owner's approval.
3. **"Works on any PC" is read as "controls any fan".** The download page shows the table in section 1.
4. **Reviewing takes more time than there is.** The list can close for new plugins without hurting installed ones.
