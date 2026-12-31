//! What can go wrong, and what the window says then. The table is in docs/rust/app.md, section 5.
//!
//! Everything is worked out from the [`State`], so the pretend PC can show each case and tests can read the words.

use cs_ipc::core::PluginState;

use crate::devices;
use crate::lighting;
use crate::scenes;
use crate::state::State;

/// The pages, as the window numbers them.
pub const OVERVIEW: i32 = 0;
pub const DEVICES: i32 = 1;
pub const COOLING: i32 = 2;
pub const LIGHTING: i32 = 3;
pub const RULES: i32 = 4;
pub const PLUGINS: i32 = 5;
pub const YOUR_PC: i32 = 6;
pub const SCENES: i32 = 7;

/// How today's service is heard.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Service {
    #[default]
    Live,
    /// Nothing heard yet.
    Loading,
    /// It was heard and has gone quiet, so what it said is old.
    Old,
    /// It never answered.
    Absent,
    /// It speaks another version.
    Differs,
}

/// How the new core is heard. `Fine` also covers the moment before its first word.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CoreLink {
    #[default]
    Fine,
    Gone,
    /// Gone too, and it is an installed service: this window may not start one of its own.
    Waits,
    /// The service is there and disabled: setup is at work, or was cut off.
    Disabled,
    Differs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Live,
    Old,
    /// Only the new core answers.
    Core,
    Gone,
    Differs,
}

pub fn link(state: &State) -> Link {
    match state.service {
        Service::Loading => Link::Connecting,
        Service::Live => Link::Live,
        Service::Old => Link::Old,
        Service::Absent if state.core.is_some() => Link::Core,
        Service::Absent => Link::Gone,
        Service::Differs => Link::Differs,
    }
}

/// What to show once today's service stops answering, or turns out to speak another version.
pub fn lost(before: &State, differs: bool) -> State {
    match before.service {
        // What was heard stays, and is marked old.
        Service::Live | Service::Old if !differs => State { service: Service::Old, ..before.clone() },
        _ => State { service: if differs { Service::Differs } else { Service::Absent }, ..State::default() },
    }
}

/// The time of day in the service's last message, when that message is old.
pub fn seen_at(state: &State) -> Option<&str> {
    if state.service != Service::Old {
        return None;
    }
    // `2026-12-30T22:14:05+01:00`: the service writes its own local time, which is the PC's.
    let clock = state
        .timestamp
        .get(11..16)
        .filter(|t| t.bytes().enumerate().all(|(i, b)| if i == 2 { b == b':' } else { b.is_ascii_digit() }));
    Some(clock.unwrap_or("earlier"))
}

pub fn last_seen(state: &State) -> Option<String> {
    seen_at(state).map(|at| format!("Last seen {at}"))
}

/// The service has all fans at 100%, or says it should have.
pub fn fans_forced(state: &State) -> bool {
    state.service == Service::Live && (state.health.bios_lost || state.health.fan_failsafe_active)
}

/// Old numbers are of today's service only: the core's own scenes still work.
pub fn scenes_locked(state: &State) -> bool {
    state.read_only.is_some() || (state.service == Service::Old && !scenes::list(state).of_core)
}

/// Why the lights of the PC can't be changed. Empty when they can.
pub fn lights_locked(state: &State) -> &'static str {
    let old = state.service == Service::Old && lighting::of_core(state).is_none();
    if state.read_only.is_some() || old { "Controls are off here. The message above says why." } else { "" }
}

/// What the one button of a message does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Action {
    #[default]
    None,
    StartService,
    StartCore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Banner {
    pub title: String,
    pub words: String,
    /// Names and codes, shown when asked for.
    pub details: String,
    pub action: Action,
    /// Red, and not only amber.
    pub bad: bool,
}

const SERVICE_DETAILS: &str = "Windows service: ControlSpawn. Pipe: \\\\.\\pipe\\controlspawn. Starting it asks for \
                               permission.";
const CORE_DETAILS: &str = "Program: controlspawn-core, beside this one. Pipe: \\\\.\\pipe\\controlspawn-core.";

const WAITS: &str = "Waiting for the preview's service, which runs the plugins. It lets in only the window that was \
                     installed with it.";
const WAITS_DETAILS: &str = "Windows service: ControlSpawnCore. Pipe: \\\\.\\pipe\\controlspawn-core.";
/// Short: the banner has room for one line of it.
pub(crate) const CUT_OFF: &str = "The preview's setup was cut off. Run it again, or “Go back” from the Start menu. If it's still \
                       working, wait.";

/// What a card says about the part that runs plugins, or nothing.
fn about_core(state: &State) -> &'static str {
    match (&state.core, state.core_link) {
        (None, CoreLink::Waits) => WAITS,
        (None, CoreLink::Disabled) => CUT_OFF,
        _ => "",
    }
}

