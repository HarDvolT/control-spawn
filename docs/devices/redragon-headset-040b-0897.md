# Redragon wireless headset (dongle 040B:0897): how it talks to the PC

Research only, checked 2026-12-30. **Nothing was sent to a headset or dongle, and no Redragon, Havit or XiiSound software was downloaded or run.** No code was written for the app.

**Two things are still open: the exact model of this headset, and whether its dongle really is 040B:0897.** If the number is different, most of this page doesn't apply. Section 8 shows how to check.

How sure we are:

- **Confirmed**: seen on a Redragon headset with this dongle by its owner, or read by us in a project's own code. Not yet checked on *this* headset.
- **Similar**: known from another brand's headset with the same dongle number, mostly the Havit Fuxi-H3 and Fuxi-H7.
- **Guess**: likely, but nobody has shown it.

## The short answer

| Question | Answer | How sure |
|---|---|---|
| What is 040B:0897? | A ready-made wireless sound dongle by XiiSound, on Weltrend's USB number. Many brands sell it | Confirmed |
| Does the number tell us the model? | **No.** At least six Redragon models use it. The name Windows shows is a better clue | Confirmed |
| Battery level through the dongle? | **No known way.** It doesn't send it by itself, and nobody has published a question that gets it | Confirmed for "not by itself" |
| Charging state? | The same: no known way | Confirmed for "not by itself" |
| Battery level over Bluetooth? | Yes on the H510-PRO, in steps of 10% | Confirmed by one project |
| Microphone mute? | Windows can mute the microphone. The headset's own mute key sends a key press | Key press: similar |
| Lights? | **Nobody has documented this** | - |
| Does HeadsetControl support it? | **No** | Confirmed |
| Can a wrong message break it? | **Probably.** The same private channel carries firmware updates, and one harmless-looking message stopped the sound until the dongle was replugged | Similar |

## 1. Which headsets use this dongle

**Redragon**

