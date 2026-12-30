//! Which scene the lock, game and night rules want right now. A port of today's `AutomationEngine`.

use serde::{Deserialize, Serialize};

/// Where game stores install games. Launchers and tools inside these folders are left out below.
const GAME_FOLDERS: [&str; 9] = [
    r"\steamapps\common\",
    r"\epic games\",
    r"\riot games\",
    r"\xboxgames\",
    r"\gog galaxy\games\",
    r"\gog games\",
    r"\ubisoft game launcher\games\",
    r"\ea games\",
    r"\battle.net\",
];
const NOT_GAMES: [&str; 12] = [
    r"\epic games\launcher\",
    r"\riot client\",
    r"\steamworks shared\",
    r"\_commonredist\",
    r"\redist\",
    r"\directx\",
    r"\battle.net\battle.net",
    "crashreport",
    "crashhandler",
    "easyanticheat",
    "battleye",
    "unitycrashhandler",
];

/// The same fields, names and defaults as `AutomationSettings` in C#, so today's settings load unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleSettings {
    pub game_enabled: bool,
    pub game_scene: String,
    pub night_enabled: bool,
    pub night_scene: String,
    pub night_start: String,
    pub night_end: String,
    pub lock_enabled: bool,
    pub lock_scene: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra_games: Option<Vec<String>>,
}

impl Default for RuleSettings {
    fn default() -> Self {
        Self {
            game_enabled: true,
            game_scene: "Gaming".into(),
            night_enabled: true,
            night_scene: "Night".into(),
            night_start: "23:00".into(),
            night_end: "07:00".into(),
            lock_enabled: true,
            lock_scene: "Away".into(),
            extra_games: None,
        }
    }
}

/// What woke a rule up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    Lock,
    Game,
    Night,
    /// A temperature passed a limit, a device finished, or a plugin reported something.
    Event,
}

impl Trigger {
    /// Fan rule 9: only the built-in rules may bring a scene's fan mode with them. The guardian checks this again.
    pub fn may_change_fans(self) -> bool {
        matches!(self, Trigger::Lock | Trigger::Game | Trigger::Night)
    }
}

