//! A complex FFT of a power-of-two size (radix 2, in place, twiddles computed once).

use std::ops::{Add, Mul, Sub};

/// A complex number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct C32 {
    pub re: f32,
    pub im: f32,
}

impl C32 {
    pub const ZERO: C32 = C32 { re: 0.0, im: 0.0 };

    pub const fn new(re: f32, im: f32) -> C32 {
        C32 { re, im }
    }

    /// e^{jφ}.
    pub fn cis(phi: f64) -> C32 {
        C32::new(phi.cos() as f32, phi.sin() as f32)
    }

    pub fn conj(self) -> C32 {
        C32::new(self.re, -self.im)
    }

    pub fn norm_sqr(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    pub fn abs(self) -> f32 {
        self.norm_sqr().sqrt()
    }

    pub fn arg(self) -> f32 {
        self.im.atan2(self.re)
    }

    pub fn scale(self, k: f32) -> C32 {
        C32::new(self.re * k, self.im * k)
    }
}

impl Add for C32 {
    type Output = C32;
    fn add(self, o: C32) -> C32 {
        C32::new(self.re + o.re, self.im + o.im)
    }
}

impl Sub for C32 {
    type Output = C32;
    fn sub(self, o: C32) -> C32 {
        C32::new(self.re - o.re, self.im - o.im)
    }
}

impl Mul for C32 {
    type Output = C32;
    fn mul(self, o: C32) -> C32 {
        C32::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

/// An FFT of one size.
pub struct Fft {
    n: usize,
    /// e^{-j2πk/n}, k < n/2.
    twiddles: Vec<C32>,
    /// The bit-reversed index of each position.
    reversed: Vec<u32>,
}

impl Fft {
    pub fn new(n: usize) -> Fft {
        assert!(n.is_power_of_two() && n >= 2);
        let bits = n.trailing_zeros();
        let twiddles = (0..n / 2)
            .map(|k| C32::cis(-2.0 * std::f64::consts::PI * k as f64 / n as f64))
            .collect();
        let reversed = (0..n as u32)
            .map(|i| i.reverse_bits() >> (32 - bits))
            .collect();
        Fft {
            n,
            twiddles,
            reversed,
        }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    /// The forward transform, X[k] = Σ x[n] e^{-j2πkn/N}.
    pub fn forward(&self, x: &mut [C32]) {
        self.run(x, false);
    }

    /// The inverse transform without the 1/N.
    pub fn inverse(&self, x: &mut [C32]) {
        self.run(x, true);
    }

    fn run(&self, x: &mut [C32], inverse: bool) {
        assert_eq!(x.len(), self.n);
        for (i, &j) in self.reversed.iter().enumerate() {
            let j = j as usize;
            if i < j {
                x.swap(i, j);
            }
        }
        let mut half = 1;
        while half < self.n {
            let step = self.n / (2 * half);
            for start in (0..self.n).step_by(2 * half) {
                for k in 0..half {
                    let mut w = self.twiddles[k * step];
                    if inverse {
                        w = w.conj();
                    }
                    let a = x[start + k];
                    let b = x[start + k + half] * w;
                    x[start + k] = a + b;
                    x[start + k + half] = a - b;
                }
            }
            half *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_definition() {
        let n = 64;
        let fft = Fft::new(n);
        let x: Vec<C32> = (0..n)
            .map(|i| C32::new((i as f32 * 0.37).sin(), (i as f32 * 0.11).cos()))
            .collect();
        let mut y = x.clone();
        fft.forward(&mut y);
        for (k, yk) in y.iter().enumerate() {
            let mut s = C32::ZERO;
            for (i, xi) in x.iter().enumerate() {
                s = s + *xi * C32::cis(-2.0 * std::f64::consts::PI * (k * i) as f64 / n as f64);
            }
            assert!((s - *yk).abs() < 1e-3, "bin {k}");
        }
        fft.inverse(&mut y);
        for (a, b) in x.iter().zip(&y) {
            assert!((*a - b.scale(1.0 / n as f32)).abs() < 1e-4);
        }
    }
}
