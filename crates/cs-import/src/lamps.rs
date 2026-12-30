//! The lamps, without their tokens: those are in the secrets folder, which `cs migrate` moves.

use cs_model::{Brightness, Kelvin, Rgb};

use crate::json::Node;
use crate::lights::{Point, point};
use crate::read::*;

choices! {
    /// Where a lamp gets its colour.
    Follow {
        /// Its own colour or white.
        Own = "own",
        Pc = "pc",
        /// The average colour of the PC's lights.
        Average = "average",
        /// The colour at its place on the case picture.
        Map = "map",
    }
}
choices! {
    /// How the app talks to the lamp.
    Transport { Miio = "miio", Yeelight = "yeelight" }
}

/// How a lamp should look.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LampLook {
    pub on: Option<bool>,
    pub brightness: Option<Brightness>,
    pub color: Option<Rgb>,
    /// When it is there, the lamp is white and `color` is only remembered.
    pub kelvin: Option<Kelvin>,
    pub follow: Option<Follow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lamp {
    /// `lamp:<number>`, or `unresolved` before the lamp was ever found.
    pub id: Option<String>,
    pub name: Option<String>,
    pub look: LampLook,
    /// The number Mi Home gave it.
    pub device_id: Option<u32>,
    pub host: Option<String>,
    pub last_host: Option<String>,
    pub place: Option<Point>,
    pub transport: Option<Transport>,
}

fn look(r: &mut Record) -> LampLook {
    LampLook {
        on: r.field("on").read(flag),
        brightness: r.field("brightness").read(brightness),
        color: r.field("color").read(color),
        // The range today's app accepts. A lamp may take less.
        kelvin: r.field("kelvin").nullable().read(kelvin(1700, 6500)),
        follow: r.field("follow").read(choice(Follow::NAMES)),
    }
}

fn brightness(node: &Node) -> Read<Brightness> {
    whole::<u8>(1, 100)(node)?.try_into().map_err(|_| Why::OutOfRange)
}

fn kelvin(min: i64, max: i64) -> impl Fn(&Node) -> Read<Kelvin> {
    move |node| whole::<u16>(min, max)(node)?.try_into().map_err(|_| Why::OutOfRange)
}

/// A scene stores a whole lamp, but only its look means something there.
pub fn lamp_look(node: &Node, at: &At) -> Option<LampLook> {
    record(node, at, |r| {
        r.ignore(&["id", "name", "host", "lastHost", "deviceId", "mapPoint", "transport"]);
        look(r)
    })
}

pub fn lamp(node: &Node, at: &At) -> Option<Lamp> {
    record(node, at, |r| {
        let mut lamp = Lamp {
            id: r.field("id").read(id),
            name: r.field("name").read(text(100)),
            look: look(r),
            device_id: r.field("deviceId").nullable().read(whole(1, i64::from(u32::MAX) - 1)),
            host: r.field("host").nullable().read(host),
            last_host: r.field("lastHost").nullable().read(host),
            place: r.field("mapPoint").nullable().with(point),
            transport: r.field("transport").read(choice(Transport::NAMES)),
        };
        // The number says which token belongs to it. If the two disagree, asking for the token again beats using a wrong one.
        if let (Some(id), Some(number)) = (&lamp.id, lamp.device_id)
            && *id != format!("lamp:{number}")
        {
            r.note_at("deviceId", Why::Mismatch);
            lamp.device_id = None;
        }
        lamp
    })
}

pub fn lamps(node: &Node, at: &At) -> Option<Vec<Lamp>> {
    let seen = std::cell::RefCell::new(Vec::new());
    list(node, at, 256, |node, at| {
        let lamp = lamp(node, at)?;
        if lamp.id.is_some() {
            if seen.borrow().contains(&lamp.id) {
                at.note(Why::Duplicate);
                return None;
            }
            seen.borrow_mut().push(lamp.id.clone());
        }
        Some(lamp)
    })
}

/// What the app last left a lamp showing. After a restart, a difference means that someone else changed it.
#[derive(Debug, Clone, PartialEq)]
pub struct LeftLamp {
    pub on: Option<bool>,
    pub brightness: Option<Brightness>,
    /// When it showed a colour that stood still.
    pub color: Option<Rgb>,
    /// When it showed white.
    pub kelvin: Option<Kelvin>,
    /// Its colour was changing all the time, so there is nothing to compare.
    pub moving: bool,
}

