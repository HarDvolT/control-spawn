//! One line in, one line out.

use cs_model::{Brightness, Kelvin, LightState, Rgb};
use serde_json::{Value, json};

/// How long a change takes to fade, in milliseconds. Same as today's app. A bulb accepts 30 or more.
const FADE: u32 = 100;
/// What these bulbs can show. Outside it they refuse the command.
const KELVIN: (u16, u16) = (1700, 6500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Color(Rgb),
    Kelvin(Kelvin),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Power(bool),
    Tone(Tone),
    Brightness(Brightness),
    Read,
}

impl Command {
    pub fn method(&self) -> &'static str {
        match self {
            Command::Power(_) => "set_power",
            Command::Tone(Tone::Color(_)) => "set_rgb",
            Command::Tone(Tone::Kelvin(_)) => "set_ct_abx",
            Command::Brightness(_) => "set_bright",
            Command::Read => "get_prop",
        }
    }

    pub fn encode(&self, id: u64) -> Vec<u8> {
        let params = match self {
            Command::Power(on) => json!([if *on { "on" } else { "off" }, "smooth", FADE]),
            Command::Tone(Tone::Color(c)) => json!([u32::from_be_bytes([0, c.r, c.g, c.b]), "smooth", FADE]),
            Command::Tone(Tone::Kelvin(k)) => json!([k.get().clamp(KELVIN.0, KELVIN.1), "smooth", FADE]),
            Command::Brightness(b) => json!([b.get(), "smooth", FADE]),
            Command::Read => json!(["power", "bright", "rgb", "ct", "color_mode"]),
        };
        let mut line = json!({ "id": id, "method": self.method(), "params": params }).to_string().into_bytes();
        line.extend_from_slice(b"\r\n");
        line
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// The bulb did it. `reading` is there when we asked for one.
    Done { id: u64, reading: Option<Reading> },
    /// The bulb said no. That is an answer: the lamp is there.
    Refused { id: u64, why: String },
    /// Something changed, also by somebody else. Only the changed values are in it.
    Changed(Reading),
}

/// What a bulb said. A value it didn't send, or that makes no sense, is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    pub on: Option<bool>,
    pub brightness: Option<Brightness>,
    pub rgb: Option<Rgb>,
    pub kelvin: Option<Kelvin>,
    /// 1 colour, 2 white, 3 hue and saturation.
    pub mode: Option<u8>,
}

impl Reading {
    fn from(get: impl Fn(usize, &str) -> Option<u32>, power: Option<&str>) -> Self {
        Self {
            on: power.and_then(|p| match p {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            }),
            brightness: get(1, "bright").and_then(|b| u8::try_from(b).ok()).and_then(|b| b.try_into().ok()),
            rgb: get(2, "rgb").filter(|c| *c <= 0xFF_FFFF).map(|c| {
                let [_, r, g, b] = c.to_be_bytes();
                Rgb { r, g, b }
            }),
            kelvin: get(3, "ct").and_then(|k| u16::try_from(k).ok()).and_then(|k| k.try_into().ok()),
            mode: get(4, "color_mode").and_then(|m| u8::try_from(m).ok()).filter(|m| (1..=3).contains(m)),
        }
    }

    /// Newer values win, absent ones leave the old.
    pub fn merge(&mut self, newer: &Reading) {
        self.on = newer.on.or(self.on);
        self.brightness = newer.brightness.or(self.brightness);
        self.rgb = newer.rgb.or(self.rgb);
        self.kelvin = newer.kelvin.or(self.kelvin);
        self.mode = newer.mode.or(self.mode);
    }

    /// The bulb remembers its last colour and its last white. Only the one it shows now counts.
    pub fn state(&self) -> LightState {
        LightState {
            on: self.on,
            brightness: self.brightness,
            color: self.rgb.filter(|_| matches!(self.mode, Some(1 | 3))),
            kelvin: self.kelvin.filter(|_| self.mode == Some(2)),
        }
    }
}

/// Bulbs send numbers as text or as numbers, depending on their software.
fn number(value: &Value) -> Option<u32> {
    match value {
        Value::String(text) => text.parse().ok(),
        other => other.as_u64().and_then(|n| n.try_into().ok()),
    }
}

