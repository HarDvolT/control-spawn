using System.Collections.Concurrent;
using System.Net.Sockets;
using ControlSpawn.Core;
using ControlSpawn.Core.Ipc;
using ControlSpawn.Hardware;
using ControlSpawn.Lighting;
using ControlSpawn.Router;

namespace ControlSpawn.Service;

/// <summary>Owns adapters; all I/O starts inside RunAsync, never in the composition constructor.</summary>
public sealed partial class ServiceRuntime : IServiceRuntime, IAsyncDisposable
{
    private readonly bool mock;
    private FanGuardKeeper? fanGuard;
    private TimeSpan sensorCycle = TimeSpan.FromSeconds(-1);
    // Sleep: the fans go to the BIOS before Windows sleeps, and stay there until sensors have read again after wake.
    private readonly object powerGate = new();
    private bool asleep;
    private volatile bool guardReady;
    /// <summary>What the Fans page says about the BIOS hand-back: from the guard's real state, never a fixed "Armed".</summary>
    private HandbackStatus Handback =>
        Observe || controls.Headers.Count == 0 ? HandbackStatus.NotNeeded
        : Volatile.Read(ref asleep) ? HandbackStatus.Asleep
        : mock || guardReady ? HandbackStatus.Armed : HandbackStatus.NotRunning;
    private TimeSpan wokeAt = TimeSpan.MinValue;
    private readonly bool enableFanGuard;
    private readonly IClock clock = new SystemClock();
    private readonly ISensorSource sensors;
    private readonly IFanControlPort controls;
    private readonly FanController fans;
    private readonly IHealthProbe healthProbe;
    private readonly ConcurrentDictionary<string, string> warnings = new();
    private readonly FakeInputs inputs = new();
    private readonly SensorLighting sensorLighting = new();
    private readonly EventEffects eventEffects = new();
    private readonly PhaseClock phases = new();
    private readonly IAudioLevels? audioLevels;
    private readonly IScreenZones? screenZones;
    public void TriggerLightingEvent(LightingEventKind kind) { eventEffects.Trigger(kind, clock.Elapsed.TotalSeconds); pace.Wake(); }
    private readonly LightingPace pace = new();
    public void ReportSecretMigrationFailure() => warnings["secrets"] = "Legacy credentials could not be migrated; run an elevated console under the original user or provision credentials through the installed app.";
    private bool pingHigh, signalPoor;
    private ReactiveFrame reactive = new();
    private readonly ReactiveSmoother smoothing = new();
    private readonly OpenRgbProcess rgbProcess = new();
    private Task? rgbLaunch;
    internal Action<string>? StartOpenRgb { get; init; }
    private readonly object stateGate = new();
    private HardwareSnapshot snapshot = new(DateTimeOffset.UtcNow, []);
    private readonly Queue<TelemetrySample> sampleHistory = new();
    private ProcessTelemetry? processTelemetry;
    internal Func<IReadOnlyList<ProcessLoad>?>? SampleProcesses { get; init; }
    private IReadOnlyList<ProcessLoad>? processLoads;
    private bool? lastThermalThrottle;
    private int thermalEpisodes;
    private DateTimeOffset? thermalObservedSince;
    private ServiceSettings settings = new();
    private IRgbBackend rgb;
    private ILampClient? lamp;

    private readonly Dictionary<string, LampState> lampStates = new();
    private readonly MiioDiscovery miioDiscovery;
    private readonly bool useMockDiscovery;
    private readonly SemaphoreSlim discoveryGate = new(1, 1);
    private IReadOnlyList<MiioDevice> discoveredLamps = [];
    private TimeSpan nextDiscovery;
    private Func<string, MiioDevice, Task>? lampResolutionHandler;
    public void SetLampResolutionHandler(Func<string, MiioDevice, Task> handler) => lampResolutionHandler = handler;
    public async Task<IReadOnlyList<MiioDevice>> DiscoverLampsAsync(CancellationToken token)
    {
        if (useMockDiscovery) return [new("192.0.2.1", 470875761, 1), new("192.0.2.2", 470124183, 1)];
        await discoveryGate.WaitAsync(token);
        try
        {
            if (clock.Elapsed >= nextDiscovery)
            {
                nextDiscovery = clock.Elapsed + TimeSpan.FromSeconds(30);
                discoveredLamps = await miioDiscovery.DiscoverAsync(token, Volatile.Read(ref settings).ConfiguredLamps.Where(l => l.DeviceId is null && l.Host is not null).Select(l => l.Host!));
            }
            return discoveredLamps;
        }
        finally { discoveryGate.Release(); }
    }
    private RouterState? routerState;
    private RgbDeviceState[] devices = [];
    private Dictionary<string, uint> rgbIndices = new();
    private bool rgbConnected, elevated, failsafe;
    private readonly FanSafety safety = new();
    private int speedRunning;
    private Task<SpeedTestResult?>? speedTask;
    private IRouterBackend? router;
    private readonly CancellationTokenSource stop = new();
    private Task? running;
    private bool disposed;
    private readonly SemaphoreSlim rgbGate = new(1, 1);
    private int lampCredentials, routerCredentials;
    private readonly ConcurrentDictionary<string, int> lampRevisions = new();
    public void LampCredentialsChanged(string id) { lampRevisions.AddOrUpdate(id, 1, (_, revision) => revision + 1); nextDeviceDiscovery = TimeSpan.Zero; }
    public void CredentialsChanged(bool lamp) { if (lamp) Interlocked.Increment(ref lampCredentials); else Interlocked.Increment(ref routerCredentials); }
    private readonly ConcurrentDictionary<string, int> lampTakeovers = new();
    public void TakeOverLamp(string id) => lampTakeovers.AddOrUpdate(id, 1, (_, count) => count + 1);
    public async Task<(uint DeviceId, string Model)> IdentifyMiioAsync(string ip, byte[] secret, CancellationToken cancellationToken)
    {
        if (mock) throw new TokenProblem("The mock service has no real devices to check a token on.");
        // The hello says something is there and which device it is; only the reply to miIO.info proves the token.
        var found = (await miioDiscovery.DiscoverAsync(cancellationToken, [ip])).FirstOrDefault(d => d.Ip == ip)
            ?? throw new TokenProblem($"Nothing answered at {ip}. Check the device is switched on and on this Wi-Fi.");
        await using var client = new MiioLampClient(new UdpMiioTransport(ip), secret, clock, found.DeviceId);
        try
        {
            var info = await client.CallAsync("miIO.info", Array.Empty<object>(), cancellationToken);
            return (found.DeviceId, info.TryGetProperty("model", out var model) ? model.GetString() ?? "" : "");
        }
        catch (Exception e) when (!cancellationToken.IsCancellationRequested && e is IOException or TimeoutException or OperationCanceledException or InvalidDataException or System.Security.Cryptography.CryptographicException or System.Text.Json.JsonException)
        { throw new TokenProblem($"The device at {ip} answered but didn't accept this token. Check it's the token for this device."); }
    }
    private readonly LampMemory lampMemory;
    // Often enough that a white set on the phone sticks within seconds; one small UDP read per bulb.
    private static readonly TimeSpan LampPoll = TimeSpan.FromSeconds(5);
    private static bool SameLook(LampConfiguration a, LampConfiguration b) => a.On == b.On && a.Brightness == b.Brightness && a.Color == b.Color && a.Follow == b.Follow && a.Kelvin == b.Kelvin;

