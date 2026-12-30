//! The settings channels of USB devices.
//!
//! Windows splits a USB device into parts. We only ever open the ones on a page that the maker set aside (0xFF00 and
//! up), never those that carry keys, clicks or a security key.

use std::io;
use std::os::windows::io::OwnedHandle;
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW, CR_BUFFER_SMALL,
    CR_SUCCESS,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    GUID_DEVINTERFACE_HID, HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetAttributes,
    HidD_GetPreparsedData, HidP_GetCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, WaitForMultipleObjects};
use windows::core::{HSTRING, PCWSTR};

use crate::owned::{Step, own, raw};
use crate::text;

/// The first page that makers may use as they like.
const MAKERS: u16 = 0xFF00;
/// A device takes a message at once, or it is stuck.
const TAKES_WITHIN: Duration = Duration::from_millis(500);

/// One settings channel. Windows may show it as several parts, one for each length of message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// Windows' name for it, the same for all its parts.
    pub name: String,
    pub vendor: u16,
    pub product: u16,
    pub page: u16,
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    path: String,
    /// The length of its messages, with the report number in front.
    input: usize,
    output: usize,
}

/// The settings channels that are plugged in now, of these devices only: vendor and product.
pub fn channels(wanted: &[(u16, u16)]) -> io::Result<Vec<Channel>> {
    let mut found: Vec<Channel> = Vec::new();
    for path in paths()? {
        // By name first, so that no other device is even opened to ask what it is.
        if !wanted.iter().any(|(vendor, product)| text::is_usb_device(&path, *vendor, *product)) {
            continue;
        }
        // One that is just being pulled out can't answer. That isn't a reason to miss the others.
        let Ok((vendor, product, page, part)) = look(path) else { continue };
        if page < MAKERS || !wanted.contains(&(vendor, product)) {
            continue;
        }
        let name = text::channel(&part.path);
        match found.iter_mut().find(|c| c.name == name && c.page == page) {
            Some(channel) => channel.parts.push(part),
            None => found.push(Channel { name, vendor, product, page, parts: vec![part] }),
        }
    }
    Ok(found)
}

fn paths() -> io::Result<Vec<String>> {
    // The list can grow between the two calls.
    for _ in 0..5 {
        let mut size = 0;
        // SAFETY: Windows reads our GUID and writes a number to a variable of ours.
        let asked = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &raw mut size,
                &GUID_DEVINTERFACE_HID,
                PCWSTR::null(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if asked != CR_SUCCESS {
            return Err(io::Error::other(format!("the size of the list of USB devices: {asked:?}")));
        }
        let mut list = vec![0; size as usize];
        // SAFETY: Windows writes at most as much as `list` has room for.
        let got = unsafe {
            CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_HID, PCWSTR::null(), &mut list, CM_GET_DEVICE_INTERFACE_LIST_PRESENT)
        };
        match got {
            CR_SUCCESS => return Ok(text::list(&list)),
            CR_BUFFER_SMALL => {}
            other => return Err(io::Error::other(format!("the list of USB devices: {other:?}"))),
        }
    }
    Err(io::Error::other("the list of USB devices keeps growing"))
}

fn open_path(path: &str, access: u32) -> io::Result<OwnedHandle> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    // SAFETY: the name lives through the call.
    let handle = unsafe { CreateFileW(&HSTRING::from(path), access, share, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None) }
        .step("opening a USB device")?;
    // SAFETY: just opened, and nobody else has it.
    Ok(unsafe { own(handle) })
}

