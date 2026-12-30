# ASUS Aura light controller 0B05:19AF: how it is controlled

Research only, checked 2026-12-30. **Nothing was sent to the board, and no ASUS software was run.** No code was written for the app, and none was copied: the messages below are described in our own words.

How sure we are:

- **Confirmed**: seen on a 0B05:19AF chip, by an owner, in a USB recording, or in our own tests. Unless it says "our board", that was on *another* ASUS board.
- **Similar**: known from another ASUS light chip that speaks the same language.
- **Guess**: likely, but nobody has shown it.

"Read in the code" means that a program does it. It doesn't prove what the chip does with it.

## The short answer

| Question | Answer | How sure |
|---|---|---|
| Is this exact ID supported by open-source projects? | **Yes**, by OpenRGB, liquidctl and several smaller ones | Confirmed |
| Does OpenRGB 1.1 work on our board? | Yes: [logo and headers](../HARDWARE.md), in direct mode | Confirmed, our board |
| How are colours sent? | 65-byte USB messages, up to 20 lights in each | Confirmed |
| Does the chip know how many lights are connected? | **No** in Gen1 mode. The user must say. In Gen2 mode it counts them itself | Confirmed |
| How fast? | One message took about 0.45 ms on one board and **4 ms on another**. Not measured on ours | Confirmed |
| Do live colours wear out the memory? | No sign of it: they are gone after a power-off | Confirmed |
| Which command saves? | **`3F`**. Never send it, nor `3E`, `36` or `52` | Confirmed for `3F` and `3E` |
| Biggest trap | Same USB ID, same firmware, but **different addresses for the headers** | Confirmed |

## 1. The device

- It has a maker's own channel: [page 0xFF72, usage 0x00A1, interface 2][i5331]. That report is from a ROG STRIX B850-G. (Confirmed)
- On some boards the same ID shows **a second channel**, [page 0x0059 on interface 3][i4999]. That is Windows' lighting standard, LampArray. It appears [when Dynamic Lighting is on in the BIOS][m3556]. (Confirmed)
- There is also an interface 0 [without a standard type][i3929]. We found no description of it. Leave it alone.
- Messages go out as USB control transfers, and answers come back on an interrupt line. (Confirmed, [recordings][i3929])
- The chip gives a firmware name such as `AULA3-AR32-0309`. That one was reported from a [TUF B650E-E][i6038], a [PRIME X870-P][i4999] and an [X870-A][i5910]. **We don't know the one on our board.**

ASUS lists [three Addressable Gen 2 headers][spec] for our board. The [manual][manual] gives 5 V, 3 A at most, and 120 lights per header in Gen1 mode or 500 in all in Gen2 mode. We couldn't open ASUS' site from here, so both come from search results that quote the pages.

## 2. Who supports this exact ID?

| Project | What it does with 19AF | Licence |
|---|---|---|
| [OpenRGB][orgb-detect] | Board lights and headers, live colours and built-in effects. The main source | GPL-2.0-or-later. Facts only |
| [liquidctl][lctl] | Built-in effects only, no live colours. **Saves on every colour change** | GPL-3.0-or-later. Facts only |
| [rgb-control][rgbc] | Windows. [Tested on a ROG Strix B850-E][rgbc-readme], the closest board we found | GPL-3.0. Facts only |
| [frugalRGB][frugal] | Rust. Names the B760M BTF | AGPL-3.0. Facts only |
| [IcueAuraBridge][icue] | Lists 19AF, but [tested only on 1939][icue-readme] | GPL-2.0. Facts only |
| [Asus-Aura-Linux][aal] | Live colours. Tested on one [Prime Z690-P][aal-readme] with a 19AF. Good notes | MIT |
| [Phosphor][phos] | Live colours, in Go. Never saves, on purpose | MIT |
| [unbrick][unb] | Sets counts and **saves**. Tested on a B650E. Some of its claims clash with others: see section 6 | MIT |
| [Asus-ARGB-Toggler][togg] | Switches headers to Gen1 and **saves**. Has USB recordings | No licence file found: don't copy |

