namespace ControlSpawn.App.Tests;

/// <summary>Waits for something that happens a moment later. A fixed delay fails when the build machine is busy.</summary>
internal static class Eventually
{
    public static async Task True(Func<bool> condition)
    {
        for (var until = DateTime.UtcNow.AddSeconds(5); !condition() && DateTime.UtcNow < until;) await Task.Delay(10);
        Assert.True(condition(), "It didn't happen within 5 seconds.");
    }
}
