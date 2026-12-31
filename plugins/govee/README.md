# Govee plugin

Govee lights with **LAN** switched on in the Govee Home app. Everything stays on the home network. Only the models on Govee's list have it.

> **Nothing was tried on a real device.** Everything follows Govee's guide. Its tests use pretend lights only. The list for the first live test is below.

- `src/plugin.rs` looks for lights, asks each how it is, and passes changes on. One task and one socket do it all.
- `src/message.rs`, `src/reply.rs` and `src/value.rs` build and read the messages. They open nothing: no network, no file, no clock.

## What it can do

- **Find** the lights on the network, with their model and id.
- **Change:** on or off, brightness (1 to 100), colour, colour temperature (2000 to 9000 kelvin). A temperature outside that range goes as far as it can.
- **Read:** on or off, brightness, and the colour or colour temperature.

There is no message for firmware, resets, Wi-Fi, schedules or scripts. Other code can't add one, because it can't put its own text into a message.

## Ceiling fans can only be read

Govee's list of models includes ceiling fans with lights: H1310, R1310, H1311, R1311, H1312, R1312, R1372 and the bladeless H1370. The guide doesn't say whether "turn" also moves the fan. So **no change is built for these models**, not even "off". Their status can still be read.

The same goes for a light whose model is missing or unreadable, because it could be a fan. A model that only starts like one on the list counts as a fan too.

The app has no word for "read only" yet. Such a light is reported as **unsupported**, with the reason: what it shows is passed on, and the app never sends it a change. The new window (`cs-app`) shows that reason and what the light says it shows, and offers no switch or slider for it.

A fan that is not on this list would be treated as a light. Check the list when Govee adds models.

## How the app uses it

1. Listen on UDP port `SCAN_ANSWER_PORT` (4002). Send `scan()`: `body()` goes to `to()`.
2. Give each packet to `read_scan`, **with the address the packet really came from**. It refuses an answer that names another address, or one that isn't a private IPv4 address. Never pass in the address from inside the packet.
3. Send `ask_status()` and give the answer to `read_status`, again with the real sender.
4. Send `set(change)` for each change. No answer comes, so ask for the status afterwards.

Receive into a buffer of `MAX_REPLY + 1` bytes, so that a packet that is too long is noticed and not silently cut.

The app also has to:

- **Keep a fan a fan.** If any scan answer for an id or address named a ceiling fan, don't replace that entry with one that can be changed.
- **Limit the list.** Cap how many lights it keeps, because anything on the network can answer a scan.
- **Keep the id private.** `DeviceId` hides itself in Debug output. `as_str()` is for telling lights apart, not for logs.
- **Go gently.** The guide names no speed limit. While a slider is dragged, send only its latest place, a few times a second at most. That is our own choice.

## How the plugin does it

- One socket on port 4002 sends everything and hears everything. So a status answer is heard whether the light sends it to 4002 or back to where the question came from. If another program has the port, the plugin says so in its log and when you press Find devices, and keeps trying.
- It searches at the start and when you press Find devices, and every minute while a light is missing or none is known.
- It asks each light every 5 seconds. After three silences the light shows as offline, and it is asked after 5, 10, 30 and then every 60 seconds. A search that finds it asks it at once.
- A change is sent once, at most 4 messages a second for each light. The status is asked afterwards. The plugin never sends a change again by itself. The app may: it tells a light that comes back what it should show.
- A light that is offline takes no change, and whatever was waiting for it is dropped.
- It keeps 64 lights at most. Fans and unknown models stay read only until the plugin starts again.
- A light without a readable id is left out: nothing would tell it from the next one.
- Two lights can't share an address, because a status doesn't say which light it is from. The newest scan answer owns it.
- A value the light doesn't say is left out, and the app keeps the one it had.

## Unsafe answers

- Longer than 4 KB, not JSON, or not the answer that was asked for: ignored.
- A status that wasn't asked for, or from another address: ignored.
- A missing value, or one outside the guide's ranges: unknown. Nothing is made up.
- A model may only hold letters and digits, an id only eight hex pairs. Anything else is unknown.
- The version texts of a scan answer are not kept. Nothing here needs them.

The private address check and the sender check don't prove that a packet is from a Govee light. The guide describes no sign-in, so any device on the network can pretend to be one, and can send commands to a real one.

## Known limit

The search goes out on the PC's main network connection. With a VPN on, or two networks, lights on the other one aren't found.

## For the first live test

The guide doesn't settle these.

1. **On which port does the status answer arrive?** The guide only names 4002 for scan answers. We ask from 4002, so both likely ways end there. A light that uses some third port would show as offline.
2. **What is `colorTemInKelvin` in a status answer while a plain colour is shown?** We accept 0 as "a colour is shown". This is **unconfirmed**. If it is something else, the colour reads as a temperature or as unknown.
3. Is there a speed limit? What happens to commands sent too fast?
4. Is a command received? Nothing answers it, and UDP can lose packets. How soon does the status show the change? We ask half a second after.
5. Does brightness turn on a light that is off? Do colour or temperature?
6. With a temperature we send white as the colour. Does the light ignore it, as the guide says?
7. What does the colour 0, 0, 0 do?
8. Is `ip` in a scan answer always the address the packet comes from, also with several network cards or a mesh network?
9. Do real models and ids look as expected (letters and digits, eight hex pairs)? If not, the light is read only or left out.
10. **Ceiling fans, only with the owner's consent and someone watching:** does "turn" move the fan? Until that is known, they stay read only.
11. Does the Windows firewall let the answers in, also when the plugin runs in its sandbox?

## Source

Govee's guide: <https://app-h5.govee.com/user-manual/wlan-guide>

The page is drawn by a script, so its facts were **read in a browser** on 30 December 2026 and written down in our own words. The code was written from those notes. No other project's code was used.

## Run the tests

```
cargo test --locked -p govee
```

The tests use the addresses 127.0.1.x to 127.0.6.x with ports 4002 and 4003.
