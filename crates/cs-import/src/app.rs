//! The files of the app itself, in the user's own folder: `settings.json`, `widgets.json` and `led-presets.json`.

use cs_model::Rgb;

use crate::json::Node;
use crate::lights::{Rgba, colors, see_through_colors};
use crate::read::*;

choices! {
    TemperatureUnit { Celsius = "°C", Fahrenheit = "°F" }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppSettings {
    pub start_with_windows: Option<bool>,
    pub start_minimized_to_tray: Option<bool>,
    pub keep_running_when_closed: Option<bool>,
    pub show_widgets_at_startup: Option<bool>,
    pub reduce_animations: Option<bool>,
    pub check_for_updates: Option<bool>,
    pub temperature_unit: Option<TemperatureUnit>,
    pub accent_color: Option<Rgb>,
    pub notify_running_hot: Option<bool>,
    pub notify_cooking_finished: Option<bool>,
    pub notify_device_offline: Option<bool>,
    /// The service has its own copy of these four, and that is the one that counts.
    pub open_rgb_path: Option<String>,
    pub launch_open_rgb: Option<bool>,
    pub router_host: Option<String>,
    pub router_enabled: Option<bool>,
    pub fryer_presets: Option<Vec<FryerPreset>>,
}

/// A saved time and temperature. It only fills in a form: starting the fryer still needs the user's confirmation.
#[derive(Debug, Clone, PartialEq)]
pub struct FryerPreset {
    pub name: String,
    pub icon: Option<String>,
    /// °C, above 0. The fryer's own limits aren't checked here.
    pub temperature: f64,
    pub minutes: f64,
}

/// Reads the app's `settings.json`.
pub fn app_settings(text: &str) -> Import<AppSettings> {
    import(text, |node, at| {
        record(node, at, |r| {
            r.dropped(&["sceneAutoGame", "sceneAutoNight", "sceneAutoLock", "sceneLedPresets", "lastPage"]);
            AppSettings {
                start_with_windows: r.field("startWithWindows").read(flag),
                start_minimized_to_tray: r.field("startMinimizedToTray").read(flag),
                keep_running_when_closed: r.field("keepRunningWhenClosed").read(flag),
                show_widgets_at_startup: r.field("showWidgetsAtStartup").read(flag),
                reduce_animations: r.field("reduceAnimations").read(flag),
                check_for_updates: r.field("checkForUpdates").read(flag),
                temperature_unit: r.field("temperatureUnit").read(choice(TemperatureUnit::NAMES)),
                accent_color: r.field("accentColor").read(color),
                notify_running_hot: r.field("notifyRunningHot").read(flag),
                notify_cooking_finished: r.field("notifyCookingFinished").read(flag),
                notify_device_offline: r.field("notifyDeviceOffline").read(flag),
                open_rgb_path: r.field("openRgbPath").nullable().read(maybe_empty(1024)).flatten(),
                launch_open_rgb: r.field("launchOpenRgb").read(flag),
                router_host: r.field("routerHost").read(host),
                router_enabled: r.field("routerEnabled").read(flag),
                fryer_presets: r.field("fryerPresets").with(|n, at| list(n, at, 256, fryer_preset)),
            }
        })
    })
}

fn fryer_preset(node: &Node, at: &At) -> Option<FryerPreset> {
    record(node, at, |r| {
        let name = r.field("name").required().read(text(100));
        let icon = r.field("icon").nullable().read(text(16));
        let temperature = r.field("temperature").required().read(above_zero);
        let minutes = r.field("minutes").required().read(above_zero);
        Some(FryerPreset { name: name?, icon, temperature: temperature?, minutes: minutes? })
    })?
}

fn above_zero(node: &Node) -> Read<f64> {
    any_number(node).and_then(|n| if n > 0.0 { Ok(n) } else { Err(Why::OutOfRange) })
}

choices! {
    WidgetKind {
        SystemMonitor = "SystemMonitor", Cpu = "Cpu", Gpu = "Gpu", Fans = "Fans", Lighting = "Lighting", Lamp = "Lamp",
        Modem = "Modem", Ping = "Ping", Network = "Network", Scenes = "Scenes", AirFryer = "AirFryer",
    }
}
choices! {
    WidgetSize { Small = "Small", Medium = "Medium", Large = "Large" }
}
choices! {
    WidgetBackground { Glass = "Glass", Solid = "Solid", Clear = "Clear" }
}
choices! {
    WidgetMetric { Cpu = "cpu", Gpu = "gpu", Temperatures = "temps", Ram = "ram", Network = "net" }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    /// `None` when another widget already had it. The app makes a new one then.
    pub id: Option<String>,
    pub kind: WidgetKind,
    pub enabled: Option<bool>,
    pub size: Option<WidgetSize>,
    pub background: Option<WidgetBackground>,
    /// On the desktop, in pixels. It may lie on a screen that is gone.
    pub x: Option<f64>,
    pub y: Option<f64>,
    /// 0.2 to 1.
    pub opacity: Option<f64>,
    pub always_on_top: Option<bool>,
    pub click_through: Option<bool>,
    pub locked: Option<bool>,
    pub snap_to_grid: Option<bool>,
    pub metrics: Option<Vec<WidgetMetric>>,
    pub monitor: Option<String>,
}

/// `widgets.json`.
pub fn widgets(text: &str) -> Import<Vec<Widget>> {
    import(text, |node, at| {
        record(node, at, |r| {
            let version = r.field("version").read(whole::<i64>(0, i64::MAX));
            if version.is_some_and(|v| v > 1) {
                r.note_at("version", Why::NewerVersion);
                r.ignore_rest();
                return None;
            }
            // Without the list there is nothing in this file, so the copy may be better.
            r.field("widgets").required().with(widget_list)
        })?
    })
}

fn widget_list(node: &Node, at: &At) -> Option<Vec<Widget>> {
    let seen = std::cell::RefCell::new(Vec::new());
    list(node, at, 256, |node, at| {
        let mut widget = record(node, at, |r| {
            let kind = r.field("kind").required().read(choice(WidgetKind::NAMES));
            let widget = Widget {
                id: r.field("id").read(id),
                kind: kind.unwrap_or(WidgetKind::SystemMonitor),
                enabled: r.field("enabled").read(flag),
                size: r.field("size").read(choice(WidgetSize::NAMES)),
                background: r.field("background").read(choice(WidgetBackground::NAMES)),
                x: r.field("x").read(any_number),
                y: r.field("y").read(any_number),
                opacity: r.field("opacity").read(within(0.2, 1.0)),
                always_on_top: r.field("alwaysOnTop").read(flag),
                click_through: r.field("clickThrough").read(flag),
                locked: r.field("locked").read(flag),
                snap_to_grid: r.field("snapToGrid").read(flag),
                metrics: r.field("metrics").with(|n, at| list(n, at, 32, |n, at| at.keep(choice(WidgetMetric::NAMES)(n)))),
                monitor: r.field("monitor").nullable().read(text(MAX_ID)),
            };
            kind.map(|_| widget)
        })??;
        if widget.id.is_some() && seen.borrow().contains(&widget.id) {
            at.note(Why::Duplicate);
            widget.id = None;
        }
        seen.borrow_mut().push(widget.id.clone());
        Some(widget)
    })
}

/// A layout of painted lights that the user saved for one device.
#[derive(Debug, Clone, PartialEq)]
pub struct LedPreset {
    pub device: String,
    pub name: String,
    pub leds: PaintedLeds,
}

/// The place in the list is the number of the light, so a bad colour leaves a `None`.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintedLeds {
    /// Instead of the effect.
    Custom(Vec<Option<Rgb>>),
    /// On top of the effect.
    Overlay(Vec<Option<Rgba>>),
}

