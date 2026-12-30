using ControlSpawn.Core;

namespace ControlSpawn.Hardware;

public interface IFanControlPort
{
    IReadOnlyList<int> Headers { get; }
    void SetSoftware(int header, float percent);
    void SetDefault(int header);
}
public sealed class FanSafety
{
    public int ConsecutiveFailures { get; private set; }
    /// <summary>Why the last check sent the fans to full speed, in words; null when all is well.</summary>
    public string? Reason { get; private set; }
    public bool Observe(HardwareSnapshot snapshot, bool requiredSensorsPresent = true)
    {
        ConsecutiveFailures = snapshot.Success && requiredSensorsPresent ? 0 : Math.Min(3, ConsecutiveFailures + 1);
        var hot = snapshot.Sensors.FirstOrDefault(s =>
            (s.Category is SensorCategory.Cpu or SensorCategory.Gpu) && s.Kind == "Temperature" && s.Value >= LimitFor(s));
        Reason = hot is not null ? $"{hot.Name} reached {hot.Value:0} °C" : ConsecutiveFailures >= 3 ? "Temperature sensors stopped answering" : null;
        return Reason is not null;
    }

    // GPU hotspot and memory junction normally run past 90 °C under gaming load on an RX 9070 XT,
    // so they get their own limit instead of forcing every fan to 100% during games.
    private static double LimitFor(SensorReading s) =>
        s.Category == SensorCategory.Gpu &&
        (s.Name.Contains("Hot Spot", StringComparison.OrdinalIgnoreCase) ||
         s.Name.Contains("Hotspot", StringComparison.OrdinalIgnoreCase) ||
         s.Name.Contains("Junction", StringComparison.OrdinalIgnoreCase))
            ? 105 : 90;
}
public sealed class FanController : IFanController
{
    private readonly IFanControlPort port;
    private readonly object gate = new();
    private readonly FanSafety safety = new();
    private readonly Dictionary<int, FanCurveEngine> engines = new();
    private readonly Dictionary<int, FanSettings> settings = new();
    private readonly Dictionary<int, double> overrides = new();
    private readonly HashSet<int> driven = new();
    private bool disposed;
    private volatile bool forcedExitRestoreStarted;
    public FanController(IFanControlPort port)
    {
        this.port = port;
        AppDomain.CurrentDomain.ProcessExit += OnExit;
        AppDomain.CurrentDomain.UnhandledException += OnUnhandled;
    }
    public void Configure(int header, FanSettings value)
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            if (header == 7) throw new InvalidOperationException("The AIO pump is fixed at 100%.");
            if (!port.Headers.Contains(header)) throw new ArgumentOutOfRangeException(nameof(header));
            settings[header] = value;
        }
    }
    /// <summary>Gives a header back to the BIOS and stops driving it, until it is configured again.</summary>
    public void Release(int header)
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            settings.Remove(header); engines.Remove(header); overrides.Remove(header);
            if (driven.Remove(header)) port.SetDefault(header);
        }
    }
    /// <summary>Headers given software speeds since the last hand-back.</summary>
    public IReadOnlyCollection<int> Driven { get { lock (gate) return driven.ToArray(); } }
    public void Apply(HardwareSnapshot snapshot, TimeSpan elapsed)
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(disposed, this);
            var headers = port.Headers.ToArray();
            bool valid = snapshot.Temperature(SensorCategory.Cpu).HasValue &&
                settings.Values.All(s => FanCurveEngine.SelectTemperature(snapshot, s.Source).HasValue);
            bool emergency = safety.Observe(snapshot, valid);
            try
            {
                foreach (int header in headers)
                {
                    // Only headers the user set up. The same board can be wired differently elsewhere, and an unknown
                    // header may hold a pump or the CPU fan: the BIOS keeps it. The pump header is only ever set to 100%.
                    if (header != 7 && !settings.ContainsKey(header)) continue;
                    if (!engines.TryGetValue(header, out var engine)) engines[header] = engine = new();
                    var config = settings.GetValueOrDefault(header) ?? new(FanCurveEngine.Preset(FanMode.Standard));
                    double? temp = FanCurveEngine.SelectTemperature(snapshot, config.Source);
                    double percent = header == 7 || emergency || temp is null || !snapshot.Success
                        ? engine.ForceFull() : engine.Evaluate(temp.Value, config, elapsed);
                    // Measuring holds one fan at a fixed duty only while readings are healthy.
                    if (snapshot.Success && !emergency && temp is not null && header != 7 && overrides.TryGetValue(header, out var held)) percent = held;
                    driven.Add(header);
                    port.SetSoftware(header, (float)percent);
                }
            }
            catch { RestoreDefaults(); throw; }
        }
    }
    /// <summary>The curve's target and the averaged temperature it read on the last tick.</summary>
    public (double? Target, double? Following) Status(int header)
    {
        lock (gate) return engines.TryGetValue(header, out var engine) ? (engine.Target, engine.Following) : (null, null);
    }
    /// <summary>The lowest duty a hold may set: Measure's last step. Holds skip the curve minimum, so nothing may hold a fan stopped.</summary>
    public const double MinimumHold = 15;
    /// <summary>Holds a fan at a fixed duty (null releases it). The pump can't be held and safety full speed still applies.</summary>
    public void Hold(int header, double? percent)
    {
        lock (gate)
        {
            if (header == 7) throw new InvalidOperationException("The AIO pump is fixed at 100%.");
            if (percent is { } p && !double.IsFinite(p)) throw new ArgumentOutOfRangeException(nameof(percent));
            if (percent is { } held) overrides[header] = Math.Clamp(held, MinimumHold, 100); else overrides.Remove(header);
        }
    }
    public void RestoreDefaults()
    {
        lock (gate) RestoreHeaders(logFailures: true);
    }
    private void RestoreHeaders(bool logFailures)
    {
        driven.Clear();
        // Attempt every control even when one fails. Cleanup must never hide the original exception.
        foreach (int header in port.Headers.ToArray())
        {
            try { port.SetDefault(header); }
            catch (Exception ex) { if (logFailures) ControlSpawnLog.Failure("fans", ex); }
        }
    }
    private void OnExit(object? sender, EventArgs e) => RestoreDefaultsOnTermination();
    private void OnUnhandled(object sender, UnhandledExceptionEventArgs e) => RestoreDefaultsOnTermination();

    internal void RestoreDefaultsOnTermination()
    {
        // Environment.Exit raises ProcessExit. The watchdog has already made its final attempt.
        if (!forcedExitRestoreStarted) RestoreBeforeExit(TimeSpan.FromMilliseconds(1500));
    }

    internal void RestoreDefaultsForForcedExit()
    {
        forcedExitRestoreStarted = true;
        RestoreBeforeExit(TimeSpan.FromSeconds(2));
    }

    private void RestoreBeforeExit(TimeSpan budget)
    {
        // The port can hang in native code or on its own lock even after we get the fan lock.
        var restore = new Thread(() =>
        {
            if (!Monitor.TryEnter(gate, 1000)) return;
            try { if (!disposed) RestoreHeaders(logFailures: false); }
            catch (Exception) { /* FanGuard handles any failure to read the headers. */ }
            finally { Monitor.Exit(gate); }
        }) { IsBackground = true, Name = "Control Spawn emergency fan restore" };
        restore.Start();
        restore.Join(budget);
    }
    public void Dispose()
    {
        lock (gate)
        {
            if (disposed) return;
            RestoreDefaults(); disposed = true;
            AppDomain.CurrentDomain.ProcessExit -= OnExit;
            AppDomain.CurrentDomain.UnhandledException -= OnUnhandled;
        }
    }
}
