//! The fast information channel: its soft bits → FIBs (depuncturing, Viterbi, energy
//! dispersal, CRC), and the FIGs that describe the ensemble: its name and country, the
//! services with their labels, languages, programme types and applications, the subchannels
//! and their protection. Every kind of group on the air is counted, those not read too.

use crate::charset;
use crate::codes;
use crate::tables::{self, FIC_BLOCKS, FIC_SYMBOLS, SYMBOL_BITS};
use crate::viterbi::Viterbi;
use std::collections::{BTreeMap, BTreeSet};

/// A subchannel of the MSC (FIG 0/1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subchannel {
    pub id: u8,
    /// Its start and size in capacity units.
    pub start: u16,
    pub size: u16,
    pub protection: Protection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Equal error protection: profile A (false) or B (true), level 1..=4.
    Eep { b: bool, level: u8 },
    /// Unequal error protection: the index of table 8.
    Uep { index: u8 },
}

impl Subchannel {
    /// The bit rate (kbit/s), where the protection says it.
    pub fn bitrate(&self) -> Option<u32> {
        let size = self.size as u32;
        match self.protection {
            Protection::Eep { b: false, level } => {
                let per = [12, 8, 6, 4][level as usize - 1];
                size.is_multiple_of(per).then(|| size / per * 8)
            }
            Protection::Eep { b: true, level } => {
                let per = [27, 21, 18, 15][level as usize - 1];
                size.is_multiple_of(per).then(|| size / per * 32)
            }
            Protection::Uep { .. } => None,
        }
    }
}

/// A service and its audio component (FIG 0/2, 1/1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Service {
    pub id: u32,
    pub label: Option<String>,
    /// The primary audio component's subchannel, and whether it is DAB+ (ASCTy 63).
    pub subchannel: Option<u8>,
    pub dab_plus: bool,
    /// Its programme type (FIG 0/17) and the language told with it.
    pub programme: Option<u8>,
    pub language: Option<u8>,
    /// The applications beside its sound (FIG 0/13): the slideshow and the like.
    pub applications: BTreeSet<u16>,
}

/// Applications of one service kept: six per component is the most FIG 0/13 can say.
const APPLICATIONS: usize = 16;

/// A kind of group: its type and extension; `data` — the P/D flag of FIG 0 (it is about data
/// services); `other` — the OE flag (about another ensemble).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Kind {
    pub fig: u8,
    pub extension: u8,
    pub data: bool,
    pub other: bool,
}

impl Kind {
    /// What it tells, and whether that is read. What is read is read of this ensemble's
    /// audio services only.
    pub fn what(&self) -> (&'static str, bool) {
        let (name, read) = codes::group(self.fig, self.extension);
        (name, read && !self.other && !self.data)
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.fig, self.extension)?;
        if self.data {
            f.write_str(" P/D=1")?;
        }
        if self.other {
            f.write_str(" OE=1")?;
        }
        Ok(())
    }
}

/// Fewer groups of a kind than this are taken for noise: a broken block passes its CRC once
/// in 65536.
const HEARD: u32 = 3;

/// What the FIC has told so far.
#[derive(Clone, Debug, Default)]
pub struct Ensemble {
    pub id: Option<u16>,
    pub label: Option<String>,
    /// Its extended country code (FIG 0/9).
    pub ecc: Option<u8>,
    /// The audio services.
    pub services: BTreeMap<u32, Service>,
    /// The services without sound: data ones (a 32-bit id or no audio component).
    pub data_services: BTreeSet<u32>,
    pub subchannels: BTreeMap<u8, Subchannel>,
    /// The language of what a subchannel carries (FIG 0/5).
    pub languages: BTreeMap<u8, u8>,
    /// How many groups of each kind came.
    pub groups: BTreeMap<Kind, u32>,
    /// FIBs decoded and how many failed their CRC.
    pub fibs: u64,
    pub fib_errors: u64,
}

impl Ensemble {
    pub fn country(&self) -> Option<&'static str> {
        codes::country(self.ecc?, self.id?)
    }

    /// The language of a service: its sound's, else the one told with its programme type.
    pub fn language(&self, s: &Service) -> Option<&'static str> {
        s.subchannel
            .and_then(|id| self.languages.get(&id))
            .and_then(|&c| codes::language(c))
            .or_else(|| codes::language(s.language?))
    }

    /// The kinds of groups on the air.
    pub fn heard(&self) -> impl Iterator<Item = (Kind, u32)> {
        self.groups
            .iter()
            .filter(|&(_, &n)| n >= HEARD)
            .map(|(&k, &n)| (k, n))
    }

    /// The subchannels no audio service has: something else is sent there.
    pub fn other_subchannels(&self) -> impl Iterator<Item = &Subchannel> {
        self.subchannels
            .values()
            .filter(|c| !self.services.values().any(|s| s.subchannel == Some(c.id)))
    }

    /// Every audio service has a label and a known subchannel.
    pub fn complete(&self) -> bool {
        self.label.is_some()
            && !self.services.is_empty()
            && self.services.values().all(|s| {
                s.label.is_some()
                    && s.subchannel
                        .is_some_and(|id| self.subchannels.contains_key(&id))
            })
    }
}

