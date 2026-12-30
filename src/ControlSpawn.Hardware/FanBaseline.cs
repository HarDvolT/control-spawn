using System.Security.Principal;
using System.Text.Json;
using ControlSpawn.Core;
using LibreHardwareMonitor.Hardware;

namespace ControlSpawn.Hardware;

/// <summary>
/// Which Windows boot this is. The fan chip only holds the BIOS settings until something writes over them, so a baseline
/// is only good for the boot it was read in. Windows' BootId counter decides; the boot time is the fallback.
/// </summary>
public readonly record struct BootIdentity(long? Id, DateTimeOffset StartedAt)
{
    private static readonly TimeSpan StartTolerance = TimeSpan.FromMinutes(2);
    public static BootIdentity Current() =>
        new(ReadBootId(), DateTimeOffset.UtcNow - TimeSpan.FromMilliseconds(Environment.TickCount64));
    public bool Matches(BootIdentity other) => Id is { } id && other.Id is { } otherId
        ? id == otherId
        : (StartedAt - other.StartedAt).Duration() < StartTolerance;
    private static long? ReadBootId()
    {
        if (!OperatingSystem.IsWindows()) return null;
        try
        {
            using var key = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PrefetchParameters");
            return key?.GetValue("BootId") is int id ? id : null;
        }
        catch (Exception e) when (e is System.Security.SecurityException or IOException or UnauthorizedAccessException) { return null; }
    }
}

/// <summary>Mode and duty of each fan header (index 0 = header 1), as the BIOS left them before Control Spawn's first write.</summary>
public sealed record FanBaseline(BootIdentity Boot, byte[] Modes, byte[] Duties)
{
    public const int Headers = 7;
    /// <summary>Refuses data a chip gives when it can't be read: all 0x00 or all 0xFF (seen with AsusFanControlService running).</summary>
    public static FanBaseline Create(BootIdentity boot, byte[] modes, byte[] duties)
    {
        if (modes.Length != Headers || duties.Length != Headers) throw new InvalidDataException("The fan chip did not report 7 headers.");
        byte[] all = [.. modes, .. duties];
        if (all.All(b => b == 0x00) || all.All(b => b == 0xFF)) throw new InvalidDataException("The fan chip returned no data, so its BIOS settings could not be saved.");
        return new(boot, [.. modes], [.. duties]);
    }
    /// <summary>Manual mode at 100% on every header: the handback when the BIOS settings were lost after we had written.</summary>
    public static FanBaseline FullSpeed(BootIdentity boot) => Create(boot, new byte[Headers], [.. Enumerable.Repeat((byte)0xFF, Headers)]);
    public string Describe() => string.Join(", ", Enumerable.Range(0, Headers).Select(i => $"{i + 1}: mode {Modes[i]:X2} duty {Duties[i]:X2}"));
}