/// Reads one line. None for anything we don't understand: a strange line is no reason to drop a lamp.
pub fn read_line(line: &[u8]) -> Option<Message> {
    let json: Value = serde_json::from_slice(line).ok()?;
    let Some(id) = json.get("id").and_then(Value::as_u64) else {
        let params = json.get("params").filter(|_| json.get("method").and_then(Value::as_str) == Some("props"))?;
        let power = params.get("power").and_then(Value::as_str);
        return Some(Message::Changed(Reading::from(|_, name| params.get(name).and_then(number), power)));
    };
    if let Some(error) = json.get("error") {
        let why = error.get("message").and_then(Value::as_str).unwrap_or("no reason given");
        // It ends up on screen and in the log, and it comes from outside.
        let why = why.chars().filter(|c| !c.is_control()).take(120).collect();
        return Some(Message::Refused { id, why });
    }
    let values = json.get("result")?.as_array()?;
    let reading =
        (values.len() == 5).then(|| Reading::from(|i, _| values.get(i).and_then(number), values.first().and_then(Value::as_str)));
    Some(Message::Done { id, reading })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(command: Command) -> String {
        String::from_utf8(command.encode(7)).unwrap()
    }

    #[test]
    fn commands_are_the_same_bytes_as_todays_app() {
        let color = Command::Tone(Tone::Color(Rgb { r: 1, g: 2, b: 3 }));
        assert_eq!(text(color), "{\"id\":7,\"method\":\"set_rgb\",\"params\":[66051,\"smooth\",100]}\r\n");
        assert_eq!(text(Command::Power(false)), "{\"id\":7,\"method\":\"set_power\",\"params\":[\"off\",\"smooth\",100]}\r\n");
        let bright = Command::Brightness(50.try_into().unwrap());
        assert_eq!(text(bright), "{\"id\":7,\"method\":\"set_bright\",\"params\":[50,\"smooth\",100]}\r\n");
    }

    #[test]
    fn a_white_the_bulb_cannot_show_becomes_the_nearest_it_can() {
        for (asked, sent) in [(1000, "[1700,"), (4000, "[4000,"), (12000, "[6500,")] {
            let line = text(Command::Tone(Tone::Kelvin(asked.try_into().unwrap())));
            assert!(line.contains(sent), "{line}");
        }
    }

    #[test]
    fn reads_values_as_text_or_as_numbers() {
        let texts = read_line(br#"{"id":3,"result":["on","40","16711680","4000","1"]}"#);
        let numbers = read_line(br#"{"id":3,"result":["on",40,16711680,4000,1]}"#);
        assert_eq!(texts, numbers);
        let Some(Message::Done { id: 3, reading: Some(reading) }) = texts else { panic!("{texts:?}") };
        let state = reading.state();
        assert_eq!((state.on, state.color, state.kelvin), (Some(true), Some(Rgb { r: 255, g: 0, b: 0 }), None));
    }

    #[test]
    fn a_change_brings_only_what_changed() {
        let Some(Message::Changed(change)) = read_line(br#"{"method":"props","params":{"color_mode":"2","ct":"2700"}}"#) else {
            panic!()
        };
        let mut shown = Reading { on: Some(true), rgb: Some(Rgb { r: 9, g: 9, b: 9 }), mode: Some(1), ..Reading::default() };
        shown.merge(&change);
        let state = shown.state();
        assert_eq!((state.on, state.color, state.kelvin.map(Kelvin::get)), (Some(true), None, Some(2700)));
    }

    #[test]
    fn nonsense_is_absent_and_never_a_made_up_value() {
        for line in [&b""[..], b"hello", b"[]", b"{}", br#"{"id":"x"}"#, br#"{"id":1}"#, br#"{"method":"other","params":{}}"#] {
            assert_eq!(read_line(line), None);
        }
        let Some(Message::Done { reading: Some(reading), .. }) =
            read_line(br#"{"id":1,"result":["maybe","0","-5","99999","7"]}"#)
        else {
            panic!()
        };
        assert_eq!(reading, Reading::default());
    }
}
