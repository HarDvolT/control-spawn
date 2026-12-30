using ControlSpawn.Hardware;
using Xunit;

namespace ControlSpawn.Hardware.Tests;

public sealed class FanReadbackTests
{
    private static FanBaseline Curve() => FanBaseline.Create(new(1, DateTimeOffset.UnixEpoch), [0x20, 0x20, 0x20, 0x20, 0x20, 0x20, 0], [0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0xFF]);

    [Fact]
    public void FullSpeedThatWasDroppedIsWrittenAgainUntilTheChipReadsIt()
    {
        var chip = new LhmFanResetTests.FakeChip(Curve()) { SkipWrites = 1 };
        Assert.True(FanReadback.ConfirmFull(chip, 1));
        Assert.Equal(2, chip.Writes);
        Assert.Equal(0, chip.Modes[1]); Assert.Equal(0xFF, chip.Duties[1]);
    }

    [Fact]
    public void FullSpeedAlreadyOnTheChipNeedsNoWrite()
    {
        var chip = new LhmFanResetTests.FakeChip(Curve());
        Assert.True(FanReadback.ConfirmFull(chip, 6));
        Assert.Equal(0, chip.Writes);
    }

    [Fact]
    public void FullSpeedThatNeverLandsIsReported()
    {
        var chip = new LhmFanResetTests.FakeChip(Curve()) { SkipWrites = int.MaxValue };
        Assert.False(FanReadback.ConfirmFull(chip, 0));
        Assert.Equal(2, chip.Writes);
    }

    [Fact]
    public void ManualModeMustMatchItsDutyButCurveModesOnlyTheirMode()
    {
        // A manual 100% baseline (the fallback when settings are lost) must not pass with the fan still at 20%.
        var bios = FanBaseline.FullSpeed(new(1, DateTimeOffset.UnixEpoch));
        Assert.False(FanReadback.Matches((new byte[7], Enumerable.Repeat((byte)0x33, 7).ToArray()), bios, 0));
        Assert.True(FanReadback.Matches((new byte[7], Enumerable.Repeat((byte)0xFF, 7).ToArray()), bios, 0));
        // In a BIOS curve mode the chip moves the duty itself, so only the mode counts.
        var curve = Curve();
        Assert.True(FanReadback.Matches((Enumerable.Repeat((byte)0x20, 7).ToArray(), Enumerable.Repeat((byte)0x99, 7).ToArray()), curve, 0));
        Assert.False(FanReadback.Matches((new byte[7], Enumerable.Repeat((byte)0x40, 7).ToArray()), curve, 0));
    }

    [Fact]
    public void APausedHeartbeatWaitsForTheNextBeat()
    {
        int calls = 0; var watch = new FanHeartbeat(() => calls++, TimeSpan.Zero);
        watch.Pause();
        Assert.False(watch.Check(TimeSpan.FromMinutes(30)));
        Assert.True(watch.Paused);
        watch.Beat(TimeSpan.FromMinutes(30));
        Assert.False(watch.Paused);
        Assert.False(watch.Check(TimeSpan.FromMinutes(30) + TimeSpan.FromSeconds(2.9)));
        Assert.True(watch.Check(TimeSpan.FromMinutes(30) + TimeSpan.FromSeconds(3)));
        Assert.Equal(1, calls);
    }

    [Fact]
    public void TheAwakeClockMovesForward()
    {
        var first = AwakeClock.Elapsed; Thread.Sleep(20);
        Assert.True(AwakeClock.Elapsed > first);
    }
}
