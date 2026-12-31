//! Talks to the new core, which runs the plugins, and keeps trying when it isn't there.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cs_ipc::core::{Ask, LONGEST_SNAPSHOT, PROTOCOL_VERSION, Scene, Snapshot, Started};
use cs_ipc::history::{HistoryList, HistoryRange};
use cs_ipc::line::{self, LineDecoder};
use cs_ipc::rpc::Message;
use cs_model::{LightSet, LightState};
use cs_rules::Rule;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, sleep_until};

use crate::health::CoreLink;

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// Boxed: it is far larger than the other news.
    Snapshot(Box<Snapshot>),
    /// What it keeps of the past.
    Kept(HistoryList),
    /// The line that was asked for.
    Range(Box<HistoryRange>),
    /// It said no, in words for the user.
    Refused(String),
    /// Its answer to a rule that was sent to be saved: the yes, or the words of the no.
    Saved {
        rule: Rule,
        refused: Option<String>,
    },
    /// The same for a scene.
    SavedScene {
        scene: Scene,
        refused: Option<String>,
    },
    /// A scene was started. What it left alone is in here.
    Started(Started),
    Gone,
    /// It said no to the hello: it speaks another version.
    Differs,
}

/// The core's service, where installer/rust set one up.
pub const SERVICE: &str = "ControlSpawnCore";

/// Whether the core of this PC is a service.
#[cfg(windows)]
pub fn is_a_service() -> bool {
    counts_as_service(cs_win::service_installed(SERVICE))
}

#[cfg(not(windows))]
pub fn is_a_service() -> bool {
    false
}

/// An installed service counts, running or not. When Windows can't say, there is one too: that is the careful answer.
pub fn counts_as_service(installed: io::Result<bool>) -> bool {
    installed.unwrap_or(true)
}

/// What to make of a core that doesn't answer. Asked anew each time: setup changes the answer while the window is open.
#[cfg(windows)]
pub fn why_gone() -> CoreLink {
    link_when_gone(cs_win::service_disabled(SERVICE))
}

#[cfg(not(windows))]
pub fn why_gone() -> CoreLink {
    CoreLink::Gone
}

/// `disabled` is None where there is no service. When Windows can't say, the window only waits: nobody is told to run
/// setup on a guess.
pub fn link_when_gone(disabled: io::Result<Option<bool>>) -> CoreLink {
    match disabled {
        Ok(None) => CoreLink::Gone,
        Ok(Some(true)) => CoreLink::Disabled,
        Ok(Some(false)) | Err(_) => CoreLink::Waits,
    }
}

/// The core that a window may start: the one beside it, if one lies there. None where the core is a service, wherever
/// the window came from: while the service is down, ours would take its pipe's name and keep it out.
pub fn own_core(service: bool, window: &Path) -> Option<PathBuf> {
    let program = window.with_file_name(format!("controlspawn-core{}", std::env::consts::EXE_SUFFIX));
    (!service && program.is_file()).then_some(program)
}

const TRY_AGAIN: Duration = Duration::from_secs(1);
/// So many tries without a pipe, and nobody is there. A core that was just started needs a moment.
const PATIENCE: u32 = 5;

/// Said once it gets there, and again every so often: why nobody is there can change meanwhile.
fn says_gone(missed: u32) -> bool {
    missed.is_multiple_of(PATIENCE)
}

/// A mouse can move a slider a thousand times a second. The core gets one change in this time.
const GATHER: Duration = Duration::from_millis(20);

/// Runs until `tell` returns false or nobody can ask any more.
pub async fn follow(mut asks: mpsc::UnboundedReceiver<Ask>, mut tell: impl FnMut(News) -> bool) {
    let mut missed: u32 = 0;
    loop {
        let news = match open().await {
            Ok(pipe) => {
                missed = 0;
                match talk(pipe, &mut asks, &mut tell).await {
                    Ok(End::NobodyLeft) => return,
                    Ok(End::Differs) => Some(News::Differs),
                    Ok(End::Closed) | Err(_) => Some(News::Gone),
                }
            }
            Err(_) => {
                missed = missed.saturating_add(1);
                says_gone(missed).then_some(News::Gone)
            }
        };
        if news.is_some_and(|news| !tell(news)) {
            return;
        }
        sleep(TRY_AGAIN).await;
        // What was asked while nobody was there would come as a surprise later.
        while asks.try_recv().is_ok() {}
        if asks.is_closed() {
            return;
        }
    }
}