    public async Task<RgbDeviceState> ResizeZoneAsync(string device, int zone, int size, CancellationToken cancellationToken)
    {
        if (Observe) throw new InvalidOperationException("Observe mode cannot resize zones.");
        await rgbGate.WaitAsync(cancellationToken);
        try
        {
            RgbDeviceState current;
            lock (stateGate) current = devices.First(d => d.Id == device);
            if (!rgbConnected) throw new InvalidOperationException("OpenRGB is disconnected.");
            if (mock)
            {
                var zones = current.Zones!.ToArray(); int first = 0;
                zones[zone] = zones[zone] with { LedCount = size };
                for (int i = 0; i < zones.Length; i++) { zones[i] = zones[i] with { FirstLed = first }; first += zones[i].LedCount; }
                current = current with { LedCount = first, Zones = zones };
            }
            else
            {
                var client = (OpenRgbClient)rgb; var index = rgbIndices[device];
                await client.ResizeZoneAsync(index, zone, size, cancellationToken);
                await client.RefreshAsync(cancellationToken);
                await client.SetDirectModeAsync(index, cancellationToken);
                current = LedLayers.Project(device, client.Controllers[(int)index]);
            }
            lock (stateGate) devices = devices.Select(d => d.Id == device ? current : d).ToArray();
            return current;
        }
        finally { rgbGate.Release(); }
    }

    /// <summary>Observe mode: real sensors, but no fan, RGB or lamp writes (fans stay on the BIOS curves).</summary>
    public bool Observe { get; init; }

    public ServiceRuntime(bool mock, bool observe = false)
        : this(mock, HardwareComposition.Create(mock ? ["--mock"] : []), observe) { Observe = observe; enableFanGuard = !mock && !observe; }

    private ServiceRuntime(bool mock, (ISensorSource Sensors, IFanControlPort Controls, IServiceQuery Services) hardware, bool observe)
        : this(mock, hardware.Sensors, observe ? new ObservingFanControlPort(hardware.Controls) : hardware.Controls,
            mock ? new FakeHealthProbe() : new WindowsHealthProbe(),
            mock ? new FakeRgbBackend() : new OpenRgbClient(new TcpConnectionFactory()),
            mock ? new FakeLampClient() : null, mock ? new FakeRouterBackend() : null) { }

    public ServiceRuntime(bool mock, ISensorSource sensors, IFanControlPort controls, IHealthProbe healthProbe,
        IRgbBackend rgb, ILampClient? lamp, IRouterBackend? router, IAudioLevels? audioLevels = null, IScreenZones? screenZones = null, MiioDiscovery? miioDiscovery = null, IClock? clock = null,
        YeelightDiscovery? yeelightDiscovery = null, Func<DeviceState, CancellationToken, Task<IMiotClient>>? miotFactory = null)
    {
        this.mock = mock;
        this.miotFactory = miotFactory ?? (mock ? (_, _) => Task.FromException<IMiotClient>(new IOException("Mock appliance transport unavailable.")) : CreateMiotAsync);
        appliances = new(this.miotFactory, clock, mock || miotFactory is not null ? null : CookingHistory.DefaultPath);
        this.yeelightDiscovery = yeelightDiscovery ?? new(new UdpDiscoveryTransport());
        useMockYeelight = mock && yeelightDiscovery is null; allowMetadata = !mock || miotFactory is not null;
        this.miioDiscovery = miioDiscovery ?? new(new UdpMiioDiscoveryTransport());
        useMockDiscovery = mock && miioDiscovery is null;
        if (clock is not null) this.clock = clock;
        this.audioLevels = audioLevels ?? (!mock && OperatingSystem.IsWindows() ? new WasapiLoopback() : null);
        this.screenZones = screenZones ?? (!mock && OperatingSystem.IsWindows() ? new DesktopDuplication() : null);
        this.sensors = sensors; this.controls = controls; fans = new(controls); LoadFanRpm();
        this.healthProbe = healthProbe; this.rgb = rgb; this.lamp = lamp; this.router = router;
        lampMemory = new(mock ? null : LampMemory.DefaultPath);
        if (mock)
        {
            rgbConnected = true;
            devices = [new("0", "Mock AURA", "Motherboard", true, true, 12), new("1", "Mock Vengeance", "RAM", true, true, 16)];
            rgbIndices = new() { ["0"] = 0, ["1"] = 1 };
        }
    }

    private readonly System.Collections.Concurrent.ConcurrentDictionary<string, (int Zone, int Size, TimeSpan Until)> identification = new();
    public void EndIdentification(string device) => identification.TryRemove(device, out _);
    public void IdentifyZone(string device, int zone, int size) { identification[device] = (zone, size, clock.Elapsed + TimeSpan.FromSeconds(30)); pace.Wake(); }
    private void ModuleHealth(string name, bool healthy)
    {
        if (healthy) warnings.TryRemove("module:" + name, out _);
        else warnings["module:" + name] = name + " module failed; retrying.";
    }

    public Task ApplyAsync(ServiceSettings value, CancellationToken cancellationToken)
    { cancellationToken.ThrowIfCancellationRequested(); Volatile.Write(ref settings, value); pace.Wake(); CheckOpenRgbPath(value); return Task.CompletedTask; }

    /// <summary>Zones whose saved size OpenRGB no longer has. Only these get resized: every resize re-initialises the controller.</summary>
    public static IReadOnlyList<(int Zone, int Size)> ForgottenZones(RgbDeviceState device, IReadOnlyDictionary<string, Dictionary<int, int>> saved)
    {
        if (device.Zones is not { } zones || !saved.TryGetValue(device.Id, out var sizes)) return Array.Empty<(int, int)>();
        return sizes.Where(s => s.Key < zones.Count && s.Value >= zones[s.Key].MinLeds && s.Value <= zones[s.Key].MaxLeds && zones[s.Key].LedCount != s.Value)
            .Select(s => (s.Key, s.Value)).ToArray();
    }
    private string? warnedOpenRgbPath;
    /// <summary>
    /// A path saved before the folder rule stays in the settings untouched; it just isn't started, and the owner is told
    /// (top bar and log) so they can move OpenRGB. Logged once per path.
    /// </summary>
    private bool CheckOpenRgbPath(ServiceSettings value)
    {
        if (!value.LaunchOpenRgb || value.OpenRgbPath is not { } path || OpenRgbLocation.IsAllowed(path))
        { warnings.TryRemove("openrgb-path", out _); warnedOpenRgbPath = null; return value.LaunchOpenRgb && value.OpenRgbPath is not null; }
        warnings["openrgb-path"] = OpenRgbLocation.Warning(path);
        if (warnedOpenRgbPath != path) { warnedOpenRgbPath = path; ControlSpawnLog.Warning("rgb", OpenRgbLocation.Warning(path)); }
        return false;
    }

