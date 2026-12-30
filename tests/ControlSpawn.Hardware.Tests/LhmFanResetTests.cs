using ControlSpawn.Hardware;
using Xunit;

namespace ControlSpawn.Hardware.Tests;

public sealed class LhmFanResetTests
{
    [Fact]
    public void FirstOpenFailureRetriesOnceWithANewComputerAndResets()
    {
        var control = new FakeControl();
        var first = new FakeComputer { OpenError = new IOException("still shutting down") };
        var second = new FakeComputer();
        second.Hardware.Add(new FakeHardware(control));
        var computers = new Queue<FakeComputer>([first, second]);
        var waits = new List<TimeSpan>();

        LhmFanReset.RestoreAll(() => computers.Dequeue(), waits.Add, null);

        Assert.Equal(1, first.Opens);
        Assert.Equal(1, first.Closes);
        Assert.Equal(1, second.Opens);
        Assert.Equal(1, second.Closes);
        Assert.Equal(1, control.Resets);
        Assert.Equal(new[] { TimeSpan.FromMilliseconds(500) }, waits);
    }

    [Fact]
    public void SecondOpenFailurePropagatesAndClosesBothComputers()
    {
        var first = new FakeComputer { OpenError = new IOException("first") };
        var second = new FakeComputer { OpenError = new IOException("second") };
        var computers = new Queue<FakeComputer>([first, second]);

        Assert.Throws<IOException>(() => LhmFanReset.RestoreAll(() => computers.Dequeue(), _ => { }, null));

        Assert.Equal(1, first.Closes);
        Assert.Equal(1, second.Closes);
        Assert.Empty(computers);
    }

    [Fact]
    public void AThrowingCloseDoesNotHideTheOpenFailure()
    {
        var openError = new IOException("open");
        var first = new FakeComputer { OpenError = openError, CloseError = new InvalidOperationException("first close") };
        var second = new FakeComputer { OpenError = openError, CloseError = new InvalidOperationException("second close") };
        var computers = new Queue<FakeComputer>([first, second]);

        var thrown = Assert.Throws<IOException>(() => LhmFanReset.RestoreAll(() => computers.Dequeue(), _ => { }, null));

        Assert.Same(openError, thrown);
    }

    [Fact]
    public void AThrowingControlDoesNotSkipTheRemainingControls()
    {
        var bad = new FakeControl { Error = new InvalidOperationException("control") };
        var good = new FakeControl();
        var nested = new FakeControl();
        var child = new FakeHardware(nested);
        var root = new FakeHardware(bad, good);
        root.Children.Add(child);
        var computer = new FakeComputer();
        computer.Hardware.Add(root);

        LhmFanReset.RestoreAll(() => computer, _ => { }, null);

        Assert.Equal(1, bad.Resets);
        Assert.Equal(1, good.Resets);
        Assert.Equal(1, nested.Resets);
        Assert.Equal(1, child.Updates);
    }

    [Fact]
    public void ACrashHandbackWritesTheSavedBiosSettingsAndReadsThemBack()
    {
        var chip = new FakeChip(Manual());
        var computer = new FakeComputer();
        computer.Hardware.Add(new FakeHardware(new FakeControl()) { FanChip = chip });

        var result = LhmFanReset.RestoreAll(() => computer, _ => { }, Bios());

        Assert.True(result.Confirmed);
        Assert.Equal(Bios().Modes, chip.Modes);
        Assert.Equal(Bios().Duties, chip.Duties);
        Assert.Equal(7, chip.Restores);
    }

    [Fact]
    public void ASkippedWriteIsTriedOnceMoreAfterTheReadback()
    {
        var chip = new FakeChip(Manual()) { SkipWrites = 7 };
        var computer = new FakeComputer();
        computer.Hardware.Add(new FakeHardware() { FanChip = chip });
        var waits = new List<TimeSpan>();

        var result = LhmFanReset.RestoreAll(() => computer, waits.Add, Bios());

        Assert.True(result.Confirmed);
        Assert.Equal(14, chip.Restores);
        Assert.Single(waits);
    }

