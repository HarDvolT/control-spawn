//! One connection to OpenRGB: what to ask, in which order, and which answers count.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::controller::{Controller, ModeSettings, Rgb};
use crate::message::{self, HEADER, Header, Reader, id};
use crate::{Error, MAX_DEVICES, MAX_LIST, MAX_VERSION};

/// The state of one connection. It never waits and never sends: the app does both.
#[derive(Debug)]
pub struct Client {
    version: u32,
    /// The version the server says it speaks, which can be newer than ours.
    speaks: u32,
    state: State,
    /// The start of a message whose end hasn't arrived yet.
    buffer: Vec<u8>,
    devices: Vec<Controller>,
    /// Bytes of the list so far, against [`MAX_LIST`].
    list_size: usize,
    /// Count requests without an answer. Only the answer to the newest one is used.
    counts_owed: u8,
    /// The device whose description hasn't arrived yet.
    data_owed: Option<u32>,
    /// Devices we stopped waiting for. Their answers can still come, at any time: OpenRGB 1.1 answers for each device
    /// on a thread of its own, so answers overtake each other.
    late: BTreeSet<u32>,
    /// The list was started over because an answer didn't come.
    retried: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Waiting for the server's protocol version.
    Greeting,
    /// Reading the list. `total` is unknown until the count arrives.
    Listing {
        total: Option<u32>,
    },
    Ready,
    /// The list is right, and one device is described again.
    Checking,
    /// The list changed on the other side, so device numbers may now mean other devices.
    Outdated,
    Broken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The whole list was read. It is in [`Client::devices`].
    Devices,
    /// The device that [`Client::check`] asked about was described again. [`Client::devices`] has what is new.
    Checked { device: usize },
    /// The list is no longer right. Call [`Client::refresh`], at most once a second: OpenRGB can say this many times
    /// in a row. Don't reconnect for it. That sets every device up again, and the lights flash.
    ListChanged,
}

/// What came out of some received bytes.
#[derive(Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct Received {
    /// Send this to OpenRGB, if it isn't empty.
    pub send: Vec<u8>,
    pub events: Vec<Event>,
    /// OpenRGB said that its list changed, also when we knew already that ours is old.
    pub changed: bool,
}

/// More unanswered count requests than this, and the server isn't answering at all.
const MAX_COUNTS_OWED: u8 = 8;
/// Before this version, "take our colours" only changes a number inside OpenRGB, and the device stays as it was.
const REALLY_SWITCHES: u32 = 6;

impl Client {
    /// For a new connection. Gives the bytes to send first.
    ///
    /// The oldest OpenRGB (protocol 0) doesn't answer them. [`Client::no_answer`] then says [`Error::NoGreeting`].
    pub fn connect() -> (Self, Vec<u8>) {
        (Self::new(State::Greeting), message::version(MAX_VERSION))
    }

    /// For a new connection to a server that didn't answer [`Client::connect`].
    pub fn connect_oldest() -> (Self, Vec<u8>) {
        let mut client = Self::new(State::Outdated);
        let send = [message::client_name(), client.start_list()].concat();
        (client, send)
    }

    fn new(state: State) -> Self {
        Self {
            version: 0,
            speaks: 0,
            state,
            buffer: Vec::new(),
            devices: Vec::new(),
            list_size: 0,
            counts_owed: 0,
            data_owed: None,
            late: BTreeSet::new(),
            retried: false,
        }
    }

    /// The protocol version both sides use, 0 to [`MAX_VERSION`].
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The devices, or nothing while the list isn't complete and up to date.
    pub fn devices(&self) -> &[Controller] {
        if self.state == State::Ready { &self.devices } else { &[] }
    }

    /// How long the app should wait for the next answer before it calls [`Client::no_answer`]. `None`: we aren't waiting
    /// for one. Start the clock again each time there was something to send, not each time something arrived.
    pub fn reply_timeout(&self) -> Option<Duration> {
        let waits = matches!(self.state, State::Greeting | State::Listing { .. } | State::Checking);
        waits.then_some(Duration::from_secs(2))
    }

    /// The time is up. OpenRGB 1.1 never answers a question about a device it is still setting up, so the first time we
    /// ask for the list again. After an error, close the connection.
    pub fn no_answer(&mut self) -> Result<Vec<u8>, Error> {
        match self.state {
            State::Checking | State::Listing { .. } if !self.retried || self.state == State::Checking => {
                let send = self.start_list();
                self.retried = true;
                return Ok(send);
            }
            State::Broken => return Err(Error::Broken),
            State::Ready | State::Outdated => return Ok(Vec::new()),
            State::Checking | State::Listing { .. } | State::Greeting => {}
        }
        let error = if self.state == State::Greeting { Error::NoGreeting } else { Error::NoAnswer };
        *self = Self::new(State::Broken);
        Err(error)
    }