    public StateMessage GetState(ServiceSettings value) => BuildState(value, history: true);

    /// <summary>
    /// The state without the hour of history, for the lighting and lamp loops. Copying 3,600 samples up to 30 times a
    /// second churned enough memory that garbage collection stalled the lighting loop for ~290 ms at a time (live
    /// frame log, 2026-11-02): fast effects visibly stepped.
    /// </summary>
    private StateMessage LightState(ServiceSettings value) => BuildState(value, history: false);

    private StateMessage BuildState(ServiceSettings value, bool history)
    {
        // Copy the shared fields under the lock and assemble outside it: assembling takes up to ~290 ms, and the lighting
        // loop takes this lock every frame to read the device list, so holding it made fast effects step (live, 2026-11-02).
        RgbDeviceState[] rgbDevices; Dictionary<string, LampState> liveLamps; HardwareSnapshot sensors; RouterState? router;
        bool isElevated, isFailsafe; IReadOnlyList<ProcessLoad>? processes; TelemetrySample[] samples; int? episodes; DateTimeOffset? observedSince;
        lock (stateGate)
        {
            rgbDevices = devices; liveLamps = new(lampStates); sensors = snapshot; router = routerState; isElevated = elevated; isFailsafe = failsafe;
            processes = processLoads; samples = history ? sampleHistory.ToArray() : []; episodes = thermalObservedSince is null ? null : thermalEpisodes; observedSince = thermalObservedSince;
        }
        var synced = rgbDevices.Select(d => d with { Synced = value.SyncedDevices.GetValueOrDefault(d.Id, value.Discovery.AutoJoinNewRgb),
            CustomColors = value.LedLayers.TryGetValue(d.Id, out var layer) && layer.Custom is not null ? LedLayers.Resize(layer.Custom, d.LedCount, false) : null,
            OverlayColors = value.LedLayers.TryGetValue(d.Id, out var over) && over.Overlay is not null ? LedLayers.Resize(over.Overlay, d.LedCount, true) : null,
            CustomEnabled = value.LedLayers.GetValueOrDefault(d.Id)?.CustomEnabled == true }).ToArray();
        // The app's top bar shows the first warning, and a stopped pump outranks everything else.
        var health = new ServiceHealth(mock, isElevated, warnings.Values.OrderBy(w => w == PumpWarning ? 0 : 1).ThenBy(w => w, StringComparer.Ordinal).ToArray(), isFailsafe,
            typeof(ServiceRuntime).Assembly.GetName().Version?.ToString(), lastFailsafe, lastFailsafeReason, Handback);
        var lamps = value.ConfiguredLamps.Select(c => (liveLamps.TryGetValue(c.Id, out var liveLamp) ? (liveLamp.HandedOff ? liveLamp with { Follow = c.Follow, Name = c.Name } : liveLamp with { On = c.On, Brightness = c.Brightness, Follow = c.Follow, Color = c.Color, Kelvin = c.Follow == "own" ? c.Kelvin : null, Name = c.Name }) : null) ?? new LampState("yeelink.light.color5", false, c.On, c.Brightness, c.Color, c.Follow, "not configured", c.Id, c.Name, c.DeviceId, c.LastHost ?? c.Host)).ToArray();
        var state = StateAssembler.Assemble(sensors, value, controls.Headers, synced, lamps.FirstOrDefault(), router, health) with { Lamps = lamps, History = samples };
        state = state with { Fans = WithInsight(state.Fans), FanRpm = new Dictionary<int, FanRpmMap>(fanRpm) };
        state = state with { System = state.System with { TopProcesses = processes, UptimeSeconds = mock ? null : Environment.TickCount64 / 1000d,
            ThrottlingEvents = episodes, ThrottlingObservedSince = observedSince } };
        var frame = FrameInputs();
        static string Hex(RgbColor? color) { var c = color ?? RgbColor.Black; return $"#{c.R:X2}{c.G:X2}{c.B:X2}"; }
        return DeviceNames.Apply(state with { Appliances = appliances.States, Lighting = state.Lighting with { PartLooks = value.PartLooks, IdentifyingZones = identification.Where(p => clock.Elapsed < p.Value.Until).Select(p => new ZoneIdentification(p.Key, p.Value.Zone, p.Value.Size, p.Value.Size == 0 ? 0 : (int)(clock.Elapsed.TotalSeconds * 6) % p.Value.Size + 1)).ToArray(), BindingReadings = sensorLighting.Readings(value.Bindings), Inputs = new(frame.Audio?.ToArray() ?? [], frame.Beat,
            Hex(frame.ScreenLeft), Hex(frame.ScreenCentre), Hex(frame.ScreenRight)) } }, value.Devices, value.Discovery);
    }

