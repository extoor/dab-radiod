//! OFDM demodulation of mode I: frame sync on the null symbol, timing and the whole-carrier
//! frequency offset from the phase reference symbol, the fine offset from the guard
//! intervals, then differential QPSK of each symbol against the one before, frequency
//! de-interleaved, as soft bits.

use crate::fft::{C32, Fft};
use crate::tables::{self, FRAME, GUARD, K, SYMBOL_BITS, SYMBOLS, TNULL, TS, TU};

/// Where in a symbol the FFT window starts: a little into the guard interval, so that a
/// small timing error late or early still stays inside the symbol.
const WINDOW: usize = GUARD - 32;
/// The largest whole-carrier frequency offset looked for (kHz, ±).
const COARSE: i32 = 40;
/// A phase reference symbol stands out of the other shifts' correlations by this much at
/// least: in noise the best of them is 2–3 times their mean (above 5 — one in ~10⁹), on the
/// recordings of the air (SNR ~15 dB) — 15.
const PRS_OVER: f32 = 5.0;
/// A frame's timing peak over the mean of the impulse response (noise: ~8).
pub const PEAK_MIN: f32 = 20.0;
/// A frame's soft bits: the FIC's three symbols and the MSC's 72, each SYMBOL_BITS long.
pub struct Frame {
    pub fic: Vec<i8>,
    pub msc: Vec<i8>,
}

/// What the receiver sees of the signal (for the log and the status).
#[derive(Clone, Copy, Debug, Default)]
pub struct Status {
    pub synced: bool,
    /// The frequency offset corrected (Hz).
    pub offset_hz: f64,
    /// The phase reference symbol's correlation peak over its mean (sync quality).
    pub peak: f32,
    /// A rough SNR of the differential symbols (dB).
    pub snr_db: f32,
    pub frames: u64,
    /// Times the sync was lost, and the timing peak of the last of them.
    pub losses: u64,
    pub lost_peak: f32,
}

pub struct Demod {
    fft: Fft,
    prs: Vec<C32>,
    interleave: Vec<u16>,
    /// The bin of each carrier slot.
    bins: Vec<usize>,
    /// Frequency-corrected samples not yet used.
    buf: Vec<C32>,
    /// While synced: where the next frame's phase reference symbol starts in `buf`.
    pos: Option<usize>,
    /// The frequency correction (Hz) and the mixer's phase.
    freq: f64,
    rot: C32,
    rot_step: C32,
    since_norm: u32,
    /// The I of a pair whose Q has not come yet (a network read ends anywhere).
    half: Option<u8>,
    status: Status,
    /// Scratch: an FFT window, and the carriers of every symbol of a frame.
    work: Vec<C32>,
    carriers: Vec<C32>,
}

impl Default for Demod {
    fn default() -> Self {
        Demod::new()
    }
}

impl Demod {
    pub fn new() -> Demod {
        let bins = (0..K).map(|c| tables::bin(tables::carrier(c))).collect();
        let mut d = Demod {
            fft: Fft::new(TU),
            prs: tables::prs(),
            interleave: tables::interleave(),
            bins,
            buf: Vec::with_capacity(3 * FRAME),
            pos: None,
            freq: 0.0,
            rot: C32::new(1.0, 0.0),
            rot_step: C32::new(1.0, 0.0),
            since_norm: 0,
            half: None,
            status: Status::default(),
            work: vec![C32::ZERO; TU],
            carriers: vec![C32::ZERO; SYMBOLS * K],
        };
        d.set_freq(0.0);
        d
    }

    pub fn status(&self) -> Status {
        self.status
    }

    fn set_freq(&mut self, hz: f64) {
        self.freq = hz;
        self.status.offset_hz = hz;
        self.rot_step = C32::cis(-2.0 * std::f64::consts::PI * hz / tables::RATE as f64);
    }

    /// One I/Q pair, mixed by the frequency correction into `buf`.
    #[inline]
    fn sample(&mut self, i: u8, q: u8) {
        let x = C32::new((i as f32 - 127.5) / 128.0, (q as f32 - 127.5) / 128.0);
        self.buf.push(x * self.rot);
        self.rot = self.rot * self.rot_step;
        self.since_norm += 1;
        if self.since_norm == 4096 {
            self.since_norm = 0;
            self.rot = self.rot.scale(1.0 / self.rot.abs());
        }
    }