/// <summary>
/// The baseline on disk, so a service restarted after a crash and the fan guard both hand back the BIOS settings rather
/// than whatever speed the crashed service left. Only SYSTEM and administrators may write it: whatever it holds is written
/// to the fan chip.
/// </summary>
public sealed class FanBaselineStore(string? directory = null, Action<string>? secureDirectory = null, Func<string, bool>? trustedFile = null)
{
    public static string DefaultDirectory => Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), ProductNames.DataFolder, "fans");
    private readonly string directory = directory ?? DefaultDirectory;
    private readonly Action<string> secureDirectory = secureDirectory ?? SecretStore.SecureDirectory;
    private readonly Func<string, bool> trustedFile = trustedFile ?? OwnedByAdministrators;
    private string FilePath => Path.Combine(directory, "fan-baseline.json");
    private string MarkPath => Path.Combine(directory, "fans-written.json");

    public void Save(FanBaseline baseline)
    {
        secureDirectory(directory);
        var temp = FilePath + ".tmp";
        File.WriteAllText(temp, JsonSerializer.Serialize(new Stored(baseline.Boot.Id, baseline.Boot.StartedAt,
            [.. baseline.Modes.Select(b => (int)b)], [.. baseline.Duties.Select(b => (int)b)])));
        File.Move(temp, FilePath, overwrite: true);
    }

    /// <summary>Set once a baseline is saved: from then on this boot, the chip may hold our speeds, never the BIOS ones.</summary>
    public void MarkWritten(BootIdentity boot)
    {
        secureDirectory(directory);
        File.WriteAllText(MarkPath, JsonSerializer.Serialize(new Mark(boot.Id, boot.StartedAt)));
    }

    /// <summary>
    /// Whether fans were written this boot. Not checked for its owner, on purpose: a planted mark can only make the
    /// handback louder (100%), never quieter.
    /// </summary>
    public bool WroteThisBoot(BootIdentity boot)
    {
        try { return File.Exists(MarkPath) && JsonSerializer.Deserialize<Mark>(File.ReadAllText(MarkPath)) is { } mark && new BootIdentity(mark.BootId, mark.BootStartedAt).Matches(boot); }
        catch (Exception e) when (e is JsonException or IOException or UnauthorizedAccessException) { return true; } // Unreadable: assume the worse case.
    }

    /// <summary>The baseline saved in this boot, or null. A file from another boot, or one we can't trust, is never used.</summary>
    public FanBaseline? Load(BootIdentity boot)
    {
        if (!File.Exists(FilePath) || !trustedFile(FilePath)) return null;
        Stored? stored;
        try { stored = JsonSerializer.Deserialize<Stored>(File.ReadAllText(FilePath)); }
        catch (JsonException) { return null; }
        if (stored?.Modes is null || stored.Duties is null || stored.Modes.Concat(stored.Duties).Any(v => v is < 0 or > 255)) return null;
        var saved = new BootIdentity(stored.BootId, stored.BootStartedAt);
        if (!saved.Matches(boot)) return null;
        try { return FanBaseline.Create(saved, [.. stored.Modes.Select(v => (byte)v)], [.. stored.Duties.Select(v => (byte)v)]); }
        catch (InvalidDataException) { return null; }
    }

    private static bool OwnedByAdministrators(string path)
    {
        if (!OperatingSystem.IsWindows()) return false;
        var owner = new FileInfo(path).GetAccessControl().GetOwner(typeof(SecurityIdentifier)) as SecurityIdentifier;
        return owner is not null && (owner.IsWellKnown(WellKnownSidType.LocalSystemSid) || owner.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid));
    }

    private sealed record Mark(long? BootId, DateTimeOffset BootStartedAt);
    private sealed record Stored(long? BootId, DateTimeOffset BootStartedAt, int[]? Modes, int[]? Duties);
}

/// <summary>Reads and seeds the BIOS settings LHM restores on SetDefault. LHM only restores what its own process saved.</summary>
internal static class FanReadback
{
    /// <summary>LHM's manual mode is mode register 0 with the duty register at the written value.</summary>
    public static bool IsFull((byte[] Modes, byte[] Duties) chip, int index) => chip.Modes[index] == 0 && chip.Duties[index] == 255;

    /// <summary>The header reads as the BIOS left it. In manual mode (0) the mode says nothing about speed, so the duty must match too:
    /// above all for a manual 100% baseline, where a lower duty would look restored.</summary>
    public static bool Matches((byte[] Modes, byte[] Duties) chip, FanBaseline bios, int index) =>
        chip.Modes[index] == bios.Modes[index] && (bios.Modes[index] != 0 || chip.Duties[index] == bios.Duties[index]);

    /// <summary>True once the chip reads manual 100%. Writes it again up to twice.</summary>
    public static bool ConfirmFull(IFanChipDefaults chip, int index)
    {
        for (int attempt = 0; attempt < 2; attempt++)
        {
            if (IsFull(chip.Read(), index)) return true;
            chip.Write(index, 255);
        }
        return IsFull(chip.Read(), index);
    }
}

