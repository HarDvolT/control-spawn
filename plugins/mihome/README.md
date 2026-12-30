# Mi Home plugin: the part that talks to the devices

A Rust library that talks to Xiaomi / Mi Home devices on the home network, without the internet. It speaks their local protocol, miIO.

It is a library, not a running plugin yet. It knows nothing about Control Spawn's own messages or the plugin kit. Those get connected later.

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
| `src/net.rs` | The sockets. The only file that uses the network or a clock |

## For whoever connects it to the app

- Give every device its own `Connection` and call `step` in a loop. `net.rs` starts with an example. `step` waits, so use a thread for each device, or drive `Device::next` and `Device::received` from your own async code.
- After `Offline`, run `net::search` now and then. If the device has a new address, call `move_to` on the connection and `look_now` on the device.
- The library stores nothing and logs nothing. Tokens, device numbers and addresses are left out of debug output, but an `Info` holds the device's hardware address, so don't log its fields.
- When a lamp comes back, it is read before anything is changed, but a waiting change follows right after. Noticing "somebody changed this lamp in Mi Home" is core's job, as the plan says.

## Tests

Run these in this folder. They use a pretend device and made-up numbers. No device and no home network is needed.

```bash
cargo test --locked
```
