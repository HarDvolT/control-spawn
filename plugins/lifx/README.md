# LIFX plugin

LIFX lights on the home network as lamps in Control Spawn.

> **Not tested on a real light.** Everything follows LIFX's public documentation. All tests use made-up packets and pretend lights on this PC. Start the first live test with point 1 under "What isn't settled".

Only the plugin (`src/plugin.rs`) opens the network. The rest builds the messages to a light and reads the answers.

## What it can do

- **Find** lights on the home network, 64 at most.
- **Read:** label, model (product number), on or off, brightness, and for the bulbs you name also colour or white temperature.
- **Change:** on or off, brightness, colour and white, **only for the plain bulbs you name** (see below). Changes happen at once, without fading.

## What it never does

There is no message here for firmware, Wi-Fi, reset, restart, the label, the group or the location. Effects and changes to single zones of strips and tiles are not here either. Other code can't add a message, because nothing takes a message type or raw bytes. The compiler refuses that, and the tests check it.

## Read only until you say otherwise

A change here sends one colour to a whole light, so on a strip or tile it would paint **all zones in one colour**, also a change of brightness alone. Nobody has tried that on a real one, so strips, tiles and candles are never changed. The plugin can't tell them from bulbs by itself, because it has no table of models. So:

- **Every light starts read only.** The app says why.
- In the plugin's form, **Plain bulbs that may be changed**, you type the names of those bulbs, with commas between. Never a strip, tile or candle. Capital letters don't matter. A light without a name is called "LIFX light" and the end of its serial number. A name with a comma in it can't be typed there, and two lights with one name count as one.
- Before a named light can be changed, the plugin asks it for its zones (`GetColorZones`, 502) and its chain of tiles (`GetDeviceChain`, 701), each twice. **An answer (503, 506 or 702) makes it read only for as long as the plugin runs**, named or not.
- Silence to both, followed by an answer to the usual question, lets the light be changed. That takes about two seconds, once. It is asked again after it was gone, which includes getting another address.

Silence is **no proof** of a plain bulb: LIFX's documentation says only its Switch answers "I don't know that message". The questions are a second safety net under your list, not a replacement for it.

## Colour and white

There is **no table of models** here, so every model is unknown.

LIFX publishes which product number has colour, and which white range, in [LIFX/products](https://github.com/LIFX/products) (`products.json`). That repository has no licence file. Its README says "All rights reserved" and that use is bound by the [LIFX Developer Terms](http://www.lifx.com/pages/developer-terms-of-use). We found nothing that allows copying from it, and the terms themselves could not be opened, so nothing from the list is in this code.

- Every bulb you name gets colour and white (`Ability::Colour`), also one that has white only. What such a bulb does with a colour is not known.
- There is no way yet to say that a light has white tones only (`Ability::White`).
- White is limited to 2700 to 6500 kelvin for every light. **This range is our own choice.**
- A change of brightness alone sends the light's own colour and kelvin back, as it reported them.

## Unsafe packets

Anything on the network can send a packet, so none is trusted:

- The length must be the one the packet states, and the one its type has. The answers about zones (503, 506, 702) may have any length: an odd one must not pass for silence.
- Protocol, source, sequence and, after a question to one light, the light's serial number must match.
- Labels are cleaned. A power level other than "off" or "full" is unknown (`None`).

**Not checked in answers:** reserved fields, the flags, and the "tagged" and "origin" bits. What we send has them exactly as documented. For answers, our reading is that "reserved" means: send zero, and don't rely on what comes.

The source and sequence numbers are not secrets. Someone on the same network can read them and send a false answer.

## How the plugin uses it

1. It picks a `Source` once (a number above 1) and counts a `sequence` up for every question and change.
2. It broadcasts `find_lights(..).bytes()` to UDP port 56700, three times a second apart, and reads answers until a second after the last. It keeps each light's serial, the sender's address and the port.
3. For each light it sends `read_model` once, then `read_light` every 5 seconds. A device that says it can't answer `read_light`, such as a switch, is left alone. A named light also gets `read_zones` and `read_chain` (see above).
4. To change power it sends `set_power`. To change brightness, colour or white it calls `set` on the `LightState` that was read.
5. **A change is sent once.** The acknowledgement isn't waited for.
6. Then it reads the light again to see what it really shows.

A packet counts only as the answer to a question that is out: source, sequence, serial number and the sender's address have to fit, and the address has to be one of a home network. A light that answers keeps its address until it falls silent three times.

**Off:** an "off" drops everything that was waiting. Colour and brightness for a light that is off wait until you turn it on in the app. If somebody else turns it on first, they are dropped.

**Speed:** the documentation warns that too many messages can make a light behave in unexpected ways. The pages we read give no number. One light gets one message each quarter second at most, and only the last place of a dragged slider.

## What isn't settled

For the first live test:

1. **Do real answers pass the header checks?** The documentation describes what a client sends and doesn't say what an answer holds in the fields we skip. That is our reading, not a documented promise. Record a few real answers and compare them with `src/message.rs`.
2. Are the two bytes after the serial number zero in real answers? We require it, as part of the target.
3. Does a colour or brightness change turn on a light that is off?
4. Do real strips answer 502, and real tiles and candles 701, and do plain bulbs stay silent on both? A strip or tile that stays silent and was named would be painted in one colour.
5. What does a white-only light do with a hue it can't show?
6. What does a light do with a kelvin outside its own range?
7. Which power level does a light report while it fades?
8. Is the label always UTF-8?
9. Does the search reach the lights on a PC with more than one network? It goes to `255.255.255.255`, which Windows may send out of one network only.
10. Do lights answer from the address they were found at? Answers from another address are ignored.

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
cargo test --locked -p lifx
```
