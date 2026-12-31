//! What only Windows can tell about the internet: how long an echo takes, and whether the connection is metered. Both
//! block, so they are for a thread that nobody waits for.

use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::{ICMP_ECHO_REPLY, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho};
use windows::Win32::Networking::NetworkListManager::{INetworkCostManager, NetworkListManager};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};

/// The same every time, so it says nothing about the PC or the user.
const ECHO: &[u8; 32] = b"abcdefghijklmnopqrstuvwabcdefghi";
/// Windows' flags for a connection that costs by the byte, or is about to.
const FIXED: u32 = 0x2;
const VARIABLE: u32 = 0x4;
const OVER_LIMIT: u32 = 0x1_0000;
const ROAMING: u32 = 0x4_0000;
const NEAR_LIMIT: u32 = 0x8_0000;

struct Echoes(HANDLE);

impl Drop for Echoes {
    fn drop(&mut self) {
        // SAFETY: the handle came from IcmpCreateFile and is closed only here.
        let _ = unsafe { IcmpCloseHandle(self.0) };
    }
}

/// One echo to `to`, without admin rights. The round trip in whole milliseconds, or None when no good answer came from
/// that address in time, whatever the reason.
pub fn ping(to: Ipv4Addr, timeout: Duration) -> Option<Duration> {
    // SAFETY: it takes nothing and gives a handle of our own.
    let echoes = Echoes(unsafe { IcmpCreateFile() }.ok()?);
    let address = u32::from_ne_bytes(to.octets());
    let within = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX).max(1);
    // Room for the reply, the echo and what Windows adds. Of u64, for the alignment the reply needs.
    let mut room = [0_u64; 32];
    let size = u32::try_from(size_of_val(&room)).ok()?;
    let length = u16::try_from(ECHO.len()).ok()?;
    // SAFETY: the echo is `length` bytes long and only read. Windows writes at most `size` bytes into `room`, which is
    // that large, and returns before we look at it.
    let replies =
        unsafe { IcmpSendEcho(echoes.0, address, ECHO.as_ptr().cast(), length, None, room.as_mut_ptr().cast(), size, within) };
    if replies == 0 {
        return None;
    }
    // SAFETY: Windows wrote at least one reply at the start of `room`, which is aligned for it.
    let reply = unsafe { room.as_ptr().cast::<ICMP_ECHO_REPLY>().read() };
    // 0 is success.
    (reply.Status == 0 && reply.Address == address).then(|| Duration::from_millis(reply.RoundTripTime.into()))
}

/// COM for this thread, for as long as it lives.
struct Com(bool);

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: once for the successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Whether Windows says that the connection to the internet costs by the byte, or is near or over a limit.
pub fn metered() -> io::Result<bool> {
    // SAFETY: no reserved pointer. A thread that already has another kind of COM keeps it, and then we don't end it.
    let com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    let cost = cost();
    drop(com);
    let cost = cost.map_err(io::Error::other)?;
    Ok(cost & (FIXED | VARIABLE | OVER_LIMIT | ROAMING | NEAR_LIMIT) != 0)
}

/// Everything of COM is gone again when this returns.
fn cost() -> windows::core::Result<u32> {
    // SAFETY: the class and the interface are Windows' own pair, and nothing is aggregated.
    let manager: INetworkCostManager = unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }?;
    let mut cost = 0;
    // SAFETY: Windows writes one number to a variable of ours. Without an address it is about the connection in use.
    unsafe { manager.GetCost(&raw mut cost, std::ptr::null()) }?;
    Ok(cost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_answers_itself() {
        let time = ping(Ipv4Addr::LOCALHOST, Duration::from_secs(30)).unwrap();
        assert!(time < Duration::from_secs(30));
    }
}
