//! Nothing's RFCOMM protocol. Frames, little-endian:
//! 0x55 | control u16 | command u16 | length u16 | op | payload | crc16 (if control bit 5)
//! Reference: ear (web), https://github.com/radiance-project/ear-web

use serde::{Deserialize, Serialize};

pub const GET_BATTERY: u16 = 0xC007;
pub const GET_STATUS: u16 = 0xC00A;
pub const GET_NOISE: u16 = 0xC01E;
pub const GET_FIRMWARE: u16 = 0xC042;
pub const SET_NOISE: u16 = 0xF00F;
pub const PUSH_BATTERY: u16 = 0xE001;
pub const PUSH_STATUS: u16 = 0xE002;
pub const PUSH_NOISE: u16 = 0xE003;

const MAX_PAYLOAD: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Noise {
    High,
    Mid,
    Low,
    Adaptive,
    Off,
    Transparency,
}

impl Noise {
    pub const ALL: [Noise; 6] =
        [Noise::High, Noise::Mid, Noise::Low, Noise::Adaptive, Noise::Off, Noise::Transparency];

    pub fn code(self) -> u8 {
        match self {
            Noise::High => 1,
            Noise::Mid => 2,
            Noise::Low => 3,
            Noise::Adaptive => 4,
            Noise::Off => 5,
            Noise::Transparency => 7,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Noise::High => "high",
            Noise::Mid => "mid",
            Noise::Low => "low",
            Noise::Adaptive => "adaptive",
            Noise::Off => "off",
            Noise::Transparency => "transparency",
        }
    }

    /// Is this one of the noise cancelling strengths?
    pub fn cancels(self) -> bool {
        !matches!(self, Noise::Off | Noise::Transparency)
    }
}

/// Noise modes a model has, by Bluetooth name. The masks are `ancLevel` from ear (web)'s
/// config: 0x10 transparency, 0x04 high + low, 0x02 mid, 0x08 adaptive.
pub fn noise_modes(name: &str) -> Vec<Noise> {
    let n = name.trim().to_lowercase();
    let has = |s: &str| n.contains(s);
    let mask = if has("stick") || has("open") || has("clip") {
        return Vec::new();
    } else if has("ear (1)") {
        0x35
    } else if has("buds 2a") || n.ends_with("buds") {
        0x31
    } else if has("buds pro") && !has("buds pro 2") {
        0x37
    } else {
        0x3F // most models, and any we don't know yet
    };
    Noise::ALL
        .into_iter()
        .filter(|m| match m {
            Noise::High | Noise::Off => true,
            Noise::Low => mask & 0x04 != 0,
            Noise::Mid => mask & 0x02 != 0,
            Noise::Adaptive => mask & 0x08 != 0,
            Noise::Transparency => mask & 0x10 != 0,
        })
        .collect()
}

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0xFFFF, |crc, &b| {
        (0..8).fold(crc ^ b as u16, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 })
    })
}

pub fn packet(cmd: u16, payload: &[u8]) -> Vec<u8> {
    let mut p = vec![0x55, 0x60, 0x01];
    p.extend(cmd.to_le_bytes());
    p.extend((payload.len() as u16).to_le_bytes());
    p.push(1);
    p.extend(payload);
    p.extend(crc16(&p).to_le_bytes());
    p
}

/// Take every complete frame out of `buf`, leaving an unfinished one for the next read.
/// Bit 15 is set on the returned commands, so a reply (0x4007) equals its request (0xC007).
pub fn frames(buf: &mut Vec<u8>) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < buf.len() {
        let b = &buf[at..];
        if b[0] != 0x55 {
            at += 1;
            continue;
        }
        if b.len() < 8 {
            break;
        }
        let end = 8 + u16::from_le_bytes([b[5], b[6]]) as usize;
        if end > 8 + MAX_PAYLOAD {
            at += 1;
            continue;
        }
        let crc = b[1] & 0x20 != 0;
        let total = if crc { end + 2 } else { end };
        if b.len() < total {
            break;
        }
        if crc {
            let want = u16::from_le_bytes([b[end], b[end + 1]]);
            // CMF Buds Pro 2 can checksum the payload alone
            if want != crc16(&b[..end]) && want != crc16(&b[8..end]) {
                at += 1;
                continue;
            }
        }
        out.push((u16::from_le_bytes([b[3], b[4]]) | 0x8000, b[8..end].to_vec()));
        at += total;
    }
    buf.drain(..at);
    out
}

/// `[count, (id, value)*]`, used by the battery and status messages.
pub fn pairs(payload: &[u8]) -> impl Iterator<Item = (u8, u8)> {
    let count = payload.first().copied().unwrap_or(0) as usize;
    payload.get(1..).unwrap_or_default().chunks_exact(2).take(count).map(|p| (p[0], p[1]))
}

