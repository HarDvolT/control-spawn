//! The guardian's own fan settings, as the caller read them.

use cs_fan_logic::{FanSettings, Profile};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum FanSetting {
    /// Nobody confirmed this header: the BIOS keeps it.
    #[default]
    Bios,
    Curve(FanSettings),
    /// A confirmed header whose curve can't be read. It runs at full speed, not on the standard curve.
    Damaged,
}

impl FanSetting {
    pub(crate) fn logic(self) -> Option<FanSettings> {
        match self {
            Self::Bios => None,
            Self::Curve(settings) => Some(settings),
            Self::Damaged => Some(FanSettings { curve: Profile::Full.curve(), ..FanSettings::default() }),
        }
    }
}

/// The speed at which the fan test saw a fan stop.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum StopSpeed {
    #[default]
    NotMeasured,
    At(f64),
    /// Saved, but it can't be read. The fan runs at full speed.
    Unreadable,
}

impl StopSpeed {
    pub(crate) fn percent(self) -> Option<f64> {
        match self {
            Self::NotMeasured => None,
            Self::At(percent) => Some(percent),
            Self::Unreadable => Some(f64::NAN),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Settings {
    /// Headers 1 to 6. The pump has no setting.
    pub fans: [FanSetting; 6],
    pub stops: [StopSpeed; 6],
}