pub struct Fic {
    mask: Vec<bool>,
    prbs: Vec<u8>,
    viterbi: Viterbi,
    soft: Vec<i8>,
    bits: Vec<u8>,
}

impl Default for Fic {
    fn default() -> Self {
        Fic::new()
    }
}

impl Fic {
    pub fn new() -> Fic {
        let mask = tables::puncturing(&[(21, 16), (3, 15)]);
        Fic {
            prbs: tables::prbs(768),
            mask,
            viterbi: Viterbi::new(),
            soft: Vec::new(),
            bits: Vec::new(),
        }
    }

    /// Decodes one frame's FIC soft bits into `ensemble`.
    pub fn frame(&mut self, soft: &[i8], ensemble: &mut Ensemble) {
        debug_assert_eq!(soft.len(), FIC_SYMBOLS * SYMBOL_BITS);
        let block = soft.len() / FIC_BLOCKS;
        for b in soft.chunks_exact(block) {
            self.soft.clear();
            let mut it = b.iter();
            for &sent in &self.mask {
                self.soft
                    .push(if sent { *it.next().unwrap_or(&0) } else { 0 });
            }
            self.bits.clear();
            self.viterbi.decode(&self.soft, &mut self.bits);
            let mut bytes = [0u8; 96];
            for (i, (&bit, &p)) in self.bits.iter().zip(&self.prbs).enumerate() {
                bytes[i / 8] |= (bit ^ p) << (7 - i % 8);
            }
            for fib in bytes.as_chunks::<32>().0 {
                ensemble.fibs += 1;
                if tables::crc16_ok(fib) {
                    figs(&fib[..30], ensemble);
                } else {
                    ensemble.fib_errors += 1;
                }
            }
        }
    }
}

/// The FIGs of one FIB's 30 data bytes.
fn figs(mut data: &[u8], e: &mut Ensemble) {
    while let Some((&head, rest)) = data.split_first() {
        if head == 0xff {
            return;
        }
        let kind = head >> 5;
        let len = (head & 0x1f) as usize;
        if len > rest.len() {
            return;
        }
        let body = &rest[..len];
        if let Some(&first) = body.first() {
            let zero = kind == 0;
            let n = e
                .groups
                .entry(Kind {
                    fig: kind,
                    extension: first & if zero { 0x1f } else { 7 },
                    data: zero && first & 0x20 != 0,
                    other: first & if zero { 0x40 } else { 0x08 } != 0,
                })
                .or_default();
            *n = n.saturating_add(1);
        }
        match kind {
            0 => fig0(body, e),
            1 => fig1(body, e),
            _ => {}
        }
        data = &rest[len..];
    }
}

