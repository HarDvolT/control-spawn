//! Hands out the messages, one at a time: never too fast, and in an order the chip can use.

use std::collections::VecDeque;
use std::fmt;
use std::mem::take;
use std::time::Duration;

use crate::answer::{self, Answer, AnswerError};
use crate::board::Board;
use crate::message::{Command, Message, Question, Rgb, Zone};

/// At least this long from one message to the next, so at most 250 a second. Our board's real speed is unconfirmed. This is
/// the slower of the two boards the page has numbers for. It can't be changed from outside.
pub const MESSAGE_GAP: Duration = Duration::from_millis(4);
/// A still picture is sent again after this. It isn't needed as far as we know, but it repairs what another program changed.
const REPEAT: Duration = Duration::from_secs(2);
/// When to switch to direct mode, counted from the start or from waking up. One board ignored the switch for about 12 s
/// after it came up. Unconfirmed: that ours does it too, and that it also happens after sleep. The exact times are our choice.
const DIRECT_MODE_AT: [Duration; 6] = {
    const fn s(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }
    [s(0), s(5), s(10), s(15), s(20), s(30)]
};
/// The page wants a time limit on every question, but gives no number. This one is our choice.
const ANSWER_LIMIT: Duration = Duration::from_secs(1);
/// After a message that couldn't be written. Our choice, so that an unplugged device isn't asked 250 times a second.
const REST_AFTER_FAILURE: Duration = Duration::from_secs(1);
/// One look at the clock never counts for more than this. It is longer than every time above, and keeps a wild clock from
/// ever overflowing.
const LONGEST_STEP: Duration = Duration::from_secs(60);

/// What to do now.
#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Next {
    /// Write this now. Then call [`Sender::sent`] or [`Sender::failed`]. Nothing else comes out before that.
    Send(Message),
    /// Ask again after this time, or earlier if there are new colours or a new question.
    Wait(Duration),
    /// The chip didn't answer in time. The question is closed, so another one can be asked.
    NoAnswer(Question),
    /// The last message isn't reported yet. Call [`Sender::sent`] or [`Sender::failed`] first.
    Unfinished,
    /// Nothing to do until there are colours or a question.
    Idle,
}

/// One question at a time, so that an answer can be matched to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyAsking;

impl fmt::Display for AlreadyAsking {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the light controller hasn't answered the last question yet")
    }
}

impl std::error::Error for AlreadyAsking {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowError {
    /// Call [`Sender::drive`] first.
    NoBoard,
    /// This board has no such lights, or no count was given for them.
    NoSuchZone(Zone),
    /// Only whole zones can be shown, because a part would switch the rest off.
    WrongCount { zone: Zone, expected: usize, got: usize },
}

impl fmt::Display for ShowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoBoard => f.write_str("the board isn't set up yet"),
            Self::NoSuchZone(zone) => write!(f, "there are no lights for {zone}"),
            Self::WrongCount { zone, expected, got } => write!(f, "{zone} needs {expected} colours, not {got}"),
        }
    }
}

impl std::error::Error for ShowError {}

/// The only source of messages. Use **one for each device** and keep it as long as the device is open.
///
/// It has no clock. Every `now` is the time since some fixed moment, from a clock that doesn't jump (`Instant::elapsed`). If
/// it goes back anyway, that only counts as "no time has passed".
#[derive(Debug)]
pub struct Sender {
    seen: Duration,
    /// Our own time. It never goes back.
    clock: Duration,
    not_before: Duration,
    unfinished: bool,
    /// What the messages in `run` are for. A run is never cut: nothing else goes in between.
    job: Job,
    run: VecDeque<Message>,
    asking: Option<Asking>,
    lights: Option<Lights>,
}

#[derive(Debug, Default)]
enum Job {
    #[default]
    None,
    Ask,
    DirectMode,
    Zone(Zone, Vec<Rgb>),
}

#[derive(Debug, Clone, Copy)]
struct Asking {
    question: Question,
    /// When its last message went out. Before that nothing can be the answer.
    since: Option<Duration>,
}

/// Arrays are in the order of `Zone::ALL`.
#[derive(Debug)]
struct Lights {
    board: Board,
    /// The newest colours.
    wanted: [Option<Vec<Rgb>>; 4],
    /// The colours the chip got last, and when.
    shown: [Option<(Vec<Rgb>, Duration)>; 4],
    /// The rest of the picture that is going out. The next picture starts only when this one is through.
    picture: VecDeque<(Zone, Vec<Rgb>)>,
    started: Duration,
    /// How many times of `DIRECT_MODE_AT` are done.
    switched: usize,
    switch_again: bool,
}

