# Lights of the PC as plugins

Part of the [Rust plan](README.md). Asked for by the owner on 2026-12-30: PC lighting hardware goes through plugins, OpenRGB first, our own Rust plugin later, both side by side.

**Built so far:** the plugin finds the lights that OpenRGB knows, and the core draws an effect for all of them and sends it, at the speed each device can take. The user switches this on, on the Lighting page. The core has the connection to OpenRGB, looks which program is behind the port, and lets through only listed messages that fit the devices ([how](#4-the-openrgb-plugin)). It sends no colour while today's service runs, because two programs at once make the lights flicker. A part of the PC can have a look of its own ([how](#which-lights-are-which-part)). The user can say [how many lights hang on a connector](#how-many-lights-hang-on-a-connector). Tried with a pretend OpenRGB only. Not there yet: effects that follow a temperature, the sound or the screen. OpenRGB facts were read in its [source](https://gitlab.com/CalcProgrammer1/OpenRGB) at 04aeccb. **Spike** = only a test on a real PC can say.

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

### Which lights are which part

There are six parts, the dots on the Lighting page. Core sorts the lights into them, until the user can say so in the app:

| Lights | Part |
|---|---|
| Memory, graphics card | Memory, Graphics card |
| The board's own | Board |
| First board connector with lights | Pump (the first 12) and Radiator. Up to 12 lights are the pump alone. A number that isn't whole fans of 12 is the radiator alone |
| Second board connector with lights | Case fans |
| Everything else | None: it follows the whole PC |

Core keeps the looks in `lights.json`. For another pump, add `"pumpLights": 16` there while core isn't running; `0` says there is no pump. A look for a part that isn't there is kept for when it is.

## 2. What a lighting plugin declares

`zones@1`, the same capability that desk gear uses ([peripherals.md](peripherals.md#4-what-the-app-can-draw)). How its colours travel is in section 3.

```rust
// `part` and `zones` exist, in contracts/zones@1.schema.json. `live` doesn't yet: core goes by the kind of part.
pub struct ZonesSpec { pub part: PartKind, pub zones: Vec<Zone>, pub live: Option<Live> } // live: takes frames
pub enum PartKind { Board, Memory, GraphicsCard, Cooler, Strip, Case, Keyboard, Mouse, Mousepad, Headset, Other }
pub struct Live { pub max_fps: u8, pub settle_ms: u16, pub skip_same: bool, pub bus: Option<SharedBus> }
pub enum SharedBus { Gpu, Smbus } // sensors read on it too, so core takes turns
```

- Board, memory, graphics card, cooler, strip and case go to **Lighting**. The rest goes to **Desk**. The user can move a device, and that choice is kept.
- `Live` carries what `DeviceFramePacer` knows today: 60 frames a second for the board, 30 for RAM, 6 for the graphics card with 120 ms of rest. A plugin can ask for less than core's limit for that part, never for more.
- A connector with no fixed number of lights says how many it can have (`most`). The window asks the user for the count.

### How many lights hang on a connector

The Lighting page offers "How many lights?" for a connector with none. Core keeps the number in `lights.json` and has OpenRGB told. Each try sets the whole device up again, so:

- **One try** after the user saved a number, as soon as core sets the lights of the PC.
- **One more** each time the device comes back and says 0 again, as after a new start of OpenRGB that forgot it. Core can't see OpenRGB start, so a device that went away and came back counts, and so does a new start of core.
- **A number that wasn't taken is never tried again.** The window says so, until the user saves one. The same goes for a try that core or OpenRGB didn't live through.

The way there uses nothing new in the plugin protocol. Core adds `resize` (`device`, `zone`, `lights`, `try`) to the plugin's settings. The plugin sends OpenRGB's message 1000, reads the list again, and says `tried` with that zone ([`zones@1`](../../contracts/zones@1.schema.json)). OpenRGB says nothing when it is done and nothing when it says no, so the plugin looks at the list once a second and gives up after 8 s.

Message 1000 has to pass two checks in core:

- **The guard**, as for colours: the program behind the port is proven, the device was described on this connection, it isn't the PC's memory or [on the list of devices that save](#devices-that-save-without-saying-so), and no mode is on that saves. The zone has to be a connector, the number has to lie between its fewest and its most, and the device keeps to 1,024 lights. The message has to come alone.
- **The try.** Core names the zone, the number, and how the connector looked until then: its lights, its most and the lights of the rest of the device. One message that fits all of that uses the try up. Two devices that are the same in all of it can't be told apart here.

After that the guard forgets the device, so no colour goes out before OpenRGB described it again. While OpenRGB is hidden, or somebody else has the lights, nothing is sent and the number waits, with the reason in the window.

**What the message does depends on the device.** We read OpenRGB 1.1's own code for this. For the ASUS board nothing is written to the board: OpenRGB changes its own list, and saves the number in its settings on the PC. A wrong number does no harm there. About 15 other drivers send something to the device itself, among them ASRock Polychrome USB, Cooler Master, Corsair Commander Core, EVGA and Razer, and some of those devices may keep it. That is one more reason why core tries a number once and doesn't repeat it. None of these was tried.

## 3. How colours travel

A frame is a request on the plugin's own pipe, `zones.colors`: the device and three bytes for each light.

- **The newest frame wins.** A device has one frame on its way at most. Core draws the next one when the answer to the last is there, so nothing ever waits in a queue, and a slow plugin gets fewer frames.
- Limits: 1,024 lights for a device, 60 frames a second. A plugin may ask core to pass 600 messages a second to its program.
- Core paces each kind of device, with the numbers today's app learned on the owner's PC: 60 frames a second for the board, 30 for memory. A graphics card moves in steps of 0.4 s, and a new colour is written only after it stayed for 0.12 s, because every write can make it flash. The plugin then writes only the zones that changed.
- Nothing changes: nothing is sent, except one repeat every 2 s (10 s for the graphics card).
- Not yet: taking turns with the sensors. Core reads none so far.

The first plan was a second pipe with raw bytes, or shared memory. It isn't needed: 100 lights are 600 letters a frame. A test measures the whole way, from the effect to a pretend OpenRGB, and on Windows with the plugin in its box. Its numbers stand on each CI run. A gaming PC under load is still to be measured (**S3**).

## 4. The OpenRGB plugin

OpenRGB stays a separate, unchanged program with its own background service ([why](core-and-plugins.md#openrgb)). Our plugin is a small translator between core and OpenRGB. The code is our own, from OpenRGB's protocol document, because OpenRGB is GPL.

**Catch: a boxed plugin can't call a program on the same PC.** Windows [blocks this by default](https://learn.microsoft.com/en-us/windows/security/operating-system-security/network-security/windows-firewall/troubleshooting-uwp-firewall) for sandboxed apps. The switch that allows it is [described as a debugging aid](https://learn.microsoft.com/en-us/windows/win32/api/netfw/nf-netfw-networkisolationsetappcontainerconfig), and it isn't limited to one port.

So core opens the connection and passes the bytes through:
1. The manifest asks for `"local.service": "openrgb"`. That name is fixed in core's code, with one address: 127.0.0.1, port 6742. Official plugins only.
2. **Before each new connection core looks who listens** ([below](#who-listens)). A wrong program on the port gets nothing. One that Windows hides from core is only asked about its lights.
3. **Core lets through lighting messages only, and only ones that fit.** The list: say hello, ask for the devices, switch to direct colours, set the colours of a device or a zone. OpenRGB can do much more over the same port, such as change its settings, save into a chip, load profiles, list the PC's buses and talk to its own plugins. All of that is refused. One message more passes only when the user asked for it: [how many lights hang on a connector](#how-many-lights-hang-on-a-connector). Choosing a mode isn't on the list, because the plugin doesn't send that.

#### Who listens

- Core reads from Windows which process listens where a connection to 127.0.0.1 would arrive: on that address, on 0.0.0.0, or on IPv6. Two different processes there mean no.
- That process's file, and every folder above it, may be changed only by admins, SYSTEM or TrustedInstaller, by Windows' own permission lists. A link anywhere on the way means no, and so does a drive that isn't inside the PC. Further up, adding new things is allowed, as the root of drive C does.
- The file is named `OpenRGB.exe`. Only admins could have put it there. Without this, any program of Windows that can be made to listen, such as PowerShell, would pass.
- Once connected, and before a byte is sent, core looks again: the same process still listens, and it has the other end of this connection.

The look has three answers:

| Answer | When | What goes out |
|---|---|---|
| **Proven** | The file and the rights to it are fine | The listed messages that fit |
| **Hidden** | Windows says "access denied" when core opens that one process or asks for its path, and nothing else is wrong | Only the version, our name, how many devices, and what each is. No colours, no direct mode |
| **Wrong** | The program is shown and isn't OpenRGB in a protected place, two programs listen, or it is another program after connecting. Also whatever else can't be found out | Nothing: no connection, not one byte |

The guard in core holds a hidden program to that list for every message, so a plugin with a bug can't send colours either. With the lights switched on, core draws none and the window says why: the lights are shown but can't be changed yet, because OpenRGB was started by today's app or by Windows. For Wrong the plugin shows a sentence that says what to do.

While a connection is hidden, core looks again, at most every 5 s. When the program is proven by then, core closes the connection and forgets all it learned on it. The plugin calls again by itself and reads the list anew, so a list from an unproven program never decides where a colour goes. An OpenRGB that is closed and started again ends the connection anyway.

So an OpenRGB unpacked into a folder of the user is refused. It has to be in a place like `C:\Program Files`.

What this doesn't show: that nothing else got into OpenRGB. It loads its own plugins from the user's folder, and another program of the same user can reach into an OpenRGB that doesn't run as admin. And a hidden program is not known to be OpenRGB at all. Whatever it says about its devices is read within the guard's limits, and their names reach the window as short plain text.

**Open for C4:** core without admin rights isn't expected to be allowed to look at a process of SYSTEM. Then an OpenRGB that runs as its own service is hidden, and so is one that today's app has started, because today's service runs as SYSTEM. On such a PC the new window shows the lights and can't change them. It has to be solved before the plan's stage 4. Not tried on a real PC.

#### What fits

Core reads OpenRGB's answers on each connection for how many devices there are, and how many zones and lights each has. A message for a device or zone that isn't there, or with another number of lights, is refused. Until the answer about a device is there, nothing that changes its lights passes. When OpenRGB says that its list changed, all of it is forgotten until core sees the new answers. Core reads what has arrived before it sends anything, so a colour never goes out behind such a message. Between that look and the moment OpenRGB reads the colour a device can still get another number. That moment is short, and then only the number of lights is left as a check. Core asks for nothing itself: it reads what the plugin asked for. It reads descriptions up to protocol 3, so a plugin may not ask for a newer one.

**Nothing that saves.** Some modes are written to the device's own memory each time they are set or changed, and OpenRGB marks them. That memory wears out, and a stick of RAM keeps in it what the PC needs to start. So core reads the modes too, and works out by itself which one OpenRGB would take for direct colours. It refuses direct mode when that one saves, and colours while a mode is on that saves. The plugin has the same rule, but the plugin isn't trusted.

- After "take our colours", a device that was in a mode that saves gets no colour until OpenRGB describes it again and names another mode. OpenRGB before protocol 6 only changes a number of its own there and tells the device nothing, so for such a device core refuses even that.
- OpenRGB before protocol 3 has no such mark. Its devices are shown as too old, and get nothing.
- Somebody can pick another mode in OpenRGB's own window, and OpenRGB doesn't tell a client of protocol 3. So the plugin asks again before a colour, at most every 2 s, for each device that has a mode that saves. Core refuses colours when the last answer is older than 5 s.
- **The PC's memory gets nothing at all for now.** Core refuses every colour for it and draws none, and the Lighting page says that it keeps its own colours. A stick that is written too often can be lost, so it gets a live test of its own, after the other lights work.

What stays: we rely on OpenRGB's mark, and between somebody's click and our next look, up to 2 s of colours can be saved. That limits the damage and isn't zero. Protocol 6 tells its clients about a new mode and gives devices fixed numbers. Reading it makes that gap much shorter, and a short moment still stays. That is to be weighed before the memory's test.

#### Devices that save without saying so

Some OpenRGB drivers save each colour into the device and don't set the mark. Core keeps a list of them ([`saving.rs`](../../crates/cs-core/src/saving.rs), from OpenRGB 1.1, with how to make it again). A device on it is shown with its lights and gets **nothing that changes it**: no colours, no direct mode, no number of lights for a connector. The window says "Left alone: each new colour may wear out its memory". As with the memory, core draws nothing for it, and its part of the PC counts as left alone.

The guard refuses by the list. The plugin builds the same file, so that it can say why and doesn't send what would be refused. A client isn't told the driver's name, so core goes by the kind of device, its maker and the start of its description.

**69 drivers say in their notes that they save by themselves. The code of all of them was read, and nothing was tried on a device.**

| | Drivers | Why |
|---|---|---|
| Left alone | 19 | Direct mode saves, or the code doesn't show that it doesn't |
| Get colours | 23 | Every mode carries the mark, so the guard sees it |
| Get colours | 27 | Direct mode is apart from saving. Among them Razer's mice and keyboards, MSI's boards, Roccat and Corsair's Lighting Node |
| Left alone | 3 more | They save, and their note doesn't say so: Logitech Lightspeed, SteelSeries Rival 5 and Skyloong GK104 Pro |

- **NZXT Hue 2, with the Kraken X3, is probably fine.** Its code just doesn't show it. Many people have one, so it is the first to try on a real device.
- **Some save once when direct mode is switched on,** as Logitech's G815 does. That is fine as long as core doesn't switch over and over.
- **What stays invisible** is a driver that saves with no word about it in its code.

A device comes off the list only when every mode that saves carries the mark, or its direct mode is shown not to save, by the driver's code or by a test on the device.

On the owner's PC, going by the words OpenRGB's code sends, with nothing tried:

| Device | What happens |
|---|---|
| ASUS board ("ASUS Aura USB Mainboard Device") | Not on the list. Gets colours, as before |
| Corsair memory ("Corsair DRAM RGB Device") | Not on the list. Left alone anyway, as all memory is |
| ASRock Radeon card ("ASRock GPU RGB Controller") | Not on the list. Gets colours, as before |

Tried with a pretend OpenRGB only, never with the real one.

If that turns out too slow in a game, core builds the colour messages itself from the finished frame, and the plugin keeps the rest. The sandbox stays closed either way: we don't use Windows' switch.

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
| **S3** (before stage 4. The speed without a game is measured in CI) | Frames to a boxed plugin and on to OpenRGB, with a game using all of the processor | 60 frames a second, 99 of 100 frames within 5 ms, under 1% of the processor for core and plugin together. The 10% cap and low priority cause no stutter, or lighting plugins get normal priority |
| **C4** (before stage 4) | OpenRGB as its own service, driven by the plugin | RAM, graphics card and board light up with core at low rights. No flicker in 1 h. Killing the plugin leaves the last colours on |
| **R1** (4d) | Our plugin drives the board and both connectors for 1 h | Same picture as with OpenRGB. No flicker |
| **R2** (4d) | Our plugin on the board, OpenRGB on RAM and the graphics card | No device gets colours from both. Survives sleep, a restart, and stopping either one |
| **R3** (4d) | Switch the board between the two, 20 times | Always one driver. At most one blink |
| **R4** (4d) | 7 days of normal use | Nobody touched the "Driven by" choice |

## 9. Risks

1. **The extra hop makes lights stutter in games.** S3 decides. If it fails: normal priority first, then core builds the colour messages, then shared memory.
2. **Both programs write to one device.** The list in core, and OpenRGB's own switch.
3. **OpenRGB renames a device in an update.** We pin its version, and a test checks the names we switch off.
4. **A wrong message to the board's light chip.** An allow list, tested models only, and no saving into the chip.
