using LibreHardwareMonitor.Hardware;

namespace ControlSpawn.Hardware;

/// <summary>What a crash handback did, for the guard's log.</summary>
public sealed record FanHandback(bool HadBaseline, IReadOnlyList<int> Unconfirmed, string Detail)
{
    public bool Confirmed => HadBaseline && Unconfirmed.Count == 0;
}

/// <summary>
/// Crash-only BIOS handoff in the guard process. LHM's SetDefault only writes values its own process saved, and this
/// process saved none, so it is first given the baseline the service saved this boot (see <see cref="FanBaselineGate"/>).
/// No baseline this boot means the service never wrote a fan, so the BIOS still has them. Motherboard controls only: Control Spawn never writes GPU fans, and GPU
/// driver calls are what crashed the service, so opening the GPU here could fail or crash the handoff itself.
/// The real hardware path is never called by tests or mock/observe modes; tests use the internal seam below.
/// </summary>
public static class LhmFanReset
{
    private static readonly TimeSpan RetryDelay = TimeSpan.FromMilliseconds(500);

    public static FanHandback RestoreAll()
    {
        var boot = BootIdentity.Current();
        var store = new FanBaselineStore();
        // Settings lost after the service wrote: 100% rather than whatever speed it left.
        var baseline = store.Load(boot) ?? (store.WroteThisBoot(boot) ? FanBaseline.FullSpeed(boot) : null);
        var result = RestoreAll(() => new ComputerAdapter(new Computer { IsMotherboardEnabled = true }), Thread.Sleep, baseline);
        // Logged so a live test can tell whether sleep or Fast Startup changed which boot this counts as.
        return result with { Detail = $"{result.Detail} (boot {boot.Id?.ToString(System.Globalization.CultureInfo.InvariantCulture) ?? "id unknown"}, started {boot.StartedAt:u})" };
    }

    /// <summary>
    /// At service start: if fans were written earlier this boot and both the service and FanGuard died (End process tree, a
    /// crash during an update), the chip may still hold our last speed. Null when nothing was written this boot.
    /// </summary>
    public static FanHandback? RestoreLeftover()
    {
        var store = new FanBaselineStore(); var boot = BootIdentity.Current();
        return store.Load(boot) is null && !store.WroteThisBoot(boot) ? null : RestoreAll();
    }

    internal static FanHandback RestoreAll(Func<IFanResetComputer> create, Action<TimeSpan> wait, FanBaseline? baseline)
    {
        var result = baseline is null ? new FanHandback(false, [], "No fan settings were saved this boot, so the BIOS still has the fans.")
            : new FanHandback(true, [.. Enumerable.Range(1, FanBaseline.Headers)], "No NCT6701D fan chip was found.");
        IFanResetComputer? computer = create();
        try
        {
            try { computer.Open(); }
            catch (Exception)
            {
                // One fresh attempt: a driver can refuse the first open while it is still shutting down.
                Close(computer);
                computer = null;
                wait(RetryDelay);
                computer = create();
                computer.Open(); // A second failure propagates to FanGuard, which logs it.
            }
            foreach (var hardware in computer.Hardware) Reset(hardware, baseline, wait, ref result);
        }
        finally { if (computer is not null) Close(computer); }
        return result;
    }
    private static void Close(IFanResetComputer computer)
    {
        try { computer.Close(); } catch (Exception) { /* A failed close must not hide an earlier failure or skip resets. */ }
    }
    private static void Reset(IFanResetHardware hardware, FanBaseline? baseline, Action<TimeSpan> wait, ref FanHandback result)
    {
        try { hardware.Update(); } catch (Exception) { }
        IFanChipDefaults? chip = null;
        try { if (baseline is not null) chip = hardware.FanChip; } catch (Exception) { /* Reported as unconfirmed; still reset every control. */ }
        var controls = hardware.Controls.ToList();
        SetDefaults(controls, chip, baseline);
        if (chip is not null && baseline is not null)
        {
            // LHM skips a write when the chip's bus lock is busy for 10 ms, without saying so. Read back, and try once more.
            // The retry goes to the chip directly: a second SetDefault on a control already in Default mode writes nothing.
            var wrong = Unconfirmed(chip, baseline, out var now);
            if (wrong.Count > 0) { wait(RetryDelay); SetDefaults(controls, chip, baseline); wrong = Unconfirmed(chip, baseline, out now); }
            result = new(true, wrong, wrong.Count == 0 ? $"BIOS fan settings restored and read back ({now})." : $"Expected {baseline.Describe()}; read {now}.");
        }
        foreach (var child in hardware.SubHardware) Reset(child, baseline, wait, ref result);
    }
    private static void SetDefaults(List<IFanResetControl> controls, IFanChipDefaults? chip, FanBaseline? baseline)
    {
        if (chip is not null && baseline is not null)
            for (int i = 0; i < FanBaseline.Headers; i++)
                try { chip.Restore(i, baseline.Modes[i], baseline.Duties[i]); } catch (Exception) { /* Still reset every control. */ }
        foreach (var control in controls)
            try { control.SetDefault(); } catch (Exception) { /* Try every remaining control. */ }
    }
    /// <summary>Headers that don't read as the BIOS left them. In BIOS curve modes the chip may change the duty, so there it is
    /// only reported; in manual mode it must match.</summary>
    private static List<int> Unconfirmed(IFanChipDefaults chip, FanBaseline baseline, out string now)
    {
        try
        {
            var read = chip.Read();
            now = string.Join(", ", Enumerable.Range(0, FanBaseline.Headers).Select(i => $"{i + 1}: mode {read.Modes[i]:X2} duty {read.Duties[i]:X2}"));
            return [.. Enumerable.Range(0, FanBaseline.Headers).Where(i => !FanReadback.Matches(read, baseline, i)).Select(i => i + 1)];
        }
        catch (Exception e) { now = $"unreadable ({e.GetType().Name})"; return [.. Enumerable.Range(1, FanBaseline.Headers)]; }
    }

    internal interface IFanResetComputer
    {
        void Open();
        void Close();
        IEnumerable<IFanResetHardware> Hardware { get; }
    }
    internal interface IFanResetHardware
    {
        void Update();
        IEnumerable<IFanResetControl> Controls { get; }
        IEnumerable<IFanResetHardware> SubHardware { get; }
        /// <summary>The verified fan chip behind this node, or null.</summary>
        IFanChipDefaults? FanChip => null;
    }
    internal interface IFanResetControl { void SetDefault(); }

    private sealed class ComputerAdapter(Computer computer) : IFanResetComputer
    {
        public void Open() => computer.Open();
        public void Close() => computer.Close();
        public IEnumerable<IFanResetHardware> Hardware => computer.Hardware.Select(hardware => new HardwareAdapter(hardware));
    }
    private sealed class HardwareAdapter(IHardware hardware) : IFanResetHardware
    {
        public void Update() => hardware.Update();
        public IEnumerable<IFanResetControl> Controls
        {
            get
            {
                foreach (var sensor in hardware.Sensors)
                    if (sensor.Control is { } control)
                        yield return new ControlAdapter(control);
            }
        }
        public IEnumerable<IFanResetHardware> SubHardware => hardware.SubHardware.Select(child => new HardwareAdapter(child));
        public IFanChipDefaults? FanChip => LhmFanChipDefaults.For(hardware);
    }
    private sealed class ControlAdapter(IControl control) : IFanResetControl
    {
        public void SetDefault() => control.SetDefault();
    }
}