/// Minutes after midnight, on the user's own clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    pub fn new(hour: u8, minute: u8) -> Option<Self> {
        (hour < 24 && minute < 60).then(|| Self(u16::from(hour) * 60 + u16::from(minute)))
    }

    /// `7:00` or `07:00`.
    pub fn parse(text: &str) -> Option<Self> {
        let (hour, minute) = text.trim().split_once(':')?;
        let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit());
        if !(1..=2).contains(&hour.len()) || minute.len() != 2 || !digits(hour) || !digits(minute) {
            return None;
        }
        Self::new(hour.parse().ok()?, minute.parse().ok()?)
    }

    /// True inside the window. A window like 23:00 to 07:00 goes past midnight. Equal ends mean never.
    pub fn is_between(self, start: Self, end: Self) -> bool {
        if start < end { self >= start && self < end } else { start != end && (self >= start || self < end) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub trigger: Trigger,
    pub scene: String,
    /// Said to the user, for example "Cyberpunk2077 is running".
    pub detail: String,
}

/// A locked PC beats a game, and a game beats the night. A rule whose scene is gone is skipped.
/// `programs` is only walked when the game rule could win, because listing programs is slow.
pub fn decide<S: AsRef<str>>(
    rules: &RuleSettings,
    scenes: &[&str],
    now: TimeOfDay,
    locked: bool,
    programs: impl IntoIterator<Item = S>,
) -> Option<Decision> {
    let known = |scene: &str| scenes.iter().any(|s| same(s, scene));
    let make = |trigger, scene: &String, detail| Some(Decision { trigger, scene: scene.clone(), detail });
    if rules.lock_enabled && locked && known(&rules.lock_scene) {
        return make(Trigger::Lock, &rules.lock_scene, "The PC is locked".into());
    }
    if rules.game_enabled
        && known(&rules.game_scene)
        && let Some(game) = find_game(programs, rules.extra_games.as_deref().unwrap_or_default())
    {
        return make(Trigger::Game, &rules.game_scene, format!("{game} is running"));
    }
    if rules.night_enabled
        && known(&rules.night_scene)
        && let (Some(start), Some(end)) = (TimeOfDay::parse(&rules.night_start), TimeOfDay::parse(&rules.night_end))
        && now.is_between(start, end)
    {
        return make(Trigger::Night, &rules.night_scene, format!("Night hours, {}–{}", rules.night_start, rules.night_end));
    }
    None
}

/// The first running program that looks like a game, by its file name without `.exe`.
pub fn find_game<S: AsRef<str>>(programs: impl IntoIterator<Item = S>, extra: &[String]) -> Option<String> {
    let extra: Vec<&str> = extra.iter().map(|g| stem(g.trim())).filter(|g| !g.is_empty()).collect();
    programs.into_iter().find_map(|path| {
        let path = path.as_ref();
        if path.trim().is_empty() {
            return None;
        }
        let name = stem(path);
        let lower = path.replace('/', r"\").to_lowercase();
        let installed_game = GAME_FOLDERS.iter().any(|f| lower.contains(f)) && !NOT_GAMES.iter().any(|f| lower.contains(f));
        (installed_game || extra.iter().any(|g| same(g, name))).then(|| name.to_owned())
    })
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

// Paths come from Windows, but these tests also run on Linux, so std::path would split them wrongly.
fn stem(path: &str) -> &str {
    let name = path.rsplit(['\\', '/', ':']).next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENES: [&str; 3] = ["Gaming", "Night", "Away"];
    const GAME: [&str; 1] = [r"D:\steamapps\common\Game\game.exe"];
    const NONE: [&str; 0] = [];

    fn at(hour: u8, minute: u8) -> TimeOfDay {
        TimeOfDay::new(hour, minute).unwrap()
    }
    fn trigger(rules: &RuleSettings, scenes: &[&str], now: TimeOfDay, locked: bool, programs: &[&str]) -> Option<Trigger> {
        decide(rules, scenes, now, locked, programs).map(|d| d.trigger)
    }

    // The next four tests carry the same cases as AutomationTests.cs.
    #[test]
    fn detects_games_by_install_folder_but_not_launchers() {
        for (path, expected) in [
            (r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077\bin\x64\Cyberpunk2077.exe", Some("Cyberpunk2077")),
            (
                r"C:\Program Files\Epic Games\Fortnite\FortniteGame\Binaries\Win64\FortniteClient-Win64-Shipping.exe",
                Some("FortniteClient-Win64-Shipping"),
            ),
            (r"C:\XboxGames\Forza Horizon 5\Content\ForzaHorizon5.exe", Some("ForzaHorizon5")),
            (r"C:\Program Files (x86)\Steam\steam.exe", None),
            (r"C:\Program Files\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe", None),
            (r"D:\SteamLibrary\steamapps\common\Steamworks Shared\_CommonRedist\vcredist.exe", None),
            (r"C:\Windows\explorer.exe", None),
        ] {
            assert_eq!(find_game([path], &[]).as_deref(), expected, "{path}");
        }
    }

    #[test]
    fn extra_games_match_by_program_name() {
        let found = find_game([r"C:\Users\me\AppData\Local\osu!\osu!.exe"], &["osu!.exe".to_owned()]);
        assert_eq!(found.as_deref(), Some("osu!"));
        assert_eq!(find_game([r"C:\tools\a.exe"], &["  ".to_owned()]), None);
    }

    #[test]
    fn the_night_window_wraps_past_midnight() {
        let (start, end) = (at(23, 0), at(7, 0));
        for (hour, minute, inside) in [(23, 30, true), (3, 0, true), (7, 0, false), (12, 0, false), (22, 59, false)] {
            assert_eq!(at(hour, minute).is_between(start, end), inside, "{hour}:{minute}");
        }
        assert!(at(13, 0).is_between(at(12, 0), at(14, 0)));
        assert!(!at(12, 0).is_between(at(12, 0), at(12, 0)), "equal ends mean the rule never runs");
    }

    #[test]
    fn lock_beats_game_beats_night_and_missing_scenes_are_skipped() {
        let rules = RuleSettings::default();
        let (noon, midnight) = (at(12, 0), at(0, 30));
        assert_eq!(trigger(&rules, &SCENES, midnight, true, &GAME), Some(Trigger::Lock));
        assert_eq!(trigger(&rules, &SCENES, midnight, false, &GAME), Some(Trigger::Game));
        assert_eq!(trigger(&rules, &SCENES, midnight, false, &NONE), Some(Trigger::Night));
        assert_eq!(trigger(&rules, &SCENES, noon, false, &NONE), None);
        let no_lock = RuleSettings { lock_enabled: false, ..rules.clone() };
        assert_eq!(trigger(&no_lock, &SCENES, noon, true, &NONE), None);
        assert_eq!(trigger(&rules, &["Night"], midnight, true, &GAME), Some(Trigger::Night));
    }

    #[test]
    fn programs_are_not_listed_when_the_game_rule_cannot_win() {
        let boom = || std::iter::from_fn(|| -> Option<&str> { panic!("listing programs was not needed") });
        let off = RuleSettings { game_enabled: false, ..Default::default() };
        assert_eq!(decide(&off, &SCENES, at(12, 0), false, boom()), None);
        assert!(decide(&RuleSettings::default(), &SCENES, at(12, 0), true, boom()).is_some());
    }

    #[test]
    fn bad_times_switch_the_rule_off_instead_of_guessing() {
        for bad in ["", "7", "7:0", "24:00", "12:60", "+7:00", "-1:00", "07:00:00", "007:00"] {
            assert_eq!(TimeOfDay::parse(bad), None, "{bad}");
        }
        assert_eq!(TimeOfDay::parse(" 7:05 "), TimeOfDay::new(7, 5));
        let broken = RuleSettings { night_start: "late".into(), ..Default::default() };
        assert_eq!(trigger(&broken, &SCENES, at(2, 0), false, &NONE), None);
    }

    #[test]
    fn reads_the_settings_the_csharp_app_writes() {
        let saved = r#"{"gameEnabled":false,"gameScene":"Gaming","nightEnabled":true,"nightScene":"Night","nightStart":"22:30","nightEnd":"07:00","lockEnabled":true,"lockScene":"Away"}"#;
        let rules: RuleSettings = serde_json::from_str(saved).unwrap();
        assert!(!rules.game_enabled);
        assert_eq!(serde_json::to_string(&rules).unwrap(), saved);
        assert_eq!(serde_json::from_str::<RuleSettings>("{}").unwrap(), RuleSettings::default());
    }

    #[test]
    fn only_built_in_rules_may_touch_fans() {
        assert!([Trigger::Lock, Trigger::Game, Trigger::Night].iter().all(|t| t.may_change_fans()));
        assert!(!Trigger::Event.may_change_fans());
    }
}
