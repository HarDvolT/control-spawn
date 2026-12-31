# Nanoleaf plugin

[Nanoleaf](https://nanoleaf.me) light panels in Control Spawn, over their local API. The panels are one lamp (`light@1`): on or off, brightness, colour and white tone.

> **Nothing was tried on a real device.** Everything follows Nanoleaf's own documentation. All tests use pretend panels on the PC itself and made-up answers. The list for the first live test is below.

## Set up

1. Type the panels' IP address in the plugin's form. Your router's list of devices has it. Without a port, 16021 is used.
2. Hold the panels' on-off button for 5 to 7 seconds, until the light flashes. The Skylight has no button: in Nanoleaf's app, open its device settings, then "Connect to API".
3. Press Save within 30 seconds.

Only an IPv4 address of a home network is taken (10.x, 172.16 to 31.x, 192.168.x, 169.254.x). Names are refused. The key is tied to the address: if the router gives the panels another one, pair again. Give them a fixed address in the router to avoid that.

## How the plugin behaves

- It reads the panels every 10 seconds. Panels that don't answer are shown as offline and asked again after 5 seconds, then after twice as long each time, up to 5 minutes. **Find devices** asks at once.
- It asks for a token only when you press Save, once, and only if it has none for that address or the panels refuse it. After a failed pairing it waits for you.
- It sends each change once. After a change it reads what the panels really show. If the second half of a colour fails, that mix is what you see.
- Changes made while one is on its way are put together, and only the newest goes out.
- Off is sent alone, without brightness or colour.
- A colour's darkness is ignored: brightness is its own setting.
- A white tone outside the panels' range becomes the nearest one inside it. Without a range from the panels, none is sent.
- While an effect shows, the app keeps the last colour it knew: it has no way to say "no colour". Asking for that same colour again then sends nothing, so pick another one first.

## Not done

- **No search.** Nanoleaf's way is mDNS; you type the address instead.
- **No effects.** `light@1` has nothing for them. The messages below can list and select them, but the plugin doesn't.
- One set of panels only.

## The messages

The rest of the crate, apart from `plugin` and `net`, builds and reads the messages. It opens nothing: no network, no file, no clock.

- **Pair:** ask the panels for a token, while they are in pairing mode.
- **Read:** on or off, brightness, hue, saturation, colour temperature and its range, the mode (effect, colour or temperature), the effect shown, and the saved effects.
- **Change:** on or off, brightness, colour, colour temperature, and which saved effect shows.

## What it can never do

There is no message that writes, renames or deletes an effect, deletes a user, identifies, streams live colours, reads the layout or mirrors a screen. There is none for resets, firmware, Wi-Fi, schedules or scripts.

Other code can't add one, because it can't put its own text into a message. An effect can only be selected by a name that was read from the panels' list.

## Secrets

- The token is a secret type. So is the address of a message, because it holds the token. Neither can be displayed, and their debug output hides them.
- `reveal()` gives the text, for the app's secret store and for sending. The plugin keeps it only there, and drops its HTTP library's error texts, which could hold it.
- The plugin follows no redirect and uses no proxy.
- The panels speak plain HTTP. So anybody who can watch the home network can read the token.
- A token stays valid until the panels are reset. This code can't delete one.

## Unsafe answers

- Longer than 64 KB, not JSON, or not Nanoleaf: an error.
- A missing or senseless value: unknown (`None`). Nothing is made up.
- A colour temperature range outside 1200 to 6500 is unknown. Then the temperature can't be changed.
- Firmware 1.5.0 reports the range as 0 to 100. The reference lists this as a known issue, so we read it as 1200 to 6500.
- At most 256 effects are kept. A name that is empty, longer than 64 characters, or holds characters that can't be seen is left out. It isn't cleaned, because the panels need it letter for letter. Some emoji are lost this way.
- A token that isn't 1 to 128 letters and digits is refused. **This rule is our own.** Nanoleaf doesn't say what a token looks like.

## How the app uses it

1. Find the panels by mDNS, service `_nanoleafapi._tcp`. It gives the address and the port. 16021 is only the usual port. The TXT record has `md` (model), `srcvers` (firmware) and `id`, which is random and changes on a reset. This code doesn't read them. **The plugin doesn't search yet:** the user types the address.
2. Ask the user to hold the on-off button for 5 to 7 seconds, until the light flashes. The Skylight has no button: in Nanoleaf's app, open its device settings, then "Connect to API".
3. Within 30 seconds, send `pair()` and keep the token in the secret store.
4. Send a message: `method()`, `address().reveal()` and, for a PUT, `body()` with `CONTENT_TYPE`. Stop receiving after `MAX_REPLY` bytes.
5. Give the HTTP status and the body to `read` of the same request. After a change, read again to see what the panels really do.

A **colour** is two messages, first hue, then saturation:

```
PUT /api/v1/TOKEN/state   {"hue":{"value":120}}
PUT /api/v1/TOKEN/state   {"sat":{"value":80}}
```

Wait for the first answer before sending the second. In between, and if the second fails, the panels show a mix of old and new.

To **change the temperature**, first read it. The range in the answer is what makes a `Kelvin`.

## For the first live test

1. Do the mode and the effect shown come as JSON strings, with quotes? We accept nothing else.
2. Is the effect list a plain JSON array of names?
3. May several values, such as hue and saturation, go in one PUT? We send them one by one.
4. Does brightness turn on panels that are off? Would brightness 0 turn them off? We offer 1 to 100, and off is its own message.
5. How often may the panels be asked? No limit is named. The plugin reads every 10 seconds and leaves 250 ms between changes; both numbers are our own.
6. Is the duration of a brightness change in whole seconds, and how long may it be? We allow 0 to 255.
7. What does a real token look like? Does it fit our rule?
8. What do the panels answer to pairing when nobody held the button: 401 or 403?
9. What range do the panels report for the colour temperature? Does selecting an effect work with a name that has spaces or accents?

## Terms of use

The five support articles below state no terms of use and no licence for the API. One of them points to the [forum rules](https://support.nanoleaf.me/hc/en-us/community/posts/42455789373588-Nanoleaf-Developers-Forum-Rules-Guidelines), which are about the developer forum. That page was not read. The notes taken from the reference name no terms either. Look at the page itself before a release.

## Sources

Facts only, in our own words.

**The reference:** [Nanoleaf Light Panels Open API Documentation](https://nanoleaf.atlassian.net/wiki/spaces/nlapid/pages/2789310530/Nanoleaf+Light+Panels+Open+API+Documentation). It was read in a browser on 30 December 2026. The code was written from notes on it, not from the page itself.

Support articles:

- [Quick Start Guide](https://support.nanoleaf.me/hc/en-us/articles/41105798500628-API-Quick-Start-Guide)
- [Authentication & Security](https://support.nanoleaf.me/hc/en-us/articles/41108368751892-API-Authentication-Security)
- [Documentation & Forum Guidelines](https://support.nanoleaf.me/hc/en-us/articles/46020382680468-API-Nanoleaf-OpenAPI-Documentation-Forum-Guidelines)
- [Notice to Readers & Change Log](https://support.nanoleaf.me/hc/en-us/articles/38580619873300-API-Notice-to-Readers-Change-Log)
- [Recommended Skill Level](https://support.nanoleaf.me/hc/en-us/articles/41102698056596-API-Recommended-Skill-Level)

These refuse automatic reading with "403 Forbidden". They were read once, on 30 December 2026, through the site's article API. **Don't do that again.** Read them in a browser.

## Run the tests

```
cargo test --locked -p nanoleaf
```
