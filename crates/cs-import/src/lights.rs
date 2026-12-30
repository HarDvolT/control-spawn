//! Case lighting: effects, palettes, painted lights, sensor lights and where the parts sit on the picture.

use cs_model::Rgb;

use crate::json::Node;
use crate::read::*;

/// The most lights one part can have.
pub const MAX_LEDS: usize = 65_535;

choices! {
    /// The names match `cs_lighting::Effect`.
    Effect {
        Static = "Static", Breathing = "Breathing", Strobing = "Strobing", ColorCycle = "ColorCycle", RainbowWave = "RainbowWave",
        StarryNight = "StarryNight", Smart = "Smart", Music = "Music", Adaptive = "Adaptive", Off = "Off", Custom = "Custom",
        Aurora = "Aurora", Comet = "Comet", Fire = "Fire", OceanRipple = "OceanRipple", Plasma = "Plasma", Scanner = "Scanner",
        Rain = "Rain", Heartbeat = "Heartbeat", Candle = "Candle", LoadMeters = "LoadMeters",
    }
}

/// The names and the order in C#. Five effects had a second name there, "Gradient flow" for the rainbow among them.
const SAVED_EFFECTS: &[(&str, Effect)] = &[
    ("Static", Effect::Static),
    ("Breathing", Effect::Breathing),
    ("Strobing", Effect::Strobing),
    ("ColorCycle", Effect::ColorCycle),
    ("RainbowWave", Effect::RainbowWave),
    ("StarryNight", Effect::StarryNight),
    ("Smart", Effect::Smart),
    ("Music", Effect::Music),
    ("Adaptive", Effect::Adaptive),
    ("Off", Effect::Off),
    ("Custom", Effect::Custom),
    ("Aurora", Effect::Aurora),
    ("Comet", Effect::Comet),
    ("Fire", Effect::Fire),
    ("OceanRipple", Effect::OceanRipple),
    ("Plasma", Effect::Plasma),
    ("Scanner", Effect::Scanner),
    ("Rain", Effect::Rain),
    ("Heartbeat", Effect::Heartbeat),
    ("GradientFlow", Effect::RainbowWave),
    ("Candle", Effect::Candle),
    ("Sparkle", Effect::StarryNight),
    ("LoadMeters", Effect::LoadMeters),
    ("TemperatureFlow", Effect::Smart),
    ("AudioSpectrum", Effect::Music),
    ("ScreenAmbient", Effect::Adaptive),
];

impl Effect {
    /// As in the settings file, and as `cs_lighting` reads it.
    pub fn as_str(self) -> &'static str {
        Self::NAMES.iter().find(|(_, e)| *e == self).map_or("Static", |(name, _)| name)
    }
}

choices! {
    BuiltInPalette { Aurora = "Aurora", Fire = "Fire", Ocean = "Ocean", Spectrum = "Spectrum", Candle = "Candle" }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaletteStop {
    /// 0 to 1.
    pub at: f64,
    pub color: Rgb,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lighting {
    pub effect: Option<Effect>,
    pub color: Option<Rgb>,
    /// 0 to 1.
    pub brightness: Option<f64>,
    /// 0 to 2.
    pub speed: Option<f64>,
    /// `None` when the user never touched them. Each effect then has its own palette.
    pub options: Option<EffectOptions>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectOptions {
    pub palette: Option<BuiltInPalette>,
    /// The user's own colours. They go before `palette`.
    pub stops: Option<Vec<PaletteStop>>,
    /// Degrees, 0 to 360.
    pub angle: Option<f64>,
    /// 0.1 to 8.
    pub scale: Option<f64>,
    /// 0 to 1.
    pub intensity: Option<f64>,
    /// 1 to 8.
    pub comets: Option<u8>,
    /// 0.02 to 1.
    pub tail: Option<f64>,
    /// The heartbeat follows the processor's load.
    pub heartbeat_cpu: Option<bool>,
    /// Which parts take part, by device id.
    pub devices: Option<Vec<(String, bool)>>,
}

/// A place on the case picture, from 0 to 1, counted from the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaseMap {
    pub devices: Vec<Placement>,
    /// From when there was only one lamp.
    pub lamp: Option<Point>,
    pub lamps: Option<Vec<(String, Point)>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub device: String,
    /// `None` for the whole device.
    pub zone: Option<u32>,
    pub at: Point,
    /// 0.01 to 1.
    pub length: Option<f64>,
    /// Degrees, 0 to 360.
    pub rotation: Option<f64>,
    pub flip: Option<bool>,
    /// The lights sit in this many fan rings, up to 8. 0 is a straight line.
    pub rings: Option<u8>,
    /// Where the first ring sits, when it is away from the others.
    pub first_ring: Option<Point>,
}

/// A painted light that can be see-through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub color: Rgb,
    /// 0 shows the effect below, 255 hides it.
    pub alpha: u8,
}

/// Lights the user painted one by one. The place in the list is the number of the light, so a bad colour leaves a `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct LedLayers {
    pub custom: Option<Vec<Option<Rgb>>>,
    pub overlay: Option<Vec<Option<Rgba>>>,
    pub custom_enabled: Option<bool>,
}