impl Sender {
    /// The first message also waits for the gap, so a new `Sender` is no way around it.
    pub fn new(now: Duration) -> Self {
        Self {
            seen: now,
            clock: Duration::ZERO,
            not_before: MESSAGE_GAP,
            unfinished: false,
            job: Job::None,
            run: VecDeque::new(),
            asking: None,
            lights: None,
        }
    }

    /// Asks the chip something. **First read and throw away everything the device has already sent.** An old answer to the
    /// same question can't be told from a new one.
    pub fn ask(&mut self, question: Question) -> Result<(), AlreadyAsking> {
        if self.asking.is_some() {
            return Err(AlreadyAsking);
        }
        self.asking = Some(Asking { question, since: None });
        Ok(())
    }

    /// Give every report from the device to this. `Ok(None)` means it isn't the answer to the open question: keep waiting.
    pub fn receive(&mut self, report: &[u8]) -> Result<Option<Answer>, AnswerError> {
        let Some(Asking { question, since: Some(_) }) = self.asking else { return Ok(None) };
        let answer = answer::read(question, report);
        if !matches!(answer, Ok(None) | Err(AnswerError::WrongLength(_))) {
            self.asking = None;
        }
        answer
    }

    /// Starts to drive this board. The first colours switch it to direct mode. Also for a changed light count: all colours have
    /// to be given again then.
    pub fn drive(&mut self, board: Board, now: Duration) {
        self.look(now);
        self.lights = Some(Lights {
            board,
            wanted: Default::default(),
            shown: Default::default(),
            picture: VecDeque::new(),
            started: self.clock,
            switched: 0,
            switch_again: false,
        });
    }

    /// Stops, for example before OpenRGB takes over. A zone that is half sent is still finished, so go on until
    /// [`Next::Idle`]. The lights then keep their last colours.
    pub fn stop(&mut self) {
        self.lights = None;
    }

    /// Call this after the PC slept, and after the device was plugged in again. It repeats the start: direct mode a few times,
    /// and all colours.
    pub fn woke_up(&mut self, now: Duration) {
        // Before anything else: otherwise the hours of sleep would count as the first 30 s.
        self.look(now);
        if let Some(lights) = &mut self.lights {
            (lights.started, lights.switched) = (self.clock, 0);
        }
    }

    /// The newest colours, for one or more zones, each with all its lights. They replace colours that are still waiting. A zone
    /// that isn't named keeps its colours. After an error nothing is taken over.
    pub fn show(&mut self, zones: &[(Zone, &[Rgb])]) -> Result<(), ShowError> {
        let lights = self.lights.as_mut().ok_or(ShowError::NoBoard)?;
        for &(zone, colours) in zones {
            let expected = lights.board.lights(zone).ok_or(ShowError::NoSuchZone(zone))?;
            if colours.len() != expected {
                return Err(ShowError::WrongCount { zone, expected, got: colours.len() });
            }
        }
        for &(zone, colours) in zones {
            lights.wanted[zone.index()] = Some(colours.to_vec());
        }
        Ok(())
    }

    /// The next message if it is time for one, and otherwise what to wait for.
    pub fn next(&mut self, now: Duration) -> Next {
        self.look(now);
        if self.unfinished {
            return Next::Unfinished;
        }
        let answer_in = self.asking.and_then(|a| a.since).map(|since| (since + ANSWER_LIMIT).saturating_sub(self.clock));
        if let (Some(Duration::ZERO), Some(Asking { question, .. })) = (answer_in, self.asking) {
            self.asking = None;
            return Next::NoAnswer(question);
        }
        let send_in = self.work_in().map(|work| work.max(self.not_before.saturating_sub(self.clock)));
        if send_in != Some(Duration::ZERO) {
            return [send_in, answer_in].into_iter().flatten().min().map_or(Next::Idle, Next::Wait);
        }
        // Chosen only now and not before the wait, so that the newest colours win.
        if self.run.is_empty() {
            self.start_job();
        }
        let Some(message) = self.run.pop_front() else { return Next::Idle };
        if self.run.is_empty()
            && let (Job::Ask, Some(asking)) = (&self.job, &mut self.asking)
        {
            asking.since = Some(self.clock);
        }
        self.not_before = self.clock + MESSAGE_GAP;
        self.unfinished = true;
        Next::Send(message)
    }

