//! The receiver and what it shares with the listeners.
//!
//! One thread (`run`) owns the connection to `rtl_tcp`. It is connected only while it is
//! needed: a station has a listener, or the list of stations is due (at the start, then
//! every `rescan`); `linger` after the last listener left it lets the dongle go, so an idle
//! service takes no CPU and the dongle is free for others. While connected it demodulates
//! the whole ensemble and reads the FIC, but decodes only the subchannels of stations that
//! have listeners. Each superframe (120 ms) of a station goes to its listeners as LOAS
//! frames through a broadcast channel: a listener that falls behind loses superframes, not
//! the stream (every LOAS frame carries its config).

use crate::channels;
use crate::codes;
use crate::dabplus::{Assembler, Format};
use crate::fic::{Ensemble, Fic, Kind, Subchannel};
use crate::latm;
use crate::msc::SubchannelDecoder;
use crate::ofdm::Demod;
use crate::pad::{Changed, Pad, Slide, Text};
use crate::rtl::{Gain, Rtl};
use crate::tables::{CIF_BITS, RATE};
use bytes::Bytes;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

/// Superframes a listener may fall behind (~3.8 s).
const BACKLOG: usize = 32;

/// The air a new listener gets at once: the last superframes of a station being decoded, as
/// long ago as this at most. Its player starts at once, with that much ahead — a reserve it
/// keeps (the air comes as fast as it plays) — not after waiting for it.
const RECENT: Duration = Duration::from_millis(2400);

/// How long a connection waits for the dongle's bytes, and to connect.
const TIMEOUT: Duration = Duration::from_secs(5);

/// The least a scan without listeners takes: the names and the subchannels are complete in a
/// second, the programme types come once in some ten.
const SCAN_LEAST: Duration = Duration::from_secs(15);

/// The most a scan without listeners takes, if the FIC never tells the whole ensemble.
const SCAN_FOR: Duration = Duration::from_secs(20);

/// How often the shared state is brought up to date while connected.
const TICK: Duration = Duration::from_secs(1);

/// How often the log says the receiver is still without sync, or too slow.
const NOTE: Duration = Duration::from_secs(60);

/// Over how long the reading pace is measured; below this share of rtl_tcp's (two bytes a
/// sample) the receiver falls behind, and rtl_tcp queues what it has not taken.
const PACE_OVER: Duration = Duration::from_secs(10);
const PACE_MIN: f64 = 0.97;

#[derive(Clone, Debug)]
pub struct Settings {
    /// `host:port` of rtl_tcp.
    pub rtl: String,
    pub channel: String,
    pub gain: Gain,
    pub ppm: i32,
    pub linger: Duration,
    pub rescan: Duration,
    pub max_listeners: usize,
}

/// A station as the FIC and its audio tell it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Station {
    pub label: Option<String>,
    pub kbps: Option<u32>,
    pub dab_plus: bool,
    pub format: Option<Format>,
    /// ISO 639.
    pub language: Option<&'static str>,
    /// The programme type's code.
    pub programme: Option<u8>,
    /// The applications beside its sound.
    pub applications: Vec<u16>,
}

/// The receiver's state.
#[derive(Clone, Debug, Default)]
pub struct Receiver {
    pub connected: bool,
    pub synced: bool,
    pub snr_db: f32,
    pub offset_hz: f64,
    pub tuner: Option<&'static str>,
    pub error: Option<String>,
    /// Since when it is synced (none: not synced).
    pub synced_since: Option<Instant>,
}

/// How a station comes in now (`/stations/<SId>.json`): the receiver's sync and SNR, the
/// station's errors over the last [`WINDOW`] seconds (none: it is not being decoded) and
/// the bars they make ([`level`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Reception {
    pub synced: bool,
    pub snr_db: f32,
    pub synced_for: Option<Duration>,
    /// Access units with a bad CRC, RS codewords not corrected.
    pub errors: Option<(u64, u64)>,
    pub level: u8,
    /// What it says of itself while it is decoded: its text, its picture's name.
    pub text: Option<Text>,
    pub picture: Option<String>,
}

/// A station's text and picture now, while it is decoded; after that only the picture, for
/// [`KEEP_PICTURE`]: it takes a station up to a minute to send it again, and it is mostly
/// the same.
#[derive(Clone, Default)]
struct Said {
    text: Option<Text>,
    picture: Option<Picture>,
    /// Since when it is not decoded.
    left: Option<Instant>,
}

