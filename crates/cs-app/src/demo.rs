//! A pretend PC, for a look at the window without the service. The window always says that it is pretend.

use crate::state::*;

pub const SCENES: [&str; 4] = ["Gaming", "Work", "Movie", "Night"];

pub fn state(scene: &str) -> State {
    let (color, brightness, mode, rpm) = match scene {
        "Work" => ("#FFE9CF", 1.0, "Silent", 940.0),
        "Movie" => ("#7A4DFF", 1.0, "Silent", 910.0),
        "Night" => ("#2A55E0", 0.6, "Silent", 890.0),
        _ => ("#FF5A1F", 1.0, "Standard", 1268.0),
    };
    let fan = |header, name: &str, rpm, is_pump| Fan { header, name: name.into(), rpm: Some(rpm), is_pump, stalled: false };
    let lamp = |name: &str, color: &str, brightness, follow: &str| Lamp {
        model: "Yeelight".into(),
        name: Some(name.into()),
        connected: true,
        on: true,
        brightness,
        color: color.into(),
        follow: follow.into(),
    };
    State {
        system: System { cpu_temp: Some(48.0), cpu_load: Some(22.0), gpu_temp: Some(52.0), net_down_mbps: Some(60.0) },
        fans: vec![fan(2, "Radiator", rpm, false), fan(6, "Case fans", rpm / 2.0, false), fan(7, "Pump", 2801.0, true)],
        fan_mode: Some(mode.into()),
        lighting: Lighting { effect: "Static".into(), color: color.into(), brightness },
        lamps: Some(vec![lamp("Room lamp", color, 70, "pc"), lamp("Desk lamp", "#FFD9A0", 60, "own")]),
        appliances: Some(vec![Appliance {
            name: "Air fryer".into(),
            connected: true,
            status: "Idle".into(),
            remaining_minutes: None,
        }]),
        router: Some(Router { connected: true }),
        scenes: Some(SCENES.iter().map(|name| Scene { name: (*name).into() }).collect()),
        automations: Some(Automations { scene: Some(scene.into()) }),
        health: Health { mock: true, fan_failsafe_active: false, handback: Some("Armed".into()) },
    }
}