/// `lamps-left.json`, by lamp id.
pub fn lamps_left(text: &str) -> Import<Vec<(String, LeftLamp)>> {
    import(text, |node, at| pairs(node, at, 256, id_key(MAX_ID), left))
}

fn left(node: &Node, at: &At) -> Option<LeftLamp> {
    record(node, at, |r| {
        let moving = r.field("moving").required().read(flag)?;
        r.field("reading").required().with(|node, at| {
            record(node, at, |r| {
                r.ignore(&["isWhite", "hex", "kelvin", "rgb"]);
                // 1 and 3 are two ways to say colour. The field that doesn't belong to the mode holds something old.
                let mode = r.field("mode").required().read(whole::<u8>(1, 3));
                let packed = |node: &Node| {
                    let [_, r, g, b] = whole::<u32>(0, 0xFF_FFFF)(node)?.to_be_bytes();
                    Ok(Rgb { r, g, b })
                };
                LeftLamp {
                    on: r.field("on").required().read(flag),
                    brightness: r.field("brightness").required().read(brightness),
                    color: if mode.is_some_and(|m| m != 2) && !moving { r.field("rgb").required().read(packed) } else { None },
                    kelvin: if mode == Some(2) { r.field("kelvin").required().read(kelvin(1000, 12000)) } else { None },
                    moving,
                }
            })
        })
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Import<Vec<Lamp>> {
        import(text, lamps)
    }

    #[test]
    fn a_bad_field_costs_only_that_field() {
        let got = read(
            r##"[{"host":"not a host","on":true,"brightness":0,"color":"blue","follow":"own","kelvin":9000,"id":"lamp:11","name":"Desk","deviceId":11,"transport":"miio"},
                 {"id":"lamp:12","deviceId":13,"mapPoint":{"x":0.5,"y":2}},{"id":"lamp:11"},7]"##,
        );
        let lamps = got.value.unwrap();
        assert_eq!(lamps.len(), 2);
        assert_eq!((lamps[0].name.as_deref(), lamps[0].device_id, lamps[0].look.on), (Some("Desk"), Some(11), Some(true)));
        assert_eq!(
            (&lamps[0].host, lamps[0].look.brightness, lamps[0].look.color, lamps[0].look.kelvin),
            (&None, None, None, None)
        );
        assert_eq!((lamps[1].device_id, lamps[1].place), (None, None));
        let notes: Vec<_> = got.notes.iter().map(|n| (n.at.as_str(), n.why)).collect();
        assert_eq!(
            notes,
            [
                ("[0].brightness", Why::OutOfRange),
                ("[0].color", Why::BadColor),
                ("[0].kelvin", Why::OutOfRange),
                ("[0].host", Why::BadText),
                ("[1].mapPoint.y", Why::OutOfRange),
                ("[1].deviceId", Why::Mismatch),
                ("[2]", Why::Duplicate),
                ("[3]", Why::WrongType),
            ]
        );
    }

    #[test]
    fn reads_what_the_lamps_were_left_showing() {
        let got = lamps_left(
            r##"{"lamp:11":{"reading":{"on":true,"brightness":60,"mode":1,"kelvin":0,"rgb":16731418,"isWhite":false,"hex":"#FF4D1A"},"moving":false},
                 "lamp:12":{"reading":{"on":false,"brightness":30,"mode":2,"kelvin":3500,"rgb":5,"isWhite":true,"hex":"#FFFFFF"},"moving":false},
                 "lamp:13":{"reading":{"on":true,"brightness":30,"mode":1,"kelvin":0,"rgb":0,"isWhite":false,"hex":"#000000"},"moving":true},
                 "lamp:14":{"moving":true}}"##,
        );
        assert_eq!(got.notes, [Note { at: "[3].reading".into(), why: Why::Missing }]);
        let left = got.value.unwrap();
        assert_eq!((left[0].1.color, left[0].1.kelvin), (Some(Rgb { r: 255, g: 77, b: 26 }), None));
        assert_eq!((left[1].1.color, left[1].1.kelvin.map(Kelvin::get)), (None, Some(3500)));
        assert_eq!((left[2].1.color, left[2].1.moving), (None, true));
        assert_eq!(left.len(), 3);
    }
}
