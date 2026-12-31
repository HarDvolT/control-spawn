# Write your first plugin

Part of the [Rust plan](README.md). This takes you from nothing to a tested plugin. You need to know a little Rust.

**What you can do today, and what you can't.** You can write a plugin and test it. You can't add it to the app yet: the new core only loads the plugins that come with it. Loading your own folder is a later stage ([stage 4b](README.md#stages)).

## 1. What a plugin is

A small program that knows one brand or protocol. The app starts it, gives it a private pipe, and they send each other one line of JSON at a time. The kit, `cs-plugin-sdk`, does the pipe, the pings, the limits and the shutdown. You say what your devices are and what to do when the user changes one.

A plugin can never touch a fan. There is no message for it.

## 2. What you need

- Windows.
- Rust 1.89 or newer, from [rustup.rs](https://rustup.rs). Let it install the Visual Studio build tools when it asks.
- git.

Get the tool for plugin authors, `cs`:

```powershell
git clone https://github.com/HarDvolT/control-spawn
cargo install --path control-spawn/crates/cs --locked
```

## 3. Make a plugin

An id is your own domain backwards and a name, in small letters, such as `com.example.lamp`. With no domain, `io.github.yourname.lamp` works.

```powershell
cs plugin new com.example.lamp
cd com.example.lamp
```

Cargo fetches the kit from GitHub the first time you build. To use the copy you cloned instead, add `--sdk` with the path of its `crates/cs-plugin-sdk` folder when you make the plugin.

You now have a plugin with one pretend lamp:

| File | What it is |
|---|---|
| `plugin.json` | What the plugin is and what it may do |
| `Cargo.toml` | An ordinary Rust project |
| `src/main.rs` | The plugin |
| `src/tests.rs` | Its tests |
| `README.md` | The commands, to have them at hand |

## 4. Build and test it

```powershell
cargo test
cargo build --release
cs plugin test . --change
```

`cs plugin test` checks `plugin.json`, starts your program and plays the app's part: hello, a ping, find devices, a change of a light, new settings, stop. Each line starts with `ok`, `skip` or `FAIL`. It ends with 0 when all passed, 1 when something failed, and 2 when the command was wrong or there is no such folder, so a build server can use it.

**It runs your plugin as a normal program, with your rights.** Test only code you trust, and keep real keys and tokens out of the place where you run it.

**`--change` switches a real lamp if your plugin finds one.** It turns one lamp your plugin reports on, at 40%. Without `--change` the test sends a change that asks for nothing, which only shows that your plugin answers.

## 5. Make it yours

Open `src/main.rs`.

- `discover` runs after the start, and when the user presses Find devices. Look for your devices there and `add` each one. Its id is your own name for it, such as a serial number, and has to stay the same after a restart.
- `light` runs when the user changes a lamp. Only the fields that are there changed. Tell the lamp, and when it says yes, say what it shows now with `host.shows`. Never report what you only hope for.
- An error you return is shown to the user. `Error::Offline` says the device didn't answer.
- The calls come one at a time, and a change has 5 seconds. For a lasting connection, start a task in `discover` and hand it the work.
- **When you lose a lamp, forget every change that still waits for it,** in a queue of yours too, and refuse new ones with `Error::Offline`. Kept, a change would come true hours later, over what somebody did at the switch. The app remembers what was asked and decides what to send when the lamp is back.
- **When it is back, say `host.online` first and then `host.shows`,** even if nothing changed. Until you do, the app sends it nothing that was waiting. Say only what you have just read from the lamp, never what you remember. If you call `shows` only on a change, forget what you said last when you lose the lamp.

What else there is (battery, mouse, router and appliance readings, events, notifications, secrets) is in [`Host`](../../crates/cs-plugin-sdk/src/host.rs) and [`Plugin`](../../crates/cs-plugin-sdk/src/lib.rs). The [Yeelight plugin](../../plugins/yeelight) is a real one to read.

## 6. plugin.json

| Field | What goes in it |
|---|---|
| `id` | The same as the folder's name |
| `name`, `publisher` | Shown to the user, 80 characters at most |
| `version` | Yours, such as `0.1.0` |
| `sdk` | The kit it was built for. `^0.1` today |
| `platforms` | `windows-x64` |
| `provides.capabilities` | What your devices can do, such as `light@1`. The same as `CAPABILITIES` in your code |
| `permissions` | `network.lan`, `network.internet`, `notifications`, `secrets`, `hid`. Empty means none |
| `setup` | What the user types in, such as an address or a key |
| `backend.run` | The program, inside this folder |

The exact rules are in [plugin.schema.json](../../contracts/plugin.schema.json). Appliances that heat are only for plugins that ship with the app.

If your plugin talks to devices on your network, add `"network.lan": true`. **The test doesn't check this**: it has no sandbox, so a missing permission only shows once the app runs the plugin in one.

A key or password goes in `secrets`, and in `setup` as `"kind": "secret"`:

```json
"permissions": { "secrets": ["key"] },
"setup": [{ "name": "key", "label": "Key", "kind": "secret" }]
```

Read it with `host.secret("key")`. In the test it is always empty, and so are the settings, so your plugin has to start without them.

## 7. What a passing test doesn't tell you

- Whether it works in the sandbox, with its network permissions and its memory and processor limits.
- Whether it works with your real device. The test hands it none, and no USB device. A plugin that searches your network can still find real ones by itself.
- Whether it behaves after hours, or after sleep.

The whole protocol, for a plugin in another language, is in [DESIGN-plugins.md](../DESIGN-plugins.md#5-the-protocol). `cs plugin test` doesn't care what the program is written in.