enum Waits {
    Rule(Rule),
    Scene(Scene),
    Start,
    /// `history.list`, `history.keep` and `history.deleteAll`: what is kept.
    List,
    /// `history.range`: one line.
    Range,
}

/// More questions than this aren't waited for: one that never gets its answer makes way for the newer ones.
const MOST_WAITS: usize = 64;

/// Notes what the request with this number asked, if its answer says more than yes.
fn note(waits: &mut Vec<(u64, Waits)>, number: u64, ask: &Ask) {
    let asked = match ask {
        Ask::SaveRule(save) => Waits::Rule(save.rule.clone()),
        Ask::SaveScene(save) => Waits::Scene(save.scene.clone()),
        Ask::StartScene(_) => Waits::Start,
        Ask::HistoryList(_) | Ask::KeepHistory(_) | Ask::DeleteHistory(_) => Waits::List,
        Ask::HistoryRange(_) => Waits::Range,
        _ => return,
    };
    if waits.len() >= MOST_WAITS {
        waits.remove(0);
    }
    waits.push((number, asked));
}

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Closed,
    NobodyLeft,
    Differs,
}

/// One connection, from hello to its end.
pub async fn talk<S>(pipe: S, asks: &mut mpsc::UnboundedReceiver<Ask>, mut tell: impl FnMut(News) -> bool) -> io::Result<End>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut reader, mut writer) = tokio::io::split(pipe);
    let (mut lines, mut chunk) = (LineDecoder::with_limit(LONGEST_SNAPSHOT), vec![0; 16 * 1024]);
    let mut number = 0;
    let mut waiting = vec![Ask::Hello { protocol: PROTOCOL_VERSION }];
    let mut send_at = Instant::now();
    // What waits for an answer that says more than yes, by the number of the request.
    let mut waits: Vec<(u64, Waits)> = Vec::new();
    loop {
        tokio::select! {
            got = reader.read(&mut chunk) => {
                let n = got?;
                if n == 0 {
                    return Ok(End::Closed);
                }
                lines.push(&chunk[..n]);
                while let Some(line) = lines.next_line().map_err(io::Error::other)? {
                    let news = match Message::parse(&line).map_err(io::Error::other)? {
                        Message::Notification { params, .. } => News::Snapshot(Box::new(serde_json::from_value(params)?)),
                        // The hello is always the first request.
                        Message::Reply { id: 1, result: Err(_) } => return Ok(End::Differs),
                        Message::Reply { id, result } => {
                            // Kept oldest first, for [`note`].
                            let asked = waits.iter().position(|(number, _)| *number == id).map(|at| waits.remove(at).1);
                            match (asked, result.map_err(|error| error.message)) {
                                (Some(Waits::Rule(rule)), result) => News::Saved { rule, refused: result.err() },
                                (Some(Waits::Scene(scene)), result) => News::SavedScene { scene, refused: result.err() },
                                (_, Err(why)) => News::Refused(why),
                                (Some(Waits::Start), Ok(started)) => News::Started(serde_json::from_value(started)?),
                                // What breaks a limit of the history says nothing.
                                (Some(Waits::List), Ok(list)) => match serde_json::from_value(list) {
                                    Ok(list) => News::Kept(list),
                                    Err(_) => continue,
                                },
                                (Some(Waits::Range), Ok(range)) => match serde_json::from_value(range) {
                                    Ok(range) => News::Range(Box::new(range)),
                                    Err(_) => continue,
                                },
                                (None, Ok(_)) => continue,
                            }
                        }
                        // A newer core may say more than we know.
                        Message::Request { .. } => continue,
                    };
                    if !tell(news) {
                        return Ok(End::NobodyLeft);
                    }
                }
            }
            ask = asks.recv() => match ask {
                Some(ask) => gather(&mut waiting, ask),
                None => return Ok(End::NobodyLeft),
            },
            () = sleep_until(send_at), if !waiting.is_empty() => {
                for ask in waiting.drain(..) {
                    number += 1;
                    note(&mut waits, number, &ask);
                    writer.write_all(&line::encode(&ask.into_request(number)).map_err(io::Error::other)?).await?;
                }
                send_at = Instant::now() + GATHER;
            }
        }
    }
}