    public Task RunAsync(CancellationToken cancellationToken)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (running is not null) throw new InvalidOperationException("Runtime already started.");
        return running = RunCoreAsync(cancellationToken);
    }

    private async Task RunCoreAsync(CancellationToken cancellationToken)
    {
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, stop.Token);
        ConsoleCancelEventHandler cancel = (_, e) => { e.Cancel = true; RestoreDefaults(); linked.Cancel(); };
        Console.CancelKeyPress += cancel;
        using var power = mock ? null : PowerEvents.Register(OnSuspend, OnResume);
        List<IControlSpawnModule> modules = [new SensorModule(this), new FanModule(this), new RgbModule(this), new LampModule(this), new RouterModule(this),
            new HealthModule(this), new CaptureModule(this, true), new CaptureModule(this, false), new DiscoveryModule(this), new ApplianceModule(this)];
        if (!mock)
        {
            processTelemetry = new(ok => ModuleHealth("process-telemetry", ok), SampleProcesses);
            modules.Add(processTelemetry);
        }
        // Sensor reads may block in native code. Start each module independently of the others.
        foreach (var module in modules) module.Start(linked.Token, background: !mock);
        var loops = modules.Select(module => module.Completion).ToArray();
        try
        {
            var first = await Task.WhenAny(loops);
            await first;
        }
        catch (OperationCanceledException) when (linked.IsCancellationRequested) { }
        finally
        {
            linked.Cancel(); stop.Cancel(); RestoreDefaults();

            try
            {
                try { await Task.WhenAll(modules.Select(module => module.StopAsync())); } catch (OperationCanceledException) when (linked.IsCancellationRequested) { }
            }
            finally
            {
                RestoreDefaults(); fanGuard?.Dispose(); fanGuard = null;
                Console.CancelKeyPress -= cancel;
            }
        }
    }

    private async Task LightingAsync(CancellationToken token)
    {
        if (Observe) { warnings["observe"] = "Observe mode: fans, RGB and lamp are not controlled."; await Task.Delay(Timeout.Infinite, token); }
        TimeSpan reconnect = TimeSpan.Zero, nextRefresh = TimeSpan.Zero, nextOfflineLog = TimeSpan.Zero;
        using var steadyTicks = mock ? null : new TimerResolution();
        var pacer = new DeviceFramePacer();
        // Frame timing per device, written to the console every 10 s: what the hardware actually receives.
        var stats = new Dictionary<string, (int Frames, double MaxGapMs, double MaxWriteMs, TimeSpan Last)>();
        var tickGap = 0d; var renderMax = 0d; var lastTick = TimeSpan.Zero; var statsDue = TimeSpan.FromSeconds(10); int gcs = GC.CollectionCount(2);
        var directModes = new HashSet<string>();
        var frames = new FrameGuard();
        static (RgbDeviceState[] Devices, Dictionary<string, uint> Indices) Identify(OpenRgbClient client)
        {
            var identities = new Dictionary<string, int>(); var indices = new Dictionary<string, uint>();
            var found = client.Controllers.Select((d, i) =>
            {
                var metadata = string.Join("|", d.Type, d.Vendor, d.Name, d.Serial, d.Location);
                var digest = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(metadata)))[..24];
                int occurrence = identities.GetValueOrDefault(digest); identities[digest] = occurrence + 1;
                string identity = $"rgb:{digest}:{occurrence}";
                indices[identity] = (uint)i;
                return LedLayers.Project(identity, d);
            }).ToArray();
            return (found, indices);
        }
        static async Task<bool> RestoreZoneSizesAsync(OpenRgbClient client, RgbDeviceState[] found, Dictionary<string, uint> indices, ServiceSettings value, CancellationToken token)
        {
            bool resized = false;
            foreach (var d in found)
                foreach (var (zone, size) in ForgottenZones(d, value.ZoneSizes))
                {
                    await client.ResizeZoneAsync(indices[d.Id], zone, size, token);
                    await client.RefreshAsync(token);
                    resized = true;
                }
            return resized;
        }
        // 60 ticks a second: at full speed a rainbow moves far enough between 30 fps frames to show steps (live, 2026-11-02).
        // The pacer still holds the RAM and GPU buses to their own slower rates.
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1d / 60));
        ServiceSettings? shown = null;
        async Task<bool> NextTickAsync()
        {
            if (pace.Idle) { steadyTicks?.Hold(false); await pace.WaitIdleAsync(token); return true; }
            steadyTicks?.Hold(true); return await timer.WaitForNextTickAsync(token);
        }
        do
        {
            var value = Volatile.Read(ref settings);
            await rgbGate.WaitAsync(token);
            try
            {
                if (!mock && !rgbConnected && clock.Elapsed >= reconnect)
                {
                    if (rgbLaunch is { IsCompleted: false }) continue;
                    if (rgbLaunch is { } launch)
                    {
                        rgbLaunch = null;
                        await launch;
                    }
                    else if (CheckOpenRgbPath(value))
                    {
                        var path = value.OpenRgbPath!;
                        rgbLaunch = Task.Run(() =>
                        {
                            var current = Volatile.Read(ref settings);
                            if (!token.IsCancellationRequested && current.LaunchOpenRgb && current.OpenRgbPath == path)
                                (StartOpenRgb ?? rgbProcess.Start)(path);
                        }, token);
                        continue; // Release rgbGate and let a later tick connect once the launch has finished.
                    }
                    var client = (OpenRgbClient)rgb;
                    using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token); timeout.CancelAfter(TimeSpan.FromSeconds(2));
                    await client.ConnectAsync(cancellationToken: timeout.Token);
                    directModes.Clear();
                    var (discovered, indices) = Identify(client);
                    await RestoreZoneSizesAsync(client, discovered, indices, value, timeout.Token);
                    discovered = discovered.Select(d => LedLayers.Project(d.Id, client.Controllers[(int)indices[d.Id]])).ToArray();
                    foreach (var d in discovered.Where(d => value.SyncedDevices.GetValueOrDefault(d.Id, value.Discovery.AutoJoinNewRgb))) { await client.SetDirectModeAsync(indices[d.Id], timeout.Token); directModes.Add(d.Id); }
                    lock (stateGate) { devices = discovered; rgbIndices = indices; }
                    pacer.Reset();
                    rgbConnected = true;
                }
                if (!rgbConnected) continue;
                // OpenRGB announces "device list updated" for many reasons. Re-read the list in place instead of
                // dropping the connection: a full reconnect re-initialises every controller, which blanked a RAM
                // stick and flashed the board's ROG logo every 5 s in the live test (2026-10-29).
                if (!mock && rgb is OpenRgbClient live && live.DeviceListInvalidated)
                {
                    if (clock.Elapsed < nextRefresh) continue;
                    nextRefresh = clock.Elapsed + TimeSpan.FromSeconds(1);
                    using var refreshTimeout = CancellationTokenSource.CreateLinkedTokenSource(token); refreshTimeout.CancelAfter(TimeSpan.FromSeconds(2));
                    await live.RefreshAsync(refreshTimeout.Token);
                    var (found, idx) = Identify(live);
                    // A service-started OpenRGB answers while it is still detecting, so the board can arrive after the connect above.
                    if (await RestoreZoneSizesAsync(live, found, idx, value, refreshTimeout.Token)) (found, idx) = Identify(live);
                    RgbDeviceState[] before; lock (stateGate) before = devices;
                    foreach (var added in found.Where(f => before.All(b => b.Id != f.Id) && value.SyncedDevices.GetValueOrDefault(f.Id, value.Discovery.AutoJoinNewRgb)))
                    { await live.SetDirectModeAsync(idx[added.Id], refreshTimeout.Token); directModes.Add(added.Id); }
                    lock (stateGate) { devices = found; rgbIndices = idx; }
                    pacer.Reset();
                    continue;
                }
                RgbDeviceState[] current; lock (stateGate) current = devices;
                // One 2 s write deadline per tick, made when the first write needs it: a linked source with a timer per
                // device per frame was ~300 allocations a second for writes that take a few ms.
                CancellationTokenSource? tickTimeout = null;
                CancellationToken WriteDeadline() { if (tickTimeout is null) { tickTimeout = CancellationTokenSource.CreateLinkedTokenSource(token); tickTimeout.CancelAfter(TimeSpan.FromSeconds(2)); } return tickTimeout.Token; }
                try {
                var tickAt = clock.Elapsed; if (lastTick != TimeSpan.Zero) tickGap = Math.Max(tickGap, (tickAt - lastTick).TotalMilliseconds); lastTick = tickAt;
                if (tickAt >= statsDue)
                {
                    statsDue = tickAt + TimeSpan.FromSeconds(10);
                    Console.WriteLine($"[frames] tick gap max {tickGap:0} ms, render max {renderMax:0.0} ms, gen2 GCs {GC.CollectionCount(2) - gcs}, idle {pace.TakeIdleTime().TotalSeconds * 10:0}% | " + string.Join(" | ", current.Where(d => stats.ContainsKey(d.Id)).Select(d =>
                        { var s = stats[d.Id]; return $"{d.Kind} {d.LedCount} LEDs: {s.Frames / 10.0:0.#} fps, gap max {s.MaxGapMs:0} ms, write max {s.MaxWriteMs:0.0} ms"; })));
                    tickGap = 0; renderMax = 0; gcs = GC.CollectionCount(2); foreach (var key in stats.Keys.ToArray()) stats[key] = (0, 0, 0, stats[key].Last);
                }
                // Settings written without ApplyAsync (some commands store them directly) still count as a change.
                bool moving = !ReferenceEquals(value, shown) || (failsafe && value.Events.FanFailsafe) || identification.Values.Any(i => clock.Elapsed < i.Until);
                shown = value;
                foreach (var device in current.Where(d => identification.TryGetValue(d.Id, out var identifying) && clock.Elapsed < identifying.Until || (failsafe && value.Events.FanFailsafe) || value.Bindings.Keys.Any(k => k == d.Id || k.StartsWith(d.Id + "/", StringComparison.Ordinal)) || value.SyncedDevices.GetValueOrDefault(d.Id, value.Discovery.AutoJoinNewRgb)))
                {
                    // A device the last refresh dropped has no index yet; it rejoins after the next refresh instead of throwing.
                    if (!rgbIndices.TryGetValue(device.Id, out var index)) continue;
                    // A device switched off under "Applies to" still gets frames: Render sends it black. Skipping it left the
                    // LEDs frozen on whatever they showed last.
                    if (!mock && !directModes.Contains(device.Id))
                    { await ((OpenRgbClient)rgb).SetDirectModeAsync(index, WriteDeadline()); directModes.Add(device.Id); }
                    var now = clock.Elapsed;
                    if (!frames.TryRun(device.Id, () => RenderDevice(value, device, current, DeviceFramePacer.FrameTime(device.Kind, now.TotalSeconds)), now, out var colors)) continue;
                    renderMax = Math.Max(renderMax, (clock.Elapsed - now).TotalMilliseconds);
                    if (!moving && !(pacer.Last(device.Id) is { } onDevice && DeviceFramePacer.Identical(onDevice, colors))) moving = true;
                    if (!pacer.ShouldSend(device.Id, device.Kind, colors, now)) continue;
                    // GPU and RAM lighting share a bus with sensor reads: wait for our turn. Retried next tick.
                    if (!mock && BusTurns.ForDeviceKind(device.Kind) is { } bus && !bus.TryBeginWrite()) continue;
                    var deadline = WriteDeadline();
                    // The GPU's chip writes every zone on a full update, and each write can flash; send only the zones that changed.
                    if (!mock && device.Kind == "GPU" && rgb is OpenRgbClient zoned && pacer.Last(device.Id) is { Length: > 0 } last && last.Length == colors.Count && device.Zones is { Count: > 1 } gpuZones
                        && Enumerable.Range(0, gpuZones.Count).Where(z => gpuZones[z].LedCount > 0 && DeviceFramePacer.ZoneChanged(last, colors, gpuZones[z].FirstLed, gpuZones[z].LedCount)).ToArray() is { Length: > 0 } changed)
                    {
                        // Unchanged zones keep their last colours in the record, so a slow drift still adds up to a change.
                        var merged = last.ToArray();
                        foreach (var z in changed)
                        {
                            var zone = gpuZones[z];
                            await zoned.SetZoneColorsAsync(index, z, colors.Skip(zone.FirstLed).Take(zone.LedCount).ToArray(), deadline);
                            for (int i = zone.FirstLed; i < zone.FirstLed + zone.LedCount; i++) merged[i] = colors[i];
                        }
                        pacer.Sent(device.Id, merged, now);
                        continue;
                    }
                    var writeStart = clock.Elapsed;
                    await rgb.SetColorsAsync(index, colors, deadline);
                    pacer.Sent(device.Id, colors, now);
                    var seen = stats.GetValueOrDefault(device.Id);
                    stats[device.Id] = (seen.Frames + 1, seen.Last == TimeSpan.Zero ? 0 : Math.Max(seen.MaxGapMs, (now - seen.Last).TotalMilliseconds),
                        Math.Max(seen.MaxWriteMs, (clock.Elapsed - writeStart).TotalMilliseconds), now);
                }
                pace.Tick(moving, clock.Elapsed);
                warnings.TryRemove("rgb", out _);
                } finally { tickTimeout?.Dispose(); }
            }
            catch (InvalidOperationException) when (!token.IsCancellationRequested && rgb is OpenRgbClient { DeviceListInvalidated: true })
            {
                // The device list changed between our check and the write: refresh on the next tick, keep the connection.
            }
            catch (Exception e) when (!token.IsCancellationRequested && e is IOException or SocketException or OperationCanceledException or InvalidOperationException or ArgumentException or System.ComponentModel.Win32Exception)
            {
                rgbConnected = false; reconnect = clock.Elapsed + TimeSpan.FromSeconds(5);
                warnings["rgb"] = $"OpenRGB connection lost ({e.GetType().Name}: {e.Message}); reconnecting in 5 s.";
                if (e is SocketException { SocketErrorCode: SocketError.ConnectionRefused } || e is OperationCanceledException)
                {
                    if (clock.Elapsed >= nextOfflineLog) { Console.Error.WriteLine("[rgb] OpenRGB not reachable"); nextOfflineLog = clock.Elapsed + TimeSpan.FromMinutes(1); }
                }
                else { System.Diagnostics.Trace.TraceWarning("RGB reconnect: " + e); Console.Error.WriteLine($"[rgb] reconnect after {e.GetType().Name}: {e.Message}"); }
                lock (stateGate) devices = devices.Select(d => d with { Connected = false }).ToArray();
                await rgb.DisposeAsync(); rgb = mock ? new FakeRgbBackend() : new OpenRgbClient(new TcpConnectionFactory());
                rgbConnected = mock;
            }
            finally { rgbGate.Release(); }
        } while (await NextTickAsync());
    }

    private readonly PositionCache positionCache = new();
    private static readonly Dictionary<string, bool> NoDeviceSwitches = new();
    private IReadOnlyList<RgbColor> RenderDevice(ServiceSettings value, RgbDeviceState device, IReadOnlyList<RgbDeviceState> current, double time)
    {
        if (identification.TryGetValue(device.Id, out var identify) && clock.Elapsed < identify.Until && device.Zones is { } zones && identify.Zone < zones.Count)
        {
            var zone = zones[identify.Zone];
            var preview = Enumerable.Repeat(RgbColor.Black, device.LedCount).ToArray();
            int index = zone.LedCount == 0 ? -1 : (int)(time * 6) % zone.LedCount;
            for (int i = 0; i < zone.LedCount; i++) preview[zone.FirstLed + i] = i == index ? new RgbColor(255, 255, 255) : new RgbColor(24, 24, 24);
            return preview;
        }
        var layer = value.LedLayers.GetValueOrDefault(device.Id);
        var positions = positionCache.Get(value.Map, device, current);
        var inputs = FrameInputs();
        var rendered = value.PartLooks.TryGetValue(device.Id, out var own)
            ? SpatialEffects.Render(PhaseClock.Steady(PartScene(own)), PartParameters(own, value), phases.Time(device.Id, time, own.Speed), positions, device.Id, device.Kind, inputs)
            : SpatialEffects.Render(PhaseClock.Steady(value.Lighting.ToScene()), value.Lighting.GetParameters(), phases.Time("case", time, value.Lighting.Speed), positions, device.Id, device.Kind, inputs);
        // A board header with its own look (say the case fans breathing blue under a rainbow) renders over its own LEDs.
        for (int z = 0; z < (device.Zones?.Count ?? 0); z++)
            if (value.PartLooks.TryGetValue(SensorSources.ZoneTarget(device.Id, z), out var zoneLook))
            {
                var zone = device.Zones![z];
                var part = SpatialEffects.Render(PhaseClock.Steady(PartScene(zoneLook)), PartParameters(zoneLook, value), phases.Time(SensorSources.ZoneTarget(device.Id, z), time, zoneLook.Speed), positions, device.Id, device.Kind, inputs);
                for (int i = zone.FirstLed; i < zone.FirstLed + zone.LedCount && i < rendered.Length; i++) rendered[i] = part[i];
            }
        // A run of LEDs with its own look (the pump ring apart from the radiator fans on the same header) renders last.
        foreach (var (key, rangeLook) in value.PartLooks)
            if (SensorSources.TryRange(key, device.Id, out var first, out var count))
            {
                var part = SpatialEffects.Render(PhaseClock.Steady(PartScene(rangeLook)), PartParameters(rangeLook, value), phases.Time(key, time, rangeLook.Speed), positions, device.Id, device.Kind, inputs);
                for (int i = first; i < first + count && i < rendered.Length; i++) rendered[i] = part[i];
            }
        var colors = LedLayers.Composite(rendered, layer?.Custom, layer?.Overlay, layer?.CustomEnabled == true || value.Lighting.Effect == LightingEffect.Custom);
        IReadOnlySet<int>? alerts = null;
        // Sensor lighting needs the readings; assembling the full state for every device on every frame cost most of
        // the service's CPU and made frames late, so it is only done for sensor-driven devices, once per tick.
        if (value.Bindings.Keys.Any(k => k == device.Id || k.StartsWith(device.Id + "/", StringComparison.Ordinal)))
        {
            var sensorState = SensorState(value);
            colors = sensorLighting.Composite(device, value.Bindings, sensorState, time, colors, value.Lighting.Brightness);
            alerts = SensorLighting.AlertLeds(device, value.Bindings, sensorState);
        }
        var result = eventEffects.Composite(colors, positions, time, value.Events, alerts);
        // Parts switched off under "Applies to" (a board header such as the case fans) stay dark.
        if (value.Lighting.Parameters?.Devices is { } chosen && device.Zones is { } parts)
            for (int z = 0; z < parts.Count; z++)
                if (chosen.GetValueOrDefault(SensorSources.ZoneTarget(device.Id, z), true) == false)
                    for (int i = parts[z].FirstLed; i < parts[z].FirstLed + parts[z].LedCount && i < result.Length; i++) result[i] = RgbColor.Black;
        foreach (var (key, on) in value.Lighting.Parameters?.Devices ?? NoDeviceSwitches)
            if (!on && SensorSources.TryRange(key, device.Id, out var first, out var count))
                for (int i = first; i < first + count && i < result.Length; i++) result[i] = RgbColor.Black;
        return result;
    }
    private static Scene PartScene(PartLook look) => new("Part", look.Effect, LightingConfiguration.ParseColor(look.Color), look.Speed, look.Brightness);
    // A part keeps the case's tuning (palette, direction, size) but never its "Applies to" switches, which would blank it.
    private static EffectParameters PartParameters(PartLook look, ServiceSettings value) =>
        (value.Lighting.Effect == look.Effect ? value.Lighting.GetParameters() : new EffectParameters { Palette = Palettes.ForEffect(look.Effect) }) with { Devices = null };

    // Read by the lighting and lamp loops at once, so it is swapped as one reference.
    private sealed record CachedState(TimeSpan At, StateMessage State);
    private CachedState? sensorStateCache;
    private StateMessage SensorState(ServiceSettings value)
    {
        // Building the state can take ~250 ms (live frame log, 2026-11-02), and the lighting loop waited for it, so fast
        // effects stepped. Readings only change once a second: hand back the last state and rebuild it in the background.
        var cached = Volatile.Read(ref sensorStateCache);
        if (cached is null) { cached = new(clock.Elapsed, LightState(value)); Volatile.Write(ref sensorStateCache, cached); }
        else if (clock.Elapsed - cached.At > TimeSpan.FromMilliseconds(250) && Interlocked.CompareExchange(ref sensorStateBuilding, 1, 0) == 0)
            _ = Task.Run(() =>
            {
                try { Volatile.Write(ref sensorStateCache, new CachedState(clock.Elapsed, LightState(value))); }
                catch (Exception e) when (e is InvalidOperationException or ArgumentException) { }
                finally { Volatile.Write(ref sensorStateBuilding, 0); }
            });
        return cached.State;
    }
    private int sensorStateBuilding;

    private async Task LampWorkerAsync(string lampId, ILampClient? initial, CancellationToken token)
    {
        if (Observe) await Task.Delay(Timeout.Infinite, token);
        ILampClient? lamp = initial;
        int credentials = Volatile.Read(ref lampCredentials), revision = lampRevisions.GetValueOrDefault(lampId); string? connectedHost = null;
        SensorBinding? appliedSensorBinding = null;
        bool sensorDriving = false;
        LampConfiguration? applied = null; string transport = mock ? "mock" : "not configured";
        LampSync? sync = lamp is null ? null : new(lamp, clock);
        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(50));
        var nextConfigWrite = TimeSpan.Zero;
        var retry = TimeSpan.Zero;
        var nextPoll = TimeSpan.Zero;
        // A bulb set from Mi Home is handed off until the user changes it here (see LampHandoff).
        var stored = lampMemory.Get(lampId);
        var handoff = new LampHandoff(stored?.Reading); bool leftMoving = stored?.Moving == true, fresh = true;
        int takenOver = lampTakeovers.GetValueOrDefault(lampId); LampConfiguration? handedOffConfig = null;
        try
        {
            do
            {
                var value = Volatile.Read(ref settings); var config = value.ConfiguredLamps.FirstOrDefault(c => c.Id == lampId);
                // Removed, or renamed to its resolved id: the lamp module stops this worker and starts one under the new
                // id within half a second. Returning here instead counted as "module ended unexpectedly" and backed off.
                if (config is null) { await Task.Delay(Timeout.Infinite, token); return; }
                try
                {
                    if (credentials != Volatile.Read(ref lampCredentials) || revision != lampRevisions.GetValueOrDefault(lampId) || (applied is not null && config.DeviceId != applied.DeviceId))
                    {
                        if (lamp is not null) await lamp.DisposeAsync();
                        lamp = null; applied = null; retry = TimeSpan.Zero;
                        credentials = Volatile.Read(ref lampCredentials); revision = lampRevisions.GetValueOrDefault(lampId);
                    }
                    if (lamp is null && clock.Elapsed >= retry)
                    {
                        fresh = true;
                        if (mock) { lamp = new FakeLampClient(); transport = "mock"; sync = new(lamp, clock); }
                        else if (config.Transport == "yeelight" && config.Host is { } lanHost)
                        {
                            var client = new YeelightClient(new TcpConnectionFactory(), clock, new TcpMusicListener());
                            try { await client.ConnectAsync(lanHost, 55443, token); lamp = client; }
                            catch { await client.DisposeAsync(); throw; }
                            transport = "yeelight"; connectedHost = lanHost; sync = new(lamp, clock);
                        }
                        else
                        {
                            var found = await DiscoverLampsAsync(token);
                            var resolved = config.DeviceId is { } did ? found.FirstOrDefault(d => d.DeviceId == did) : found.FirstOrDefault(d => d.Ip == config.Host);
                            if (resolved is null) throw new IOException("Lamp not discovered.");
                            if (lampResolutionHandler is not null && (config.DeviceId is null || config.LastHost != resolved.Ip))
                            {
                                await lampResolutionHandler(config.Id, resolved);
                                // A first resolution gives the lamp its real id (handled above on the next tick); one the
                                // handler declined is retried like an offline lamp rather than ending the worker.
                                if (config.DeviceId is null) { retry = clock.Elapsed + TimeSpan.FromSeconds(30); continue; }
                            }
                            var store = new LampTokenStore();
                            var secret = config.DeviceId is { } key ? store.Load(key) : store.Load();
                            if (secret is null) throw new IOException("Lamp token missing.");
                            try { lamp = new MiioLampClient(new UdpMiioTransport(resolved.Ip), secret, clock, resolved.DeviceId); }
                            finally { System.Security.Cryptography.CryptographicOperations.ZeroMemory(secret); }
                            connectedHost = resolved.Ip; transport = "miio";
                            if (lamp is MiioLampClient identified)
                            {
                                var info = await identified.CallAsync("miIO.info", Array.Empty<object>(), token);
                                string model = info.TryGetProperty("model", out var m) ? m.GetString() ?? "" : "";
                                if (!model.StartsWith("yeelink.light.", StringComparison.Ordinal))
                                {
                                    if (observationsHandler is not null)
                                    {
                                        var now = DateTimeOffset.UtcNow; var spec = MiotSpec.Load(model);
                                        await observationsHandler([new(config.Id, model.Contains(".fryer.", StringComparison.Ordinal) ? DeviceKind.Appliance : DeviceKind.NetworkDevice,
                                            model.Length > 0 ? model : config.Name, "miio", now, now, spec is null ? DeviceStatus.Unsupported : DeviceStatus.Ready, [],
                                            Model: model, DeviceId: resolved.DeviceId, Ip: resolved.Ip, Configured: true)], []);
                                    }
                                    throw new IOException("Discovered device is not a supported lamp.");
                                }
                            }
                            sync = new(lamp, clock);
                        }
                    }
                    if (lamp is null) continue;
                    if (mock) connectedHost = config.Host;
                    var currentSensorBinding = value.Bindings.GetValueOrDefault(lampId);
                    bool driveSensor = currentSensorBinding is not null && SensorSources.Read(SensorState(value), currentSensorBinding.Source).HasValue;
                    bool moving = config.On && (config.Follow != "own" || driveSensor);
                    var reader = lamp as MiioLampClient;
                    int takeover = lampTakeovers.GetValueOrDefault(lampId);
                    // "Take over" on the tile, or any change to this lamp made here, ends a hand-off; everything is written again.
                    if (handoff.HandedOff && (takeover != takenOver || !SameLook(config, handedOffConfig!))) { handoff.TakeOver(); applied = null; }
                    takenOver = takeover;
                    if (fresh && reader is not null)
                    {
                        // Read before writing: a bulb that changed since Control Spawn last drove it is left as it is.
                        if (await reader.ReadAsync(token) is { } first && handoff.Observe(first, moving || leftMoving))
                        { handedOffConfig = config; ControlSpawnLog.Warning("lamps", $"{config.Name} was set outside Control Spawn; leaving it alone."); }
                        nextPoll = clock.Elapsed + LampPoll;
                    }
                    fresh = false; leftMoving = false;
                    if (!handoff.HandedOff && (config != applied || appliedSensorBinding != currentSensorBinding || sensorDriving != driveSensor) && clock.Elapsed >= nextConfigWrite)
                    {
                        nextConfigWrite = clock.Elapsed + TimeSpan.FromMilliseconds(lamp is MiioLampClient ? 500 : 100);
                        if (applied?.On != config.On) await lamp.SetPowerAsync(config.On, token);
                        if (lamp is MiioLampClient m)
                        { if (applied?.Brightness != config.Brightness) await m.SetBrightnessAsync(config.Brightness, token); }
                        if (lamp is YeelightClient y)
                        { if (applied?.Brightness != config.Brightness) await y.SetBrightnessAsync(config.Brightness, token); }
                        if (config.Follow == "own" && (applied?.Color != config.Color || applied?.Follow != "own" || applied?.Kelvin != config.Kelvin))
                        {
                            var own = LightingConfiguration.ParseColor(config.Color);
                            // A white goes out as a colour temperature, as Mi Home sends it: the bulb's white LEDs give
                            // several times the light of a white mixed from red, green and blue.
                            var white = config.Kelvin ?? LampWhite.Kelvin(own);
                            if (white is { } k && lamp is MiioLampClient whiteMiio) await whiteMiio.SetColorTemperatureAsync(k, token);
                            else if (white is { } yk && lamp is YeelightClient whiteYeelight) await whiteYeelight.SetColorTemperatureAsync(yk, token);
                            else await lamp.SetColorAsync(own, token);
                        }
                        if (reader is not null && await reader.ReadAsync(token) is { } after) { handoff.Wrote(after); lampMemory.Remember(lampId, after, moving); }
                        applied = config; appliedSensorBinding = currentSensorBinding; sensorDriving = driveSensor;
                    }
                    if (!handoff.HandedOff && moving)
                    {
                        RgbDeviceState[] current; lock (stateGate) current = devices;
                        double time = clock.Elapsed.TotalSeconds;
                        IReadOnlyList<RgbColor> colors;
                        if (config.Follow == "own") colors = [LightingConfiguration.ParseColor(config.Color)];
                        else if (config.Follow is "pc" or "map")
                        {
                            MapPoint[] point = [value.Map.Lamps?.GetValueOrDefault(lampId) ?? config.MapPoint ?? CaseMap.LampPoint(value.Map, current, lampId, value.ConfiguredLamps.ToList().FindIndex(l => l.Id == lampId))];
                            var rendered = SpatialEffects.Render(PhaseClock.Steady(value.Lighting.ToScene()), value.Lighting.GetParameters(), phases.Time("case", time, value.Lighting.Speed), point, kind: "strip", input: FrameInputs());
                            colors = eventEffects.Composite(rendered, point, time, value.Events);
                        }
                        else colors = current.Where(d => value.SyncedDevices.GetValueOrDefault(d.Id, value.Discovery.AutoJoinNewRgb) && value.Lighting.Parameters?.Devices?.GetValueOrDefault(d.Id, true) != false)
                            .SelectMany(d => RenderDevice(value, d, current, time)).ToArray();
                        if (value.Bindings.ContainsKey(lampId))
                        {
                            var sensorDevice = new RgbDeviceState(lampId, config.Name, "Lamp", true, true, 1);
                            var sensorState = SensorState(value);
                            IReadOnlyList<RgbColor> normal = [colors.Count > 0 ? new RgbColor((byte)colors.Average(c => c.R), (byte)colors.Average(c => c.G), (byte)colors.Average(c => c.B)) : RgbColor.Black];
                            colors = sensorLighting.Composite(sensorDevice, value.Bindings, sensorState, time, normal, value.Lighting.Brightness);
                            colors = eventEffects.Composite(colors, [new(0.5, 0.5)], time, value.Events, SensorLighting.AlertLeds(sensorDevice, value.Bindings, sensorState));
                        }
                        await sync!.PushAsync(colors, LampColorSelection.Average, cancellationToken: token);
                    }
                    // Also the keep-alive: a bulb that stopped answering throws here and shows as offline.
                    if (reader is not null && clock.Elapsed >= nextPoll)
                    {
                        if (await reader.ReadAsync(token) is { } now)
                        {
                            if (handoff.Observe(now, moving)) { handedOffConfig = config; ControlSpawnLog.Warning("lamps", $"{config.Name} was set outside Control Spawn; leaving it alone."); }
                            else if (!handoff.HandedOff) lampMemory.Remember(lampId, now, moving);
                        }
                        nextPoll = clock.Elapsed + LampPoll;
                    }
                    warnings.TryRemove(lampId, out _);
                    // Handed off, the tile shows what the bulb really shows, so a change made there starts from it.
                    lock (stateGate) lampStates[lampId] = handoff is { HandedOff: true, Current: { } shown }
                        ? new("yeelink.light.color5", true, shown.On, shown.Brightness, shown.Hex, config.Follow, transport, config.Id, config.Name, config.DeviceId, connectedHost, Kelvin: shown.IsWhite ? shown.Kelvin : null, HandedOff: true)
                        : new("yeelink.light.color5", true, config.On, config.Brightness, config.Follow != "own" && sync?.LastColor is { } live ? $"#{live.R:X2}{live.G:X2}{live.B:X2}" : config.Color, config.Follow, transport, config.Id, config.Name, config.DeviceId, connectedHost);
                }
                // Any failure of one lamp (a garbled reply throws Format or Argument errors too) means "offline, retry in
                // 30 s". Errors outside the old list ended the worker into the module's back-off instead.
                catch (Exception e) when (!token.IsCancellationRequested)
                {
                    if (e is not (IOException or SocketException or OperationCanceledException)) ControlSpawnLog.Failure("lamps", e);
                    // A lamp switched off at the wall is normal and only shows as offline; a token problem needs the user, so it stays a warning.
                    bool tokenProblem = e is System.Security.Cryptography.CryptographicException or UnauthorizedAccessException or KeyNotFoundException;
                    if (tokenProblem) warnings[lampId] = $"{config.Name}: the lamp rejected its token. Import it again on the Devices page.";
                    else warnings.TryRemove(lampId, out _);
                    lock (stateGate) lampStates[lampId] = new("yeelink.light.color5", false, config.On, config.Brightness, config.Color, config.Follow, transport, config.Id, config.Name, config.DeviceId, connectedHost,
                        tokenProblem ? "Token rejected" : "Switched off or out of Wi-Fi range");
                    if (lamp is not null) await lamp.DisposeAsync(); lamp = null; applied = null;
                    retry = clock.Elapsed + TimeSpan.FromSeconds(30);
                }
            } while (await timer.WaitForNextTickAsync(token));
        }
        finally { if (lamp is not null) await lamp.DisposeAsync(); }
    }

    private ReactiveFrame FrameInputs() => smoothing.Sample(Volatile.Read(ref reactive), clock.Elapsed.TotalSeconds) with {
        Audio = audioLevels?.Bands ?? new[] { inputs.Level }, Beat = audioLevels?.Beat ?? 0,
        ScreenLeft = screenZones?.Left ?? inputs.Average, ScreenCentre = screenZones?.Centre ?? inputs.Average,
        ScreenRight = screenZones?.Right ?? inputs.Average };

    public Task<SpeedTestResult?> StartSpeedTestAsync(CancellationToken cancellationToken)
    {
        if (router is null) throw new InvalidOperationException("Router monitoring is not configured.");
        if (Interlocked.CompareExchange(ref speedRunning, 1, 0) != 0) throw new InvalidOperationException("Speed test already running.");
        // Owned by the service lifetime, not by an individual pipe client.
        speedTask = RunSpeedAsync(router, stop.Token);
        return speedTask.WaitAsync(cancellationToken);
    }
    private async Task<SpeedTestResult?> RunSpeedAsync(IRouterBackend backend, CancellationToken token)
    {
        try
        {
            var result = await backend.TestSpeedAsync(token);
            warnings.TryRemove("speed", out _);
            return result;
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { return null; }
        catch (Exception e) when (e is SpeedTestError or IOException)
        { warnings["speed"] = "Speed test failed."; throw; }
        finally { Interlocked.Exchange(ref speedRunning, 0); }
    }
    public void RestoreDefaults() => fans.RestoreDefaults();

    /// <summary>Windows is about to sleep: give the fans to the BIOS and tell FanGuard not to time out while we are away.</summary>
    internal void OnSuspend()
    {
        lock (powerGate)
        {
            if (asleep) return;
            asleep = true;
            RestoreDefaults();
            fanGuard?.Pause();
        }
        ControlSpawnLog.Warning("fans", "The PC is going to sleep, so the fans are back on BIOS control.");
    }

    internal void OnResume()
    {
        lock (powerGate) { if (!asleep) return; asleep = false; wokeAt = clock.Elapsed; }
    }
    internal void RestoreDefaultsForForcedExit() => fans.RestoreDefaultsForForcedExit();
    public async ValueTask DisposeAsync()
    {
        if (disposed) return;
        disposed = true;
        stop.Cancel(); RestoreDefaults();
        if (running is not null)
        {
            try { await running; }
            catch (Exception e) { ControlSpawnLog.Failure("runtime", e); }
        }
        if (speedTask is not null)
        {
            try { await speedTask; } catch (Exception e) { ControlSpawnLog.Failure("runtime", e); }
        }
        fans.Dispose(); sensors.Dispose();
        await appliances.DisposeAsync();
        await rgb.DisposeAsync(); if (lamp is not null) await lamp.DisposeAsync();
        router?.Dispose(); rgbProcess.Dispose(); stop.Dispose();
    }
}
