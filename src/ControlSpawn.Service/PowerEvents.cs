using System.Runtime.InteropServices;
using ControlSpawn.Core;

namespace ControlSpawn.Service;

/// <summary>
/// Sleep and wake notices for a service with no window. PowerRegisterSuspendResumeNotification calls back on a system thread;
/// Windows waits for the suspend callback to return before it sleeps, so the fans are back with the BIOS first.
/// </summary>
internal sealed class PowerEvents : IDisposable
{
    private const uint DeviceNotifyCallback = 2, Suspend = 4, ResumeSuspend = 7, ResumeAutomatic = 0x12;
    private delegate uint Callback(IntPtr context, uint type, IntPtr setting);
    [StructLayout(LayoutKind.Sequential)]
    private struct Subscribe { public Callback Callback; public IntPtr Context; }
    [DllImport("powrprof.dll")] private static extern uint PowerRegisterSuspendResumeNotification(uint flags, ref Subscribe recipient, out IntPtr handle);
    [DllImport("powrprof.dll")] private static extern uint PowerUnregisterSuspendResumeNotification(IntPtr handle);

    private readonly Callback callback; // Kept alive: the system holds only a function pointer.
    private IntPtr handle;

    private PowerEvents(Action suspending, Action resumed)
    {
        callback = (_, type, _) =>
        {
            try
            {
                if (type == Suspend) suspending();
                // Both resume notices can arrive; the handler is idempotent.
                else if (type is ResumeSuspend or ResumeAutomatic) resumed();
            }
            catch (Exception e) { ControlSpawnLog.Failure("fans", e); }
            return 0;
        };
    }

    /// <summary>Null off Windows or when Windows refuses the registration; FanGuard's sleep-aware clock is the fallback.</summary>
    public static PowerEvents? Register(Action suspending, Action resumed)
    {
        if (!OperatingSystem.IsWindows()) return null;
        var events = new PowerEvents(suspending, resumed);
        var recipient = new Subscribe { Callback = events.callback };
        try
        {
            if (PowerRegisterSuspendResumeNotification(DeviceNotifyCallback, ref recipient, out events.handle) == 0) return events;
        }
        catch (Exception e) when (e is DllNotFoundException or EntryPointNotFoundException) { ControlSpawnLog.Failure("fans", e); return null; }
        ControlSpawnLog.Warning("fans", "Windows did not accept the sleep notice, so fans are not handed back before sleep.");
        return null;
    }

    public void Dispose()
    {
        if (handle == IntPtr.Zero) return;
        _ = PowerUnregisterSuspendResumeNotification(handle); handle = IntPtr.Zero;
    }
}
