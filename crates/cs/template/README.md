# @NAME@

A Control Spawn plugin with one pretend lamp. Its id is `@ID@`.

```powershell
cargo test                     # your own tests
cargo build --release          # the program plugin.json points to
cs plugin test . --change      # talks to it the way the app does
```

`--change` switches the lamp on. That is harmless here, because the lamp is a pretend one. Once your
plugin finds real lamps, leave `--change` out unless you want one switched.

| File | What it is |
|---|---|
| `plugin.json` | What the plugin is and what it may do. Put your name in `publisher` |
| `src/main.rs` | The plugin |
| `src/tests.rs` | Its tests |

The folder has to keep the plugin's id as its name.
