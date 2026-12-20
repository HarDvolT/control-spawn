using ControlSpawn.Core;

namespace ControlSpawn.Hardware;

/// <summary>
/// Reads hardware that can take seconds to answer (storage SMART, network) on its own thread, so a slow disk can never
/// hold up the sensor round the fan loop and the fan guard wait on. On 2026-12-20 storage reads of 1–2 s made that
/// round late 7 times in 24 h, and each time the guard ended the service and the fans went to BIOS full speed.
/// Fan curves never use these readings. <see cref="Latest"/> never blocks: it returns the last finished read.
/// </summary>
public sealed class BackgroundSensorReader
{
    private readonly Func<IReadOnlyList<SensorReading>> read;
    private readonly TimeSpan every;
    private readonly ManualResetEventSlim stop = new(false);
    private readonly Thread thread;
    private IReadOnlyList<SensorReading> latest = [];
    private string? lastError;

    public BackgroundSensorReader(string name, Func<IReadOnlyList<SensorReading>> read, TimeSpan every)
    {
        this.read = read; this.every = every;
        thread = new Thread(Run) { IsBackground = true, Name = $"Control Spawn {name} sensors" };
    }

    public IReadOnlyList<SensorReading> Latest => Volatile.Read(ref latest);

    public void Start() => thread.Start();

    /// <summary>True when the thread ended within <paramref name="timeout"/>. False means a read is still stuck.</summary>
    public bool Stop(TimeSpan timeout)
    {
        stop.Set();
        return !thread.IsAlive || thread.Join(timeout);
    }

    private void Run()
    {
        do
        {
            try { Volatile.Write(ref latest, read()); lastError = null; }
            catch (Exception e)
            {
                // Once per kind of error, so a disk that keeps failing does not fill the log every second.
                if (e.GetType().Name != lastError) { lastError = e.GetType().Name; ControlSpawnLog.Failure("sensors", e); }
            }
        } while (!stop.Wait(every));
    }
}