internal interface IFanChipDefaults
{
    (byte[] Modes, byte[] Duties) Read();
    /// <summary>Makes LHM's next SetDefault on this header write these values.</summary>
    void Seed(int index, byte mode, byte duty);
    /// <summary>Seeds, then has LHM write them now, with its own bus lock.</summary>
    void Restore(int index, byte mode, byte duty);
    /// <summary>Manual mode at this duty, through LHM's own write and bus lock.</summary>
    void Write(int index, byte duty);
}

/// <summary>
/// Before the first write to each header, makes sure LHM will hand back the BIOS settings: the ones saved earlier in this
/// boot when there are any, otherwise the ones on the chip now, saved first. Nothing is written if they can't be saved.
/// </summary>
internal sealed class FanBaselineGate(FanBaselineStore store, Func<BootIdentity> boot)
{
    private readonly HashSet<int> seeded = [];
    public FanBaseline? Baseline { get; private set; }

    public void BeforeWrite(int header, IFanChipDefaults chip)
    {
        if (seeded.Contains(header)) return;
        if (Baseline is null)
        {
            var now = boot();
            var saved = store.Load(now);
            if (saved is not null)
            {
                // A save that failed after the baseline was written left no mark: set it before any write, or refuse the write.
                if (!store.WroteThisBoot(now)) store.MarkWritten(now);
                Baseline = saved;
                ControlSpawnLog.Warning("fans", $"Using the BIOS fan settings saved earlier this boot ({Boot(now)}; {saved.Describe()}).");
            }
            else if (store.WroteThisBoot(now))
            {
                // We already drove the fans this boot, so the chip holds our speed, not the BIOS one. Never save that.
                var full = FanBaseline.FullSpeed(now);
                store.Save(full);
                Baseline = full;
                ControlSpawnLog.Warning("fans", "The saved BIOS fan settings were lost, so the fans go to 100% whenever Control Spawn lets go of them. Restart the PC to give them back to the BIOS.");
            }
            else if (Baseline is null)
            {
                var (modes, duties) = chip.Read();
                var read = FanBaseline.Create(now, modes, duties);
                store.Save(read);
                store.MarkWritten(now);
                Baseline = read;
                ControlSpawnLog.Warning("fans", $"Saved the BIOS fan settings for this boot ({Boot(now)}; {read.Describe()}).");
            }
        }
        chip.Seed(header - 1, Baseline.Modes[header - 1], Baseline.Duties[header - 1]);
        seeded.Add(header);
    }

    internal static string Boot(BootIdentity boot) => $"boot {boot.Id?.ToString(System.Globalization.CultureInfo.InvariantCulture) ?? "id unknown"}, started {boot.StartedAt:u}";

    /// <summary>LHM forgets its saved values once it has restored them, so the next write seeds again.</summary>
    public void Restored(int header) => seeded.Remove(header);
    public bool Seeded(int header) => seeded.Contains(header);
    public void Reset() => seeded.Clear();
}

