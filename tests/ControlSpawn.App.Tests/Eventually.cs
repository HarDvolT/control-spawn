namespace ControlSpawn.App.Tests;

/// <summary>Waits for something that happens a moment later. A fixed delay fails when the build machine is busy.</summary>
internal static class Eventually
{
    public static async Task True(Func<bool> condition)
    {
        // Counted in turns and not by the clock. Tests that block can hold every thread for longer than 5 seconds. What
        // we wait for is held up too then, and by the clock we would give up before it had its first turn.
        for (int turn = 0; turn < 500 && !condition(); turn++) await Task.Delay(10);
        Assert.True(condition(), "It didn't happen in 500 turns of 10 ms.");
    }
}