    /// Takes unsigned 8-bit I/Q pairs (as rtl_tcp and rtl_sdr give them), in pieces of any
    /// length, and calls `frame` for every frame demodulated.
    pub fn push(&mut self, mut iq: &[u8], mut frame: impl FnMut(&Frame)) {
        if let (Some(i), Some((&q, rest))) = (self.half, iq.split_first()) {
            self.half = None;
            self.sample(i, q);
            iq = rest;
        }
        let (pairs, odd) = iq.as_chunks::<2>();
        for p in pairs {
            self.sample(p[0], p[1]);
        }
        if let [i] = odd {
            self.half = Some(*i);
        }
        loop {
            match self.pos {
                None => {
                    if !self.search() {
                        return;
                    }
                }
                Some(pos) => {
                    // room for a timing correction of up to a symbol either way
                    if self.buf.len() < pos + FRAME + 2 * TS {
                        return;
                    }
                    match self.demodulate(pos) {
                        Some(f) => {
                            frame(&f);
                            self.status.frames += 1;
                        }
                        None => {
                            // past this frame's start, up to just before the next one's
                            // null symbol: the search looks at new samples, not at the
                            // same ones again (it found this very start in them)
                            self.buf.drain(..pos + FRAME - 2 * TNULL);
                            self.pos = None;
                            self.status.synced = false;
                            self.status.losses += 1;
                            self.status.lost_peak = self.status.peak;
                        }
                    }
                }
            }
        }
    }

    /// Looks for a null symbol in a frame's worth of samples; sets `pos` once the frequency
    /// is right. False: more samples needed.
    fn search(&mut self) -> bool {
        let need = FRAME + TNULL + TS;
        if self.buf.len() < need {
            return false;
        }
        // the smallest TNULL-long energy over one frame of start positions
        let power: Vec<f32> = self.buf[..need].iter().map(|x| x.norm_sqr()).collect();
        let mut sum: f64 = power[..TNULL].iter().map(|&p| p as f64).sum();
        let (mut best, mut at) = (sum, 0);
        for i in 1..FRAME {
            sum += power[i + TNULL - 1] as f64 - power[i - 1] as f64;
            if sum < best {
                best = sum;
                at = i;
            }
        }
        let mean: f64 = power[..FRAME].iter().map(|&p| p as f64).sum::<f64>() / FRAME as f64;
        if !(best / (TNULL as f64) <= 0.5 * mean && mean > 0.0) {
            // no null symbol: drop most of what was looked at
            self.buf.drain(..FRAME);
            return true;
        }
        let pos = at + TNULL;
        // the whole-carrier offset from the phase reference symbol
        self.window(pos);
        let mut best_shift = 0;
        let mut best_metric = 0.0f32;
        let mut all = 0.0f32;
        for shift in -COARSE..=COARSE {
            let mut acc = C32::ZERO;
            for c in 0..K - 1 {
                if c == K / 2 - 1 {
                    continue;
                }
                let a = self.work[tables::bin(tables::carrier(c) + shift)];
                let b = self.work[tables::bin(tables::carrier(c + 1) + shift)];
                let want = self.prs[c] * self.prs[c + 1].conj();
                acc = acc + a * b.conj() * want.conj();
            }
            let m = acc.abs();
            all += m;
            if m > best_metric {
                best_metric = m;
                best_shift = shift;
            }
        }
        let others = (all - best_metric) / (2 * COARSE) as f32;
        // false for NaN too, as below
        let prs = best_metric > PRS_OVER * others;
        if !prs {
            // a dip, but no phase reference symbol after it: not a frame's start (and no
            // shift: in noise the best one is random, and they would add up)
            self.buf.drain(..pos);
            return true;
        }
        if best_shift != 0 {
            qlog::debug!("DAB: сдвиг частоты на {} кГц", best_shift);
            self.set_freq(self.freq + best_shift as f64 * 1000.0);
            // the samples were mixed with the old frequency: start over
            self.buf.clear();
            return true;
        }
        self.buf.drain(..pos.saturating_sub(TNULL));
        self.pos = Some(TNULL.min(pos));
        self.status.synced = true;
        true
    }

    /// FFT of the symbol starting at `start` into `work`.
    fn window(&mut self, start: usize) {
        self.work
            .copy_from_slice(&self.buf[start + WINDOW..start + WINDOW + TU]);
        self.fft.forward(&mut self.work);
    }

