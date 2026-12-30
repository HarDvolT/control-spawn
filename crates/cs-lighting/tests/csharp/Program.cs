// Draws frames with the C# effects, for ../csharp.rs to compare with. See README.md.
using System.Text.Json;
using ControlSpawn.Core;
using ControlSpawn.Core.Ipc;
using ControlSpawn.Lighting;

static string Hex(IEnumerable<RgbColor> colors) => string.Concat(colors.Select(c => $"{c.R:X2}{c.G:X2}{c.B:X2}"));

// The places come from the real case map: the pump ring, some fan lights, a memory stick and the graphics card.
var board = new RgbDeviceState("board", "Board", "Motherboard", true, true, 86,
    [new("Board", "Single", 0, 2, 2, 2), new("Header 1", "Linear", 2, 48, 0, 120), new("Header 2", "Linear", 50, 36, 0, 120)]);
var ram = new RgbDeviceState("ram", "RAM", "RAM", true, true, 10);
var gpu = new RgbDeviceState("gpu", "GPU", "GPU", true, true, 5);
RgbDeviceState[] all = [board, ram, gpu];
MapPoint[] Places(RgbDeviceState d) => CaseMap.Positions(d, CaseMap.Placement(null, d, all));
var parts = new Dictionary<string, (string Kind, MapPoint[] Leds)>
{
    ["board"] = ("Motherboard", Places(board).Where((_, i) => i % 5 == 0).ToArray()),
    ["ram"] = ("RAM", Places(ram)),
    ["gpu"] = ("GPU", Places(gpu)),
};

var input = new ReactiveFrame(55, 80, 0.62, 61, 74.5, [0.2, 0.5, 0.95, 0.7], 0.3, new(10, 30, 60), new(60, 200, 40), new(250, 20, 10));
PaletteStop[] own = [new(0.1, "#FF0000"), new(0.35, "#00FF40"), new(0.8, "#2010FF")];
var frames = new List<object>();
foreach (var effect in Enum.GetValues<LightingEffect>())
    foreach (var (part, (kind, leds)) in parts)
    {
        void Add(double time, double speed, double brightness, EffectParameters p) => frames.Add(new
        {
            effect = effect.ToString(), part, time, speed, brightness, palette = p.Stops is null ? p.Palette : "own", angle = p.Angle,
            scale = p.Scale, intensity = p.Intensity, comets = p.CometCount, tail = p.TailLength, beatWithCpu = p.HeartbeatCpu,
            colors = Hex(SpatialEffects.Render(new("Frame", effect, new(255, 77, 26), speed, brightness), p, time, leds, part, kind, input)),
        });
        var usual = new EffectParameters { Palette = Palettes.ForEffect(effect) };
        Add(0.15, 1, 1, usual);
        Add(7.9, 1, 1, usual);
        Add(3601.3, 1.4, 0.7, usual with { Stops = own, Angle = 35, Scale = 1.7, Intensity = 0.9, CometCount = 3, TailLength = 0.6, HeartbeatCpu = true });
    }

var normal = Enumerable.Repeat(new RgbColor(10, 20, 30), 12).ToArray();
var sensors = new List<object>();
foreach (var style in Enum.GetValues<SensorStyle>())
    foreach (var value in new[] { 31.5, 58, 77.7, 91 })
        sensors.Add(new { style = style.ToString(), value, time = 12.3, brightness = 0.8,
            colors = Hex(new SensorLighting().Render("gpu", new("gpu.temperature", 35, 85, style, null, 0.5, new(90)), value, 12.3, normal, 0.8)) });

var flashes = new List<object>();
foreach (var kind in Enum.GetValues<LightingEventKind>())
    foreach (var age in new[] { 0.05, 0.75, 1.5, 2.6 })
    {
        var events = new EventEffects(); events.Trigger(kind, 100);
        var leds = parts["board"].Leds;
        flashes.Add(new { kind = kind.ToString(), age, colors = Hex(events.Composite(Enumerable.Repeat(new RgbColor(10, 30, 50), leds.Length).ToArray(), leds, 100 + age, new())) });
    }

// One frame a line, so a change is easy to see.
static string Lines(IEnumerable<object> items) => "[\n" + string.Join(",\n", items.Select(i => JsonSerializer.Serialize(i))) + "\n]";
var places = JsonSerializer.Serialize(parts.ToDictionary(p => p.Key, p => p.Value.Leds.Select(l => new[] { l.X, l.Y })));
File.WriteAllText(args[0], $"{{\"places\":{places},\n\"frames\":{Lines(frames)},\n\"sensors\":{Lines(sensors)},\n\"flashes\":{Lines(flashes)}}}\n");
Console.WriteLine($"{frames.Count} frames, {sensors.Count} sensor frames, {flashes.Count} flashes");
