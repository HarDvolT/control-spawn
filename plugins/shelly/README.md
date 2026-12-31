# Shelly plugin

Shelly plugs, relays and dimmers of Gen2 and newer, in the app as plugs: on or off, power, temperature, and a button to turn off. Everything stays on the home network.

> **Not tested on a real device.** Everything follows Shelly's public documentation. The tests use a pretend Shelly on this PC and made-up answers. The list for the first live test is below.

## It never switches anything on

A plug may power a heater.

- The only message that changes anything is "off". There is no code that builds "on" or a brightness.
- The app has no "on" for a plug (`switch@1`), and keeps no wanted state for one, so nothing comes back after a restart.
- A dimmer is shown as a plug too, not as a lamp. The app could turn a lamp on again after a restart.
- "Off" is sent once for each press. If it goes wrong, you see why, and nobody tries again.

**The Shelly itself can still switch on.** Its own settings can do that: what it does after a power cut (`initial_state`), an `auto_on` timer (on again after "off"), schedules, scripts, the button, Shelly's app. This plugin neither reads nor changes them. Check them on a plug with a heater.

## As a plugin

The user types in the Shelly's address on the Plugins page.

- **The address** has to be numbers from a home network (`10.x`, `172.16.x` to `172.31.x`, `192.168.x`, `169.254.x`), with `:port` if needed. A name isn't accepted, because a name could point anywhere.
- **One Shelly.** More than one needs a longer form.
- **Each output is one entry.** With several, they are called "Shelly switch 1", "Shelly light 1" and so on. We count from 1, the messages from 0.
- It reads every 5 seconds.
- **No answer** within 3 seconds: offline, and asked again after 2, 4, 8, 16, 32 and then every 60 seconds. Pressing Save asks at once.
- **Turning off:** asks who is at the address, sends "off" once if it is the same Shelly, then reads what it shows. Each of the three gets 1.4 seconds.
- **Another device at the address** gets nothing and shows as offline. Press Save to take it over. The plugin doesn't remember the old one after its own restart.
- **A password** is shown as such. Logging in isn't built.

## What isn't shown

- Brightness, voltage, current, energy and faults such as "too hot". `switch@1` has no field for them.
- Power that flows back (a negative number) shows as unknown.
- Names that the owner gave the Shelly or an output. They weren't among the documented fields read here.
- Covers, inputs, RGB and white-temperature lights, and energy meters that aren't part of a switch or light.
- Shellys aren't searched for on the network.

## Passwords

Shelly uses HTTP digest login. Its docs give the challenge and how to work out the response, but the pages read here don't show the header a client sends back. That header is in [RFC 7616](https://www.rfc-editor.org/rfc/rfc7616), which couldn't be opened while this was written, so it is left out instead of guessed. Login also needs SHA-256.

## The messages

`src/net.rs` is the only file that uses the network. The rest builds messages and reads answers. It can't build settings, firmware, reset, Wi-Fi, schedule or script messages, and no toggle, timer or "all outputs at once". Every request is a `POST /rpc` with the message as its body.

Anything on the network can answer, so no answer is trusted: at most 64 KB and 16 outputs of each kind, and a missing or senseless value is unknown. These limits and the ranges for readings are our own.

The docs say a device takes at most 6 requests at the same time, over all channels.

## To settle in the first live test

Use a lamp on the plug, not a heater.

1. Do the answers over `POST /rpc` look as the docs say, with `id`, `src` and `result`? Is `src` the same text as the device's id? If not, every read fails.
2. Which HTTP status comes with an error answer?
3. `Switch.Set` returns `was_on` and `Light.Set` returns `null`, inside `result`. Is that so?
4. What does `Shelly.GetStatus` look like on the real plug and dimmer, and how long is it? We stop at 64 KB.
5. Is `gen` a number on every device, also on Gen3 and Gen4?
6. Which output does the plug list: `switch:0`?
7. Is a dimmer off right away after "off", also while it fades?
8. Is the output already off in the status read straight after "off"? If not, the app says it is still on.
9. Are the plug's `initial_state` and `auto_on` safe for what hangs on it?

## Sources

Shelly's documentation, read on 2026-12-30 through a tool that summarises pages, so exact wording and samples weren't seen:

- [Overview](https://shelly-api-docs.shelly.cloud/gen2/)
- [RPC protocol](https://shelly-api-docs.shelly.cloud/gen2/General/RPCProtocol), [channels](https://shelly-api-docs.shelly.cloud/gen2/General/RPCChannels), [error codes](https://shelly-api-docs.shelly.cloud/gen2/General/CommonErrors), [authentication](https://shelly-api-docs.shelly.cloud/gen2/General/Authentication), [components](https://shelly-api-docs.shelly.cloud/gen2/General/ComponentConcept)
- [Shelly](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Shelly), [Switch](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Switch), [Light](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Light)

## Run the tests

```
cargo test --locked -p shelly
```