fn fig0(body: &[u8], e: &mut Ensemble) {
    let Some((&head, d)) = body.split_first() else {
        return;
    };
    let pd = head & 0x20 != 0;
    // another ensemble's; the configuration to come (what else C/N means is not read)
    let (other, next) = (head & 0x40 != 0, head & 0x80 != 0);
    if other || next && head & 0x1f <= 2 {
        return;
    }
    match head & 0x1f {
        0 if d.len() >= 2 => e.id = Some(u16::from_be_bytes([d[0], d[1]])),
        1 => {
            let mut d = d;
            while d.len() >= 3 {
                let id = d[0] >> 2;
                let start = (((d[0] & 3) as u16) << 8) | d[1] as u16;
                let long = d[2] & 0x80 != 0;
                if long {
                    if d.len() < 4 {
                        return;
                    }
                    let option = (d[2] >> 4) & 7;
                    let level = ((d[2] >> 2) & 3) + 1;
                    let size = (((d[2] & 3) as u16) << 8) | d[3] as u16;
                    if option <= 1 {
                        let protection = Protection::Eep {
                            b: option == 1,
                            level,
                        };
                        e.subchannels.insert(
                            id,
                            Subchannel {
                                id,
                                start,
                                size,
                                protection,
                            },
                        );
                    }
                    d = &d[4..];
                } else {
                    let index = d[2] & 0x3f;
                    let size = UEP_SIZES.get(index as usize).copied().unwrap_or(0);
                    e.subchannels.insert(
                        id,
                        Subchannel {
                            id,
                            start,
                            size,
                            protection: Protection::Uep { index },
                        },
                    );
                    d = &d[3..];
                }
            }
        }
        2 => {
            let mut d = d;
            let id_len = if pd { 4 } else { 2 };
            while d.len() > id_len {
                let id = d[..id_len].iter().fold(0u32, |a, &b| (a << 8) | b as u32);
                let count = (d[id_len] & 0x0f) as usize;
                let comps = &d[id_len + 1..];
                if comps.len() < 2 * count {
                    return;
                }
                // stream audio: TMId 0
                if !comps[..2 * count].iter().step_by(2).any(|c| c >> 6 == 0) {
                    e.data_services.insert(id);
                    d = &comps[2 * count..];
                    continue;
                }
                let service = e.services.entry(id).or_insert_with(|| Service {
                    id,
                    ..Service::default()
                });
                for c in comps[..2 * count].as_chunks::<2>().0 {
                    let tmid = c[0] >> 6;
                    let primary = c[1] & 0x02 != 0;
                    if tmid == 0 && (primary || service.subchannel.is_none()) {
                        service.dab_plus = c[0] & 0x3f == 63;
                        service.subchannel = Some(c[1] >> 2);
                    }
                }
                d = &comps[2 * count..];
            }
        }
        5 => {
            let mut d = d;
            while let [first, rest @ ..] = d {
                // the long form names a component by its number: only packet mode ones have it
                let used = if first & 0x80 != 0 { 2 } else { 1 };
                let Some(&code) = rest.get(used - 1) else {
                    return;
                };
                if first & 0xc0 == 0 {
                    e.languages.insert(first & 0x3f, code);
                }
                d = &rest[used..];
            }
        }
        // two bytes, then maybe a list of services of other countries
        9 if d.len() >= 2 => e.ecc = Some(d[1]),
        13 => {
            let mut d = d;
            let id_len = if pd { 4 } else { 2 };
            while d.len() > id_len {
                let id = d[..id_len].iter().fold(0u32, |a, &b| (a << 8) | b as u32);
                let count = d[id_len] & 0x0f;
                d = &d[id_len + 1..];
                for _ in 0..count {
                    let [a, b, rest @ ..] = d else { return };
                    let len = usize::from(b & 0x1f);
                    if rest.len() < len {
                        return;
                    }
                    let kind = u16::from(*a) << 3 | u16::from(b >> 5);
                    // of a service known already: 0/2 comes ten times as often
                    if let Some(s) = e.services.get_mut(&id)
                        && s.applications.len() < APPLICATIONS
                    {
                        s.applications.insert(kind);
                    }
                    d = &rest[len..];
                }
            }
        }
        17 => {
            let mut d = d;
            while let [a, b, flags, rest @ ..] = d {
                let id = u32::from(u16::from_be_bytes([*a, *b]));
                let (language, rest) = if flags & 0x20 != 0 {
                    let Some((&l, rest)) = rest.split_first() else {
                        return;
                    };
                    (Some(l), rest)
                } else {
                    (None, rest)
                };
                let Some((&code, rest)) = rest.split_first() else {
                    return;
                };
                if let Some(s) = e.services.get_mut(&id) {
                    s.programme = Some(code & 0x1f);
                    s.language = language.or(s.language);
                }
                // the complementary code
                d = rest
                    .get(usize::from(flags & 0x10 != 0)..)
                    .unwrap_or_default();
            }
        }
        _ => {}
    }
}

fn fig1(body: &[u8], e: &mut Ensemble) {
    let Some((&head, d)) = body.split_first() else {
        return;
    };
    let charset = head >> 4;
    if head & 0x08 != 0 {
        return; // another ensemble's
    }
    match head & 7 {
        0 if d.len() >= 18 => e.label = Some(label(&d[2..18], charset)),
        1 if d.len() >= 18 => {
            let id = u16::from_be_bytes([d[0], d[1]]) as u32;
            // of a service known already: a label alone is no service with a sound
            if let Some(s) = e.services.get_mut(&id) {
                s.label = Some(label(&d[2..18], charset));
            }
        }
        _ => {}
    }
}

/// A 16-character label; control bytes (stations pad with NULs) dropped.
fn label(bytes: &[u8], charset: u8) -> String {
    // only the printable: a byte below 0x20 is padding here, not a letter of the set's
    let bytes: Vec<u8> = if charset == 0 {
        bytes.iter().copied().filter(|&b| b >= 0x20).collect()
    } else {
        bytes.to_vec()
    };
    let text = charset::text(&bytes, charset);
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    text.trim_end().to_string()
}

