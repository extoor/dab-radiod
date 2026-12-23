//! DAB+ audio superframes (ETSI TS 102 563): five logical frames, found by the header's
//! fire code, Reed–Solomon corrected, cut into AAC access units (each checked by its CRC).

use crate::rs::Rs;
use crate::tables;
use std::collections::VecDeque;

/// The audio's parameters from the superframe header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    /// Output rate 48 kHz (true) or 32 kHz.
    pub dac_48k: bool,
    /// HE-AAC: SBR, and parametric stereo.
    pub sbr: bool,
    pub ps: bool,
    /// Stereo core (false: mono, or PS).
    pub stereo: bool,
}

impl Format {
    /// The output sample rate.
    pub fn rate(&self) -> u32 {
        if self.dac_48k { 48_000 } else { 32_000 }
    }

    /// The AAC core's rate (half the output's with SBR).
    pub fn core_rate(&self) -> u32 {
        if self.sbr {
            self.rate() / 2
        } else {
            self.rate()
        }
    }

    /// Access units per superframe (120 ms; each 960 samples of the core).
    pub fn units(&self) -> usize {
        match (self.dac_48k, self.sbr) {
            (false, true) => 2,
            (true, true) => 3,
            (false, false) => 4,
            (true, false) => 6,
        }
    }
}

/// What came out of one superframe.
pub struct Superframe {
    pub format: Format,
    /// The access units whose CRC holds (in order); a bad one is left out.
    pub units: Vec<Vec<u8>>,
    pub bad_units: usize,
    /// Bytes Reed–Solomon corrected, and codewords it could not.
    pub corrected: usize,
    pub uncorrectable: usize,
}

pub struct Assembler {
    rs: Rs,
    frames: VecDeque<Vec<u8>>,
    /// Statistics: superframes found, frames dropped while looking for the start.
    pub superframes: u64,
    pub skipped: u64,
}

impl Default for Assembler {
    fn default() -> Self {
        Assembler::new()
    }
}

/// The fire code of the header's first 11 bytes: G(x) = (x^11 + 1)(x^5 + x^3 + x^2 + x + 1).
fn fire_ok(b: &[u8]) -> bool {
    let mut crc = 0u16;
    for &byte in &b[2..11] {
        for i in (0..8).rev() {
            let bit = (byte >> i) & 1;
            let top = (crc >> 15) as u8 & 1;
            crc <<= 1;
            if top ^ bit != 0 {
                crc ^= 0x782f;
            }
        }
    }
    crc == u16::from_be_bytes([b[0], b[1]])
}

impl Assembler {
    pub fn new() -> Assembler {
        Assembler {
            rs: Rs::new(),
            frames: VecDeque::with_capacity(5),
            superframes: 0,
            skipped: 0,
        }
    }

    /// Takes one logical frame; returns a superframe when this frame completes one.
    pub fn frame(&mut self, frame: Vec<u8>) -> Option<Superframe> {
        self.frames.push_back(frame);
        if self.frames.len() < 5 {
            return None;
        }
        let len = self.frames[0].len();
        if !len.is_multiple_of(24) || self.frames.iter().any(|f| f.len() != len) {
            self.frames.clear();
            return None;
        }
        // the fire code before Reed–Solomon (it may be the one thing wrong; then RS first)
        let mut sf: Vec<u8> = self.frames.iter().flatten().copied().collect();
        let s = sf.len() / 120;
        let mut corrected = 0;
        let mut uncorrectable = 0;
        let mut found = fire_ok(&sf);
        if !found {
            let mut copy = sf.clone();
            let (c, u) = self.correct(&mut copy, s);
            if fire_ok(&copy) {
                found = true;
                sf = copy;
                corrected = c;
                uncorrectable = u;
            }
        } else {
            let (c, u) = self.correct(&mut sf, s);
            corrected = c;
            uncorrectable = u;
        }
        if !found {
            self.frames.pop_front();
            self.skipped += 1;
            return None;
        }
        self.frames.clear();
        self.superframes += 1;
        Some(self.units(&sf[..110 * s], corrected, uncorrectable))
    }

    /// Reed–Solomon over the s interleaved codewords (byte j + s·k is byte k of word j).
    fn correct(&self, sf: &mut [u8], s: usize) -> (usize, usize) {
        let mut word = [0u8; 120];
        let (mut fixed, mut failed) = (0, 0);
        for j in 0..s {
            for (k, w) in word.iter_mut().enumerate() {
                *w = sf[j + s * k];
            }
            match self.rs.correct(&mut word) {
                Some(n) => {
                    fixed += n;
                    for (k, w) in word.iter().enumerate() {
                        sf[j + s * k] = *w;
                    }
                }
                None => failed += 1,
            }
        }
        (fixed, failed)
    }

    fn units(&self, data: &[u8], corrected: usize, uncorrectable: usize) -> Superframe {
        let h = data[2];
        let format = Format {
            dac_48k: h & 0x40 != 0,
            sbr: h & 0x20 != 0,
            stereo: h & 0x10 != 0,
            ps: h & 0x08 != 0,
        };
        let count = format.units();
        let mut starts = Vec::with_capacity(count + 1);
        starts.push(match count {
            2 => 5,
            3 => 6,
            4 => 8,
            _ => 11,
        });
        // the other starts: 12 bits each from byte 3
        for i in 0..count - 1 {
            let bit = 24 + 12 * i;
            let (byte, shift) = (bit / 8, bit % 8);
            let v = ((data[byte] as u16) << 8 | data[byte + 1] as u16) >> (4 - shift);
            starts.push((v & 0xfff) as usize);
        }
        starts.push(data.len());
        let mut units = Vec::with_capacity(count);
        let mut bad = 0;
        for w in starts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a + 2 < b && b <= data.len() && tables::crc16_ok(&data[a..b]) {
                units.push(data[a..b - 2].to_vec());
            } else {
                bad += 1;
            }
        }
        Superframe {
            format,
            units,
            bad_units: bad,
            corrected,
            uncorrectable,
        }
    }
}