choices! {
    /// The names match `cs_lighting::SensorStyle`.
    SensorStyle {
        Gradient = "ColourGradient", FillBar = "FillBar", BreathingSpeed = "BreathingSpeed", Brightness = "Brightness",
        Threshold = "Threshold",
    }
}

/// A part that shows a reading, such as a temperature.
#[derive(Debug, Clone, PartialEq)]
pub struct SensorLook {
    /// The name of the reading, such as `cpu.temperature` or `fan.2`.
    pub source: String,
    /// Always below `max`.
    pub min: f64,
    pub max: f64,
    pub style: Option<SensorStyle>,
    /// Starts at 0 and ends at 1.
    pub palette: Option<Vec<PaletteStop>>,
    /// Seconds, 0 to 5.
    pub smoothing: Option<f64>,
    /// From this reading on, the part pulses red.
    pub alert: Option<f64>,
    pub learn_range: Option<bool>,
    pub hysteresis: Option<f64>,
}

/// The readings today's app can show on a part, next to `fan.1` to `fan.255`.
const SOURCES: [&str; 22] = [
    "gpu.temperature",
    "gpu.hotspot",
    "gpu.memoryJunction",
    "gpu.load",
    "gpu.power",
    "gpu.clock",
    "gpu.vram",
    "gpu.fan",
    "cpu.temperature",
    "cpu.load",
    "cpu.power",
    "cpu.clock",
    "cpu.coreMax",
    "ram.use",
    "ram.temperature",
    "board.temperature",
    "network.down",
    "network.up",
    "disk.activity",
    "disk.temperature",
    "router.signal",
    "router.ping",
];

pub fn effect(node: &Node) -> Read<Effect> {
    choice(SAVED_EFFECTS)(node)
}

/// `options` is false for a part with a look of its own, which has none.
pub fn lighting(options: bool) -> impl Fn(&Node, &At) -> Option<Lighting> {
    move |node, at| {
        record(node, at, |r| Lighting {
            effect: r.field("effect").read(effect),
            color: r.field("color").read(color),
            brightness: r.field("brightness").read(within(0.0, 1.0)),
            speed: r.field("speed").read(within(0.0, 2.0)),
            options: if options { r.field("parameters").nullable().with(effect_options) } else { None },
        })
    }
}

fn effect_options(node: &Node, at: &At) -> Option<EffectOptions> {
    record(node, at, |r| EffectOptions {
        palette: r.field("palette").read(choice(BuiltInPalette::NAMES)),
        stops: r.field("stops").nullable().with(palette),
        angle: r.field("angle").read(within(0.0, 360.0)),
        scale: r.field("scale").read(within(0.1, 8.0)),
        intensity: r.field("intensity").read(within(0.0, 1.0)),
        comets: r.field("cometCount").read(whole(1, 8)),
        tail: r.field("tailLength").read(within(0.02, 1.0)),
        heartbeat_cpu: r.field("heartbeatCpu").read(flag),
        devices: r.field("devices").nullable().with(switches),
    })
}

/// On or off for each device.
pub fn switches(node: &Node, at: &At) -> Option<Vec<(String, bool)>> {
    pairs(node, at, 1024, id_key(MAX_ID), |node, at| at.keep(flag(node)))
}

/// Taken over whole or not at all: with a colour missing it would be another palette.
fn palette(node: &Node, at: &At) -> Option<Vec<PaletteStop>> {
    let before = at.count();
    let stops = list(node, at, 64, |node, at| {
        record(node, at, |r| {
            let place = r.field("position").required().read(within(0.0, 1.0));
            let color = r.field("color").required().read(color);
            Some(PaletteStop { at: place?, color: color? })
        })?
    })?;
    let in_order = stops.windows(2).all(|pair| pair[0].at < pair[1].at);
    if (2..=6).contains(&stops.len()) && in_order && at.count() == before {
        return Some(stops);
    }
    at.note(Why::BadPalette);
    None
}

pub fn point(node: &Node, at: &At) -> Option<Point> {
    record(node, at, xy)?
}