/// How long the picture of a station no longer decoded is kept for its next listener.
const KEEP_PICTURE: Duration = Duration::from_secs(3600);

/// A picture under a name of its own: what it holds, so that it may be kept for good.
#[derive(Clone)]
pub struct Picture {
    pub name: String,
    pub slide: Slide,
}

impl Picture {
    fn of(slide: &Slide) -> Picture {
        // FNV-1a, 64 bits
        let hash = slide.data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
        Picture {
            name: format!("{hash:016x}.{}", slide.kind.extension()),
            slide: slide.clone(),
        }
    }
}

/// Seconds the errors of [`Reception`] are counted over.
pub const WINDOW: usize = 10;

/// The bars of a signal indicator, 0 to 5: the SNR by steps of 3 dB from 5 dB (below 5 — one
/// bar, from 17 — five), at most three when an RS codeword went uncorrected in the window, at
/// most one when an access unit was lost (the sound broke); no sync — none.
pub fn level(synced: bool, snr_db: f32, errors: Option<(u64, u64)>) -> u8 {
    if !synced {
        return 0;
    }
    let by_snr = match snr_db {
        s if s >= 17.0 => 5,
        s if s >= 14.0 => 4,
        s if s >= 11.0 => 3,
        s if s >= 8.0 => 2,
        _ => 1,
    };
    let cap = match errors {
        Some((bad, _)) if bad > 0 => 1,
        Some((_, rs)) if rs > 0 => 3,
        _ => 5,
    };
    by_snr.min(cap).max(1)
}

#[derive(Default)]
struct Inner {
    ensemble_id: Option<u16>,
    ensemble_label: Option<String>,
    /// ISO 3166-1.
    country: Option<&'static str>,
    /// What the ensemble carries besides its stations.
    beside: Beside,
    stations: BTreeMap<u32, Station>,
    receiver: Receiver,
    /// When the list of stations was last complete.
    scanned: Option<Instant>,
    senders: HashMap<u32, Channel>,
    /// The errors of the stations being decoded over the last [`WINDOW`] seconds.
    errors: HashMap<u32, (u64, u64)>,
    /// What the stations being decoded say.
    said: HashMap<u32, Said>,
}

/// What an ensemble carries that is not its stations' sound: the kinds of FIC groups heard
/// since the start, the services without sound and the subchannels no station has. A new one
/// is a line of the log: something radiod may not read yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Beside {
    pub groups: BTreeSet<Kind>,
    pub data_services: BTreeSet<u32>,
    pub subchannels: BTreeSet<u8>,
}

impl Beside {
    /// `e` as it is now; what is new in it and not read, in words.
    fn update(&mut self, e: &Ensemble) -> Vec<String> {
        let mut new = Vec::new();
        for (k, _) in e.heard() {
            let (name, read) = k.what();
            if self.groups.insert(k) && !read {
                new.push(format!("FIG {k} ({name})"));
            }
        }
        // half a list would take a station's subchannel for no one's
        if e.complete() {
            for &id in &e.data_services {
                if !self.data_services.contains(&id) {
                    new.push(format!("служба данных {id:04X}"));
                }
            }
            let subchannels = e.other_subchannels().map(|c| c.id).collect();
            for id in &subchannels - &self.subchannels {
                new.push(format!("подканал {id} без станции"));
            }
            self.data_services.clone_from(&e.data_services);
            self.subchannels = subchannels;
        }
        new
    }
}

/// A station's listeners, and its air of the last [`RECENT`].
struct Channel {
    tx: broadcast::Sender<Bytes>,
    recent: VecDeque<(Instant, Bytes)>,
}

impl Channel {
    fn listeners(&self) -> usize {
        self.tx.receiver_count()
    }

    fn forget_old(&mut self, now: Instant) {
        while self
            .recent
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > RECENT)
        {
            self.recent.pop_front();
        }
    }
}

impl Inner {
    /// The stations not decoded now say nothing; their pictures stay a while.
    fn hush(&mut self, decoded: impl Fn(&u32) -> bool) {
        self.said.retain(|id, s| {
            if decoded(id) {
                return true;
            }
            s.text = None;
            let left = *s.left.get_or_insert_with(Instant::now);
            s.picture.is_some() && left.elapsed() < KEEP_PICTURE
        });
    }