| Model | Evidence |
|---|---|
| H510-PRO (Zeus Pro) | [Owner's device list](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/160), and a [Linux listing](https://github.com/marciocorbolan/redragon-zeus-pro-h510-pro-linux-audio-fix) that shows the name |
| H541-PRO (Cragblade Pro) | [Owner's device list](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338). The same number on the dongle **and** on the cable |
| H848 | [Owner's device list](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/2637) |
| H831 Fury | [Scan by a battery app](https://github.com/battery-hub/battery-hub/issues/382) |
| H878 | Named in the [Linux kernel's own code](https://github.com/torvalds/linux/blob/f69035c81d74357401522b7e4275fa6d7f482a85/sound/usb/mixer_quirks.c#L4608-L4616) |
| H838-PRO | [Form reports](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/561) only. The weakest evidence here |

The list is surely incomplete. Redragon may also sell wireless headsets with another dongle; we found no proof either way.

**Other brands**

| Brand and model | Evidence |
|---|---|
| Havit Fuxi-H3 | [Owner's research](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056) |
| Havit Fuxi-H7 | [Protocol notes](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/docs/protocols/fuxi-h7.md) |
| H2002d Pro (a Havit model name) | [Form report](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1391) |
| Rexus DAXA SL1 | [Owner's report](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/216) |
| HATOR Hyperpunk | [Owner's comment](https://github.com/battery-hub/battery-hub/issues/18) |
| SIGNO WP-601 | [Named by a battery app](https://github.com/ChampWinai/Battery) |
| "Vault White", brand not stated | [Form report](https://github.com/ferloom/Wireless-Device-Battery-Monitor/issues/305) |

**Who makes it.** 040B is [Weltrend Semiconductor's number](https://github.com/usbids/usbids/blob/master/usb.ids). The dongle itself gives its maker as ["XiiSound Technology Corporation"](https://github.com/HeyOkay/HaloBattery/issues/749). The exact chip isn't documented.

**Telling them apart.** The product name is often useful: owners report "H510-PRO Wireless headset", ["H541-PRO Wireless headset"](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338) and ["Fuxi-H3"](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/675). One report shows only ["2.4G Wireless headset"](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/995), so it can't be the only check.

## 2. What the PC sees

The dongle shows up as several parts:

| Part | What it is | Sizes |
|---|---|---|
| Interfaces 0 to 2 | Ordinary USB sound: speakers and microphone | [Similar, Fuxi-H7](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/docs/protocols/fuxi-h7.md) |
| Interface 3, page 0x000C | Media keys from the headset | 3 bytes in. [Confirmed, H541-PRO](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338) |
| Interface 3, page 0xF100 | A private channel | 13 bytes in, 65 bytes out. [Confirmed, H541-PRO](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338) |

- Some reports give [9 bytes in](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/2637) instead of 13. Even one model, the H510-PRO, [appears with both](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/438). So there are probably several firmware versions (guess).
- On a Fuxi-H3, the private channel describes itself as [one message each way, both number 1](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7039915730): 12 bytes in and 64 out, plus the number. It doesn't list the standard USB battery page. (Similar)
- On the H541-PRO's cable the private channel takes [64 bytes instead of 65](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338). Dongle and cable are not identical, even with the same number. (Confirmed)

## 3. What can be read or changed

### Battery and charging

**Through the dongle: nobody has shown a way.**

- **It sends nothing by itself.** One H510-PRO owner recorded the USB traffic at low battery, at an empty battery and while plugging in the charger, and [saw no battery message](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/160). Another person [went through five of those recordings](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/438), two of them ten minutes of idling, and found none either. (Confirmed)
- **Listening gives nothing.** The private channel stayed silent on an [H541-PRO, also while charging on the cable](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338) (confirmed), and for two minutes on a [Fuxi-H3](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7039915730) (similar).
- **Havit says no.** Its support told an owner that the Fuxi-H3 dongle [doesn't pass the battery to the PC](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7070122136), and that new firmware can't add it. That is one emailed answer about one model, not a statement about Redragon. (Similar)
- **What stays open:** a hidden question might exist. The person who read the H510-PRO recordings [didn't rule it out](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/438). One maintainer states flatly that there is ["no readable battery channel"](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/480), which goes further than the tests we found.

**Over Bluetooth: yes, on some models.** One app shows the H510-PRO's battery in [steps of 10%](https://github.com/lucasdavi99/battery-monitor/blob/972bb0198bf0e4aadd9226dbb80320d8c4d6d026/README.md), which Windows gets from the headset's hands-free (phone call) profile. (Confirmed by that project, not by us)

- The headset must be connected by Bluetooth. On a Fuxi-H3, Bluetooth and the dongle [can't be used at the same time](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7039915730). Whether Redragon models can do both isn't documented.
- Charging state over Bluetooth isn't documented.

**Beware of apps that show a number anyway.** Zeus Pro Suite shows a battery percentage for the H510-PRO, but its manual says it is [estimated from the time used](https://github.com/dhia1456/zeus-pro-suite-english/blob/main/docs/USO.md).

### Microphone mute and volume

- **From the PC:** Windows can mute the microphone and set the volume without the private channel. One Havit app does it [only through Windows' sound settings](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/src-tauri/src/devices/fuxi_h7/windows_audio.rs). (Similar, Fuxi-H7)
- **From the headset:** its keys arrive as media keys. On a Fuxi-H3, `02 00 04` is [phone mute](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7039915730). The same owner saw `02 02 00` and `02 00 00`, but didn't say which key they were. (Similar)
- **That is a key press, not a state.** Nobody has shown how to ask "is the microphone muted now?". If the headset mutes inside itself, Windows may not know (guess).
- **Volume can misbehave.** Linux developers found that on this chip the volume control [acts like a mute switch below its maximum](https://github.com/torvalds/linux/blob/f69035c81d74357401522b7e4275fa6d7f482a85/sound/usb/mixer_quirks.c#L4608-L4616). Linux now keeps it at maximum and changes the volume in software. Whether Windows users notice this isn't documented. (Confirmed on Linux, H878)

### Lights

**Nobody has documented this.** Zeus Pro Suite's notes say it [sends no light commands](https://github.com/dhia1456/zeus-pro-suite-english/blob/main/docs/DESENVOLVIMENTO.md) because no protocol is known, and that the H510-PRO's colours are [changed on the ear cup](https://github.com/dhia1456/zeus-pro-suite-english/blob/main/docs/USO.md). Whether the dongle can reach the lights at all is unknown.

### Equaliser, surround and sidetone

For the Fuxi-H7, the notes place these [in the PC's sound software, not in the headset](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/docs/protocols/fuxi-h7.md). (Similar) So there is probably nothing to set on the headset itself (guess).

## 4. The messages on the private channel

**All of this comes from Havit headsets and Havit's programs. None of it was shown on a Redragon.** Numbers are hexadecimal. Every message starts with `01`, the message number. The next byte is the command.

| Command | What it seems to be | Evidence | Safe? |
|---|---|---|---|
| `01 00`, rest zeros | Asks for the version, and seems to **prepare an update** | [Sent once to a real Fuxi-H3](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7025413124) | **No** |
| `01 01` | **Writes firmware**, in 1 KB blocks | [One person's reading](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7025413124) of Havit's updater. Never tested | **Never** |
| `01 08`, a checksum, then random bytes | A lock-and-key check, so that the 7.1 sound software runs only with this dongle | Read from Havit's program by [one owner](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7025413124) and by [havit-console](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/docs/protocols/fuxi-h7.md) | Unknown |

**The one recorded answer.** Command `00` got back `01 64 7E 9F 59 00 00 00 00 24 AE 30 EA`. The owner reads `64` as the version and `7E 9F` as the start value for scrambling the update. The battery was at 50% (`32`) at the time, and no byte matched. The sound then stopped, and the dongle ignored the next request until it was [unplugged and plugged in again](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056#issuecomment-7025413124).

**The answer to command `08`.** Counting from 0, bytes 5, 6 and 7 combined with XOR should give `C9`. Neither source shows a recorded answer. havit-console takes a valid one as a sign that the [headset is connected](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/docs/protocols/fuxi-h7.md), but nobody has shown a test with the headset off.

**Where the sources disagree.** havit-console writes the first byte of command `08` as `00`, while the Fuxi-H3's own description says message number 1. Its notes also list battery and charging among the things the hardware offers, but give no message for them. Treat its battery line as unproven.

**A trap.** The same research page describes a [real battery question](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056), with percent and charging in one byte. It belongs to other Havit dongles (3206 and 373B numbers), which work in another way. It isn't for 040B:0897.

## 5. What only reads, and what changes something

| Action | Effect |
|---|---|
| Reading the USB number, name and channel list | Only reads |
| Listening without sending | Only reads. Gives nothing on the private channel |
| Reading the battery Windows already knows, over Bluetooth | Only reads |
| Volume and microphone mute through Windows | Changes a normal sound setting. Easy to undo |
| Command `08` | Seems to save nothing (guess). Never proven harmless |
| Command `00` | Looks like a question, but **changes the dongle's state** (similar). No lasting damage was reported |
| Command `01` | **Writes permanent memory** (similar, untested) |
| Any other command | **Unknown** |

We found no message that saves a normal setting, such as a colour.

## 6. What could go wrong

| Danger | What is known | How we avoid it |
|---|---|---|
| **Overwriting the firmware** | Havit's update tool accepts [any dongle with 040B:0897](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/1056) and the right message sizes. A Redragon has the same number and sizes, so it might accept it too (guess) | Never run an update tool or "driver checker" of another brand. Never replay its messages |
| **Guessing commands** | `00` and `01`, the first two anyone would try, are the update commands | Never try numbers "to see what happens" |
| **Sound stops** | It happened after a single command `00`. Unplugging fixed it | Don't send it, also not to read the version. Windows shows a revision number without it |
| **The wrong model** | One number, many headsets, and at least two message sizes | Never go by the USB number alone |
| **A made-up battery level** | Some apps show an estimate | Show "unknown", never a guess |

We found no report of a dongle that was actually broken this way. We also found no published way to repair one.

## 7. Who supports it?

| Project | What it does with 040B:0897 | Licence |
|---|---|---|
| [HeadsetControl](https://github.com/Sapd/HeadsetControl/tree/8607b295be4866fd8b7c1dc2993a82a1eef2d780) | **Nothing.** We searched its code of 2026-12-29 for the number and for Redragon, Havit, Weltrend and XiiSound: no match. An owner's test also said ["No supported device found"](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/338) | [GPL-3.0](https://github.com/Sapd/HeadsetControl/blob/8607b295be4866fd8b7c1dc2993a82a1eef2d780/license). Facts only, no code |
| [BatteryHub](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor) (Wireless-Device-Battery-Monitor) | Lists it as [not supported](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/pull/1585). Its issues are our main source | GPL-3.0. Facts only, no code |
| [HaloBattery](https://github.com/HeyOkay/HaloBattery/issues/749) | Leaves this dongle alone on purpose | Not checked |
| [battery-monitor](https://github.com/lucasdavi99/battery-monitor/blob/972bb0198bf0e4aadd9226dbb80320d8c4d6d026/shared/src/commonMain/kotlin/com/example/batterymonitor/driver/RedragonH510ProDriver.kt) | H510-PRO: battery over Bluetooth. On the dongle it shows only that it is there | No licence found, so don't copy its code |
| [havit-console](https://github.com/emirhannaneli/havit-console) | Fuxi-H7: volume, mute and microphone through Windows. In its headset code we found nothing that uses the private channel | [MIT](https://github.com/emirhannaneli/havit-console/blob/dafe69497aa887fc8bbea00a4c724cabf724d744/LICENSE) |
| [zeus-pro-suite](https://github.com/dhia1456/zeus-pro-suite-english) | H510-PRO: sound through Windows, battery estimated | [MIT](https://github.com/dhia1456/zeus-pro-suite-english/blob/main/LICENSE) |
| [redragon-hs-companion](https://github.com/cristianocps/redragon-hs-companion) | Volume on Linux, for the H878, H848 and H510. Nothing for battery or lights | [MIT](https://github.com/cristianocps/redragon-hs-companion/blob/9b4eb91f7c3ccad3db84ca662f42b8d6484f7f7d/LICENSE) |
| [Linux kernel](https://github.com/torvalds/linux/blob/f69035c81d74357401522b7e4275fa6d7f482a85/sound/usb/mixer_quirks.c#L4608-L4616) | Works around the volume fault | GPL-2.0. Facts only, no code |

## 8. The safest next step

**Look, and send nothing.**

1. Read the label on the headset, the dongle and the box. Write down the full model, for example H510-PRO.
2. Plug in the dongle and switch the headset on.
3. In Device Manager, open **Sound, video and game controllers**. Double-click the headset, then **Details**, **Hardware Ids**. Look for `VID_040B&PID_0897`, and note the `REV_` number and the name Windows shows.
4. Does the headset have Bluetooth? If so, connect it that way once and see whether Windows' Bluetooth settings show a battery level.
5. Send us the model, that line, and what Bluetooth showed.
6. **Don't install a firmware updater or "driver checker"** for this headset, whatever the brand.

If the number isn't 040B:0897, stop: sections 2 to 6 may be wrong for your headset.

## 9. What this means for Control Spawn

- **Now, through the dongle:** the name of the headset, and volume and microphone mute through Windows. "Dongle plugged in" doesn't mean "headset switched on", so the app shouldn't claim that.
- **Battery:** "unknown" on the dongle. If the headset has Bluetooth, the level Windows shows is the only route with evidence behind it.
- **The mute key:** we wouldn't read it. The [peripherals plan](../rust/peripherals.md#5-how-a-plugin-reaches-a-device) never opens page 0x000C, because any program could read media keys there.
- **Lights:** nothing.
- **The private channel (0xF100):** keep it closed. No known message on it is both useful and proven safe, so there is nothing to put on the allow list.

This changes only if someone publishes a recording of a program that shows the real battery level of a 040B:0897 headset. Owners say there is [no such program for the H510-PRO](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/160) or the [H848](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/2637).

What nobody has documented, as far as we found: a battery or charging question, a way to read the mute state, any light message, the exact chip, and any private message on a Redragon.
