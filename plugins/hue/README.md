# Philips Hue plugin: the part that builds and reads the messages

A Rust library for Philips Hue lamps behind a Hue Bridge on the home network. No internet and no Hue account needed.

> **Not tested on any real device.** No Hue Bridge and no Hue lamp was used. The tests use a pretend bridge and made-up ids, names and keys.
>
> **Not checked against the official documentation yet.** The site couldn't be opened when this was written. See [To check](#to-check-in-the-documentation).

It is a library, not a running plugin yet. It **opens nothing**: no network, no USB, no file. It makes a message, the app sends it, and the app gives the answer back. It has no clock either. The app says what time it is.

## What it can do

| What | How |
|---|---|
| Pair | Asks the bridge for a key while the user presses the button on the bridge |
| List the lamps | Name (from the device), id, and what each one can do |
| Read a lamp | On or off, brightness, colour, white tone, and whether the bridge can reach it |
| Change a lamp | On or off, brightness, colour, white tone |

## What it can never do

There is no code for these, and no way to add your own message from outside:

- Delete or rename anything, or change the bridge's settings
- Make, change or start scenes, rooms or groups
- Update firmware
- Send a message that sets a colour and a white tone at once
- Send a lamp something it can't do. You get a clear error instead

The examples in `src/lib.rs` prove that such code doesn't compile. A test also walks through about 1600 messages and holds each one against a short, hand-written list of allowed addresses and fields.

## The key is a secret

Who has the key can control the lamps. So:

- It is wiped from memory when it is no longer needed, and so is the bridge's answer that brought it.
- It is never in a debug text or an error. Tests check this, also with answers that are cut off in the middle of the key.
- `reveal_for_secret_store` gives the key, only to save it in the app's secret store.
- `Request::headers` holds the key too, because the bridge needs it. The app must not log those headers.

## What the app must do

1. **Check that it is really the bridge, before anything is sent.** This library can't. Use HTTPS only. Check the bridge's certificate against the maker's root certificate, and check that the name in it is the id of the bridge the user chose. An older bridge may have made its own certificate. Then remember that certificate when pairing, and refuse any other one later. Never switch the check off.
2. **Never send the key anywhere else.** Don't follow redirects, don't use a proxy, and use the key only for the bridge that gave it.
3. Read at most 2 MB of an answer, with a time limit of 10 seconds or less.
4. Send every message once. Don't let the network code try again by itself, because that breaks the speed limit.

### Pairing

```rust
let mut pairing = Pairing::new();
// In a loop. `now` is the time since the app started.
match pairing.next(now) {
    PairStep::Send(request) => {
        // Send it. Then:
        match pairing.answer(now, status, body) {
            Ok(Paired::Yes(key)) => { /* save key.reveal_for_secret_store(), then Bridge::new(key) */ }
            Ok(Paired::PressButton) => { /* normal: show "press the button on the bridge" */ }
            Err(Error::Busy { .. }) => { /* normal: it asks slower by itself */ }
            Err(error) => { /* show it */ }
        }
    }
    PairStep::Wait(time) => { /* wait */ }
    PairStep::Over => { /* stop. Offer a "try again" button */ }
}
```

It asks every 2 seconds, for one minute at most.

### Using the lamps

Keep **one** `Bridge` for each real bridge. Two for the same one would send twice as fast.

```rust
let mut bridge = Bridge::new(AppKey::from_secret_store(&saved)?);
bridge.ask_lamps();
bridge.ask_devices();
bridge.ask_connections();
bridge.set(lamp.change(Light { on: Some(true), brightness: Some(40), ..Light::default() })?)?;
// In a loop:
match bridge.next(now) {
    Next::Send(request) => {
        // Send it. Then one of these two:
        let answer = bridge.answer(now, request.ticket(), status, &body);
        bridge.no_answer(request.ticket()); // when the connection failed
    }
    Next::Wait(time) => { /* wait, or until something new is asked */ }
    Next::Nothing => { /* nothing to do */ }
}
```

- `Light` has the same fields as the app's contract `contracts/light@1.schema.json`. When reading, a missing field is unknown. When changing, it stays as it is.
- `LampList::complete` is `false` when a part of the list couldn't be read. Don't remove lamps from the app then.
- `name` is the device's name once `LampList::add_devices` was called. If the device has none, it is the light's own name, which the public OpenHue description marks as deprecated.
- `reachable` is unknown until `LampList::add_connections` was called. A lamp without power keeps its old values in the bridge.
- Names and ids belong to the user's home. Keep them out of logs.

## Speed limits

These are fixed in the code and can't be changed from outside.

- At most 10 messages a second, for the whole bridge together. The next one waits for the answer to the last.
- At most 1 list a second.
- One waiting change per lamp. A newer change goes on top of it: the newest value wins, and on/off, brightness and colour go out in one message.
- Lamps take turns. One lamp that changes all the time can't hold up the others.
- When the bridge says it is too busy, we rest 1 second, then 2, 4, 8, 16 and at most 30. A refused change is offered three times in all.
- A clock that jumps back does no harm.

