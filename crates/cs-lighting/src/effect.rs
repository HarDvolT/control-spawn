//! The names of the effects.

use std::fmt;
use std::str::FromStr;

use thiserror::Error;

macro_rules! effects {
    ($($name:ident),+ $(,)?) => {
        /// The C# app has a second name for five of these. Reading a saved setting accepts both.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Effect { $($name),+ }

        impl Effect {
            pub const ALL: &[Effect] = &[$(Effect::$name),+];
            pub fn as_str(self) -> &'static str {
                match self { $(Effect::$name => stringify!($name)),+ }
            }
        }
    };
}

effects! {
    Off,
    // Black, for a part where the user paints every light.
    Custom,
    Static, Breathing, Strobing, Heartbeat, ColorCycle,
    RainbowWave, Comet, Scanner, Plasma,
    Aurora, Fire, OceanRipple, Rain, Candle, StarryNight,
    // These follow the PC: temperature, load, sound and screen.
    Smart, LoadMeters, Music, Adaptive,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("this version doesn't know the effect {0}")]
pub struct UnknownEffect(pub String);

impl FromStr for Effect {
    type Err = UnknownEffect;
    fn from_str(text: &str) -> Result<Self, UnknownEffect> {
        let name = match text {
            "GradientFlow" => "RainbowWave",
            "Sparkle" => "StarryNight",
            "TemperatureFlow" => "Smart",
            "AudioSpectrum" => "Music",
            "ScreenAmbient" => "Adaptive",
            other => other,
        };
        Self::ALL.iter().copied().find(|e| e.as_str() == name).ok_or_else(|| UnknownEffect(text.to_owned()))
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_saved_settings_are_understood() {
        for effect in Effect::ALL {
            assert_eq!(effect.to_string().parse(), Ok(*effect));
        }
        assert_eq!("GradientFlow".parse(), Ok(Effect::RainbowWave));
        assert_eq!("Disco".parse::<Effect>(), Err(UnknownEffect("Disco".into())));
    }
}