    /// Takes bytes from OpenRGB, in pieces of any size. After an error the connection is of no use any more.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Received, Error> {
        if self.state == State::Broken {
            return Err(Error::Broken);
        }
        let mut received = Received::default();
        let result = self.read_all(bytes, &mut received);
        if result.is_err() {
            *self = Self::new(State::Broken);
        }
        result.map(|()| received)
    }

    fn read_all(&mut self, bytes: &[u8], received: &mut Received) -> Result<(), Error> {
        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.extend(bytes);
        let mut used = 0;
        while let Some(header) = message::header(&buffer[used..])? {
            let Some(data) = buffer[used + HEADER..].get(..header.size) else { break };
            self.read(&header, data, received)?;
            used += HEADER + header.size;
        }
        buffer.drain(..used);
        if buffer.is_empty() {
            buffer = Vec::new(); // a long device description shouldn't hold on to its memory
        }
        self.buffer = buffer;
        Ok(())
    }

    fn read(&mut self, header: &Header, data: &[u8], received: &mut Received) -> Result<(), Error> {
        let unexpected = Error::Unexpected { id: header.id, device: header.device };
        match header.id {
            id::VERSION if self.state == State::Greeting => {
                self.speaks = number(data)?;
                self.version = self.speaks.min(MAX_VERSION);
                received.send.extend(message::client_name());
                received.send.extend(self.start_list());
            }
            id::DEVICE_COUNT if self.counts_owed > 0 && header.device == 0 => {
                self.counts_owed -= 1;
                if self.counts_owed == 0 && self.state == (State::Listing { total: None }) {
                    let total = number(data)?;
                    if total > MAX_DEVICES {
                        return Err(Error::TooLarge);
                    }
                    self.state = State::Listing { total: Some(total) };
                    self.next_device(total, received);
                }
            }
            id::DEVICE_DATA if self.data_owed == Some(header.device) => {
                self.data_owed = None;
                if let State::Listing { total: Some(total) } = self.state {
                    self.list_size += data.len();
                    if self.list_size > MAX_LIST {
                        return Err(Error::TooLarge);
                    }
                    self.devices.push(Controller::read(data, self.version)?);
                    self.next_device(total, received);
                } else if self.state == State::Checking {
                    self.state = State::Ready;
                    if self.renew(header.device, data, received)? {
                        received.events.push(Event::Checked { device: header.device as usize });
                    }
                }
            }
            id::DEVICE_DATA if self.late.contains(&header.device) => {
                // Either an answer from before the list changed, or the right one after we took that older one for it.
                // The last answer about a device is always the newest, so if it differs, the list is wrong.
                self.renew(header.device, data, received)?;
            }
            id::VERSION | id::DEVICE_COUNT | id::DEVICE_DATA => return Err(unexpected),
            id::LIST_CHANGED if matches!(self.state, State::Listing { .. } | State::Ready | State::Checking) => {
                self.outdated();
                received.events.push(Event::ListChanged);
                received.changed = true;
            }
            id::LIST_CHANGED => received.changed = true,
            // Newer servers have more to say, such as how far their search for devices is. None of it concerns us.
            _ => {}
        }
        Ok(())
    }

    /// A newer description of a device we have. When it is another device there now, the whole list is wrong.
    fn renew(&mut self, device: u32, data: &[u8], received: &mut Received) -> Result<bool, Error> {
        let Some(known) = self.devices.get_mut(device as usize) else { return Ok(false) };
        let new = Controller::read(data, self.version)?;
        if new.is_same_as(known) {
            *known = new;
            return Ok(true);
        }
        self.outdated();
        received.events.push(Event::ListChanged);
        Ok(false)
    }

    fn next_device(&mut self, total: u32, received: &mut Received) {
        let next = self.devices.len() as u32;
        if next < total {
            self.data_owed = Some(next);
            received.send.extend(message::device_data(next, self.version));
        } else {
            self.state = State::Ready;
            received.events.push(Event::Devices);
        }
    }

    fn start_list(&mut self) -> Vec<u8> {
        self.outdated();
        self.state = State::Listing { total: None };
        self.counts_owed += 1;
        message::device_count()
    }

    fn outdated(&mut self) {
        self.state = State::Outdated;
        self.devices = Vec::new();
        self.list_size = 0;
        self.late.extend(self.data_owed.take());
    }

    /// Reads the device list again, over the same connection. [`Event::Devices`] says when it is there. Device numbers
    /// can change, so find each device again by its name, serial and location.
    pub fn refresh(&mut self) -> Result<Vec<u8>, Error> {
        match self.state {
            State::Broken => Err(Error::Broken),
            State::Greeting | State::Listing { .. } | State::Checking => Err(Error::Busy),
            State::Ready | State::Outdated if self.counts_owed >= MAX_COUNTS_OWED => {
                *self = Self::new(State::Broken);
                Err(Error::NoAnswer)
            }
            State::Ready | State::Outdated => {
                self.retried = false;
                Ok(self.start_list())
            }
        }
    }

    /// Whether OpenRGB marks the modes that a device saves by itself. When it doesn't, better leave its lights alone.
    pub fn says_what_is_saved(&self) -> bool {
        self.version >= 3
    }

    /// Asks for one device again, such as for the mode it is in: somebody can change that in OpenRGB's own window, and
    /// nobody tells us. [`Event::Checked`] says when the answer is there. Until then nothing else can be asked or sent.
    pub fn check(&mut self, device: usize) -> Result<Vec<u8>, Error> {
        let (number, _) = self.device(device)?;
        (self.state, self.data_owed) = (State::Checking, Some(number));
        Ok(message::device_data(number, self.version))
    }

    /// Switches a device to the mode in which it takes our colours. Needed once before the first colours. A device that
    /// was in a mode that saves gets none before [`Client::check`] shows that it left that mode.
    pub fn set_direct_mode(&mut self, device: usize) -> Result<Vec<u8>, Error> {
        let really = self.speaks >= REALLY_SWITCHES;
        let (number, controller) = self.device(device)?;
        let mode = controller.direct_mode()?;
        match controller.colors_are_saved() {
            true if !really => return Err(Error::SavesToDevice),
            true => {}
            false => controller.active_mode = mode.or(controller.active_mode),
        }
        Ok(message::direct_mode(number))
    }

    /// Switches a device to one of its own effects.
    pub fn set_mode(&mut self, device: usize, mode: usize, settings: ModeSettings) -> Result<Vec<u8>, Error> {
        let version = self.version;
        let (number, controller) = self.device(device)?;
        let index = u32::try_from(mode).map_err(|_| Error::NoSuchMode)?;
        let chosen = controller.modes.get_mut(mode).ok_or(Error::NoSuchMode)?;
        if chosen.saves_itself() {
            return Err(Error::SavesToDevice);
        }
        chosen.check(&settings)?;
        let before = std::mem::replace(&mut chosen.settings, settings);
        let bytes = message::set_mode(number, index, chosen, version);
        match bytes {
            Ok(_) => controller.active_mode = Some(mode),
            Err(_) => chosen.settings = before,
        }
        bytes
    }

    /// Sets every light of a device.
    pub fn set_colors(&mut self, device: usize, colors: &[Rgb]) -> Result<Vec<u8>, Error> {
        let (number, controller) = self.device(device)?;
        if colors.len() != controller.colors.len() {
            return Err(Error::WrongColorCount { expected: controller.colors.len() });
        }
        if controller.colors_are_saved() {
            return Err(Error::SavesToDevice);
        }
        message::set_colors(number, colors)
    }

    /// Sets the lights of one zone, and leaves the rest of the device alone.
    pub fn set_zone_colors(&mut self, device: usize, zone: usize, colors: &[Rgb]) -> Result<Vec<u8>, Error> {
        let (number, controller) = self.device(device)?;
        let index = u32::try_from(zone).map_err(|_| Error::NoSuchZone)?;
        let expected = controller.zone_lights(zone).ok_or(Error::NoSuchZone)?.len();
        if colors.len() != expected {
            return Err(Error::WrongColorCount { expected });
        }
        if controller.colors_are_saved() {
            return Err(Error::SavesToDevice);
        }
        message::set_zone_colors(number, index, colors)
    }

    /// Tells OpenRGB how many lights hang on a connector. A connector starts at 0, and its lights stay dark until then.
    /// Only do this when the number is really different: it sets the whole device up again.
    ///
    /// The device has other lights afterwards, so call [`Client::refresh`] before anything else. Then look at the zone:
    /// OpenRGB says nothing when it doesn't allow the change, and asking again won't help.
    pub fn resize_zone(&mut self, device: usize, zone: usize, lights: u32) -> Result<Vec<u8>, Error> {
        let (number, controller) = self.device(device)?;
        let index = u32::try_from(zone).map_err(|_| Error::NoSuchZone)?;
        let (min, max) = controller.zones.get(zone).map(|zone| (zone.min, zone.max)).ok_or(Error::NoSuchZone)?;
        // More than this wouldn't fit in a colour message anyway.
        let max = max.min(u16::MAX.into());
        if !(min..=max).contains(&lights) {
            return Err(Error::WrongZoneSize { min, max });
        }
        self.outdated();
        Ok(message::resize_zone(number, index, lights))
    }

    fn device(&mut self, index: usize) -> Result<(u32, &mut Controller), Error> {
        match self.state {
            State::Broken => return Err(Error::Broken),
            State::Ready => {}
            _ => return Err(Error::NoDeviceList),
        }
        let number = u32::try_from(index).map_err(|_| Error::NoSuchDevice)?;
        Ok((number, self.devices.get_mut(index).ok_or(Error::NoSuchDevice)?))
    }
}

fn number(data: &[u8]) -> Result<u32, Error> {
    let mut reader = Reader(data);
    let number = reader.u32()?;
    reader.end()?;
    Ok(number)
}
