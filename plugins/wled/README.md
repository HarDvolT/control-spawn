# WLED plugin

A light strip driven by [WLED](https://github.com/wled/WLED), a popular free firmware for LED strip controllers, as a lamp in the app. Everything stays on the home network.

> **Not tested on a real controller.** Everything follows WLED's public documentation. The tests use a pretend strip on this PC and made-up answers. The list for the first live test is below.

## As a plugin

The user types in the strip's address on the Plugins page. The whole strip is **one lamp**: on or off, brightness and colour.

- **The address** has to be numbers from a home network (`10.x`, `172.16.x` to `172.31.x`, `192.168.x`, `169.254.x`), with `:port` if needed. A name such as `wled.local` isn't accepted, because a name could point anywhere. If the router gives the strip a new number, type that one in.
- **One strip.** More than one needs a longer form.
- **Colour** also sets the effect "Solid", because most effects ignore the colour. The plugin only names a colour while the strip shows "Solid" and its separate white light is off. See the limit below.
- **No white tone.** WLED's warm and cold white isn't built here, so a white tone alone is refused. With other changes, the rest still goes.
- **Effects** have no capability in the app yet, so they can't be chosen. Choosing another colour ends a running effect.
- **Segments** aren't lamps of their own. A segment that is switched off stays off when the strip is turned on.
- It reads the strip every 5 seconds.
- **No answer** within 3 seconds: offline, and asked again after 2, 4, 8, 16, 32 and then every 60 seconds. Pressing Save asks at once.
- **A change that got no answer is not sent again** by the plugin. The app itself remembers what the user wanted, and tells every lamp again when it comes back.
- **A busy strip** said that it did nothing, so the plugin tries the change up to 3 more times.

## Limit: the app can show a colour that the strip doesn't

When an effect starts, or the white light goes on, the plugin stops naming a colour. `light@1` has no way to say "no colour now": what is left out stays as it was. So:

- The app **keeps showing the last plain colour** while the effect runs. A strip that was already running an effect when it was found shows no colour.
- **Choosing that same colour again does nothing**, and the effect goes on. The app thinks the strip has it already. Choose another colour first.
- If the strip drops out and comes back, the app tells it the colour you chose again, which ends the effect.

What it would take, for the owners of those crates to decide:

1. `cs-model` and `contracts/`: a light update that can say "no colour and no white tone now", apart from leaving them out.
2. `cs-plugin-host`: `merge` in `session.rs` then clears both.
3. `cs-core`: `Known::hears` in `hub.rs` then also forgets the tone it last told the lamp. Without this, the same colour is still not sent.

## The messages

The rest of the code knows the "language" of WLED. It builds the messages to the controller and reads the answers, and opens nothing itself: no network, no file, no clock. Only `src/net.rs` uses the network.

It can do more than the plugin shows yet:

- **Read:** name, firmware version, number of LEDs, on or off, brightness, the segments (parts of the strip) with their colour and effect, and the effects this controller has.
- **Change:** on or off, brightness, colour and effect, for the whole light or for one segment.
- **Not yet:** warm or cold white, effect speed, colour palettes.

## What it can never do

There is no message here for presets, playlists, settings, segment borders, timers, restarts or live pictures. Other code can't add one, because it can't put its own text into a message. The compiler refuses that, and the tests check it: they build thousands of messages and look for any field that isn't on a short list.

Only segments and effects that the controller itself reported can be used. "Off" is always sent as off, never as brightness 0, as WLED recommends.

## Unsafe answers

Anything on the network can answer, so no answer is trusted:

- Longer than 64 KB, not JSON, or not WLED: an error.
- A missing or senseless value: unknown (`None`). Nothing is made up.
- Names are cleaned and cut to 64 characters. Lists have a limit too.
- The controller also sends its network address, hardware address and Wi-Fi details. Those are never kept.

## How the plugin uses the messages

1. Send `read_light()` and `read_effects()`: `method()`, `path()` and, for a POST, `body()` with `CONTENT_TYPE`. Stop receiving after `MAX_REPLY` bytes.
2. Check that the HTTP status is 200, then give the body to `read` of the same request. Join the two with `light.with_effects(effects)`. The effects must come from the same controller.
3. Put each change into `Changes`. When `Pace` says it is time, `take` gives the next message. If the user drags a slider, only the latest place is sent.
4. After each answer tell `Pace` it is `finished`, and `Changes` that it is `done`. If the error was `Busy`, use `busy` and `put_back` instead. After no answer the plugin throws both away and starts over.
5. Read the light again to see what it really shows. "Done" only means the message was accepted. The plugin reads the whole light each time, so moved segments are noticed too.

Use normal HTTP, not WebSocket. WebSocket messages have a small size limit that a change to many segments can pass.

### Speed

WLED's documentation asks for **one request at a time**: wait for the answer, then send the next. It names **no limit per second**. So the pause of a quarter of a second between two requests is **our own choice**, and so are the one second after "busy" and the three second tries.

### Good to know

- Colour and effect belong to segments. For the whole light, every segment is named in the message. Segments that can't show the colour are skipped.
- Many effects ignore the colour. For a plain colour, also set the effect "Solid".
- If the LEDs have a separate white light, a plain colour switches that white off.
- A segment has its own switch. Turning the whole light on doesn't turn on a segment that is off.
- Any change to a segment ends a picture that was drawn on it LED by LED.
- A controller can be set to pass changes on to other WLED lights. Those then change too. That is the owner's setting, and we don't touch it.

## For the first live test

The documentation doesn't settle these. The ones that shape a line of code are marked "unconfirmed" there too.

1. Does brightness alone turn on a light that is off? Does "off" together with a brightness or colour stay off?
2. When only the first colour is sent, do the second and third stay as they were?
3. Does a change to one segment really leave all others alone, also those that are selected?
4. When three colour numbers are sent, what happens to a separate white light? This only matters if the controller didn't say whether it has one.
5. Does a new effect keep the speed and palette?
6. Does the controller report "busy" over HTTP in the same way as over WebSocket (`{"error":3}`), and with which HTTP status?
7. Do real answers always have segment numbers? The sample in the documentation has none, so we count them then.
8. What happens if a segment was deleted just before we change it? It must not come back.
9. Does one message with a colour for very many segments fit into the memory of a small controller (ESP8266)?
10. Is a quarter of a second between requests comfortable for the controller, also on weak Wi-Fi?
11. Does a running playlist, timer or live picture undo our change?
12. Is the largest real answer well below 64 KB?

## Sources

Facts only, in our own words. No WLED source code was read or copied.

- [JSON API](https://github.com/wled/WLED-Docs/blob/main/docs/interfaces/json-api.md): fields, value ranges, reserved effects, one request at a time.
- [WebSocket](https://github.com/wled/WLED-Docs/blob/main/docs/interfaces/websocket.md): the error numbers and WebSocket's size limit.
- [Segments](https://github.com/wled/WLED-Docs/blob/main/docs/features/segments.md): how many segments there can be, and which one stands for the light.

Read on 30 December 2026.

## Run the tests

```
cargo test --locked -p wled
```
