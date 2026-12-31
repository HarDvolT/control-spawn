# The plugins, for people who use them

A plugin brings one kind of device into Control Spawn. These come with the **preview** of the new app. Today's app doesn't use them.

**Nobody has tried any of them on a real device yet.** They were tested with pretend lamps, a pretend router and so on. So expect surprises, and please tell us about them.

| Plugin | What it does | What you type in |
|---|---|---|
| [Govee](#govee) | Changes Govee lights | Nothing |
| [LIFX](#lifx) | Shows LIFX lights, changes the plain bulbs you name | The names of your plain bulbs |
| [Logitech](#logitech) | Shows one mouse. Changes nothing | Nothing |
| [Mi Home](#mi-home) | Changes Yeelight bulbs, shows Careli air fryers | A key for each device |
| [Nanoleaf](#nanoleaf) | Changes one set of light panels | An address |
| [OpenRGB](#openrgb) | Finds the PC's own lights | Nothing |
| [Shelly](#shelly) | Shows one plug, relay or dimmer, and can turn it off | An address |
| [WLED](#wled) | Changes one light strip | An address |
| [Yeelight](#yeelight) | Changes Yeelight lamps | Nothing |
| [ZLT 5G router](#zlt-5g-router) | Shows signal and devices. Changes nothing | An address and a password |

## Good to know

- Each plugin runs in a box of its own, away from your files. The plugins' files aren't checked for a signature yet, so only use a preview from our own page.
- Keys and passwords stay on this PC, locked for the account that runs the plugins: yours, or the preview service's own if you installed it. Another program that runs as you could still open them. Addresses aren't secret and are kept as plain text.
- **Find devices** on the Plugins page looks again at once. **Set up** is there only when a plugin needs something from you.
- An address has to be the numbers of your home network, such as `192.168.0.20`. Your router's list of devices shows it. A router can give a device a new number after a while. Then type that one in, or give the device a fixed address in the router.
- If nothing is ever found, a VPN, a second network or a network that Windows calls "Public" can be the cause. Set only your own home network to "Private" in Windows, never one in a café or hotel.
- "It failed too often, so it was turned off." means that a plugin kept crashing. Turn it on again on the Plugins page. If it happens again, tell us.

## Govee

**What it does.** On or off, brightness, colour and white tone of Govee lights. Only lights that offer **LAN** in the Govee Home app work. Switch LAN on there first. From then on, every device on your home network can control the light.

**On purpose:** Govee's ceiling fans with a light are only shown, never changed, because "turn off" might also move the fan. A light whose model can't be read is treated the same.

| On the screen | What to do |
|---|---|
| "No answer. Is it switched on, and is LAN on for it in the Govee Home app?" | Check both |
| "Can't listen on UDP port 4002, where Govee lights answer. Is another program for them running?" | Close other programs for Govee lights. It tries again by itself |
| "Another light answers at its address now." | Press Find devices |
| "Only read, never changed: it is a ceiling fan, or it can't be told apart from one." | Nothing. That is on purpose |

## LIFX

**What it does.** Shows LIFX lights. On or off, brightness, colour and white tone for the plain bulbs you name.

**What you type in.** Every light starts as "only read". To change a plain bulb, type its name under Set up, at "Plain bulbs that may be changed", with commas between several. **Never a strip, tile or candle:** a change would paint all of it in one colour.

**On purpose:** strips, tiles and candles are only shown. Before a bulb you named can be changed, the plugin also asks it whether it is one of those. That is a second check, and it can miss one, so keep them out of the list.

**Also on purpose:** colour and brightness for a light that is off wait until you turn it on here.

| It says | What to do |
|---|---|
| "No answer. Is it switched on at the wall, and on this network?" | Check both |
| "Only read. If it is a plain bulb, type its name under Set up: never a strip, tile or candle." | Do that, only if it is a plain bulb |
| "Only read, never changed: it answers like a strip, tile or candle." | Nothing. That is on purpose |
| "Still checking what kind of light it is. Try again in a moment." | Try again |

It was only tried with pretend lights.

## Logitech

**What it does.** Battery, DPI and polling rate of the PRO X Superlight 2 (also sold as PRO X2 Superlight). Only this model, and only one of them. It never changes the mouse.

| On the screen | What to do |
|---|---|
| "Its receiver isn't plugged in." | Plug it in |
| "It's asleep or switched off. Move it to wake it up." | Move it |
| "It can't be read right now." | Wait. It is read again every few minutes |

**Most doubtful:** the battery, which we worked out from another Logitech mouse.

## Mi Home

**What it does.** On or off, brightness, colour and white tone of Yeelight bulbs in Mi Home. Careli air fryers (`maf10a` and `maf02`) are only shown.

**On purpose:** nothing here can start, stop or heat the fryer.

**What you type in.** Every device has a key of its own: 32 characters, 0 to 9 and a to f. Paste one and press Save. The plugin finds out which device it opens. Then do the next one. The plugin can't fetch the keys for you. **A key works like a password.** Don't post it or send it to anyone.

| On the screen | What to do |
|---|---|
| "That isn't a key. A key has 32 characters, 0 to 9 and a to f." | Copy it again, without spaces |
| "No device took that key. Is the device switched on, and is the key from the same Mi Home account?" | Check both, then paste it again |
| "It doesn't take its key any more. That happens when it was added to Mi Home again. Paste the new key on the Plugins page." | Get the new key and paste it |
| "The key is right, but Control Spawn can't use this device yet" and its name | Nothing. This kind of device isn't built yet |
| "No answer. Is it switched on at the wall?" | Switch it on |

## Nanoleaf

**What it does.** All panels together are one lamp: on or off, brightness, colour and white tone. Effects can't be chosen yet.

**What you type in.** The address of the panels. Then hold their on-off button for 5 to 7 seconds until the light flashes, and press Save within 30 seconds. The Skylight has no button: use "Connect to API" in Nanoleaf's app.

| On the screen | What to do |
|---|---|
| "That isn't an address on the home network. It looks like 192.168.0.20." | Type in the numbers, not a name |
| "The panels weren't ready to pair. Hold their on-off button until the light flashes, then press Save within 30 seconds." | Do that again |
| "The panels no longer take their key. Hold their on-off button until the light flashes, then press Save within 30 seconds." | Do that again |
| "No answer. Do the panels have power, and is the address still right?" | Check both. With a new address, pair again |
| "Something answers there, but not like Nanoleaf panels. Is the address right?" | It is another device's address |

If you choose the colour it had before an effect, nothing happens. Choose another colour first.

## OpenRGB

**What it does.** Finds the lights of the board, memory, graphics card and more through **OpenRGB**, a separate program that has to run on this PC. The colours come from the Lighting page.

**In OpenRGB itself**, open the "SDK Server" tab, use the host `127.0.0.1` and press "Start Server". Some other guides say `0.0.0.0`. Don't use that: it opens your lights to the whole network.

**Fans and strips on the board's light connectors** stay dark until somebody says how many lights hang there. The board can't find that out. Press "How many lights?" on the Lighting page and type the number for each connector: count the lights of everything on it, often 8 or 12 for one fan. It is sent once the colours are set here, and the board's lights may blink. If a number is wrong, some lights stay dark or show the wrong part of an effect. Type another one then.

**On purpose:** Control Spawn doesn't save colours in a device, because that can wear out its memory. A device that can only show colours by saving them is left alone. The lights of the PC's memory keep their own colours for now, until they had a test of their own. While Control Spawn sets the colours, don't pick another mode in OpenRGB: up to 2 seconds of colours could be saved before Control Spawn notices. Colours are sent only when you switch that on, and never while today's app runs.

| On the screen | What to do |
|---|---|
| "OpenRGB isn't running on this PC." | Start OpenRGB. Then open its "SDK Server" tab and press "Start Server" |
| "OpenRGB doesn't find it any more." | Look for the device in OpenRGB's own window |
| "This version can't show lights of this size." | Nothing yet |
| "Update OpenRGB: …" | This OpenRGB is too old to say which modes a device saves, so its lights are left alone. OpenRGB 1.1 is new enough |
| "Install OpenRGB in C:\Program Files. …" | The OpenRGB that runs lies in a folder that any program may change, such as Downloads, so its place can't be trusted. Close it and install OpenRGB in `C:\Program Files` |
| "Close the program on port 6742, then start OpenRGB. …" | Another program sits where OpenRGB should be. The sentence names it |
| "Close all but OpenRGB: …" | Two programs listen there. Leave only OpenRGB open |
| "Start OpenRGB again: …" | The program there changed or couldn't be read. Close OpenRGB and start it again |
| "The lights are shown, but can't be changed yet: OpenRGB was started by today's app or by Windows." | Nothing can be done in this window yet. Today's app, if you use it, still sets them |

It was also tried with the real OpenRGB program, but only on Linux and with pretend lights.

## Shelly

**What it does.** Shows if a Shelly plug, relay or dimmer (Gen2 or newer) is on, its power and its temperature. You can turn it off.

**On purpose:** it can never turn anything on, because a plug may have a heater on it. **The Shelly itself still can:** when power comes back after a cut, and through its own timers, schedules, scripts, button or app. Check those settings yourself, above all with a heater on it.

**What you type in.** The address of the Shelly.

| On the screen | What to do |
|---|---|
| "No answer. Does it have power, and is the address right?" | Check both |
| "It answers, but not like a Shelly. Is that the right address?" | It is another device's address |
| "Another device answers at this address now. If that is right, press Save." | Press Save only if you swapped the Shelly |
| "It has a password on. Logging in isn't built yet, so it can't be read or turned off." | It can't be used here yet. Don't take the password off for this, and never on a plug with a heater |
| "This Shelly is too old. Gen2 or newer is needed." | It can't be used |
| "It took the command, but says it is still on." | **Go there and turn it off by hand** |
| "It took the command, but didn't say whether it is off." | **Go there and check by hand** |
| "It didn't take the command" and a reason | **Go there and check by hand** |
| "It didn't answer." | **Go there and check by hand** |
| "Another device answers at its address now, so nothing was sent to it." | **Go there and check by hand** |
| "It isn't connected right now, so nothing was sent." | **Go there and check by hand** |
| "Nothing was sent to it." and a reason | **Go there and check by hand** |

## WLED

**What it does.** A light strip with the WLED firmware as one lamp: on or off, brightness and colour. It has no white tone and no effects yet. Choosing another colour ends a running effect.

**What you type in.** The address of the strip. A name such as `wled.local` doesn't work.

| On the screen | What to do |
|---|---|
| "No answer. Is it switched on, and is the address right?" | Check both |
| "It answers, but not like WLED. Is that the right address?" | It is another device's address |
| "It keeps saying that it is busy." | Wait a moment |

While an effect runs, the app still shows the last plain colour. Choosing that same colour does nothing, so choose another one first.

## Yeelight

**What it does.** On or off, brightness, colour and white tone of Yeelight lamps. Switch **LAN Control** on in the Yeelight app first. From then on, every device on your home network can control the lamp.

| On the screen | What to do |
|---|---|
| "Running. Nothing found yet. A lamp only answers when LAN Control is on in the Yeelight app." | Switch it on there, then press Find devices |
| "No answer. Is it switched on at the wall, and is LAN Control on in the Yeelight app?" | Check both |

## ZLT 5G router

**What it does.** Shows the connection, the signal and how many devices use a ZLT X17M router. It can't change anything on it.

**What you type in.** The address you open in the browser, and the password of that page, not of the Wi-Fi. The router lets in **one program at a time**. So first turn the router off in the settings of today's app, and close the router's page.

The first time, the plugin trusts the router it meets and remembers it. If another one answers later, it gets nothing until you press Set up and Save.

| On the screen | What to do |
|---|---|
| "That address can't be right. It looks like 192.168.0.1." | Type only the address, such as `192.168.0.1` |
| "The router refused the password. Check it before you try again: too many wrong ones can lock it." | Check it on the router's own page first, and close that page again |
| "The router doesn't answer. Check its address, and that this PC is on its network." | Check both |
| "It answers, but not like a ZLT X17M. Is that the right address?" | It is another device's address |
| "Something else is signed in to the router, and it lets in one at a time. Turn the router off in today's app, or close its web page." | Close the router's page and turn the router off in today's app |
| "This isn't the router we know: it shows another certificate, so nothing was sent to it. If your router is new or was just updated, press Set up and then Save to trust it." | Do that only if your router really changed |
| "The router can't be read right now." | Wait a moment |
