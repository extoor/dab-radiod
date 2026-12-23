//! `sweep` against a stand-in rtl_tcp: noise on every channel but one, where it plays a
//! real recording (`RADIOD_IQ`: u8 I/Q at 2.048 MS/s of an ensemble on 11D, not in the
//! repository; without it only the noise is checked).

use radiod::rtl::{Gain, Rtl};
use radiod::sweep::{Channel, sweep};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const ON_AIR: u32 = 222_064_000;

/// rtl_tcp as far as `sweep` needs it: the greeting, then I/Q of whatever the last
/// frequency command asked for, at `speed` times real time (a real dongle's pace keeps
/// what is in flight after a retune small; an unpaced one would fill the sockets).
fn stand_in(iq: Option<Vec<u8>>, speed: u32) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.write_all(b"RTL0\0\0\0\x06\0\0\0\x1d").unwrap();
        let tuned = Arc::new(AtomicU32::new(0));
        let mut commands = s.try_clone().unwrap();
        let t = tuned.clone();
        std::thread::spawn(move || {
            let mut c = [0u8; 5];
            while commands.read_exact(&mut c).is_ok() {
                if c[0] == 0x01 {
                    t.store(
                        u32::from_be_bytes([c[1], c[2], c[3], c[4]]),
                        Ordering::SeqCst,
                    );
                }
            }
        });
        let (mut rng, mut at, mut was) = (0x1234_5678u32, 0usize, 0u32);
        let mut chunk = vec![0u8; 64 * 1024];
        let per_chunk =
            Duration::from_secs_f64(chunk.len() as f64 / (2.0 * 2_048_000.0 * speed as f64));
        let start = Instant::now();
        for n in 1u32.. {
            let f = tuned.load(Ordering::SeqCst);
            if f != was {
                (was, at) = (f, 0);
            }
            match (&iq, f) {
                (Some(iq), ON_AIR) => {
                    for b in chunk.iter_mut() {
                        *b = iq[at % iq.len()];
                        at += 1;
                    }
                }
                _ => {
                    for b in chunk.iter_mut() {
                        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *b = 120 + (rng >> 28) as u8;
                    }
                }
            }
            if s.write_all(&chunk).is_err() {
                return;
            }
            if let Some(wait) = (per_chunk * n).checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    });
    addr
}

fn run(iq: Option<Vec<u8>>, channels: &[&'static str]) -> Vec<Channel> {
    let addr = stand_in(iq, 8);
    let (mut rtl, _) = Rtl::connect(&addr, Duration::from_secs(5)).unwrap();
    let mut out = Vec::new();
    sweep(&mut rtl, channels, Gain::Auto, 0, |c| out.push(c.clone())).unwrap();
    out
}

#[test]
fn noise_is_no_ensemble() {
    let got = run(None, &["5A", "13F"]);
    assert_eq!(
        got.iter().map(|c| c.name).collect::<Vec<_>>(),
        ["5A", "13F"]
    );
    for c in &got {
        assert!(!c.synced && c.ensemble.is_none(), "{c:?}");
        // bytes 120..=135 around 127.5: I and Q each of variance (16² − 1) / 12, so the
        // pair's power is 10·log10(2 · 21.25 / 127.5²) = −25.8 dB of full scale
        assert!((c.level_db + 25.8).abs() < 0.2, "{c:?}");
        assert_eq!(c.clipped, 0.0);
    }
}

#[test]
fn finds_the_ensemble() {
    let Ok(path) = std::env::var("RADIOD_IQ") else {
        return;
    };
    let iq = std::fs::read(path).unwrap();
    let got = run(Some(iq), &["11C", "11D", "12A"]);
    let [before, on, after] = &got[..] else {
        panic!("{got:?}")
    };
    assert!(!before.synced && !after.synced, "{got:?}");
    let e = on.ensemble.as_ref().expect("11D synced");
    assert!(e.complete(), "{e:?}");
    assert!(e.services.values().any(|s| s.dab_plus));
    assert_eq!(e.fib_errors, 0);
}
