//! What Control Spawn can do with a device of a Mi Home account, by its model name.

use crate::fryer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Lamp,
    AirFryer,
}

pub(crate) fn is_lamp(model: &str) -> bool {
    model.starts_with("yeelink.light.")
}

/// None for a model we can only list.
pub fn kind(model: &str) -> Option<Kind> {
    if is_lamp(model) { Some(Kind::Lamp) } else { fryer::properties(model).map(|_| Kind::AirFryer) }
}

/// A name a person recognises: "Yeelight bulb" rather than yeelink.light.color5.
pub fn describe(model: &str) -> String {
    if is_lamp(model) {
        return "Yeelight bulb".into();
    }
    if model.contains(".fryer.") {
        let mut brand = model.split('.').next().unwrap_or_default().chars();
        return match brand.next() {
            Some(first) => format!("{}{} air fryer", first.to_uppercase(), brand.as_str()),
            None => "air fryer".into(),
        };
    }
    if model.is_empty() { "Mi Home device".into() } else { model.into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_says_what_we_can_do_with_it() {
        for (model, wanted, name) in [
            ("yeelink.light.color5", Some(Kind::Lamp), "Yeelight bulb"),
            ("careli.fryer.maf10a", Some(Kind::AirFryer), "Careli air fryer"),
            ("chuangmi.plug.m3", None, "chuangmi.plug.m3"),
            // A fryer we have no table for is listed, never guessed at.
            ("acme.fryer.unknown", None, "Acme air fryer"),
            ("", None, "Mi Home device"),
        ] {
            assert_eq!((kind(model), describe(model).as_str()), (wanted, name));
        }
    }
}
