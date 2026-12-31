# Parity checklist: what the Rust version must keep

Part of the [Rust plan](README.md). Read from `origin/main` at 67c4c74 (version 1.0.7). Nothing was run. A stage closes only when its rows are built and checked, or the owner drops them.

How to read the tables:
- Paths: `S/` = `src/ControlSpawn.Service`, `A/` = `src/ControlSpawn.App`, `V/` = `A/Views/Pages`, `L/` = `src/ControlSpawn.Lighting`, `H/` = `src/ControlSpawn.Hardware`, `R/` = `src/ControlSpawn.Router`, `C/` = `src/ControlSpawn.Core`.
- Stage = when the Rust version takes the job over. Until then, C# keeps doing it. Two numbers mean that it moves in parts. "kept" means that it stays as it is.
- "PR 60" and "PR 61" are merged, but not live-tested and not in a release yet. They go out in 1.0.8.
- Mockups = the Night scene mockups. "yes" means a screen shows it. A name says which screen.

## 1. Sensors and monitor

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| Sensor read loop, 1 s. Today 1 hour of history | S/SensorModule.cs:5 | cs-hw-sensors, cs-guardian | 6 (compare in 5) | yes (Your PC today) |
| CPU load, temp, clock, power, per thread, CCD | V/Monitor/MonitorViewModel.cs:8, V/Monitor/Monitor.xaml | cs-hw-sensors, cs-app | 3, 6 | yes (no power per CCD) |
| GPU load, temp, hotspot, clock, power, VRAM | V/Monitor/Monitor.xaml, H/LhmHardwareMonitor.cs:6 | cs-hw-sensors, cs-app | 3, 6 | yes |
| RAM use and DIMM temps (every 10 s) | H/LhmHardwareMonitor.cs:6 | cs-hw-sensors, cs-app | 3, 6 | yes |
| Disks (slow background reads) and network speed | H/LhmHardwareMonitor.cs:6, V/Monitor/MonitorViewModel.cs:51 | cs-hw-sensors, cs-app | 3, 6 | yes (disks) |
| GPU reads in a separate child process, restart 5 to 60 s | S/GpuSensorHost.cs:7, H/GpuSensorClient.cs:9 | controlspawn-gpusensors | 6 (compare in 5) | no |
| GPU and SMBus turns so sensor reads do not flicker lights | C/BusTurns.cs:18 | shared bus page: C# guardian + cs-core, then cs-guardian | 4, 6 | no |
| Discrete GPU pick | S/StateAssembler.cs | cs-hw-sensors | 6 | no |
| History ranges 1 min, 5 min, 1 hour. New: 90 days or 50 MB on disk | V/Monitor/MonitorViewModel.cs:53 | cs-app, cs-core | 3 (1 hour), 4 (24 hours, 7 days) | yes (30 minutes, 24 hours, 7 days) |
| Top 4 processes | S/ProcessTelemetry.cs:7 | cs-core | 4 | yes ("Used the processor most") |
| Uptime, average load, peak temps, throttle count, CPU+GPU draw | V/Monitor/Monitor.xaml, S/SensorModule.cs:5 | cs-core, cs-app | 4 | yes (uptime, highest, throttling) |

## 2. Fans and safety

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| Modes Silent, Standard, Turbo, Full, Custom | C/Models.cs, H/FanCurveEngine.cs:7 | cs-fan-logic | 6 | yes |
| Set one mode for all fans | V/Fans/FansViewModel.cs:163 | cs-app, cs-core | 3 | yes |
| Per fan profile and curve (8 rising points) | S/CommandProcessor.cs:345, V/Fans/FansViewModel.cs:10 | cs-app, cs-fan-logic | 3, 6 | yes (drag) |
| Follows CPU, GPU, Hottest, Motherboard | V/Fans/FansViewModel.cs:241 | cs-app, cs-fan-logic | 3, 6 | yes (no Motherboard) |
| Reacts speed and wait (0 to 10) with preview | S/Settings.cs:13, S/CommandProcessor.cs:322 | cs-app, cs-fan-logic | 3, 6 | yes (Reacts only) |
| Minimum speed 20%, hysteresis 2 | H/FanCurveEngine.cs:7 | cs-fan-logic | 6 | no |
| Undo, discard, save, back to built in | V/Fans/FansViewModel.cs:46 | cs-app | 3 | yes (Reset). Undo becomes the 10-second undo |
| Quieter, cooler, flatten, type point values | V/Fans/Fans.xaml | cs-app | 3 | no |
| Copy curve to another fan | V/Fans/FansViewModel.cs:48 | cs-app | 3 | no |
| Measure one fan (duty steps, saved rpm map) | S/FanInsight.cs:11, S/CommandProcessor.cs:335 | cs-guardian | 6 | yes (Fan test) |
| Fan stall watch and pump warning (under 500 rpm) | S/StallWatch.cs:10, S/FanInsight.cs:11 | cs-guardian | 6 | yes ("Fan stopped") |
| Rename fans | V/Fans/Fans.xaml, C/Ipc/DeviceNames.cs | cs-model, cs-app | 3 | no |
| Empty headers shown | V/Fans/Fans.xaml | cs-app | 3 | no |
| Safety history (last failsafe) | S/FanInsight.cs:11, V/Fans/Fans.xaml | cs-guardian, cs-core | 6 | yes (Alerts) |
| Pump header 7 fixed at 100% | H/FanController.cs:5 | cs-fan-logic | 6 | yes |
| Failsafe 100%: CPU/GPU 90, hotspot 105, 3 failed reads | H/FanController.cs:11 | cs-fan-logic | 6 | yes (Trouble: limit, sensor lost) |
| Hand fans back to the BIOS on stop and error. After a crash, FanGuard does it | H/FanController.cs:5 | cs-guardian | 6 | yes |
| FanGuard child, 3 s beat, kills service and restores. BIOS baseline file (PR 60) | src/ControlSpawn.FanGuard/Program.cs, S/FanGuard.cs:6 | cs-fanguard | 6 | yes ("BIOS is the backup") |
| Fan writes only on verified board | H/LhmHardwareMonitor.cs:6 | cs-guardian | 6 | yes (Setup) |
| Shutdown deadline 20 s, SCM stop budget 25 s | S/ShutdownWatchdog.cs:3, S/WindowsServiceHosting.cs:11 | cs-guardian | 6 | no |
| Warn about ASUS fan services, missing PawnIO, not admin | S/HealthModule.cs:10, H/AsusServiceCheck.cs:5 | cs-guardian, cs-core | 6 | no |