fn xy(r: &mut Record) -> Option<Point> {
    let x = r.field("x").required().read(within(0.0, 1.0));
    let y = r.field("y").required().read(within(0.0, 1.0));
    Some(Point { x: x?, y: y? })
}

pub fn case_map(node: &Node, at: &At) -> Option<CaseMap> {
    let seen = std::cell::RefCell::new(Vec::new());
    let place = |node: &Node, at: &At| {
        let placement = record(node, at, |r| {
            let device = r.field("device").required().read(id);
            let zone = r.field("zone").nullable();
            // Without its zone, a placement would move the whole device.
            let zone = if zone.is_there() { zone.read(whole(0, i64::from(i32::MAX))).map(Some) } else { Some(None) };
            let point = xy(r);
            let length = r.field("length").read(within(0.01, 1.0));
            let rotation = r.field("rotation").read(within(0.0, 360.0));
            let flip = r.field("flip").read(flag);
            let rings = r.field("rings").read(whole(0, 8));
            let first_ring = r.field("firstRing").nullable().with(self::point);
            Some(Placement { device: device?, zone: zone?, at: point?, length, rotation, flip, rings, first_ring })
        })??;
        let key = (placement.device.clone(), placement.zone);
        if seen.borrow().contains(&key) {
            at.note(Why::Duplicate);
            return None;
        }
        seen.borrow_mut().push(key);
        Some(placement)
    };
    record(node, at, |r| CaseMap {
        devices: r.field("devices").required().with(|n, at| list(n, at, 256, place)).unwrap_or_default(),
        lamp: r.field("lamp").nullable().with(point),
        lamps: r.field("lamps").nullable().with(|n, at| pairs(n, at, 256, id_key(MAX_ID), point)),
    })
}

pub fn colors(node: &Node, at: &At) -> Option<Vec<Option<Rgb>>> {
    places(node, at, MAX_LEDS, |node, at| at.keep(color(node)))
}

pub fn see_through_colors(node: &Node, at: &At) -> Option<Vec<Option<Rgba>>> {
    places(node, at, MAX_LEDS, |node, at| at.keep(rgba(node)))
}

/// `#RRGGBBAA`.
fn rgba(node: &Node) -> Read<Rgba> {
    let text = raw_text(node)?;
    let (color, alpha) = text.split_at_checked(7).ok_or(Why::BadColor)?;
    let digits = alpha.len() == 2 && alpha.bytes().all(|b| b.is_ascii_hexdigit());
    let alpha = u8::from_str_radix(alpha, 16).ok().filter(|_| digits).ok_or(Why::BadColor)?;
    Ok(Rgba { color: color.parse().map_err(|_| Why::BadColor)?, alpha })
}

pub fn led_layers(node: &Node, at: &At) -> Option<LedLayers> {
    record(node, at, |r| LedLayers {
        custom: r.field("custom").nullable().with(colors),
        overlay: r.field("overlay").nullable().with(see_through_colors),
        custom_enabled: r.field("customEnabled").read(flag),
    })
}