/// What a part is: vendor, product, page and lengths. It is opened without the right to read or write.
fn look(path: String) -> io::Result<(u16, u16, u16, Part)> {
    /// Windows' own notes about a device, which have to go back.
    struct Notes(PHIDP_PREPARSED_DATA);
    impl Drop for Notes {
        fn drop(&mut self) {
            // SAFETY: only made from a call that worked, and nothing else frees it.
            unsafe { HidD_FreePreparsedData(self.0) };
        }
    }
    let device = open_path(&path, 0)?;
    let mut who = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
    // SAFETY: an open device, and a struct of ours that says how big it is.
    if unsafe { HidD_GetAttributes(raw(&device), &raw mut who) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut notes = PHIDP_PREPARSED_DATA::default();
    // SAFETY: an open device, and a variable of ours.
    if unsafe { HidD_GetPreparsedData(raw(&device), &raw mut notes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let notes = Notes(notes);
    let mut caps = HIDP_CAPS::default();
    // SAFETY: the notes are whole and still ours, and `caps` is a struct of ours.
    if unsafe { HidP_GetCaps(notes.0, &raw mut caps) } != HIDP_STATUS_SUCCESS {
        return Err(io::Error::other("a USB device doesn't say what it is"));
    }
    let part = Part { path, input: caps.InputReportByteLength.into(), output: caps.OutputReportByteLength.into() };
    Ok((who.VendorID, who.ProductID, caps.UsagePage, part))
}

/// An open channel. Other programs can use the same device at the same time, and hear the same things.
pub struct Open {
    parts: Vec<OpenPart>,
}

struct OpenPart {
    device: OwnedHandle,
    output: usize,
    /// None when this part never says anything.
    reading: Option<Reading>,
}

impl Channel {
    pub fn open(&self) -> io::Result<Open> {
        let mut parts = Vec::new();
        for part in &self.parts {
            let device = open_path(&part.path, GENERIC_READ.0 | GENERIC_WRITE.0)?;
            // From now on Windows keeps what the device says, so no answer can come too early.
            let reading = (part.input > 0).then(|| Reading::start(&device, part.input)).transpose()?;
            parts.push(OpenPart { device, output: part.output, reading });
        }
        Ok(Open { parts })
    }
}

impl Open {
    /// `message` with the report number in front.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let part = self.parts.iter().find(|p| p.output == message.len());
        let part =
            part.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the device has no messages of that length"))?;
        let mut writing = Running::new(message.to_vec())?;
        // SAFETY: `writing` keeps the bytes and the OVERLAPPED at one address until Windows is done with them.
        let begun = unsafe { WriteFile(raw(&part.device), Some(&writing.bytes), None, Some(&raw mut *writing.state)) };
        writing.begun(&part.device, begun)?;
        // SAFETY: the event is open.
        if unsafe { WaitForMultipleObjects(&[raw(&writing.event)], false, milliseconds(TAKES_WITHIN)) } != WAIT_OBJECT_0 {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the device doesn't take the message"));
        }
        writing.finished().map(drop)
    }

    /// The next message, with its report number in front. None when there is none for this long.
    pub fn next(&mut self, within: Duration) -> io::Result<Option<Vec<u8>>> {
        let until = Instant::now() + within;
        loop {
            let events: Vec<_> = self.parts.iter().filter_map(|p| p.reading.as_ref()).map(|r| raw(&r.0.event)).collect();
            if events.is_empty() {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "the device never says anything"));
            }
            let left = until.saturating_duration_since(Instant::now());
            // SAFETY: the events are open. A device has a handful of parts, and Windows allows 64.
            let which = unsafe { WaitForMultipleObjects(&events, false, milliseconds(left)) };
            let Some(part) = self.parts.iter_mut().filter(|p| p.reading.is_some()).nth(which.0 as usize) else {
                return Ok(None);
            };
            let Some(reading) = part.reading.take() else { return Ok(None) };
            let length = reading.0.bytes.len();
            let said = reading.0.finished()?;
            part.reading = Some(Reading::start(&part.device, length)?);
            if !said.is_empty() {
                return Ok(Some(said));
            }
        }
    }
}

struct Reading(Running);

impl Reading {
    fn start(device: &OwnedHandle, length: usize) -> io::Result<Self> {
        let mut reading = Running::new(vec![0; length])?;
        // SAFETY: `reading` keeps the bytes and the OVERLAPPED at one address until Windows is done with them.
        let begun = unsafe { ReadFile(raw(device), Some(&mut reading.bytes), None, Some(&raw mut *reading.state)) };
        reading.begun(device, begun)?;
        Ok(Self(reading))
    }
}

/// One read or write that Windows is busy with. Windows has the address of `bytes` and `state`, so both are on the heap,
/// and neither goes away before Windows is done.
struct Running {
    bytes: Vec<u8>,
    state: Box<OVERLAPPED>,
    event: OwnedHandle,
    /// Our own handle for the device, so that it stays open for as long as this needs it.
    busy_with: Option<OwnedHandle>,
}

