# Redragon Noctis K632NB PRO RGB: how its lights work

Research only, checked 2026-12-30. **Nothing was sent to the keyboard, and no Redragon software or firmware was downloaded or run.** No code was written for the app.

How sure we are:

- **Confirmed**: seen on a K632 PRO, by its owner or in that owner's USB recordings. Not yet checked on *this* keyboard.
- **Similar**: known from another Redragon keyboard with the same USB number.
- **Guess**: likely, but nobody has shown it.

## The short answer

| Question | Answer | How sure |
|---|---|---|
| What is 25A7:FA70? | The **wireless receiver** (the 2.4 GHz USB stick), not the keyboard on its cable | Similar: many keyboards use this same stick |
| What is it on the cable? | **258A:0049** | Confirmed |
| Which chip? | SinoWealth, probably the SH68F90A | Family confirmed, exact chip a guess |
| Does OpenRGB support it? | **No.** There is an open request with recordings | Confirmed |
| Is the light protocol known? | Partly: steady colour and brightness. Only on the cable | Confirmed |
| Are changes saved in the keyboard? | The known way almost certainly writes to its permanent memory each time | Similar |
| Can we send colours all the time? | **Not that way.** A live way may exist, but nobody has shown it is safe on this model | Similar |
| Can a wrong message break it? | **Yes.** It has happened to other Redragon keyboards with the same USB number | Similar |

## 1. Is it really the same keyboard?

