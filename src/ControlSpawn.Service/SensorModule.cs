using ControlSpawn.Hardware;
using ControlSpawn.Core;
using ControlSpawn.Core.Ipc;
namespace ControlSpawn.Service;
public sealed partial class ServiceRuntime
{
    /// <summary>A whole round (every device the fans wait on) this slow is logged, since single slow devices can add up.</summary>
    internal static readonly TimeSpan SlowRound = TimeSpan.FromMilliseconds(1500);
    internal static string? SlowRoundMessage(TimeSpan took) =>
        took >= SlowRound ? $"Sensor round took {took.TotalMilliseconds:0} ms." : null;

    private sealed class SensorModule(ServiceRuntime runtime) : HostedModule("sensors", ok => runtime.ModuleHealth("sensors", ok))
    {
        protected override async Task ExecuteAsync(CancellationToken token)
        {
            runtime.warnings["sensors"] = "Sensors are starting.";
            using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
            // Its own timer, because a local hardware read can block this loop and the fan writes waiting on its lock.
            var stalls = (runtime.sensors as LhmSensorSource)?.Stalls;
            using var stallTimer = stalls is null ? null : new Timer(_ =>
            {
                if (stalls.Check() is { } stuck) ControlSpawnLog.Warning("sensors", stuck);
            }, null, TimeSpan.FromMilliseconds(250), TimeSpan.FromMilliseconds(250));
            do
            {
                HardwareSnapshot next;
                long roundStarted = System.Diagnostics.Stopwatch.GetTimestamp();
                try { next = SensorProjection.ReadSnapshot(runtime.sensors); runtime.warnings.TryRemove("sensors", out _); }
                catch (Exception e) { next = new(DateTimeOffset.UtcNow, [], false); runtime.warnings["sensors"] = "Sensor read failed."; ControlSpawnLog.Failure("sensors", e); }
                if (SlowRoundMessage(System.Diagnostics.Stopwatch.GetElapsedTime(roundStarted)) is { } slowRound) ControlSpawnLog.Warning("sensors", slowRound);
                if (runtime.sensors.GpuSensorsMissing)
                    runtime.warnings["gpu-sensors"] = "GPU sensors stopped answering, so fans run at full speed until they come back.";
                else runtime.warnings.TryRemove("gpu-sensors", out _);
                var value = Volatile.Read(ref runtime.settings);
                lock (runtime.stateGate)
                {
                    runtime.snapshot = next;
                    runtime.processLoads = runtime.processTelemetry?.Latest;
                    runtime.sensorCycle = runtime.clock.Elapsed;
                    runtime.inputs.Temperature = next.Temperature(SensorCategory.Cpu) ?? double.NaN;
                    var system = StateAssembler.Assemble(next, value, runtime.controls.Headers, [], null, null, new(runtime.mock, false, [], runtime.failsafe)).System;
                    if (next.Success && system.ThermalThrottling is { } throttled)
                    {
                        runtime.thermalObservedSince ??= next.Timestamp;
                        if (throttled && runtime.lastThermalThrottle != true) runtime.thermalEpisodes++;
                        runtime.lastThermalThrottle = throttled;
                    }
                    if (next.Success && (runtime.sampleHistory.Count == 0 || runtime.sampleHistory.Last().Timestamp < next.Timestamp))
                    {
                        runtime.sampleHistory.Enqueue(new(next.Timestamp, system.CpuLoad, system.CpuTemp, system.GpuLoad,
                            system.GpuTemp, runtime.routerState?.PingMs, system.NetDownMbps, system.NetUpMbps,
                            FanMap.Discover(next.Sensors, runtime.controls.Headers).ToDictionary(f => f.Header,
                                f => next.Sensors.FirstOrDefault(s => s.Category == SensorCategory.Motherboard && s.Kind == "Fan" && s.Id.EndsWith($"/fan/{f.Header - 1}"))?.Value),
                            system.Disks.FirstOrDefault()?.ReadMBps, runtime.routerState?.Rsrp5g, runtime.routerState?.Sinr5g));
                        while (runtime.sampleHistory.Count > 3600) runtime.sampleHistory.Dequeue();
                    }
                    Volatile.Write(ref runtime.reactive, new(system.CpuLoad ?? 0, system.GpuLoad ?? 0,
                        system.RamTotalGb > 0 ? (system.RamUsedGb ?? 0) / system.RamTotalGb.Value : 0,
                        system.CpuTemp ?? double.NaN, system.GpuTemp ?? double.NaN));
                }
            } while (await timer.WaitForNextTickAsync(token));
        }
    }
}