    /// One frame whose phase reference symbol starts near `pos`: timing from the phase
    /// reference symbol, soft bits, the frequency tracked. None: sync lost.
    fn demodulate(&mut self, pos: usize) -> Option<Frame> {
        // timing: the channel's impulse response from the phase reference symbol
        self.window(pos);
        let mut h = vec![C32::ZERO; TU];
        for c in 0..K {
            h[self.bins[c]] = self.work[self.bins[c]] * self.prs[c].conj();
        }
        self.fft.inverse(&mut h);
        let mut peak = 0;
        let mut top = 0.0f32;
        let mut total = 0.0f32;
        for (i, x) in h.iter().enumerate() {
            let p = x.norm_sqr();
            total += p;
            if p > top {
                top = p;
                peak = i;
            }
        }
        let quality = top / (total / TU as f32);
        self.status.peak = quality;
        let held = quality >= PEAK_MIN;
        if !held {
            // the receiver says so, once (hub.rs): this comes up to ten times a second
            qlog::debug!("DAB: синхронизация потеряна (пик {:.1})", quality);
            return None;
        }
        let d = if peak < TU / 2 {
            peak as i64
        } else {
            peak as i64 - TU as i64
        };
        // the window starts GUARD − WINDOW early, so a right start shows the peak there
        let error = d + (GUARD as i64 - WINDOW as i64);
        let pos = (pos as i64 + error.clamp(-(TS as i64), TS as i64)).max(0) as usize;

        // every symbol's carriers, and the fine frequency from the guard intervals
        let mut cp = C32::ZERO;
        for l in 0..SYMBOLS {
            let start = pos + l * TS;
            for n in 0..GUARD {
                cp = cp + self.buf[start + n] * self.buf[start + n + TU].conj();
            }
            self.window(start);
            for c in 0..K {
                self.carriers[l * K + c] = self.work[self.bins[c]];
            }
        }
        let residual = -(cp.arg() as f64) * 1000.0 / (2.0 * std::f64::consts::PI);
        self.set_freq(self.freq + 0.3 * residual);

        // differential demodulation
        let mut fic = vec![0i8; tables::FIC_SYMBOLS * SYMBOL_BITS];
        let mut msc = vec![0i8; (SYMBOLS - 1 - tables::FIC_SYMBOLS) * SYMBOL_BITS];
        let mut y = vec![C32::ZERO; K];
        let (mut signal, mut noise) = (0.0f64, 0.0f64);
        for l in 1..SYMBOLS {
            let mut mean = 0.0f32;
            for c in 0..K {
                y[c] = self.carriers[l * K + c] * self.carriers[(l - 1) * K + c].conj();
                mean += y[c].re.abs() + y[c].im.abs();
            }
            let scale = 2.0 * K as f32 / mean.max(1e-20) * 48.0;
            let out = if l <= tables::FIC_SYMBOLS {
                &mut fic[(l - 1) * SYMBOL_BITS..l * SYMBOL_BITS]
            } else {
                let i = l - 1 - tables::FIC_SYMBOLS;
                &mut msc[i * SYMBOL_BITS..(i + 1) * SYMBOL_BITS]
            };
            for (n, &slot) in self.interleave.iter().enumerate() {
                let v = y[slot as usize];
                out[n] = (v.re * scale).clamp(-127.0, 127.0) as i8;
                out[n + K] = (v.im * scale).clamp(-127.0, 127.0) as i8;
                // the error from the nearest QPSK point, for the SNR
                let a = (v.re.abs() + v.im.abs()) / 2.0;
                signal += 2.0 * (a as f64).powi(2);
                noise += ((v.re.abs() - a) as f64).powi(2) + ((v.im.abs() - a) as f64).powi(2);
            }
        }
        self.status.snr_db = (10.0 * (signal / noise.max(1e-30)).log10()) as f32;

        // keep only what the next frame needs
        let next = pos + FRAME;
        let keep_from = next.saturating_sub(TS);
        self.buf.drain(..keep_from);
        self.pos = Some(next - keep_from);
        Some(Frame { fic, msc })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// `push` in a thread: its status, or none if it did not return within 30 s (a loop
    /// that never takes the next bytes).
    fn pushed(iq: Vec<u8>) -> Option<Status> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut d = Demod::new();
            let mut frames = 0;
            for piece in iq.chunks(256 * 1024) {
                d.push(piece, |_| frames += 1);
            }
            let _ = tx.send((d.status(), frames));
        });
        let (s, frames) = rx.recv_timeout(Duration::from_secs(30)).ok()?;
        assert_eq!(frames, s.frames);
        Some(s)
    }

    /// Noise of a small amplitude around the middle, from a fixed seed.
    fn noise(seed: u64, n: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                112 + (x >> 59) as u8
            })
            .collect()
    }

    /// The dongle's bytes all at the middle (no signal at all): no frame, no sync, and
    /// the bytes are taken as they come.
    #[test]
    fn silence_is_no_signal() {
        let s = pushed(vec![128; 2 * 4 * FRAME]).expect("push did not return");
        assert!(!s.synced);
        assert_eq!(s.frames, 0);
    }

    /// Noise with a dip as long as a null symbol: whatever the search makes of it, no
    /// frame, and push always comes back for more.
    #[test]
    fn a_dip_in_noise_is_no_frame() {
        for seed in 0..40 {
            let mut iq = noise(seed, 2 * (FRAME / 2));
            iq.extend(std::iter::repeat_n(128u8, 2 * TNULL));
            iq.extend(noise(seed + 1000, 2 * 3 * FRAME));
            let s = pushed(iq).unwrap_or_else(|| panic!("seed {seed}: push did not return"));
            assert!(!s.synced && s.frames == 0, "seed {seed}: {s:?}");
        }
    }
}
