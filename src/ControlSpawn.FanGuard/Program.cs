using System.Diagnostics;
using Microsoft.Extensions.Logging;
using ControlSpawn.Core;
using ControlSpawn.Hardware;
using ControlSpawn.Service;

namespace ControlSpawn.FanGuard;

/// <summary>
/// Started by the service as <c>ControlSpawn.FanGuard.exe &lt;service pid&gt;</c>. Says "ready", then expects "beat" on stdin.
/// Three seconds without one stops the controller and restores BIOS fan defaults; a closed stdin (the service died) restores
/// them at once; "stop" is the service's orderly exit after it has restored them itself. "pause" is sent before the PC sleeps,
/// after the service has handed the fans back: the timer waits for the next "beat". The timer is <see cref="AwakeClock"/>,
/// which stops during sleep, so waking up never looks like a hung service.
/// </summary>
public static class Program
{
    public static async Task<int> Main(string[] args)
    {
        using var logs = new RollingLogProvider();
        var logger = logs.CreateLogger("fans");
        if (args.Length != 1 || !int.TryParse(args[0], out var parentId))
        { logger.LogError("Fan guard started without its service"); return 2; }
        try { await RunAsync(parentId, logger); return 0; }
        catch (Exception e) { logger.LogError("Fan guard failed ({ErrorType})", e.GetType().Name); throw; }
    }

    private static async Task RunAsync(int parentId, ILogger logger)
    {
        using var scope = logger.BeginScope("{Module}", "fans");
        using var parent = Process.GetProcessById(parentId);
        if (!ProductNames.IsServiceBeside(parent.MainModule?.FileName, Environment.ProcessPath ?? ""))
            throw new InvalidOperationException("Fan guard requires its service parent.");
        var watchdog = new FanHeartbeat(() =>
        {
            logger.LogError("Fan heartbeat expired; stopping the controller and restoring BIOS fan defaults");
            // Prevent a hung controller from resuming software writes after the BIOS handoff.
            try { if (!parent.HasExited) { parent.Kill(); parent.WaitForExit(1000); } }
            finally { HandBack(logger); }
        }, AwakeClock.Elapsed);
        Console.Out.WriteLine("ready"); Console.Out.Flush();
        Task<string?> read = Task.Run(Console.ReadLine);
        while (true)
        {
            await Task.WhenAny(read, Task.Delay(100));
            if (read.IsCompleted)
            {
                var line = await read;
                if (line == "stop") return;
                if (line is null) { logger.LogError("Service heartbeat stream closed; restoring BIOS fan defaults"); HandBack(logger); return; }
                if (line == "beat") { if (watchdog.Paused) logger.LogInformation("Fan control resumed after sleep"); watchdog.Beat(AwakeClock.Elapsed); }
                else if (line == "pause") { watchdog.Pause(); logger.LogInformation("Fans handed to the BIOS for sleep; the watchdog waits for the next beat"); }
                read = Task.Run(Console.ReadLine);
            }
            if (watchdog.Check(AwakeClock.Elapsed)) return;
        }
    }

    private static void HandBack(ILogger logger)
    {
        var result = LhmFanReset.RestoreAll();
        if (result.Confirmed || !result.HadBaseline) logger.LogInformation("{Handback}", result.Detail);
        else logger.LogError("Fans may not be back on BIOS control (headers {Headers}): {Handback}", string.Join(", ", result.Unconfirmed), result.Detail);
    }
}
