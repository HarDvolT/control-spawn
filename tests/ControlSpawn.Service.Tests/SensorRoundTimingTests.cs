using Xunit;

namespace ControlSpawn.Service.Tests;

public sealed class SensorRoundTimingTests
{
    [Fact]
    public void OnlyASlowRoundIsLogged()
    {
        Assert.Null(ServiceRuntime.SlowRoundMessage(TimeSpan.FromMilliseconds(1499)));
        Assert.Equal("Sensor round took 2104 ms.", ServiceRuntime.SlowRoundMessage(TimeSpan.FromMilliseconds(2104)));
    }
}
