# The app: UI toolkit, 3D scene, design system and UX

Part of the [Rust plan](README.md). Checked 2026-12-30. "Tested" means it was run while writing this plan. "Not confirmed" means no reliable source was found. The look is "Night scene": a lit 3D PC in a dark room with glass panels on top. The owner has seen the mockups and likes the look. The mockups are 1440×1040 pictures, not code.

## 1. Toolkit

**Pick: Slint 1.19 with the Skia renderer. Fallback: Tauri 2. A one-week spike in stage 0 settles it.**

Since 1.19 (November 2026), Slint has a built-in `backdrop-blur`, the glass effect. It also follows Windows' reduced-motion setting and fixes transparent Skia windows ([changelog][sl]).

Tested: the Home render, three tinted light layers and glass panels were drawn in Slint 1.19.1 on Linux, on the CPU. It closely matches the mockup by eye. That proves the look, not Windows memory, frame rate or text.

| | Slint 1.19.1 | Tauri 2.13.1 | egui 0.38.1 | iced 0.14 | Dioxus 0.7.10 | GPUI 0.3.0 |
|---|---|---|---|---|---|---|
| All Rust | Our code yes. Skia is C++ | No. Screens are web code | Yes | Yes | Rust in a web view. Native renderer is [beta][bz] | Yes |
| This look | Good, tested | Best, same as the mockups | No glass blur found | No glass blur found | Good in web view | No glass blur found |
| Screen readers (UI Automation) | Yes, through [AccessKit][ak] | Yes, through Chromium | Yes, [AccessKit always on][eg] | [Not in 0.14][ic] | Web view yes, native not confirmed | [Yes, Narrator][gp] |
| Tray | Built in | Built in | Extra crate | Extra crate | Not confirmed | None found |
| Text | Good with Skia | Best | Fair | Fair | As Tauri | Good |
| Keyboard | Built in | Built in | Built in | Partly ours | Built in | Partly ours |
| Licence with MPL-2.0 | OK, see below | MIT or Apache | MIT or Apache | MIT | MIT or Apache | Apache |
| Maturity | Stable 1.x | Stable 2.x, 3.0 in alpha | Breaks often | One release in a year | 0.8 in alpha | [Pre-1.0][gpr], own repo since 9 December |

Custom title bars and several small windows are possible in all six. In Slint, click-through widgets need Win32 calls. No trustworthy figures were found for memory or for 60 fps with large images. [WebView2 adds browser, renderer and GPU processes][wv], so Tauri starts behind on memory. The text, keyboard and window points are a judgement. Versions and licences come from crates.io.

**Settle the licence before the toolkit is final.** Slint's free licence isn't an open-source one, and free code signing may ask for that. So stage 0 also gets an answer from SignPath. If it is no, the choice is a paid certificate or another toolkit, and the owner decides.

**Licence.** Slint's [royalty-free licence][lic] covers desktop apps. We must show its `AboutSlint` box in About, or its badge on our download page. We may not expose Slint's API, so `cs-plugin-sdk` must contain no Slint types. Our files stay MPL-2.0. The text doesn't name MPL, so this is our reading, not legal advice.

**Costs of Slint**
- Its docs call blur [expensive on every redraw][be]. Only the scene sits behind the panels, so `cs-scene3d` can supply a small pre-blurred copy of it, which should be cheaper. The spike measures both, and the cheaper one that looks right wins.
- The docs limit blur to Skia. Skia builds download ready-made files, so CI must cache them.
- GPU texture sharing is marked unstable (`unstable-wgpu-30`), and the newest wgpu is 31. Use Slint's own wgpu copy and pin exact versions.
- The tray has no pop-up messages. Use Windows notifications.

**The spike: real Home, tray and four widgets, release build**

| Measure | Pass |
|---|---|
| Private memory, window open, all our processes | 120 MB or less (today 205) |
| In the tray, no widgets, after 60 s | 20 MB or less (today 36) |
| Four widgets added | 25 MB or less more |
| Frame time while colours change, 1440×1040 at 150% | 99% under 16.7 ms, on the Ryzen's built-in graphics |
| Window open, nothing moving | under 1% of one core |
| Start to first usable frame | under 1 s |
| Look | Owner accepts it beside the mockup |
| Narrator and keyboard | Every Home control named and reachable |