    fn listeners(&self) -> usize {
        self.senders.values().map(Channel::listeners).sum()
    }
}

pub struct Hub {
    pub settings: Settings,
    frequency: u32,
    inner: Mutex<Inner>,
    wake: Condvar,
    /// A listener came: its station is to be decoded at once, not at the next tick.
    asked: AtomicBool,
}

/// Why a listener is not let in.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// No such DAB+ station (or the list is not known yet).
    Unknown,
    /// `max_listeners` reached.
    Full,
}

/// What `/stations` shows.
pub struct Snapshot {
    pub channel: String,
    pub ensemble_id: Option<u16>,
    pub ensemble_label: Option<String>,
    pub country: Option<&'static str>,
    pub beside: Beside,
    pub stations: Vec<(u32, Station, usize)>,
    pub receiver: Receiver,
}

impl Hub {
    pub fn new(settings: Settings) -> Result<Hub, String> {
        let frequency = channels::frequency(&settings.channel)
            .ok_or_else(|| format!("канал {:?}: нет в Band III (5A … 13F)", settings.channel))?;
        Ok(Hub {
            settings,
            frequency,
            inner: Mutex::new(Inner::default()),
            wake: Condvar::new(),
            asked: AtomicBool::new(false),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // the state stays consistent field by field: a panicked holder leaves it usable
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A listener of station `id`: the air of the last [`RECENT`] (none if it is not being
    /// decoded yet), then its superframes from now on — the two meet without a gap or a
    /// superframe twice (both under the lock the decoder sends under).
    pub fn listen(&self, id: u32) -> Result<(Vec<Bytes>, broadcast::Receiver<Bytes>), Refused> {
        let mut g = self.lock();
        if !g.stations.get(&id).is_some_and(|s| s.dab_plus) {
            return Err(Refused::Unknown);
        }
        if g.listeners() >= self.settings.max_listeners {
            return Err(Refused::Full);
        }
        let c = g.senders.entry(id).or_insert_with(|| Channel {
            tx: broadcast::channel(BACKLOG).0,
            recent: VecDeque::new(),
        });
        c.forget_old(Instant::now());
        let recent = c.recent.iter().map(|(_, b)| b.clone()).collect();
        let rx = c.tx.subscribe();
        drop(g);
        self.asked.store(true, Ordering::Release);
        self.wake.notify_all();
        Ok((recent, rx))
    }

    /// A superframe of station `id` to its listeners, and kept for the next ones.
    fn send(&self, id: u32, b: Bytes) {
        let mut g = self.lock();
        let Some(c) = g.senders.get_mut(&id) else {
            return;
        };
        let now = Instant::now();
        c.forget_old(now);
        c.recent.push_back((now, b.clone()));
        // no listener left: nothing to send to, the next tick stops it
        let _ = c.tx.send(b);
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.lock();
        Snapshot {
            channel: self.settings.channel.to_ascii_uppercase(),
            ensemble_id: g.ensemble_id,
            ensemble_label: g.ensemble_label.clone(),
            country: g.country,
            beside: g.beside.clone(),
            stations: g
                .stations
                .iter()
                .map(|(&id, s)| {
                    let n = g.senders.get(&id).map_or(0, Channel::listeners);
                    (id, s.clone(), n)
                })
                .collect(),
            receiver: g.receiver.clone(),
        }
    }

    /// How station `id` comes in now; none if there is no such DAB+ station.
    pub fn reception(&self, id: u32) -> Option<Reception> {
        let g = self.lock();
        if !g.stations.get(&id).is_some_and(|s| s.dab_plus) {
            return None;
        }
        let r = &g.receiver;
        let errors = g.errors.get(&id).copied();
        let said = g.said.get(&id).cloned().unwrap_or_default();
        Some(Reception {
            synced: r.synced,
            snr_db: r.snr_db,
            synced_for: r.synced_since.map(|t| t.elapsed()),
            errors,
            level: level(r.synced, r.snr_db, errors),
            text: said.text,
            picture: said.picture.map(|p| p.name),
        })
    }

    /// The picture station `id` shows now, if this is its name.
    pub fn picture(&self, id: u32, name: &str) -> Option<Slide> {
        let g = self.lock();
        let p = g.said.get(&id)?.picture.as_ref()?;
        (p.name == name).then(|| p.slide.clone())
    }

    /// What station `id` says has changed.
    fn say(&self, id: u32, pad: &Pad, changed: Changed) {
        let picture = changed
            .slide
            .then(|| pad.slide().map(Picture::of))
            .flatten();
        if changed.text {
            qlog::debug!(
                "станция {id:04X}: текст «{}»",
                pad.text().map_or("", |t| &t.text)
            );
        }
        if let Some(p) = &picture {
            qlog::debug!(
                "станция {id:04X}: картинка {}, {} Б",
                p.name,
                p.slide.data.len()
            );
        }
        let mut g = self.lock();
        let said = g.said.entry(id).or_default();
        said.left = None;
        if changed.text {
            said.text = pad.text().cloned();
        }
        if picture.is_some() {
            said.picture = picture;
        }
    }

    /// Whether the receiver should be connected now; if not, how long until it should be.
    fn due(&self, g: &Inner) -> Option<Duration> {
        if g.listeners() > 0 {
            return None;
        }
        match g.scanned {
            Some(t) if t.elapsed() < self.settings.rescan => {
                Some(self.settings.rescan - t.elapsed())
            }
            _ => None,
        }
    }
}

/// The receiver thread: never returns.
pub fn run(hub: Arc<Hub>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        {
            let mut g = hub.lock();
            while let Some(wait) = hub.due(&g) {
                g = hub
                    .wake
                    .wait_timeout(g, wait)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        let started = Instant::now();
        match session(&hub) {
            Ok(()) => backoff = Duration::from_secs(1),
            Err(e) => {
                let e = e.to_string();
                let mut g = hub.lock();
                // a session that got as far as the dongle (rtl_tcp restarted, the network
                // broke) or ran a while starts the backoff over
                if g.receiver.connected || started.elapsed() > Duration::from_secs(60) {
                    backoff = Duration::from_secs(1);
                }
                qlog::warn!("приёмник: {e}; снова через {} с", backoff.as_secs());
                g.receiver = Receiver {
                    error: Some(e),
                    ..Receiver::default()
                };
                g.errors.clear();
                g.hush(|_| false);
                drop(g);
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
    }
}

/// A station being decoded.
struct Decoding {
    sub: Subchannel,
    dec: SubchannelDecoder,
    asm: Assembler,
    format: Option<Format>,
    /// Superframes sent, access units with a bad CRC, RS codewords not corrected.
    superframes: u64,
    bad: u64,
    uncorrectable: u64,
    /// The errors of the last [`WINDOW`] seconds.
    window: Window,
    pad: Pad,
}

/// `bad` and `uncorrectable` at each of the last ticks: the errors of the window.
#[derive(Default)]
struct Window(VecDeque<(u64, u64)>);

impl Window {
    /// The counts now into the window; the errors over it.
    fn tick(&mut self, now: (u64, u64)) -> (u64, u64) {
        self.0.push_back(now);
        while self.0.len() > WINDOW + 1 {
            self.0.pop_front();
        }
        let first = self.0.front().copied().unwrap_or_default();
        (now.0 - first.0, now.1 - first.1)
    }
}

/// One connection to rtl_tcp: until no one needs it (`Ok`) or it fails.
fn session(hub: &Hub) -> std::io::Result<()> {
    let s = &hub.settings;
    let (mut rtl, dongle) = Rtl::connect(&s.rtl, TIMEOUT)?;
    rtl.tune(RATE, hub.frequency, s.gain, s.ppm)?;
    qlog::info!(
        "приёмник: подключён к rtl_tcp, тюнер {} ({} ступеней усиления), канал {} {:.3} МГц, усиление {}, поправка {} ppm",
        dongle.tuner_name(),
        dongle.gains,
        s.channel.to_ascii_uppercase(),
        f64::from(hub.frequency) / 1e6,
        s.gain,
        s.ppm
    );
    {
        let mut g = hub.lock();
        g.receiver = Receiver {
            connected: true,
            tuner: Some(dongle.tuner_name()),
            ..Receiver::default()
        };
    }
    let (mut demod, mut fic, mut ensemble) = (Demod::new(), Fic::new(), Ensemble::default());
    let mut decoding: HashMap<u32, Decoding> = HashMap::new();
    let mut buf = vec![0u8; 256 * 1024];
    let started = Instant::now();
    let mut tick = Instant::now();
    let mut waiting = true;
    let mut synced = false;
    let mut losses = 0;
    // since when it is without sync, and when the log last said so
    let mut lost_at = Instant::now();
    let mut unsynced_note = Instant::now();
    let mut pace = (Instant::now(), 0u64);
    let mut slow_note: Option<Instant> = None;
    let mut announced = false;
    let mut had_listeners = false;
    let mut idle_since: Option<Instant> = None;
    let mut bytes = 0u64;
    loop {
        let n = rtl.read(&mut buf)?;
        bytes += n as u64;
        demod.push(&buf[..n], |frame| {
            fic.frame(&frame.fic, &mut ensemble);
            if decoding.is_empty() {
                return;
            }
            let now = unix_now();
            for cif in frame.msc.as_chunks::<CIF_BITS>().0 {
                for (id, d) in decoding.iter_mut() {
                    let Some(bits) = d.dec.cif(cif) else { continue };
                    let Some(sf) = d.asm.frame(bits) else {
                        continue;
                    };
                    d.superframes += 1;
                    d.bad += sf.bad_units as u64;
                    d.uncorrectable += sf.uncorrectable as u64;
                    if d.format != Some(sf.format) {
                        qlog::info!("станция {id:04X}: {}", describe(&sf.format));
                        d.format = Some(sf.format);
                    }
                    let mut out = Vec::with_capacity(sf.units.iter().map(|u| u.len() + 16).sum());
                    let mut changed = Changed::default();
                    for u in &sf.units {
                        out.extend_from_slice(&latm::frame(&sf.format, u));
                        changed |= d.pad.unit(u, now);
                    }
                    changed |= d.pad.tick(now);
                    if changed != Changed::default() {
                        hub.say(*id, &d.pad, changed);
                    }
                    hub.send(*id, Bytes::from(out));
                }
            }
        });
        // a new listener's station (or the first one's, as soon as the FIC tells where it is)
        if (hub.asked.swap(false, Ordering::AcqRel) || waiting) && !ensemble.services.is_empty() {
            waiting = !start(&hub.lock().senders, &ensemble, &mut decoding);
        }
        if tick.elapsed() < TICK {
            continue;
        }
        tick = Instant::now();
        let st = demod.status();
        // lost since the last tick, even if found again by now (once a loss, not each try)
        if synced && st.losses > losses {
            qlog::warn!(
                "приёмник: синхронизация потеряна (пик {:.1}, нужно {})",
                st.lost_peak,
                crate::ofdm::PEAK_MIN
            );
            synced = false;
            lost_at = Instant::now();
            unsynced_note = lost_at;
        }
        losses = st.losses;
        if st.synced && !synced {
            synced = true;
            qlog::info!(
                "приёмник: синхронизация, поправка частоты {:+.0} Гц, SNR ~{:.1} дБ",
                st.offset_hz,
                st.snr_db
            );
        } else if !synced && unsynced_note.elapsed() >= NOTE {
            unsynced_note = Instant::now();
            qlog::warn!(
                "приёмник: нет синхронизации {} с (потерь с подключения {}), принято {} МБ",
                lost_at.elapsed().as_secs(),
                st.losses,
                bytes >> 20
            );
        }
        let span = pace.0.elapsed();
        if span >= PACE_OVER {
            let share = (bytes - pace.1) as f64 / span.as_secs_f64() / (2.0 * f64::from(RATE));
            pace = (Instant::now(), bytes);
            if share < PACE_MIN && slow_note.is_none_or(|t| t.elapsed() >= NOTE) {
                slow_note = Some(Instant::now());
                qlog::warn!(
                    "приёмник не успевает: читает {:.0}% темпа rtl_tcp за {} с (станций в работе {}), rtl_tcp копит очередь",
                    share * 100.0,
                    span.as_secs(),
                    decoding.len()
                );
            }
        }
        qlog::debug!(
            "приёмник: кадров {}, синхр. {}, SNR {:.1} дБ, частота {:+.0} Гц, FIB {} (ошибок {}), принято {} МБ, станций в работе {}",
            st.frames,
            st.synced,
            st.snr_db,
            st.offset_hz,
            ensemble.fibs,
            ensemble.fib_errors,
            bytes >> 20,
            decoding.len()
        );
        if ensemble.complete() && !announced {
            announced = true;
            qlog::info!(
                "ансамбль {:04X} «{}»: станций {}, DAB+ {}",
                ensemble.id.unwrap_or(0),
                ensemble.label.as_deref().unwrap_or("?"),
                ensemble.services.len(),
                ensemble.services.values().filter(|s| s.dab_plus).count()
            );
        }
        let mut g = hub.lock();
        publish(&mut g, &ensemble, &mut decoding, &st);
        // the stations decoded: those with listeners, whose subchannel the FIC told
        decoding.retain(|id, d| {
            let keep = g.senders.get(id).is_some_and(|c| c.listeners() > 0)
                && subchannel_of(&ensemble, *id) == Some(d.sub);
            if !keep {
                qlog::info!(
                    "станция {id:04X}: не декодируется, суперкадров {}, плохих AU {}, RS не исправил {}",
                    d.superframes,
                    d.bad,
                    d.uncorrectable
                );
            }
            keep
        });
        start(&g.senders, &ensemble, &mut decoding);
        // what a station said is of its air: gone with it
        g.hush(|id| decoding.contains_key(id));
        // a station no one listens to: its air goes with it (a listener later gets none
        // that old)
        g.senders.retain(|_, c| c.listeners() > 0);
        let listeners = g.listeners();
        drop(g);
        if listeners > 0 {
            had_listeners = true;
            idle_since = None;
            continue;
        }
        let idle = *idle_since.get_or_insert_with(Instant::now);
        let known = started.elapsed()
            >= if ensemble.complete() {
                SCAN_LEAST
            } else {
                SCAN_FOR
            };
        let linger = if had_listeners {
            hub.settings.linger
        } else {
            Duration::ZERO
        };
        if known && idle.elapsed() >= linger {
            qlog::info!(
                "приёмник: слушателей нет, отключён (сеанс {} с, принято {} МБ)",
                started.elapsed().as_secs(),
                bytes >> 20
            );
            let mut g = hub.lock();
            g.receiver = Receiver::default();
            g.errors.clear();
            g.hush(|_| false);
            return Ok(());
        }
    }
}

/// Decoders for the stations that have listeners and none yet; whether every one has it now.
fn start(
    senders: &HashMap<u32, Channel>,
    ensemble: &Ensemble,
    decoding: &mut HashMap<u32, Decoding>,
) -> bool {
    let mut all = true;
    for (&id, c) in senders {
        if c.listeners() == 0 || decoding.contains_key(&id) {
            continue;
        }
        let sub = subchannel_of(ensemble, id);
        let Some((sub, dec)) = sub.and_then(|s| Some((s, SubchannelDecoder::new(s)?))) else {
            all = false;
            continue;
        };
        qlog::info!(
            "станция {id:04X}: декодируется, подканал {} ({} кбит/с)",
            sub.id,
            sub.bitrate().map_or("?".into(), |b| b.to_string())
        );
        decoding.insert(
            id,
            Decoding {
                sub,
                dec,
                asm: Assembler::new(),
                format: None,
                superframes: 0,
                bad: 0,
                uncorrectable: 0,
                window: Window::default(),
                pad: Pad::new(),
            },
        );
    }
    all
}

/// The ensemble and the receiver's state into the shared state.
fn publish(
    g: &mut Inner,
    e: &Ensemble,
    decoding: &mut HashMap<u32, Decoding>,
    st: &crate::ofdm::Status,
) {
    g.errors = decoding
        .iter_mut()
        .map(|(&id, d)| (id, d.window.tick((d.bad, d.uncorrectable))))
        .collect();
    if e.complete() {
        g.scanned = Some(Instant::now());
    }
    if e.id.is_some() {
        g.ensemble_id = e.id;
    }
    if e.label.is_some() {
        g.ensemble_label.clone_from(&e.label);
    }
    if let Some(c) = e.country() {
        g.country = Some(c);
    }
    let new = g.beside.update(e);
    if !new.is_empty() {
        qlog::info!("в эфире есть то, что radiod не читает: {}", new.join(", "));
    }
    for (id, s) in &e.services {
        let station = g.stations.entry(*id).or_default();
        if s.label.is_some() {
            station.label.clone_from(&s.label);
        }
        station.dab_plus = s.dab_plus;
        station.kbps = subchannel_of(e, *id).and_then(|sub| sub.bitrate());
        if let Some(f) = decoding.get(id).and_then(|d| d.format) {
            station.format = Some(f);
        }
        // each session tells them anew, some seconds after the names: kept meanwhile
        if let Some(l) = e.language(s) {
            station.language = Some(l);
        }
        if s.programme.is_some() {
            station.programme = s.programme;
        }
        if !s.applications.is_empty() {
            for &a in s
                .applications
                .iter()
                .filter(|a| !station.applications.contains(a))
            {
                let name = codes::application(a);
                if name != Some("slideshow") {
                    let name = name.unwrap_or("неизвестное");
                    qlog::info!(
                        "станция {id:04X}: приложение {a:#05x} ({name}), radiod его не читает"
                    );
                }
            }
            station.applications = s.applications.iter().copied().collect();
        }
    }
    // a station gone from a complete ensemble is gone
    if e.complete() {
        g.stations.retain(|id, _| e.services.contains_key(id));
    }
    if st.synced != g.receiver.synced || g.receiver.synced_since.is_none() {
        g.receiver.synced_since = st.synced.then(Instant::now);
    }
    g.receiver.synced = st.synced;
    g.receiver.snr_db = st.snr_db;
    g.receiver.offset_hz = st.offset_hz;
}

/// The clock, for the pictures that come before their time.
fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed())
}

fn subchannel_of(e: &Ensemble, id: u32) -> Option<Subchannel> {
    let s = e.services.get(&id).filter(|s| s.dab_plus)?;
    e.subchannels.get(&s.subchannel?).copied()
}

/// `HE-AAC v2, 48 kHz, стерео` and the like.
pub fn describe(f: &Format) -> String {
    let codec = match (f.sbr, f.ps) {
        (true, true) => "HE-AAC v2",
        (true, false) => "HE-AAC",
        _ => "AAC-LC",
    };
    let channels = if f.stereo || f.ps {
        "стерео"
    } else {
        "моно"
    };
    format!("{codec}, {} кГц, {channels}", f.rate() / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_bars() {
        assert_eq!(level(false, 20.0, None), 0);
        assert_eq!(level(true, 3.0, None), 1);
        assert_eq!(level(true, 5.0, None), 1);
        assert_eq!(level(true, 8.0, None), 2);
        assert_eq!(level(true, 11.0, Some((0, 0))), 3);
        assert_eq!(level(true, 14.5, None), 4);
        assert_eq!(level(true, 17.0, None), 5);
        // an uncorrected RS codeword: at most three; a lost access unit: one
        assert_eq!(level(true, 20.0, Some((0, 2))), 3);
        assert_eq!(level(true, 9.0, Some((0, 2))), 2);
        assert_eq!(level(true, 20.0, Some((1, 0))), 1);
    }

    #[test]
    fn a_picture_outlives_its_text() {
        let mut g = Inner::default();
        let slide = Slide {
            kind: crate::pad::Kind::Png,
            data: Bytes::from_static(b"\x89PNG"),
        };
        let said = |picture| Said {
            text: Some(Text::default()),
            picture,
            left: None,
        };
        g.said.insert(1, said(Some(Picture::of(&slide))));
        g.said.insert(2, said(None));
        g.said.insert(3, said(None));
        g.hush(|&id| id == 3);
        assert!(g.said[&1].text.is_none() && g.said[&1].picture.is_some());
        assert!(!g.said.contains_key(&2) && g.said[&3].text.is_some());
        g.said.get_mut(&1).unwrap().left = Instant::now().checked_sub(KEEP_PICTURE);
        g.hush(|&id| id == 3);
        assert!(!g.said.contains_key(&1));
    }

    #[test]
    fn errors_over_the_window() {
        let mut w = Window::default();
        let mut d = (0u64, 0u64);
        let mut tick = |d| w.tick(d);
        assert_eq!(tick(d), (0, 0));
        d = (2, 1);
        assert_eq!(tick(d), (2, 1));
        for _ in 0..WINDOW - 1 {
            assert_eq!(tick(d), (2, 1));
        }
        // ten ticks later the errors are out of the window
        assert_eq!(tick(d), (0, 0));
    }
}