fn version_details() -> String {
    format!("This window is version {}.", env!("CARGO_PKG_VERSION"))
}

/// Which part is too hot, or else what the service gave as its reason.
fn too_hot(state: &State) -> Option<String> {
    let system = &state.system;
    let parts = [
        ("processor", system.cpu_temp, 90.0),
        ("graphics", system.gpu_temp, 90.0),
        ("graphics hotspot", system.gpu_hotspot, 105.0),
        ("graphics memory", system.gpu_memory_junction, 105.0),
    ];
    let hot = parts
        .into_iter()
        .find_map(|(name, t, limit)| t.filter(|t| *t >= limit).map(|t| format!("{name} {}", state.scale.short(t))));
    hot.or_else(|| state.health.last_failsafe_reason.as_deref().map(|why| state.scale.rewrite(why)))
}

/// The one message over a page. None when all is well, or when the page has a card that says it.
pub fn banner(state: &State, page: i32) -> Option<Banner> {
    let say = |title: &str, words: &str, details: String, action, bad| {
        Some(Banner { title: title.into(), words: words.into(), details, action, bad })
    };
    match state.service {
        Service::Loading => return None,
        Service::Old => {
            return say(
                &last_seen(state).unwrap_or_default(),
                "Control Spawn's service stopped answering. We can't check your fans from here.",
                SERVICE_DETAILS.into(),
                Action::StartService,
                true,
            );
        }
        Service::Absent => {
            state.core.as_ref()?;
            return say(
                "We can't check your fans from here",
                "Control Spawn's service isn't running. What plugins brought still works.",
                SERVICE_DETAILS.into(),
                Action::StartService,
                true,
            );
        }
        Service::Differs => {
            return say(
                "Different versions: we can't check your fans",
                "The window and the service don't match. Install the same version of both.",
                version_details(),
                Action::None,
                true,
            );
        }
        Service::Live => {}
    }
    if state.health.bios_lost {
        return say(
            "Fans at full speed until you restart your PC",
            "The saved BIOS fan settings were lost. Everything else works.",
            "A restart of the PC gives the fans back to the BIOS.".into(),
            Action::None,
            true,
        );
    }
    if state.health.fan_failsafe_active {
        let title = too_hot(state).map_or("Fans at full speed".into(), |why| format!("Fans at full speed: {why}."));
        let reason = state.health.last_failsafe_reason.as_deref().unwrap_or("no reason");
        return say(
            &title,
            "They stay there until it is safe again. Everything else works.",
            format!("The service says: {}.", state.scale.rewrite(reason)),
            Action::None,
            true,
        );
    }
    if state.core_link == CoreLink::Differs {
        return say(
            "Different versions: controls of plugins are off",
            "The window and the plugin part don't match. Install the same version of both.",
            version_details(),
            Action::None,
            false,
        );
    }
    if let Some(why) = &state.read_only {
        return say("Looking only: controls are off", why, why.clone(), Action::None, false);
    }
    // Cooling, rules and the readings don't need it.
    if !matches!(page, OVERVIEW | DEVICES | LIGHTING | PLUGINS) {
        return None;
    }
    let title = "The part that runs plugins isn't running";
    match state.core_link {
        CoreLink::Gone => say(title, "Your PC and today's app work without it.", CORE_DETAILS.into(), Action::StartCore, false),
        CoreLink::Waits => say(title, WAITS, WAITS_DETAILS.into(), Action::None, false),
        // No button: the window has no right to switch a service on.
        CoreLink::Disabled => {
            let title = "Run setup again: the part that runs plugins is switched off";
            say(title, CUT_OFF, WAITS_DETAILS.into(), Action::None, false)
        }
        CoreLink::Fine | CoreLink::Differs => None,
    }
}

/// What stands in the place of a page that has nothing to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub title: &'static str,
    pub words: &'static str,
    /// About the part that runs plugins, or empty.
    pub more: &'static str,
    pub details: String,
    /// "Start service" is offered.
    pub start: bool,
    /// The core's lights work, and a button goes to them.
    pub lights: bool,
}

pub fn card(state: &State) -> Option<Card> {
    // Found, answering, and nothing keeps their colours from being set.
    let lights = state.core.as_ref().and_then(|core| core.lights.as_ref()).is_some_and(|lights| lights.waits.is_none())
        && lighting::found(state).iter().any(|part| !part.trouble);
    match state.service {
        Service::Absent => Some(Card {
            title: "Control Spawn's service isn't running",
            words: if lights {
                "The lights of your PC work without it. We can't check your fans from here."
            } else {
                "We can't check your fans from here. Start the service, or look around with pretend numbers."
            },
            more: about_core(state),
            details: SERVICE_DETAILS.into(),
            start: true,
            lights,
        }),
        Service::Differs => Some(Card {
            title: "The window and the service are from different versions",
            words: "We can't check your fans from here. Install the same version of both. Today's app still works.",
            more: about_core(state),
            details: version_details(),
            start: false,
            lights: false,
        }),
        Service::Live | Service::Loading | Service::Old => None,
    }
}