/// `led-presets.json`.
pub fn led_presets(text: &str) -> Import<Vec<LedPreset>> {
    import(text, |node, at| {
        let seen = std::cell::RefCell::new(Vec::new());
        list(node, at, 1024, |node, at| {
            let preset = record(node, at, led_preset)??;
            let key = (preset.device.clone(), preset.name.clone());
            if seen.borrow().contains(&key) {
                at.note(Why::Duplicate);
                return None;
            }
            seen.borrow_mut().push(key);
            Some(preset)
        })
    })
}

fn led_preset(r: &mut Record) -> Option<LedPreset> {
    let (device, name) = (r.field("device").required().read(id), r.field("name").required().read(text(80)));
    let overlay = r.field("layer").required().read(choice(&[("custom", false), ("overlay", true)]));
    let field = r.field("colors").required();
    let leds = if overlay? {
        field.with(see_through_colors).map(PaintedLeds::Overlay)
    } else {
        field.with(colors).map(PaintedLeds::Custom)
    };
    Some(LedPreset { device: device?, name: name?, leds: leds? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes<T>(got: &Import<T>) -> Vec<(&str, Why)> {
        got.notes.iter().map(|n| (n.at.as_str(), n.why)).collect()
    }

    #[test]
    fn reads_the_app_settings_and_names_what_is_dropped_on_purpose() {
        let got = app_settings(
            r##"{"startWithWindows":true,"reduceAnimations":"yes","temperatureUnit":"\u00B0F","accentColor":"#36D6FF","sceneAutoGame":true,
                "openRgbPath":"","routerHost":"192.0.2.1","sceneLedPresets":{"Work":"x"},"lastPage":"Lighting",
                "fryerPresets":[{"name":"My cook 1","icon":"⭐","temperature":180,"minutes":12},{"name":"My cook 2","temperature":-5,"minutes":12}]}"##,
        );
        assert_eq!(
            notes(&got),
            [
                ("sceneAutoGame", Why::NoLongerUsed),
                ("sceneLedPresets", Why::NoLongerUsed),
                ("lastPage", Why::NoLongerUsed),
                ("reduceAnimations", Why::WrongType),
                ("fryerPresets[1].temperature", Why::OutOfRange),
            ]
        );
        let app = got.value.unwrap();
        assert_eq!((app.start_with_windows, app.reduce_animations, app.check_for_updates), (Some(true), None, None));
        assert_eq!((app.temperature_unit, app.open_rgb_path), (Some(TemperatureUnit::Fahrenheit), None));
        assert_eq!(app.fryer_presets.unwrap().len(), 1);
    }

    #[test]
    fn a_bad_widget_leaves_the_others() {
        let got = widgets(
            r#"{"version":1,"widgets":[{"enabled":true,"background":"Glass","id":"a","kind":"Cpu","size":"Medium","x":16,"y":1e999,"opacity":0.72,"metrics":["cpu","moon"]},
                {"kind":"Clock"},null,{"id":"a","kind":"Ping"}]}"#,
        );
        assert_eq!(
            notes(&got),
            [
                ("widgets[0].y", Why::OutOfRange),
                ("widgets[0].metrics[1]", Why::UnknownChoice),
                ("widgets[1].kind", Why::UnknownChoice),
                ("widgets[2]", Why::WrongType),
                ("widgets[3]", Why::Duplicate),
            ]
        );
        let all = got.value.unwrap();
        assert_eq!((all[0].x, all[0].y, all[0].metrics.clone()), (Some(16.0), None, Some(vec![WidgetMetric::Cpu])));
        assert_eq!((all[1].kind, &all[1].id, all.len()), (WidgetKind::Ping, &None, 2));
        assert_eq!(notes(&widgets(r#"{"version":2,"widgets":[],"more":1}"#)), [("version", Why::NewerVersion)]);
    }

    #[test]
    fn reads_painted_layouts() {
        let got = led_presets(
            r##"[{"device":"board","name":"Flag","layer":"custom","colors":["#FF0000","oops"]},{"device":"board","name":"Glow","layer":"overlay","colors":["#FF000080"]},
                {"device":"board","name":"Flag","layer":"custom","colors":[]},{"device":"board","name":"No layer","colors":[]}]"##,
        );
        assert_eq!(notes(&got), [("[0].colors[1]", Why::BadColor), ("[2]", Why::Duplicate), ("[3].layer", Why::Missing)]);
        let all = got.value.unwrap();
        assert!(matches!(&all[0].leds, PaintedLeds::Custom(c) if c.len() == 2 && c[1].is_none()));
        assert!(matches!(&all[1].leds, PaintedLeds::Overlay(c) if c[0].is_some_and(|c| c.alpha == 128)));
    }
}
