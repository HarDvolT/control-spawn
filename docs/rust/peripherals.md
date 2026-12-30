# Mice, keyboards, headsets and other gear on the desk

Part of the [Rust plan](README.md). Checked 2026-12-30 from documents and source code. **Nothing here ran on a real mouse, keyboard or headset.**

Labels: **Known** = read in docs or code. **Guess** = likely, not checked. **Spike** = only a test on Windows can say.

## 1. The short version

- Each brand is a plugin. The app draws the page from what the device can do, so a plugin ships no screens.
- Plugins never open a USB device. Core opens it, checks every message against a list, and passes it on.
- No plugin can read what the user types, and none can update firmware. For protocols we know, core enforces both. For the rest, review does.
- Settings go on the device itself. We change no keys in software in 2.0.
- First is Logitech, because the owner has the mouse and one protocol covers many models. Redragon waits until we know the exact models.

## 2. The owner's three devices

| Device | What we know | First version |
|---|---|---|
| Logitech PRO X Superlight 2 (Logitech's web address says ["pro-x2-superlight"](https://logitechg.com/en-ca/products/gaming-mice/pro-x2-superlight-wireless-mouse.910-006628.html), so it is the same mouse) | Speaks HID++ 2.0. Up to 44,000 DPI and 8 kHz. **No lights are named on Logitech's page.** So the app shows no colour control. The first read confirms it (no feature 0x8070 or 0x8071) | Battery, DPI, report rate, buttons, save on the mouse |
| Redragon keyboard, model unknown | Could be one of several controller chips (section 9) | Nothing until the model and USB numbers are known. Then lights at most |
| Redragon headset, model unknown | No Redragon headset is named in OpenRGB's code. If it uses the round 3.5 mm plug for sound and USB only for lights, the PC sees nothing it can control | Probably nothing. The app says so |

The mouse's USB numbers: receiver [046D:C54D](https://patchew.org/linux/20251108141300.3402380-1-nathan@nathanrossi.com), cable [046D:C09B](https://build.opensuse.org/projects/home:darix:apps/packages/libratbag/files/1676.patch?expand=0).

## 3. Where it shows: Desk and Room

The Devices page has two halves, each with its own picture. **Desk** holds mouse, keyboard, headset, mousepad and so on. **Room** holds lamps, plugs, appliances and the router. A half shows only when it has a device. PC parts (fans, RAM, graphics card, board) live in Cooling and Lighting, never in these lists.

| Capability a device has | Half |
|---|---|
| `pointer@1`, `buttons@1`, `headset@1`, `onboard@1` | Desk |
| `zones@1` | Depends on the part. Keyboard, mouse, mousepad and headset: Desk. Board, RAM, graphics card, cooler, strip and case: not here, but in Lighting |
| `light@1`, `switch@1`, `appliance@1`, `network@1` | Room |
| Only `battery@1` or `sensor@1` | Bluetooth and USB devices go to Desk, the rest to Room |

- One Desk capability is enough to put a device on the Desk. The user can move any device to the other half, and that choice is kept.
- OpenRGB names a type for each device, and the OpenRGB plugin passes it on as the kind of part.
- Any device can be pinned to Home. Devices from both halves work in scenes and rules.
- In the mockup, the Desk is the Gear screen.

## 4. What the app can draw

```rust
// cs-model. Each one is a versioned contract in contracts/, like light@1.
pub enum Capability { /* light, appliance, network, sensor, switch as today */
    Zones(ZonesSpec), Pointer(PointerSpec), Buttons(ButtonsSpec), Battery(Battery), Headset(HeadsetSpec), Onboard(OnboardSpec) }

pub struct ZonesSpec { pub part: PartKind, pub zones: Vec<Zone>, pub live: Option<Live> } // live: can follow the PC's effect, see lighting.md
pub struct Zone { pub name: String, pub kind: ZoneKind }
pub enum ZoneKind { Single, Strip(u16), Keys(Vec<KeyCap>) }          // KeyCap: position and size, for drawing
pub struct PointerSpec {
    pub dpi: RangeInclusive<u16>, pub dpi_step: u16, pub stages: u8, // how many saved speeds the mouse holds
    pub rates_hz: Vec<u16>, pub rates_hz_cable: Vec<u16>,            // two lists: they can differ
    pub lift_off: Vec<LiftOff>,                                      // empty: not drawn
}
pub struct ButtonsSpec { pub buttons: Vec<ButtonId>, pub actions: Vec<ActionKind>, pub fixed: Vec<ButtonId> }
pub enum ButtonAction { Default, Off, Mouse(MouseButton), Shortcut(KeyCombo), Media(MediaKey), App(HotkeySlot) }
pub struct Battery { pub percent: Option<u8>, pub charging: Option<bool> } // unknown is None, never 0
pub struct HeadsetSpec { pub sidetone: Option<Levels>, pub mic: Option<Levels>, pub eq: Option<EqBands> }
pub struct OnboardSpec { pub profiles: u8, pub active: Option<u8> }  // "Save on the mouse" shows only with this
```

- A control shows only if the device reports it. An empty list is not a greyed-out button.
- Volume and microphone mute work for every headset through Windows, without a plugin. The app links there and doesn't copy it.
- **Two ways to set the mouse.** "Now" changes it until it loses power. "Save on the mouse" writes its memory. A scene or rule only uses "now", so it doesn't wear the memory.
- Before the first save, the plugin keeps a copy of what was on the mouse. "Put back" restores it.

## 5. How a plugin reaches a device

**What Windows allows (known)**
- Windows shows one USB device as several parts, called collections. It opens the keyboard and mouse ones [for itself only](https://learn.microsoft.com/windows-hardware/drivers/hid/hid-architecture), "to prevent other HID clients from intercepting" input. A program can still open them without read or write rights and ask for basic facts.
- Media keys (page 0x000C) are [shared](https://learn.microsoft.com/en-us/windows-hardware/drivers/hid/top-level-collections-opened-by-windows-for-system-use). Any program could read them, so we never open that page.
- Brand settings use a vendor-defined collection (page 0xFF00 and up). These are not in Windows' list, so nothing says the system holds them.
- A sandboxed store app can open HID devices only through [Windows' own HID interface](https://learn.microsoft.com/en-us/uwp/api/Windows.Devices.HumanInterfaceDevice), with a declared permission. That interface also blocks keyboards and mice.

**What we couldn't find (spike S2)**
- Whether our AppContainer can open a device path directly. Probably not. We don't rely on it either way.
- Which rights a low-rights service needs. No Microsoft page we found gives the default permissions of a HID device. OpenRGB says USB devices on Windows [need no special setup](https://github.com/CalcProgrammer1/OpenRGB/blob/master/Documentation/USBAccess.md), so a normal user can usually do it. Core runs as a service account, which isn't the same.
- If core can't open the device, the app opens it as the signed-in user and passes the messages to core. The guardian never does it.

**The design.** A new permission in the manifest:

```json
"permissions": { "hid": [ { "vendor": "046D", "product": "C54D", "page": "FF00", "protocol": "hidpp20" },
                          { "vendor": "046D", "product": "C09B", "page": "FF00", "protocol": "hidpp20" } ] }
```

1. Core finds devices that match. It opens only vendor-defined pages. Pages 0x0001, 0x0007, 0x000C, 0x000D and 0xF1D0 (security keys) are refused in code, whatever the manifest says. Browsers use the [same kind of block list](https://github.com/WICG/webhid/blob/main/blocklist.txt).
2. The user sees "Logitech wants to change settings on your mouse" and says yes, once per device.
3. The plugin sends `hid.request` over its own pipe: device, message, expected answer. Core runs it through a **guard**, sends it, and returns only the matching answer.
4. Limits: messages up to 1 KB, 100 a second for each device, one waiting at a time, 1 s timeout. This has its own budget beside the 20 requests a second. Lights that follow an effect have a [bigger one](lighting.md#5-our-own-plugin-for-asus-boards).
5. Messages that nobody asked for are dropped, except the few the guard knows, such as "battery changed".

```rust
// cs-core. No I/O in here, so it is fuzzed and tested without a device.
pub trait Guard: Send {
    fn outgoing(&mut self, from: &PluginId, report: &[u8]) -> Result<Checked, Refused>; // allow list, never a block list
    fn incoming<'a>(&mut self, report: &'a [u8]) -> Option<(PluginId, &'a [u8])>;       // None: dropped
}
```

| Guard | Lets through | Refuses |
|---|---|---|
| `hidpp20` | Device facts, battery, DPI, report rate, lights, sidetone, EQ. It asks the mouse which number stands for which feature, so a plugin can't lie about it. Onboard memory (0x8100): official plugins only | Everything else. By name: firmware update (0x00C0 to 0x00C3, 0x00D0), device reset (0x1802), hidden features (0x1E00), button spy (0x8110), pairing |
| `via` | Key map, lights, layout | Jump to bootloader (0x0B), memory reset (0x0A), **which keys are down** (value 0x03), reading saved macros (0x0E). Numbers from [QMK's via.h](https://hacktivis.me/git/qmk_firmware/file/quantum/via.h.html) |
| `asus-board` | Version, layout, direct colours ([lighting.md](lighting.md#5-our-own-plugin-for-asus-boards)). Official plugins only | Everything else, above all saving into the chip |
| `pattern` | Only exact message shapes listed in the reviewed manifest | Everything else. Official plugins only |

A plugin for a protocol without a guard can't be a community or local plugin.

## 6. Two rules that don't bend

**No plugin can see what the user types.** The Windows lock isn't enough, because brand channels can leak keys too:
- A VIA keyboard answers the question "which keys are down?" on its vendor channel.
- Logitech devices can send button and key presses to a program (0x1B04, 0x8110). Neither is on the allow list.
- Saved macros can hold typed text, such as a password. So macro memory isn't readable by community plugins.
- Test H2 types a known sentence while a hostile test plugin asks for everything. It must get none of it.

**No firmware updates, ever.** Not a button, not a command, not in a plugin.
- `hidpp20` and `via`: core enforces it, because update commands aren't on the list.
- `pattern`: only review can find a dangerous command in a private protocol. We say so.
- This danger is real. OpenRGB [switched off](https://github.com/CalcProgrammer1/OpenRGB/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/SinowealthController/SinowealthControllerDetect.cpp#L457) two keyboard detectors because they "ended up in bricking" Redragon keyboards that share the same USB number. Those were light commands, not updates.
- So: match the model as well as the USB number, read before the first write, and stop at the first unexpected answer.

## 7. Changing buttons and keys

1. **On the device, first.** It works in every program and game, without us running. The mouse stores the new button in its own memory.
2. **App actions** such as "Make it quiet": the mouse button is set to F13 to F24, keys that no normal keyboard has. The app asks Windows for that key with [`RegisterHotKey`](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-registerhotkey). No hook and no fake key presses. A game that reads F13 itself would also see it. F12 can't be used: Windows keeps it for debuggers. Whether the mouse accepts F13 to F24 is a guess (H5).
3. **Changing keys in software: not in 2.0, maybe never.** It needs a low-level hook, and that sees every key typed. Its fake presses carry a [flag any program can read](https://learn.microsoft.com/windows/win32/api/winuser/ns-winuser-kbdllhookstruct). Riot names ["taking actions on your behalf"](https://support.riotgames.com/en-us/riot/events/third-party-applications) as a problem. We found no clear rule on plain remapping, so the risk to an account is unknown.
4. **Windows key off in games** needs [such a hook](https://msdn.microsoft.com/fi-fi/library/ee416808.aspx) too. The app shows this switch only if the keyboard can do it itself.
5. No macros with timing, no rapid fire. Never offered.

## 8. Vendor programs

G HUB, Redragon's tools and OpenRGB can talk to the same device at the same time. The last one to write wins, so settings seem to "jump back".
- The app looks for a running vendor program and says "G HUB is also changing this mouse". It never stops it on its own.
- HID++ messages carry a [software number](https://github.com/Logitech/cpg-docs/blob/master/hidpp20/README.rst), so we can tell our answers from another program's.
- One owner per function: lights through OpenRGB where it knows the device, everything else through the plugin. OpenRGB's new code also talks HID++ to any Logitech device, so H4 checks both together.

## 9. Redragon

Redragon is one name on keyboards with different chips inside. Examples from OpenRGB's reports:

| Model | USB number | Note |
|---|---|---|
| [K530](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/1524) | 0C45:5004 | OpenRGB's general EVision driver lists this number |
| [K502](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/1966) | 0C45:7603 | Not in that list |
| [KS82-B, K606, K614, K617, K618, K621, K622, K628, K632, K636, K642, K649, K653, K668](https://gitlab.com/CalcProgrammer1/OpenRGB/-/work_items/5951) | 258A:0049 | One number for 14 Redragon models and 8 from other brands. K618 and K621 were bricked by the wrong code |

OpenRGB names 12 Redragon **mice**, but no Redragon keyboard or headset. Its open proposal is the right idea: when a number is shared, ask the user which model it is, and send nothing before that.

**What we need from the owner, for the keyboard and the headset:**
1. The model on the label underneath, for example K552.
2. The USB number. In Device Manager, open **Keyboards** (for the headset **Sound, video and game controllers**), double-click the device, **Details**, **Hardware Ids**. It looks like `HID\VID_258A&PID_0049` ([format](https://learn.microsoft.com/windows-hardware/drivers/hid/hidclass-hardware-ids-for-top-level-collections)).
3. How the headset is plugged in: USB, a round plug, or both.

A "Copy device details" button does step 2 for everyone. It leaves out serial numbers.

## 10. Brands, in order

| # | What | Why here | Source and licence |
|---|---|---|---|
| 1 | Lights of gear OpenRGB already knows | No new code. It has drivers for Razer, SteelSeries, Corsair, HyperX, Logitech, Roccat and more, and for Windows' own light standard (LampArray) | Separate program, reached through the OpenRGB plugin |
| 2 | Logitech HID++ 2.0 | The owner has one. One protocol, many models, and the device says what it can do | Below |
| 3 | QMK and VIA keyboards | Open protocol, many brands. The default channel is [page 0xFF60, 32 bytes](https://docs.qmk.fm/features/rawhid) | QMK code is GPL. We use only the numbers |
| 4 | Battery of Bluetooth gear | Windows can read the [standard battery service](https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/gatt-client). It works for any brand that follows it. Classic Bluetooth headsets may not | Own code, in the app: Microsoft says the call must come from a window's thread, because Windows may ask the user |
| 5 | Redragon, the owner's exact models | Only after section 9 is answered. Lights first | Written from our own captures, or through OpenRGB |
| 6 | Razer, SteelSeries, Corsair, HyperX beyond lights | Many users, but private protocols and no test device | Needs a volunteer who owns each model |

We use OpenRGB for LampArray, because Windows lets a program control those lights in the background only if it is [a packaged app](https://learn.microsoft.com/windows/uwp/devices-sensors/lighting-dynamic-lamparray).

**Is the PRO X Superlight 2 covered?**

| Need | Feature | Evidence |
|---|---|---|
| DPI, per axis, lift-off | 0x2202 extended DPI | [libratbag PR 1676](https://github.com/libratbag/libratbag/pull/1676), tested on this mouse. Still open, not in the main branch (checked 2026-12-07 copy) |
| Report rate 125 to 8000 | 0x8061 extended report rate | Same PR. It is separate for cable and wireless. A [review](https://techpowerup.com/review/logitech-g-pro-x-superlight-2/5.html) tested the cable up to 1000 only |
| Save on the mouse, buttons | 0x8100 onboard profiles, format 6. Format 7 after firmware of 2025-04-01 | Same PR. Five saved speeds |
| Battery | 0x1004 | Guess. Solaar's dump of the newer [PRO X2 Superstrike](https://github.com/pwr-Solaar/Solaar/blob/master/docs/devices/PRO%20X%202%20Superstrike%2040BD.txt) has it, with the three above |

The old ones, 0x2201 and 0x8060, are for older mice.

**May we copy the code?** (not legal advice)
- libratbag is [MIT](https://github.com/libratbag/libratbag/blob/master/COPYING). We may port it and keep the notice. This is our base.
- Solaar is GPL-2.0 or later. Facts only, no code. The same goes for OpenRGB and QMK.
- [`openlogi-hidpp`](https://crates.io/crates/openlogi-hidpp) 0.9.0 (0BSD) has all four features, but its files point to Solaar as a source. Don't depend on it until that is clear.
- Logitech's own [public notes](https://github.com/Logitech/cpg-docs) cover the message format, not these features. We saw no licence file, so we link and don't copy.

## 11. Where it goes in the plan

Stage **4c**, after the Plugins page (stage 4) and beside stages 5 and 6. It never touches fans and never delays them. Spike S2 runs before it.

`zones@1` and the OpenRGB plugin already exist by then, from stage 4.

**Written so far (2026-12-30), and tried with a pretend mouse only:**
- `plugins/logitech` reads the battery, the DPI and the report rate of the PRO X Superlight 2. The Desk half of the Devices page shows them.
- `cs-core/src/guard.rs` is the `hidpp20` guard. Its list has only functions that read. Nothing can change a mouse before live test H1 and more review.
- `cs-core/src/usb.rs` opens the device for a plugin, passes one message and one answer, and closes it after 3 quiet seconds. `cs-win/src/hid.rs` makes the calls to Windows.
- Still to do: the question to the user before a plugin changes a device, a budget of its own for these messages, a look for G HUB, and the core as a service (S2). Today it runs as the signed-in user.

**How a mouse stays asleep.** The plugin looks every 5 minutes, or when somebody presses "Find devices". While the mouse sleeps, the receiver answers for it.

## 12. Tests

In CI, without a device: guards against recorded and random messages, every refused command, limits, a hostile test plugin, unplugging in the middle of a write.

| # | Live test on the owner's PC, only on devices they own | Pass |
|---|---|---|
| S2 | Core opens the mouse's vendor page from its service account. A sandboxed plugin tries to open it directly | Core can, or the fallback works. We know the answer for the plugin |
| H1 | Read only: feature list, battery, DPI, rate, profiles | Same as G HUB shows. No lights reported |
| H2 | Type a known sentence while the hostile plugin runs | It never sees a key |
| H3 | Set DPI and rate, read back, count reports with a test tool | Matches. After "Put back", the mouse is as before |
| H4 | The same with G HUB open, then with OpenRGB | The app says who else is there. No wrong values shown |
| H5 | Save on the mouse, unplug, plug in, close our app | Settings stay. Buttons work, F13 to F24 included |
| H6 | 7 days of normal use | No lag, no dropped connection, battery life not visibly worse |

The keyboard and headset get their own test only after section 9. Other models need volunteers. A model says "tested" only after its owner sends a passing report, and "should work" before that.

## 13. Risks

1. **A wrong message breaks a device.** Allow lists, read first, no shared numbers without asking.
2. **Core can't open the device** (S2). Then the app does it, and gear settings need the app running.
3. **New mouse firmware changes the profile format**, as in 2025. An unknown format is read only.
4. **The Redragon gear may never be supported.** We say that in the app.