/// One line on what belongs somewhere, and one button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Empty {
    pub title: &'static str,
    pub words: &'static str,
    pub button: &'static str,
    /// Where the button goes.
    pub page: i32,
}

/// What an empty page says. `desk` is the half of the Devices page that is open.
pub fn empty(state: &State, page: i32, desk: bool) -> Option<Empty> {
    if state.service == Service::Loading {
        return None;
    }
    let say = |title, words, button, page| Some(Empty { title, words, button, page });
    let plugins = |title, words| say(title, words, "Open Plugins", PLUGINS);
    match page {
        OVERVIEW if devices::in_the_room(state).is_empty() => {
            plugins("Nothing in your room yet", "Lamps, the air fryer and the router show here.")
        }
        DEVICES if desk && devices::on_the_desk(state).is_empty() => match state.core_link {
            CoreLink::Fine => plugins(
                "Nothing on your desk yet",
                "A mouse that Control Spawn knows shows up here by itself when you move it. Keyboards, headsets and other mice come later.",
            ),
            _ => plugins("We can't look on your desk", "The part that runs plugins has to answer first."),
        },
        // Without the service nobody knows what else is in the room, and the banner says so.
        DEVICES if !desk && state.service != Service::Absent && devices::in_the_room(state).is_empty() => {
            plugins("Add your first device", "Lamps, plugs, appliances and the router stand here beside your PC.")
        }
        COOLING if state.fans.is_empty() => say("No fans to show", "The service reports no fans.", "See your readings", YOUR_PC),
        LIGHTING if lighting::looking(state) => plugins(
            "Looking for your lights…",
            "OpenRGB searches your PC, which can take a moment. The Plugins page says if something is in the way.",
        ),
        LIGHTING if state.core.is_some() && lighting::found(state).is_empty() => {
            let mut all = state.core.iter().flat_map(|core| &core.plugins);
            let runs = all.any(|p| p.id.as_str() == "com.controlspawn.openrgb" && p.state == PluginState::Running);
            if runs {
                plugins(
                    "No lights found",
                    "OpenRGB isn't running, or it found no lights inside your PC. The Plugins page says which.",
                )
            } else {
                plugins("No lighting plugin yet", "OpenRGB finds the lights inside your PC. Add it to set their colours.")
            }
        }
        // The page's own words say what belongs there.
        RULES if state.rules.as_ref().is_none_or(|list| list.rules.is_empty()) => say("", "", "Back to Overview", OVERVIEW),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo;

    fn pretend(name: &str) -> State {
        demo::in_state(name, "Gaming").unwrap()
    }

    fn title(name: &str, page: i32) -> String {
        banner(&pretend(name), page).map(|b| b.title).unwrap_or_default()
    }

    #[test]
    fn each_state_has_its_message() {
        for page in [OVERVIEW, DEVICES, COOLING, LIGHTING, RULES, PLUGINS, YOUR_PC, SCENES] {
            assert_eq!(title("old", page), "Last seen 22:14");
            assert_eq!(title("no-guardian", page), "We can't check your fans from here");
            assert_eq!(title("bios-lost", page), "Fans at full speed until you restart your PC");
            assert_eq!(title("limit", page), "Fans at full speed: processor 91°.");
            assert_eq!(title("read-only", page), "Looking only: controls are off");
            assert!(title("versions", page).starts_with("Different versions"));
            assert_eq!(title("service-version", page), "Different versions: we can't check your fans");
            assert_eq!(banner(&demo::state("Gaming"), page), None);
        }
        assert_eq!(title("no-core", DEVICES), "The part that runs plugins isn't running");
        assert_eq!(title("no-core", COOLING), "", "it doesn't touch the fans");
        // Where the core is a service, the window can't start it and doesn't offer to.
        let waits = banner(&pretend("core-waits"), DEVICES).unwrap();
        assert_eq!((waits.action, waits.words.as_str()), (Action::None, WAITS));
        let nobody = State { core_link: CoreLink::Waits, ..pretend("no-service") };
        assert_eq!(card(&nobody).unwrap().more, WAITS);
        assert_eq!(card(&pretend("no-service")).unwrap().more, "");
        // A disabled service: setup is what helps, and there is no button for it.
        for page in [OVERVIEW, DEVICES, LIGHTING, PLUGINS] {
            let off = banner(&pretend("setup-cut-off"), page).unwrap();
            assert!(off.title.starts_with("Run setup again"), "{}", off.title);
            assert_eq!((off.action, off.words.as_str()), (Action::None, CUT_OFF));
        }
        assert_eq!(title("setup-cut-off", COOLING), "", "it doesn't touch the fans");
        for service in [Service::Absent, Service::Differs] {
            let nobody = State { service, core_link: CoreLink::Disabled, ..pretend("no-service") };
            assert_eq!(card(&nobody).unwrap().more, CUT_OFF);
        }
        assert_eq!(banner(&pretend("no-service"), OVERVIEW), None, "the card says it");
        assert!(card(&pretend("no-service")).unwrap().start);
        assert_eq!(banner(&pretend("loading"), OVERVIEW), None);
    }

    #[test]
    fn without_the_service_the_lights_that_work_are_named() {
        let alone = pretend("no-guardian");
        let shown = card(&alone).unwrap();
        assert!(shown.lights && shown.words.starts_with("The lights of your PC work"), "{}", shown.words);
        assert!(!card(&pretend("no-service")).unwrap().lights);
        let mut hidden = alone;
        hidden.core.as_mut().and_then(|core| core.lights.as_mut()).unwrap().waits = Some("Not yet.".into());
        assert!(!card(&hidden).unwrap().lights);
    }

    #[test]
    fn every_switch_of_the_pretend_pc_works() {
        for name in demo::STATES {
            assert!(demo::in_state(name, "Gaming").is_some(), "{name}");
        }
        assert!(demo::in_state("nothing", "Gaming").is_none());
    }

    #[test]
    fn links() {
        for (name, wanted) in [
            ("loading", Link::Connecting),
            ("old", Link::Old),
            ("no-service", Link::Gone),
            ("no-guardian", Link::Core),
            ("no-core", Link::Live),
        ] {
            assert_eq!(link(&pretend(name)), wanted, "{name}");
        }
    }

    #[test]
    fn what_was_heard_stays_and_is_marked_old() {
        let live = demo::state("Gaming");
        let old = lost(&live, false);
        assert_eq!((old.service.clone(), &old.system), (Service::Old, &live.system));
        assert_eq!(lost(&old, false), old);
        let never = lost(&State { service: Service::Loading, ..State::default() }, false);
        assert_eq!((never.service, never.system.cpu_temp), (Service::Absent, None));
        assert_eq!(lost(&live, true), State { service: Service::Differs, ..State::default() });
    }

    #[test]
    fn the_time_is_the_services_own() {
        let at = |timestamp: &str| {
            let state = State { service: Service::Old, timestamp: timestamp.into(), ..State::default() };
            last_seen(&state).unwrap()
        };
        assert_eq!(at("2026-12-30T22:14:05.5+01:00"), "Last seen 22:14");
        assert_eq!(at(""), "Last seen earlier");
        assert_eq!(at("no time in here at all"), "Last seen earlier");
        assert_eq!(last_seen(&State::default()), None);
    }

    #[test]
    fn a_reason_stands_in_when_nothing_is_hot_any_more() {
        let mut state = pretend("limit");
        state.system.cpu_temp = Some(70.0);
        state.health.last_failsafe_reason = Some("Temperature sensors stopped answering".into());
        let title = banner(&state, OVERVIEW).unwrap().title;
        assert_eq!(title, "Fans at full speed: Temperature sensors stopped answering.");
    }

    #[test]
    fn locks() {
        assert!(scenes_locked(&pretend("old")) && scenes_locked(&pretend("read-only")));
        assert!(!scenes_locked(&demo::state("Gaming")));
        assert!(!lights_locked(&pretend("read-only")).is_empty());
        assert!(lights_locked(&demo::state("Gaming")).is_empty());
        // With the service quiet, only lights that the core sets can still be changed.
        let mut old = pretend("old");
        assert!(lights_locked(&old).is_empty());
        if let Some(lights) = old.core.as_mut().and_then(|core| core.lights.as_mut()) {
            lights.on = false;
        }
        assert!(!lights_locked(&old).is_empty());
    }

    #[test]
    fn an_empty_page_has_a_line_and_a_button() {
        let state = pretend("empty");
        for (page, desk) in
            [(OVERVIEW, false), (DEVICES, false), (DEVICES, true), (COOLING, false), (LIGHTING, false), (RULES, false)]
        {
            let shown = empty(&state, page, desk);
            assert!(shown.is_some_and(|e| !e.button.is_empty()), "page {page}, desk {desk}");
        }
        for page in [OVERVIEW, DEVICES, COOLING, LIGHTING, RULES] {
            assert_eq!(empty(&demo::state("Gaming"), page, false), None, "page {page}");
        }
    }
}
