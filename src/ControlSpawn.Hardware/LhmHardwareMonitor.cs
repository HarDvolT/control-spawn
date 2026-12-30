using LibreHardwareMonitor.Hardware;
using ControlSpawn.Core;

namespace ControlSpawn.Hardware;

public interface ISensorSource : IDisposable
{
    IReadOnlyList<SensorReading> Read();
    bool GpuSensorsMissing => false;
}

/// <summary>Opening LHM is explicit and occurs only on the first Read, never in a constructor.</summary>
public sealed class LhmSensorSource : ISensorSource, IFanControlPort
{
    /// <summary>
    /// GPU sensor reads share the card's I2C/ADL bus with OpenRGB's lighting writes. Set CONTROLSPAWN_NO_GPU_SENSORS=1
    /// (the service's --no-gpu-sensors flag) to skip them, e.g. to check whether reads disturb the GPU LEDs.
    /// </summary>
    public static bool GpuSensorsEnabled => Environment.GetEnvironmentVariable("CONTROLSPAWN_NO_GPU_SENSORS") != "1";
    private static readonly TimeSpan GpuReadTimeout = TimeSpan.FromMilliseconds(1500);
    private readonly object readGate = new();
    private readonly object gate = new();
    private readonly IGpuSensorClient? gpuClient;
    private Computer? computer;
    private readonly Dictionary<int, IControl> controls = new();
    private readonly Dictionary<int, int> fullTicks = new();
    private readonly FanBaselineGate baseline = new(new FanBaselineStore(), BootIdentity.Current);
    private LhmFanChipDefaults? fanChip;
    private readonly Dictionary<IHardware, DateTime> dimmReads = new();
    private readonly BoardVerification boardVerification = new();
    private volatile bool disposed;
    private volatile bool gpuSensorsMissing;
    private BackgroundSensorReader? slowReader;
    private readonly SensorStallWatch slowStalls = new();
    private DateTime lastStorageRead = DateTime.MinValue;

    /// <summary>
    /// Storage and network are read on <see cref="BackgroundSensorReader"/>, not in the round the fans wait on: a slow
    /// disk read made that round late and the fan guard ended the service (2026-12-20). Fan curves never use them.
    /// </summary>
    public static readonly TimeSpan SlowReadEvery = TimeSpan.FromSeconds(1);
    /// <summary>SMART reads on a spinning disk are the slow ones, and disk temperatures change slowly.</summary>
    public static readonly TimeSpan StorageReadEvery = TimeSpan.FromSeconds(5);
    private static readonly TimeSpan SlowReaderStopTimeout = TimeSpan.FromSeconds(2);

    internal static bool ReadInBackground(HardwareType type) => type is HardwareType.Storage or HardwareType.Network;
    public bool GpuSensorsMissing => gpuSensorsMissing;

    public LhmSensorSource() : this(GpuSensorsEnabled ? new GpuSensorClient() : null) { }
    public LhmSensorSource(IGpuSensorClient? gpuClient) => this.gpuClient = gpuClient;

    /// <summary>
    /// Each DIMM temperature read holds the SMBus and the RAM lighting waits ~200 ms for it, which showed as a step in
    /// fast RAM effects (live, 2026-11-02). DIMM temperatures change slowly, so they are read this often at most.
    /// </summary>
    public static readonly TimeSpan DimmReadEvery = TimeSpan.FromSeconds(10);
    public IReadOnlyList<int> Headers { get { lock (gate) return controls.Keys.Order().ToArray(); } }
    public IReadOnlyList<SensorReading> Read()
    {
        lock (readGate)
        {
            var readings = ReadLocal();
            if (gpuClient is not null)
            {
                IReadOnlyList<SensorReading>? gpuReadings = null;
                Stalls.Begin("Gpu", reportStuck: false);
                try { BusTurns.Gpu.Read(() => gpuReadings = gpuClient.TryRead(GpuReadTimeout)); }
                finally
                {
                    if (Stalls.End() is not null && gpuReadings is not null)
                        ControlSpawnLog.Warning("sensors", "GPU sensor read was slow.");
                }
                gpuSensorsMissing = gpuReadings is null;
                if (gpuReadings is not null) readings.AddRange(gpuReadings);
            }
            return SensorProjection.WithMemoryTotal(readings);
        }
    }

