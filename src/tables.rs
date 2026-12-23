//! The constants of transmission mode I (ETSI EN 300 401): OFDM sizes, the phase
//! reference symbol, frequency interleaving, puncturing, energy dispersal, CRC.

use crate::fft::C32;

/// The sample rate: the system clock, 2.048 MHz.
pub const RATE: u32 = 2_048_000;
/// Useful symbol length, guard interval, symbol, null symbol, frame (samples).
pub const TU: usize = 2048;
pub const GUARD: usize = 504;
pub const TS: usize = TU + GUARD;
pub const TNULL: usize = 2656;
pub const FRAME: usize = 196_608;
/// OFDM symbols of a frame after the null symbol (the phase reference one included).
pub const SYMBOLS: usize = 76;
/// Carriers, and bits of one symbol (QPSK).
pub const K: usize = 1536;
pub const SYMBOL_BITS: usize = 2 * K;
/// FIC symbols (after the phase reference), and the FIC's convolutional blocks.
pub const FIC_SYMBOLS: usize = 3;
pub const FIC_BLOCKS: usize = 4;
/// Common interleaved frames per transmission frame, and capacity units of one.
pub const CIFS: usize = 4;
pub const CIF_CUS: usize = 864;
pub const CU_BITS: usize = 64;
pub const CIF_BITS: usize = CIF_CUS * CU_BITS;

/// h_{i,j} of the phase reference symbol (table 24).
const H: [[u8; 32]; 4] = [
    [
        0, 2, 0, 0, 0, 0, 1, 1, 2, 0, 0, 0, 2, 2, 1, 1, 0, 2, 0, 0, 0, 0, 1, 1, 2, 0, 0, 0, 2, 2,
        1, 1,
    ],
    [
        0, 3, 2, 3, 0, 1, 3, 0, 2, 1, 2, 3, 2, 3, 3, 0, 0, 3, 2, 3, 0, 1, 3, 0, 2, 1, 2, 3, 2, 3,
        3, 0,
    ],
    [
        0, 0, 0, 2, 0, 2, 1, 3, 2, 2, 0, 2, 2, 0, 1, 3, 0, 0, 0, 2, 0, 2, 1, 3, 2, 2, 0, 2, 2, 0,
        1, 3,
    ],
    [
        0, 1, 2, 1, 0, 3, 3, 2, 2, 3, 2, 1, 2, 1, 3, 2, 0, 1, 2, 1, 0, 3, 3, 2, 2, 3, 2, 1, 2, 1,
        3, 2,
    ],
];

/// (i, n) of each group of 32 carriers from −768 up (table 23, mode I).
const PRS_GROUPS: [(u8, u8); 48] = [
    (0, 1),
    (1, 2),
    (2, 0),
    (3, 1),
    (0, 3),
    (1, 2),
    (2, 2),
    (3, 3),
    (0, 2),
    (1, 1),
    (2, 2),
    (3, 3),
    (0, 1),
    (1, 2),
    (2, 3),
    (3, 3),
    (0, 2),
    (1, 2),
    (2, 2),
    (3, 1),
    (0, 1),
    (1, 3),
    (2, 1),
    (3, 2),
    (0, 3),
    (3, 1),
    (2, 1),
    (1, 1),
    (0, 2),
    (3, 2),
    (2, 1),
    (1, 0),
    (0, 2),
    (3, 2),
    (2, 3),
    (1, 3),
    (0, 0),
    (3, 2),
    (2, 1),
    (1, 3),
    (0, 3),
    (3, 3),
    (2, 3),
    (1, 0),
    (0, 3),
    (3, 0),
    (2, 1),
    (1, 1),
];

/// The carrier index k (−768..=768, not 0) of carrier slot `c` (0..K, low to high).
pub fn carrier(c: usize) -> i32 {
    let k = c as i32 - 768;
    if k >= 0 { k + 1 } else { k }
}

/// The FFT bin of carrier k.
pub fn bin(k: i32) -> usize {
    k.rem_euclid(TU as i32) as usize
}

/// The phase reference symbol, by carrier slot (`carrier`).
pub fn prs() -> Vec<C32> {
    (0..K)
        .map(|c| {
            let group = c / 32;
            let (i, n) = PRS_GROUPS[group];
            let j = c % 32;
            let quarter = (H[i as usize][j] + n) % 4;
            C32::cis(std::f64::consts::FRAC_PI_2 * quarter as f64)
        })
        .collect()
}