Pass all: Slint. Memory, start time and pictures can be measured on GitHub's Windows runners. Frame rate and the final memory figure need the owner's PC. If it misses after two days of fixes, build the same Home in Tauri and compare. Tauri breaks "everything in Rust" for the screens, so the owner decides.

## 2. The 3D scene

**Pick: tinted layers first.**

| | Tinted layers | Real-time wgpu |
|---|---|---|
| Work to first result | About a week. The renders exist | About 6 to 10 weeks (estimate), mostly models and light |
| Quality | Already approved | Lower, unless we bake light too |
| GPU work | One pass, only when a colour changes | Every frame while moving |
| Another case | New render set per case | New model per case |
| Per-LED effects | Needs the LED map below | Natural |
| Turning the case | No | Yes |

**Memory, worked out from the real files.** Home has 4 images at 2160×1560. The other four scenes have 14 at 2000×1444.

| Storage | Home | All five scenes |
|---|---|---|
| Plain RGBA | 51 MB | 206 MB |
| Base in BC7, layers one channel at half size | 5.6 MB | 24 MB |

Add 13 MB for one finished 2160×1560 picture. The layers are grey, so one channel is enough. Half size keeps 38 to 51 dB against full size. The front fans are worst: keep that layer full size if its rings look soft (2.4 MB more). Hold two scenes in memory at most. Build textures from the PNG renders and dither them, or dark gradients will band.

**Maths.** Keep the approved mix: `out = 1 - (1 - base) * (1 - layer * colour)`, on the stored sRGB values. True linear light would change the look.