## 3. Case lighting

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| OpenRGB client (TCP 6742, protocol 0 to 3, zone resize) | L/OpenRgbClient.cs:8 | plugins/openrgb | 4 | yes (Plugins) |
| Start bundled OpenRGB, path limited to Program Files or service folder | S/OpenRgbProcess.cs:5, S/OpenRgbLocation.cs:10 | installer: OpenRGB's own service, optional. Then drop the start code | 4 | yes (Setup) |
| 60 fps loop, idle pacing, per device frame rate (GPU 6, RAM 30, board 60) | S/ServiceRuntime.cs:295, S/DeviceFramePacer.cs:12, S/LightingPace.cs | cs-core, cs-lighting | 4 | no |
| Static | L/SpatialEffects.cs:269 | cs-lighting | 4 | yes (Solid) |
| Breathing | L/SpatialEffects.cs:272 | cs-lighting | 4 | yes |
| Strobing | L/SpatialEffects.cs:273 | cs-lighting | 4 | no |
| ColorCycle | L/SpatialEffects.cs:274 | cs-lighting | 4 | no |
| RainbowWave ("Rainbow"). GradientFlow is the same code: drop the tile, map saved settings to Rainbow | L/SpatialEffects.cs:275 | cs-lighting | 4 | no |
| Aurora | L/SpatialEffects.cs:276 | cs-lighting | 4 | yes |
| Comet | L/SpatialEffects.cs:278 | cs-lighting | 4 | yes |
| Fire | L/SpatialEffects.cs:282 | cs-lighting | 4 | no |
| OceanRipple | L/SpatialEffects.cs:283 | cs-lighting | 4 | no |
| Plasma | L/SpatialEffects.cs:286 | cs-lighting | 4 | no |
| Scanner | L/SpatialEffects.cs:287 | cs-lighting | 4 | no |
| Rain | L/SpatialEffects.cs:291 | cs-lighting | 4 | yes |
| Heartbeat (can beat with CPU) | L/SpatialEffects.cs:294 | cs-lighting | 4 | no |
| Candle | L/SpatialEffects.cs:300 | cs-lighting | 4 | no |
| StarryNight / Sparkle | L/SpatialEffects.cs:301 | cs-lighting | 4 | no |
| LoadMeters | L/SpatialEffects.cs:304 | cs-lighting | 4 | no |
| Smart / TemperatureFlow | L/SpatialEffects.cs:311 | cs-lighting | 4 | yes (Heat) |
| Music / AudioSpectrum (WASAPI loopback) | L/SpatialEffects.cs:314, L/WindowsCapture.cs:10 | cs-lighting, capture in cs-app | 4 | no |
| Adaptive / ScreenAmbient (desktop duplication) | L/SpatialEffects.cs:317, L/WindowsCapture.cs:10 | cs-lighting, capture in cs-app | 4 | yes (Edit a scene, "Follow the screen") |
| Off and Custom (black base) | L/SpatialEffects.cs:268 | cs-lighting | 4 | no |
| Palette stops (2 to 6), direction, size, speed, comet count | L/SpatialEffects.cs:6, V/Lighting/LightingWorkspace.cs:18 | cs-app, cs-lighting | 3, 4 | yes (colour, speed only) |
| Brightness and any colour | V/Lighting/LightingViewModel.cs:13 | cs-app | 3 | yes |
| Effect library grouped Simple, Motion, Nature, Reactive | V/Lighting/EffectTile.cs:19 | cs-app | 3 | yes ("More effects") |
| Case map: default fan places, rings, header defaults | L/SpatialEffects.cs:33 | cs-scene-file (reads the files), cs-scene3d (draws), cs-model | 3, 4 | yes (3D PC) |
| Arrange parts: drag, rotate, flip, reset | V/Lighting/DeviceStudio.cs:58 | cs-app, cs-scene3d | 3 | no |
| Per part: follow, own look, sensor, off | V/Lighting/LightingViewModel.cs:11, S/CommandProcessor.cs:404 | cs-app, cs-core | 3, 4 | yes (part pick) |
| Device sync on/off ("Applies to") | S/CommandProcessor.cs:421 | cs-core | 4 | no |
| Paint single LEDs: brush, fill, gradient, eyedropper, eraser, range, layers | V/Lighting/LedEditor.cs:14, L/LedLayers.cs:8 | cs-app, cs-lighting | 3, 4 | yes (Paint single lights; no layers, range or eyedropper) |
| Saved LED layouts | A/Services/LedPresetStore.cs:6 | cs-app, cs-core | 3, 4 | yes ("Save as scene") |
| Set up ARGB headers: LED count, light max, identify, calculator | V/Lighting/CaseLightingSetup.cs:11, S/CommandProcessor.cs:239 | cs-app, cs-core | 3, 4 | yes (Setup lights; no calculator) |
| ASRock zone renames | V/Lighting/DeviceStudio.cs:207 | plugins/openrgb, only for that exact card | 4 | no |
| Sensor lighting: 22 sources + each fan, 5 styles, ranges, auto learn, smoothing, alert | L/SensorLighting.cs:9, V/Lighting/SensorBindingPanel.cs:26 | cs-app, cs-lighting | 3, 4 | yes (fewer sources and styles) |
| Event flashes: fan failsafe, poor signal, ping spike, notification, scene change | L/EventEffects.cs:6, A/Controls/EventOptionsPanel.cs:10 | cs-core | 4 | yes (rules) |
| Save current lighting into a scene | S/CommandProcessor.cs:217 | cs-core | 4 | yes |

