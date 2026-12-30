# Logitech plugin

Shows the battery, DPI and polling rate of the Logitech PRO X Superlight 2, also sold as the PRO X2 Superlight. It changes nothing.

- `src/plugin.rs` is the plugin: it looks for the mouse, reads it every 5 minutes, and tells the app.
- `src/message.rs` and `src/features.rs` know the mouse's "language" (HID++ 2.0). They build the messages and read the answers, all as plain bytes.

It opens no USB device. The app does that, checks each message against a list, sends it, and hands the answer back. That list has only messages that read.

## Tested or not

| What | State |
|---|---|
| Building and reading messages | Tested with example bytes, written by hand from the documented layouts |
| The plugin with the app's core | Tested with a pretend mouse, in `crates/cs-core/tests/mouse.rs` |
| **A real mouse** | **Not tested at all.** No example here was recorded from one |
| Battery message on this model | A guess. A newer Logitech mouse has it, and we found no list for this one |
| Model numbers (`40A9`, `C09B`) in one answer | A guess from how other Logitech mice answer. If it's wrong, `is_superlight_2` says no, so nothing should be changed |

## What it can do

The messages can do more than the plugin uses:

- **Read:** protocol version, model, name, battery, DPI and its allowed values, polling rate and its allowed values, and whether the mouse follows its own saved profile.
- **Change:** DPI and polling rate, only to values the mouse offers. The plugin never sends these, and the app would refuse them.
- **Never:** firmware, pairing, macros, buttons, or the mouse's saved memory. There is no way to build such a message here.

## How to use the messages

1. `connection` tells whether a USB device is one we know.
2. `ping`, then `locate` each feature. The mouse decides where each one lives, so this can't be skipped.
3. `model_ids`, and stop if `is_superlight_2` is false.
4. Read with `battery`, `dpi`, `rate` and so on. Send `request.bytes()`, and give every report that comes back to `request.read()`. `Ok(None)` means "not the answer, keep waiting".
5. Change with `set_dpi` or `set_rate`, then **read again**. The mouse can accept a message and still keep its old value.

Use another software id for each request.

On Windows, the short and long messages are likely two separate parts of the device. Requests are always long. "The mouse is off" can arrive as a short one, so the app listens to both.

## Known limits

Only one mouse of this model is shown.

If `control` says `SavedProfile`, the mouse follows its own memory and may refuse or undo a change. Switching that off would also switch off the buttons saved on the mouse, so this code doesn't do it.

## Sources

- [libratbag](https://github.com/libratbag/libratbag) (MIT) and its open [pull request 1676](https://github.com/libratbag/libratbag/pull/1676): DPI, polling rate and control messages are ported from it. Its notice is in [LICENSE-libratbag.txt](LICENSE-libratbag.txt).
- [Logitech's public notes](https://github.com/Logitech/cpg-docs): the message format.
- Linux kernel and [Solaar](https://github.com/pwr-Solaar/Solaar) (both GPL): facts only, such as which byte holds the battery level. No code copied.

## Run the tests

```
cargo test -p logitech -p cs-core
```
