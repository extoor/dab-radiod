//! LOAS/LATM framing (ISO/IEC 14496-3, 1.7) of AAC access units: unlike ADTS it carries the
//! AudioSpecificConfig, so 960-sample frames (DAB+), SBR and PS are told to the decoder.
//! Every frame repeats the config: a listener can join the stream at any frame.

use crate::dabplus::Format;

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn new() -> Bits {
        Bits {
            out: Vec::new(),
            acc: 0,
            n: 0,
        }
    }

    fn put(&mut self, value: u32, bits: u32) {
        for i in (0..bits).rev() {
            self.acc = (self.acc << 1) | ((value >> i) & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                self.acc = 0;
                self.n = 0;
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.out.push((self.acc << (8 - self.n)) as u8);
        }
        self.out
    }
}

fn rate_index(rate: u32) -> u32 {
    match rate {
        48_000 => 3,
        32_000 => 5,
        24_000 => 6,
        _ => 8, // 16 kHz
    }
}

/// The AudioSpecificConfig bits of a DAB+ format (explicit hierarchical signalling of SBR/PS).
fn asc(b: &mut Bits, f: &Format) {
    let channels = if f.stereo { 2 } else { 1 };
    if f.sbr {
        b.put(if f.ps { 29 } else { 5 }, 5);
        b.put(rate_index(f.core_rate()), 4);
        b.put(channels, 4);
        b.put(rate_index(f.rate()), 4);
        b.put(2, 5);
    } else {
        b.put(2, 5);
        b.put(rate_index(f.rate()), 4);
        b.put(channels, 4);
    }
    // GASpecificConfig: frameLengthFlag (960), dependsOnCoreCoder, extensionFlag
    b.put(1, 1);
    b.put(0, 1);
    b.put(0, 1);
}

/// One LOAS frame (AudioSyncStream) of one access unit.
pub fn frame(f: &Format, unit: &[u8]) -> Vec<u8> {
    let mut m = Bits::new();
    m.put(0, 1); // useSameStreamMux: the config follows
    m.put(0, 1); // audioMuxVersion
    m.put(1, 1); // allStreamsSameTimeFraming
    m.put(0, 6); // numSubFrames − 1
    m.put(0, 4); // numProgram − 1
    m.put(0, 3); // numLayer − 1
    asc(&mut m, f);
    m.put(0, 3); // frameLengthType: payload lengths in bytes
    m.put(0xff, 8); // latmBufferFullness: variable rate
    m.put(0, 1); // otherDataPresent
    m.put(0, 1); // crcCheckPresent
    let mut len = unit.len();
    while len >= 255 {
        m.put(255, 8);
        len -= 255;
    }
    m.put(len as u32, 8);
    for &byte in unit {
        m.put(byte as u32, 8);
    }
    let element = m.finish();
    let mut out = Vec::with_capacity(element.len() + 3);
    let head = (0x2b7u32 << 13) | element.len() as u32;
    out.extend_from_slice(&head.to_be_bytes()[1..]);
    out.extend_from_slice(&element);
    out
}
