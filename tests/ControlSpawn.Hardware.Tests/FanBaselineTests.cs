using ControlSpawn.Hardware;
using Xunit;
using static ControlSpawn.Hardware.Tests.LhmFanResetTests;

namespace ControlSpawn.Hardware.Tests;

public sealed class FanBaselineTests : IDisposable
{
    private static readonly BootIdentity ThisBoot = new(7, DateTimeOffset.UnixEpoch.AddDays(1));
    private readonly string directory = Path.Combine(Path.GetTempPath(), "cs-fan-baseline-" + Guid.NewGuid().ToString("N"));
    private FanBaselineStore Store(bool trusted = true) => new(directory, path => Directory.CreateDirectory(path), _ => trusted);
    public void Dispose() { if (Directory.Exists(directory)) Directory.Delete(directory, true); }

    [Fact]
    public void TheFirstWriteOfABootSavesTheChipSettingsBeforeSeedingThem()
    {
        var chip = new FakeChip(Bios());
        var gate = new FanBaselineGate(Store(), () => ThisBoot);

        gate.BeforeWrite(2, chip);
        gate.BeforeWrite(6, chip);
        gate.BeforeWrite(2, chip);

        Assert.Equal(1, chip.Reads);
        Assert.Equal([(1, (byte)0x40, (byte)0x80), (5, (byte)0x40, (byte)0x80)], chip.Seeds);
        Assert.Equal(Bios().Modes, Store().Load(ThisBoot)!.Modes);
    }

    [Fact]
    public void AServiceRestartedAfterACrashUsesTheSavedSettingsNotItsOwnLastSpeed()
    {
        Store().Save(Bios() with { Boot = ThisBoot });
        var chip = new FakeChip(Manual()); // What a crashed service left on the chip.

        new FanBaselineGate(Store(), () => ThisBoot).BeforeWrite(2, chip);

        Assert.Equal(0, chip.Reads);
        Assert.Equal([(1, (byte)0x40, (byte)0x80)], chip.Seeds);
        Assert.Equal(Bios().Modes, Store().Load(ThisBoot)!.Modes);
    }

    [Fact]
    public void SettingsFromAnotherBootAreReadAgain()
    {
        Store().Save(Manual() with { Boot = new(6, ThisBoot.StartedAt.AddHours(-3)) });
        var chip = new FakeChip(Bios());

        new FanBaselineGate(Store(), () => ThisBoot).BeforeWrite(2, chip);

        Assert.Equal(1, chip.Reads);
        Assert.Equal(Bios().Modes, Store().Load(ThisBoot)!.Modes);
    }

    [Fact]
    public void AnUnreadableChipBlocksTheWriteAndSavesNothing()
    {
        var gate = new FanBaselineGate(Store(), () => ThisBoot);
        var blank = new FakeChip(Bios());
        Array.Fill(blank.Modes, (byte)0xFF); Array.Fill(blank.Duties, (byte)0xFF);

        Assert.Throws<InvalidDataException>(() => gate.BeforeWrite(2, blank));
        Assert.Empty(blank.Seeds);
        Assert.Null(Store().Load(ThisBoot));
    }

    [Fact]
    public void AFailedSaveBlocksTheWrite()
    {
        var gate = new FanBaselineGate(new FanBaselineStore(directory, _ => throw new UnauthorizedAccessException(), _ => true), () => ThisBoot);
        var chip = new FakeChip(Bios());

        Assert.Throws<UnauthorizedAccessException>(() => gate.BeforeWrite(2, chip));
        Assert.Empty(chip.Seeds);
        Assert.Null(gate.Baseline);
    }

    [Fact]
    public void AfterARestoreTheNextWriteSeedsAgainWithoutReadingTheChip()
    {
        var chip = new FakeChip(Bios());
        var gate = new FanBaselineGate(Store(), () => ThisBoot);
        gate.BeforeWrite(2, chip);
        gate.Restored(2);
        gate.BeforeWrite(2, chip);

        Assert.Equal(1, chip.Reads);
        Assert.Equal(2, chip.Seeds.Count);
    }

    [Fact]
    public void LostSettingsAfterWeWroteGiveFullSpeedNeverOurOwnSpeed()
    {
        var store = Store();
        new FanBaselineGate(store, () => ThisBoot).BeforeWrite(2, new FakeChip(Bios()));
        File.WriteAllText(Path.Combine(directory, "fan-baseline.json"), "{ not json");
        var chip = new FakeChip(Manual()); // A restarted service, with our last speed on the chip.

        var gate = new FanBaselineGate(store, () => ThisBoot);
        gate.BeforeWrite(2, chip);

        Assert.Equal(0, chip.Reads);
        Assert.Equal([(1, (byte)0x00, (byte)0xFF)], chip.Seeds);
        Assert.Equal(FanBaseline.FullSpeed(ThisBoot).Duties, store.Load(ThisBoot)!.Duties);
    }

    [Fact]
    public void AMarkThatFailedToSaveIsSavedBeforeTheNextWrite()
    {
        int marks = 0;
        var store = new FanBaselineStore(directory, path =>
        {
            Directory.CreateDirectory(path);
            // Second call is MarkWritten on the first try: fail it once.
            if (++marks == 2) throw new IOException("disk full");
        }, _ => true);
        var gate = new FanBaselineGate(store, () => ThisBoot);
        var chip = new FakeChip(Bios());

        Assert.Throws<IOException>(() => gate.BeforeWrite(2, chip));
        Assert.Empty(chip.Seeds);
        Assert.False(store.WroteThisBoot(ThisBoot));

        gate.BeforeWrite(2, chip);
        Assert.True(store.WroteThisBoot(ThisBoot));
        Assert.Single(chip.Seeds);
    }

    [Fact]
    public void AMarkFromAnotherBootDoesNotCount()
    {
        var store = Store();
        store.MarkWritten(new(6, ThisBoot.StartedAt.AddHours(-3)));
        Assert.False(store.WroteThisBoot(ThisBoot));
        store.MarkWritten(ThisBoot);
        Assert.True(store.WroteThisBoot(ThisBoot));
    }

    [Fact]
    public void AFileWeCannotTrustOrParseIsIgnored()
    {
        Store().Save(Bios() with { Boot = ThisBoot });
        Assert.Null(Store(trusted: false).Load(ThisBoot));
        File.WriteAllText(Path.Combine(directory, "fan-baseline.json"), "{ not json");
        Assert.Null(Store().Load(ThisBoot));
    }

    [Fact]
    public void BootIdDecidesAndBootTimeIsTheFallback()
    {
        var start = DateTimeOffset.UnixEpoch;
        Assert.True(new BootIdentity(5, start).Matches(new(5, start.AddMinutes(30))));
        Assert.False(new BootIdentity(5, start).Matches(new(6, start)));
        Assert.True(new BootIdentity(null, start).Matches(new(null, start.AddSeconds(40))));
        Assert.False(new BootIdentity(null, start).Matches(new(5, start.AddMinutes(10))));
    }

    [Fact]
    public void TheLibraryStillHasEveryMemberTheHandbackUses()
    {
        // Touching one static runs the type's initializer, which throws if LibreHardwareMonitor renamed anything.
        Assert.NotNull(LhmFanChipDefaults.Nct677X);
        System.Runtime.CompilerServices.RuntimeHelpers.RunClassConstructor(typeof(LhmFanChipDefaults).TypeHandle);
    }
}
