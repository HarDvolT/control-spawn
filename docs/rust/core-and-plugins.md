# Core, plugin host and plugin SDK in Rust

Part of the [Rust plan](README.md). It builds on [DESIGN-plugins.md](../DESIGN-plugins.md). Where the two differ, this file is newer, except for that document's fan rules (section 2), which stay word for word.

Labels: **Known** = read in the code or in Microsoft's docs. **Guess** = likely, not checked. **Spike** = only a test on Windows can say. An earlier version of the Rust below was type-checked, but never run on Windows. The lamp was checked against a stub SDK.

What changes from DESIGN-plugins.md: the host is Rust and lives in the low-rights core from the first stage, not in today's SYSTEM service. A plugin's pipe lets in the core's account instead of SYSTEM. Plugin settings move to `core\plugins\<id>`. The guardian and FanGuard move to Rust too, which section 10.3 there left open.

## 1. Guardian and core

| | Guardian | Core |
|---|---|---|
| Service key | `ControlSpawn` (unchanged) | `ControlSpawnCore` (new) |
| Account | LocalSystem | Virtual account `NT SERVICE\ControlSpawnCore` |
| Privileges | As today | Only `SeChangeNotifyPrivilege` |
| Owns | Fans, sensors, fan settings, and one read-only job, `programs`. `client.identify` too, but only if spike C1 fails | Everything else that needs no desktop, and from stage 4 the app pipe `controlspawn` |
| Crate for the service part | `windows-service` 0.8.1 | The same |