[aura-lite-5050][lite] (MIT) lists 19AF too. Its notes give effect numbers that [differ from OpenRGB's][orgb-h], so we didn't use it.

MIT code is still a reading of the same protocol, and Phosphor says it follows OpenRGB. If we write our own, we write it from this page.

## 3. What the messages look like

Every message is 65 bytes. The first is always `EC`, the second is the command, and unused bytes are 0. Numbers are hexadecimal. ([OpenRGB][orgb-usb], [Asus-Aura-Linux][aal-readme], recordings. Confirmed)

### Questions (they change nothing)

| Send | Answer starts with | What it tells |
|---|---|---|
| `EC 82` | `EC 02` | [Firmware name][orgb-usb], 16 letters |
| `EC B0` | `EC 30` | [Layout table][orgb-usb], 60 bytes from position 4 |
| `EC 31 <n>`, then `EC B1` | `EC 31 <n>` | [What channel n is][m3971]: 1x is a board light, 2x is a header |

Parts of the layout table, counted from its own start:

| Position | Meaning | How sure |
|---|---|---|
| 02 | Number of addressable headers | Confirmed, [OpenRGB][orgb-main] |
| 1B | Lights on the board, 12 V headers included | Confirmed, [OpenRGB][orgb-main] |
| 1D | How many of those are 12 V headers | Confirmed, [OpenRGB][orgb-main] |
| 04, 0A, 10 | Mode of headers 1, 2, 3: 00 is Gen1, 01 or 02 is Gen2 | [Draft for OpenRGB][m2272] says 01. The [recordings][i3929] and the [X870-A][i5910] show 02 |
| 06, 0C, 12 | Limit of each header in Gen1: 78, which is 120 | [Asus-Aura-Linux][aal]. It fits the [manual][manual] |
| 1E and 1F | 01 F4, which is 500 | Guess: the total limit in the [manual][manual] |

### Live colours ("direct mode")

**Step 1. Hand the lights to the PC:** `EC 35 <effect channel> 00 00 FF`. Without it, the chip [accepts colours and shows nothing][aal-readme]. (Confirmed)

**Step 2. Send colours:** `EC 40 <zone> <first light> <count> <R G B> <R G B> ...`

| Byte | Meaning |
|---|---|
| Zone | 0, 1, 2 for headers 1, 2, 3, and 4 for the board's own lights. Add 80 on the **last** message of a zone: "show it now". Add 10 when the first light is number 256 or later |
| First light | Counts from 0 |
| Count | 1 to 20 |
| Colours | Red, green, blue |

[OpenRGB][orgb-usb] and [Phosphor][phos] agree on all of this, and the [recordings of ASUS' own software][i3929] show the same shape. (Confirmed)

For our 48 lights on header 1, that is three messages:

```text
EC 40 00 00 14 + 20 colours
EC 40 00 14 14 + 20 colours
EC 40 80 28 08 +  8 colours, and show
```

**Always send a whole zone.** The chip shows a zone as one piece. Two owners sent one part with "show", then another part with "show", and [the first part went dark][aal-readme] ([second report][i4222]). (Confirmed)

### The trap: the channel number in step 1

The zone numbers in step 2 are the same everywhere. The effect channel in step 1 isn't:

| Seen on | Channels for headers 1, 2, 3 | Source |
|---|---|---|
| ASUS' own software, Z790-F in Gen1, firmware 0215 | 1 for all three. The board is 0 | [Recording "Gen2 to Gen1"][i3929] |
| OpenRGB 1.1 | 1, 2, 3. The board is 0 | [Code][orgb11-main] |
| ProArt X670E, firmware 0309 | 0, 1, 2 | [OpenRGB change 3752][m3752] |
| ROG STRIX B760-F, firmware 0304 | 3, 4, 5. The board is 0 to 2 | [OpenRGB change 3971][m3971], asked from the chip |
| X870-A in Gen2, firmware 0309 | 10, 11, 12. The board is 0 | [Report and recording][i5910] |

- OpenRGB 1.1 works on our board, so 0 for the board and 1, 2, 3 for the headers is known to work **there**, after OpenRGB's own start-up. (Confirmed, our board)
- Newer OpenRGB asks the chip for its list and puts [every channel on it into direct mode][orgb-main]. For live colours that is the most general way. For built-in effects the list [doesn't work on every board][i6233], and it [broke them on a 1939 board][m3952].

### Gen1 and Gen2

In Gen2 mode, each fan on a header is its own device with its own channel.

- On the X870-A, colours needed [20 added to the count][i5910]. The report calls that a flag. The [Z790-F recordings][i3929] show 28, 48 and 68 for three fans of 8 lights, so it is more likely the **device number**, 20 for the first, 40 for the second, 60 for the third. (Our reading)
- ASUS' software also sends `EC 38 01 01` and `EC 38 00 01` before it switches to direct mode. The X870-A owner needed them, but [tested all changes together][i5910]. What they do is unknown.
- OpenRGB supports Gen1 only. Gen2 is an [unfinished draft][m2272].

## 4. How light counts work

- **Board lights:** the chip reports the number. (Confirmed, [OpenRGB][orgb-main])
- **Headers in Gen1:** the chip gives [the most it can drive, not what is connected][aal-readme]. Ours are 48 and 36, set by hand. (Confirmed)
- **Too many** is harmless on the wire: colours past the end [fall off the strip][phos]. But patterns look [stretched and flat][aal-readme]. (Confirmed)
- **Too few** leaves the last lights without our colour. A count of **0** [looks like a broken board][i4222]: everything succeeds and nothing changes. (Confirmed)
- **Limits differ:** 120 per header in Gen1 according to the [manual][manual], while [OpenRGB allows 500][orgb11-h]. Stay at 120.
- **Headers in Gen2:** ASUS' software scans the header, and the chip then lists each fan with its count. That scan [overwrites counts that were set before][m2272]. (Confirmed)
- `EC 3B <channel> <count, 2 bytes>` appears in the [recordings][i3929] during that scan, with counts such as 120 and 500. It seems to set a count inside the chip. Live colours in OpenRGB work without it, so we don't need it. (Guess)

To count lights by hand, [colour them in blocks of four][aal-readme] and count the blocks.

## 5. How fast?

We measured the recordings. "Gap" is the usual time from one colour message to the next.

| Recording | Gap | Messages a second at most |
|---|---|---|
| [ROG STRIX Z790-F][i3929] | 0.46 ms | about 2,200 |
| [ROG STRIX X870-A][i5910] | 4.0 ms | about 250 |

Asus-Aura-Linux reports [about 13 pictures a second for three times 120 lights][aal-readme]. That is 18 messages each, so about 230 a second. It waits on purpose, because on that board messages sent [back to back were dropped][aal-readme]. OpenRGB [adds no wait][orgb-usb] between colour messages.

**What it means for us.** One picture is 6 messages: 1 for the board, 3 for header 1, 2 for header 2.

| If a message takes | One picture | Pictures a second |
|---|---|---|
| 0.46 ms | 3 ms | more than 60 is no problem |
| 4 ms | 24 ms | **about 41, not 60** |

- The [lighting plan](../rust/lighting.md#5-our-own-plugin-for-asus-boards) counts on 360 messages a second. On a board like the X870-A that would **not** fit. Ours is also an AM5 board, so assume the slow case until it is measured. (Guess)
- So send the next picture only when the last one is through, drop the older one if two are waiting, and skip zones that didn't change.
- A still picture needs no repeats: the X870-A kept its colours [until power-off][i5910]. ASUS' software repeats it about [once a second][i3929]. Our repeat every 2 s is fine.

## 6. What saves to memory

| Message | What it does | How sure |
|---|---|---|
| `EC 3F 55` | **Saves** the current effects in the chip | Confirmed: [OpenRGB's save button][orgb-save], and the [X870-A kept it over a restart][i5910] |
| `EC 3F AA` | Seems to open a change of settings | Seen in [recordings][i3929]. Meaning is a guess |
| `EC 3E 52 53 ...` | Sets each header to Gen1 or Gen2. Comes between `3F AA` and `3F 55` | Confirmed, [draft 2272][m2272] and [recordings][i3929] |
| `EC 35` with 01 in the fifth byte | Sets the look for when the PC is **off** | Confirmed, [OpenRGB][orgb-main]. Kept only after `3F 55` |
| `EC 36` | Colour for built-in effects | [OpenRGB][orgb-main]. Not saved by itself, but not needed for live colours |
| `EC 52 53 <a> <b>` | **Disputed**, see below | |
| `EC 40` | Live colours. [Lost at power-off][aal-readme] | Confirmed |

**The `52 53` dispute.** OpenRGB sends `EC 52 53 00 01` at every start and calls it ["switch to Gen1"][orgb-main]. unbrick says the two numbers are [a header and its light count][unb-disc], and always saves afterwards. By that reading, OpenRGB's message would mean "header 1 has 1 light".

- After unbrick's "fix", every header showed [120 instead of the count that was sent][unb-disc]. A switch to Gen1 would do exactly that, so OpenRGB's reading fits better. (Guess)
- Our board already gets this message from OpenRGB 1.1 at each start, with no harm seen.
- Our own plugin should **not** send it. It should read the mode from the layout table, and leave a Gen2 board to OpenRGB.

**How much wear?** Nobody gives a number. The sources don't even agree on the kind of memory: [EEPROM][unb-disc] or [flash][aal]. ASUS' own software saves [a few times for one new colour][i3929], so a single save is normal use. Saving with every picture could wear it out quickly. (Guess)

**What we do today is safe:** our client sends OpenRGB [direct colours and mode changes](../../src/ControlSpawn.Lighting/OpenRgbClient.cs), never its save message. OpenRGB 1.1 sends `3F` only [when asked to save][orgb11-save].

## 7. What could go wrong, and how to avoid it

| Danger | What is known | How we avoid it |
|---|---|---|
| **Saving by accident** | Section 6. liquidctl [does it on every change][lctl] | Allow only the messages in section 8. Never build on liquidctl's order of messages |
| **Another board with the same ID** | Section 3: the same firmware name needs different channels | Go by board name, firmware **and** layout table. Unknown stays with OpenRGB |
| **"Sent" doesn't mean "shown"** | Wrong channel, wrong mode or count 0: [no error, no light][i6038] | Ask the user "Do you see red?" once at setup |
| **Colours ignored after start** | On a ProArt B850-CREATOR the chip [dropped the switch to direct mode for about 12 s][m3649] after it came up on USB | Send step 1 again a few times in the first 30 s, and after sleep. That it also happens after sleep is a guess |
| **Two programs at once** | With ASUS' service running, colours [flicker and jump back][i5759] | One driver per device, as in the [plan](../rust/lighting.md#6-two-plugins-side-by-side). Stop ASUS' service and iCUE |
| **Gen2 switched on** by Armoury Crate | OpenRGB users then saw [headers that ignore it][i4021] | Read the mode first. If it is Gen2, say so and send nothing |
| **Opening the wrong channel** | OpenRGB [waited forever][m3556] on the LampArray channel | Open page FF72 only, and give every question a time limit. OpenRGB 1.1 picks the right page, but still [waits without a limit][orgb11-usb] |
| **An old answer** | Newer OpenRGB [empties the line first][orgb-usb] | Do the same, and check that the answer fits the question |
| **A BIOS update** | One [updated the light chip too][i4224], and the board's lights stopped working until Armoury Crate ran | Compare the firmware name at each start. If it changed, check again |
| **A newer OpenRGB** | 1.1 [failed where 1.0 worked][i6038] on one board. Later versions pick channels in a new way | Keep 1.1 pinned. Test the board before each update |
| **Lights off in the BIOS** | The board then [ignores software][rgbc-readme] | Say so in the app's help |
| **Too much power** | [3 A per header][manual], and software can't measure it | A wiring question. Tell people who add strips |
| **Firmware mode** | We found no description of such a command, so we can't name one to block | Allow a list, never block a list. Never try unknown commands |

**Can it be broken for good?** We found no report of that. The cases above are lights that stay wrong, and owners got them back with a power-off, a new count or ASUS' software. unbrick says ["bricked"][unb], but means wrong light counts that it could put right. That is not proof that it can't happen.

## 8. What this means for Control Spawn

- **Now:** nothing changes. OpenRGB 1.1 drives this board and doesn't save.
- **Our own plugin (stage 4d)** needs only this list in the `asus-board` guard. Everything else is refused:

| Allowed | Exact shape |
|---|---|
| Firmware name | `EC 82`, rest 0 |
| Layout table | `EC B0`, rest 0 |
| What a channel is | `EC 31 <0 to 0F>`, rest 0, and `EC B1`, rest 0 |
| Direct mode | `EC 35 <known channel> 00 00 FF`, rest 0. The fifth byte must be 0 and the sixth must be FF |
| Colours | `EC 40`, zones 0 to 2 and 4, count 1 to 20, never past the zone's end |

- The [plan](../rust/lighting.md#5-our-own-plugin-for-asus-boards) should budget for 250 messages a second, or measure first.
- A different way may exist: the LampArray channel is a public standard. We don't know if our board offers it, or which lights it covers. It is on page 0x0059, which our [USB rule](../rust/peripherals.md#5-how-a-plugin-reaches-a-device) doesn't allow today.

**Not known, as far as we found:** the firmware and layout table of our board, whether its headers are in Gen1, its real speed, what `38` and interface 0 do, which memory `3F` writes to, and how often it can.

## 9. The safest next step

**Read what OpenRGB already asks for, and send nothing of our own.** On the owner's PC:

1. OpenRGB shows the firmware name as the board's **Version**. Write it down.
2. OpenRGB's detailed log (`--loglevel 6`) has the ["config table" lines][i4999]. Copy them. This needs one restart of OpenRGB, which sends its usual start-up messages again.

Positions 04, 0A and 10 of that table answer the Gen1 question. After that, the first test of our own should only send `EC 82` and `EC B0`, with OpenRGB closed, and only after the owner says yes.

## Where this comes from

Code links point to one fixed version, so they don't change. The recordings are attached to [OpenRGB 3929][i3929] (Z790-F, five files read) and [OpenRGB 5910][i5910] (X870-A). No licence is stated for them, so they are described here and not included. We couldn't open discussions on GitHub from here, only the projects' files.

[orgb-detect]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraUSBControllerDetect.cpp
[orgb-usb]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraUSBController.cpp
[orgb-h]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraUSBController.h
[orgb-main]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraMainboardController.cpp
[orgb-save]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/AsusAuraUSBController/AsusAuraUSBController/RGBController_AsusAuraMainboard.cpp
[orgb11-usb]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraUSBController.cpp
[orgb11-main]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Controllers/AsusAuraUSBController/AsusAuraUSBController/AsusAuraMainboardController.cpp
[orgb11-save]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Controllers/AsusAuraUSBController/AsusAuraUSBController/RGBController_AsusAuraMainboard.cpp
[orgb11-h]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Controllers/AsusAuraUSBController/AsusAuraUSBController/RGBController_AsusAuraUSB.h
[i3929]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/3929
[i4021]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/4021
[i4222]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/4222
[i4224]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/4224
[i4999]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/4999
[i5331]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5331
[i5759]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5759
[i5910]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5910
[i6038]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/6038
[i6233]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/6233
[m2272]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/2272
[m3556]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3556
[m3649]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3649
[m3752]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3752
[m3952]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3952
[m3971]: https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3971
[lctl]: https://github.com/liquidctl/liquidctl/blob/292dc561361cfbc0cdee155c26662131fe160989/liquidctl/driver/aura_led.py
[rgbc]: https://github.com/Romoslayer/rgb-control/blob/f7a4816c80f26d1ad275312e7b808dd214c149de/src/RgbControl.Core/Aura/AuraUsbController.cs
[rgbc-readme]: https://github.com/Romoslayer/rgb-control/blob/f7a4816c80f26d1ad275312e7b808dd214c149de/README.md
[frugal]: https://github.com/emaspa/frugalRGB/blob/b31e0a255046fdc3742856323d90a8b88028a2b1/crates/frugalrgb-core/src/controllers/aura.rs
[icue]: https://github.com/Hendrik4K/IcueAuraBridge/blob/4d46c6d5d25df52982a4db51fce806afd0546c8a/src/Devices.cs
[icue-readme]: https://github.com/Hendrik4K/IcueAuraBridge/blob/4d46c6d5d25df52982a4db51fce806afd0546c8a/README.md
[aal]: https://github.com/harwindersekhon/Asus-Aura-Linux/blob/9b1a5c4d6b0831dfc72d760ec407add013051ee3/aura
[aal-readme]: https://github.com/harwindersekhon/Asus-Aura-Linux/blob/9b1a5c4d6b0831dfc72d760ec407add013051ee3/README.md
[phos]: https://github.com/Expos-AI/Phosphor/blob/c583fb44a0702f3afaf779fd032cba9df09ce893/internal/aura/aura.go
[unb]: https://github.com/catpea/unbrick/blob/52ecc0c50a0c4113e1c40f9a24dbd9858f064f5e/README.md
[unb-disc]: https://github.com/catpea/unbrick/blob/52ecc0c50a0c4113e1c40f9a24dbd9858f064f5e/docs/DISCOVERY.md
[togg]: https://github.com/nicolaspaillard/Asus-ARGB-Toggler/tree/7dcf8d4668e211f9c04fb40b7d7d14cc1da6b7f8
[lite]: https://github.com/KatenShinMori/aura-lite-5050/blob/07046b6960839d219e37ac7072c85fd5c8c1182f/docs/wiki/USB-HID-Protocol-Reference.md
[spec]: https://rog.asus.com/motherboards/rog-strix/rog-strix-b850-f-gaming-wifi/spec/
[manual]: https://dlcdnets.asus.com/pub/ASUS/mb/SocketAM5/ROG_STRIX_B850-F_GAMING_WIFI/E24372_ROG_STRIX_B850-F_GAMING_WIFI_EM_WEB.pdf?model=ROG+STRIX+B850-F+GAMING+WIFI