/// Changes of one lamp become one change, with the newest value of each field.
fn gather(waiting: &mut Vec<Ask>, ask: Ask) {
    if let (Some(Ask::SetLight { device, set }), Ask::SetLight { device: same, set: newer }) = (waiting.last_mut(), &ask)
        && device == same
    {
        *set = merged(set.get(), newer.get());
        return;
    }
    // For the lights, each of these says all there is to say, so the newest is enough.
    match (waiting.last_mut(), &ask) {
        (Some(last @ Ask::SetLights { .. }), Ask::SetLights { .. })
        | (Some(last @ Ask::SetEveryPart(_)), Ask::SetEveryPart(_)) => *last = ask,
        (Some(Ask::SetPart(old)), Ask::SetPart(new)) if old.part == new.part => old.look.clone_from(&new.look),
        _ => waiting.push(ask),
    }
}

fn merged(old: &LightState, new: &LightState) -> LightSet {
    let tone = if new.color.is_some() || new.kelvin.is_some() { new } else { old };
    let merged = LightState {
        on: new.on.or(old.on),
        brightness: new.brightness.or(old.brightness),
        color: tone.color,
        kelvin: tone.kelvin,
    };
    // Both halves were fine, and the tone comes from one of them.
    LightSet::new(merged).unwrap_or_default()
}

/// A service's pipe has to be the service's own. See [`cs_win::open_core_pipe`].
#[cfg(windows)]
async fn open() -> io::Result<impl AsyncRead + AsyncWrite + Unpin> {
    cs_win::open_core_pipe(&format!(r"\\.\pipe\{}", cs_ipc::core::PIPE_NAME), SERVICE)
}

#[cfg(not(windows))]
async fn open() -> io::Result<tokio::io::DuplexStream> {
    Err(io::Error::other("the core only runs on Windows"))
}

#[cfg(test)]
mod tests {
    use cs_ipc::core::{EveryPart, LightPart, Lights, LightsLook, PartLook, SceneName, Skipped};
    use cs_ipc::history::{Keep, Nothing, RangeAsk, Series};
    use serde_json::json;

    use super::*;

    fn set(set: serde_json::Value) -> Ask {
        Ask::SetLight { device: "com.example.lamp:1".parse().unwrap(), set: serde_json::from_value(set).unwrap() }
    }

    #[test]
    fn a_thousand_steps_of_a_slider_are_one_change() {
        let mut waiting = Vec::new();
        gather(&mut waiting, set(json!({ "on": true, "kelvin": 2700 })));
        for percent in 1..=90 {
            gather(&mut waiting, set(json!({ "brightness": percent })));
        }
        gather(&mut waiting, set(json!({ "color": "#0000FF" })));
        assert_eq!(waiting, [set(json!({ "on": true, "brightness": 90, "color": "#0000FF" }))]);
        gather(&mut waiting, Ask::FindDevices {});
        gather(&mut waiting, set(json!({ "on": false })));
        assert_eq!(waiting.len(), 3, "what was asked in between keeps its place");
        for brightness in [0.1, 0.2, 0.3] {
            gather(&mut waiting, Ask::SetLights { on: true, look: LightsLook { brightness, ..LightsLook::default() } });
        }
        let last = Ask::SetLights { on: true, look: LightsLook { brightness: 0.3, ..LightsLook::default() } };
        assert_eq!((waiting.len(), waiting.last()), (4, Some(&last)));
        // Two parts don't become one, and neither do a part and all of them.
        let part =
            |part, brightness| Ask::SetPart(PartLook { part, look: Some(LightsLook { brightness, ..LightsLook::default() }) });
        let every = |brightness| Ask::SetEveryPart(EveryPart { look: LightsLook { brightness, ..LightsLook::default() } });
        for ask in [part(LightPart::Pump, 0.1), part(LightPart::Pump, 0.2), part(LightPart::Board, 0.3), every(0.4), every(0.5)] {
            gather(&mut waiting, ask);
        }
        assert_eq!(waiting[4..], [part(LightPart::Pump, 0.2), part(LightPart::Board, 0.3), every(0.5)]);
    }