/// Sizes (CUs) of the UEP table's 64 entries (table 8).
const UEP_SIZES: [u16; 64] = [
    16, 21, 24, 29, 35, 24, 29, 35, 42, 52, 29, 35, 42, 52, 32, 42, 48, 58, 70, 40, 52, 58, 70, 84,
    48, 58, 70, 84, 104, 58, 70, 84, 104, 64, 84, 96, 116, 140, 80, 104, 116, 140, 168, 96, 116,
    140, 168, 208, 116, 140, 168, 208, 232, 128, 168, 192, 232, 280, 160, 208, 280, 192, 280, 416,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Groups as they came off the air (a real ensemble, 20.12.2026).
    const REAL: [&str; 9] = [
        "0500620002b0",
        "050104f08830",
        "15026001013f026007013f1e6008013f226009013f26",
        "0b026011013f5e6006013f06",
        "0d05004907490849094917490149",
        "040904e401",
        "080d60060100420c3c",
        "0b116011a049006006a0491a",
        "35016006544552454e2028666d29000000000000fd80",
    ];

    fn real() -> Ensemble {
        let mut e = Ensemble::default();
        for _ in 0..HEARD {
            for g in REAL {
                figs(&bytes(g), &mut e);
            }
        }
        e
    }

    #[test]
    fn what_the_air_says() {
        let e = real();
        assert_eq!(
            (e.id, e.ecc, e.country()),
            (Some(0x6200), Some(0xe4), Some("UA"))
        );
        assert_eq!(e.services.len(), 6);
        let teren = &e.services[&0x6006];
        assert_eq!(teren.label.as_deref(), Some("TEREN (fm)"));
        assert_eq!(
            teren.programme.and_then(codes::programme),
            Some("National Music")
        );
        assert_eq!(Vec::from_iter(teren.applications.iter().copied()), [2]);
        assert_eq!(e.services[&0x6011].programme, Some(0));
        assert!(e.services.values().all(|s| e.language(s) == Some("uk")));
        assert!(e.data_services.is_empty());
        assert_eq!(e.other_subchannels().count(), 0);
        assert!(
            e.heard().all(|(k, _)| k.what().1),
            "every kind of it is read"
        );
        assert_eq!(e.heard().count(), 9 - 1, "0/2 comes in two groups");
    }

    #[test]
    fn data_on_the_air_is_seen_and_harms_nothing() {
        let mut groups = real();
        let before = groups.services.clone();
        for _ in 0..HEARD {
            // a data service (P/D = 1): a 32-bit id, one packet mode component
            figs(
                &[0x08, 0x22, 0xe4, 0x10, 0x00, 0x01, 0x01, 0xc0, 0x12],
                &mut groups,
            );
            // a 16-bit one with nothing but stream data in subchannel 9 … and that subchannel
            figs(&[0x06, 0x02, 0x60, 0x20, 0x01, 0x40, 0x26], &mut groups);
            figs(&[0x05, 0x01, 0x79, 0x20, 0x88, 0x30], &mut groups);
            // its label, announcements, another ensemble's services
            figs(
                &[
                    0x35, 0x01, 0x60, 0x20, 0x44, 0x41, 0x54, 0x41, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                    0, 0, 0xf0, 0,
                ],
                &mut groups,
            );
            figs(&[0x05, 0x12, 0x60, 0x06, 0x00, 0x02], &mut groups);
            figs(&[0x06, 0x42, 0x70, 0x01, 0x01, 0x3f, 0x02], &mut groups);
            // the services of the configuration to come
            figs(&[0x06, 0x82, 0x60, 0x33, 0x01, 0x3f, 0x02], &mut groups);
        }
        assert_eq!(groups.services, before);
        assert_eq!(
            Vec::from_iter(groups.data_services.iter().copied()),
            [0x6020, 0xe410_0001]
        );
        assert_eq!(
            Vec::from_iter(groups.other_subchannels().map(|c| c.id)),
            [30]
        );
        let new: Vec<_> = groups
            .heard()
            .filter(|(k, _)| !k.what().1)
            .map(|(k, _)| k.to_string())
            .collect();
        assert_eq!(new, ["0/2 OE=1", "0/2 P/D=1", "0/18"]);
    }

    #[test]
    fn cut_groups_are_no_trouble() {
        // every prefix of every group, its length byte as it was and as it is
        for g in REAL {
            let b = bytes(g);
            for n in 0..b.len() {
                figs(&b[..n], &mut Ensemble::default());
                if n > 0 {
                    let mut cut = b[..n].to_vec();
                    cut[0] = cut[0] & 0xe0 | (n as u8 - 1);
                    figs(&cut, &mut Ensemble::default());
                }
            }
        }
        // and noise
        let mut x = 1u32;
        let mut e = Ensemble::default();
        for _ in 0..200_000 {
            let fib: [u8; 30] = std::array::from_fn(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            });
            figs(&fib, &mut e);
        }
        assert!(e.groups.len() <= 8 * 64 && e.languages.len() <= 64);
    }
}
