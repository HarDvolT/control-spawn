# ZLT router (Rust)

Reads the signal and the connected devices from a ZLT X17M 5G router. It can't change anything on the router: the code only knows four messages (ask for a login token, log in, read the signal, read the device list).

This is the Rust version of `src/ControlSpawn.Router`, as a plugin of the new app. The app shows the kind of network, the signal and how many devices use the router.

**Not tested on a real router yet.** The automatic tests use a pretend one.

## Try it at home

You need [Rust](https://rustup.rs) and a PC on the router's network.

This tries the router part alone, without the app.

1. Close Control Spawn, the router widget and the router's web page. The router allows one login at a time.
2. In this folder, run:

   ```
   cargo run --release --locked --bin zlt-status
   ```

3. Type the router's address, then the password. Nothing shows while you type the password, and it isn't saved.

The normal output has no addresses, device names or cell ids. `cargo run --release --locked --bin zlt-status -- --private` prints those too. Don't post that part online.

If the password is refused, check it before trying again. The router may lock the login after several wrong ones.

## Where things are

| File | What it does |
|---|---|
| `src/protocol/` | Builds the messages and understands the replies. No network |
| `src/client.rs` | Login and session rules |
| `src/poll.rs` | How often to ask: signal every 2 s, devices every minute |
| `src/net.rs` | The HTTPS connection. The only file that uses the network |
| `src/plugin.rs` | All of it as a plugin: what it asks for, what it keeps, and what it says when something is wrong |
| `src/zlt-status.rs` | The small test tool |

Run the tests with `cargo test --locked -p zlt`. They need no router. All test data is made up.

## As a plugin

- The user types in the address and the password on the Plugins page. The app keeps the password, and also the session and the certificate of the last run, locked with the Windows account.
- It asks every 5 seconds. After a refused password it waits longer each time, so the router doesn't lock the login.
- The router lets in one program at a time. If something else keeps signing in, the plugin stops for half an hour and says so.
- The router signs its own certificate. The first one seen is trusted. A different one later is refused before anything is sent, and the user has to press Save again to trust it.
