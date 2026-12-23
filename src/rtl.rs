//! A client of `rtl_tcp` (rtl-sdr): its 12-byte greeting (`RTL0`, the tuner, the number of
//! gains), commands of five bytes (one of command, a big-endian `u32`), then unsigned 8-bit
//! I/Q. The server takes one client at a time and has no authentication: it is reached only
//! over the local network, and a network policy lets only this service to it.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const SET_FREQUENCY: u8 = 0x01;
const SET_SAMPLE_RATE: u8 = 0x02;
const SET_GAIN_MODE: u8 = 0x03;
const SET_GAIN: u8 = 0x04;
const SET_FREQ_CORRECTION: u8 = 0x05;
const SET_AGC_MODE: u8 = 0x08;

/// The tuner's gain: the tuner's own control, or a fixed gain in tenths of a dB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gain {
    Auto,
    Tenths(u32),
}

impl std::str::FromStr for Gain {
    type Err = String;

    /// `auto` or dB (`29.7`).
    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("auto") {
            return Ok(Gain::Auto);
        }
        match s.replace(',', ".").parse::<f64>() {
            Ok(db) if (0.0..=60.0).contains(&db) => Ok(Gain::Tenths((db * 10.0).round() as u32)),
            _ => Err(format!("усиление {s:?}: auto или дБ от 0 до 60")),
        }
    }
}

impl std::fmt::Display for Gain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Gain::Auto => f.write_str("авто"),
            Gain::Tenths(t) => write!(f, "{}.{} дБ", t / 10, t % 10),
        }
    }
}

/// What the server said about its dongle.
#[derive(Clone, Copy, Debug)]
pub struct Dongle {
    pub tuner: u32,
    pub gains: u32,
}

impl Dongle {
    pub fn tuner_name(&self) -> &'static str {
        match self.tuner {
            1 => "E4000",
            2 => "FC0012",
            3 => "FC0013",
            4 => "FC2580",
            5 => "R820T",
            6 => "R828D",
            _ => "неизвестный",
        }
    }
}

pub struct Rtl {
    stream: TcpStream,
}

impl Rtl {
    /// Connects (each address of `addr` in turn) and reads the greeting; reads and writes
    /// time out after `timeout`.
    pub fn connect(addr: &str, timeout: Duration) -> io::Result<(Rtl, Dongle)> {
        let mut last = io::Error::new(io::ErrorKind::NotFound, "адрес не найден");
        for a in addr.to_socket_addrs()? {
            match TcpStream::connect_timeout(&a, timeout) {
                Ok(stream) => {
                    stream.set_read_timeout(Some(timeout))?;
                    stream.set_write_timeout(Some(timeout))?;
                    stream.set_nodelay(true)?;
                    let mut rtl = Rtl { stream };
                    let mut head = [0u8; 12];
                    rtl.stream.read_exact(&mut head)?;
                    if &head[..4] != b"RTL0" {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "это не rtl_tcp (нет RTL0 в приветствии)",
                        ));
                    }
                    let word = |i: usize| {
                        u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]])
                    };
                    return Ok((
                        rtl,
                        Dongle {
                            tuner: word(4),
                            gains: word(8),
                        },
                    ));
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn command(&mut self, cmd: u8, value: u32) -> io::Result<()> {
        let mut b = [0u8; 5];
        b[0] = cmd;
        b[1..].copy_from_slice(&value.to_be_bytes());
        self.stream.write_all(&b)
    }

    /// Sample rate, frequency, gain and the crystal's correction (ppm).
    pub fn tune(&mut self, rate: u32, hz: u32, gain: Gain, ppm: i32) -> io::Result<()> {
        self.command(SET_SAMPLE_RATE, rate)?;
        self.command(SET_FREQ_CORRECTION, ppm as u32)?;
        self.command(SET_AGC_MODE, 0)?;
        match gain {
            Gain::Auto => self.command(SET_GAIN_MODE, 0)?,
            Gain::Tenths(g) => {
                self.command(SET_GAIN_MODE, 1)?;
                self.command(SET_GAIN, g)?;
            }
        }
        self.command(SET_FREQUENCY, hz)
    }

    /// I/Q bytes as they come (any number; a closed connection is an error, a read a
    /// signal interrupted is read again).
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.stream.read(buf) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "rtl_tcp закрыл соединение",
                    ));
                }
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn gains() {
        assert_eq!("29.7".parse(), Ok(Gain::Tenths(297)));
        assert_eq!("32,8".parse(), Ok(Gain::Tenths(328)));
        assert_eq!("AUTO".parse(), Ok(Gain::Auto));
        assert!("-1".parse::<Gain>().is_err() && "loud".parse::<Gain>().is_err());
        assert_eq!(
            (Gain::Tenths(297).to_string(), Gain::Auto.to_string()),
            ("29.7 дБ".into(), "авто".into())
        );
    }

    /// A stand-in server: the greeting, the commands as sent, then I/Q.
    #[test]
    fn greets_tunes_and_reads() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            s.write_all(b"RTL0\0\0\0\x06\0\0\0\x1d").unwrap();
            let mut cmds = [0u8; 30];
            s.read_exact(&mut cmds).unwrap();
            s.write_all(&[1, 2, 3]).unwrap();
            cmds
        });
        let (mut rtl, d) = Rtl::connect(&addr, Duration::from_secs(5)).unwrap();
        assert_eq!((d.tuner_name(), d.gains), ("R828D", 29));
        rtl.tune(2_048_000, 222_064_000, Gain::Tenths(297), -2)
            .unwrap();
        let mut b = [0u8; 8];
        let mut got = Vec::new();
        while got.len() < 3 {
            let n = rtl.read(&mut b).unwrap();
            got.extend_from_slice(&b[..n]);
        }
        assert_eq!(got, [1, 2, 3]);
        let cmds = server.join().unwrap();
        let sent: Vec<(u8, u32)> = cmds
            .chunks(5)
            .map(|c| (c[0], u32::from_be_bytes([c[1], c[2], c[3], c[4]])))
            .collect();
        assert_eq!(
            sent,
            [
                (SET_SAMPLE_RATE, 2_048_000),
                (SET_FREQ_CORRECTION, -2i32 as u32),
                (SET_AGC_MODE, 0),
                (SET_GAIN_MODE, 1),
                (SET_GAIN, 297),
                (SET_FREQUENCY, 222_064_000),
            ]
        );
        assert!(rtl.read(&mut b).is_err());
    }

    #[test]
    fn not_rtl_tcp() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.write_all(b"HTTP/1.1 400");
        });
        assert!(Rtl::connect(&addr, Duration::from_secs(5)).is_err());
    }
}
