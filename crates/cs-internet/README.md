# cs-internet

The live ping and the speed test of `src/ControlSpawn.Router` (`PingMonitor.cs`, `SpeedTest.cs`), in Rust. This crate decides and counts. It has no socket, thread or clock of its own. The core brings them (`cs-core/src/internet.rs`), and the window shows the numbers in the router's panel on the Devices page.

## What it does

**Ping** (`ping::Monitor`): one a second to 1.1.1.1 or 8.8.8.8. It keeps the last 300 answers and gives average, lowest, highest, jitter, lost and spikes for any stretch of time. An answer slower than the 1 s timeout counts as lost. The caller calls `tick` when `due` says so.

A spike is the rule of `SpikeEvidence.cs`: an answer above 2.5 times normal and more than 40 ms above it. Normal is the middle one of the last minute's answers that weren't slow, and takes 10 of them. Slow answers are one spike until 2 normal ones in a row. A lost ping is never a spike. A spike that began before the stretch asked about counts if it has a slow answer inside it.

**Speed test** (`speed::Gate`): only when asked, one at a time, and it can be stopped. Ten timed requests give the ping (the middle one) and the jitter, in 20 s at most. Then 4 downloads at a time for 8 s or 150 MB, and 3 uploads for 6 s or 50 MB. The first second is left out of the speed, unless less than half a second follows it. The report says how many bytes were used, also after a failure or a stop. `speed::DATA_WARNING` is the sentence to show before the start.

There is no result when an answer is longer than asked for, a ping request fails or the pings take too long, every lane of a download or upload failed or was cut short, nothing arrived after the warm-up, or the test stood still for over 2 s (the PC slept, say). The byte counts and limits are of what the network reported: what is still on its way when a test ends costs data too.

## What the real network has to hold to

The real `speed::Network` is `cs-core/src/https.rs`, on `reqwest` ([crates-and-ci.md](../../docs/rust/crates-and-ci.md)) with Windows' own TLS. It has to:

- **Ask only what `Ask::url` says.** The address is fixed in the code. No setting, message or answer may change it.
- **Use https only,** with the usual certificate checks on.
- **Follow no redirect.** Report `NetError::Redirected`.
- **Limit every answer.** Never hold a whole body in memory. Pass on `Moved` for each piece, and stop reading once it is past what was asked. An upload's answer gets a small fixed limit, and its headers too.
- **Say `Done` only for a success status** and a body that ended properly.
- **Never block** in `start` or `stop_all`, and in `wait` no longer than told. So the requests run on their own threads or tasks and send their news through a channel. A bounded one, so a fast server can't fill the memory.
- **Stop for real** in `stop_all`. Whatever keeps running keeps using data.
- **Keep one connection per lane,** so a ping doesn't include opening it.
- **Ask for no compression,** and upload random bytes.
- **Keep and send no cookies.**
- **Put no name or version of ours in the headers.**
- **Send fixed bytes in the ping.** The same every time, with nothing about the PC or the user in them. This goes for the echo below too.

## The echo

`cs-win/src/internet.rs` sends it with `IcmpSendEcho`, without admin rights. It gives the round trip only when the reply's status is success and it came from the address that was asked. The call blocks, so core pings on a thread of its own. Windows reports whole milliseconds, so under 1 ms reads as 0, as in C#. Both targets are IPv4, so there is no IPv6 echo.

## How the core uses it

- **The live ping doesn't just run.** It would use roughly 300 MB a month if it always did (an estimate). It runs while a window shows the router's panel (the window says so, and a window that goes away counts as not showing it), or while the user switched "Keep measuring" on. The switch isn't saved: a core that starts again has it off.
- **A speed test starts only on `speed.start`,** which the window sends after the user pressed for one and agreed to `speed::DATA_WARNING`. On a connection that Windows calls metered it takes a second yes, and the core refuses a start without it. When Windows can't say, it counts as not metered.
- **The page says who sees the internet address:** the companies behind 1.1.1.1, 8.8.8.8 and speed.cloudflare.com.

## What is missing

- A widget: the Rust app has none yet.
- A place for a PC whose router Control Spawn doesn't know. The numbers are in the router's panel only.
- A chart of the pings.
- Reading `ping.exe` output (`ParsePing`): only C# tests use it.
- The "spike detective" (`Spikes.cs`), which says what may have caused a spike. The plan drops it.

## What was not tried

No test asks the internet: the speed test runs against a pretend server on 127.0.0.1 over plain HTTP, and the echo only goes to 127.0.0.1. So the TLS connection to the real server was never made, and it is not known how close the speeds come to what the C# app shows on the same line. An upload's bytes are counted when the client takes them, a little before they leave the PC. Comparing with the C# app costs up to 200 MB a test, so only the owner may start that.