    private List<SensorReading> ReadLocal()
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            if (computer is null)
            {
                computer = new Computer { IsCpuEnabled = true, IsGpuEnabled = false, IsMemoryEnabled = true,
                    IsMotherboardEnabled = true, IsStorageEnabled = true, IsNetworkEnabled = true };
                try { computer.Open(); }
                catch
                {
                    try { computer.Close(); } finally { computer = null; }
                    throw;
                }
            }
            boardVerification.Check(() => computer.SMBios?.Board?.ProductName);
            if (slowReader is null)
            {
                slowReader = new BackgroundSensorReader("storage and network", ReadSlow, SlowReadEvery);
                slowReader.Start();
            }
            var readings = new List<SensorReading>();
            foreach (var hardware in computer.Hardware)
                if (!ReadInBackground(hardware.HardwareType)) Visit(hardware, readings, Stalls, update: true);
            readings.AddRange(slowReader.Latest);
            return readings;
        }
    }

    // Runs on the background reader's thread, never under gate, so a stuck disk cannot block fan writes either.
    private IReadOnlyList<SensorReading> ReadSlow()
    {
        var current = computer;
        if (current is null || disposed) return [];
        var now = DateTime.UtcNow;
        bool storageDue = now - lastStorageRead >= StorageReadEvery;
        if (storageDue) lastStorageRead = now;
        var readings = new List<SensorReading>();
        foreach (var hardware in current.Hardware)
        {
            if (disposed) return [];
            if (!ReadInBackground(hardware.HardwareType)) continue;
            // A storage device not due this second still reports the values of its last read.
            Visit(hardware, readings, slowStalls, update: hardware.HardwareType != HardwareType.Storage || storageDue);
        }
        return readings;
    }

    /// <summary>Which hardware a read is on, so a hang can be named before the fan guard ends the service.</summary>
    public SensorStallWatch Stalls { get; } = new();
    private void Visit(IHardware hardware, List<SensorReading> readings, SensorStallWatch stalls, bool update)
    {
        var type = hardware.HardwareType.ToString();
        if (update)
        {
            stalls.Begin(type);
            try
            {
                if (type == "Memory") ReadMemory(hardware);
                else hardware.Update();
            }
            finally
            {
                if (stalls.End() is { } slow)
                    ControlSpawnLog.Warning("sensors", ReferenceEquals(stalls, slowStalls) ? $"{slow} It is read in the background, so fan control is not affected." : slow);
            }
        }
        var category = type switch
        {
            "Cpu" => SensorCategory.Cpu,
            "Memory" => SensorCategory.Memory,
            "Motherboard" or "SuperIO" => SensorCategory.Motherboard,
            "Storage" => SensorCategory.Storage,
            "Network" => SensorCategory.Network,
            _ => SensorCategory.Other
        };
        foreach (var sensor in hardware.Sensors)
        {
            // Only a verified board's chip can be controlled; never expose GPU controls.
            if (boardVerification.Verified && type == "SuperIO" &&
                hardware.Name.Contains("NCT6701D", StringComparison.OrdinalIgnoreCase) &&
                sensor.SensorType == SensorType.Control && sensor.Control is not null && sensor.Index is >= 0 and < 7)
            {
                controls[sensor.Index + 1] = sensor.Control;
                // A library that changed leaves fanChip null: sensors still read, and no fan is ever written.
                if (fanChip is null) try { fanChip = LhmFanChipDefaults.For(hardware); } catch (TypeInitializationException e) { ControlSpawnLog.Failure("fans", e); }
            }
            readings.Add(SensorProjection.FromLhm(hardware, sensor, category));
        }
        foreach (var child in hardware.SubHardware) Visit(child, readings, stalls, update);
    }
    // Generic memory (load, used GiB) comes from Windows and updates every snapshot; DIMMs with SPD temperature sensors
    // share the SMBus with the RAM lighting, so they take a bus turn and only every DimmReadEvery.
    private void ReadMemory(IHardware hardware)
    {
        if (!hardware.Identifier.ToString().Contains("/dimm/", StringComparison.OrdinalIgnoreCase)) { hardware.Update(); return; }
        var now = DateTime.UtcNow;
        if (dimmReads.TryGetValue(hardware, out var last) && now - last < DimmReadEvery) return;
        dimmReads[hardware] = now;
        BusTurns.Smbus.Read(hardware.Update);
    }
    public void SetSoftware(int header, float percent)
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            if (!float.IsFinite(percent)) throw new ArgumentOutOfRangeException(nameof(percent));
            var control = controls[header];
            // LHM saves the "BIOS" values on its first write in this process. After a crash that is our own last speed, so
            // the values saved earlier this boot are given to it instead. No baseline, no write.
            baseline.BeforeWrite(header, fanChip ?? throw new InvalidOperationException("The fan chip is not available."));
            float value = header == 7 ? 100 : Math.Clamp(percent, 0, 100);
            control.SetSoftware(value);
            if (value >= 100) ConfirmFull(header); else fullTicks.Remove(header);
        }
    }
    public void SetDefault(int header) { lock (gate) { fullTicks.Remove(header); controls[header].SetDefault(); ConfirmDefault(header); baseline.Restored(header); } }
    /// <summary>
    /// Full speed is the safety answer (hot CPU, lost sensors, the pump), so it must not be one of LHM's silently dropped writes.
    /// LHM also skips a value it thinks it already sent, so a lost write would stay lost. Read back on the first full-speed
    /// tick and every 5 s after; write again straight to the chip when it isn't manual mode at 255.
    /// </summary>
    private void ConfirmFull(int header)
    {
        int ticks = fullTicks.GetValueOrDefault(header); fullTicks[header] = ticks + 1;
        if (ticks % 5 != 0 || fanChip is null) return;
        try { if (!FanReadback.ConfirmFull(fanChip, header - 1)) ControlSpawnLog.Warning("fans", $"Fan header {header} did not confirm full speed."); }
        catch (Exception e) { ControlSpawnLog.Failure("fans", e); }
    }
    /// <summary>LHM drops a write when the chip's bus lock is busy for 10 ms, without saying so. Read back; try once more.</summary>
    private void ConfirmDefault(int header)
    {
        // Only headers we wrote: one the BIOS still has needs nothing, and must not be forced to 100% by a lost baseline.
        if (fanChip is null || baseline.Baseline is not { } bios || !baseline.Seeded(header)) return;
        int i = header - 1;
        try
        {
            if (FanReadback.Matches(fanChip.Read(), bios, i)) return;
            fanChip.Restore(i, bios.Modes[i], bios.Duties[i]);
            if (!FanReadback.Matches(fanChip.Read(), bios, i)) ControlSpawnLog.Warning("fans", $"Fan header {header} did not go back to its BIOS setting.");
        }
        catch (Exception e) { ControlSpawnLog.Failure("fans", e); }
    }
    public void Dispose()
    {
        lock (readGate)
        {
            if (disposed) return;
            try
            {
                // Fans go back to the BIOS first, before anything that can wait on a stuck read.
                lock (gate)
                {
                    disposed = true;
                    foreach (var (header, control) in controls)
                        try { control.SetDefault(); ConfirmDefault(header); } catch (Exception ex) { ControlSpawnLog.Failure("fans", ex); }
                    baseline.Reset();
                }
                bool slowStopped = slowReader?.Stop(SlowReaderStopTimeout) ?? true;
                lock (gate)
                {
                    // Closing LHM under a read that is still running could crash the process; it is exiting anyway.
                    try { if (slowStopped) computer?.Close(); else ControlSpawnLog.Warning("sensors", "A storage or network read was still stuck at shutdown, so sensors were left open."); }
                    finally { controls.Clear(); }
                }
            }
            finally { gpuClient?.Dispose(); }
        }
    }
}