**Steps** (inside the app work, not the project's stages)
1. **Layers.** One colour per light group, as in the mockups. Redraw on change only.
2. **Live effects.** Blender writes an LED map: which light each ring pixel belongs to. Rings then show Comet light by light. The glow on walls uses the group's average colour. The map costs 1.6 MB at half size. From stage 4, core sends LED colours 30 times a second, only while a page shows effects. Before that, the app computes the picture itself, as today's app does.
3. **The user's own case.** Three ways, one format ([other-pcs.md](other-pcs.md#5-the-picture-of-the-pc)): drawn cases (glass, mesh, closed, laptop, each with colour and cooler), a photo of their own PC with light marks on it, and case files people share. Setup asks "Which case looks closest?", and Settings can change it later. Mockups: MyPc and MyPcPhoto. Download extra cases only when picked. Labels name only parts we found. A photo uses the same `SceneView`: the photo is the base, and each ring or strip is a drawn layer.
4. **Real-time**, only if step 3 falls short or people must turn the case, behind the same `SceneView`.

```rust
pub struct SceneSpec { pub id: SceneId, pub base: TextureRef, pub layers: Vec<Layer>, pub anchors: Vec<Anchor> } // read from scene.json
pub struct Layer { pub follows: Role, pub shape: Shape, pub leds: Option<TextureRef> } // Role to LightGroup is in the user's settings
pub enum Shape { Mask(TextureRef), Ring(Mark), Strip(Mark) }
pub trait SceneView {
    fn set_colour(&mut self, group: LightGroup, colour: Srgb8);
    fn set_leds(&mut self, group: LightGroup, colours: &[Srgb8]);
    /// None when nothing changed, so the window doesn't redraw.
    fn render(&mut self, queue: &wgpu::Queue) -> Option<SceneFrame>; // picture + small blurred copy
}
```

The code above is a sketch. What `cs-scene-file` hands over differs:

| Sketch | In `cs-scene-file` |
|---|---|
| `SceneSpec { id, base, layers, anchors }` | `Scene { id, name, author, licence, size, kind, labels }`. `labels` are the anchors |
| One list of layers | A drawn case has `looks`, one per choice of colour, cooler and so on, each with its own `base` and `layers`. A photo has `base`, `darken` and `marks` |
| `Shape { Mask, Ring(Mark), Strip(Mark) }` | A `Layer` is a mask. `Mark` is separate, and its `Shape` is only `Ring` or `Strip` |
| `Layer.leds: Option<TextureRef>` | A drawn layer's `leds` is a path to a map. A mark's `leds` is a count, with `first` |
| `TextureRef` | A path, and the picture still packed |

The case shapes (glass, mesh, closed, laptop) aren't in the format: each is its own case. The LED map's pixel format isn't settled; the reader accepts 8-bit grey or RGB PNG only. The reader doesn't compare the sizes of masks or maps with the base picture or with `size`, and doesn't ask for grey or half-size layers. It sets no limit on the light numbers in a map, and none on all pictures together once decoded, so the part that draws has to.

## 3. Design system

One file, `ui/tokens.slint`. CI rejects raw colours, sizes and durations in pages.

| Token | Values |
|---|---|
| Surface | `bg #0C0E16`, `panel #121521` at 72%, `panel-strong` at 84%, `fill` white at 10%, `line` white at 12% |
| Text | `text #F4F5FA`, `soft #C9CEDC`, `muted #B9BFD0`, `on-white #12141D` |
| Meaning | `ok #7FE0A8`, `warn #FFB03B`, `bad #FFB3A8`, `brand #FF5A1F` (logo and lights, never the only sign of state) |
| Type | Geist, bundled. 14, 16, 17, 20, 24, 34, 56, 128 px. Fallback Segoe UI Variable. Changing numbers need fixed-width digits. No Slint setting for that was found, so bundle a font cut with them |
| Space | 4, 8, 12, 16, 20, 24, 28, 32 |
| Radius | 4, 12, 14, 18, 28 (the mockups use about 14 values, so merge them) |
| Motion | press 0, control 200 ms, colour 600 ms, page 180 ms |

**Components:** `Panel, Dock, NavBar, TitleBar, IconButton, Button(primary|plain|danger), Segmented, OptionTile, Slider, Switch, Swatch, ColourPicker, DeviceRow, SceneTile, RuleRow, PluginRow, PermissionList, Callout, CurveEditor, Reading, StatusChip, Banner, Toast, Dialog, ConfirmHold, EmptyState, Skeleton, TextField, SecretField`.

States for every control: rest, hover, pressed, focus, disabled, busy, failed, controlled by something else.

```slint
export enum Wait { idle, sending, failed }
export component CsSlider {
    in property <string> label;          // spoken name, required
    in property <Wait> wait;
    in property <string> disabled-why;   // shown under the control, not only on hover
    in-out property <float> value;
    callback moved(float); callback released(float);
}
```

**Contrast.** Aim for [WCAG AA][wc]: 4.5 to 1 for text, 3 to 1 for controls. Measured from the mockup colours:

| Text on | `text` | `muted` | `#9AA1B5` | `#8C93A8` |
|---|---|---|---|---|
| 72% panel over an amber light | 9.1 | 5.4 | 3.8 fail | 3.2 fail |
| 72% panel over pure white | 6.7 | 3.9 fail | 2.8 fail | 2.4 fail |
| 84% panel over pure white | 10.3 | 6.1 | 4.4 fail | 3.7 fail |
| No panel, orange floor | 5.8 | 3.4 fail | not used | not used |

Rules:
- Use `panel-strong` when the scene behind is bright. Drop the two darker greys for text.
- Text on the bare scene gets a dark gradient behind it, and stays off the lights.
- Nothing under 14 px. Click targets are 44 px, never under 32.
- Read Windows' text size and test up to 200%. In contrast themes, hide the scene and use system colours.

**Reduced motion.** Follow Windows, or the "Moving pictures" switch. Colours jump and effects show one frame. Our scene must check this itself.

**When to stop drawing**

| State | Scene | Data from core |
|---|---|---|
| Visible | On change, 60 fps at most, effects 30. Not in front: 10 | 1 per second |
| Minimised, hidden or covered | None. Free textures after 30 s | Tray needs only |
| Full-screen game | None. Widgets on that screen pause | Alerts only |

## 4. App structure

One process. The UI thread owns all state. A Tokio thread owns the pipe, through Tokio's named pipes. The app also holds the tray, widgets, notifications, and screen and sound capture, because no service can reach the desktop.

```rust
pub struct Store { confirmed: CoreState, pending: BTreeMap<ControlKey, Pending>, link: Link, undo: Option<Undo> }
pub enum Link { Connecting, Live, ReadOnly(Reason), Stale { since: Instant }, NoService, VersionMismatch { core: Version } }
pub struct Pending { id: CommandId, want: Value, sent: Instant }
pub struct Undo { label: Message, revert: Command, until: Instant }

impl Store {
    pub fn apply(&mut self, msg: CoreMessage) -> Changes;
    pub fn send(&mut self, cmd: Command) -> Vec<Effect>;       // shows the change at once
    pub fn replied(&mut self, id: CommandId, r: Result<(), CoreError>) -> Changes;
}
pub trait CoreClient: Send { // pipe or mock
    async fn send(&self, cmd: Command) -> Result<(), CoreError>;
    async fn subscribe(&self, what: Topics) -> Result<Stream<CoreMessage>, CoreError>;
}
pub trait ViewModel { type View: PartialEq; fn view(store: &Store, now: Instant) -> Self::View; }
pub enum Route { Home, Devices(Half, Option<DeviceId>), // Half: Desk or Room
                 Cooling(Option<FanId>), Lighting(Option<LightGroup>),
                 Rules(RulesView), Plugins(Option<PluginId>), AddPlugin(Option<PluginId>), Settings(SettingsTab), Setup(Step) }
```

- **View models** are pure functions. The bridge sets a Slint property only if it changed. Only the page on screen and open widgets are worked out. Today all 11 pages update every second, hidden ones too (`src/ControlSpawn.App/ViewModels/MainViewModel.cs:213`). All pages read one shared history, never a copy.
- **Two protocols.** The app ships in stage 3, before the Rust core. So `CoreClient` first speaks today's C# pipe (protocol 1), then core's (protocol 2, stage 4).
- **Side by side.** `controlspawn.exe` and `ControlSpawn.exe` are the same name to Windows. In stage 3 the Rust app takes the `app` folder and the WPF app moves to `app-classic`. The C# service must accept both paths and their hashes. Both use the same single-instance lock, so only one runs.
- **Optimistic updates.** The control moves at once. While dragging, only the newest value is sent, after the last one is answered and at least 50 ms later. That stays under the pipe's 20 commands a second. On error it slides back and says why. No answer in 5 s counts as an error, as today.
- **Never optimistic:** readings, "Fan safety on", heating, plugin installs, updates.
- **Undo.** Offered for 10 seconds after a scene change, curve reset or delete. Never for heating.
- **Search** opens with Ctrl+K (today Ctrl+Space). It finds pages and devices, and runs commands such as "make it quiet" or "lights off". The fryer only opens its page.
- **Give back.** Every device and the fans show who controls them. "You" comes with a Give back button.
- **What waits for stage 4.** The Plugins page, Who's in control, Give back, sentence rules, history beyond an hour, backup and updates need the Rust core. In stage 3 they are hidden. The three rules of today stay as switches.
- **Plugin controls.** Level 1: the app builds them from capabilities, so most plugins need no UI. Level 2: the plugin sends a description and the app draws it with our components. Limits: 40 controls, 80 characters a label, no HTML or remote images. The page names the plugin. No web panels in 2.0.

```rust
pub enum PluginControl { Text(Msg), Reading(ReadingSpec), Switch(Bind), Slider(SliderSpec), Choice(ChoiceSpec),
                         Colour(Bind), Button(ActionSpec), Chart(SeriesId), Group { title: Msg, items: Vec<PluginControl> } }
```

- **Translations.** Slint's `@tr()` with bundled files. Core sends an error code with values, and an English sentence as a fallback for plugins and the log. CI tests with words 40% longer.
- **Kept from today:** single instance, start in the tray, the tray menu, and telling the service when the PC locks. The signed updater (stage 4) downloads and checks a new version, then runs the installer. The app never replaces its own files.

## 5. UX rules

**All pages**
1. The mockups are 1440×1040. A 1080p screen at 150% offers only 1280×720. Design from 960×640 up: the scene shrinks first, then panels scroll.
2. Every value says what controls it: you, a scene, a rule or nobody. A change by hand lasts until you give it back, pick a scene, or a rule changes the scene.
3. Errors say what happened, what still works, and one next step. Codes go under "Details".
4. A failed part never blanks the page. State uses words or a shape as well as colour.
5. Keyboard: Tab order follows reading order. Arrows move sliders and curve points. Ctrl+K searches. Esc closes.

**States every page needs** (the "When something is wrong" mockup shows five of them)

| State | What the user sees |
|---|---|
| Loading | Under 300 ms nothing. After that, grey shapes and the scene with lights off. No fake numbers |
| Empty | One line on what belongs here and one button |
| Old data | After 5 s, readings dim and say "Last seen 22:14" |
| Core not running | "Control Spawn's service isn't running." Buttons: Start service (Windows asks for permission), Details. For the fans: "We can't check your fans from here". The app has no link to the guardian |
| Guardian not running | Red banner on every page. Fan controls off. No green shield |
| BIOS values lost ([fans.md](fans.md#3-crate-design)) | "Fans at full speed until you restart your PC" |
| Safety limit reached | "Fans at full speed: processor 91°." Can't be dismissed while true |
| Sensor lost | "No reading", never 0° |
| Read-only or versions differ | Controls off, one banner with the reason |
| Plugin stopped | The device stays, dimmed, with Retry. A plugin is turned off after 5 failures in 10 minutes |

**Per page**
- **Home:** at most five device rows, chosen by the user from either half, then "Show all". It shows only parts and devices that exist ([rules](other-pcs.md#6-home-shows-only-what-exists)).
- **Devices:** two halves, each with its own picture. **Desk**: mouse, keyboard, headset, mousepad and so on. **Room**: lamps, plugs, appliances, the router. A half shows only when it has a device. With one half, there is no switch between them. With none, the page says "Add your first device".
  - PC parts are not in these lists. They live in Cooling and Lighting.
  - The app picks the half from the capability types the plugin declares ([table](peripherals.md#3-where-it-shows-desk-and-room)). The user can move a device, and that is kept.
  - Devices from both halves can be pinned to Home and used in scenes and rules.
  - Both halves have a list view beside the picture, for the keyboard and for many devices.
- **Desk gear:** a control shows only if the device has it. "Save on the mouse" writes the device's memory. Scenes and rules never do.
- **Cooling:** the pump has no control. The curve stops at the safe minimum.
- **Lighting:** the picture and the PC change together. A light we can't reach looks different from one that is off.
  - Effects are the same whichever plugin drives a light. A part's details say "Driven by: OpenRGB", with a choice only when two plugins can do it.
  - With no lighting plugin, the page says so and has one button to add it.
- **Rules:** written as a sentence, with "go back when it ends". Each says why it last ran or didn't. A rule started by a temperature or a device says that it can't change the fans.
- **Plugins:** new permissions always need a yes.
- **Settings:** changes save at once. The fan test has Stop.
- **Setup:** Welcome, Your PC, Lights, Plugins. It can stop and resume. Your PC shows the readings. The guided fan test joins in stage 6, and then the BIOS keeps the fans of a fresh install until it passes ([why](fans.md#3-crate-design)). The light step blinks one connector at a time and asks what lit up.

**Screens drawn as mockups:** Home (normal, no gadgets yet, many plugins, small window, five kinds of trouble), Devices, Cooling, Lighting, Paint single lights, Lights that show a temperature, Scenes and rules, Edit a scene, New rule, Plugins, Add a plugin, Your PC today, Internet, Air fryer, Add a device, Arrange room, Search and alerts, Desktop with tray menu, Desktop widgets, Settings, Setup, Fan test, Setup lights.

**Being drawn now:** MyPc and MyPcPhoto (the picture of the PC), HomeOther (Home on somebody else's PC), Gear (the Desk half).

**Still to design**
1. Arrange lights in the case, the full effect list, effect tuning (palette, direction, size), a free colour picker.
2. Settings of one plugin, its log, and the yes/no screen for new permissions.
3. Plugins loaded from a folder.
4. Update of the app itself, backup and restore, diagnostics, About with the Slint credit.
5. Unsupported board, read-only mode, versions that differ, core down.
6. Every page at 960×640 and with text at 200%.
7. The switch between Desk and Room, moving a device, the empty Devices page, and a real mouse with fewer functions.
8. The yes/no screen for a USB permission, the report button, and a plugin that was blocked.
9. The choice between two plugins under "Driven by" on the Lighting page (the mockup shows one), and that page with no lighting plugin.

**Mockup texts that must change**
1. "Add a device" says we never ask for the Xiaomi password. True only if spike C5 passes ([core-and-plugins.md](core-and-plugins.md#6-tests-and-risks)).
2. "Add a plugin" shows community plugins. They come with 2.0 only if the [list is ready](other-pcs.md#7-plugins-from-other-people), and need an RFC first. The USB one is stage 4c.
3. Setup shows a fan test and says nothing changes until it passes. True only from stage 6, and only on a verified board.
4. Gear, mouse: the numbers fit. This mouse goes up to 44,000 DPI and also has 125, 250 and 500 reports a second, so 200 to 3,200 and 1,000 to 8,000 are our choice of range. Add "2,000 and more only without the cable" (from a review, checked in H3). The scene choice and "Save on the mouse" are two different things: scenes change it only for now.
5. Gear, mouse buttons: "Make it quiet" and "Gaming scene" need our app running. The others work without it.
6. Gear, keyboard: "Changed keys" and "Windows key off in games" show only if that keyboard can do it itself. For the Redragon this is unknown, so draw it with lights only. F12 can't be an app action.
7. Gear, headset: "lights only" is a guess. It may be "This headset has nothing an app can change".

Home and the tray show the four scenes the user chooses. The Rules page shows all six.

## 6. Tests and budgets

- **View models:** plain unit tests for every link state and page.
- **Pictures:** each page and state at 100 and 150%, plus longest text. Skia draws on the CPU in CI, with a fixed clock and bundled fonts. Fail when over 0.1% of pixels change. A few run on Windows' software GPU.
- **Accessibility:** press every control by its spoken name with Slint's test crate (no stable API, so pin it). Run Accessibility Insights in CI if it proves scriptable, and Narrator by hand before each release.
- **Contrast:** compute it from finished pictures with red, amber and white lights.

| Budget, on top of the spike numbers, checked each release | Limit |
|---|---|
| Memory growth over 8 h, 200 opens and closes | under 5 MB |
| Control reacts / command leaves the app | 50 / 100 ms |
| Page change | 150 ms |
| Frames drawn when hidden or in a game | 0 |
| Processor in the tray | under 0.1% of one core |
| App download size, without OpenRGB (optional) and PawnIO | 40 MB |

**Memory, by process.** One way to measure, always the same: private memory of each process, 60 s after start, on the owner's PC. Targets, not measured:

| Process | Limit |
|---|---|
| App, window open / in the tray | 50 / 20 MB |
| Core | 15 MB |
| Guardian | 10 MB |
| FanGuard | 5 MB |
| Graphics sensors | 10 MB |
| Plugins together | 30 MB. One idle plugin: 10 MB at most |
| **All of ours, window open** | **120 MB** |

OpenRGB and the C# readings helper come on top. The app shows them on their own lines, so nobody is misled. The 256 MB limit for a plugin is where Windows stops it, not what it should use.

## Risks
- **Slint's GPU link may break on updates.** Our wgpu code stays in one crate.
- **Memory is unknown until the spike.** Graphics drivers may use a lot on their own.
- **The mockups leave gaps.** Design each missing screen before building it.

Questions for the owner are in the [README](README.md#open-questions-for-the-owner).

[sl]: https://raw.githubusercontent.com/slint-ui/slint/master/CHANGELOG.md
[be]: https://github.com/slint-ui/slint/blob/v1.19.1/internal/compiler/builtin_elements.rs
[lic]: https://raw.githubusercontent.com/slint-ui/slint/HEAD/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md
[wv]: https://learn.microsoft.com/microsoft-edge/webview2/concepts/performance
[bz]: https://github.com/DioxusLabs/blitz
[ak]: https://github.com/AccessKit/accesskit
[eg]: https://raw.githubusercontent.com/emilk/egui/main/CHANGELOG.md
[ic]: https://raw.githubusercontent.com/iced-rs/iced/master/CHANGELOG.md
[gp]: https://forest.watch.impress.co.jp/docs/news/2163853.html
[gpr]: https://docs.rs/crate/gpui/0.3.0
[wc]: https://www.w3.org/TR/WCAG22/