    #[tokio::test]
    async fn answers_about_the_past_are_known_by_their_numbers_and_only_sound_ones_are_news() {
        let (ours, theirs) = tokio::io::duplex(4096);
        let (ask, mut asks) = mpsc::unbounded_channel();
        let series = Series::Pc { name: "cpu".to_owned().try_into().unwrap() };
        let range = || Ask::HistoryRange(RangeAsk::new(series.clone(), 1, 2, 10).unwrap());
        for question in [
            Ask::HistoryList(Nothing {}),
            Ask::FindDevices {},
            range(),
            Ask::KeepHistory(Keep { on: true }),
            Ask::DeleteHistory(Nothing {}),
            range(),
        ] {
            ask.send(question).unwrap();
        }
        let core = async move {
            let (reader, mut writer) = tokio::io::split(theirs);
            let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(reader));
            for _ in 0..7 {
                lines.next_line().await.unwrap().unwrap();
            }
            let list = r#""result":{"on":true,"bytes":0,"series":[]}"#;
            let line = r#""result":{"series":{"of":"pc","name":"cpu"},"from":1,"to":2,"points":[]}"#;
            let broken = r#""result":{"series":{"of":"pc","name":"cpu"},"from":2,"to":1,"points":[]}"#;
            for (id, answer) in [
                (1, r#""result":{}"#),
                // Looks like a list, but nobody asked about the past with this one.
                (3, list),
                (4, broken),
                (2, list),
                (5, r#""error":{"code":1,"message":"No."}"#),
                (6, r#""result":{"series":7}"#),
                (7, line),
            ] {
                writer.write_all(format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},{answer}}}\n").as_bytes()).await.unwrap();
            }
            std::future::pending::<()>().await;
        };
        let mut heard = Vec::new();
        let window = talk(ours, &mut asks, |news| {
            heard.push(news);
            heard.len() < 3
        });
        tokio::select! {
            end = window => assert_eq!(end.unwrap(), End::NobodyLeft),
            () = core => {}
        }
        let kept = News::Kept(HistoryList { on: true, ..HistoryList::default() });
        assert_eq!(heard[..2], [kept, News::Refused("No.".into())]);
        assert!(matches!(&heard[2], News::Range(range) if range.to == 2), "{heard:?}");
    }

    #[test]
    fn questions_without_an_answer_don_t_pile_up() {
        let mut waits = Vec::new();
        for number in 1..=1000 {
            note(&mut waits, number, &Ask::HistoryList(Nothing {}));
            note(&mut waits, number, &Ask::FindDevices {});
        }
        let numbers: Vec<u64> = waits.iter().map(|(number, _)| *number).collect();
        assert_eq!(numbers, (1001 - MOST_WAITS as u64..=1000).collect::<Vec<_>>(), "the oldest made way");
    }

    #[tokio::test]
    async fn a_refused_hello_means_another_version() {
        let (ours, mut theirs) = tokio::io::duplex(4096);
        let no = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32600,\"message\":\"No.\"}}\n";
        theirs.write_all(no).await.unwrap();
        let (_ask, mut asks) = mpsc::unbounded_channel();
        assert_eq!(talk(ours, &mut asks, |_| true).await.unwrap(), End::Differs);
    }

