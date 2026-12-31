//! Who listens on this PC, and who is at the other end of a connection, from Windows' own table of them.

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
};

/// Windows' numbers for the two kinds of address, and for two states of a connection.
const IPV4: u32 = 2;
const IPV6: u32 = 23;
const LISTENS: u32 = 2;
const TIME_WAIT: u32 = 11;

#[derive(Debug, Clone, Copy)]
struct Row {
    state: u32,
    local: SocketAddr,
    remote: SocketAddr,
    process: u32,
}

/// The processes that listen where a connection to 127.0.0.1 at this port could end up. More than one can: on that
/// address, on 0.0.0.0, or on an IPv6 socket that takes IPv4 too.
pub fn listeners(port: u16) -> io::Result<BTreeSet<u32>> {
    Ok(listening(&rows()?, port))
}

/// Who has the far end of our connection from 127.0.0.1 at `ours` to 127.0.0.1 at `port`.
pub fn other_end(port: u16, ours: u16) -> io::Result<Option<u32>> {
    Ok(far_end(&rows()?, port, ours))
}

fn listening(rows: &[Row], port: u16) -> BTreeSet<u32> {
    // The table doesn't say whether an IPv6 socket takes IPv4 as well, so `::` counts.
    let reached = |ip: IpAddr| ip.is_unspecified() || ip.to_canonical() == IpAddr::V4(Ipv4Addr::LOCALHOST);
    let fits = |row: &&Row| row.state == LISTENS && row.local.port() == port && reached(row.local.ip());
    rows.iter().filter(fits).map(|row| row.process).collect()
}

fn far_end(rows: &[Row], port: u16, ours: u16) -> Option<u32> {
    let is = |at: SocketAddr, port: u16| at.port() == port && at.ip().to_canonical() == IpAddr::V4(Ipv4Addr::LOCALHOST);
    let fits = |row: &&Row| !matches!(row.state, LISTENS | TIME_WAIT) && is(row.local, port) && is(row.remote, ours);
    rows.iter().find(fits).map(|row| row.process)
}

/// Both tables: IPv4 and IPv6.
fn rows() -> io::Result<Vec<Row>> {
    let port = |word: u32| {
        let [high, low, ..] = word.to_ne_bytes();
        u16::from_be_bytes([high, low])
    };
    let v4 = |word: u32| IpAddr::V4(Ipv4Addr::from(word.to_ne_bytes()));
    let v6 = |words: &[u32]| {
        let mut bytes = [0; 16];
        bytes.iter_mut().zip(words.iter().flat_map(|word| word.to_ne_bytes())).for_each(|(to, from)| *to = from);
        IpAddr::V6(Ipv6Addr::from(bytes))
    };
    let mut rows = Vec::new();
    // State, address, port, address, port, process.
    each(&table(IPV4)?, size_of::<MIB_TCPROW_OWNER_PID>(), |row| {
        let (local, remote) = (SocketAddr::new(v4(row[1]), port(row[2])), SocketAddr::new(v4(row[3]), port(row[4])));
        rows.push(Row { state: row[0], local, remote, process: row[5] });
    });
    // Address in four, scope, port, the same again, state, process.
    each(&table(IPV6)?, size_of::<MIB_TCP6ROW_OWNER_PID>(), |row| {
        let local = SocketAddr::new(v6(&row[0..4]), port(row[5]));
        let remote = SocketAddr::new(v6(&row[6..10]), port(row[11]));
        rows.push(Row { state: row[12], local, remote, process: row[13] });
    });
    Ok(rows)
}

/// The table is a count and then the rows, all made of 32-bit numbers.
fn each(words: &[u32], row_bytes: usize, row: impl FnMut(&[u32])) {
    let Some((&count, rest)) = words.split_first() else { return };
    rest.chunks_exact(row_bytes / size_of::<u32>()).take(count as usize).for_each(row);
}

fn table(family: u32) -> io::Result<Vec<u32>> {
    let mut words: Vec<u32> = Vec::new();
    // It can grow between asking how big it is and reading it.
    for _ in 0..10 {
        let mut size = u32::try_from(size_of_val(words.as_slice())).map_err(io::Error::other)?;
        let room = (!words.is_empty()).then(|| words.as_mut_ptr().cast());
        // SAFETY: `size` is what `words` has room for, or there is no room and it is 0. Windows writes no more than that,
        // and the new size to a variable of ours. The numbers of a row need the alignment of u32, which `words` has.
        let got = unsafe { GetExtendedTcpTable(room, &raw mut size, false, family, TCP_TABLE_OWNER_PID_ALL, 0) };
        if got == NO_ERROR.0 {
            return Ok(words);
        }
        if got != ERROR_INSUFFICIENT_BUFFER.0 {
            return Err(io::Error::from_raw_os_error(got.cast_signed()));
        }
        words = vec![0; (size as usize).div_ceil(size_of::<u32>())];
    }
    Err(io::Error::other("the table of connections keeps growing"))
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use super::*;

    #[test]
    fn everyone_who_could_get_the_connection_counts() {
        let row = |state, local: &str, remote: &str, process| Row {
            state,
            local: local.parse().unwrap(),
            remote: remote.parse().unwrap(),
            process,
        };
        let none = "0.0.0.0:0";
        let rows = [
            row(LISTENS, "127.0.0.1:7000", none, 1),
            row(LISTENS, "0.0.0.0:7000", none, 2),
            row(LISTENS, "[::]:7000", "[::]:0", 3),
            row(LISTENS, "[::ffff:127.0.0.1]:7000", "[::]:0", 4),
            row(LISTENS, "[::1]:7000", "[::]:0", 5),
            row(LISTENS, "192.0.2.1:7000", none, 6),
            row(LISTENS, "127.0.0.1:7001", none, 7),
            // Ours, seen from our end, then from theirs, and an old one.
            row(5, "127.0.0.1:50000", "127.0.0.1:7000", 8),
            row(TIME_WAIT, "127.0.0.1:7000", "127.0.0.1:50000", 0),
            row(5, "[::ffff:127.0.0.1]:7000", "[::ffff:127.0.0.1]:50000", 9),
        ];
        assert_eq!(listening(&rows, 7000), [1, 2, 3, 4].into());
        assert_eq!(far_end(&rows, 7000, 50000), Some(9));
        assert_eq!(far_end(&rows, 7000, 50001), None);
    }

    /// The real table, with this test on both ends.
    #[test]
    fn finds_this_test() {
        let me = std::process::id();
        for address in ["127.0.0.1:0", "0.0.0.0:0"] {
            let listener = TcpListener::bind(address).unwrap();
            let port = listener.local_addr().unwrap().port();
            assert_eq!(listeners(port).unwrap(), [me].into(), "{address}");
            let ours = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            assert_eq!(other_end(port, ours.local_addr().unwrap().port()).unwrap(), Some(me), "{address}");
        }
        let listener = TcpListener::bind("[::]:0").unwrap();
        assert_eq!(listeners(listener.local_addr().unwrap().port()).unwrap(), [me].into());
    }
}
