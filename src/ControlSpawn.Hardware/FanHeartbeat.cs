using System.Diagnostics;
using System.Runtime.InteropServices;

namespace ControlSpawn.Hardware;

/// <summary>Monotonic, fakeable watchdog. Only successful sensor/fan cycles renew its lease.</summary>
public sealed class FanHeartbeat(Action restore, TimeSpan started)
{
    private TimeSpan last = started;
    private bool expired, paused;
    /// <summary>A beat also ends a pause: the service only beats again once it drives the fans again.</summary>
    public void Beat(TimeSpan now) { if (!expired) { last = now; paused = false; } }
    /// <summary>The service handed the fans to the BIOS before sleep, so a missing beat means nothing until the next one.</summary>
    public void Pause() { if (!expired) paused = true; }
    public bool Paused => paused;
    public bool Check(TimeSpan now)
    {
        if (expired || paused || now - last < TimeSpan.FromSeconds(3)) return expired;
        expired = true; restore(); return true;
    }
}

/// <summary>
/// Time that stops while the PC sleeps. Stopwatch keeps counting through sleep, so a watchdog timed with it sees
/// "no beat for hours" the moment the PC wakes, before the service has had a chance to beat.
/// </summary>
public static class AwakeClock
{
    [DllImport("kernel32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryUnbiasedInterruptTime(out ulong time);

    public static TimeSpan Elapsed =>
        OperatingSystem.IsWindows() && QueryUnbiasedInterruptTime(out var time) ? TimeSpan.FromTicks((long)time) : Stopwatch.GetElapsedTime(0);
}