    #[test]
    fn a_window_starts_a_core_only_where_windows_says_there_is_no_service() {
        let folder = std::env::temp_dir().join(format!("controlspawn-own-core-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let window = folder.join("ControlSpawn-Preview.exe");
        let core = folder.join(format!("controlspawn-core{}", std::env::consts::EXE_SUFFIX));
        let start = |installed| own_core(counts_as_service(installed), &window);
        let _ = std::fs::remove_file(&core);
        assert_eq!(start(Ok(false)), None, "no core lies there");
        std::fs::write(&core, "").unwrap();
        assert_eq!(start(Ok(false)), Some(core.clone()));
        assert_eq!(start(Ok(true)), None, "installed, running or not, and wherever this window lies");
        assert_eq!(start(Err(io::Error::other("no answer"))), None, "Windows can't say");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn only_a_disabled_service_asks_for_setup() {
        assert_eq!(link_when_gone(Ok(None)), CoreLink::Gone);
        assert_eq!(link_when_gone(Ok(Some(true))), CoreLink::Disabled);
        assert_eq!(link_when_gone(Ok(Some(false))), CoreLink::Waits);
        assert_eq!(link_when_gone(Err(io::Error::other("no answer"))), CoreLink::Waits, "Windows can't say");
    }

    #[test]
    fn a_missing_core_is_told_again_and_again() {
        let told: Vec<u32> = (1..=16).filter(|missed| says_gone(*missed)).collect();
        assert_eq!(told, [5, 10, 15]);
    }

    #[tokio::test]
    async fn a_saved_rule_and_a_scene_get_their_own_answers() {
        let rule = |id: &str| -> Rule {
            let rule = json!({ "id": id, "enabled": true, "when": "pcLocked", "do": { "scene": "Night" }, "then": "stay" });
            serde_json::from_value(rule).unwrap()
        };
        let (ours, theirs) = tokio::io::duplex(4096);
        let (ask, mut asks) = mpsc::unbounded_channel();
        for id in ["yes", "no"] {
            ask.send(Ask::SaveRule(cs_ipc::core::RuleSave { rule: rule(id), was: None })).unwrap();
        }
        ask.send(Ask::FindDevices {}).unwrap();
        for name in ["Night", "Gone"] {
            ask.send(Ask::StartScene(SceneName { name: name.into() })).unwrap();
        }
        // Answers the hello and the rest once all are there. Not in their order: a scene can take longer.
        let core = async move {
            let (reader, mut writer) = tokio::io::split(theirs);
            let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(reader));
            for _ in 0..6 {
                lines.next_line().await.unwrap().unwrap();
            }
            let left = r#""id":5,"result":{"skipped":[{"what":"lights","why":"Not now."}]}"#;
            let gone = r#""id":6,"error":{"code":1,"message":"Gone."}"#;
            let no = r#""id":3,"error":{"code":1,"message":"No."}"#;
            for answer in [r#""id":1,"result":{}"#, r#""id":4,"result":{}"#, left, r#""id":2,"result":{}"#, no, gone] {
                writer.write_all(format!("{{\"jsonrpc\":\"2.0\",{answer}}}\n").as_bytes()).await.unwrap();
            }
            // Kept open, so the window's end doesn't close first.
            std::future::pending::<()>().await;
        };
        let mut heard = Vec::new();
        let window = talk(ours, &mut asks, |news| {
            heard.push(news);
            heard.len() < 4
        });
        tokio::select! {
            end = window => assert_eq!(end.unwrap(), End::NobodyLeft),
            () = core => {}
        }
        let saved = |id, refused: Option<&str>| News::Saved { rule: rule(id), refused: refused.map(str::to_owned) };
        let started = News::Started(Started { skipped: vec![Skipped::Lights { why: "Not now.".into() }] });
        assert_eq!(heard, [started, saved("yes", None), saved("no", Some("No.")), News::Refused("Gone.".into())]);
    }

    /// With the real core on the other end.
    #[tokio::test]
    async fn hears_the_core_and_its_refusals() {
        let (core, door) = cs_core::core::Core::new();
        let core = tokio::spawn(core.run(std::future::pending()));
        let (ours, theirs) = tokio::io::duplex(4096);
        tokio::spawn(cs_core::serve::serve(theirs, door));
        let (ask, mut asks) = mpsc::unbounded_channel();
        let mut heard = Vec::new();
        ask.send(set(json!({ "on": true }))).unwrap();
        let end = talk(ours, &mut asks, |news| {
            heard.push(news);
            heard.len() < 2
        });
        assert_eq!(end.await.unwrap(), End::NobodyLeft);
        let look = LightsLook::default();
        let (own, parts, left_alone, connectors, from_scene) = Default::default();
        let lights = Lights { on: false, look, own, parts, left_alone, waits: None, connectors, from_scene };
        let first = Snapshot { lights: Some(lights), scenes: cs_core::scenes::six(), ..Snapshot::default() };
        assert_eq!(heard, [News::Snapshot(Box::new(first)), News::Refused("That device isn't there any more.".into())]);
        core.abort();
    }
}
