# ASUS Aura plugin: the light controller's messages

This code knows the "language" of the ASUS Aura light controller with USB ID `0B05:19AF`. It sits on the board of the owner's PC and on many other ASUS boards. The code builds the messages to the chip and reads its answers, all as plain bytes.

> **Not tested on any real device.** All tests use made-up data. Nothing was sent to a board.

It opens no USB device, no network and no file, and it has no clock. The app moves the bytes and says what time it is.

## What it can do

- **Ask:** the firmware name, the layout table, and what each channel is.
- **Read the number of lights:** only for the board's own lights. For the headers (the plugs for fans and strips) see below.
- **Set colours directly**, always for a whole header or the whole board.

## What it can never do

- **Save anything in the chip.** The messages `3F`, `3E`, `36`, `38`, `3B` and `52` don't exist here, and byte five of `35` is always 0. Code outside this folder can't build or change a message: the compiler refuses it, and tests prove that.
- **Send faster than one message every 4 ms**, so at most 250 a second. Messages only come out one at a time, when they are due.
- **Drive a board in Gen2 or an unknown mode.** It says why, and the board stays with OpenRGB. That goes for the whole board, even if only one header is in Gen2, because two programs on one chip make the lights flicker.

Once a message is handed out, the app has the bytes. So the app's own guard (`asus-board` in the plan) must still check each one, and must use one `Sender` for each device.

## Two numbers that look the same but aren't

| Type | Meaning | Comes from |
|---|---|---|
| `HeaderMaximum` | The **most** lights a header can drive | The chip |
| `ConnectedLights` | How many lights are **really connected**, 1 to 120 | **The user** |

In Gen1 mode the chip can't know what is connected. The app has to ask the user. `ConnectedLights` can't be 0 and can't be more than the chip's maximum.

## The trap: channels

Boards with the same USB ID, and even the same firmware name, need different channel numbers. A wrong one gives no error, only no light. So there is no default. The app picks one of these on purpose:

| Choice | What is known |
|---|---|
| `ChannelMap::rog_strix_b850f_as_seen_after_openrgb_start()` | 0 for the board, 1, 2, 3 for the headers. It works on the owner's board **after OpenRGB's own start-up**. Without that: unconfirmed. Wrong on some other boards |
| `ChannelMap::from_chip_list(...)` | All channels that the chip lists. The most general way, but unconfirmed on our board |

## How the app uses it

1. Check `is_light_controller`. Never open the other page (`0x0059`) of the same chip: OpenRGB waited there forever.
2. Read and throw away everything the device has already sent. An old answer can look like a new one.
3. Make one `Sender`. Call `ask` with `FirmwareName`, then with `LayoutTable`.
4. Call `next` in a loop, with the time from a clock that never jumps:
   - `Send(message)`: write all 65 bytes, then call `sent`, or `failed` if it didn't work.
   - `Wait(time)`: call again after that time.
   - `NoAnswer(question)`: the chip didn't answer within a second.
   - `Unfinished`: call `sent` or `failed` first.
   - `Idle`: nothing to do.
5. Give every report from the device to `receive`. `Ok(None)` means "not the answer, keep waiting".
6. Check the board's name, the firmware name **and** the layout table. If one is unknown or has changed, leave the board to OpenRGB.
7. Build a `Board` from the layout, a channel map and the user's light counts. Give it to `drive`.
8. Call `show` with new colours whenever you like. The first time, name every zone the board has.
9. Ask the user once: "Do you see red?" The chip never says whether a light is really on.
10. After sleep or after plugging in: `woke_up`, with the time of now. Before OpenRGB takes over: `stop`, then go on until `Idle`.

The `Sender` takes care of the rest:

- If a picture is still waiting, the newest one replaces it. A picture that has started is finished first.
- A zone that didn't change is skipped. A still picture is repeated every 2 s.
- Direct mode is switched on with the first colours, and again after 5, 10, 15, 20 and 30 s, because one board ignored it for the first 12 s.

## First live test

Everything here is **unconfirmed** on our board. Go in this order, only on the owner's PC, and stop at the first surprise.

**Step 1. Send nothing of our own.** Read OpenRGB's "Version" and the "config table" lines in its detailed log (`--loglevel 6`).

- [ ] The firmware name. We don't know it.
- [ ] Positions `04`, `0A`, `10`: is `00` really Gen1, and are all three headers in Gen1? Sources disagree whether Gen2 is `01` or `02`. We refuse both.
- [ ] Positions `06`, `0C`, `12`: is the maximum 120 (`78`)?
- [ ] Positions `02`, `1B`, `1D`: do the number of headers, board lights and 12 V headers fit our board?
- [ ] Is page `FF72` on USB interface 2, with usage `00A1`? That was seen on a B850-G.

**Step 2. Only `EC 82` and `EC B0`.** Only after the owner says yes, and with OpenRGB, ASUS' service and iCUE closed.

- [ ] Are answers 65 bytes long, with the `EC` in front?
- [ ] Does the firmware name start right behind `EC 02`? The page doesn't say. This is our reading.
- [ ] Are the name and the table the same as in OpenRGB's log?
- [ ] Is one second long enough to wait? That number is our choice.

**Step 3. The channel list.** Sixteen more questions, which change nothing.

- [ ] Is the kind (`1x` board light, `2x` header) the byte right behind the channel number? The page doesn't say. This is our reading.
- [ ] What comes back for a number that isn't used?
- [ ] Does the list fit 0 for the board and 1, 2, 3 for the headers?

**Step 4. First colours.** OpenRGB has run since the PC was switched on, and is now closed. One header, all red.

- [ ] Does the user see red, on this header only, up to the last light? Then green and blue, then the next header, then the board. The board's own lights and other headers with a count may go dark until they get colours too, because `drive` switches all of them to direct mode.

**Step 5. The same without OpenRGB.** Switch the PC off completely, keep OpenRGB from starting, and switch it on again.

- [ ] Do the channels 0 and 1, 2, 3 still work? OpenRGB sends `EC 52 53 00 01` at its start and we never do. If there is no light, try the chip's own list. If that fails too, leave the board to OpenRGB. Don't add that message.
- [ ] Does our board also ignore direct mode for a while after it starts? And after sleep? That it happens after sleep is a guess.
- [ ] Are our times for switching it on again (0, 5, 10, 15, 20, 30 s) good, and does the picture stay calm when it happens?

**Step 6. Speed.** The page saw 0.46 ms for each message on one board and 4 ms on another. We assume the slow one.

- [ ] Measure how long one written message takes, for a few thousand messages.
- [ ] One picture is 6 messages. Are about 41 pictures a second reached, and does no part go missing in one hour?
- [ ] A faster limit needs a change in this code (`MESSAGE_GAP`) after the measurement. The app can't raise it.

**Step 7. Leaving.**

- [ ] Do the colours stay when we stop sending? And are they gone after a complete power-off? Then nothing was saved.
- [ ] Does OpenRGB take over again without trouble?

## Source

All facts come from [docs/devices/asus-aura-19af.md](../../docs/devices/asus-aura-19af.md), which describes them in the project's own words. No code was copied, and no other program's code was opened for this.

## Run the tests

In this folder:

```
cargo test --locked
```

The tests that must *not* compile name their error code, but normal Rust only checks that they fail. To check the codes too, set `RUSTC_BOOTSTRAP=1` and run `cargo test --doc --locked`.
