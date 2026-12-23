//! The DAB mother code (K = 7, rate 1/4: 133, 171, 145, 133 octal) and its Viterbi
//! decoder for soft bits (positive — a sent 0, negative — a 1, 0 — punctured or unknown).

const POLYS: [u32; 4] = [0o133, 0o171, 0o145, 0o133];
const STATES: usize = 64;

/// The four coded bits for register r (bit 6 — the new input, bit 0 — the oldest).
fn outputs(r: u32) -> [i32; 4] {
    POLYS.map(|p| if (r & p).count_ones() & 1 == 1 { -1 } else { 1 })
}

/// A Viterbi decoder, its buffers kept between blocks.
pub struct Viterbi {
    /// The branch signs of each (state, input): 128 registers × 4 bits.
    signs: Vec<[i32; 4]>,
    metrics: Vec<i32>,
    next: Vec<i32>,
    /// One survivor bit per state and step.
    decisions: Vec<u64>,
}

impl Default for Viterbi {
    fn default() -> Self {
        Viterbi::new()
    }
}

impl Viterbi {
    pub fn new() -> Viterbi {
        Viterbi {
            signs: (0..128).map(outputs).collect(),
            metrics: vec![0; STATES],
            next: vec![0; STATES],
            decisions: Vec::new(),
        }
    }

    /// Decodes `soft` (4 per input bit, the tail's six bits included; the encoder starts
    /// and ends in state 0) into `out`: one bit (0/1) per input bit, the tail left out.
    pub fn decode(&mut self, soft: &[i8], out: &mut Vec<u8>) {
        assert_eq!(soft.len() % 4, 0);
        let steps = soft.len() / 4;
        const NONE: i32 = i32::MIN / 2;
        self.metrics.fill(NONE);
        self.metrics[0] = 0;
        self.decisions.clear();
        self.decisions.reserve(steps);
        for step in 0..steps {
            let s = &soft[4 * step..4 * step + 4];
            let s = [s[0] as i32, s[1] as i32, s[2] as i32, s[3] as i32];
            let mut decided = 0u64;
            // the new state n = r >> 1 has bit 5 = the input; its two predecessors are
            // (n << 1 | 0) and (n << 1 | 1) & 63 with the input bit shifted in at the top
            for n in 0..STATES {
                let input = (n >> 5) as u32;
                let low = n << 1 & 63;
                let mut best = NONE;
                let mut which = 0;
                for (choice, prev) in [low, low | 1].into_iter().enumerate() {
                    let r = (input << 6) | prev as u32;
                    let g = &self.signs[r as usize];
                    let m =
                        self.metrics[prev] + g[0] * s[0] + g[1] * s[1] + g[2] * s[2] + g[3] * s[3];
                    if m > best {
                        best = m;
                        which = choice;
                    }
                }
                self.next[n] = best;
                decided |= (which as u64) << n;
            }
            std::mem::swap(&mut self.metrics, &mut self.next);
            self.decisions.push(decided);
        }
        // trace back from state 0
        let start = out.len();
        out.resize(start + steps, 0);
        let mut state = 0usize;
        for step in (0..steps).rev() {
            let bit = (state >> 5) as u8;
            out[start + step] = bit;
            let which = (self.decisions[step] >> state) & 1;
            state = (state << 1 & 63) | which as usize;
        }
        out.truncate(start + steps - 6);
    }
}

/// Encodes bits (0/1) with the mother code and the six-bit tail (for tests).
pub fn encode(bits: &[u8]) -> Vec<u8> {
    let mut r = 0u32;
    let mut out = Vec::with_capacity((bits.len() + 6) * 4);
    for &b in bits.iter().chain([0u8; 6].iter()) {
        r = ((b as u32) << 6) | (r >> 1);
        for p in POLYS {
            out.push(((r & p).count_ones() & 1) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_with_errors_and_erasures() {
        let bits: Vec<u8> = (0..768u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 & 1)
            .collect();
        let coded = encode(&bits);
        let mut soft: Vec<i8> = coded
            .iter()
            .map(|&c| if c == 0 { 100 } else { -100 })
            .collect();
        // puncture every fourth, flip some
        for i in (3..soft.len()).step_by(4) {
            soft[i] = 0;
        }
        for i in (0..soft.len()).step_by(37) {
            soft[i] = -soft[i];
        }
        let mut v = Viterbi::new();
        let mut out = Vec::new();
        v.decode(&soft, &mut out);
        assert_eq!(out, bits);
    }
}
