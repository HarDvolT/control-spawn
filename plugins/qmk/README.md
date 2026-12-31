# QMK and VIA keyboards: the messages

Many keyboards run QMK, often with VIA. This code builds the one question "which protocol version do you speak?" and reads the answer.

It opens nothing. It isn't connected to the app, and there is no plugin program around it yet.

## Tested or not

**Nothing was tried on a real keyboard.** It follows documentation and two files of QMK, and the tests use made-up answers.

## What it can do

- Refuse the Redragon K632 first: `258A:0049` on its cable and `25A7:FA70`, its wireless receiver ([why](../../docs/devices/redragon-k632nb.md)). Other keyboards share these numbers and are refused too.
- Accept only usage page `0xFF60` with usage `0x61`. A keyboard whose maker changed them is refused.
- Build the question: 33 bytes, which are the report id `0`, then the 32-byte report. The report is `0x01` and zeros.
- Read the answer: exactly 33 bytes, report id first. A version from 1 to 255, "I don't know that question", or refused.

Nothing else can be built: no keys, lights, settings, saving, reset or bootloader jump.

**No light count.** The documentation read here gives no question that reads it, so there is none. QMK sets the number when the firmware is built.

Passing the check doesn't prove that a device runs VIA. Another firmware on the same channel could take `0x01` to mean something else.

## How the app uses it

1. `Keyboard::accept(vendor, product, usage_page, usage)`.
2. `keyboard.version_question()`. Write `as_bytes()` as it is.
3. Give what comes back to `read`. After any error, send nothing more.

A library for USB that drops the report id `0` from what it reads must have it put back.

## Before the first live test

1. The owner names the keyboard and its model. It must run QMK with VIA, and be one they can afford to lose. Not the Redragon.
2. Read its ids in Device Manager and check them against the never list. Know how to flash its firmware again.
3. Close VIA and the maker's programs, so that no answer goes to the wrong asker.
4. Send the question once. Nothing else.
5. Note the whole answer. Is it 33 bytes with id 0? Are the bytes after the version all zero? We refuse it otherwise.
6. Does the version match what VIA shows?
7. Does the keyboard still type, with the same lights and keys, also after unplugging it?
8. Stop at the first thing that is not as expected.

## Sources

Documentation, read on 2026-12-31 through a tool that summarises pages:

- QMK, [raw HID](https://docs.qmk.fm/features/rawhid): usage page, usage, 32-byte reports.
- VIA, [V3 changes](https://www.caniusevia.com/docs/v3_changes) and [changes after V3](https://www.caniusevia.com/docs/post_v3_changes): protocol versions up to 13.

The documentation doesn't give the question itself. These facts, and no code, were taken from QMK, which is GPL ([allowed as facts](../../docs/rust/crates-and-ci.md#licences)), also through the summarising tool:

| Fact | File |
|---|---|
| The question is `0x01` | [quantum/via.h](https://raw.githubusercontent.com/qmk/qmk_firmware/master/quantum/via.h) |
| An unknown question comes back with `0xFF` as its first byte | [quantum/via.h](https://raw.githubusercontent.com/qmk/qmk_firmware/master/quantum/via.h), and [quantum/via.c](https://raw.githubusercontent.com/qmk/qmk_firmware/master/quantum/via.c) for the rest staying as sent |
| The answer holds the version in the second and third byte of the report, high byte first | [quantum/via.c](https://raw.githubusercontent.com/qmk/qmk_firmware/master/quantum/via.c) |

The limit of 255 for a version is our own.

## Run the tests

```
cargo test
```