pub fn sensor_look(node: &Node, at: &At) -> Option<SensorLook> {
    record(node, at, |r| {
        let source = r.field("source").required().read(|node| {
            let name = raw_text(node)?;
            let fan = || whole_key::<u8>(1, 255)(name.strip_prefix("fan.").unwrap_or_default()).is_ok();
            if SOURCES.contains(&name) || fan() { Ok(name.to_owned()) } else { Err(Why::UnknownChoice) }
        });
        let min = r.field("min").required().read(any_number);
        let max = r.field("max").required().read(any_number);
        let style = r.field("style").read(choice(SensorStyle::NAMES));
        let palette = r.field("palette").nullable().with(|node, at| {
            let stops = palette(node, at)?;
            let full = stops.first().is_some_and(|s| s.at == 0.0) && stops.last().is_some_and(|s| s.at == 1.0);
            if full { Some(stops) } else { at.keep(Err(Why::BadPalette)) }
        });
        let smoothing = r.field("smoothing").read(within(0.0, 5.0));
        let alert =
            r.field("alert").nullable().with(|node, at| record(node, at, |r| r.field("threshold").required().read(any_number))?);
        let learn_range = r.field("autoLearn").read(flag);
        let hysteresis = r.field("hysteresis").read(within(0.0, f64::MAX));
        let (min, max) = (min?, max?);
        if min >= max || !(max - min).is_finite() {
            r.note_at("max", Why::OutOfRange);
            return None;
        }
        Some(SensorLook { source: source?, min, max, style, palette, smoothing, alert, learn_range, hysteresis })
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes<T>(got: &Import<T>) -> Vec<(&str, Why)> {
        got.notes.iter().map(|n| (n.at.as_str(), n.why)).collect()
    }

    #[test]
    fn effects_with_two_names_become_one() {
        let read = |text: &str| import(text, |n, at| at.keep(effect(n))).value;
        for (text, want) in [
            (r#""GradientFlow""#, Effect::RainbowWave),
            (r#""gradientflow""#, Effect::RainbowWave),
            ("19", Effect::RainbowWave),
            (r#""ScreenAmbient""#, Effect::Adaptive),
            ("25", Effect::Adaptive),
        ] {
            assert_eq!(read(text), Some(want), "{text}");
        }
        assert_eq!(read(r#""Disco""#), None);
        assert_eq!(read("26"), None);
        assert_eq!(Effect::OceanRipple.as_str(), "OceanRipple");
        for (name, effect) in Effect::NAMES {
            assert!(SAVED_EFFECTS.contains(&(name, *effect)), "{name}");
        }
    }

    #[test]
    fn a_broken_palette_is_left_out_whole() {
        let got = import(
            r##"{"effect":"Aurora","color":"#29FCA8","brightness":1.5,"speed":1,
                "parameters":{"palette":"Fire","stops":[{"position":0,"color":"#000000"},{"position":1,"color":"red"}],"angle":45,"cometCount":9}}"##,
            lighting(true),
        );
        assert_eq!(
            notes(&got),
            [
                ("brightness", Why::OutOfRange),
                ("parameters.stops[1].color", Why::BadColor),
                ("parameters.stops", Why::BadPalette),
                ("parameters.cometCount", Why::OutOfRange),
            ]
        );
        let lighting = got.value.unwrap();
        assert_eq!((lighting.effect, lighting.brightness, lighting.speed), (Some(Effect::Aurora), None, Some(1.0)));
        let options = lighting.options.unwrap();
        assert_eq!((options.palette, options.stops, options.angle), (Some(BuiltInPalette::Fire), None, Some(45.0)));
    }

    #[test]
    fn a_painted_light_keeps_its_place() {
        let got = import(r##"{"custom":["#FF0000",5,"#0000FF"],"overlay":["#FF000080","#FF0000","#ÿ00000é0"]}"##, led_layers);
        assert_eq!(notes(&got), [("custom[1]", Why::WrongType), ("overlay[1]", Why::BadColor), ("overlay[2]", Why::BadColor)]);
        let layers = got.value.unwrap();
        assert_eq!(layers.custom.unwrap()[2], Some(Rgb { r: 0, g: 0, b: 255 }));
        assert_eq!(layers.overlay.unwrap()[0], Some(Rgba { color: Rgb { r: 255, g: 0, b: 0 }, alpha: 128 }));
    }

    #[test]
    fn a_placement_without_its_zone_does_not_move_the_whole_device() {
        let got = import(
            r#"{"devices":[{"device":"board","x":0.1,"y":0.2,"zone":0,"rings":3},{"device":"board","x":0.1,"y":0.2,"zone":"left"},
                {"device":"board","x":0.3,"y":0.2,"zone":0},{"device":"board","x":0.3,"y":0.2}],"lamps":{"lamp:11":{"x":0.5}}}"#,
            case_map,
        );
        assert_eq!(
            notes(&got),
            [("devices[1].zone", Why::WrongType), ("devices[2]", Why::Duplicate), ("lamps[0].y", Why::Missing)]
        );
        let map = got.value.unwrap();
        assert_eq!(map.devices.iter().map(|d| d.zone).collect::<Vec<_>>(), [Some(0), None]);
        assert_eq!(map.lamps, Some(vec![]));
    }

    #[test]
    fn a_sensor_light_needs_a_known_reading_and_a_range() {
        let read = |text: &str| import(text, sensor_look);
        let good = read(r#"{"source":"fan.2","min":0,"max":3000,"style":"FillBar","smoothing":9,"alert":{"threshold":90}}"#);
        assert_eq!(notes(&good), [("smoothing", Why::OutOfRange)]);
        let look = good.value.unwrap();
        assert_eq!((look.style, look.smoothing, look.alert), (Some(SensorStyle::FillBar), None, Some(90.0)));
        assert_eq!(read(r#"{"source":"fan.0","min":0,"max":1}"#).value, None);
        assert_eq!(notes(&read(r#"{"source":"cpu.load","min":5,"max":5}"#)), [("max", Why::OutOfRange)]);
        assert_eq!(notes(&read(r#"{"source":"cpu.load","min":0}"#)), [("max", Why::Missing)]);
    }
}