/// <summary>
/// The private LHM 0.9.6 members behind <see cref="IFanChipDefaults"/>. LHM has no public way to do this. A test pins
/// every member, so a library update fails the build's tests instead of silently skipping the handback.
/// </summary>
internal sealed class LhmFanChipDefaults : IFanChipDefaults
{
    private const System.Reflection.BindingFlags Private = System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic;
    private const System.Reflection.BindingFlags Static = System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.Public | System.Reflection.BindingFlags.NonPublic;
    internal static readonly Type SuperIoHardware = typeof(Computer).Assembly.GetType("LibreHardwareMonitor.Hardware.Motherboard.SuperIOHardware", true)!;
    internal static readonly Type Nct677X = typeof(Computer).Assembly.GetType("LibreHardwareMonitor.Hardware.Motherboard.Lpc.Nct677X", true)!;
    internal static readonly Type Mutexes = typeof(Computer).Assembly.GetType("LibreHardwareMonitor.Hardware.Mutexes", true)!;
    private static readonly System.Reflection.FieldInfo SuperIo = Field(SuperIoHardware, "_superIO");
    private static readonly System.Reflection.FieldInfo InitialMode = Field(Nct677X, "_initialFanControlMode");
    private static readonly System.Reflection.FieldInfo InitialDuty = Field(Nct677X, "_initialFanPwmCommand");
    private static readonly System.Reflection.FieldInfo RestoreRequired = Field(Nct677X, "_restoreDefaultFanControlRequired");
    private static readonly System.Reflection.FieldInfo ModeRegisters = Field(Nct677X, "FAN_CONTROL_MODE_REG");
    private static readonly System.Reflection.FieldInfo DutyRegisters = Field(Nct677X, "FAN_PWM_COMMAND_REG");
    private static readonly System.Reflection.MethodInfo ReadByte = Nct677X.GetMethod("ReadByte", Private, [typeof(ushort)]) ?? throw Missing("Nct677X.ReadByte");
    private static readonly System.Reflection.MethodInfo SetControl = Nct677X.GetMethod("SetControl", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.Public, [typeof(int), typeof(byte?)]) ?? throw Missing("Nct677X.SetControl");
    private static readonly System.Reflection.MethodInfo WaitIsaBus = Mutexes.GetMethod("WaitIsaBus", Static, [typeof(int)]) ?? throw Missing("Mutexes.WaitIsaBus");
    private static readonly System.Reflection.MethodInfo ReleaseIsaBus = Mutexes.GetMethod("ReleaseIsaBus", Static, Type.EmptyTypes) ?? throw Missing("Mutexes.ReleaseIsaBus");
    private readonly object chip;

    private LhmFanChipDefaults(object chip) => this.chip = chip;

    /// <summary>The NCT6701D behind a SuperIO hardware node, or null for any other hardware or chip.</summary>
    public static LhmFanChipDefaults? For(IHardware hardware)
    {
        if (hardware.HardwareType != HardwareType.SuperIO || !hardware.Name.Contains("NCT6701D", StringComparison.OrdinalIgnoreCase) ||
            !SuperIoHardware.IsInstanceOfType(hardware)) return null;
        return SuperIo.GetValue(hardware) is { } chip && Nct677X.IsInstanceOfType(chip) ? new(chip) : null;
    }

    public (byte[] Modes, byte[] Duties) Read()
    {
        var modeRegisters = (ushort[])ModeRegisters.GetValue(chip)!; var dutyRegisters = (ushort[])DutyRegisters.GetValue(chip)!;
        if (modeRegisters.Length < FanBaseline.Headers || dutyRegisters.Length < FanBaseline.Headers) throw new InvalidDataException("The fan chip has fewer than 7 headers.");
        // The same ISA bus lock LHM and other monitoring tools take, so a read is never interleaved with their writes.
        if (!(bool)WaitIsaBus.Invoke(null, [100])!) throw new TimeoutException("The fan chip was busy, so its settings could not be read.");
        try
        {
            var modes = new byte[FanBaseline.Headers]; var duties = new byte[FanBaseline.Headers];
            for (int i = 0; i < FanBaseline.Headers; i++)
            {
                modes[i] = (byte)ReadByte.Invoke(chip, [modeRegisters[i]])!;
                duties[i] = (byte)ReadByte.Invoke(chip, [dutyRegisters[i]])!;
            }
            return (modes, duties);
        }
        finally { ReleaseIsaBus.Invoke(null, null); }
    }

    public void Seed(int index, byte mode, byte duty)
    {
        ((byte[])InitialMode.GetValue(chip)!)[index] = mode;
        ((byte[])InitialDuty.GetValue(chip)!)[index] = duty;
        ((bool[])RestoreRequired.GetValue(chip)!)[index] = true;
    }

    public void Restore(int index, byte mode, byte duty)
    {
        Seed(index, mode, duty);
        SetControl.Invoke(chip, [index, null]);
    }

    public void Write(int index, byte duty) => SetControl.Invoke(chip, [index, (byte?)duty]);

    private static System.Reflection.FieldInfo Field(Type type, string name) => type.GetField(name, Private) ?? throw Missing($"{type.Name}.{name}");
    private static MissingMemberException Missing(string name) => new($"LibreHardwareMonitor changed: {name} is gone, so fans can't be handed back to the BIOS.");
}
