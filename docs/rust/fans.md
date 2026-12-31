# Sensors, fans and fan safety in Rust

Part of the [Rust plan](README.md). The ten plugin fan rules are in [DESIGN-plugins.md, section 2](../DESIGN-plugins.md#2-fan-safety-the-rules-this-design-cant-break) and don't change.

Read from `main` at 67c4c74 and the LibreHardwareMonitor (LHM) 0.9.6 source. Nothing here was run on the real PC. Fan control is verified on one board only: ASUS ROG STRIX B850-F GAMING WIFI.

This file is about the owner's board and PC. Readings on other PCs, and how another board gets fan control, are in [other-pcs.md](other-pcs.md).

Labels: **Known** = read in code or docs. **Guess** = likely, not checked. **Spike** = only a test can say.

Paths: `H/` = `src/ControlSpawn.Hardware/`, `S/` = `src/ControlSpawn.Service/`, `G/` = `src/ControlSpawn.FanGuard/`, `C/` = `src/ControlSpawn.Core/`. Line numbers are for 67c4c74.

## 0. Read this first: the BIOS handoff after a crash

**In 1.0.7, the handoff after a crash writes nothing.** This is known from source, not yet seen on the PC. LHM's `SetDefault()` puts back the two register values it saved before its own first write, in memory, per process ([Nct677X.cs](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/Nct677X.cs), `SaveDefaultFanControl` and `RestoreDefaultFanControl`). FanGuard is another process, so it had nothing to put back. The fans kept their last speed, and the restarted service then took that speed for the BIOS setting.

**PR 60 and [PR 61](https://github.com/HarDvolT/control-spawn/pull/61) fix this in C#.** Both were merged on 2026-12-30. Neither is live-tested or in a release yet.

PR 60:

- Before its first fan write after a boot, the service reads mode and duty for all 7 headers and saves them to `%ProgramData%\Control Spawn\fans\fan-baseline.json`. No baseline, no write.
- A restart in the same boot reuses the file. FanGuard restores from it, reads the chip back, and tries once more if a mode is wrong.
- Only SYSTEM and administrators can write the folder. A file with another owner is ignored.

PR 61:

- A second file, `fans-written.json`, says "we wrote fans this boot". If it is there and the baseline is lost, FanGuard puts every header at 100%, and the log asks for a restart. Our own speed is never saved as the BIOS one.
- After a normal stop, the service reads back each header it wrote and tries once more.
- The logs show the boot id and start time.

### What C# still needs, in stage 0
C# drives the fans until stage 6, so these come first in C#. They go out as version **1.0.8**, agreed with the owner on 2026-12-30: only fan safety and the secrets folder. Every other finding from the two reviews of that day is solved in Rust. Writing Rust code doesn't wait for 1.0.8. Shipping stage 1 does, because its installer carries the C# service.

| # | Change | Why, read in the code at 02c8ed8 |
|---|---|---|
| 1 | **Sleep.** FanGuard counts on a clock that stops during sleep. The service hands back before sleep and arms again after | FanGuard counts with `Stopwatch` (`G/Program.cs:32`), which runs on through sleep, and the service has no sleep handling. On wake the guard may kill a healthy service. Not seen live yet, L0 looks for it |
| 2 | **Only the headers the user set up.** The rest stay with the BIOS | A header with no settings gets the Standard curve (`H/FanController.cs:74`). On the owner's PC those are empty. On another PC with this board, one could hold a pump |
| 3 | **Read back every jump to 100%, and the pump.** Try again until the chip has it | LHM skips a write without a word when the bus is busy for 10 ms, and never sends the same value twice |
| 4 | **Restore at start.** If the mark is from this boot, write the baseline back before anything else | If the service and FanGuard both die, the fans keep their last speed |
| 5 | **Check duty too.** When the expected mode is manual, the duty must match as well | Only the mode is compared today. The 100% fallback is manual, so a header stuck at 30% would pass |
| 6 | **FanGuard checks on `stop`** before it exits | It leaves without looking (`G/Program.cs:48`). The service checks its own stop, so this is a second look |
| 7 | **Safer measuring.** One fan at a time. A missing reading ends the hold on that tick. The speed where the fan stopped becomes its lowest speed | Two fans can be at 15% together. A hold beats a missing temperature until the third failure. A curve can go below the speed where the fan stops |
| 8 | **Warn about a pump that never starts** | `StallWatch` only knows a pump that has spun before |
| 9 | **Show the real state** of the handback | The Fans page always says "Armed" (`FansViewModel.cs:423`) |
| 10 | **Keep the secrets folder locked** during an install | The installer resets its permissions, so any user can read it until the service locks it again (`Configure-ControlSpawn.ps1:258`) |

[PR 63](https://github.com/HarDvolT/control-spawn/pull/63) holds the 1.0.8 fixes: every row but 6. Known gaps after it, closed by the Rust version in stage 6:
- **Row 6.** On a clean `stop`, FanGuard still leaves without looking. It would have to open the chip while the service is still closing it. The service checks its own stop.
- A measurement taken while readings failed is kept. Measure again if a fan's map looks wrong.

**Not in C#: reading back every normal fan write.** Row 3 covers the writes that matter most. A skipped change on a normal curve can stay lost until the target changes again, and at 90 °C row 3 takes over. The Rust guardian reads back every write on every tick. L1 also looks for it: the Rust reader compares the chip's duty with what C# says it set, and logs each difference.

**The fan owner mutex** (section 3) isn't needed while only C# can drive. It goes into the C# guardian in stage 4, before any Rust fan writer exists.

Test L0 decides if it all works. 1.0.8 isn't released, and no Rust code writes a fan, before L0 passes. The Rust version uses the same file and mark.

## 1. What must survive

### Limits and failsafe
| Behaviour | Where |
|---|---|
| CPU or GPU at 90 °C: every fan to 100% at once, no smoothing | `H/FanController.cs:19-32`, `:76` |
| GPU hotspot and memory junction limit is 105, not 90 | `H/FanController.cs:25-32` |
| One failed read or missing curve temperature: 100% on that tick | `H/FanController.cs:76-77` |
| Three failures in a row: failsafe is declared and beats any hold. One good read resets it | `H/FanController.cs:18`, `:21`, `:79` |
| Missing GPU readings count as a failed read, even when the CPU is fine | `H/LhmHardwareMonitor.cs:251`, `S/SensorModule.cs:31` |
| A snapshot older than 2 s is a failure, and sends no beat | `S/FanModule.cs:45-49` |
| Pump, header 7: always 100%. It can't be configured, held or measured | `H/FanController.cs:55`, `:76`, `:98`, `H/LhmHardwareMonitor.cs:191`, `S/FanInsight.cs:38` |
| A hold is 15 to 100%. NaN is refused | `H/FanController.cs:92-100` |
| Curve minimum is 20%. Only a hold (measuring) may go down to 15% | `H/FanCurveEngine.cs:8`, `:62` |

### Curves
| Behaviour | Where |
|---|---|
| Eight finite points, temperatures rising. Flat outside the ends. NaN gives 100% | `C/Models.cs:20-26`, `H/FanCurveEngine.cs:32-44` |
| Built-in Silent, Standard, Turbo and Full tables | `H/FanCurveEngine.cs:20-30` |
| Average, then hysteresis, then ramp. Start at 100% | `H/FanCurveEngine.cs:54-68` |
| Fast, Normal, Calm and Slow response values | `S/Settings.cs:22-25` |
| A source is the hottest sensor of its kind, so "GPU" follows the hotspot | `C/Models.cs:7-9` |
| Custom curve, then this fan's profile, then the shared profile, then built in | `S/Settings.cs:17-20` |

### Ownership and handoff
| Behaviour | Where |
|---|---|
| Exact board name only. Failed lookup: no control, retry after 30 s | `H/LhmHardwareMonitor.cs:223-241`, `:321-325` |
| Only the NCT6701D's 7 headers. GPU fans are never written | `H/LhmHardwareMonitor.cs:158-163`, `H/LhmFanReset.cs:14-15` |
| No fan write until sensors and FanGuard are ready | `S/FanModule.cs:21-34` |
| Guard lost: hand back, warn, restart it, never wait for it | `S/FanGuard.cs:34-58`, `:113-130` |
| 3 s without a beat: kill the service, wait up to 1 s, then restore. Closed stdin: restore at once | `H/FanHeartbeat.cs:9-13`, `G/Program.cs:33-49` |
| Guard serves only the service exe beside it | `C/ProductNames.cs:24-29` |
| Restore tries every header. One retry after 500 ms | `H/FanController.cs:107-115`, `H/LhmFanReset.cs:32-41`, `:60-64` |
| Crash restore is limited to 1.5 s, forced exit to 2 s, stop to 20 s | `H/FanController.cs:119-143`, `S/ShutdownWatchdog.cs:5-25` |
| Fans go back before anything that can block | `H/LhmHardwareMonitor.cs:202-214` |
| A failed loop hands back, retries after 1 to 30 s | `S/FanModule.cs:61`, `S/HostedModule.cs:48-54` |
| Observe mode never writes | `S/ObservingFanControlPort.cs:14` |

### Learned live
| Behaviour | Where |
|---|---|
| GPU reads run in a child process with a 1.5 s limit. Restart waits 5 to 60 s | `H/GpuSensorClient.cs:24-26`, `:91-98`, `H/LhmHardwareMonitor.cs:20` |
| GPU and RAM lights take turns with reads: 120 ms after a write, 60 ms after a read | `C/BusTurns.cs:24-62` |
| Memory modules read every 10 s at most: a read holds RAM lights for 200 ms | `H/LhmHardwareMonitor.cs:51-55`, `:173-180` |
| Disks (5 s) and network (1 s) stay off the fan path. Slow disks caused 7 guard trips in 24 h | `H/BackgroundSensorReader.cs:5-9`, `H/LhmHardwareMonitor.cs:36-45` |
| Name the device that is stuck, at 1.5 s | `H/SensorStallWatch.cs:10-43`, `S/SensorModule.cs:18-23` |
| `AsusFanControlService` makes the chip read 0xFF or 0. Warn | `H/AsusServiceCheck.cs:30`, `docs/HARDWARE.md:25` |
| Fan stall: 0 rpm for 5 s while driven. Pump stopped: under 500 rpm | `S/StallWatch.cs:12-37` |
| Measure steps 100% down to 15%, 5 s each | `S/FanInsight.cs:14-67` |

### LHM faults we must not copy
1. A write or read that can't get the bus lock in 10 ms is skipped silently.
2. A failed driver call returns zeros. A CPU at "0 °C" looks healthy and slows the fans.
3. The same speed is never written twice. If sleep resets the chip, our value doesn't come back, pump included.
4. A reading counts as fresh from the moment the round **ends**, not when its first sensor was read (`S/SensorModule.cs:39`). A slow round hides old values.
5. An empty answer from the GPU child counts as a good one (`H/GpuSensorClient.cs:78`). A sensor that disappears must count as failed.
6. Duty readback for headers 6 and 7 uses 0x017 and 0x029. Linux, for this chip family, reads [0xA09 and 0xB09](https://github.com/torvalds/linux/blob/master/drivers/hwmon/nct6775-core.c). The spike must compare them.

## 2. Reading and writing the hardware

| Part | Known | Guess | Spike must prove |
|---|---|---|---|
| Driver | Open `\\?\GLOBALROOT\Device\PawnIO`, load a module with 0xA1B22084, call it with 0xA1B22104 ([PawnIo.cs](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor/blob/v0.9.6/LibreHardwareMonitorLib/PawnIo/PawnIo.cs)) | Each open handle has its own module state | Two processes can hold LpcIO at once |
| Modules | Official builds are signed and [released here](https://github.com/namazso/PawnIO.Modules/releases) | The files LHM ships work unchanged | Pin each by SHA-256 on driver 2.2.0 |
| Fan chip | [LpcIO](https://github.com/namazso/PawnIO.Modules/blob/main/LpcIO.p). Mode 0x102, 0x202, 0x302, 0x802, 0x902, 0xA02, 0xB02. Duty is the same bank at 09. Tachometers 0x4B0 to 0x4BA, then 0x4CC | Mode and duty are the only registers we must save | Baseline after cold boot, Fast Startup and sleep |
| Ryzen 9800X3D | [AMDFamily17](https://github.com/namazso/PawnIO.Modules/blob/main/AMDFamily17.p), SMN 0x59800, bits 31:21 × 0.125, minus 49 if bit 19 is set. CCD1 at 0x59B08 ([k10temp](https://github.com/torvalds/linux/blob/master/drivers/hwmon/k10temp.c)) | Bits 17:16 also matter, as Linux says | Same values as C# within 1 °C |
| RX 9070 XT | LHM reads AMD's ADL driver library | ADL called from Rust gives the same sensors under SYSTEM | Edge, hotspot, memory and fan for 24 h |
| Memory temperature | [SmbusPIIX4](https://github.com/namazso/PawnIO.Modules/blob/main/SmbusPIIX4.p) and the [SPD5118 sensor](https://docs.kernel.org/hwmon/spd5118.html) | Both modules follow the standard | Reads with OpenRGB running, no RAM flicker |
| Disks | [`StorageDeviceTemperatureProperty`](https://learn.microsoft.com/en-us/windows/win32/fileio/working-with-nvme-devices) on Windows 10 and later | Works for this PC's NVMe drives | Whether spinning disks need SMART calls |
| Board, memory use, network | `GetSystemFirmwareTable`, `GlobalMemoryStatusEx`, `GetIfTable2` | None | Board text matches exactly |

**GPU.** Start with ADL, which works today. [ADLX](https://gpuopen.com/adlx/) is newer and MIT, but how it behaves in a service is not confirmed. The [`adlx` crate](https://crates.io/crates/adlx) is one alpha from May 2024. Don't depend on it.

**`cs-hw-sensors`.** It decodes CPU Tctl and CCD1, fan mode, duty and speed, six board temperatures, and memory, disk and network values. It reads no hardware by itself, and nothing in it was tried on the PC. Where LHM and Linux differ it says "unknown": Tctl with bits 17:16 set and bit 19 clear, and the fan chip's temperature slot at 0x4A0.

**PawnIO crate.** [`pawnio-rs`](https://crates.io/crates/pawnio-rs) 0.1.0 appeared on 2026-12-24 and doesn't know chip 0xD806. Write our own small wrapper with the [`windows`](https://crates.io/crates/windows) crate.

**Licences** (not legal advice):
- PawnIO is GPL-2.0 or later. Its [exception](https://github.com/namazso/PawnIO#license) covers independent programs that use only device control calls. Never link its library.
- Modules are LGPL-2.1 or later. Ship them unmodified, with the licence and a source link.
- LHM is MPL-2.0. Ported files keep their notices.
- Linux drivers are GPL. Check facts there, never copy code.
- ADL's SDK licence is not confirmed. Check it before copying a header.

**Games.** FACEIT's anti-cheat [blocked PawnIO](https://github.com/namazso/PawnIO.Setup/issues/1) in 2025. PawnIO's author says 2.1.0 fixed it. We found no word from FACEIT.

## 3. Crate design

`cs-fan-logic` is pure. `cs-hw-pawnio` holds the port calls. Only `cs-hw-nct67xx` may ask for its write feature. Cargo merges features across a build, so the compiler won't catch a second user. A CI script reads every `Cargo.toml` instead.

`unsafe` is allowed only in `cs-hw-pawnio`, `cs-hw-adl` and `cs-win` ([rules](crates-and-ci.md#lints)).

```rust
// cs-fan-logic: #![forbid(unsafe_code)], no clock, no I/O
pub enum CurveHeader { H1, H2, H3, H4, H5, H6 }      // the pump has no value here
pub struct Duty(f64);                                // private field, finite, 15..=100
impl Duty { pub const FULL: Duty; pub fn hold(p: f64) -> Result<Duty, BadDuty>; }
pub struct Curve([Point; 8]);                        // only built by Curve::new -> Result
pub enum Reading<T> { Fresh(T), Stale, Failed }      // a failure can never become 0
pub struct FanFrame { pub fans: [Option<Duty>; 6] }  // None: the BIOS keeps it. No pump field: the writer adds 100%
pub fn tick(s: &mut LogicState, i: &TickInput) -> (FanFrame, SafetyStatus);

// cs-hw-nct67xx
pub struct VerifiedBoard(());                        // made only by verify()
pub struct Roles { /* private */ }                   // the headers the user confirmed. Never empty, never the pump
pub fn verify(product: &str, id: ChipId, base: u16) -> Result<VerifiedBoard, NotVerified>;
pub struct Baseline { boot: BootIdentity, regs: [HeaderRegs; 7] } // the same file as C#
pub struct Chip<S> { /* private */ }                 // S = ReadOnly or Armed
impl Chip<ReadOnly> {
    pub fn read(&mut self) -> Result<ChipReadings, HwError>;
    pub fn arm(self, b: VerifiedBoard, r: Roles, base: SavedBaseline, g: GuardReady)
        -> Result<Chip<Armed>, (Chip<ReadOnly>, HwError)>;
}
impl Chip<Armed> {
    pub fn apply(&mut self, f: &FanFrame) -> Result<Verified, HwError>; // pump 0xFF first, read back
    pub fn hand_back(self) -> Result<Chip<ReadOnly>, HandBackError>;
}

// cs-guardian
enum State { Probing, ReadOnly(Reason), WaitingForGuard, Driving(Chip<Armed>), HandingBack, Backoff(Duration) }
```

**`cs-fan-logic` is written, and nothing uses it yet.** It also holds the fan test and the stall warnings. It is stricter than the text here and than C# in these places:
- It arms only with a CPU and a GPU core temperature, also when no curve follows the GPU. "Maximum" needs CPU, GPU core and board.
- A tick whose time stands still, goes back or jumps more than 5 s is at full speed.
- Heat or a failed reading ends a fan test, and so does a missing rpm. The test runs only on a header that is already set up, so the first-start test (below) still needs its own rule for unconfirmed headers.
- A temperature of 0 °C or below, or above 150 °C, is a failed reading.

**Pump below 100%:** no public type or function pairs header 7 with a speed. **Unverified board:** `apply` exists only on `Chip<Armed>`, and arming needs a `VerifiedBoard`. Types can't stop wrong code inside the hardware crates, so those stay small and reviewed. A second board would have its pump elsewhere. Then the pump comes from the board profile, and these types change first ([other-pcs.md](other-pcs.md#3-fan-control-on-another-board)).

**Which headers.** We drive a header only if the user confirmed what is on it, and the pump header at 100%. Everything else stays with the BIOS, and `apply` refuses a speed for it. A header becomes confirmed when the user turns it on after the fan test showed which fan it is, or when C# already had settings for it. If the user isn't sure whether it is a pump, we leave it alone. Groups such as "Case fans" are the user's own names, not fixed ones.

**Which temperatures.** The guardian arms only when the CPU temperature and every temperature a curve follows have been read. The list of sensors is fixed at that moment. If one disappears later, that is a failed reading, not a shorter list. A reading's age counts from the start of its read.

**Lowest speed.** A fan's curve never goes below 20%, or below the speed where the fan test saw it stop plus 5 points, whichever is higher. An unfinished fan test changes nothing.

**Baseline.** One file, shared with C#: `%ProgramData%\Control Spawn\fans\fan-baseline.json`. The Rust guardian and FanGuard read and write the same path and format as PR 60, now and after 2.0. During the handover, the Rust version reads the file C# wrote in that boot, and the other way round after a rollback. So whichever version starts first in a boot saves it, and the other reuses it.

```json
{"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00","Modes":[0,4,0,0,0,4,0],"Duties":[0,120,0,0,0,110,255]}
```

(Example values.) Rules. PR 60 already does 1 to 4 and most of 5, and PR 61 does 6 and 7:
1. Same boot means the same Windows `BootId` (registry, `PrefetchParameters`). If one is missing, boot times within 2 minutes mean the same boot. Any other time then means "we can't tell", because a changed clock moves it: a mark counts as present, and a baseline isn't used. If Windows gives no `BootId` right now, drive no fan and save nothing.
2. Before the first write after a boot, read mode and duty for all 7 headers under the bus lock. Refuse all-0xFF or all-zero data.
3. Folder writable by SYSTEM and administrators only. Ignore a file with another owner, from another boot, or with bad values.
4. In the same boot, reuse the saved baseline. Never capture again.
5. Every handoff is read back and logged. A match means the mode bytes. If the expected mode is manual (0), the duty must match too, and that includes the 100% fallback in rule 7. In the other modes duty is only logged, because the chip changes it by itself.
6. **The mark: "we wrote this boot".** It is PR 61's file, `%ProgramData%\Control Spawn\fans\fans-written.json`, and Rust uses the same one: `{"BootId":412,"BootStartedAt":"2026-12-30T08:09:00+00:00"}`. Order: baseline, mark, first fan write. It counts only for the boot it names (rule 1), so nobody clears it: it ends with a restart. A mark that can't be read counts as present. Its owner isn't checked, because a planted mark can only make the fans louder.
7. Mark present but baseline lost: 100% on every header we hand back, ask for a restart, don't call it BIOS control. Never capture again. C# then saves a baseline of "manual, 100%" (all `Modes` 0, all `Duties` 255) for the rest of the boot. Rust does the same, and reads such a file as "lost", so the app shows the banner. No mark and no baseline: nothing of ours is on the chip, so capture before the first write.
8. The service saves the baseline before it starts FanGuard. FanGuard says `ready` only when it holds the baseline, the owner mutex and (in Rust) an open driver handle. If the baseline is lost (rule 7), it still starts, and its handback is 100% on every fan. A baseline that is there but can't be read is tried again for 2 s before it counts as lost, so that one busy moment doesn't mean 100% until a restart. The guardian does the same when it looks at it. A file that isn't there is another thing, and isn't waited for.
9. At start with the mark present, restore the baseline first, then arm. After a clean stop that only repeats what is there. An upgrade or Go back never deletes the `fans` folder. Both files share it, so deleting the folder loses both. Only SYSTEM and administrators can do that, and the cure is a restart.

A crash of 1.0.7 or older earlier in the same boot leaves its speed on the chip, and no version can tell. So restart the PC after installing the first version with a baseline.

**Tick.** One plain thread, once a second. Read chip and CPU, take the latest GPU reading if under 2 s old, run `tick`, write every header, read back, beat. A wrong readback sends no beat and hands back.

**The fan thread never touches Tokio.** The guardian pipe runs on its own small Tokio thread. Requests cross a bounded queue that the fan thread polls once per tick. Readings go out through a slot the pipe thread copies. The fan thread never waits for either.

**Hangs.** FanGuard counts 3 s on a clock that [stops during sleep](https://learn.microsoft.com/en-us/windows/win32/api/realtimeapiset/nf-realtimeapiset-queryunbiasedinterrupttime), so waking isn't a hang. The 3 s run from when the guardian sent its last `armed` or beat, not from when the line arrived, so a late pipe adds nothing. It kills the guardian, waits up to 1 s, then restores. It must not be in a job object that dies with the guardian.

**The bound.** Without a fault of the fan bus, no fan of a guardian that hangs stays wrong for longer than 5 s after its last good beat, however late the pipe is: 3 s of silence, 1 s for the kill, and the steps.

| Seconds, worst case | Kill or panic | Freeze, or another crash |
|---|---|---|
| No beat | 0 | 3.0 |
| FanGuard notices | 0.1 | 0.1 |
| The guardian's process ends | 0 | up to 1.0 |
| Wait for the bus lock | up to 0.5 | up to 0.5 |
| Write 7 headers, read back | up to 0.4 | up to 0.4 |
| **BIOS has the fans** | **1.0** | **5.0** |

These are budgets, not measurements. L4 measures them. A bus lock stuck for longer breaks the promise, and the next part says what happens then.

**Fan owner.** A named mutex, `Global\ControlSpawn.FanOwner`, for SYSTEM and administrators only.
- FanGuard takes it before `ready` and keeps it until it exits, restore included. The guardian arms only after its own FanGuard is ready. So a restarted service can't drive while an old FanGuard is still restoring.
- Today's C# service doesn't take this mutex yet. So FanGuard also writes nothing before `ready` while that service runs. The service key alone can't tell, as the Rust guardian keeps `ControlSpawn`: FanGuard has to see whether the C# program (`ControlSpawn.Service.exe`) runs, and count "can't tell" as running.
- An abandoned mutex counts as taken. Then rule 9 runs.
- If someone else made the mutex first, or an old FanGuard never lets go, we don't arm. The app says why.
- FanGuard waits 0.5 s for the bus lock. After that it keeps the owner mutex, tries again every 100 ms, logs it and warns in Windows' event log. It never writes without the lock. The pump is already at 100%, and the other fans keep their last speed until the lock is free.

**A frozen FanGuard.** A FanGuard that is alive but stuck protects nobody, and today nobody would notice. So it answers `armed`, and every beat with the beat's number. No answer for 3 s: the guardian ends it and starts a new one, after handing back if it was driving. Writing a line never blocks the fan thread. FanGuard logs from a separate thread with a short queue, and drops lines when it is full, so a stuck disk can't delay a handback.

**What nothing covers.** If the guardian and FanGuard both *freeze* at the same moment, the fans keep their last speed and the pump stays at 100%. If both *die*, Windows starts the service again after 5 s and rule 9 restores the BIOS values.

**Waits.** After an error the guardian waits 1, 2, 4 and so on up to 30 s, but 5 s at most while speeds of an earlier run may still be on the chip.

**FanGuard's lines.** One per message, over its stdin and stdout.

| From | Line | Means |
|---|---|---|
| Guardian | `armed T` | Fans are about to be written. The 3 s rule counts from `T` |
| Guardian | `beat N T` | A tick was written and read back. Each `N` is higher than the last |
| Guardian | `released` | The fans were handed back and read back, or never written. The counting stops |
| Guardian | `stop` | Done. Check the chip and exit |
| FanGuard | `waiting` | Alive, and not ready yet. About once a second until `ready` |
| FanGuard | `ready` | It holds the mutex and the baseline, and the chip is handed back |
| FanGuard | `armed` | It counts now. Only after this may a fan be written |
| FanGuard | `beat N` | The beat was heard |

- **`T`** is `QueryUnbiasedInterruptTime` in milliseconds, the same clock for both processes, and it stops during sleep. It is read when the tick is finished, not when the pipe is written. FanGuard sets its quiet time to `now - T`. A `T` more than 1 s ahead, or lower than the one before, is nonsense, and FanGuard takes over. A smaller step ahead counts as now.
- **No fan is written before FanGuard answered `armed`,** also not to restore what an earlier run left. No answer in 3 s: the guardian ends that FanGuard and backs off. An `armed` that is 3 s old when it arrives isn't answered, and an answer that the guardian sees 3 s after it sent `armed` doesn't count: FanGuard is taking over by then. A handback that has begun goes on even if FanGuard dies.
- `released` also saves a guardian that waits to try again. In C# today it is killed after 3 s of waiting, which is safe but needless.
- On `stop` or closed stdin, armed or not, FanGuard compares the chip with the baseline and restores if they differ.
- Anything else from the guardian, or a line out of turn, is nonsense.

**Sleep.** The guardian hands back before sleep and sends `released`, and arms again after waking. `T` and FanGuard's 3 s stand still during sleep. A PC that slept more than 5 s while armed must hand back within 3 s of waking, or FanGuard takes over, beats or not: the guardian's own clock jumped, so it hands back by itself.

**A FanGuard that isn't ready.** It may take long: a chip that takes no writes, or an older FanGuard that still holds the mutex. As long as it says `waiting`, the guardian leaves it alone, with no other limit. After 5 s without a word it hangs: the guardian ends it and starts the next one.

Its first word may take longer, because a slow PC would otherwise never get one: 5 s, then 10, 20 and 30 s, one step more with each FanGuard that was ended without having said anything. A first word within 5 s puts the limit back to 5 s. The real FanGuard says its first `waiting` before it opens the driver or a file.

**What the user is told.** The guardian's report has two fields for it. The window that shows them isn't written.
- `earlier_speeds` for longer than 10 s: "The fans may be stuck at an old speed. Restart the PC."
- `guard_keeps_failing`, when three FanGuards in a row ended, were ended or wouldn't start before one was ready: "The fan watchdog won't start, so Control Spawn isn't driving your fans. Restart your PC. If this stays, install Control Spawn again."

**Errors and panics.** These are two different paths:
- **An error** (`Result`): the guardian calls `hand_back`, reads the chip back, and tries again after 1 to 30 s. This is the normal path.
- **A panic**: release builds use `panic = "abort"`, so nothing is caught and no `Drop` runs. Our panic hook writes one log line and ends the process at once with `TerminateProcess` (in `cs-win`). Without that, Windows Error Reporting could hold the dead process, and its pipe, open. FanGuard sees closed stdin and hands the fans back. Windows restarts the service, and it reuses the baseline.
- **Another crash**, such as a bad memory access: Error Reporting may hold the process for a while. Then the 3 s rule ends it, so count on 5 s, not 1 s.
- **FanGuard panics**: its process ends. The guardian sees that, hands back and starts a new one.
- A panic in the pipe thread also ends the guardian. So that code is small, returns errors, and is fuzzed.

**Sleep and shutdown.** The `windows-service` crate gives the power and pre-shutdown events. Hand back on both. On wake, check chip and board, then arm again.

**GPU child.** `controlspawn-gpusensors` is a separate child process that reads AMD's ADL library through `cs-hw-adl`. That library never loads in the guardian.

**Bus locks:**
- Use the shared names: `Global\Access_ISABUS.HTP.Method`, `Global\Access_PCI`, `Global\Access_SMBUS.HTP.Method`. The lock guard is `!Send`, because a Windows lock belongs to one thread.
- An abandoned lock counts as ours, as in LHM. FanGuard needs this after killing the guardian.
- Wait up to 100 ms. A miss means no beat that tick, so the 3 s rule covers a stuck bus.
- FanGuard never writes without the lock (see "Fan owner").
- `BusTurns` works inside one process today. Lights move to `cs-core` in stage 4, so each bus needs a small shared-memory page. The C# guardian needs it first, in stage 4, and the Rust one uses the same page. The guardian waits at most 120 ms, whatever the core writes there.

**Settings.** The guardian keeps its own fan settings in `guardian\fans.json`, so curves run when the core is dead. The core can ask for a mode, curve or measure. It can't change limits or send raw writes.

**One read-only job beside fans:** `programs`, plus `client.identify` if spike C1 fails ([why](core-and-plugins.md#the-pipe-between-them)). They run on the pipe side, never on the fan thread.

**First-start fan test, from stage 6.** Only on a verified board. On any other PC the guardian never arms, and a read-only C# child supplies the readings Rust can't do yet ([why](other-pcs.md#2-the-hole-in-the-first-plan-readings)). On a fresh install, the BIOS keeps the fans until the test passes. It can't come earlier: C# measures a fan through the same loop that drives them all (`S/FanInsight.cs:14-67`). Until stage 6, setup only shows readings. The test uses today's measure steps, one fan at a time, with FanGuard ready, and hands back at the end. The pump is only read. An upgrade from an install that already drives fans doesn't stop driving them.

## 4. Test plan

Everything up to the live tests runs on GitHub's Windows and Linux runners. The live tests are the only part that needs the owner's PC.

**Unit.** Port every fan, board, guard, stall, GPU and shutdown test.

**Property** ([`proptest`](https://crates.io/crates/proptest)):
- Any input gives six speeds from 15 to 100%.
- Any limit reached gives 100% on the same tick.
- On a rising curve, hotter never gives a lower target.
- A failed reading never lowers a fan.
- A header nobody confirmed never gets a speed.
- No curve goes below the fan's lowest speed.

**Golden.** A small C# program from 1.0.8 runs today's fan classes and `StallWatch` over 100,000 scripted ticks and one recorded day. Rust must match speeds within 1e-9, and reasons and chip bytes exactly. Section 0 and the LHM faults are wanted differences.

**Simulated chip.** Banks, a lock, 0xFF mode, reset on sleep, dropped writes, slow calls. Header 7 may only ever get 0xFF or its baseline.

**Fault injection.** Kill, panic or freeze at every step from "open" to "beat", against a release build with the simulated chip. The chip must end at the baseline or 100%.

**The watchdog itself.** With the same build: FanGuard frozen but alive, FanGuard's log disk blocked, FanGuard killed halfway through a restore, guardian and FanGuard killed together, and a chip that keeps the right mode but the wrong duty. Each must end at the baseline or 100%, or in a new FanGuard that is armed.

**Sleep.** The clock jumps by eight hours between two beats. Nothing is killed, and no old reading is used.

**Stuck lock.** A helper holds the bus lock for 10 s while the guardian is killed. FanGuard must write nothing without the lock, keep the owner mutex, and restore within 1 s after the lock is free. A new guardian must not arm before that.

**Baseline and mark.** C# and Rust run in the same CI job, with the simulated chip:
- Each reads the file and mark the other wrote.
- C# drives, the file is corrupted, C# crashes, Rust starts. FanGuard restores from the copy it loaded before `ready`.
- The same, but FanGuard is killed too. Rust must find the mark, go to 100% and never save our own speed as the baseline.
- Both again with Rust first and C# second, and with the file deleted instead of corrupted.
- The owner mutex stops the second program while the first drives.
- A mark from another boot, a damaged mark, and a baseline without a mark each do what rules 1, 6 and 7 say.

**Compile-fail tests** ([`trybuild`](https://crates.io/crates/trybuild)) for the two impossible cases.

### Live tests on the owner's PC
Owner present. Inject hot readings, never heat real parts. Stop if CPU ≥ 85 °C or pump < 2,500 rpm.

| # | Test | Pass |
|---|---|---|
| L0 | The 1.0.8 build: let it take the fans, check on the chip that it did, kill the service, read the chip before it restarts. Three rounds: after a restart, after a Fast Startup, after sleep. Log the boot ID each time. Then one plain sleep and wake with the service running | Before the kill, the chip shows our values. After it, the mode equals the BIOS one, and the duty too where the BIOS mode is manual. The sleep causes no "heartbeat expired" line. If not, fix C# first |
| L1 | 24 h read only, beside C# | 10 s medians: rpm within 2%, temperatures within 1 °C, in 99% of windows. No failed CPU read. No tick over 1 s |
| L2 | Baseline: 3 cold boots, 3 Fast Startups, 3 sleeps | Same mode bytes each time, or the difference is explained |
| L3 | Case fans alone, then radiator: 100, 50, 20%, BIOS | Settled in 10 s. At 100%: 1,636 and 2,987 rpm, within 10%. Case at 20%: 480 within 15%. Registers end at the baseline. Pump stays 0xFF and ≥ 2,500 rpm |
| L4 | 10 times each: kill guardian, panic in guardian, freeze guardian, kill FanGuard, freeze FanGuard, kill core, kill GPU child. Once: kill guardian while a helper holds the bus lock for 10 s | Baseline read back within 1 s of a kill or panic and 5 s of a freeze. Stuck lock: within 1 s after it is free. FanGuard gone: BIOS within 2 s. FanGuard frozen: within 5 s. Core gone: curves continue. GPU child gone: 100% within 3 s |
| L5 | Injected: CPU 90, GPU core 90, hotspot 104, hotspot 105, CPU missing once, CPU missing three times | 100% within 2 s for all except hotspot 104. Three misses also declare the failsafe |
| L6 | 5 times each: sleep, wake, restart, upgrade, uninstall | Baseline whenever we aren't driving. No false guard trip on wake |
| L7 | 1 h with OpenRGB effects and a second monitoring tool | No silent miss, no guard trip, no GPU or RAM flicker |
| L8 | 7 days of normal use, with games | No guard trips, no pump reading under 2,500 rpm, no baseline mismatch |

**Who gets which build.** L1 and L2 run in stage 5a and L3 to L8 before stage 6 is released, all on a test build that only the owner installs. Nobody else gets a Rust fan writer before L8 passes. The switch that causes a panic exists only in that build. Any failure returns to read only.

**L0.** On 1.0.7 we expect it to fail. [`scripts/live-crash-handback.ps1`](../../scripts/live-crash-handback.ps1) does the crash twice and prints PASS or FAIL. It sends no commands, because the service takes them only from the verified app, so a script that "sets Silent" would test nothing. Each run starts the fans at 100% instead. It fails if the log has no line saying that the service was about to take the fans. That line comes just before the first write and doesn't prove it. So for L0, also check that the fans really speed up in each run. A logged read-back of the first write would settle it, and isn't in 1.0.8. `scripts/live-fan-test.ps1` still sends commands that are refused. Don't use it as proof until it is fixed.

**L1 runs two programs on one chip.** The C# service keeps driving, and it doesn't read back normal writes. So the reader takes the bus lock for one short read at a time, never longer than 5 ms, and logs any duty that isn't what C# set. The Rust reader runs as SYSTEM from a test script in `--observe` mode, with no write code path armed.

**Release checklist for fans.** Fans have their own gate. Lamps, desk gear and plugins from others never hold it up, and never push it through:
1. The simulated chip, fault, watchdog and sleep tests pass on the exact build.
2. The live tests for that stage passed on that build, and their logs are in the repo.
3. The way back was tried on the owner's PC, not only written down.
4. Every gap that is left is in the release notes, in plain words.
5. The owner says yes.

**Never go back to 1.0.7 or older.** Their handback after a crash does nothing. From 1.0.8 on, 1.0.8 is the oldest version to go back to. If 1.0.8 itself is bad: uninstall it and restart the PC. The BIOS then has the fans, and there is no fan control until a fixed version.

**Rollback.** There is one service key, `ControlSpawn`, so only one version can drive. Both program folders stay on disk until one release after stage 6, each with its own FanGuard beside it. One script stops the service, checks that the chip matches the baseline, points the key at the other version and asks for a PC restart. The shared file and mark already protect the BIOS values, and the restart is a second safety. Test the rollback before L3.

## 5. Risks, highest first

| # | Risk | Mitigation |
|---|---|---|
| 1 | The handoff does nothing after a crash (section 0), true of 1.0.7 by its source | PR 60, PR 61, 1.0.8, then L0. Never go back to an older version |
| 2 | Until stage 6, C# can lose a normal fan write without noticing | Jumps to 100% and the pump are read back from 1.0.8. The rest is known and accepted. L1 counts it. If it happens, C# reads back every write after all |
| 3 | Guardian and FanGuard both die: fans keep their last speed | Windows restarts the service after 5 s, and it restores the baseline first (stage 0 list, and in Rust). If both freeze, nothing does. The pump stays at 100% |
| 4 | A pump on a header we drive, on somebody else's PC | Only confirmed headers. Not sure means leave it alone |
| 5 | Wrong register for this chip | Read only first, compare two sources, one fan at a time |
| 6 | Zeros or 0xFF taken as real data | `Reading` type, range checks, chip ID checked again after wake |
| 7 | Another tool holds the bus or changes a fan | Named locks, readback each tick, 3 s rule, owner mutex, stuck-lock test |
| 8 | AMD library crashes or lacks a sensor under SYSTEM | Child process, 24 h test, 100% when missing |
| 9 | Memory reads disturb RAM lights across processes | 10 s limit, shared bus page, L7. If it still flickers, drop them |
| 10 | PawnIO changes, or an anti-cheat blocks it | Pin versions. If it won't load, the BIOS keeps the fans |

Questions for the owner are in the [README](README.md#open-questions-for-the-owner).
