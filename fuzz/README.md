# Fuzzing

Random input for everything here that reads bytes from outside. It needs Linux and a nightly compiler
([why](../docs/rust/crates-and-ci.md)). The normal build never sees this folder. Nothing here opens a socket or talks to
a device.

## Run one target for a minute

Once:

```sh
rustup toolchain install nightly
cargo install cargo-fuzz --version 0.13.2 --locked
sudo apt-get install libssl-dev pkg-config   # the router plugin links the system's TLS
```

Then, from the repository root:

```sh
mkdir -p fuzz/corpus/json_rpc
cargo +nightly fuzz run json_rpc fuzz/corpus/json_rpc fuzz/seeds/json_rpc -- -max_total_time=60
```

New inputs go to the first folder (`corpus/`, not committed). The seeds are only read.

## Targets

| Target | What it reads |
|---|---|
| `pipe_lines` | A pipe's bytes, cut into lines |
| `json_rpc` | One JSON-RPC message |
| `app_pipe` | What today's C# service sends |
| `core_pipe` | Window requests and core snapshots |
| `guardian_pipe` | `fans.setMode` parameters (message shapes only) |
| `plugin_manifest` | `plugin.json` |
| `plugin_session` | What a plugin sends to the host |
| `plugin_sdk` | What the host sends to a plugin |
| `miio_packet` | One Mi Home (miIO) packet |
| `miio_device` | A Mi Home lamp's or fryer's answers |
| `yeelight_search` | A Yeelight bulb's answer to the search |
| `yeelight_lamp` | A Yeelight bulb's lines |
| `zlt_replies` | The ZLT router's replies |
| `openrgb` | An OpenRGB server's bytes |

GitHub builds these targets with every change, but runs none of them.

The top of each file in `fuzz_targets/` says how its input is laid out. Binary seeds are written as `hex:` text.

## A finding

The run stops and saves the input under `fuzz/artifacts/<target>/`.

1. Run it again: `cargo +nightly fuzz run <target> fuzz/artifacts/<target>/<file>`.
2. Make it small: `cargo +nightly fuzz tmin <target> fuzz/artifacts/<target>/<file>`.
3. Decide whether the reader or the target's check is wrong.
4. For a reader bug, write a test with that input in the crate that has the reader, and fix it there.
5. Keep the small input in `fuzz/seeds/<target>/`. Seeds are made up: no real token, id or address.

A crash in a plugin or the host is worth a private report before a public one.