**Why a virtual account and not LocalService.** It has [no password](https://learn.microsoft.com/en-us/windows-server/identity/ad-ds/manage/understand-service-accounts), and file and pipe permissions can name only core. LocalService is shared, and a [public trick](https://github.com/itm4n/FullPowers/) wins back its removed privileges.

**Why strip privileges.** Services normally hold `SeImpersonatePrivilege`, the usual [path from a service to SYSTEM](https://i.blackhat.com/asia-21/Thursday-Handouts/as21-Cocomazzi-The-Rise-of-Potatoes-Privilege-Escalations-in-Windows-Services.pdf). Setup lists the allowed privileges, and Windows [removes the rest](https://learn.microsoft.com/vi-vn/archive/blogs/voy/least-privilege-for-services).

### The pipe between them

`\\.\pipe\controlspawn-guardian`. The guardian creates it, with one instance. Only SYSTEM and core's service SID may open it. The guardian also checks that the client's process ID is the running `ControlSpawnCore` service. Core checks the server the same way. JSON-RPC lines, 64 KB at most, 10 requests a second. Core keeps only the newest value while the user drags a curve, so it stays under that.

All our pipes use Tokio's named pipes. `cs-win` creates the server end with our own security descriptor, because Tokio's call for that is `unsafe`. In the guardian, the pipe runs on its own small Tokio thread, and the fan thread never touches it ([fans.md](fans.md#3-crate-design)).

| Core to guardian | Parameters | Guardian's rule |
|---|---|---|
| `hello` | `protocol`, `version` | Wrong protocol: read-only |
| `fans.get` | none | Settings, limits, headers |
| `fans.setMode` | `group`, `mode`, `cause` | `cause` is `user`, `scene` or `rule`. A rule must be `lock`, `game` or `night`. `plugin` is always refused |
| `fans.setCurve` | `group`, `points`, `source` | `cs-fan-logic` checks and clamps it |
| `fans.setTuning`, `fans.setProfile` | As today's commands | Same |
| `fans.measure` | `header` | User only, never the pump |
| `client.identify` | `pid` | Only if C1 fails. Returns `isApp`: installed path and hash match |

| Guardian to core | When |
|---|---|
| `readings` | Once a second. Missing values are null, never 0 |
| `fans.changed`, `fans.failsafe` | On change |
| `programs` | Paths of running programs, on change, at most every 10 s |

```json
{"jsonrpc":"2.0","id":9,"method":"fans.setMode","params":{"group":"Radiator","mode":"Silent","cause":{"by":"scene","name":"Night"}}}
{"jsonrpc":"2.0","id":9,"result":{"group":"Radiator","mode":"Silent"}}
{"jsonrpc":"2.0","id":10,"error":{"code":-32010,"message":"This board isn't verified, so the BIOS keeps the fans."}}
```

The guardian decides, saves the result, and runs curves without core. It can't prove that a `cause` is true. So a hijacked core could pick any allowed fan mode, but couldn't pass the limits, the failsafe or the pump rule.

**Is this really our app?** Core checks that itself, so it works when the guardian is down. It takes the client's process ID from the pipe, keeps that process open, and compares its path and file hash with the installed list, as the C# service does today (`src/ControlSpawn.Service/PipeClientVerifier.cs:25`). Low-rights core may not be allowed to look at the user's processes. So at start, the app gives core's service SID the right to read its path, and nothing more (spike C1, built: [how, and what stays open](#who-is-on-the-services-pipe)).

Only if C1 fails, core asks the guardian with `client.identify`. It keeps the answer for as long as that connection is open. While the guardian is down, a new connection can then only read.

`programs` is the guardian's one other job beside fans and sensors. It only reads. SYSTEM can see all programs, and core probably can't. If C1 shows core can, it moves to core.

The app has no link to the guardian. When core is down, the app can ask Windows if the `ControlSpawn` service runs, but it can't show fan speeds.

### When one dies

| Dead | Fans | Everything else |
|---|---|---|
| Core | Keep their curves | Plugins die with it. The app shows "Reconnecting". Lights keep their last look. A pending fryer start is void. Windows restarts core after 5, 15 and 60 s, as today |
| Guardian | FanGuard gives them to the BIOS: within 1 s after a kill or panic, within 5 s after a freeze | Core keeps lamps and scenes working. Temperatures show as missing |

Neither is a Windows dependency of the other. Core starts alone and keeps trying the pipe.

### Upgrades

This comes with the stage 1 installer, which adds the `ControlSpawnCore` service.

1. Stop core. Stop the guardian cleanly, so the BIOS has the fans.
2. Keep the old program folder as `previous`. Put the new one in place.
3. Change the path of the existing `ControlSpawn` key with `ChangeServiceConfigW`. Never delete it.
4. Start the guardian, check it answers, then start core. No answer in 60 s: point the key back at `previous`. Setup's "Go back" does the same by hand.

**Folder permissions.** Today every install resets the permissions of everything under `ProgramData\Control Spawn` (`installer/Configure-ControlSpawn.ps1:258`). That would shut core out of its own folder. It also lets normal users read the `secrets` folder until the service locks it again. Stage 1 replaces the reset with a fixed list, one entry per folder: the parent, `secrets`, `fans`, `guardian`, `core` and `core\secrets`. C2 checks the list after an upgrade and after Go back.

**Go back has four traps.** C2 runs again with each stage's installer, and C2 or C3 tests each one:
1. The installer refuses a service path it doesn't know (`Assert-OwnedService`, `installer/Configure-ControlSpawn.ps1:84-96`). From stage 1 it must accept `previous` and the new program names.
2. `ControlSpawnCore` must point at the old program too. If the old version has no core, the service is removed.
3. From stage 4, OpenRGB is a service, if the user chose it. Go back stops and disables it first, or it holds the port when C# starts its own copy.
4. A secret typed after stage 2 must also reach the old store. So until stage 4, the C# service saves it in its own store and then sends it to core. Later ones must be typed again after Go back, and setup says so.

An installer from before stage 1 knows none of this. To return to one, uninstall first.

### OpenRGB

We ship OpenRGB 1.1 today (`build/dependencies.json`), and our client speaks up to protocol 3 (`src/ControlSpawn.Lighting/OpenRgbClient.cs:32`). Today SYSTEM starts it, because RAM lighting needs admin. Low-rights core can't.

Decision for stage 4: use the background service that [OpenRGB 1.0 and later](https://codeberg.org/OpenRGB/OpenRGB/releases) can install itself. Its notes say it listens on localhost only since 1.0rc3 hotfix 1. Not tested by us (spike C4). If C4 fails, setup adds a scheduled task that starts the bundled copy as SYSTEM. The guardian never starts it. It is optional: it comes and goes with the OpenRGB plugin, which is the only thing that talks to it ([lighting.md](lighting.md#4-the-openrgb-plugin)). Until stage 4, the C# service starts OpenRGB as today.

**The core's last words.** The core notes in `last-words.txt`, in its data folder, which program listens on OpenRGB's port (proven, hidden, or why not), when the OpenRGB plugin started, how many devices that told of, and each refusal. No names of devices, no addresses, no keys, and a user's name in a path is left out. It stays under 1 MB and never leaves the PC by itself. The light test copies it into its report.

### What lives in the app

Screen and sound capture, notifications and the tray need the user's desktop, so they live in the app and never in a service. The app sends colours and sound levels to core, never pixels or audio. That stream has its own limit of 30 messages a second, outside the command limit. Music and Screen effects stop when the app isn't running. Capture moves in stage 4, together with lighting.

## 2. Inside core

```rust
// cs-model: no I/O
pub struct DeviceId(String); // "com.controlspawn.yeelight:0x1a2b3c"; the host adds the prefix
pub struct Device { pub id: DeviceId, pub owner: PluginId, pub name: String, pub health: Health, pub caps: Vec<Capability> }
pub enum Capability { Light(LightState), Appliance(ApplianceState), Network(NetworkState), Sensor(Vec<Reading>), Switch(bool), /* desk gear: peripherals.md */ }
pub struct Health { pub state: HealthState, pub reason: Option<String>, pub last_seen: Option<Instant>, pub response: Option<Duration> }
pub enum HealthState { Online, Slow, Offline, NeedsSetup, Unsupported }

pub struct Request { pub target: DeviceId, pub want: Want, pub source: Source, pub until: Until }
pub enum Want { Light(LightWant), Switch(bool) } // no fan and no heating: they can't be asked for this way
pub struct LightWant { pub on: Option<bool>, pub brightness: Option<u8>, pub tone: Option<Tone> }
pub enum Tone { Color(Rgb), Kelvin(u16), FollowPc(Follows) }
pub enum Follows { Pc, Part(LightPart) } // the average of all the PC's lights, or of one part
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier { Default, Scene, Automation, Alert, Hand } // the highest wins; safety isn't here, the guardian owns it
pub enum Source { Default, Scene(String), Rule(RuleId), Agent(String), Alert(String), App, Outside }
pub enum Until { GiveBack, SourceEnds, At(Instant) } // GiveBack: also ends when a scene is picked or a rule sets one
impl Source { pub fn tier(&self) -> Tier { match self {
    Source::Default => Tier::Default, Source::Scene(_) => Tier::Scene, Source::Rule(_) | Source::Agent(_) => Tier::Automation,
    Source::Alert(_) => Tier::Alert, Source::App | Source::Outside => Tier::Hand } } }

// cs-core
pub fn decide(rules: &RuleSettings, facts: &Facts) -> Option<Decision>; // pure. Facts: time, locked, programs, plugin events
pub struct HeatPermit { device: DeviceId, action: ActionId } // private fields, not Clone: only a valid confirmation makes one
pub trait Appliances {
    fn prepare(&mut self, device: &DeviceId, action: &ActionId) -> Result<String, StartError>; // one-use code, 30 s
    fn confirm(&mut self, device: &DeviceId, code: &str) -> Result<HeatPermit, StartError>;
}
pub trait Module: Send {
    const NAME: &'static str;
    fn run(&mut self, stop: CancellationToken) -> impl Future<Output = Result<(), ModuleError>> + Send;
}
```

**Who's in control.** Core picks a winner for each field: on, brightness and tone. So a scene can set the colour while your hand sets the brightness.
- Equal tier: the newest wins.
- When a request ends, the one below shows again.
- A change by hand lasts until the user presses **Give back**, picks a scene, or a rule changes the scene.
- A rule that will "go back when it ends" sets aside what was there, changes by hand included, and brings it back at the end. A change made while the rule runs stays after it ends. Both match today (`src/ControlSpawn.Service/CommandProcessor.Automations.cs:45`, `:81`).
- **Give back** drops the user's request, and the one below shows. It works for the fan mode too: core sends the guardian the mode of the scene below.
- A change in Mi Home counts as by hand (`Outside`).
- **What a lamp says when it comes back counts.** It comes back after it was offline, needed setting up or was unsupported (only online and slow count as there), also because its plugin started again or the PC slept. Core only has its own time, so a sleep counts as away.
  - Nothing that was waiting is sent before the lamp has said what it shows. Until then the window shows what it last said. A click or a scene made after it is back is sent at once.
  - A field that is as it was is left alone, and whoever had it keeps it.
  - A field that is different was changed by somebody, so it counts as by hand. That includes a lamp that lost its power and forgot its colour: picking the scene again sets it.
  - The one exception: a wish by a person, a scene or a rule that the lamp never confirmed, and that is at most 60 s old when the lamp speaks, is sent. An older one is dropped.
  - A lamp that was away when its rule ended, or while core was stopped, gets back what it had before the rule once it has spoken, and only in the fields that still show what the rule had set. Another value came from somebody else, so it stays.
  - The plugin host passes on the first state after an absence even if it is the same as before. A plugin that doesn't say it again leaves the core waiting: what was waiting stays unsent.
  - Every plugin with a light forgets a change it still held when a lamp counts as gone, so that only the core decides. The plugin kit can't do this or the line above for a plugin: it sees neither what waits inside it nor how old its picture of a lamp is.
- **Over a restart of core.** Who is in control, what each lamp showed and was told, and which fields it never confirmed are kept in `core\control.json`. A lamp that the file knows counts as one that was away, so the rule above judges it. When a wish was made isn't kept: after a restart it is older than 60 s, so it is never sent again.
  - The file is written at most every 2 s, on a thread of its own, and once more when core ends. A power cut may lose the last 2 s, never the file.
- **A lamp can match the PC**: the average of all its lights, or of one part. It is a tone like a colour, so an own colour, a scene or Give back ends it, and Undo works.
  - Only the colour follows. The lamp's brightness stays its own, so a dim PC gives a bright colour. While the PC is dark, or something else sets its lights, the lamp keeps the colour it has.
  - Core sends a new colour at most once a second, and none that nobody could tell from the last. That is 60 a minute, what a Yeelight bulb takes, and the lamp's plugin still holds back what is too much for it. A plugin can't name a pace of its own yet.
  - A lamp that is off gets no colour, and the newest one as soon as it is on.
  - A lamp that doesn't take the colour, such as one that only knows white, is tried again after 10 s at the earliest.
  - A colour from Mi Home ends it only while the PC's lights stand still. While they move, the next step paints over it, because nobody can tell such a colour from one of ours that arrives late. Turning the lamp off or dimming it there counts as always.
  - `control.json` keeps that a lamp matches the PC, and not its colour. After a restart it goes on, whatever colour the lamp has.
  - A scene can't ask for it yet. In today's app Gaming, Work and Movie do. Here their lamps have a colour or a white of their own.
- As in the platform plan, your hand outranks alerts. So an alert won't flash a lamp you set by hand.

**Scenes** store requests, plus one fan mode that core sends to the guardian. Until Rust drives the fans, a scene has no fan mode. All six of today's scenes stay and show everywhere: page, tray, search and widgets.

**Rules** read as a sentence: *When* a game starts, *only if* it is night, *then* switch to Gaming, *and after that* go back when it ends.

| Part | Choices |
|---|---|
| When | A game starts, the PC locks or unlocks, a time, a temperature passes a limit, a device finishes |
| Only if | Night, weekday, a lamp is on |
| Then | Switch to a scene, change one device, show a notification, flash lights |
| After that | Go back when it ends, go back after some minutes, or stay |

- When two scene rules apply, today's order holds: locked, game, night. Rules with other triggers come after those.
- **Only lock, game and night rules may change the fan mode.** That is fan rule 9. A daily time in a rule the user builds doesn't count as the night rule, so it never changes the fan mode. For a temperature or a device trigger, core drops the scene's fan mode and says so in the rule editor.
- No rule can start the fryer.

**Runtime: Tokio, two worker threads.** Core mostly waits on pipes, sockets and timers. Tokio has [Windows named pipes](https://docs.rs/tokio/1.52.3/src/tokio/net/windows/named_pipe.rs.html) built in.

**Supervision.** Each module is one task with a stop signal. An error restarts only that module after 1, 2, 4, 8, 16, then 30 s. A good minute resets it. A panic is different: release builds abort, so it ends core, and Windows restarts it. Modules therefore return errors and don't `unwrap`. Queues are bounded. The oldest reading is dropped, never a command.

**Replies.** Core answers a command when the request is stored, not when the lamp has answered. A device that fails shows up in its health.

**Errors.** Libraries use `thiserror` enums. One function turns an error into a sentence for the user.

**Logs.** `tracing`, JSON lines, one file per process and day. 7 days and 10 MB a file, as today. `tracing-appender` has no size cap, so the file writer is our own. Log the error's kind, never its payload, because it can hold tokens.

**Live readings.** Core keeps the last hour in a ring buffer with fixed fields. A client gets the hour once, then only what is new. Today the service copies all 3,600 samples every second for each client, and the app copies them again (`src/ControlSpawn.Service/ServiceRuntime.cs:231`, `src/ControlSpawn.App/Services/PipeControlSpawnClient.cs:126`).

**History.** One SQLite file (`rusqlite`): 90 days or 50 MB, whichever comes first. A damaged file is set aside. Safety never reads it.

**Backup.** Settings can be exported to one file and restored, from stage 4. It holds scenes, rules, devices, pins, fan settings and plugin settings. It never holds secrets, so tokens and passwords are typed in again on a new PC. The guardian checks restored fan settings like any other request.

### Files and migration

```text
C:\ProgramData\Control Spawn\
  settings.json, secrets\     today's files, left untouched for rollback
  guardian\fans.json          SYSTEM and admins only
  fans\fan-baseline.json      SYSTEM and admins only, shared with the C# version (fans.md)
  core\settings.json, scenes.json, rules.json, rules-state.json, control.json, devices.json, home.json, history.db
  core\secrets\               core's service SID, SYSTEM and admins
  core\plugins\<id>\          settings and data of one plugin
  core\local-plugins\<id>\    program files of plugins loaded from a folder, after stage 4
```

Setup runs `cs migrate` as admin. Each stage moves only its own parts:
1. Read `settings.json` (schema 1). Send `fans`, `headerFans` and `fanProfiles` to the guardian. Send the rest to core.
2. Validate each part alone and keep every valid part, as today's repair code does. Report what was dropped.
3. Decrypt each secret with today's `entropy.bin`. Encrypt it again with new entropy under `core\secrets`. `lamp.<id>` goes to Mi Home and `router.*` to the ZLT plugin, both in stage 2. Core can't read today's folder, which only SYSTEM and admins can open, so Setup does this.
4. Read everything back, then mark that part done. Running it twice is safe.
5. Prism installs (1.0.0 to 1.0.2) and old per-user secrets are not migrated any more. Those users install 1.0.7 first.

Secrets keep machine-wide DPAPI plus entropy. The folder permission is the real lock, as today.

## 3. Plugin host

### Can low-rights core start AppContainer children?

**Probably yes, and spike S1 decides.** `CreateProcessW` takes the AppContainer as a [start attribute](https://learn.microsoft.com/en-us/windows/desktop/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute), and no special privilege is documented. The child gets core's own token, boxed in, so SYSTEM is never underneath. No docs were found on doing this from a virtual-account service. `CreateAppContainerProfile` works [for the current user](https://learn.microsoft.com/en-us/windows/win32/api/userenv/nf-userenv-createappcontainerprofile) and also registers with the firewall, which has [failed in another two-account setup](https://learn.microsoft.com/en-us/answers/questions/6048744/createappcontainerprofile-under-cross-user-imperso).

The sandbox matters most for plugins from other people, and they come after stage 4. So a slow S1 doesn't hold up stage 1: our own plugins can start on fallback 3, and the sandbox must work before 4b.

If S1 fails, in this order:
1. Setup creates the profiles while acting as core's account.
2. Use the derived SID with no profile. It may work, but it is [not supported](https://learn.microsoft.com/en-us/answers/questions/6054536/supported-profileless-lpac-creation-using-an-unreg).
3. Restricted token plus job object, official plugins only.

The guardian never starts plugins.

**Is this really our app?** The check on path and hash proves which file is running. It doesn't prove that no other program put code into it. So every command from the app gets the same checks as any other, the fryer keeps its own confirmation, and the app can never ask for less fan safety.

### Start order

1. Check the manifest, the signature and every file hash.
2. `CreateAppContainerProfile`, or `DeriveAppContainerSidFromAppContainerName` if it exists. Names stop at 64 characters, so plugin ids do too.
3. `CreateWellKnownSid` for each declared network permission. These are the fixed SIDs the firewall looks for (`S-1-15-3-1` and `S-1-15-3-3`), so there is nothing to derive or free.
4. `CreateJobObjectW` and `SetInformationJobObject` for the limits.
5. `ConvertStringSecurityDescriptorToSecurityDescriptorW`, then `CreateNamedPipeW` with `FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS` and one instance. The list allows core's SID and the plugin's SID, because Windows [needs both](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer).
6. `CreateProcessW` with three attributes: AppContainer, job, and the log handle.
7. `ConnectNamedPipe`, then `GetNamedPipeClientProcessId` must match our child.
8. Send `initialize`. No valid answer in 10 s: end the job and count a failure.

The process, job, pipe and AppContainer calls live in `cs-win`, and so does the start order, because every step is a Windows call. The protocol, its limits and the restarts live in `cs-plugin-host`, which core and `cs plugin test` share. Step 1's file check is written, in `cs-plugin-trust` ([Trust](#trust)), but the start order doesn't call it yet.

What the code in `cs-win` adds to this plan:
- **The plugin's folder.** A plugin must be able to read its own program. Folders under Program Files let every AppContainer read. Anywhere else, `cs-win` adds one entry for that plugin to that one folder: read and execute, never write. Core needs the right to change the folder's permissions there, so it must own `core\local-plugins`.
- **The pipe is marked low.** A boxed program has a low integrity level. The mark makes sure that level can't stop it from writing to its own pipe. Who gets in is still only the list.
- **The environment** has the two `CONTROLSPAWN_` variables, `SystemRoot`, `LOCALAPPDATA`, `TEMP` and `TMP`, and nothing else.
- **The program's path is passed in quotes.** Without them, a space in the path would turn into arguments.
- **The log** is a pipe that core reads. At 1 MB the file becomes `.old` and a new one starts.
- **SYSTEM may not start plugins.** `cs-win` refuses it.

```rust
// cs-win
pub fn plugin_job() -> Result<HANDLE> {
    unsafe {
        let job = CreateJobObjectW(None, PCWSTR::null())?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_JOB_MEMORY
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PRIORITY_CLASS; // no BREAKAWAY flag: nothing leaves the job
        limits.BasicLimitInformation.ActiveProcessLimit = 4;
        limits.BasicLimitInformation.PriorityClass = BELOW_NORMAL_PRIORITY_CLASS.0;
        limits.JobMemoryLimit = 256 << 20;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &raw const limits as _, size_of_val(&limits) as u32)?;
        let mut cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION::default();
        cpu.ControlFlags = JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
        cpu.Anonymous.CpuRate = 1_000; // hundredths of a percent of the whole machine: 10%
        SetInformationJobObject(job, JobObjectCpuRateControlInformation, &raw const cpu as _, size_of_val(&cpu) as u32)?;
        Ok(job)
    }
}

// Inside launch(), after InitializeProcThreadAttributeList:
let set = |what: u32, value: *const c_void, len: usize| UpdateProcThreadAttribute(list, 0, what as usize, Some(value), len, None, None);
set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &raw const security as _, size_of_val(&security))?;
set(PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_ptr() as _, size_of_val(&jobs))?; // in the job before its first instruction
set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, inherit.as_ptr() as _, size_of_val(&inherit))?; // the log pipe and nothing else
let mut start = STARTUPINFOEXW { lpAttributeList: list, ..Default::default() };
start.StartupInfo.cb = size_of_val(&start) as u32;
start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
(start.StartupInfo.hStdOutput, start.StartupInfo.hStdError) = (log, log);
let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW;
let made = CreateProcessW(exe, None, None, None, true, flags, Some(env.as_ptr() as _), dir, &start.StartupInfo, &mut info);
```

The CPU cap can [fail under some Remote Desktop setups](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-jobobject_cpu_rate_control_information). If a limit can't be set, the plugin doesn't start.

### Fan rules

All ten rules in DESIGN-plugins.md section 2 stay word for word. Where each one lives:

| Rule | In Rust |
|---|---|
| 1, 7 | `cs-plugin-protocol` has no fan method. The host refuses `fan.channel` |
| 2, 3 | Plugins hold no FanGuard handle. The app and guardian pipes have no AppContainer entry |
| 4, 9 | Plugin readings have their own type, which nothing converts for `cs-guardian`. Core drops the fan mode for any rule that isn't lock, game or night, and the guardian refuses other causes |
| 5, 6 | Fans run in another process from core and plugins |
| 8 | Heating needs a `HeatPermit` |
| 10 | Job limits above. Core also runs below the guardian's priority |

### Two network traps

- `privateNetworkClientServer` works [only when Windows marks the network Private](https://projectzero.google/2021/08/understanding-network-access-windows-app.html). On a Public network, lamps would vanish, so the app must say why.
- Incoming connections are blocked by default. Normal lamp commands go outward. S1 tests those, plus Yeelight's and Mi Home's search. Yeelight's "music" mode needs an incoming connection, but nothing uses it today, so we drop it.

### Restarts and safe mode

- Backoff 1, 2, 4, 8, 16, 30 s. Five failures in 10 minutes turn the plugin off, with a Try again button.
- Two core crashes in 5 minutes: core starts with no plugins and names the likely one. Fans don't notice.

### USB devices

A plugin never opens a USB device. It declares `hid` with the exact vendor and product numbers. Core opens the vendor-defined part of the device, checks each message against an allow list for that protocol, and passes it through the plugin's own pipe. So no plugin can read keys or send a firmware update over a protocol we know. This replaces `usb.hid` in DESIGN-plugins.md section 9, and gives its spike S2 a wider question. Full design: [peripherals.md](peripherals.md#5-how-a-plugin-reaches-a-device).

### Lights of the PC

Lighting plugins get finished colours over a second, one-way pipe, never as JSON. Core makes the effects and the timing. A sandboxed plugin can't reach a program on the same PC, so core connects to OpenRGB for the official OpenRGB plugin only, and lets through lighting messages and nothing else. One plugin drives a device at a time. Full design: [lighting.md](lighting.md).

### Trust

| Level | Where the files are | Check | When |
|---|---|---|---|
| Official | Program Files, admin only | Signature over the manifest and all file hashes, at every start. Ed25519 in minisign's format, checked with `minisign-verify` | Stage 1 |
| Local | `core\local-plugins`, copied there by core | User turns it on. "Not reviewed" label. No `appliance@1` | After stage 4 |
| Community | Same | We build it from reviewed source and sign it, plus a signed block list. No `appliance@1`, no fans, USB only for protocols with a guard | Proposed: with 2.0, if the [list is ready](other-pcs.md#7-plugins-from-other-people). RFC during stage 5 |

Our public key is inside core. The private key never goes to the repo or to pull-request CI. The updater uses a second key, and code signing a third.

**The check** is `cs-plugin-trust`. Nothing calls it yet, and no release step writes or signs a list yet. A plugin's folder holds `files.json` and `files.json.minisig`, minisign's signature over the exact bytes of the list:

```json
{"format": 1, "id": "com.example.lamp", "version": "1.0.0",
 "files": [{"path": "plugin.json", "size": 250, "sha256": "64 small hex digits"}]}
```

The folder must hold exactly the listed files (`plugin.json` and the program among them), with no links. The list's `id` and `version` must match the manifest. Limits: list 256 KB, 1,000 files, 64 MB a file, 256 MB together. Only minisign's prehashed signatures count, its default.

What it can't cover, and what the caller must do:
- A file changed after the check. The folder must be writable only by admins (official) or core, never by the user or the plugin, and the folders above it too. Check at every start, right before it, and start only the program the check returns.
- NTFS alternate data streams, hard links, and DLLs from outside the folder aren't checked.
- An older version that we once signed still passes. **Gap:** nothing here says how to refuse one, short of blocking it.
- **Gap:** the block list's format, key and storage aren't designed. The check takes blocked ids and versions from its caller, who must have verified them.

## 4. Plugin SDK

A complete lamp plugin. `cs-plugin-sdk` handles the pipe, pings, limits, errors and shutdown:

```rust
use cs_plugin_sdk::prelude::*;

struct Demo;

impl Plugin for Demo {
    const CAPABILITIES: &'static [CapabilityKind] = &[CapabilityKind::Light];

    async fn discover(&mut self, host: &Host) -> Result<()> {
        host.add(Device::light("demo", "Demo lamp")).await?;
        host.online("demo").await;
        Ok(())
    }

    async fn light(&mut self, host: &Host, device: &str, set: LightSet) -> Result<()> {
        // Tell the real lamp here. Then say what it shows.
        host.shows(device, set.get()).await;
        Ok(())
    }
}

fn main() -> std::process::ExitCode { cs_plugin_sdk::run(Demo) }
```

The real one is in `plugins/yeelight`. Two things changed from the first sketch. A lamp needs a lasting connection, so each one has its own task, and `light` only hands it the work. And the kit no longer reports by itself what was set: only the lamp knows if it did it.

```json
{
  "id": "com.controlspawn.yeelight", "name": "Yeelight", "version": "0.1.0", "publisher": "Control Spawn",
  "sdk": "^0.1", "platforms": ["windows-x64"],
  "provides": { "capabilities": ["light@1"] },
  "permissions": { "network.lan": true },
  "backend": { "run": "yeelight.exe" }
}
```

- `cs plugin new <id> --light` writes a project that already passes its tests.
- `cs plugin test <folder>` checks a plugin in any language: replies, limits, unknown methods, bad JSON, clean stop. `--sandbox` uses the real host code.
- **Versions.** The SDK stays at 0.x until Yeelight, Mi Home and ZLT work. A changed capability becomes `light@2`. After 1.0, the host serves old versions for 12 months (proposal).
- **Order.** `light@1`, `appliance@1` and `network@1` come first. `switch@1` and display-only `sensor@1` follow. `zones@1` comes in stage 4 with the OpenRGB plugin. Desk gear comes in stage 4c: `pointer@1`, `buttons@1`, `battery@1`, `headset@1`, `onboard@1`.

**Controls.** A plugin ships no screens. The app draws `light` as power, brightness and colour. A white-only lamp has no colour wheel. The other capabilities work the same way.

**Desk or Room.** Core derives the half of the Devices page from a device's capability types, and for `zones@1` from the kind of part. PC parts go to Lighting. Core keeps the user's own choice in `devices.json`. A plugin can't pick it.

**Home page.** Core keeps the user's ordered pins in `home.json`. Home has room for about five. The rest are on Devices. Nothing pins itself.

**Crashes.** When a plugin stops, core marks all its devices "Not responding" at once and gives a reason, such as "Yeelight is restarting". The pin stays, dimmed, with controls off. After a restart, core resends the winning request, but never a fryer start.

**Fryer.** The app asks core to prepare. Core checks the state and returns a one-use code for 30 seconds. The user confirms in the app. Core then makes a `HeatPermit`, the only thing the host accepts for an action marked `heats: true`. Pause and stop need no permit. Honest limit: the plugin itself could still heat the fryer, so it must be official. Until stage 4, the C# service does this check, and core accepts a heating call only from the bridge.

**Mi Home and the internet.** Signing in to Xiaomi needs it, so the Mi Home plugin declares `network.internet`, from stage 4. Windows can only switch that on or off, so "only to sign in" is our promise after review, not a hard limit. Pasting a key works without it. The mockup signs in on Xiaomi's page in the browser and says we never ask for the password. Today's code does ask for it (`src/ControlSpawn.Lighting/XiaomiTokenProvider.cs:15`). Today the WPF app signs in, not the service (`src/ControlSpawn.App/Views/Pages/Devices/AddDevicePanel.cs:29`). It keeps doing that through stage 3, while the new app takes a pasted key. The plugin takes over in stage 4. Spike C5 checks if the browser way works. ZLT and Yeelight have no internet access. The ping chart and speed test belong to core.

## 5. Living with the C# service

**Before stage 1: the core in the preview.** `controlspawn-core` exists as a normal program that the preview window starts and that ends with it. It runs with the user's own rights, with the plugins in their boxes, and only the folder it was unpacked in is searched for plugins. The window talks to it over `controlspawn-core`, a pipe of its own (`cs-ipc`, `core.rs`), which only the same user can write to. The window keeps today's pipe for everything else. A lamp that both sides reach shows once, and the plugin's side counts. Checking the plugins' signature is still to come, and this normal program doesn't check which window it talks to.

**The service in the preview.** `installer/rust` installs the window, `ControlSpawnCore` and the plugins, unsigned, in `Program Files\Control Spawn Preview` and `ProgramData\Control Spawn Preview`, so today's folders aren't opened at all. CI installs, upgrades, goes back and uninstalls it on a `windows-2025` runner (`installer/rust/Test-Installer.ps1`). The same program still runs as a normal one.

- Upgrade: the new version is copied to `incoming`. Then the service stops, `current` becomes `previous`, and `incoming` becomes `current`. If the core doesn't answer a `hello` within 60 s, the service is pointed back at `previous`.
- A setup that lost power half way: the next one keeps `previous` when `current` is gone, or still carries the mark `unchecked`, which goes when a version passed its check. A version is renamed before it is deleted, so neither folder is ever half there.
- **While setup works, the service is disabled.** Windows starts a core that failed again after 5, 15 or 60 s, and that must not fall between the steps. A setup, "Go back" or uninstall that ends with an error puts it back on automatic. After a power cut, a killed setup or a closed "Go back" window it stays disabled until setup or "Go back" runs again. While no core answers, the window reads every few seconds whether the service is disabled, which a normal user may, and then says to run setup again or "Go back", and to wait if setup is still working.
- "Go back" points the service and the Start menu at `previous`. The next upgrade keeps whichever version ran.
- **An unpacked preview that is open** has the pipe the service needs. Setup says "Close the other preview first", before it changes anything, or after the new core failed its check if it was opened meanwhile. The window starts no core where the service is installed, and says that it waits for it.
- A data folder that was there before is locked and emptied where it stands. No link in it is followed, and it is never deleted and made again.
- The list of plugins is the workspace's (`python scripts/release-build.py plugins`), for the installer and for CI's check of the window.
- **Only our window** (spike C1, [below](#who-is-on-the-services-pipe)). Before the hello, the service checks which program opened its pipe, and the window checks whose pipe it opened.
- Plugin signatures aren't checked yet.
- Uninstall removes the preview's data folder and the service account's profile. Windows can hold on to the account's registry after the service is gone. What is left then goes on Windows' list for the next restart, and Setup asks for that restart before it installs again. Before that, every program under the service's account is ended, one that hides its owner stops this step, and the account loses its rights in the folder: the list holds plain paths, and a link swapped in later would make Windows delete something else. CI doesn't restart, so the deletion at the restart is untested.

### Who is on the service's pipe

| Step | What happens |
|---|---|
| Window starts | It gives `NT SERVICE\ControlSpawnCore` two rights on its own process: `PROCESS_QUERY_LIMITED_INFORMATION` and `SYNCHRONIZE`. Nothing else |
| A program connects | The service takes its process ID from the pipe and opens that process. It keeps it open as long as the connection, so the number can't pass to another program |
| Check | The process runs `ControlSpawn-Preview.exe` beside the service, the file's SHA-256 is in `window-hashes.txt` beside it, and it hasn't ended. Setup writes that list. Both files are under Program Files, which only admins can change. If any of this can't be checked, the pipe is closed before the hello |
| Pipe's list | Admins and the signed-in user may read and write, but not `FILE_CREATE_PIPE_INSTANCE`: they can't add an end to the pipe. `cs-win` opens the pipe without asking for that right. Tokio's client asks for it as part of "all of writing", and Windows 11 let it in all the same, but we don't lean on that |
| Window connects | On a PC with the service, the pipe's owner has to be the service's account or SYSTEM, or the window leaves. It starts no core of its own there |

A core that runs as a normal program checks none of this: Windows' own list is its guard.

Setup asks whether a new core answers with `ControlSpawn-Preview.exe --core-answers`, which says hello and nothing else. CI's installer test sends its own lines with a probe (`crates/cs-win/examples/window_probe.rs`) that it puts in the window's place as admin. The probe is never installed. Setup installs only under Program Files.

**What stays open.** A program that gets inside our own window gets everything the window may do. The check proves which file a process was started from, not what runs in it now. A program running as the same user, without admin rights, can as a rule write into the window's memory, start it with code added, take its pipe handle, or click in it for the user. So this stops a program that only talks to the pipe, and not one that is built to attack this window. The core still has to treat every command with care, and the fryer keeps its own confirmation.

Also open:
- **A second user of the PC.** Everyone signed in may use the window, and there is one core with one set of settings. So a second user, or a program of theirs inside their own window, can change what the first one set up, such as the router's address while its password is kept.
- A program can keep the pipe busy, or open our window eight times, so that our own window has to wait.
- A known trick opens a pipe as `\\localhost\pipe\...`. Windows then takes it for a network caller and reports a process ID that the caller chose (Google Project Zero, 2019). The pipe refuses network callers (`PIPE_REJECT_REMOTE_CLIENTS`), and CI's installer test tries it.
- The process ID is looked up a moment after the program connected. A program that ends in that moment, after handing its pipe to a second one, and gets its number reused by our window, would pass. Nobody can choose a number, so this is very unlikely.
- "Go back" to a preview from before this check runs a core that lets anybody in. No such version was ever published.

**Main choice: the plugin host starts life inside the low-rights `ControlSpawnCore` service.** So stage 1 already tests the final sandbox. Until stage 4, the C# service and core talk over a temporary pipe, `controlspawn-bridge`, with the plugin protocol's device messages. It has two more: `secret.put` (C# to core only, for a new token or password typed in the app, after C# has saved it in its own store) and `settings.changed`. The C# service creates it with the same checks as the guardian pipe. The app pipe stays at protocol 1 until stage 4, then core serves protocol 2.

| Stage | What switches | Who decides | Rollback |
|---|---|---|---|
| 1 | Yeelight | C# service, through the bridge | Setting `yeelight: builtin`. C# code stays one release |
| 2a | Mi Home, fryer | C# still checks the confirmation. Core accepts a heating call only from the bridge | Same setting. Old tokens stay in place |
| 2b | ZLT router | C# service | Same setting |
| 3 | App | No change | Start the WPF app |
| 4 | App pipe, scenes, rules, light effects, the OpenRGB plugin, history, backup, updater | Rust core. C# shrinks to a guardian that speaks the guardian pipe | Setup's "Go back" restores the old service, app and settings |
| 5 | Nothing. Rust sensors run beside C# to compare, on the owner's PC (5a) and on volunteers' PCs (5b) | C# guardian | Stop the comparison |
| 6 | Guardian and FanGuard. Guided fan test at first start | Rust guardian | Point `ControlSpawn` at the C# guardian |
| 7 | C# removed, except the read-only readings helper if its [gate](other-pcs.md#2-the-hole-in-the-first-plan-readings) isn't met | Rust | Uninstall, then the last 1.x installer |

- Only one side drives a device. The C# client closes before the plugin opens.
- **One bulb, two ways in.** The test bulbs are Yeelight models that have been driven through Mi Home's protocol with a token (`docs/live-lamp-router.txt`). The Yeelight plugin needs "LAN Control" switched on in the bulb. So stage 1 is tested live on one bulb with LAN Control on, and the other keeps the built-in code until stage 2. Core merges devices by hardware address, and one plugin owns each bulb.
- From stage 1 to 3, the C# service still owns the device list, scenes, rules, "changed in Mi Home" detection and lamp memory. They move to core in stage 4.
- The guardian pipe is built in C# first, for stage 4, with `programs`, the shared bus page and, if C1 fails, `client.identify`. So core never cares which guardian it talks to. Both guardians read the same `fans.json`.
- Stage 3 needs one small change in the C# service: it accepts the new app. Fan control on a fresh install stays as today until stage 6.
- For one release after stage 4, core also exports settings in today's format. "Go back" uses that copy.

## 6. Tests and risks

| Spike | Pass when |
|---|---|
| **S1 sandbox** (stage 0. Starting and limits in cloud Windows, lamps on the owner's LAN) | From the virtual account, a boxed plugin starts 100 times out of 100 and drives a real lamp. It can't open the app, bridge or guardian pipes, core's files or FanGuard. 300 MB use and a fifth process are refused. A CPU spinner stays under 11%. Killing core leaves no plugin after 2 s |
| **C1 rights** (stage 0, cloud Windows) | Core has one privilege. It can check the app's path and hash with the guardian stopped, and refuses a copy of the app from another folder. We know if it can see game paths |
| **C2 upgrade** (stage 1, cloud, then the owner's PC) | Ten upgrades and forced rollbacks. Same service key, no lost setting. Folder permissions match the list after both. Traps 1 and 2 of Go back pass, and trap 3 from stage 4 |
| **C3 secrets** (stage 2, cloud, then the owner's PC) | Every token and password reads back. A normal user and a plugin can't read them, also right after an upgrade. A new token typed after stage 2 still works after Go back |
| **C5 Xiaomi sign-in** (before stage 4, needs the owner's account) | Signing in on Xiaomi's own page in the browser gives the device keys. If not, the plugin asks for the password in our app, as today, and never stores it |
| **S3 light frames** (before stage 4, cloud, then the owner's PC) | A sandboxed plugin takes 60 frames a second and passes them to OpenRGB through core, also while a game uses the whole processor ([numbers](lighting.md#8-tests)) |
| **C4 OpenRGB service** (before stage 4, owner's PC) | RAM, GPU and board light up through the OpenRGB plugin with core at low rights, and no flicker in 1 h |
| **S5 shared bus page** (before stage 4, owner's PC) | The C# guardian reads the graphics card and memory while a second program writes their lights, 1 h with a game. No flicker, and the guardian never waits longer than 120 ms |
| **S2 USB devices** (before stage 4c, owner's PC) | Core opens the mouse's vendor part from its service account, or the app does it instead. A boxed plugin can't reach any key press |
| **S4 memory** (stage 0, cloud) | Idle Rust plugin under 10 MB (target, not measured). Each process inside its share of the [memory budget](app.md#6-tests-and-budgets), or the budget changes before stage 1 |

**Always in CI:** every test in DESIGN-plugins.md section 13, the winner logic with random inputs, migration from saved v1 files, and C# and Rust reading the same protocol samples. **On the owner's PC:** the [live fan tests](fans.md#live-tests-on-the-owners-pc).

**Risks, worst first**
1. **S1 fails.** Do it first. Fall back as in section 3, with no community plugins.
2. **Two programs drive one device during the move.** Test the handover at each switch.
3. **A fan command slips through the bridge.** The bridge has only device messages, and the C# side applies rule 9.
4. **Lost tokens or scenes.** Old files stay, and C2 and C3 must pass.
5. **LAN lamps fail in the sandbox.** Check the network, explain it, and keep the C# client as rollback.
6. **The Windows crates change often.** `windows` jumped from 0.62 to [0.101](https://crates.io/crates/windows) in about a year. Pin it, and keep calls in one module.

Questions for the owner are in the [README](README.md#open-questions-for-the-owner).