internal sealed class BoardVerification(TimeProvider? timeProvider = null)
{
    private readonly TimeProvider time = timeProvider ?? TimeProvider.System;
    private bool? result;
    private long? failedAt;
    public bool Verified => result == true;

    public void Check(Func<string?> readProduct)
    {
        // A definitive answer is cached. An exception leaves the board unverified and eligible for a later retry.
        if (result.HasValue || (failedAt is { } failure && time.GetElapsedTime(failure) < TimeSpan.FromSeconds(30))) return;
        try { result = VerifiedBoards.Allows(readProduct()); }
        catch (Exception e)
        {
            failedAt = time.GetTimestamp();
            ControlSpawnLog.Failure("sensors", e);
        }
    }
}

public static class SensorProjection
{
    public const string GpuReadError = "GPU sensors stopped answering";

    public static HardwareSnapshot ReadSnapshot(ISensorSource source)
    {
        var timestamp = DateTimeOffset.UtcNow;
        var readings = source.Read();
        return source.GpuSensorsMissing ? new(timestamp, readings, false, GpuReadError) : new(timestamp, readings);
    }

    internal static SensorReading FromLhm(IHardware hardware, ISensor sensor, SensorCategory category)
    {
        var kind = sensor.SensorType.ToString();
        return new(sensor.Identifier.ToString(), $"{hardware.Name}: {sensor.Name}", category, kind, Unit(kind),
            sensor.Value is float value && float.IsFinite(value) ? value : null);
    }

