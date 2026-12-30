# Lights of the PC as plugins

Part of the [Rust plan](README.md). Asked for by the owner on 2026-12-30: PC lighting hardware goes through plugins, OpenRGB first, our own Rust plugin later, both side by side.

**Built so far:** the plugin finds the lights that OpenRGB knows, and the app shows them. The core has the connection and lets only questions through ([how](../../plugins/openrgb/README.md)). It doesn't check yet which program is behind the port: the preview's core has no right to see that, and it sends nothing but questions. Colours, frames, effects and everything below about them aren't built. OpenRGB facts were read in its [source](https://gitlab.com/CalcProgrammer1/OpenRGB) at 04aeccb. **Spike** = only a test on a real PC can say.

## 1. Who does what

| Part | Job |
|---|---|
| Core, with `cs-lighting` | Effects, colours, scenes, layers, lights that show a temperature, the light map, frame timing, who's in control |
| A lighting plugin | Finds devices, says which lights they have, and puts finished colours on them |
| The app | The picture, the controls and setup. No plugin draws a screen |

So a scene or an effect never knows which plugin drives a light. Switching plugins keeps every scene.

| Plugin | Covers | Stage |
|---|---|---|
| **OpenRGB** (`plugins/openrgb`) | Everything OpenRGB knows: board, RAM, graphics card, strips, desk gear. For everybody, the owner included | 4 |
| **ASUS board lights** (`plugins/asus-board`) | The board and its light connectors, over USB. On the owner's PC that is every case fan, the radiator fans and the pump fan | 4d |
| Other makers | Only with a tester who owns the device | After 2.0 |

Without a lighting plugin the app still works: temperatures, fans, scenes for lamps, rules. The Lighting page then says "No lighting plugin yet" with one button to add it.

## 2. What a lighting plugin declares

