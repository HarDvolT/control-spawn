# ZLT router (Rust)

Reads the signal and the connected devices from a ZLT X17M 5G router. It can't change anything on the router: the code only knows four messages (ask for a login token, log in, read the signal, read the device list).

This is the Rust version of `src/ControlSpawn.Router`. It will become the router plugin. It isn't connected to the app yet.

**Not tested on a real router yet.** The automatic tests use a pretend one.

## Try it at home

You need [Rust](https://rustup.rs) and a PC on the router's network.

1. Close Control Spawn, the router widget and the router's web page. The router allows one login at a time.
2. In this folder, run:

   ```
   cargo run --release --locked
   ```

3. Type the router's address, then the password. Nothing shows while you type the password, and it isn't saved.

The normal output has no addresses, device names or cell ids. `cargo run --release --locked -- --private` prints those too. Don't post that part online.

If the password is refused, check it before trying again. The router may lock the login after several wrong ones.

## Where things are

| File | What it does |
|---|---|
| `src/protocol/` | Builds the messages and understands the replies. No network |
| `src/client.rs` | Login and session rules |
| `src/poll.rs` | How often to ask: signal every 2 s, devices every minute |
| `src/net.rs` | The HTTPS connection. The only file that uses the network |
| `src/bin/zlt-status.rs` | The small test tool |

Run the tests with `cargo test --locked`. They need no router. All test data is made up.

## For the plugin

- The app has to give the plugin the address, the password, and the session and certificate fingerprint of the last run. This code saves nothing itself.
- The router signs its own certificate. The first one seen is trusted, and a different one later is refused before anything is sent (`CertificateChanged`). The app should then ask the user whether to trust the new one.
- Delete the `[workspace]` line in `Cargo.toml` when this folder joins the repository's workspace.