    private static string Unit(string kind) => kind switch
    {
        "Temperature" => "°C", "Load" or "Control" or "Level" => "%", "Clock" => "MHz",
        "Power" => "W", "Fan" => "rpm", "Data" => "GiB", "SmallData" => "MiB",
        "Throughput" => "B/s", "Voltage" => "V", _ => ""
    };

    public static IReadOnlyList<SensorReading> WithMemoryTotal(IReadOnlyList<SensorReading> readings)
    {
        // LHM 0.9.6 TotalMemory exposes used + available, rather than a total sensor.
        double? used = readings.FirstOrDefault(s => s.Id == "/ram/data/0")?.Value;
        double? available = readings.FirstOrDefault(s => s.Id == "/ram/data/1")?.Value;
        var result = readings.ToList();
        result.Add(new("controlspawn/ram/total", "Total Memory: Memory Total", SensorCategory.Memory, "Data", "GiB",
            used is not null && available is not null && double.IsFinite(used.Value) && double.IsFinite(available.Value) ? used + available : null));
        return result.AsReadOnly();
    }
}

public sealed class LhmHardwareMonitor(ISensorSource source) : IHardwareMonitor
{
    private readonly CancellationTokenSource stop = new();
    private Task? running;
    public event EventHandler<HardwareSnapshot>? Snapshot;
    public Task RunAsync(CancellationToken cancellationToken)
    {
        if (running is not null) throw new InvalidOperationException("Monitor already started.");
        return running = PollAsync(cancellationToken);
    }
    private async Task PollAsync(CancellationToken token)
    {
        using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, stop.Token);
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        try
        {
            do
            {
                linked.Token.ThrowIfCancellationRequested();
                HardwareSnapshot snapshot;
                try { snapshot = SensorProjection.ReadSnapshot(source); }
                catch (Exception ex) { snapshot = new(DateTimeOffset.UtcNow, Array.Empty<SensorReading>(), false, ex.Message); }
                Snapshot?.Invoke(this, snapshot);
            } while (await timer.WaitForNextTickAsync(linked.Token).ConfigureAwait(false));
        }
        catch (OperationCanceledException) when (linked.IsCancellationRequested) { }
        finally { source.Dispose(); }
    }
    public async ValueTask DisposeAsync()
    {
        stop.Cancel();
        if (running is not null) await running.ConfigureAwait(false);
        else source.Dispose();
        stop.Dispose();
    }
}

/// <summary>
/// Boards whose headers were checked on the real PC. Fan roles are still tied to header numbers (2, 6, pump on 7), so
/// another board with the same chip could have its CPU fan or pump on a header this app would slow down.
/// </summary>
public static class VerifiedBoards
{
    private static readonly string[] Products = ["ROG STRIX B850-F GAMING WIFI"];
    public static bool Allows(string? product) => product is not null && Products.Contains(product.Trim(), StringComparer.OrdinalIgnoreCase);
}

public static class FanMap
{
    public static IReadOnlyList<FanGroup> Discover(IReadOnlyList<SensorReading> readings, IReadOnlyList<int> controls)
    {
        var groups = new List<FanGroup>();
        for (int n = 1; n <= 7; n++)
        {
            // LHM identifiers carry zero-based sensor indices; sensor names can be user-edited.
            double rpm = readings.Where(s => s.Category == SensorCategory.Motherboard && s.Kind == "Fan" &&
                s.Id.EndsWith($"/fan/{n - 1}", StringComparison.Ordinal)).Select(s => s.Value ?? 0).DefaultIfEmpty().Max();
            if (n is 2 or 6 or 7 || rpm > 0)
                groups.Add(new(n, n switch { 2 => "Radiator", 6 => "Case fans", 7 => "AIO pump", _ => $"Fan header {n}" },
                    rpm, n != 7 && controls.Contains(n), n == 7));
        }
        return groups.AsReadOnly();
    }
}