## 4. Lamps

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| Yeelight LAN control (port 55443), rate limit 60 per min | L/YeelightClient.cs:8, S/ServiceRuntime.cs:557 | plugins/yeelight | 1 | yes (plugin) |
| Yeelight discovery (SSDP) | L/YeelightDiscovery.cs:7 | plugins/yeelight | 1 | yes (Add device) |
| miio token control of lamps | L/MiioLampClient.cs:8 | plugins/mihome | 2 | yes |
| Find lamps, remove lamp, set token | S/CommandProcessor.cs:130, :260, :283 | cs-app, plugins, cs-core | 3, 4 | yes (Add, Remove) |
| On, off, brightness, colour | V/Lamp/LampTileViewModel.cs:7 | plugins, cs-app | 1, 2, 3 | yes |
| White mode, kelvin 1700 to 6500, Warm/Neutral/Daylight | V/Lamp/LampTileViewModel.cs:15, L/LampWhite.cs:10 | plugins, cs-app, cs-model | 1, 2, 3 | no |
| Both lamps bar | V/Lamp/LampViewModel.cs:22 | cs-app | 3 | no |
| Follow PC, PC average, own colour, lighting map | L/LampSync.cs:6, S/ServiceRuntime.cs:557 | cs-core. Before that the C# service, through the plugin | 4 | yes ("Match the PC") |
| Hand off when changed in Mi Home, "Take over" | L/LampHandoff.cs:7, V/Lamp/LampTileViewModel.cs:16 | cs-core (who's in control). Before that the C# service | 4 | yes |
| Remember lamps left on/off across restart | S/LampMemory.cs:9 | cs-core | 4 | no |
| Keep-alive poll 5 s, retry 30 s | S/ServiceRuntime.cs:557 | plugins/yeelight, plugins/mihome | 1, 2 | no |
| Moods: Read, Relax, Movie, Night light, Party | V/Lamp/LampViewModel.cs:30 | cs-app | 3 | no |
| Sensor colour on a lamp | S/ServiceRuntime.cs:557 | cs-core | 4 | no |
| Lamp rename | S/CommandProcessor.cs:143 | cs-core | 4 | no |

## 5. Air fryer

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| Offline MIoT specs maf02 and maf10a | L/Specs, L/MiotClient.cs:7 | plugins/mihome | 2 | no (invisible) |
| Read only at start, poll 5 s, full read 30 s, offline handling | S/ApplianceController.cs:10, S/ApplianceModule.cs:4 | plugins/mihome | 2 | yes |
| Start needs confirm (30 s one use code), verified app only | S/CommandProcessor.cs:175, S/PipeServer.cs:107 | cs-core. Before that the C# service | 4 | yes |
| Write allow list, 500 ms rate limit | S/ApplianceController.cs:10 | plugins/mihome, cs-core | 2, 4 | no |
| Time and temperature, change while cooking | V/AirFryer/AppliancesWorkspace.cs:120 | cs-app, plugins/mihome | 3, 2 | yes |
| Pause, resume, stop | S/CommandProcessor.cs:184 | cs-app, plugins/mihome | 3, 2 | yes |
| Presets Fries, Wings, Vegetables, Fish, Reheat, Pastry | V/AirFryer/AppliancesViewModel.cs:9 | cs-app | 3 | yes |
| Own presets: save and remove | V/AirFryer/AppliancesViewModel.cs:25 | cs-app | 3 | yes |
| Timer ring and time left | V/AirFryer/AppliancesWorkspace.cs:120 | cs-app | 3 | yes |
| Shake reminder and tray notice | V/AirFryer/AppliancesWorkspace.cs:47, A/Services/TrayIcon.cs:64 | cs-app | 3 | yes |
| Recent cooks (keep 20), tap to reload | S/CookingHistory.cs:11 | cs-app, cs-core | 3, 4 | yes |
| Safety card and device details | V/AirFryer/AppliancesWorkspace.cs:96 | cs-app | 3 | yes (safety text) |
| Lights flash when done | S/ApplianceModule.cs:4 | cs-core (rule) | 4 | yes (Rules, lamp blink) |
| Cancel cooking from tray | A/Services/TrayIcon.cs:69 | cs-app | 3 | no |

## 6. Router and internet

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| ZLT X17M read only client, 4 allowed commands, one session | R/RouterClient.cs:13 | plugins/zlt | 2 | yes |
| Accept router's own certificate only for router host | R/RouterClient.cs:13 | plugins/zlt (host permission) | 2 | no |
| Poll 2 s, device list every 60 s | S/RouterModule.cs:10, S/RouterPolling.cs:6 | plugins/zlt | 2 | no |
| Score, bars, verdict sentence, band | R/Ratings.cs:14 | plugins/zlt | 2 | yes |
| RSRP, SINR, RSRQ, RSSI for 4G and 5G, history, trend | V/Modem/ModemViewModel.cs:13 | plugins/zlt, cs-app | 2, 3 | yes (Internet, details) |
| Cell and neighbour info, model, uptime, monthly data | S/RouterPolling.cs (RouterProjection), R/Scanner.cs | plugins/zlt, cs-app | 2, 3 | yes (band, month, uptime; no neighbours) |
| Ping 1.1.1.1, chart, spike count | R/PingMonitor.cs:23, V/Modem/ModemViewModel.cs:20 | cs-core (not a router feature) | 4 | yes |
| Speed test (speed.cloudflare.com) | R/SpeedTest.cs:12, S/CommandProcessor.cs:113 | cs-core. The ZLT plugin has no internet | 4 | yes |
| Connected devices list | S/RouterPolling.cs:6 | plugins/zlt, cs-app | 2, 3 | yes (count) |
| Copy diagnostics | V/Modem/ModemViewModel.cs:59 | cs-app, cs | 3 | yes ("Copy for support") |
| Router password entry and saved session | S/CommandProcessor.cs:293, R/CredentialStore.cs:12 | cs-app, core secrets | 3, 2 | yes (Add a device) |
| Router on/off and host setting | V/Settings/Settings.xaml | plugin settings | 2 | no |

## 7. Devices

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| Discovery every 60 s (miio, Yeelight, RGB, fan headers, router) | S/DeviceDiscovery.cs:9, S/DiscoveryModule.cs:5 | plugins, cs-core | 1, 2, 4 | yes |
| One device list, merge by id and MAC, offline after 150 s | C/DeviceRegistry.cs:6 | cs-model, cs-core | 4 | yes |
| Rename, dismiss, set up | S/CommandProcessor.cs:143 to 167 | cs-app, cs-core | 3, 4 | yes (name) |
| New device banner and tray notice | V/Devices/DevicesWorkspace.cs:60, A/Services/TrayIcon.cs:57 | cs-app | 3 | no |
| Xiaomi account sign in with region (cloud token fetch) | L/XiaomiTokenProvider.cs:10, V/Devices/AddDevicePanel.cs:19 | plugins/mihome, with the internet permission. In the browser if spike C5 passes. The WPF app does it until then | 4 | yes (Add a device) |
| Paste token, checked on the device | S/RegistryCommands.cs:56 | plugins/mihome | 2 | yes |
| Import token file (JSON, CSV, text) | L/TokenImport.cs:10, V/Devices/TokenImportPanel.cs:18 | plugins/mihome | 2 | no |
| Auto join new RGB, notify new, flash on cooking done | S/CommandProcessor.cs:173 | cs-core | 4 | no |

## 8. Scenes, rules and automations

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| 6 default scenes: Gaming, Work, Night, Movie, Focus, Away | S/Settings.cs:72 | cs-model | 4 | yes (4 of 6 shown; all six must show) |
| Apply scene (lights, fans, lamps) | S/CommandProcessor.cs:462 | cs-core | 4 | yes |
| New and edit scene (name, effect, colour, brightness, fans, lamps) | V/Scenes/ScenesViewModel.cs:46, S/CommandProcessor.cs:440 | cs-app, cs-core | 3, 4 | yes (Edit a scene) |
| Game running (store folders + extra games), PC lock, night hours; priority lock, game, night. New: rules as a sentence | S/AutomationEngine.cs:17, S/CommandProcessor.Automations.cs:45 | cs-core | 4 | yes |
| Restore previous state after automation; a hand change keeps your choice. New: "go back when it ends", Give back | S/CommandProcessor.Automations.cs:11, :81 | cs-core (who's in control) | 4 | yes |
| Pick programs to count as games | S/CommandProcessor.Automations.cs:144 | cs-app, cs-core | 3, 4 | yes (New rule) |
| App reports lock and unlock to service | A/App.xaml.cs:58 | cs-app | 3 | yes (rule "PC locks") |

## 9. App shell, tray, widgets, settings

| Feature | Where it is today | Target | Stage | Mockups |
|---|---|---|---|---|
| 11 pages, grouped sidebar | A/Navigation/Pages.cs:9 | cs-app (mockups have 6 tabs) | 3 | yes (different set) |
| Home: greeting, chips, scenes, gauges, lighting, fans, lamps, internet, fryer | V/Dashboard/Dashboard.xaml:10, V/Dashboard/DashboardViewModel.cs:10 | cs-app | 3 | yes |
| Search and command palette (today Ctrl+Space, then Ctrl+K) | A/Navigation/CommandSearch.cs:31 | cs-app | 3 | yes (Search) |
| Notification bell: hot, device offline, fryer done, newer service | A/Services/NotificationFeed.cs:6 | cs-app | 3 | yes (Alerts) |
| Read only and offline banners, service status chip | A/ViewModels/MainViewModel.cs:183, :229 | cs-app | 3 | yes (Trouble; no read-only) |
| Optimistic updates, latest value wins | A/ViewModels/PageViewModel.cs, A/Services/LatestCommandQueue.cs:6 | cs-app | 3 | no |
| Tray: open, scenes, fan mode, lights off, cancel cooking, widgets, quit | A/Services/TrayIcon.cs:16 | cs-app | 3 | yes (no "cancel cooking") |
| Single instance, close to tray, start in tray | A/App.xaml.cs:18, :32, A/Services/SingleInstance.cs:3 | cs-app | 3 | yes (keep running) |
| Start with Windows (Startup shortcut, removes old Run key) | A/Services/StartupRegistry.cs:6 | cs-app | 3 | yes |
| 11 desktop widgets: system, CPU, GPU, fans, lighting, lamp, modem, ping, network, scenes, fryer | A/Widgets/WidgetCard.cs:72, A/Widgets/WidgetLayout.cs:4 | cs-app | 3 | yes, 6 kinds: temperature, scenes, fans, lamps, internet, fryer |
| Widget look: size S/M/L, glass/solid/clear, opacity, always on top, click through, snap, lock, per monitor | A/Widgets/WidgetWindow.cs:36, A/Widgets/WidgetLayout.cs:23 | cs-app | 3 | yes (size, see-through, on top, line up) |
| Widget controls (fan mode, swatches, lamp, stop cooking), right click menu | A/Widgets/WidgetCard.cs:249 | cs-app | 3 | yes (scenes, lamps) |
| Widgets page: gallery, screen map, line up right | V/Widgets/WidgetsViewModel.cs:10, A/Widgets/DesktopWidgetHost.cs:32 | cs-app | 3 | yes |
| Celsius or Fahrenheit | A/Common/DisplayPreferences.cs | cs-app | 3 | yes |
| Accent colour | V/Settings/SettingsViewModel.cs:40 | cs-app | 3 | no |
| Reduce motion | V/Settings/SettingsViewModel.cs:29 | cs-app | 3 | yes |
| Notification switches (hot, fryer, offline, updates) | V/Settings/SettingsViewModel.cs:48 | cs-app | 3 | no (a link only) |
| "Updates" switch: only compares app and service version | A/Services/NotificationFeed.cs:15 | cs-app, signed updater (new) | 4 | yes |
| Health check list, service card, open data folder, reset preferences | V/Settings/SettingsViewModel.cs:32, :35 | cs-app | 3 | no |
| Dark "Graphite HUD" theme, Windows effects | A/Themes/ControlSpawn.xaml, A/Services/WindowEffects.cs:5 | cs-app (replaced by Night scene) | 3 | yes (new look) |
| Custom gauges and meters | A/Controls | cs-app | 3 | no |

## 10. Pipe commands (45, C/Ipc/PipeContract.cs:27 to 75)

| Group | Commands | Handled at | Target | Stage |
|---|---|---|---|---|
| Session | hello, subscribe, getState | S/PipeServer.cs:13 | cs-ipc, cs-core | 3 (protocol 1), 4 (protocol 2) |
| Devices | findDevices, dismissDevice, setupDevice, renameDevice, importTokens, addToken, setDiscoveryOptions | S/CommandProcessor.cs:124 to 173, S/RegistryCommands.cs:56 | cs-core | 4 |
| Appliance | applianceProperties, prepareApplianceStart, confirmApplianceStart, applianceAction | S/CommandProcessor.cs:175 to 191 | cs-core, plugins/mihome | 4 |
| Fans | setFanMode, setFanTuning, measureFan, setSceneFans, setFanProfile, setFanCurve | S/CommandProcessor.cs:307 to 374 | cs-core to the guardian (C# until 6). Drop setSceneFans, nothing calls it | 4 |
| Lighting | setSensorBinding, setLighting, setPartLook, setDeviceSync, setEffectParams, setLightingMap, setEventEffects, notifyLighting, saveLightingScene, setLedColors, clearLedColors, identifyZone, setAllLighting, resizeZone | S/CommandProcessor.cs:193 to 421 | cs-core, cs-lighting. Drop notifyLighting, nothing calls it | 4 |
| Lamps | setLamp, discoverLamps, removeLamp, setLampToken | S/CommandProcessor.cs:130, 260, 283, 424 | cs-core, plugins | 4 |
| Scenes and rules | applyScene, saveScene, setAutomations, setSessionLocked | S/CommandProcessor.cs:115, 440 to 465 | cs-core | 4 |
| Other | startSpeedTest, setRouterPassword, setServiceOptions | S/CommandProcessor.cs:113, 293, 299 | cs-core | 4 |

State message pushed every 1 s: history once, then only new samples (S/PipeServer.cs:45). The Rust app must read this in stage 3. In stages 1 to 3 the C# service still answers every command, and passes device work to plugins through the bridge.

## 11. Pipe security and limits

| Feature | Where | Target | Stage | Mockups |
|---|---|---|---|---|
| Pipe ACL: no network, signed in user read/write | S/PipeServer.cs:139 | cs-win, cs-ipc | 4 | no |
| Only the installed app (SHA-256 list) may send commands | S/PipeClientVerifier.cs:25 to 64 | C# service accepts the new exe too, then cs-core checks path and hash itself (spike C1) | 3, 4 | no |
| 4 connections per process, about 20 commands per s, 64 KiB line, 16 pending, hello in 5 s, 2 s write deadline | S/PipeServer.cs:13, S/PipeClientVerifier.cs:81 | cs-ipc, cs-core | 4 | no |
| Error texts hide credential details; rejects when unverified | S/CommandProcessor.cs, C/Ipc/PipeErrors.cs | cs-core | 4 | no |
| Client: 5 s request timeout, reconnect back off 0.5 to 10 s | A/Services/PipeControlSpawnClient.cs:28 | cs-app | 3 | no |

## 12. Command line flags

| Program | Flag | Where | Target | Stage |
|---|---|---|---|---|
| Service | --mock | S/Program.cs:28 | cs-core, cs-guardian | 1, 5 |
| Service | --observe (real sensors, no writes) | S/Program.cs:29 | cs-guardian | 5 |
| Service | --no-gpu-sensors | S/Program.cs:30 | cs-guardian | 5 |
| Service | --console | S/Program.cs:31 | all services | 1 |
| Service | --exit-after seconds | S/Program.cs:60 | all services | 1 |
| Service | --stop-file path | S/Program.cs:66 | all services | 1 |
| Service | --migrate-secrets | S/Program.cs:21 | drop (old per-user secrets). `cs migrate` is new | 2 |
| Service | --gpu-sensor-host pid | S/Program.cs:13 | controlspawn-gpusensors | 5 |
| FanGuard | service process id as argument | src/ControlSpawn.FanGuard/Program.cs | cs-fanguard | 6 |
| App | --mock, --tray | A/Services/LaunchOptions.cs | cs-app | 3 |
| Preview renderer | --v2, --page=, --widgets, --sensor, --lighting-mode=, --width=, --height= | tests/ControlSpawn.App.Tests/Preview/Program.cs:31 to 102 | cs-app test tool | 3 |

## 13. Files written, format, protection

| Data | Path and format | Where | Target | Stage |
|---|---|---|---|---|
| Service settings (schema 1; fans, lamps, scenes, rules, map, bindings, devices) | %ProgramData%\Control Spawn\settings.json, camelCase JSON, enums as text, .bak, .corrupt-<guid>.bak, newer schema refused, v0 to v1 migration, per section repair | S/Settings.cs:44, :174 to 253 | cs-model, `cs migrate`. Must import the old file | 4 (fans too, into guardian\fans.json) |
| Atomic write | temp file, flush, replace with .bak | C/AtomicFile.cs:11 | cs-model | 1 |
| Secrets (lamp, lamp.<id>, router credentials and session) | %ProgramData%\Control Spawn\secrets, DPAPI machine scope + 32 byte entropy.bin, SYSTEM and Admins only, no reparse points | C/SecretStore.cs:8 | core\secrets, moved by `cs migrate` | 2 |
| Old per user secrets migration | %APPDATA%\Control Spawn\lamp.json, router\*.json (CurrentUser DPAPI) | S/SecretMigration.cs:9 | drop | 2 |
| App hash list | %ProgramData%\Control Spawn\install\app-hashes.json | installer/Configure-ControlSpawn.ps1, S/PipeClientVerifier.cs:40 | installer writes hashes for the new exe | 3 |
| Fan rpm map | %ProgramData%\Control Spawn\fan-rpm.json | S/FanInsight.cs:11 | cs-guardian | 6 |
| Cook history | %ProgramData%\Control Spawn\cooks.json | S/CookingHistory.cs:11 | cs-core | 4 |
| Lamps left state | %ProgramData%\Control Spawn\lamps-left.json | S/LampMemory.cs:9 | cs-core | 4 |
| Service logs | %ProgramData%\Control Spawn\logs\controlspawn-yyyy-MM-dd.jsonl, 7 days, 10 MB; errors to Windows Event Log | S/RollingLogProvider.cs:8 | all services, one file each | 1 |
| BIOS fan baseline (PR 60) and the "we wrote this boot" mark (PR 61) | %ProgramData%\Control Spawn\fans\fan-baseline.json and fans-written.json, SYSTEM and Admins only | PR 60, PR 61 | cs-guardian, cs-fanguard: same file, format and mark | 6 |
| App settings | %APPDATA%\Control Spawn\settings.json | A/Services/SettingsStore.cs | cs-app, import | 3 |
| Widget layout | %APPDATA%\Control Spawn\widgets.json | A/Widgets/WidgetLayout.cs:235 | cs-app, import | 3 |
| LED layouts | %APPDATA%\Control Spawn\led-presets.json | A/Services/LedPresetStore.cs:6 | cs-app, import | 3 |
| App crash log | %LOCALAPPDATA%\Control Spawn\app.log, 1 MB rotate | A/Services/CrashLog.cs:11 | cs-app | 3 |
| Mock data | <exe folder>\mock-logs, settings in memory | S/Program.cs | cs-core | 1 |

## 14. Installer, build, CI, scripts

| Feature | Where | Target | Stage | Mockups |
|---|---|---|---|---|
| Inno Setup, Windows 11 desktop x64, admin, VC++ runtime warning | installer/ControlSpawn.iss | installer, built unsigned in CI | 0 | no |
| Offer to stop and disable ASUS/Corsair services, restore on uninstall | installer/ControlSpawn.iss, Configure-ControlSpawn.ps1 | installer | kept | no |
| Service register (auto start, restart 5/15/60 s), graceful stop only | installer/Configure-ControlSpawn.ps1 | installer: two services, `previous` folder, Go back | 1 | no |
| Data folder ACL (users read only), OpenRGB path written into settings | installer/Configure-ControlSpawn.ps1 | installer: permissions per folder, no reset | 1 | no |
| PawnIO 2.2.0 install with hash check, reboot code 3010 | installer/Configure-ControlSpawn.ps1, build/dependencies.json | installer | kept | no |
| Tray at sign in task; uninstall option to delete settings | installer/ControlSpawn.iss | installer | 3 | no |
| Move Prism 1.0.0 to 1.0.2 installs, data, logs, registry | installer/Configure-ControlSpawn.ps1 | drop | 1 | no |
| Publish: self contained, app/ and service/ folders, pinned downloads, optional code signing, package manifest | build/publish.ps1 | build script for cargo | 0 to 7 | no |
| Package check | scripts/package-check.ps1 | CI | 0 | no |
| CI: windows-latest, Debug build and test | .github/workflows/ci.yml | CI, on windows-2025 | 0 | no |
| Manual service install/uninstall | scripts/install-service.ps1, uninstall-service.ps1 | cs | 4 | no |
| Live hardware tests (try-live, observe, fan, rgb, effects, lamp/router, GPU flicker) | scripts/*.ps1 | live test scripts, gates in [fans.md](fans.md#live-tests-on-the-owners-pc) | 0, 5, 6 | no |
| First run setup wizard | none today | cs-app (new): readings and light setup, then the guided fan test | 3, 6 | yes |
| Plugins pages, permissions, crash limits, updates | none today | cs-core, cs-app (new) | 4 | yes |
| Export and restore of settings | V/Settings/Settings.xaml:97 (buttons are disabled) | cs-core, cs-app (new) | 4 | no |
| Plugins loaded from a folder | none today | cs-core, cs-app (new) | after 4 | yes (button) |

## Not in the mockups yet

Each needs a design, or a decision to drop it, before its stage closes.

- Case arrange tools, the full effect list, palette, direction, size and comet count.
- LED layers, range and eyedropper; LED count calculator for headers.
- Lamp white in kelvin, both lamps bar, moods.
- Neighbour cells, list of connected devices.
- Import token file, new device banner, dismiss a device.
- Read-only banner, diagnostics, service health, open data folder, reset preferences, accent colour, notification switches.
- Five of the eleven widgets, widget lock and click through, "cancel cooking" in the tray.
- Fan extras: wait time, copy curve, quieter, cooler, flatten, rename, empty headers.
- Backup and restore. BIOS tip and conflict page (stay in the installer).

## Dropped

Unused old code doesn't move to Rust:

| Item | Evidence |
|---|---|
| Old renderer `EffectEngine` | L/EffectEngine.cs:9; only tests create it |
| `LampFactory`, `LampConnection`, `LampDpapiProtector` | L/LampFactory.cs:12, :58; only tests use the factory. `LampTokenStore` in the same file is used |
| `LightingComposition` | L/Mocks.cs:50; only tests |
| Yeelight colour flow and music mode | L/YeelightClient.cs:69, :118; only tests call them |
| Second Rainbow tile, "Gradient flow" | L/SpatialEffects.cs:275; same code as Rainbow |
| Router spike analysis (`SpikeSampler`, `SpikeEvidence`, `Spikes`) | R/SpikeSampler.cs:76; only tests |
| `CopyText`, `ToneHz`; ping sweep and reverse DNS in DeviceTracker | R/Scanner.cs:347, :383; only tests |
| `RouterDeviceTraffic` | R/DeviceTracker.cs:19, :208; switched off |
| `WidgetContent` and `DesktopPreview` views | A/Views/WidgetContent.xaml, V/Widgets/DesktopPreview.xaml; no app code creates them |
| `NumberTicker`, `RadialGauge`, `ArcSpeedometer`, `ThermalBar`, `SegmentedCapsule`, `HeatGrid`, `SensorThreshold` | A/Controls; no app use |
| App settings `SceneAutoGame`, `SceneAutoNight`, `SceneAutoLock`, `LastPage` | A/Services/SettingsStore.cs:19 to 21, :27; the real switches are in the service |
| "LED layout references" on scene cards | V/Scenes/ScenesViewModel.cs:39; saves a name that nothing applies |
| `setSceneFans`, `notifyLighting` commands | No caller in the app |
| Prism migration | installer/Configure-ControlSpawn.ps1, S/SecretMigration.cs:9 |
| `docs/router-reference` Python | Reference copy, not built. Stays in docs, not ported |

Kept although only tests use it today: `Scanner.BestTracker` (R/Scanner.cs:273). The "Find a better spot" screen needs it.

Faults not to copy:
- The app knows only four scenes (A/Models/SceneCatalog.cs), so tray, search and widgets miss Focus and Away. In 2.0 all six show everywhere.
- **Lamps drop out for 30 s after one bad answer** (read in the code, not proven to be the cause). A late answer to an earlier try, or a bulb saying no, counts as "offline" (L/MiioLampClient.cs:95, :101, S/ServiceRuntime.cs:729). In Rust: skip answers with the wrong number and keep listening until the time is up, ask again once after a "no", and look for a lost lamp after 2, 5, 10, then 30 s. Only silence makes a lamp offline.
- **Mi Home lamps get up to 120 commands a minute** (L/LampSync.cs:21). The Yeelight way stays under 60. In Rust both stay under 60, polls included, until a test on a real bulb shows that more is fine. Stage 2 counts dropouts for a week with a lamp following the PC, and a week with its own colour.
- Fan speeds read as 0 until a restart when ASUS' fan service was just switched off (`docs/HARDWARE.md`). Say "Restart to see fan speeds", never 0 rpm.
- The router code starts `arp` by its bare name as SYSTEM (R/Devices.cs:95). Use the Windows call, with no outside program.
- "Measure fan speeds" in search only opens the Fans page (A/ViewModels/MainViewModel.cs:271). From stage 6 it opens the fan test.

## Counts

- Pipe commands: 45.
- Lighting effect values: 26 (Off, Custom, 19 distinct looks, 5 second names).

| Test project | Test methods (Fact + Theory) | InlineData rows |
|---|---|---|
| App.Tests | 128 (120 + 8) | 34 |
| Hardware.Tests | 41 (32 + 9) | 40 |
| Lighting.Tests | 88 (70 + 18) | 71 |
| Router.Tests | 68 (68 + 0) | 0 |
| Service.Tests | 146 (130 + 16) | 50 |
| Total | 471 | 195 |

Counted from source, not run. Theories also use MemberData, so the run total differs (CLAUDE.md says about 508).

| Project (src) | C# files | C# lines | XAML lines |
|---|---|---|---|
| App | 95 | 14,498 | 2,240 |
| Core | 12 | 677 | 0 |
| FanGuard | 1 | 56 | 0 |
| Hardware | 11 | 1,059 | 0 |
| Lighting | 23 | 2,372 | 0 |
| Router | 14 | 3,844 | 0 |
| Service | 43 | 4,264 | 0 |
| Total | 199 | 26,770 | 2,240 |

Tests: App 2,402, preview tool 341, Hardware 710, Lighting 1,239, Router 1,220, Service 2,797 (8,709 lines).