    [Fact]
    public void AHandbackThatDoesNotReadBackNamesTheHeaders()
    {
        var chip = new FakeChip(Manual()) { SkipWrites = int.MaxValue };
        var computer = new FakeComputer();
        computer.Hardware.Add(new FakeHardware() { FanChip = chip });

        var result = LhmFanReset.RestoreAll(() => computer, _ => { }, Bios());

        Assert.False(result.Confirmed);
        Assert.Equal([1, 2, 3, 4, 5, 6, 7], result.Unconfirmed);
    }

    [Fact]
    public void WithoutABaselineTheChipIsNotTouched()
    {
        var chip = new FakeChip(Manual());
        var computer = new FakeComputer();
        computer.Hardware.Add(new FakeHardware(new FakeControl()) { FanChip = chip });

        var result = LhmFanReset.RestoreAll(() => computer, _ => { }, null);

        Assert.False(result.HadBaseline);
        Assert.Equal(0, chip.Restores);
        Assert.Equal(0, chip.Reads);
    }

    [Fact]
    public void ABaselineWithoutTheChipIsNotReportedAsRestored()
    {
        var computer = new FakeComputer();
        computer.Hardware.Add(new FakeHardware(new FakeControl()));

        Assert.False(LhmFanReset.RestoreAll(() => computer, _ => { }, Bios()).Confirmed);
    }

    internal static FanBaseline Bios() => FanBaseline.Create(new(1, DateTimeOffset.UnixEpoch), [0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0x40], [0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0xFF]);
    internal static FanBaseline Manual() => FanBaseline.Create(new(1, DateTimeOffset.UnixEpoch), [0, 0, 0, 0, 0, 0, 0], [0x33, 0x33, 0x33, 0x33, 0x33, 0x33, 0xFF]);

    /// <summary>A fan chip as LHM drives it: a restore writes the seeded values unless the bus was busy.</summary>
    internal sealed class FakeChip(FanBaseline start) : IFanChipDefaults
    {
        public byte[] Modes { get; } = [.. start.Modes];
        public byte[] Duties { get; } = [.. start.Duties];
        public int SkipWrites { get; set; }
        public int Restores { get; private set; }
        public int Reads { get; private set; }
        public List<(int Index, byte Mode, byte Duty)> Seeds { get; } = [];
        public Exception? ReadError { get; init; }
        public (byte[] Modes, byte[] Duties) Read() { Reads++; if (ReadError is not null) throw ReadError; return ([.. Modes], [.. Duties]); }
        public void Seed(int index, byte mode, byte duty) => Seeds.Add((index, mode, duty));
        public void Restore(int index, byte mode, byte duty)
        {
            Restores++; Seed(index, mode, duty);
            if (SkipWrites > 0) { SkipWrites--; return; }
            Modes[index] = mode; Duties[index] = duty;
        }
        public int Writes { get; private set; }
        public void Write(int index, byte duty)
        {
            Writes++;
            if (SkipWrites > 0) { SkipWrites--; return; }
            Modes[index] = 0; Duties[index] = duty;
        }
    }

    private sealed class FakeComputer : LhmFanReset.IFanResetComputer
    {
        public Exception? OpenError { get; init; }
        public Exception? CloseError { get; init; }
        public List<FakeHardware> Hardware { get; } = [];
        public int Opens { get; private set; }
        public int Closes { get; private set; }
        public void Open() { Opens++; if (OpenError is not null) throw OpenError; }
        public void Close() { Closes++; if (CloseError is not null) throw CloseError; }
        IEnumerable<LhmFanReset.IFanResetHardware> LhmFanReset.IFanResetComputer.Hardware => Hardware;
    }

    private sealed class FakeHardware(params FakeControl[] controls) : LhmFanReset.IFanResetHardware
    {
        public List<FakeControl> Controls { get; } = [.. controls];
        public List<FakeHardware> Children { get; } = [];
        public int Updates { get; private set; }
        public IFanChipDefaults? FanChip { get; init; }
        public void Update() => Updates++;
        IEnumerable<LhmFanReset.IFanResetControl> LhmFanReset.IFanResetHardware.Controls => Controls;
        IEnumerable<LhmFanReset.IFanResetHardware> LhmFanReset.IFanResetHardware.SubHardware => Children;
    }

    private sealed class FakeControl : LhmFanReset.IFanResetControl
    {
        public Exception? Error { get; init; }
        public int Resets { get; private set; }
        public void SetDefault() { Resets++; if (Error is not null) throw Error; }
    }
}
