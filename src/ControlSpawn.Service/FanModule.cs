using ControlSpawn.Core.Ipc;
using ControlSpawn.Core;
using ControlSpawn.Hardware;
namespace ControlSpawn.Service;
public sealed partial class ServiceRuntime
{
    private sealed class FanModule(ServiceRuntime runtime) : HostedModule("fans", ok => runtime.ModuleHealth("fans", ok))
    {
        private const string ReadOnlyWarning = "Fan control is off: this board hasn't been verified yet, so your BIOS keeps control of the fans.";
        protected override async Task ExecuteAsync(CancellationToken token)
        {
            var previous = runtime.clock.Elapsed;
            using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
            bool wrote = false; Exception? loggedStartError = null;
            try
            {
                do
                lock (runtime.powerGate) // A suspend notice waits for this tick, then hands back; no tick runs between.
                {
                    HardwareSnapshot next; TimeSpan cycle;
                    lock (runtime.stateGate) { next = runtime.snapshot; cycle = runtime.sensorCycle; }
                    if (cycle < TimeSpan.Zero) continue; // No software writes until sensors and the watchdog are ready.
                    // Asleep, or awake without a sensor round read wholly after the wake: the BIOS keeps the fans.
                    if (runtime.asleep || cycle < runtime.wokeAt + TimeSpan.FromSeconds(1)) continue;
                    if (runtime.controls.Headers.Count == 0) runtime.warnings["fans-readonly"] = ReadOnlyWarning;
                    else runtime.warnings.TryRemove("fans-readonly", out _);
                    if (runtime.enableFanGuard)
                    {
                        runtime.fanGuard ??= new(() => new FanGuardProcess());
                        // Ensure never waits for a guard to start. Until one is ready, the BIOS keeps the fans.
                        runtime.guardReady = runtime.fanGuard.Ensure();
                        if (!runtime.guardReady)
                        {
                            if (runtime.fanGuard.LastStartError is { } error && !ReferenceEquals(error, loggedStartError)) { loggedStartError = error; ControlSpawnLog.Failure("fans", error); }
                            if (wrote) { runtime.RestoreDefaults(); wrote = false; }
                            if (runtime.fanGuard.Restarts > 0 || runtime.fanGuard.LastStartError is not null) runtime.warnings["fanguard"] = FanGuardKeeper.Warning;
                            continue;
                        }
                        runtime.warnings.TryRemove("fanguard", out _);
                    }
                    var value = Volatile.Read(ref runtime.settings);
                    var configured = new HashSet<int>();
                    foreach (var group in value.Fans)
                    {
                        int header = group.Key == "Radiator" ? 2 : 6;
                        if (runtime.controls.Headers.Contains(header)) { configured.Add(header); runtime.fans.Configure(header, runtime.WithMeasuredFloor(header, group.Value.ToSettings(value.FanProfiles))); }
                    }
                    foreach (var group in value.HeaderFans)
                        if (runtime.controls.Headers.Contains(group.Key) && group.Key != 7) { configured.Add(group.Key); runtime.fans.Configure(group.Key, runtime.WithMeasuredFloor(group.Key, group.Value.ToSettings(value.FanProfiles))); }
                    // A header whose fan was removed from the settings goes back to the BIOS.
                    foreach (int header in runtime.controls.Headers)
                        if (header != 7 && !configured.Contains(header)) runtime.fans.Release(header);
                    bool fresh = runtime.clock.Elapsed - cycle < TimeSpan.FromSeconds(2);
                    runtime.fanGuard?.Resume();
                    if (!fresh) next = next with { Success = false };
                    runtime.fans.Apply(next, runtime.clock.Elapsed - previous); previous = runtime.clock.Elapsed; wrote = true;
                    // A guard that died since Ensure: hand back to the BIOS (finally below) and start a new one on the retry.
                    try { if (fresh) runtime.fanGuard?.Beat(); }
                    catch (IOException) { runtime.warnings["fanguard"] = FanGuardKeeper.Warning; throw; }
                    if (fresh) runtime.WatchForStalls(next);
                    var required = next.Temperature(SensorCategory.Cpu).HasValue && value.Fans.Values.All(f => FanCurveEngine.SelectTemperature(next, f.Source).HasValue);
                    lock (runtime.stateGate)
                    {
                        bool failsafe = runtime.safety.Observe(next, required);
                        if (failsafe && !runtime.failsafe) { runtime.TriggerLightingEvent(LightingEventKind.FanFailsafe); runtime.RecordFailsafe(true); }
                        runtime.failsafe = failsafe;
                    }
                } while (await timer.WaitForNextTickAsync(token));
            }
            finally { runtime.RestoreDefaults(); }
        }
    }
}
