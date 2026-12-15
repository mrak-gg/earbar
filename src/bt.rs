//! Raw Bluetooth sockets: libc has no Bluetooth address types and std can't open them.

use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::size_of_val;
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::Duration;

const L2CAP: i32 = 0;
const RFCOMM: i32 = 3;

/// Nothing's protocol service, aeac4a03-dff5-498f-843a-34487cf133eb.
const SERVICE: u128 = 0xaeac4a03_dff5_498f_843a_34487cf133eb;
/// Google Fast Pair's message stream, which names the model and colour.
const FAST_PAIR: u128 = 0xdf21fe2c_2515_4fdb_8886_f12c4d67927c;
pub const SERVICE_UUID: &str = "aeac4a03-dff5-498f-843a-34487cf133eb";

#[repr(C)]
struct AddrL2 {
    family: u16,
    psm: u16,
    addr: [u8; 6],
    cid: u16,
    addr_type: u8,
}

#[repr(C)]
struct AddrRc {
    family: u16,
    addr: [u8; 6],
    channel: u8,
}

/// "AA:BB:.." to the kernel's byte order, which is reversed.
fn address(mac: &str) -> io::Result<[u8; 6]> {
    let bytes: Option<Vec<u8>> = mac.split(':').rev().map(|h| u8::from_str_radix(h, 16).ok()).collect();
    bytes
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad Bluetooth address"))
}

fn set_timeout(s: &File, opt: i32, t: Duration) -> io::Result<()> {
    let tv = libc::timeval { tv_sec: t.as_secs() as _, tv_usec: 0 };
    let r = unsafe {
        libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, opt, (&raw const tv).cast(), size_of_val(&tv) as u32)
    };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// `addr` must be the sockaddr struct that belongs to `proto`.
fn connect<A>(kind: i32, proto: i32, addr: &A, timeout: Duration) -> io::Result<File> {
    let fd = unsafe { libc::socket(libc::AF_BLUETOOTH, kind | libc::SOCK_CLOEXEC, proto) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let s = unsafe { File::from_raw_fd(fd) };
    set_timeout(&s, libc::SO_SNDTIMEO, timeout)?; // covers connect() too
    set_timeout(&s, libc::SO_RCVTIMEO, timeout)?;
    let r = unsafe { libc::connect(fd, std::ptr::from_ref(addr).cast(), size_of_val(addr) as u32) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(s) }
}

/// Ask the buds over SDP which RFCOMM channel a service is on.
fn find_channel(mac: &str, service: u128) -> io::Result<Option<u8>> {
    let addr = AddrL2 {
        family: libc::AF_BLUETOOTH as u16,
        psm: 1u16.to_le(),
        addr: address(mac)?,
        cid: 0,
        addr_type: 0,
    };
    let mut s = connect(libc::SOCK_SEQPACKET, L2CAP, &addr, Duration::from_secs(4))?;
    let mut params = vec![0x35, 0x11, 0x1c];
    params.extend(service.to_be_bytes());
    params.extend([0xff, 0xff, 0x35, 0x05, 0x0a, 0, 0, 0xff, 0xff, 0]);
    let mut req = vec![6, 0, 1, 0, params.len() as u8];
    req.extend(params);
    s.write_all(&req)?;
    let mut buf = [0; 4096];
    let n = s.read(&mut buf)?;
    Ok(channel_in(&buf[..n]))
}

/// In the reply, the channel follows the RFCOMM protocol id.
fn channel_in(reply: &[u8]) -> Option<u8> {
    reply.windows(5).find(|w| w[..4] == [0x19, 0x00, 0x03, 0x08]).map(|w| w[4])
}

/// Open the protocol channel. Reads time out after `idle`.
pub fn open(mac: &str, idle: Duration) -> io::Result<File> {
    let channel = find_channel(mac, SERVICE).ok().flatten().unwrap_or(15); // where Ear (2) has it
    open_channel(mac, channel, idle)
}

/// The Fast Pair model id, which the buds send as soon as the stream is open.
pub fn fast_pair_id(mac: &str) -> Option<u32> {
    let channel = find_channel(mac, FAST_PAIR).ok()??;
    let mut s = open_channel(mac, channel, Duration::from_secs(5)).ok()?;
    let mut buf = Vec::new();
    let mut chunk = [0; 256];
    while buf.len() < 4096 {
        let n = s.read(&mut chunk).ok().filter(|n| *n > 0)?;
        buf.extend(&chunk[..n]);
        if let Some(id) = model_id_in(&buf) {
            return Some(id);
        }
    }
    None
}

/// Messages are `group, code, length u16 (big-endian), data`. Group 3 code 1 is the model id.
fn model_id_in(mut msgs: &[u8]) -> Option<u32> {
    while let [group, code, hi, lo, rest @ ..] = msgs {
        let (data, next) = rest.split_at_checked(u16::from_be_bytes([*hi, *lo]) as usize)?;
        if let (3, 1, [a, b, c]) = (group, code, data) {
            return Some(u32::from_be_bytes([0, *a, *b, *c]));
        }
        msgs = next;
    }
    None
}

fn open_channel(mac: &str, channel: u8, idle: Duration) -> io::Result<File> {
    let addr = AddrRc { family: libc::AF_BLUETOOTH as u16, addr: address(mac)?, channel };
    let s = connect(libc::SOCK_STREAM, RFCOMM, &addr, Duration::from_secs(6))?;
    set_timeout(&s, libc::SO_RCVTIMEO, idle)?;
    Ok(s)
}

/// Wakes up a thread blocked in read().
pub fn shutdown(s: &File) {
    unsafe { libc::shutdown(s.as_raw_fd(), libc::SHUT_RDWR) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_layouts_match_the_kernel() {
        assert_eq!(address("01:02:03:0A:0B:0C").unwrap(), [0x0C, 0x0B, 0x0A, 3, 2, 1]);
        assert!(address("01:02").is_err());
        assert!(address("nope").is_err());
        assert_eq!(size_of::<AddrRc>(), 10);
        assert_eq!(size_of::<AddrL2>(), 14);
    }

    #[test]
    fn model_id_is_found_among_other_messages() {
        let stream = [3, 2, 0, 1, 9, 3, 1, 0, 3, 0xDE, 0xE8, 0xC0, 3, 3, 0, 0];
        assert_eq!(model_id_in(&stream), Some(0xDEE8C0));
        assert_eq!(crate::models::picture_set(0xDEE8C0), Some("b155_black"));
        assert_eq!(model_id_in(&stream[..10]), None);
        assert_eq!(model_id_in(&[3, 1, 0xFF, 0xFF, 1]), None);
    }

    #[test]
    fn channel_is_read_from_an_sdp_reply() {
        assert_eq!(channel_in(&[0x35, 5, 0x19, 0, 3, 8, 16, 9]), Some(16));
        assert_eq!(channel_in(&[0x19, 0, 3, 8]), None);
    }
}
