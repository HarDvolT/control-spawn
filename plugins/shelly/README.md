# Shelly plugin: the messages

Shelly plugs and lights of Gen2 and newer can be asked and told things over the home network. This code builds those messages and reads the answers.

It opens no connection. It isn't connected to the app yet, and there is no plugin program around it yet.

## Tested or not

**Nothing was tried on a real device.** Everything comes from Shelly's documentation, and the tests use made-up answers.

## What it can do

- Ask who is at an address: id, generation, model, firmware version, whether a password is on.
- Read every switch and light: on or off, power, voltage, current, energy, temperature, faults, brightness.
- Switch off. Switch on. Set a light's brightness.

Nothing else can be built: no settings, firmware, reset, Wi-Fi, schedule or script messages. No toggle, no timers, no "all outputs at once".

## What it can't do

- **Devices with a password.** The answer is `PasswordNeeded`. Shelly uses HTTP digest login. Its docs give the challenge and how to work out the response, but the pages read here don't show the header a client sends back. That header is in [RFC 7616](https://www.rfc-editor.org/rfc/rfc7616), which couldn't be opened while this was written, so it is left out instead of guessed. Login also needs SHA-256, which needs a new dependency.
- Names that the owner gave a device or an output. They weren't among the documented fields read here.
- Finding devices on the network.
- Covers, inputs, RGB and white-temperature lights, and energy meters that aren't part of a switch or light.

## Never on by itself

A plug may power a heater.

- Reading and "off" are a `Request`. It may be sent again.
- "On" and brightness are a `Once`. It can't be cloned, and sending uses it up. When it fails or no answer comes, there is nothing left to send.
- There is no `set(on: bool)`, so a remembered state can't turn into a command without somebody writing that out.

The types can't see everything. The app must:

1. Make a `Once` only for a direct request, and send it at once. Never keep or queue one.
2. Never keep the bytes of a `Message` to send later.
3. Switch off its HTTP client's automatic retries and redirects. Watch for retries after a reused connection drops.
4. Never build a `Once` from a scene, rule, saved state or restart. Core's rule that it "resends the winning request" after a plugin restart must not reach "on" here.
5. Ask who is there before "on". An address can move to another plug, and the answer's sender is only checked after the command was carried out.

**The plug itself can still switch on.** Its own settings can do that: what it does after a power cut (`initial_state`), an `auto_on` timer (on again after "off"), schedules, scripts, the button, Shelly's app. This code neither reads nor changes them. Check them on a plug with a heater.

## How the app uses it

1. `read_device_info()`. Send its `body()` as `POST /rpc` with `Content-Type: application/json`. Give the HTTP status and the body to `read`. Compare `id()` with the saved one.
2. `device.read_status()` to see the outputs.
3. `device.turn_off(id)`, or on a direct request `device.turn_on(id).send()`.
4. Read the status again. `Done` only says that the device took the command.

The docs say a device takes at most 6 requests at the same time, over all channels.

## To settle in the first live test

1. Do the answers over `POST /rpc` look as the docs say, with `id`, `src` and `result`? Is `src` the same text as the device's id? If not, every read fails.
2. Which HTTP status comes with an error answer?
3. `Switch.Set` returns `was_on` and `Light.Set` returns `null`, inside `result`. Is that so?
4. Does brightness alone switch a dark light on?
5. Does "on" without a brightness bring back the last one?
6. What does `Shelly.GetStatus` look like on the real plug and light, and how long is it? We stop at 64 KB.
7. Is `gen` a number on every device, also on Gen3 and Gen4?
8. Which output does the plug list: `switch:0`?
9. Does an overheated or overpowered plug answer "on" with -109?
10. Are the plug's `initial_state` and `auto_on` safe for what hangs on it?

## Sources

Shelly's documentation, read on 2026-12-30 through a tool that summarises pages, so exact wording and samples weren't seen:

- [Overview](https://shelly-api-docs.shelly.cloud/gen2/)
- [RPC protocol](https://shelly-api-docs.shelly.cloud/gen2/General/RPCProtocol), [channels](https://shelly-api-docs.shelly.cloud/gen2/General/RPCChannels), [error codes](https://shelly-api-docs.shelly.cloud/gen2/General/CommonErrors), [authentication](https://shelly-api-docs.shelly.cloud/gen2/General/Authentication), [components](https://shelly-api-docs.shelly.cloud/gen2/General/ComponentConcept)
- [Shelly](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Shelly), [Switch](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Switch), [Light](https://shelly-api-docs.shelly.cloud/gen2/ComponentsAndServices/Light)

The limits (64 KB, 16 outputs of each kind, the ranges for readings) are our own.

## Run the tests

```
cargo test
```

The first run writes `Cargo.lock`. Commit it, then use `cargo test --locked`.