    /// The message from [`Next::Send`] was written completely. It doesn't mean that the light is on: the chip never says so.
    pub fn sent(&mut self) {
        if !take(&mut self.unfinished) || !self.run.is_empty() {
            return;
        }
        if let (Job::Zone(zone, colours), Some(lights)) = (take(&mut self.job), &mut self.lights) {
            lights.shown[zone.index()] = Some((colours, self.clock));
        }
    }

    /// The message from [`Next::Send`] couldn't be written. After a second everything starts again with direct mode, because
    /// nobody knows what the chip got. A question that failed is dropped and can be asked again.
    pub fn failed(&mut self) {
        if !take(&mut self.unfinished) {
            return;
        }
        self.run.clear();
        self.not_before = self.clock + REST_AFTER_FAILURE;
        if let Job::Ask = take(&mut self.job) {
            self.asking = None;
        }
        if let Some(lights) = &mut self.lights {
            lights.switch_again = true;
        }
    }

    fn look(&mut self, now: Duration) {
        self.clock += now.saturating_sub(self.seen).min(LONGEST_STEP);
        self.seen = now;
    }

    /// How long until there is something to send, without the pause between messages. `None`: nothing at all.
    fn work_in(&self) -> Option<Duration> {
        let waiting_question = matches!(self.asking, Some(Asking { since: None, .. }));
        if !self.run.is_empty() || waiting_question { Some(Duration::ZERO) } else { self.lights.as_ref()?.work_in(self.clock) }
    }

    fn start_job(&mut self) {
        let mut start = |job, commands: &[Command]| {
            self.job = job;
            self.run = commands.iter().flat_map(|c| c.messages()).collect();
        };
        if let Some(Asking { question, since: None }) = self.asking {
            return start(Job::Ask, &[Command::Ask(question)]);
        }
        let Some(lights) = &mut self.lights else { return };
        if lights.switch_in(self.clock) == Some(Duration::ZERO) {
            let passed = self.clock.saturating_sub(lights.started);
            // Times that were missed don't pile up.
            lights.switched = DIRECT_MODE_AT.iter().filter(|at| **at <= passed).count();
            lights.switch_again = false;
            // The chip may have ignored all colours until now, so every zone is sent again after this.
            lights.shown = Default::default();
            lights.picture.clear();
            return start(Job::DirectMode, &lights.board.channels().map(Command::DirectMode).collect::<Vec<_>>());
        }
        if lights.picture.is_empty() {
            lights.picture = Zone::ALL.into_iter().filter_map(|z| Some((z, lights.zone_due(z, self.clock)?.clone()))).collect();
        }
        if let Some((zone, colours)) = lights.picture.pop_front() {
            let messages = Command::Zone(zone, &colours).messages();
            (self.job, self.run) = (Job::Zone(zone, colours), messages.into());
        }
    }
}

impl Lights {
    fn work_in(&self, now: Duration) -> Option<Duration> {
        if !self.picture.is_empty() {
            return Some(Duration::ZERO);
        }
        Zone::ALL.into_iter().filter_map(|z| self.zone_in(z, now)).chain(self.switch_in(now)).min()
    }

    /// How long until the next switch to direct mode. `None` also if there are no colours yet: the lights would go dark.
    fn switch_in(&self, now: Duration) -> Option<Duration> {
        self.wanted.iter().flatten().next()?;
        if self.switch_again {
            return Some(Duration::ZERO);
        }
        DIRECT_MODE_AT.get(self.switched).map(|at| (self.started + *at).saturating_sub(now))
    }

    /// How long until a zone has to be sent: now if its colours changed, otherwise at the next repeat.
    fn zone_in(&self, zone: Zone, now: Duration) -> Option<Duration> {
        let wanted = self.wanted[zone.index()].as_ref()?;
        Some(match &self.shown[zone.index()] {
            Some((shown, at)) if shown == wanted => (*at + REPEAT).saturating_sub(now),
            _ => Duration::ZERO,
        })
    }

    fn zone_due(&self, zone: Zone, now: Duration) -> Option<&Vec<Rgb>> {
        self.wanted[zone.index()].as_ref().filter(|_| self.zone_in(zone, now) == Some(Duration::ZERO))
    }
}
