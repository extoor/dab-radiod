//! Reed–Solomon RS(120, 110) of DAB+ superframes: shortened from RS(255, 245) over GF(2^8)
//! (x^8 + x^4 + x^3 + x^2 + 1), generator roots α^0 … α^9; corrects up to five bytes.

const PARITY: usize = 10;
const N: usize = 255;

pub struct Rs {
    exp: [u8; 512],
    log: [u8; 256],
}

impl Default for Rs {
    fn default() -> Self {
        Rs::new()
    }
}

impl Rs {
    pub fn new() -> Rs {
        let mut exp = [0u8; 512];
        let mut log = [0u8; 256];
        let mut x = 1u16;
        for (i, e) in exp.iter_mut().take(255).enumerate() {
            *e = x as u8;
            log[x as usize] = i as u8;
            x <<= 1;
            if x & 0x100 != 0 {
                x ^= 0x11d;
            }
        }
        for i in 255..512 {
            exp[i] = exp[i - 255];
        }
        Rs { exp, log }
    }

    fn mul(&self, a: u8, b: u8) -> u8 {
        if a == 0 || b == 0 {
            0
        } else {
            self.exp[self.log[a as usize] as usize + self.log[b as usize] as usize]
        }
    }

    fn div(&self, a: u8, b: u8) -> u8 {
        if a == 0 {
            0
        } else {
            self.exp[(self.log[a as usize] as usize + 255 - self.log[b as usize] as usize) % 255]
        }
    }

    /// α^p.
    fn pow(&self, p: usize) -> u8 {
        self.exp[p % 255]
    }

    /// Corrects a codeword in place (its first byte the highest power; shorter than 255 —
    /// shortened). The number of bytes corrected, or None if it can't be.
    pub fn correct(&self, word: &mut [u8]) -> Option<usize> {
        let n = word.len();
        debug_assert!(n <= N && n > PARITY);
        // syndromes S_i = r(α^i)
        let mut s = [0u8; PARITY];
        let mut any = false;
        for (i, si) in s.iter_mut().enumerate() {
            let a = self.pow(i);
            let mut v = 0u8;
            for &b in word.iter() {
                v = self.mul(v, a) ^ b;
            }
            *si = v;
            any |= v != 0;
        }
        if !any {
            return Some(0);
        }
        // Berlekamp–Massey: the error locator Λ
        let mut lambda = [0u8; PARITY + 1];
        let mut prev = [0u8; PARITY + 1];
        lambda[0] = 1;
        prev[0] = 1;
        let (mut l, mut m, mut b) = (0usize, 1usize, 1u8);
        for r in 0..PARITY {
            let mut d = s[r];
            for i in 1..=l {
                d ^= self.mul(lambda[i], s[r - i]);
            }
            if d == 0 {
                m += 1;
                continue;
            }
            let coef = self.div(d, b);
            let old = lambda;
            for i in m..=PARITY {
                lambda[i] ^= self.mul(coef, prev[i - m]);
            }
            if 2 * l <= r {
                l = r + 1 - l;
                prev = old;
                b = d;
                m = 1;
            } else {
                m += 1;
            }
        }
        if l > PARITY / 2 {
            return None;
        }
        // Ω = S·Λ mod x^PARITY
        let mut omega = [0u8; PARITY];
        for i in 0..PARITY {
            let mut v = 0u8;
            for j in 0..=i.min(l) {
                v ^= self.mul(lambda[j], s[i - j]);
            }
            omega[i] = v;
        }
        // Chien search over the positions present; Forney for the values
        let mut found = 0;
        for (k, byte) in word.iter_mut().enumerate() {
            let power = n - 1 - k; // the byte's power of x
            let x_inv = self.pow(255 - power % 255);
            let mut v = 0u8;
            let mut xp = 1u8;
            for &c in lambda.iter().take(l + 1) {
                v ^= self.mul(c, xp);
                xp = self.mul(xp, x_inv);
            }
            if v != 0 {
                continue;
            }
            // Λ'(X^-1): the odd terms
            let mut deriv = 0u8;
            let mut xp = 1u8;
            for i in (1..=l).step_by(2) {
                deriv ^= self.mul(lambda[i], xp);
                xp = self.mul(xp, self.mul(x_inv, x_inv));
            }
            let mut om = 0u8;
            let mut xp = 1u8;
            for &c in &omega {
                om ^= self.mul(c, xp);
                xp = self.mul(xp, x_inv);
            }
            if deriv == 0 {
                return None;
            }
            // first root α^0: Y = X^1 · Ω(X^-1) / Λ'(X^-1)
            let y = self.mul(self.pow(power), self.div(om, deriv));
            *byte ^= y;
            found += 1;
        }
        (found == l).then_some(found)
    }

    /// The parity of `data` (for tests): the remainder of data·x^10 by the generator.
    pub fn encode(&self, data: &[u8]) -> [u8; PARITY] {
        let mut g = [0u8; PARITY + 1];
        g[0] = 1;
        for i in 0..PARITY {
            let root = self.pow(i);
            let mut next = [0u8; PARITY + 1];
            for j in 0..=i {
                next[j] ^= g[j];
                next[j + 1] ^= self.mul(g[j], root);
            }
            g = next;
        }
        let mut rem = [0u8; PARITY];
        for &d in data {
            let f = d ^ rem[0];
            for j in 0..PARITY - 1 {
                rem[j] = rem[j + 1] ^ self.mul(f, g[j + 1]);
            }
            rem[PARITY - 1] = self.mul(f, g[PARITY]);
        }
        rem
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrects_up_to_five() {
        let rs = Rs::new();
        let data: Vec<u8> = (0..110u32).map(|i| (i * 37 + 11) as u8).collect();
        let mut word = data.clone();
        word.extend_from_slice(&rs.encode(&data));
        let mut w = word.clone();
        assert_eq!(rs.correct(&mut w), Some(0));
        for errors in 1..=5 {
            let mut w = word.clone();
            for e in 0..errors {
                w[e * 23 + 3] ^= 0x5a + e as u8;
            }
            assert_eq!(rs.correct(&mut w), Some(errors));
            assert_eq!(w, word);
        }
        let mut w = word.clone();
        for e in 0..7 {
            w[e * 13] ^= 0x33;
        }
        assert_ne!(rs.correct(&mut w), Some(0));
    }
}
