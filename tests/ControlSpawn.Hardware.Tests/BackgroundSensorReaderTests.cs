using ControlSpawn.Core;
using LibreHardwareMonitor.Hardware;
using Xunit;

namespace ControlSpawn.Hardware.Tests;

public sealed class BackgroundSensorReaderTests
{
    private static readonly SensorReading Disk = new("/hdd/0/temperature/0", "Disk: Temperature", SensorCategory.Storage, "Temperature", "°C", 35);

    [Fact]
    public void LatestDoesNotWaitForAStuckRead()
    {
        using var release = new ManualResetEventSlim(false);
        int reads = 0;
        var reader = new BackgroundSensorReader("test", () =>
        {
            if (Interlocked.Increment(ref reads) > 1) release.Wait();
            return [Disk];
        }, TimeSpan.FromMilliseconds(10));
        reader.Start();
        Assert.True(SpinWait.SpinUntil(() => Volatile.Read(ref reads) >= 2, 2000));
        // The second read is stuck. The last finished read is still served, at once.
        var started = System.Diagnostics.Stopwatch.StartNew();
        var latest = reader.Latest;
        // Stopped before the first Assert.Equal, which can take longer than this to get going on a busy machine.
        started.Stop();
        Assert.Equal([Disk], latest);
        Assert.True(started.ElapsedMilliseconds < 100);
        Assert.False(reader.Stop(TimeSpan.FromMilliseconds(50)));
        release.Set();
        Assert.True(reader.Stop(TimeSpan.FromSeconds(2)));
    }

    [Fact]
    public void AFailedReadKeepsTheLoopGoing()
    {
        int reads = 0;
        var reader = new BackgroundSensorReader("test", () =>
        {
            if (Interlocked.Increment(ref reads) == 1) throw new IOException("disk busy");
            return [Disk];
        }, TimeSpan.FromMilliseconds(10));
        reader.Start();
        Assert.True(SpinWait.SpinUntil(() => reader.Latest.Count == 1, 2000));
        Assert.True(reader.Stop(TimeSpan.FromSeconds(2)));
    }

    [Fact]
    public void NothingTheFansUseIsReadInTheBackground()
    {
        Assert.True(LhmSensorSource.ReadInBackground(HardwareType.Storage));
        Assert.True(LhmSensorSource.ReadInBackground(HardwareType.Network));
        foreach (var type in new[] { HardwareType.Cpu, HardwareType.Motherboard, HardwareType.SuperIO, HardwareType.Memory,
                     HardwareType.GpuAmd, HardwareType.GpuNvidia, HardwareType.GpuIntel, HardwareType.Cooler })
            Assert.False(LhmSensorSource.ReadInBackground(type));
    }
}