Shops use the code K632NB-RGB-PRO for the [Noctis Pro with cable, 2.4 GHz and Bluetooth](https://redragonadria.com/product/noctis-pro-mechanical-gaming-keyboard-wired-2-4g-bt-red-switch/). We saw this only in search results and couldn't open the shop page. The keyboard in OpenRGB's request is the [Noctis K632 PRO with the same three modes](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5798). So it is very likely the same product, but the label underneath should settle it.

## 2. The two USB numbers

**25A7:FA70 is the receiver.**

- Owners of very different keyboards report this number for their 2.4 GHz stick: [Royal Kludge RK96](https://github.com/ferloom/Wireless-Device-Battery-Monitor/issues/137), [Redragon K607](https://github.com/ferloom/Wireless-Device-Battery-Monitor/issues/599), [Redragon K631 PRO](https://github.com/krisgfx9/Wireless-Device-Battery-Monitor/issues/3230). (Similar)
- One Tecware owner's PC lists [both at once](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/3637): 258A:0049 as the wired keyboard, and 25A7:FA70 as "Compx - 2.4G Wireless Receiver". (Similar)
- So this number says "a Compx receiver is plugged in". It doesn't say which keyboard is behind it.

**258A:0049 is the keyboard on its cable.** The K632 PRO owner [reported it](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5798), and their recordings show it too. (Confirmed)

- This number is shared as well: OpenRGB counts [14 Redragon models and 8 from other brands](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5951).
- 258A is [SinoWealth's number](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/PROTOCOL.md), a chip maker.

**Can the lights be set through the receiver?** Nobody has documented this.

- On the K631 PRO, the receiver [doesn't offer the settings channel](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/TROUBLESHOOTING.md) the cable has. (Similar)
- The receiver has a small private channel of its own, which takes [8 bytes at a time](https://github.com/ferloom/Wireless-Device-Battery-Monitor/issues/137). The cable's light messages are 1,032 bytes, so they can't simply be sent there. What the small channel does is unknown.
- Don't guess on it. The same page warns that some private channels are for firmware.

**So light control would need the USB-C cable.**

## 3. The chip

- **Confirmed:** the K632 uses the 258A number, and it answers in the same format as other SinoWealth keyboards.
- **Similar:** the K617, K618, K641 and others have an [SH68F90A, often labelled BYK916](https://github.com/carlossless/sinowealth-kb-tool/blob/8290646f382900d77cdbecd139e9669f07fd5d96/README.md). The K632 isn't in that list.
- **Guess:** the K632 has the same chip. We found no photo of its circuit board.

The receiver is from another company: it calls itself Compx.

## 4. Who supports it?

| Project | What it does for us | Licence |
|---|---|---|
| [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) | Doesn't support the K632. Has the [request and recordings](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5798) | [GPL-2.0-or-later](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/04aeccb4a1ec3804a7f2699224f4b36e0670113d/Controllers/SinowealthController/SinowealthControllerDetect.cpp). Facts only, no code |
| [slimani-dev/k631](https://github.com/slimani-dev/k631) | Redragon K631 PRO. **The closest match**: same message addresses as the K632 | [MIT](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/LICENSE). Its copies of Redragon's own data are a separate matter: don't take them |
| [ejrydhfs/k668-re](https://github.com/ejrydhfs/k668-re) | Redragon K668. Same style, **different addresses** | [MIT](https://github.com/ejrydhfs/k668-re/blob/5d6c2f18c4f9a4eed634fe1e2d4e72c85a1a3f5a/LICENSE), with the same warning about Redragon's data |
| [yourpwnguy/redragon-k617](https://github.com/yourpwnguy/redragon-k617) | Redragon K617, in Rust. **Different addresses** | [MIT](https://github.com/yourpwnguy/redragon-k617/blob/12a71c7a8f8b6a71894d1c7acc4238708d883735/LICENSE), but its pictures [belong to Redragon](https://github.com/yourpwnguy/redragon-k617/blob/12a71c7a8f8b6a71894d1c7acc4238708d883735/NOTICE) |
| [sinowealth-kb-tool](https://github.com/carlossless/sinowealth-kb-tool) (now "sinowisp") | A firmware tool. Used only for its chip list and to know what to block | [MIT](https://github.com/carlossless/sinowealth-kb-tool/blob/8290646f382900d77cdbecd139e9669f07fd5d96/LICENSE) |

Two more projects were not used as sources. [Fizz-Rgb-Driver](https://github.com/kayradivrik/Fizz-Rgb-Driver) is for the K617 and keeps its [licence in a subfolder](https://github.com/kayradivrik/Fizz-Rgb-Driver/blob/297be50114b7e9bc34493cc9c7a04f4bb0573a9a/Fizz-Rgb-Driver-main/LICENSE). [reddragon_web_controller](https://github.com/necrolingus/reddragon_web_controller) has no licence file that we found, so its code must not be copied.

The recordings were posted publicly on OpenRGB's site, with no licence stated. This page describes what is in them and doesn't include them.

## 5. What the messages look like

All of this is for the **cable**. We read it from the K632 PRO recordings in [OpenRGB #5798](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5798): five of light changes, and a startup one from its comments. Numbers starting with 0x are hexadecimal. Positions count from 0 and include the first byte.

### The channels (confirmed)

At startup the keyboard tells the PC which private messages it takes. All are "feature reports" on page 0xFF00, on its second USB interface:

| Report | Size with its number | Use |
|---|---|---|
| 5 | 6 bytes | Short requests, such as "show me your settings" |
| 6 | 1,032 bytes | Reading and writing whole blocks of settings |
| 8 | 382 bytes | Not used in any K632 recording we read. On similar models: live colours |

It doesn't list Windows' own lighting standard (LampArray, used by Dynamic Lighting), so that route is closed on the cable.

### The blocks (confirmed)

| Message starts with | What it does |
|---|---|
| `05 83 C6` | Ask for the light settings. The answer comes on report 6 |
| `06 03 C6` | **Write** the light settings |
| `06 08 C8 00 40` | **Write** the colour table |
| `05 84 D8` | Ask for the key map: which key types which letter |
| `06 04 D8 00 40` | **Write the key map. Dangerous, and lights don't need it** |

The K631 PRO uses [exactly these addresses](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/VENDOR.md). The K617 and K668 use others (B6, B8, D4). That difference matters: see section 7.

### Colour, brightness and effects

| What | Where | How sure |
|---|---|---|
| Steady colour | Colour table, positions 0x1D to 0x1F: red, green, blue. Recorded red was `FF 00 00`, blue `00 00 FF`, green `00 80 00` | Confirmed |
| Brightness of the steady colour | Settings, position 0x27, second half of the byte: 0 at the lowest, 4 at the highest | Confirmed |
| Which effect is on | Settings, position 0x15. Steady colour is 1 | Confirmed for 1 only |
| The other effects | 1 to 20 are built in (2 is breathing, 3 is rainbow, and so on), 21 is "your own colours" | [Similar, K631 PRO](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/SETTINGS.md) |
| Speed | Same byte as brightness, first half | [Similar, K631 PRO](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/SETTINGS.md) |

For one change, Redragon's program reads the settings, writes the colour table, then writes the settings back with the change. That takes about a third of a second.

### Live colours (similar only)

On the K631 PRO, report 8 carries [one colour for each light](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/PROTOCOL.md), shows it at once, and isn't saved. The K632 lists a report 8 of the same size. But:

- Nobody has published a test of it on a K632, or which light is which key.
- On a K617, some colours sent this way made the keyboard [disconnect and restart](https://github.com/yourpwnguy/redragon-k617/blob/12a71c7a8f8b6a71894d1c7acc4238708d883735/docs/PROTOCOL.md).

## 6. Does it wear out the memory?

**Treat every settings or colour write as wear.**

- **Similar:** on the K631 PRO these same blocks are [permanent (flash) memory](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/SETTINGS.md), and a saved effect came back after unplugging.
- **Confirmed:** a K632 gave back its saved values when asked. That fits, but nobody has shown the unplug test for it.
- **Unknown:** how many writes it survives. We found no figure for this chip.

An example with **made-up limits**, only to show the size of the problem. At 5 changes a second, a limit of 10,000 writes is reached in about 33 minutes, and 100,000 in under 6 hours. An effect that follows the PC's lights must never use this route.

Report 8 is said [not to touch permanent memory](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/PROTOCOL.md) on the K631 PRO. For the K632 that is a guess.

## 7. What could break it, and how to avoid it

| Danger | What is known | How we avoid it |
|---|---|---|
| **Code for another keyboard with the same USB number** | OpenRGB code for another brand [broke a K618 and a K621](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5951) | Never go by the USB number alone. Ask the user for the model, and check the answers too |
| **An old OpenRGB** | [Version 0.7](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_0.7/Controllers/SinowealthController/SinowealthControllerDetect.cpp) still has that code switched on. It is off in [0.8](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_0.8/Controllers/SinowealthController/SinowealthControllerDetect.cpp) and in [1.1](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Controllers/SinowealthController/SinowealthControllerDetect.cpp), the one Control Spawn uses | Never run 0.7 or an old test build with the cable in |
| **A write to the wrong address** | On the K631 PRO, a wrong address [overwrites the keyboard's own program](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/PROTOCOL.md). It says B6 holds program code there, while the K617 and K668 keep their light settings at B6 | Allow only the exact messages known for this model |
| **Writing the key map** | A bad one [wipes the layout](https://github.com/ejrydhfs/k668-re/blob/5d6c2f18c4f9a4eed634fe1e2d4e72c85a1a3f5a/README.md), and the keyboard stops typing properly (K668) | Never write it |
| **Replaying a recording** | The K632 recordings come from two firmware versions (1.03 and 1.04), and their key maps differ | Never replay. Read this keyboard's own settings, change only the light bytes, write them back |
| **Firmware mode** | One short message, report 5 with `75`, [starts it](https://github.com/carlossless/sinowealth-kb-tool/blob/8290646f382900d77cdbecd139e9669f07fd5d96/src/device_selector.rs) on this chip family | Block it by name. Never try unknown commands "to see what happens" |
| **Trusting a late answer** | The K631 PRO can [answer the question before](https://github.com/slimani-dev/k631/blob/9c26bcd8ab39a2b25e4ee57a20121f21d9ef43e8/docs/VENDOR.md). Writing that back would put the wrong data in place | Check that each answer matches its question. If not, stop |
| **Redragon's own program** | In the startup recording, opening it was followed by writes to the colour table, key map and settings | Don't run it beside our app |

**A guess that fits all this:** the code that broke the K618 and K621 writes to B6, B8 and BC. If those hold program code there, as B6 does on the K631 PRO, that would explain the damage. The K632 uses the K631 PRO's addresses, so assume **K617 and K668 code is dangerous for it**.

A broken keyboard may need its firmware rewritten, so prevention is the plan.

## 8. What this means for Control Spawn

- **Now:** no keyboard lights. Through the receiver there is no known way.
- **Possible later, on the cable:** choose a steady colour and brightness, and save it with a button. No sliders that write while you drag, and no writes from rules or effects.
- **Following the PC's lights:** only if report 8 is shown to work safely on a K632.
- It fits the `pattern` guard in the [peripherals plan](../rust/peripherals.md#5-how-a-plugin-reaches-a-device): only exact, reviewed messages get through.

What nobody has documented, as far as we found: lights through the receiver, report 8 on a K632, its key-to-light map, its exact chip, and how many writes it survives.

## 9. The safest next step

**Look, and send nothing.**

1. Read the label under the keyboard. Write down the full model.
2. Close any Redragon program, and any OpenRGB you installed yourself. Leave Control Spawn running: it looks after your fans, and the OpenRGB 1.1 it uses has the dangerous code switched off.
3. Plug in the USB-C cable. If the keyboard has a mode switch or key, choose wired.
4. In Device Manager, open **Keyboards**, double-click each entry, then **Details**, **Hardware Ids**. Look for `VID_258A&PID_0049`, and note the `REV_` number if it shows one.
5. Send us the label and that line. Then unplug the cable if you like.

If it says 258A:0049, this page applies. If it says anything else, stop: most of section 5 may be wrong for your keyboard.

After that, wait for OpenRGB. Its developers are [comparing these models](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5798) and working on a [way to ask which one you have](https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/3714). If we ever test ourselves, the first test should only read the settings, and only after you say yes.