/// Frequency interleaving: the carrier slot of each QPSK symbol n (0..K) of an OFDM symbol.
pub fn interleave() -> Vec<u16> {
    let mut out = Vec::with_capacity(K);
    let mut pi = 0u32;
    for _ in 0..TU {
        if (256..=1792).contains(&pi) && pi != 1024 {
            // d − 1024 is the carrier k; its slot
            let k = pi as i32 - 1024;
            let slot = if k > 0 { k + 767 } else { k + 768 };
            out.push(slot as u16);
        }
        pi = (13 * pi + 511) % TU as u32;
    }
    assert_eq!(out.len(), K);
    out
}

/// Puncturing vector PI_x (1..=24): which of 32 mother-code bits are sent. It has 8 + x
/// ones: every group of four starts as 1000, and the next bit is added to the groups
/// 0, 4, 2, 6, 1, 5, 3, 7 in turn (table 29).
pub fn pi(x: usize) -> [bool; 32] {
    assert!((1..=24).contains(&x));
    const ORDER: [usize; 8] = [0, 4, 2, 6, 1, 5, 3, 7];
    let mut v = [false; 32];
    for g in 0..8 {
        v[4 * g] = true;
    }
    for j in 0..x {
        v[4 * ORDER[j % 8] + 1 + j / 8] = true;
    }
    v
}

/// The tail's puncturing (24 mother bits of the six tail bits): 1100 repeated.
pub const PI_X: [bool; 24] = [
    true, true, false, false, true, true, false, false, true, true, false, false, true, true,
    false, false, true, true, false, false, true, true, false, false,
];

/// Which mother-code bits of a block are sent: `blocks` — (count, x) runs of 128-bit
/// blocks punctured with PI_x, then the tail.
pub fn puncturing(blocks: &[(usize, usize)]) -> Vec<bool> {
    let mut mask = Vec::new();
    for &(count, x) in blocks {
        let v = pi(x);
        for _ in 0..count * 4 {
            mask.extend_from_slice(&v);
        }
    }
    mask.extend_from_slice(&PI_X);
    mask
}

/// The energy dispersal sequence (x^9 + x^5 + 1, all ones at the start), as bits.
pub fn prbs(len: usize) -> Vec<u8> {
    let mut reg = 0x1ffu16;
    (0..len)
        .map(|_| {
            let bit = ((reg >> 8) ^ (reg >> 4)) & 1;
            reg = ((reg << 1) | bit) & 0x1ff;
            bit as u8
        })
        .collect()
}

/// CRC-16-CCITT (x^16 + x^12 + x^5 + 1) from all ones, as DAB checks it: the last two
/// bytes hold the complement of the CRC of the ones before.
pub fn crc16_ok(data: &[u8]) -> bool {
    if data.len() < 2 {
        return false;
    }
    let (body, tail) = data.split_at(data.len() - 2);
    let crc = !crc16(body);
    tail == crc.to_be_bytes()
}

pub fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0xffffu16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn puncturing_vectors_have_8_plus_x_ones() {
        for x in 1..=24 {
            assert_eq!(pi(x).iter().filter(|&&b| b).count(), 8 + x);
        }
        // spot checks against the table
        let bits = |v: [bool; 32]| {
            v.iter()
                .map(|&b| if b { '1' } else { '0' })
                .collect::<String>()
        };
        assert_eq!(bits(pi(1)), "11001000100010001000100010001000");
        assert_eq!(bits(pi(5)), "11001100110010001100100011001000");
        assert_eq!(bits(pi(16)), "11101110111011101110111011101110");
        assert_eq!(bits(pi(23)), "11111111111111111111111111111110");
    }

    #[test]
    fn fic_puncturing_fills_2304_bits() {
        let mask = puncturing(&[(21, 16), (3, 15)]);
        assert_eq!(mask.len(), 3096);
        assert_eq!(mask.iter().filter(|&&b| b).count(), 2304);
    }

    #[test]
    fn prbs_starts_as_the_standard_says() {
        let p = prbs(16);
        let byte = |b: &[u8]| b.iter().fold(0u8, |a, &x| (a << 1) | x);
        assert_eq!(byte(&p[..8]), 0x07);
    }

    #[test]
    fn interleaving_is_a_permutation() {
        let mut seen = [false; K];
        for s in interleave() {
            assert!(!seen[s as usize]);
            seen[s as usize] = true;
        }
    }
}
