# Yeelight plugin

Lamps with "LAN Control" switched on in the Yeelight app. Everything stays on the home network.

- `src/lib.rs` looks for lamps and hands each one to its own task.
- `src/bulb.rs` is that task: one connection to one lamp.
- What to say to a lamp, and when it counts as gone, is in `crates/cs-device-protocols/src/yeelight`.

Tested against pretend lamps only, so far. Known limit: the search goes out on the PC's main network connection. With a VPN on, or two networks, lamps on the other one aren't found.
