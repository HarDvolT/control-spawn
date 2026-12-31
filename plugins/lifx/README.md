# LIFX plugin: the lights' messages

This code knows the "language" of LIFX lights on the home network. It builds the messages to a light and reads the answers.

> **Not tested on a real light.** Everything follows LIFX's public documentation. All tests use made-up packets. Start the first live test with point 1 under "What isn't settled".

It opens nothing: no network, no file, no clock. The app sends the messages and hands the answers back. It is a library, not a running plugin yet.

## What it can do

- **Find** lights on the home network.
- **Read:** label, model (vendor and product number), on or off, hue, saturation, brightness and white temperature.
- **Change:** on or off, brightness, colour and white, at once or over a time you give.

## What it never does

There is no message here for firmware, Wi-Fi, reset, restart, the label, the group or the location. Effects and single zones of strips and tiles are not here either. Other code can't add a message, because nothing takes a message type or raw bytes. The compiler refuses that, and the tests check it.

## Colour and white

There is **no table of models** here, so every model is unknown.

LIFX publishes which product number has colour, and which white range, in [LIFX/products](https://github.com/LIFX/products) (`products.json`). That repository has no licence file. Its README says "All rights reserved" and that use is bound by the [LIFX Developer Terms](http://www.lifx.com/pages/developer-terms-of-use). We found nothing that allows copying from it, and the terms themselves could not be opened, so nothing from the list is in this code.

- By default (`Ability::Unknown`) you can change on, off and brightness. White and colour are refused.
- The app passes `Ability::White` or `Ability::Colour` when the user says what the light can do.
- White is limited to 2700 to 6500 kelvin for every light. **This range is our own choice.**
- A change of brightness alone sends the light's own colour and kelvin back, as it reported them.

## Unsafe packets

Anything on the network can send a packet, so none is trusted:

- The length must be the one the packet states, and the one its type has.
- Protocol, source, sequence and, after a question to one light, the light's serial number must match.
- Labels are cleaned. A power level other than "off" or "full" is unknown (`None`).

**Not checked in answers:** reserved fields, the flags, and the "tagged" and "origin" bits. What we send has them exactly as documented. For answers, our reading is that "reserved" means: send zero, and don't rely on what comes.

The source and sequence numbers are not secrets. Someone on the same network can read them and send a false answer.

## How the app uses it

1. Pick a `Source` once (any number above 1). Count a `sequence` up for every message.
2. Broadcast `find_lights(..).bytes()` to UDP port 56700. Give every packet that comes back to `read` until your time is up. Keep each light's serial, the sender's address and the port. The same light may answer more than once.
3. For each light send `read_model` and `read_light`.
4. To change power, send `set_power`. To change brightness, colour or white, call `set` on the `LightState` that was read.
5. A change is answered with an acknowledgement. No answer means: send the same bytes again a few times, then give up. UDP loses packets.
6. Read the light again to see what it really shows. After a failed change this matters, because the `LightState` already holds what was asked for.

Receive into a buffer longer than `MAX_ANSWER`. On an error from `read`, keep waiting for the next packet until your time is up, except for `Unhandled`, which is the light's answer.

**Speed:** the documentation warns that too many messages can make a light behave in unexpected ways. The pages we read give no number. The app has to pace itself, and send only the last place of a dragged slider.

## What isn't settled

For the first live test:

1. **Do real answers pass the header checks?** The documentation describes what a client sends and doesn't say what an answer holds in the fields we skip. That is our reading, not a documented promise. Record a few real answers and compare them with `src/message.rs`.
2. Are the two bytes after the serial number zero in real answers? We require it, as part of the target.
3. Does a colour or brightness change turn on a light that is off?
4. On strips, tiles and other lights with several zones, a change here paints **all zones in one colour**, also a change of brightness alone. What does the light report as its colour before that?
5. What does a white-only light do with a hue it can't show?
6. What does a light do with a kelvin outside its own range?
7. Which power level does a light report while it fades?
8. Is the label always UTF-8?

## Sources

Facts only, in our own words. No code from other projects was copied. From LIFX's LAN documentation:

- [Packet contents](https://lan.developer.lifx.com/docs/packet-contents): the header.
- [Encoding a packet](https://lan.developer.lifx.com/docs/encoding-a-packet): the worked example, which one test repeats byte for byte.
- [Communicating with a device](https://lan.developer.lifx.com/docs/communicating-with-device): port, search, acknowledgements.
- [Querying the device](https://lan.developer.lifx.com/docs/querying-the-device-for-data), [changing a device](https://lan.developer.lifx.com/docs/changing-a-device), [information messages](https://lan.developer.lifx.com/docs/information-messages): message types and fields.
- [Field types](https://lan.developer.lifx.com/docs/field-types) and [colour](https://lan.developer.lifx.com/docs/representing-color-with-hsbk): values and their ranges.
- [Our products](https://lan.developer.lifx.com/docs/product-registry): only points to the list on GitHub.
- [Introduction](https://lan.developer.lifx.com/docs/introduction): the warning about speed.

Also looked at, for its licence, with nothing taken from it: [LIFX/products](https://github.com/LIFX/products).

Read on 31 December 2026. Use of the documentation is bound by LIFX's developer terms.

## Run the tests

```
cargo test --locked
```
