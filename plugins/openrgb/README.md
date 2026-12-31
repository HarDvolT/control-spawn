# OpenRGB plugin

OpenRGB is a separate program that knows how to drive the lights of many PC parts. This code speaks its network language: it builds the messages and reads the answers, all as plain bytes. It is the Rust version of `OpenRgbProtocol.cs` and `OpenRgbClient.cs`.

It opens no connection. The app connects to OpenRGB, sends the bytes and hands the answers back.

**As a plugin it finds the lights, passes on the colours that the core draws, and tells OpenRGB how many lights hang on a connector when the user said so.** The core lets colour and resize messages through only when the user switched that on and today's app doesn't run: two programs at once would make the lights flicker.

**When Windows won't show the core which program listens,** such as one started by today's app or by Windows, the lights are found and shown but can't be changed. The core then passes on only the messages that ask about them ([how](../../docs/rust/lighting.md#who-listens)).

## Tested or not

| What | State |
|---|---|
| Automatic tests with a pretend server and made-up devices | Pass, with 20,000 damaged conversations among them |
| **A real OpenRGB 1.1**, built from its source, on Linux, with its own pretend devices | By hand on 2026-12-30: list, direct colours, one zone, set a mode, resize a connector, and read back the result. Also while OpenRGB kept searching for devices |
| A real OpenRGB 0.9, the same way | List, direct colours, one zone and set a mode work. **Resizing doesn't:** 0.9 itself crashed when its pretend strip went to 30 lights. A separate small script with the same message crashed it too, and 1.1 takes that message fine. From its source, the fault is in 0.9's code for that pretend strip |
| OpenRGB 1.0 | Not run. Its protocol document is the same as that of 1.1 |
| OpenRGB 0.8 and older | Not run. Only the pretend server |
| **Real lights**, OpenRGB on Windows, the owner's PC | **Not tested at all** |
| The plugin with the app's core | Automatic tests with a pretend OpenRGB on a real connection: not there yet, found, a longer list, closed, and back again. Colours reach every device, also after OpenRGB forgot them, and none go out while today's app has the lights. A pretend check that calls OpenRGB hidden, then proven: only questions first, then a new connection and the list again before the first colour |
| The plugin in its sandbox | On GitHub's Windows machine, with a pretend OpenRGB |

## What it can do

- Say hello and agree on a version.
- List devices with their zones, lights, modes and colours.
- Set the colours of a device or of one zone.
- Switch a device to direct colours, or to one of its own effects.
- Tell OpenRGB how many lights hang on a connector.

Nothing else can be built here: no profiles, no settings, no bus access.

## It never saves to a device

The "save" message doesn't exist in this code. That alone isn't enough, because some devices have modes that save **by themselves** each time they change. OpenRGB marks those. This code refuses to choose such a mode, and refuses to send colours while a device is in one (`SavesToDevice`).

So a device that has nothing but such modes can't be driven. The C# version does drive it, which can wear out its memory.

Some drivers save without that mark. Devices on [core's list](../../docs/rust/lighting.md#devices-that-save-without-saying-so) are shown and get nothing, with "Left alone: each new colour may wear out its memory". The plugin builds the same list file as core; core is the one that decides.

**To check on the owner's PC: the Corsair RAM.** In OpenRGB's source its direct mode doesn't save, but only newer light chips get that mode. On an older one OpenRGB picks a mode that saves, and this code would leave the RAM alone. OpenRGB's window shows it: is "Direct" in the RAM's list of modes? For the board's and the graphics card's lights, the source has no mode that saves by itself.

When asked for direct colours, OpenRGB picks the mode itself: "Direct", else "Custom", else "Static", and only one that is set to our own colours at that moment. This code works out the same pick and refuses if that mode saves.

Three limits: we rely on OpenRGB's mark being right, versions before 0.7 may not send it, and we only know the modes as they were when the list was last read. If another program changes one after that, OpenRGB's pick can differ from ours.

## Versions

| OpenRGB | Speaks up to | We use |
|---|---|---|
| 1.0 and 1.1 | 6 | 3 |
| 0.9 | 4 | 3 |
| Older | 0 to 3 | the same as it does |
| Newer than today | more | 3, as long as it still steps down |

We ask for 3, as the C# version does. A server steps down to what the client asks for. Messages we don't know are skipped. If an answer has another shape than expected, the connection ends with an error, never with a guess.

Version 6 gives each device a fixed number, so a device can't be mixed up when the list changes. That is a good reason to move up later.

## How to use the messages

`plugin.rs` does all of these. It resizes only when core asks, [once for each try](../../docs/rust/lighting.md#how-many-lights-hang-on-a-connector).

1. `Client::connect` gives the first bytes. Everything that comes back goes into `receive`, which says what to send and what happened.
2. If nothing comes within `reply_timeout`, call `no_answer`. `NoGreeting` means: new connection, then `connect_oldest`.
3. After `Event::ListChanged`: `refresh`, at most once a second. Don't reconnect, that makes the lights flash.
4. An error from `receive` or `no_answer`, or `NoAnswer` from `refresh`, ends the connection. Wait 5 s, as today, and start over.
5. For colours, after `Event::Devices`: `set_direct_mode` once for each device, then `set_colors`. A device with a mode that saves is asked again first, with `check`, when its last answer is 2 s old.
6. After `resize_zone`: `refresh`, then check the zone. OpenRGB says nothing when it refuses, and nothing when it needs longer, so look a few times. Don't try again and again: each try sets the device up again.

Names and serial numbers come from the server as they are. The plugin makes a device's name from them that stays the same after a restart, and never passes on a serial number.

## What the real OpenRGB taught us

The document doesn't say this, and OpenRGB 1.1 does it:

- Answers about different devices can overtake each other, and overtake the device count.
- A question about a device it is still setting up can stay without an answer for good. So `no_answer` asks for the list once more before it gives up.

## Different from the C# version

- Late and lost answers no longer end the connection.
- It waits 2 s for an answer, not 5.
- Limits: 256 devices (was 4,096), 4 MB for a message (was 16), 16 MB for the whole list (was none).
- Unknown messages are skipped. C# gave up on them.
- The colours for a zone must be as many as its lights.
- A mode can only get settings the device offers.
- Nothing that a device would save.

## Sources

- Our own C# code.
- OpenRGB's public [protocol document](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Documentation/OpenRGBSDK.md) and [description of devices](https://gitlab.com/CalcProgrammer1/OpenRGB/-/blob/release_1.1/Documentation/RGBControllerAPI.md).
- OpenRGB's source (GPL), for facts only: its version number, the order of its device kinds, how it picks the mode for direct colours, which modes of the owner's RAM save, and the settings of its pretend devices. No code copied or linked. The `openrgb` crates weren't opened.

## Run the tests

```
cargo test --locked -p openrgb
```