/// `[(type, value, _)*]`: type 1 is the mode. Type 2 only repeats the strength.
pub fn parse_noise(payload: &[u8]) -> Option<Noise> {
    let mode = payload.chunks(3).find(|e| e.len() >= 2 && e[0] == 1)?[1];
    match mode {
        0 => Some(Noise::Off),
        0xFE => Some(Noise::Transparency),
        c => Noise::ALL.into_iter().find(|m| m.code() == c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(control: u8, cmd: u16, payload: &[u8]) -> Vec<u8> {
        let mut p = packet(cmd, payload);
        p[1] = control;
        p.truncate(p.len() - 2);
        if control & 0x20 != 0 {
            p.extend(crc16(&p).to_le_bytes());
        }
        p
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc16(b"123456789"), 0x4B37); // CRC-16/MODBUS
    }

    #[test]
    fn frames_survive_splits_joins_and_noise() {
        let a = reply(0x60, 0x4007, &[1, 2, 80]);
        let b = reply(0x40, 0x4042, b"1.0.1"); // no crc
        let stream = [&[0u8, 9][..], &a, &b].concat();
        for cut in 0..stream.len() {
            let mut buf = stream[..cut].to_vec();
            let mut got = frames(&mut buf);
            buf.extend(&stream[cut..]);
            got.extend(frames(&mut buf));
            assert_eq!(got, [(GET_BATTERY, vec![1, 2, 80]), (GET_FIRMWARE, b"1.0.1".to_vec())]);
            assert!(buf.is_empty());
        }
    }

    #[test]
    fn bad_frames_are_skipped() {
        let mut bad = reply(0x60, 0x4007, &[1, 2, 80]);
        bad[9] ^= 0xFF;
        let huge = [0x55, 0x60, 1, 7, 0x40, 0xFF, 0xFF, 1];
        let mut buf = [&bad[..], &huge, &reply(0x60, 0x401E, &[1, 5, 0])].concat();
        assert_eq!(frames(&mut buf), [(GET_NOISE, vec![1, 5, 0])]);
    }

    #[test]
    fn payload_only_crc_is_accepted() {
        let mut p = reply(0x60, 0x4007, &[1, 2, 80]);
        let n = p.len() - 2;
        p.truncate(n);
        p.extend(crc16(&[1, 2, 80]).to_le_bytes());
        assert_eq!(frames(&mut p).len(), 1);
    }

    #[test]
    fn pairs_stop_at_count_and_at_the_end() {
        assert_eq!(pairs(&[1, 2, 80, 3, 70]).collect::<Vec<_>>(), [(2, 80)]);
        assert_eq!(pairs(&[9, 2, 80, 3]).collect::<Vec<_>>(), [(2, 80)]);
        assert_eq!(pairs(&[]).count(), 0);
    }

    #[test]
    fn noise_payloads() {
        assert_eq!(parse_noise(&[1, 4, 0]), Some(Noise::Adaptive));
        assert_eq!(parse_noise(&[2, 3, 0, 1, 7, 0]), Some(Noise::Transparency));
        assert_eq!(parse_noise(&[1, 0xFE, 0]), Some(Noise::Transparency));
        assert_eq!(parse_noise(&[1, 0, 0]), Some(Noise::Off));
        assert_eq!(parse_noise(&[2, 3, 0]), None);
        assert_eq!(parse_noise(&[1]), None);
    }

    #[test]
    fn modes_of_every_model() {
        use Noise::*;
        let full = Noise::ALL.to_vec();
        for (name, want) in [
            ("Nothing ear (1)", vec![High, Low, Off, Transparency]),
            ("Ear (Stick)", vec![]),
            ("Nothing Ear (open)", vec![]),
            ("CMF Clip Pro", vec![]),
            ("CMF Buds", vec![High, Off, Transparency]),
            ("CMF Buds 2a", vec![High, Off, Transparency]),
            ("CMF Buds Pro", vec![High, Mid, Low, Off, Transparency]),
            ("Buds Pro", vec![High, Mid, Low, Off, Transparency]),
            ("Ear (2)", full.clone()),
            ("Nothing Ear", full.clone()),
            ("Nothing Ear (a)", full.clone()),
            ("Nothing Ear (3)", full.clone()),
            ("Nothing Ear (3a)", full.clone()),
            ("CMF Buds 2", full.clone()),
            ("CMF Buds 2 Plus", full.clone()),
            ("CMF Buds Pro 2", full.clone()),
            ("Neckband Pro", full.clone()),
            ("CMF Headphone Pro", full.clone()),
            ("Nothing Headphone (1)", full.clone()),
            ("Nothing Headphone (1) Pro", full.clone()),
            ("Nothing Headphone (a)", full.clone()),
        ] {
            assert_eq!(noise_modes(name), want, "{name}");
        }
    }
}
