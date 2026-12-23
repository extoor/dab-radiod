//! A sweep of Band III: every channel tuned in turn, its level measured, and where a DAB
//! signal syncs, its ensemble read from the FIC. For finding which channel to give
//! `radiod serve`; it needs the dongle to itself (rtl_tcp takes one client).
//!
//! Time is counted in samples, not by the clock: rtl_tcp sends them in real time, so the
//! two agree, and a test can feed a recording as fast as it likes.

use crate::channels::BAND_III;
use crate::fic::{Ensemble, Fic};
use crate::ofdm::Demod;
use crate::rtl::{Gain, Rtl};
use crate::tables::RATE;
use std::io;
use std::time::Duration;

/// Samples dropped after tuning: the tuner settles, and what rtl_tcp had queued at the
/// old frequency drains.
const SETTLE: Duration = Duration::from_millis(300);
/// How long a channel gets to sync before it counts as empty (the null symbol search
/// needs a frame of 96 ms, a whole-carrier correction starts it over).
const SYNC_FOR: Duration = Duration::from_millis(2500);
/// The most a synced channel is listened to while its ensemble is not complete.
const LIST_FOR: Duration = Duration::from_secs(10);

/// What one channel showed.
#[derive(Clone, Debug)]
pub struct Channel {
    pub name: &'static str,
    pub khz: u32,
    /// The mean power of the samples (dB below a full-scale sine) and the share of
    /// samples at the converter's ends (overload: lower the gain).
    pub level_db: f32,
    pub clipped: f32,
    pub synced: bool,
    pub snr_db: f32,
    pub offset_hz: f64,
    /// What the FIC told, if it synced (possibly incomplete).
    pub ensemble: Option<Ensemble>,
}

/// The sample count of a duration at the DAB rate.
fn samples(d: Duration) -> u64 {
    (d.as_secs_f64() * f64::from(RATE)) as u64
}

/// Tunes `rtl` to each of `channels` (names of Band III, in their order) and calls
/// `found` with each result as it comes.
pub fn sweep(
    rtl: &mut Rtl,
    channels: &[&'static str],
    gain: Gain,
    ppm: i32,
    mut found: impl FnMut(&Channel),
) -> io::Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    for &(name, khz) in BAND_III.iter().filter(|(n, _)| channels.contains(n)) {
        rtl.tune(RATE, khz * 1000, gain, ppm)?;
        found(&channel(rtl, &mut buf, name, khz)?);
    }
    Ok(())
}

fn channel(rtl: &mut Rtl, buf: &mut [u8], name: &'static str, khz: u32) -> io::Result<Channel> {
    // the settling samples: read and dropped (bytes, two a sample)
    let mut skip = 2 * samples(SETTLE);
    while skip > 0 {
        let len = buf.len().min(skip as usize);
        let n = rtl.read(&mut buf[..len])?;
        skip -= n as u64;
    }
    let (mut demod, mut fic, mut ensemble) = (Demod::new(), Fic::new(), Ensemble::default());
    let (sync_for, list_for) = (2 * samples(SYNC_FOR), 2 * samples(LIST_FOR));
    let (mut bytes, mut power, mut clipped) = (0u64, 0f64, 0u64);
    loop {
        let n = rtl.read(buf)?;
        let got = &buf[..n];
        bytes += n as u64;
        for &b in got {
            let x = f64::from(b) - 127.5;
            power += x * x;
            clipped += u64::from(b == 0 || b == 255);
        }
        demod.push(got, |f| fic.frame(&f.fic, &mut ensemble));
        let st = demod.status();
        let synced = st.frames > 0;
        if (!synced && bytes >= sync_for) || ensemble.complete() || bytes >= list_for {
            // I and Q each: the power of a full-scale sine is 127.5² over the pair
            let mean = power / (bytes as f64 / 2.0);
            return Ok(Channel {
                name,
                khz,
                level_db: (10.0 * (mean / (127.5 * 127.5)).log10()) as f32,
                clipped: clipped as f32 / bytes as f32,
                synced,
                snr_db: st.snr_db,
                offset_hz: st.offset_hz,
                ensemble: synced.then_some(ensemble),
            });
        }
    }
}
