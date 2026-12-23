//! One subchannel of the main service channel: its bits of every CIF → time
//! de-interleaving (16 CIFs) → depuncturing (EEP) → Viterbi → energy dispersal → the
//! logical frame's bytes (one per 24 ms).

use crate::fic::{Protection, Subchannel};
use crate::tables::{self, CU_BITS};
use crate::viterbi::Viterbi;

/// The interleaver delays bit i by DELAY[i mod 16] CIFs (table 21); the de-interleaver
/// takes it from 15 − that many CIFs back, so every bit comes out 15 CIFs late.
const DELAY: [usize; 16] = [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15];

/// The puncturing runs of a subchannel's protection, if supported.
pub fn eep_runs(sub: &Subchannel) -> Option<Vec<(usize, usize)>> {
    let Protection::Eep { b, level } = sub.protection else {
        return None;
    };
    let rate = sub.bitrate()? as usize;
    let runs = if !b {
        let n = rate / 8;
        match level {
            1 => vec![(6 * n - 3, 24), (3, 23)],
            2 if n == 1 => vec![(5, 13), (1, 12)],
            2 => vec![(2 * n - 3, 14), (4 * n + 3, 13)],
            3 => vec![(6 * n - 3, 8), (3, 7)],
            _ => vec![(4 * n - 3, 3), (2 * n + 3, 2)],
        }
    } else {
        let n = rate / 32;
        let (p1, p2) = [(10, 9), (6, 5), (4, 3), (2, 1)][level as usize - 1];
        vec![(24 * n - 3, p1), (3, p2)]
    };
    Some(runs)
}

pub struct SubchannelDecoder {
    pub sub: Subchannel,
    mask: Vec<bool>,
    prbs: Vec<u8>,
    viterbi: Viterbi,
    /// The last 16 CIFs' bits of this subchannel; `at` — where the newest one is.
    history: Vec<Vec<i8>>,
    at: usize,
    filled: usize,
    deinterleaved: Vec<i8>,
    soft: Vec<i8>,
    bits: Vec<u8>,
}

impl SubchannelDecoder {
    /// None: a protection not supported (UEP), or sizes that do not add up.
    pub fn new(sub: Subchannel) -> Option<SubchannelDecoder> {
        let mask = tables::puncturing(&eep_runs(&sub)?);
        let bits = sub.size as usize * CU_BITS;
        if mask.iter().filter(|&&m| m).count() != bits {
            return None;
        }
        let info = mask.len() / 4 - 6;
        Some(SubchannelDecoder {
            sub,
            prbs: tables::prbs(info),
            mask,
            viterbi: Viterbi::new(),
            history: vec![vec![0; bits]; 16],
            at: 0,
            filled: 0,
            deinterleaved: vec![0; bits],
            soft: Vec::new(),
            bits: Vec::new(),
        })
    }

    /// Takes one CIF (all its soft bits); returns the logical frame 15 CIFs back once the
    /// de-interleaver is full.
    pub fn cif(&mut self, cif: &[i8]) -> Option<Vec<u8>> {
        let from = self.sub.start as usize * CU_BITS;
        let len = self.history[0].len();
        self.at = (self.at + 1) % 16;
        self.history[self.at].copy_from_slice(&cif[from..from + len]);
        if self.filled < 16 {
            self.filled += 1;
            if self.filled < 16 {
                return None;
            }
        }
        for (i, out) in self.deinterleaved.iter_mut().enumerate() {
            let back = 15 - DELAY[i % 16];
            *out = self.history[(self.at + 16 - back) % 16][i];
        }
        self.soft.clear();
        let mut it = self.deinterleaved.iter();
        for &sent in &self.mask {
            self.soft
                .push(if sent { *it.next().unwrap_or(&0) } else { 0 });
        }
        self.bits.clear();
        self.viterbi.decode(&self.soft, &mut self.bits);
        let mut bytes = vec![0u8; self.bits.len() / 8];
        for (i, (&bit, &p)) in self.bits.iter().zip(&self.prbs).enumerate() {
            bytes[i / 8] |= (bit ^ p) << (7 - i % 8);
        }
        Some(bytes)
    }
}