impl Running {
    fn new(bytes: Vec<u8>) -> io::Result<Self> {
        // SAFETY: no names and no pointers of ours.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.step("CreateEvent")?;
        // SAFETY: just made, and nobody else has it.
        let event = unsafe { own(event) };
        let state = Box::new(OVERLAPPED { hEvent: raw(&event), ..Default::default() });
        Ok(Self { bytes, state, event, busy_with: None })
    }

    /// Takes what the call that started it returned.
    fn begun(&mut self, device: &OwnedHandle, result: windows::core::Result<()>) -> io::Result<()> {
        match result {
            Err(error) if error.code() != ERROR_IO_PENDING.to_hresult() => Err(error.into()),
            // Also when it is done at once: the result is read in the same way then.
            _ => {
                // Without this copy, nothing could wait for the end. So that has to be done here.
                self.busy_with = Some(device.try_clone().inspect_err(|_| self.wait_for_end(device))?);
                Ok(())
            }
        }
    }

    /// The bytes that were read or written. Call it when the event says that it is done.
    fn finished(mut self) -> io::Result<Vec<u8>> {
        let Some(device) = self.busy_with.take() else { return Ok(Vec::new()) };
        let mut done = 0;
        // SAFETY: the same handle and OVERLAPPED that it was started with. It waits until Windows is done with them.
        unsafe { GetOverlappedResult(raw(&device), &raw const *self.state, &raw mut done, true) }?;
        self.bytes.truncate(done as usize);
        Ok(std::mem::take(&mut self.bytes))
    }

    fn wait_for_end(&self, device: &OwnedHandle) {
        let mut done = 0;
        // SAFETY: the same handle and OVERLAPPED that it was started with. After the second call Windows no longer
        // uses them, whether it was still busy or not.
        unsafe {
            let _ = CancelIoEx(raw(device), Some(&raw const *self.state));
            let _ = GetOverlappedResult(raw(device), &raw const *self.state, &raw mut done, true);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(device) = self.busy_with.take() {
            self.wait_for_end(&device);
        }
    }
}

fn milliseconds(time: Duration) -> u32 {
    // The largest number means "for ever".
    u32::try_from(time.as_millis()).unwrap_or(u32::MAX).min(u32::MAX - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub's machine has no mouse of ours, so this only shows that asking works and that nothing else is opened.
    #[test]
    fn the_list_can_be_read() {
        assert_eq!(channels(&[(0x046D, 0xFFFE)]).unwrap(), []);
        for path in paths().unwrap() {
            assert!(path.starts_with(r"\\?\"), "{path}");
        }
        let part = Part { path: r"\\?\hid#nothing".into(), input: 20, output: 20 };
        let gone = Channel { name: String::new(), vendor: 1, product: 1, page: MAKERS, parts: vec![part] };
        assert!(gone.open().is_err());
    }

    /// The same way of reading and writing, on a pipe instead of a mouse.
    #[test]
    fn reads_writes_and_gives_up_in_time() {
        let name = format!(r"\\.\pipe\controlspawn-hid-test-{}", std::process::id());
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let mut there = tokio::net::windows::named_pipe::ServerOptions::new().create(&name).unwrap();
            let part = Part { path: name, input: 20, output: 7 };
            let mut open =
                Channel { name: String::new(), vendor: 0, product: 0, page: MAKERS, parts: vec![part] }.open().unwrap();
            there.connect().await.unwrap();
            assert_eq!(open.next(Duration::from_millis(20)).unwrap(), None);
            assert!(open.send(&[1; 20]).is_err(), "it has no part for that length");
            open.send(&[1, 2, 3, 4, 5, 6, 7]).unwrap();
            let mut got = [0; 7];
            tokio::io::AsyncReadExt::read_exact(&mut there, &mut got).await.unwrap();
            assert_eq!(got, [1, 2, 3, 4, 5, 6, 7]);
            tokio::io::AsyncWriteExt::write_all(&mut there, &[9; 20]).await.unwrap();
            assert_eq!(open.next(Duration::from_secs(5)).unwrap(), Some(vec![9; 20]));
            // Ends while a read is still running.
            drop(open);
        });
    }
}
