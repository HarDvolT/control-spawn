# Mi Home plugin

Talks to Xiaomi / Mi Home devices on the home network, without the internet. It speaks their local protocol, miIO.

**Not tested on a real device as a plugin yet.** The automatic tests use a pretend lamp and a pretend fryer.

## What it can do

| Device | Read | Change |
|---|---|---|
| Yeelight bulbs (`yeelink.light.*`) | On or off, brightness, colour, white | The same |
| Careli air fryers `maf10a` and `maf02` | What it is doing, time, temperature it was set to, settings | **Nothing** |
| Anything else | Its model name | Nothing |

**The fryer is read only.** The messages that could start it, or change its temperature or time, don't exist in this code. The app gets those later, with its own confirmation.

## When a device counts as offline

- **A late answer to an older question** is skipped. We keep listening for the right one.
- **A "no"** is asked once more after 2 seconds. A second "no" is reported. The device stays online.
- **Silence** is tried three times, 2 seconds each. Only then is the device offline. We look for it again after 2, 5, 10 and then every 30 seconds.
- **It says hello but never answers a command.** Then it is there, and the token is probably wrong. That is its own status, `TokenNotAccepted`.

One device gets at most 60 packets in any minute, hellos and second tries included, and at most one command a second.

## Where things are

| File | Holds |
|---|---|
| `src/packet.rs` | Builds, encrypts and reads packets |
| `src/session.rs` | Questions, answers, second tries, online and offline |
| `src/pace.rs` | The limit of 60 a minute |
| `src/lamp.rs`, `src/fryer.rs` | One bulb, one fryer |
| `src/search.rs`, `src/models.rs` | Finding devices, and what they are |
| `src/net.rs` | The sockets. The only file that uses the network |
| `src/plugin.rs` | All of it as a plugin: the keys, a thread for each device, and the search |

## Keys

Every Mi Home device has a key of its own, 32 letters and numbers (Xiaomi calls it a token). The user pastes one on the Plugins page and doesn't say whose it is. A device stays silent for a wrong key, so the plugin asks all devices that don't work yet and keeps the key for the one that answers. The app keeps the keys, locked with the Windows account.

A device whose key we don't have isn't shown. Fetching the keys from Xiaomi, or from today's app, comes later.

## Tests

Run these in this folder. They use a pretend device and made-up numbers. No device and no home network is needed.

```bash
cargo test --locked -p mihome
```
