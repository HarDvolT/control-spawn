//! Reads today's settings files: the text goes in, typed values and a list of what couldn't be taken over come out.
//!
//! - **One broken part never costs the rest.** A bad value is left out and noted, down to one field or one entry.
//! - **`None` means "not known"**: the file didn't have it, or it was no good and there is a note. Nothing is filled in here,
//!   so the caller can tell a default from something the user chose.
//! - **No secrets.** Tokens and passwords live in other files. If one turns up here, it is left out. Notes never quote the file.
//! - **Fans are only carried.** See [`SavedFans`]: nothing here checks a speed for safety, and nothing here can set one.
//!
//! Files and the `.bak` copy are the caller's job. When [`Import::value`] is `None`, the text was no use as a whole, and the
//! copy is worth a try. The exception is [`Why::NewerVersion`]: that file is fine, just not for us, so leave it alone.

mod app;
mod fans;
mod json;
mod kitchen;
mod lamps;
mod lights;
mod read;
mod service;
mod time;

pub use app::{
    AppSettings, FryerPreset, LedPreset, PaintedLeds, TemperatureUnit, Widget, WidgetBackground, WidgetKind, WidgetMetric,
    WidgetSize, app_settings, led_presets, widgets,
};
pub use fans::{FanMode, FanPoint, FanResponse, MeasuredFan, RpmPoint, SavedFan, SavedFans, TemperatureSource, fan_rpm};
/// The most text one file may hold. A caller needs to read no more than one byte past it.
pub use json::MAX_BYTES as MAX_FILE_BYTES;
pub use kitchen::{Cook, CookEnd, cooks};
pub use lamps::{Follow, Lamp, LampLook, LeftLamp, Transport, lamps_left};
pub use lights::{
    BuiltInPalette, CaseMap, Effect, EffectOptions, LedLayers, Lighting, PaletteStop, Placement, Point, Rgba, SensorLook,
    SensorStyle,
};
pub use read::{Import, Note, Why};
pub use service::{
    DeviceKind, DeviceStatus, Discovery, EventFlashes, KnownDevice, SavedRules, Scene, ServiceSettings, ZoneSizes,
    service_settings,
};
pub use time::Timestamp;