We never send to a group, because the limit there is stricter.

## Our own choices

- **Black isn't a colour for a lamp.** It gives an error that says to switch the lamp off.
- A colour or white the lamp can't make becomes the nearest one it can. If the bridge gives a senseless colour range, the colour is sent as it is.
- A colour from the screen loses its darkness: dark red and red are the same tint. Brightness is set apart.
- A bridge's brightness of 0 is read as 1 percent, because 0 means off in the app.
- Whites above 12000 kelvin are shown as 12000, the most the app's contract allows.
- An answer of more than 2 MB isn't read. A list is cut off after 1024 entries.
- The bridge shows this app as `control_spawn#pc`. The PC's real name isn't sent.

## To check in the documentation

This all comes from general knowledge of the public API. The numbers are also in the code, mostly in `src/facts.rs`.

1. Pairing is `POST /api`, over HTTPS too. The answer is a list with one `success` (with `username`) or one `error` (with `type`).
2. The `devicetype` field is "app#device", at most 20 and 19 characters. The underscore is allowed. Without `generateclientkey`, no second key is made.
3. Error 101 means "the button wasn't pressed".
4. The button counts for about 30 seconds.
5. The key goes in the header `hue-application-key`.
6. The length and characters of a key. We take 10 to 64 letters, digits, `-` and `_`.
7. `GET /clip/v2/resource/light` lists all lamps in one answer, without pages. `PUT` to the same path with `/id` changes one.
8. `GET /clip/v2/resource/zigbee_connectivity` lists the connections, and its `owner` is the same device as the lamp's `owner`.
9. Its `status` words: `connected`, `disconnected`, `connectivity_issue`, `unidirectional_incoming`, `pending_discovery`. We count the last two as unknown.
10. Every answer has `data` and `errors`. A lamp has `id`, `type` = `light`, `owner.rid`, `owner.rtype` = `device` and `metadata.name`. `GET /clip/v2/resource/device` lists the devices, with `id`, `type` = `device` and `metadata.name`. We use the device's name, and the lamp's only if that is missing.
11. `on.on` is true or false. `dimming.brightness` goes from 0 to 100, and 0 is the dimmest, not off.
12. `color.xy.x` and `y`, and `color.gamut` with `red`, `green` and `blue`.
13. `color_temperature.mirek`, `mirek_valid` (false when the lamp shows a colour) and `mirek_schema` with `mirek_minimum` and `mirek_maximum`.
14. A change uses the same fields, and one message may hold on, brightness and colour or white together.
15. The usual white range is 153 to 500 mirek, and what the widest allowed range is. We take 50 to 1000.
16. At most about 10 commands a second to lamps.
17. At most about 1 command a second to groups. Is there a limit for reading?
18. HTTP statuses: 200 fine, 207 done with remarks, 401 or 403 wrong key, 404 unknown, 429 or 503 too busy. Does it send `Retry-After`? We don't read that yet.
19. Ids are UUIDs in small letters.
20. The certificate: which root certificate, what name is in it, and what older bridges do.
21. How many lamps a bridge can have, the newest model too, and how big a full list gets.
22. Does a message with three parts count as one command, or as three? If three, we have to go slower.

## Unconfirmed: the first live test

Do this on a real bridge, with one lamp first:

1. Pairing: the "press the button" answer, the key after the press, and what the bridge says to a wrong key.
2. The certificate check above, on the user's bridge model.
3. The list: are all lamps there, with the right names, values and abilities?
4. Compare colour and white with the Hue app. Does `mirek_valid` really tell which one the lamp shows?
5. On, brightness and colour in one message. Does the lamp do all three?
6. Brightness or colour while the lamp is off. Refused, remembered, or does the lamp switch on?
7. Off together with a brightness in one message.
8. Colours at the edge: pure red, green and blue. White at both ends of the range.
9. Take the power from a lamp. How long until `reachable` is `false`? What does a change answer then: 200, 207 or something else?
10. Drag a slider for 30 seconds, with one lamp and with all lamps. Does it look smooth, and does the bridge ever say it is too busy? With which status?
11. Remove the app in the Hue app. Does the next message give "pair again"?

## Sources

- The official documentation, <https://developers.meethue.com>: **not read**, because it was blocked. The list above is what still has to be compared with it.
- The colour sums use the public numbers of the sRGB standard (IEC 61966-2-1) and CIE 1931, also from general knowledge. The tests check them against the known corners of sRGB and D65 white.
- No code from another Hue library was used or read.

## Where things are

| File | Holds |
|---|---|
| `src/facts.rs` | What we believe about the bridge: addresses, limits, statuses |
| `src/pair.rs`, `src/key.rs` | Pairing, the secret key |
| `src/lamp.rs`, `src/change.rs` | Reading lamps, making a change |
| `src/bridge.rs` | What is waiting, and the speed limits |
| `src/color.rs` | Colours |
| `src/json.rs` | Careful reading of what the bridge sends |

## Tests

Run these in this folder. No bridge and no network needed.

```bash
cargo test --locked
```