`zones@1`, the same capability that desk gear uses ([peripherals.md](peripherals.md#4-what-the-app-can-draw)). It replaces the `leds@1` that [DESIGN-plugins.md](../DESIGN-plugins.md#7-led-frames) left open, and it moves from stage 4c to stage 4.

```rust
// `part` and `zones` exist, in contracts/zones@1.schema.json. `live` comes with the frames.
pub struct ZonesSpec { pub part: PartKind, pub zones: Vec<Zone>, pub live: Option<Live> } // live: takes frames
pub enum PartKind { Board, Memory, GraphicsCard, Cooler, Strip, Case, Keyboard, Mouse, Mousepad, Headset, Other }
pub struct Live { pub max_fps: u8, pub settle_ms: u16, pub skip_same: bool, pub bus: Option<SharedBus> }
pub enum SharedBus { Gpu, Smbus } // sensors read on it too, so core takes turns
```

- Board, memory, graphics card, cooler, strip and case go to **Lighting**. The rest goes to **Desk**. The user can move a device, and that choice is kept.
- `Live` carries what `DeviceFramePacer` knows today: 60 frames a second for the board, 30 for RAM, 6 for the graphics card with 120 ms of rest. A plugin can ask for less than core's limit for that part, never for more.
- A connector with no fixed number of lights says so, and the app asks for the count, as today.

## 3. The frame channel

Colours don't travel as JSON. Each lighting plugin gets a second private pipe, one way, from core to the plugin.

```text
u32 length | u16 device | u16 first light | u32 frame number | then 3 bytes (R, G, B) for each light
```

- Made and locked like the plugin's own pipe. It can carry colours and nothing else.
- **The newest frame wins.** Core never queues: if the pipe is full, it drops the older frame. The plugin draws only the last one it has read.
- Limits: 1,024 lights for a device, 4,096 for a plugin, 60 frames a second.
- Core paces and takes turns with the sensors, as today, because a memory or graphics card read in the middle of a light write made the lights flicker.
- Nothing changes: nothing is sent, except one repeat every 2 s (10 s for the graphics card), as today.

The platform plan guessed at shared memory. The owner's PC has about 100 lights, so 60 frames a second is under 25 KB a second. A pipe should carry that easily, and it is simpler to lock. **Spike S3** measures it. Shared memory stays the second choice.

## 4. The OpenRGB plugin

OpenRGB stays a separate, unchanged program with its own background service ([why](core-and-plugins.md#openrgb)). Our plugin is a small translator between core and OpenRGB. The code is our own, from OpenRGB's protocol document, because OpenRGB is GPL.

**Catch: a boxed plugin can't call a program on the same PC.** Windows [blocks this by default](https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/windows-firewall/troubleshooting-uwp-firewall) for sandboxed apps. The switch that allows it is [described as a debugging aid](https://learn.microsoft.com/en-us/windows/win32/api/netfw/nf-netfw-networkisolationsetappcontainerconfig), and it isn't limited to one port.

So core opens the connection and passes the bytes through:
1. The manifest asks for `"local.service": "openrgb"`. That name is fixed in core's code, with one address: 127.0.0.1, port 6742. Official plugins only.
2. Core checks that the program behind the port is the OpenRGB we installed. Any other program on the port gets nothing.
3. **Core lets through lighting messages only.** It reads the header of each message (kind, device, size) and refuses a kind that isn't on the list, a device that isn't there, or a size that doesn't fit the device. The list is what today's client sends: say hello, list devices, set the size of a light connector, switch to direct colours, choose a mode, set colours. OpenRGB can do much more over the same port, such as change its settings, save into a chip, load profiles, list the PC's buses and talk to its own plugins. All of that is refused.

If that turns out too slow, core builds the colour messages itself from the finished frame, and the plugin keeps the rest. S3 tests both. The sandbox stays closed either way: we don't use Windows' switch.

**Optional.** The installer offers OpenRGB as a choice, already ticked. Finding lights is OpenRGB's job, so we can't know beforehand if a PC needs it. If it finds none, setup says so and offers to remove it. Adding or removing it later asks for Windows' permission once, because it installs or removes a service. Removing the plugin removes the service too, but never an OpenRGB that the user installed.

## 5. Our own plugin for ASUS boards

It starts with the owner's board because that is where most of the lights are, it is plain USB, and we can test it.

**Known**
- The board's light chip is USB device 0B05:19AF (`docs/HARDWARE.md`), and OpenRGB talks to it on page 0xFF72. That is a maker's own page, so our [USB rule](peripherals.md#5-how-a-plugin-reaches-a-device) allows it.
- One message carries 20 lights. The owner's two connectors have 48 and 36, so with the board one frame is about 6 messages, or 360 a second.

**What that needs**
- A guard named `asus-board`. It lets through: read the version, read the layout, switch to direct colours, set colours. It refuses everything else, above all the command that saves into the chip.
- The normal USB budget is 100 messages a second, one at a time. Devices with `live` zones get their own budget of 600, and light messages don't wait for an answer.
- The numbers come from OpenRGB as facts. No code is copied.
- Only boards that somebody has tested. Other ASUS boards share this USB number, so the plugin also checks the board's name and the chip's version. Unknown ones stay with OpenRGB.

Not covered, so OpenRGB keeps them:

| Part | Why |
|---|---|
| RAM | Its lights sit on the memory bus. OpenRGB [needs administrator rights](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/master/Documentation/SMBusAccess.md) for that, and no plugin ever gets them. Our own version would need a small helper with full rights that can write only to known memory lights. That bus also holds the memory sticks' own data, so the helper needs a separate safety review. Not part of 2.0 |
| Graphics card | OpenRGB goes through AMD's driver. We don't know yet if that works without full rights. Every write can flash the card's lights, so it needs its own test |

So on the owner's PC, OpenRGB stays for RAM and the graphics card for now.

## 6. Two plugins side by side

**One device, one driver.** Core keeps a list: device, the plugin that drives it, and the others that could.

1. Core matches devices by USB numbers and place, or by bus and address. OpenRGB gives the place in its `location` field. If core can't tell whether two entries are the same device, it asks the user and lets only one of them send.
2. Our own plugin takes a device only if that exact model is marked tested. If not, OpenRGB keeps it.
3. The user can change it for each device: "Driven by: OpenRGB" or "ASUS board lights". That choice is kept.
4. Core sends frames to the chosen plugin only, and refuses USB messages from the others.
5. **OpenRGB must let go as well.** It opens every device it finds and sets it up again when its list changes. Its settings can switch off detection for one kind of device ("ASUS Aura Motherboard"). Setup writes that, not a plugin, because it needs admin. Then the OpenRGB service restarts.

Order for a switch: stop frames, OpenRGB lets go, the new plugin opens the device, first frame. If the new one fails within 10 s, everything goes back. The lights may blink once.

If one lighting plugin stops, its lights should keep their last colour (C4 checks each device), and the app shows "Not responding" on them. The other plugin carries on. Fans don't notice.

**Changed by hand elsewhere.** iCUE and ASUS' own service write to the same chips. The app names the program it finds, as today, and the installer offers to stop it.

## 7. Safety

- A lighting plugin has no fan method, like every plugin. A light connector and a fan connector are different plugs and different chips.
- Red lights on a fan alert are extra. The alert in the app and the fans at 100% never depend on a light.
- OpenRGB [warns](https://github.com/CalcProgrammer1/OpenRGB/blob/master/README.md) that writing to unknown hardware carries some risk. The app passes that on before the first light test.
- Local and community lighting plugins can use the network, for LED strips on WiFi. USB only with a guard. Never `local.service`.

## 8. Tests

In CI, without lights: a pretend OpenRGB, a pretend ASUS chip, the guard with recorded and random messages, two plugins that both want one device, a plugin that stops reading, a frame of the wrong size.

| # | On the owner's PC | Pass |
|---|---|---|
| **S3** (before stage 4. Speed first in cloud Windows) | Frames to a boxed plugin and on to OpenRGB, with a game using all of the processor | 60 frames a second, 99 of 100 frames within 5 ms, under 1% of the processor for core and plugin together. The 10% cap and low priority cause no stutter, or lighting plugins get normal priority |
| **C4** (before stage 4) | OpenRGB as its own service, driven by the plugin | RAM, graphics card and board light up with core at low rights. No flicker in 1 h. Killing the plugin leaves the last colours on |
| **R1** (4d) | Our plugin drives the board and both connectors for 1 h | Same picture as with OpenRGB. No flicker |
| **R2** (4d) | Our plugin on the board, OpenRGB on RAM and the graphics card | No device gets colours from both. Survives sleep, a restart, and stopping either one |
| **R3** (4d) | Switch the board between the two, 20 times | Always one driver. At most one blink |
| **R4** (4d) | 7 days of normal use | Nobody touched the "Driven by" choice |

## 9. Risks

1. **The extra hop makes lights stutter in games.** S3 runs before anything is built on it. If it fails, setup's switch for OpenRGB, then normal priority, then shared memory.
2. **Both programs write to one device.** The list in core, and OpenRGB's own switch.
3. **OpenRGB renames a device in an update.** We pin its version, and a test checks the names we switch off.
4. **A wrong message to the board's light chip.** An allow list, tested models only, and no saving into the chip.
