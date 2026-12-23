//! Programme-associated data of a DAB+ station: the text and the pictures it sends with its
//! sound (ETSI EN 300 401 §7.4 and TS 102 563 §5.4: PAD in the access units; dynamic label
//! §7.4.5.2; DL Plus — TS 102 980; MOT objects — EN 301 234; the slideshow — TS 101 499).
//!
//! Each access unit may begin with a data stream element: X-PAD (its bytes in reverse) and
//! the two bytes of F-PAD. The X-PAD's subfields are pieces of data groups by application
//! type: the dynamic label's segments, the MOT objects' ones; every group has its CRC, so
//! what a bad reception broke is dropped and comes again with the station's next repeat.
//! What is kept is bounded: one label, one command, [`OBJECTS`] pictures being put together.

use crate::charset;
use crate::tables::crc16_ok;
use bytes::Bytes;
use std::collections::BTreeMap;

/// Pictures put together at once (a station sends one, sometimes the next one between).
const OBJECTS: usize = 3;

/// The largest picture taken: the slideshow's enhanced profile allows 450 KB.
const PICTURE_MAX: usize = 512 * 1024;

/// The longest data group taken (its length has 14 bits).
const GROUP_MAX: usize = (1 << 14) - 1;

/// What a station says now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Text {
    /// The dynamic label, one line.
    pub text: String,
    /// What it names of the piece on the air (DL Plus), and whether one is on the air now
    /// (`None`: the station does not say).
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub running: Option<bool>,
}

/// A picture of the slideshow, whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slide {
    pub kind: Kind,
    pub data: Bytes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
}

impl Kind {
    /// By the picture's own first bytes, whatever its header says.
    fn of(data: &[u8]) -> Option<Kind> {
        if data.starts_with(b"\xff\xd8\xff") {
            Some(Kind::Jpeg)
        } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Kind::Png)
        } else {
            None
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Kind::Jpeg => "image/jpeg",
            Kind::Png => "image/png",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Kind::Jpeg => "jpg",
            Kind::Png => "png",
        }
    }
}

/// What was changed by an access unit, or by the time ([`Pad::tick`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub text: bool,
    pub slide: bool,
}

impl std::ops::BitOrAssign for Changed {
    fn bitor_assign(&mut self, o: Changed) {
        self.text |= o.text;
        self.slide |= o.slide;
    }
}

/// The PAD of one station, access unit by access unit.
#[derive(Default)]
pub struct Pad {
    /// The application of the last subfield and the size of its X-PAD: an X-PAD without a
    /// contents list goes on with it.
    last: Option<(u8, usize)>,
    label: Group,
    object: Group,
    /// The length the next object group will have (the length indicator before it).
    ahead: Option<usize>,
    labels: Label,
    commands: Label,
    /// The label's toggle a DL Plus command belongs to, and the command.
    plus: Option<(bool, Vec<u8>)>,
    current: Option<(bool, Vec<u8>, u8)>,
    objects: Vec<Object>,
    /// The transport id of the last picture that came whole: its repeats are not read.
    shown: Option<u16>,
    text: Option<Text>,
    slide: Option<Slide>,
    /// A picture whose time has not come: when (Unix seconds), and it.
    held: Option<(i64, Slide)>,
    pub stats: Stats,
}

/// Counts for the log and the offline tool.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    /// Access units with PAD; groups of the label and of objects, and those with a bad CRC.
    pub units: u64,
    pub labels: u64,
    pub objects: u64,
    pub bad: u64,
}

/// A data group being put together from its subfields.
#[derive(Default)]
struct Group {
    data: Vec<u8>,
    open: bool,
}

impl Group {
    fn start(&mut self) {
        self.data.clear();
        self.open = true;
    }

    fn push(&mut self, d: &[u8]) {
        if self.open && self.data.len() + d.len() <= GROUP_MAX + 48 {
            self.data.extend_from_slice(d);
        } else {
            self.open = false;
        }
    }

    /// The group once its `len` bytes (with the CRC) are here; it is closed then.
    fn take(&mut self, len: usize) -> Option<Result<&[u8], ()>> {
        if !self.open || self.data.len() < len {
            return None;
        }
        self.open = false;
        let d = &self.data[..len];
        Some(if crc16_ok(d) {
            Ok(&d[..len - 2])
        } else {
            Err(())
        })
    }
}

/// The segments of a label or of a command, of one toggle.
#[derive(Default)]
struct Label {
    toggle: bool,
    charset: u8,
    segments: [Option<Vec<u8>>; 8],
    count: Option<usize>,
}

impl Label {
    /// One more segment; the whole once every one is here.
    fn segment(&mut self, toggle: bool, n: usize, last: bool, d: &[u8]) -> Option<Vec<u8>> {
        // another one: by its toggle, or (a station that forgets it) by its bytes
        let other =
            self.toggle != toggle || self.segments[n].as_deref().is_some_and(|had| had != d);
        if other {
            self.segments = Default::default();
            self.count = None;
        }
        self.toggle = toggle;
        self.segments[n] = Some(d.to_vec());
        if last {
            self.count = Some(n + 1);
        }
        let all = &self.segments[..self.count?];
        all.iter()
            .all(Option::is_some)
            .then(|| all.iter().flatten().flatten().copied().collect())
    }
}

/// A MOT object being put together.
struct Object {
    id: u16,
    header: Parts,
    body: Parts,
}

#[derive(Default)]
struct Parts {
    parts: BTreeMap<u16, Vec<u8>>,
    size: usize,
    count: Option<usize>,
}

impl Parts {
    fn add(&mut self, n: u16, last: bool, d: &[u8]) {
        if self.parts.contains_key(&n) || self.size + d.len() > PICTURE_MAX {
            return;
        }
        self.size += d.len();
        self.parts.insert(n, d.to_vec());
        if last {
            self.count = Some(n as usize + 1);
        }
    }

    fn whole(&self) -> Option<Vec<u8>> {
        let whole = self.count == Some(self.parts.len())
            && self.parts.keys().next_back().map(|&n| n as usize + 1) == self.count;
        whole.then(|| self.parts.values().flatten().copied().collect())
    }
}

/// The lengths a contents indicator names (table 9 of EN 300 401).
const LENGTHS: [usize; 8] = [4, 6, 8, 12, 16, 24, 32, 48];

/// Application types: the length indicator of a data group, the label's start and
/// continuation, a MOT object's.
const LENGTH: u8 = 1;
const LABEL: u8 = 2;
const MOT: u8 = 12;

impl Pad {
    pub fn new() -> Pad {
        Pad::default()
    }

    /// What the station says now; `None`: nothing (yet).
    pub fn text(&self) -> Option<&Text> {
        self.text.as_ref()
    }

    pub fn slide(&self) -> Option<&Slide> {
        self.slide.as_ref()
    }

    /// Shows the picture whose time (`now`, Unix seconds) has come.
    pub fn tick(&mut self, now: i64) -> Changed {
        let mut changed = Changed::default();
        if self.held.as_ref().is_some_and(|(at, _)| *at <= now)
            && let Some((_, slide)) = self.held.take()
        {
            self.show(slide, &mut changed);
        }
        changed
    }

    fn show(&mut self, slide: Slide, changed: &mut Changed) {
        if self.slide.as_ref() != Some(&slide) {
            self.slide = Some(slide);
            changed.slide = true;
        }
    }

    /// Takes an access unit (without its CRC) at `now` (Unix seconds).
    pub fn unit(&mut self, au: &[u8], now: i64) -> Changed {
        let mut changed = Changed::default();
        let Some(pad) = stream_element(au) else {
            return changed;
        };
        let Some((xpad, &[f, l])) = pad.split_last_chunk::<2>() else {
            return changed;
        };
        self.stats.units += 1;
        // an F-PAD of another type says nothing of an X-PAD
        let kind = if f >> 6 == 0 { (f >> 4) & 3 } else { 0 };
        let listed = l & 2 != 0;
        let short = match kind {
            1 => true,
            2 => false,
            _ => {
                self.last = None;
                return changed;
            }
        };
        let mut x: Vec<u8> = xpad.iter().rev().copied().collect();
        if short {
            x.truncate(4);
        }
        let size = x.len();
        let mut rest = &x[..];
        let mut list: [(u8, usize); 4] = [(0, 0); 4];
        let mut n = 0;
        if !listed {
            let Some((app, had)) = self.last else {
                return changed;
            };
            list[0] = (app, had.min(size));
            n = 1;
        } else if short {
            let Some((&ci, r)) = rest.split_first() else {
                return changed;
            };
            rest = r;
            list[0] = (ci & 0x1f, r.len());
            n = 1;
        } else {
            while n < 4 {
                let Some((&ci, r)) = rest.split_first() else {
                    break;
                };
                rest = r;
                if ci & 0x1f == 0 {
                    break;
                }
                // 31: the application's type is in one more byte; none of ours is
                let mut app = ci & 0x1f;
                if app == 31 {
                    let Some((_, r)) = rest.split_first() else {
                        break;
                    };
                    rest = r;
                    app = 0;
                }
                list[n] = (app, LENGTHS[(ci >> 5) as usize]);
                n += 1;
            }
        }
        self.last = None;
        for (i, &(app, len)) in list[..n].iter().enumerate() {
            if len > rest.len() {
                // broken: what it would go on with is not known either
                self.label.open = false;
                self.object.open = false;
                return changed;
            }
            let (d, r) = rest.split_at(len);
            rest = r;
            self.subfield(app, d, now, &mut changed);
            if i + 1 == n {
                let goes_on = if matches!(app, LABEL | MOT) {
                    app + 1
                } else {
                    app
                };
                self.last = Some((goes_on, if short { 4 } else { size }));
            }
        }
        changed
    }

    fn subfield(&mut self, app: u8, d: &[u8], now: i64, changed: &mut Changed) {
        match app {
            LENGTH => {
                self.ahead = d
                    .first_chunk::<4>()
                    .filter(|c| crc16_ok(*c))
                    .map(|c| usize::from(u16::from_be_bytes([c[0], c[1]]) & 0x3fff));
            }
            LABEL | 3 => {
                if app == LABEL {
                    self.label.start();
                }
                self.label.push(d);
                self.label_group(changed);
            }
            MOT | 13 => {
                if app == MOT {
                    self.object.start();
                    if self.ahead.is_none() {
                        self.object.open = false;
                    }
                }
                self.object.push(d);
                let Some(len) = self.ahead.filter(|&l| l > 2) else {
                    return;
                };
                match self.object.take(len) {
                    Some(Ok(g)) => {
                        let g = g.to_vec();
                        self.ahead = None;
                        self.stats.objects += 1;
                        self.object_group(&g, now, changed);
                    }
                    Some(Err(())) => {
                        self.ahead = None;
                        self.stats.bad += 1;
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    /// A segment of the label, or of a command of it, once it is whole.
    fn label_group(&mut self, changed: &mut Changed) {
        let Some(&[a, b]) = self.label.data.first_chunk::<2>() else {
            return;
        };
        let command = a & 0x10 != 0;
        let clear = command && a & 0x0f == 1;
        let plus = command && a & 0x0f == 2;
        let len = match (command, plus) {
            (false, _) => usize::from(a & 0x0f) + 1,
            (true, true) => usize::from(b & 0x0f) + 1,
            _ => 0,
        };
        let d = match self.label.take(2 + len + 2) {
            Some(Ok(d)) => d[2..].to_vec(),
            Some(Err(())) => {
                self.stats.bad += 1;
                return;
            }
            None => return,
        };
        self.stats.labels += 1;
        if clear {
            self.current = None;
            self.labels = Label::default();
            self.retext(changed);
            return;
        }
        if command && !plus {
            return;
        }
        let (toggle, first, last) = (a & 0x80 != 0, a & 0x40 != 0, a & 0x20 != 0);
        let n = if first { 0 } else { usize::from((b >> 4) & 7) };
        if plus {
            // the first bit of its second byte: the toggle of the label it is about
            let link = b & 0x80 != 0;
            if let Some(whole) = self.commands.segment(toggle, n, last, &d) {
                self.plus = Some((link, whole));
                self.retext(changed);
            }
        } else {
            if first {
                self.labels.charset = b >> 4;
            }
            if let Some(whole) = self.labels.segment(toggle, n, last, &d) {
                self.current = Some((toggle, whole, self.labels.charset));
                self.retext(changed);
            }
        }
    }

    /// The text of the label and the command here now.
    fn retext(&mut self, changed: &mut Changed) {
        let text = self.current.as_ref().and_then(|(toggle, raw, set)| {
            let all = charset::text(raw, *set);
            let mut t = Text {
                text: line(&all),
                ..Text::default()
            };
            if let Some((link, c)) = &self.plus
                && link == toggle
            {
                tags(c, &all, &mut t);
            }
            (!t.text.is_empty()).then_some(t)
        });
        if text != self.text {
            self.text = text;
            changed.text = true;
        }
    }

    /// A MSC data group with a piece of a MOT object (EN 300 401 §5.3.3).
    fn object_group(&mut self, g: &[u8], now: i64, changed: &mut Changed) {
        let Some((head, mut d)) = g.split_first_chunk::<2>() else {
            return;
        };
        let (extended, segmented, access) = (
            head[0] & 0x80 != 0,
            head[0] & 0x20 != 0,
            head[0] & 0x10 != 0,
        );
        let kind = head[0] & 0x0f;
        let mut skip = |n: usize| -> Option<&[u8]> {
            let (a, b) = d.split_at_checked(n)?;
            d = b;
            Some(a)
        };
        if extended && skip(2).is_none() {
            return;
        }
        if !segmented || !access {
            return;
        }
        let Some(&[a, b]) = skip(2).and_then(|s| s.first_chunk::<2>()) else {
            return;
        };
        let (last, n) = (a & 0x80 != 0, u16::from_be_bytes([a & 0x7f, b]));
        let Some(&[user]) = skip(1).and_then(|s| s.first_chunk::<1>()) else {
            return;
        };
        if user & 0x10 == 0 {
            return;
        }
        let Some(&[i, j]) = skip(usize::from(user & 0x0f)).and_then(|s| s.first_chunk::<2>())
        else {
            return;
        };
        let id = u16::from_be_bytes([i, j]);
        // the segment's own header: how many times it comes, its size
        let Some(&[a, b]) = skip(2).and_then(|s| s.first_chunk::<2>()) else {
            return;
        };
        let size = usize::from(u16::from_be_bytes([a & 0x1f, b]));
        let Some(d) = d.get(..size) else {
            return;
        };
        if self.shown == Some(id) {
            return;
        }
        let at = match self.objects.iter().position(|o| o.id == id) {
            Some(at) => at,
            None => {
                if self.objects.len() == OBJECTS {
                    self.objects.remove(0);
                }
                self.objects.push(Object {
                    id,
                    header: Parts::default(),
                    body: Parts::default(),
                });
                self.objects.len() - 1
            }
        };
        let o = &mut self.objects[at];
        match kind {
            3 => o.header.add(n, last, d),
            4 => o.body.add(n, last, d),
            _ => return,
        }
        let (Some(header), Some(body)) = (o.header.whole(), o.body.whole()) else {
            return;
        };
        self.objects.remove(at);
        // its body's size (28 bits) opens the header
        let told = header
            .first_chunk::<4>()
            .map(|h| (u32::from_be_bytes(*h) >> 4) as usize);
        let Some(kind) = Kind::of(&body).filter(|_| told == Some(body.len())) else {
            return;
        };
        self.shown = Some(id);
        let slide = Slide {
            kind,
            data: Bytes::from(body),
        };
        // «now», a time gone by (joined late, or the station's clock is behind) and none at
        // all: at once
        match trigger(&header).filter(|&at| at > now) {
            Some(at) => self.held = Some((at, slide)),
            None => {
                self.held = None;
                self.show(slide, changed);
            }
        }
    }
}

/// The PAD of an access unit: the bytes of the data stream element it begins with.
fn stream_element(au: &[u8]) -> Option<&[u8]> {
    let (&[head, count], d) = au.split_first_chunk::<2>()?;
    if head >> 5 != 4 {
        return None;
    }
    if count == 255 {
        let (&more, d) = d.split_first()?;
        d.get(..255 + usize::from(more))
    } else {
        d.get(..usize::from(count))
    }
}

/// When the picture of this MOT header is to be shown (TriggerTime, parameter 5; Unix
/// seconds); `None`: now, or not said.
fn trigger(header: &[u8]) -> Option<i64> {
    // the core, 7 bytes; then parameters: a byte with the kind of its length (2 bits) and
    // its number, for kind 3 the length itself (7 or 15 bits), the data
    let mut d = header.get(7..)?;
    loop {
        let (&head, r) = d.split_first()?;
        d = r;
        let len = match head >> 6 {
            0 => 0,
            1 => 1,
            2 => 4,
            _ => {
                let (&l, r) = d.split_first()?;
                d = r;
                if l & 0x80 == 0 {
                    usize::from(l)
                } else {
                    let (&m, r) = d.split_first()?;
                    d = r;
                    usize::from(l & 0x7f) << 8 | usize::from(m)
                }
            }
        };
        let (data, r) = d.split_at_checked(len)?;
        d = r;
        if head & 0x3f != 5 {
            continue;
        }
        // valid (1 bit), modified Julian date (17), reserved (2), the long form (1), hours
        // (5), minutes (6); the long form: seconds (6), milliseconds (10)
        let t = u32::from_be_bytes(*data.first_chunk::<4>()?);
        if t >> 31 == 0 {
            return None;
        }
        let days = i64::from(t >> 14 & 0x1_ffff) - 40_587;
        let seconds = if t >> 11 & 1 == 1 {
            i64::from(data.get(4)? >> 2)
        } else {
            0
        };
        return Some(
            days * 86_400 + i64::from(t >> 6 & 0x1f) * 3600 + i64::from(t & 0x3f) * 60 + seconds,
        );
    }
}

/// What a DL Plus command names in the label's text: pieces of it by their place.
fn tags(c: &[u8], text: &str, t: &mut Text) {
    let Some((&head, d)) = c.split_first() else {
        return;
    };
    // command 0: tags; the item's running bit, how many tags
    if head >> 4 != 0 {
        return;
    }
    t.running = Some(head & 0x04 != 0);
    for tag in d.as_chunks::<3>().0.iter().take(usize::from(head & 3) + 1) {
        let (kind, start, len) = (
            tag[0] & 0x7f,
            usize::from(tag[1] & 0x7f),
            usize::from(tag[2] & 0x7f) + 1,
        );
        let to = match kind {
            1 => &mut t.title,
            2 => &mut t.album,
            4 => &mut t.artist,
            _ => continue,
        };
        let part = line(&text.chars().skip(start).take(len).collect::<String>());
        *to = (!part.is_empty()).then_some(part);
    }
}

/// One line: its control characters are places to break it at, spaces run together, a
/// letter sent as two (й as и and a breve) made one.
fn line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_whitespace() || c == '\u{b}' {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else if let Some(one) = out.chars().next_back().and_then(|b| composed(b, c)) {
            out.pop();
            out.push(one);
        } else if !c.is_control() && c != '\u{ad}' {
            out.push(c);
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// The Cyrillic letters Unicode has whole and stations send in two (a file name's text from
/// a Mac).
fn composed(base: char, mark: char) -> Option<char> {
    Some(match (base, mark) {
        ('и', '\u{306}') => 'й',
        ('И', '\u{306}') => 'Й',
        ('у', '\u{306}') => 'ў',
        ('У', '\u{306}') => 'Ў',
        ('і', '\u{308}') => 'ї',
        ('І', '\u{308}') => 'Ї',
        ('е', '\u{308}') => 'ё',
        ('Е', '\u{308}') => 'Ё',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::crc16;

    fn crc(mut d: Vec<u8>) -> Vec<u8> {
        let c = !crc16(&d);
        d.extend_from_slice(&c.to_be_bytes());
        d
    }

    /// An access unit with this X-PAD (in its reading order) before some sound.
    fn unit(x: &[u8], f: u8, listed: bool) -> Vec<u8> {
        let mut au = vec![0x80, x.len() as u8 + 2];
        au.extend(x.iter().rev());
        au.extend([f, if listed { 2 } else { 0 }]);
        au.extend([0x21, 0x10, 0x04]);
        au
    }

    /// The access units a data group goes in: variable X-PAD, subfields of `len` (one of
    /// [`LENGTHS`]), one a unit; `ahead`: a length indicator before it.
    fn units(group: &[u8], app: u8, len: usize, ahead: bool) -> Vec<Vec<u8>> {
        let size = LENGTHS.iter().position(|&l| l == len).unwrap() as u8;
        let mut out = Vec::new();
        for (i, p) in group.chunks(len).enumerate() {
            let mut x = Vec::new();
            if i == 0 && ahead {
                x.push(LENGTH);
            }
            x.extend([size << 5 | if i == 0 { app } else { app + 1 }, 0]);
            if i == 0 && ahead {
                x.extend(crc((group.len() as u16).to_be_bytes().to_vec()));
            }
            x.extend(p);
            x.resize(x.len() + len - p.len(), 0);
            out.push(unit(&x, 0x20, true));
        }
        out
    }

    /// The segments of a label.
    fn label(text: &[u8], set: u8, toggle: bool) -> Vec<Vec<u8>> {
        let all: Vec<_> = text.chunks(16).collect();
        let segment = |(i, s): (usize, &&[u8])| {
            let a = u8::from(toggle) << 7
                | u8::from(i == 0) << 6
                | u8::from(i + 1 == all.len()) << 5
                | (s.len() - 1) as u8;
            let b = if i == 0 { set << 4 } else { (i as u8) << 4 };
            crc([&[a, b][..], s].concat())
        };
        all.iter().enumerate().map(segment).collect()
    }

    fn command(body: &[u8], link: bool) -> Vec<u8> {
        crc([
            &[0x72, u8::from(link) << 7 | (body.len() - 1) as u8][..],
            body,
        ]
        .concat())
    }

    fn feed(p: &mut Pad, units: impl IntoIterator<Item = Vec<u8>>) -> usize {
        let one = |u: Vec<u8>| usize::from(p.unit(&u, 1_000).text);
        units.into_iter().map(one).sum()
    }

    fn says(p: &Pad) -> &str {
        p.text().map_or("", |t| &t.text)
    }

    #[test]
    fn a_label_in_segments_with_what_it_names() {
        let mut p = Pad::new();
        // й in two parts, as this text's station sends it
        let text = "Океан Ельзи - Обіи\u{306}ми  ".as_bytes();
        for g in label(text, 15, true) {
            feed(&mut p, units(&g, LABEL, 6, false));
        }
        assert_eq!(says(&p), "Океан Ельзи - Обійми");
        // the artist: 11 characters from 0; the title: 7 from 14, as sent
        let tags = [0x05, 4, 0, 10, 1, 14, 6];
        feed(&mut p, units(&command(&tags, true), LABEL, 24, false));
        let t = p.text().unwrap();
        assert_eq!(t.artist.as_deref(), Some("Океан Ельзи"));
        assert_eq!(t.title.as_deref(), Some("Обійми"));
        assert_eq!(t.running, Some(true));
        // the next label is not what that command was about
        for g in label("Новини".as_bytes(), 15, false) {
            assert_eq!(feed(&mut p, units(&g, LABEL, 24, false)), 1);
        }
        assert_eq!(
            p.text(),
            Some(&Text {
                text: "Новини".into(),
                ..Text::default()
            })
        );
        // the same again: nothing new; cleared: nothing said
        for g in label("Новини".as_bytes(), 15, false) {
            assert_eq!(feed(&mut p, units(&g, LABEL, 24, false)), 0);
        }
        feed(&mut p, units(&crc(vec![0x71, 0]), LABEL, 4, false));
        assert_eq!(p.text(), None);
    }

    #[test]
    fn short_xpad_goes_on_without_a_list() {
        let mut p = Pad::new();
        for g in label(b"Hello, \x99\x8d", 0, false) {
            // the first with its contents indicator, three bytes of data; then four a time
            let mut x = vec![LABEL];
            x.extend(&g[..3]);
            feed(&mut p, [unit(&x, 0x10, true)]);
            for c in g[3..].chunks(4) {
                let mut c = c.to_vec();
                c.resize(4, 0);
                feed(&mut p, [unit(&c, 0x10, false)]);
            }
        }
        assert_eq!(says(&p), "Hello, üß");
    }

    #[test]
    fn a_letter_in_two_parts_is_one() {
        assert_eq!(
            line(" Соловіи\u{306}\n і \u{b}\u{1f}Ірина "),
            "Соловій і Ірина"
        );
        assert_eq!(charset::text(&[0x04, 0x19, 0, b'a'], 6), "Йa");
    }

    /// The groups of a picture: its header with `params`, its body in pieces.
    fn picture(id: u16, body: &[u8], params: &[u8]) -> Vec<Vec<u8>> {
        let size = ((body.len() as u64) << 28 | (7 + params.len() as u64) << 15 | 2 << 9 | 3)
            .to_be_bytes();
        let header = [&size[1..], params].concat();
        let group = |kind: u8, n: usize, last: bool, d: &[u8]| {
            let mut g = vec![0x70 | kind, 0];
            g.extend((u16::from(last) << 15 | n as u16).to_be_bytes());
            g.push(0x12);
            g.extend(id.to_be_bytes());
            g.extend((d.len() as u16).to_be_bytes());
            g.extend(d);
            crc(g)
        };
        let parts = body.chunks(100);
        let count = parts.len();
        [group(3, 0, true, &header)]
            .into_iter()
            .chain(
                parts
                    .enumerate()
                    .map(|(i, d)| group(4, i, i + 1 == count, d)),
            )
            .collect()
    }

    fn png(n: u8) -> Vec<u8> {
        let mut d = b"\x89PNG\r\n\x1a\n".to_vec();
        d.extend((0..700u32).map(|i| (i as u8).wrapping_mul(n)));
        d
    }

    #[test]
    fn a_picture_whatever_is_lost() {
        let mut p = Pad::new();
        let groups = picture(7, &png(3), &[0x85, 0, 0, 0, 0]);
        // the first round loses every third group (a unit broken), the second gives it
        let mut shown = 0;
        for round in 0..3 {
            for (i, g) in groups.iter().enumerate() {
                for (k, mut u) in units(g, MOT, 48, true).into_iter().enumerate() {
                    if round == 0 && i % 3 == 1 && k == 0 {
                        u[20] ^= 0x55;
                    }
                    shown += usize::from(p.unit(&u, 1_000).slide);
                }
            }
            assert_eq!(shown, usize::from(round > 0));
        }
        let s = p.slide().unwrap();
        assert_eq!((s.kind, &s.data[..]), (Kind::Png, &png(3)[..]));
        assert!(p.stats.bad > 0);
        // not a picture: not taken
        for g in picture(8, b"<svg onload=alert(1)>", &[]) {
            for u in units(&g, MOT, 48, true) {
                assert!(!p.unit(&u, 1_000).slide);
            }
        }
    }

    #[test]
    fn a_picture_waits_for_its_time() {
        // 2026-12-23 08:00:30 UTC
        let at = 1_798_012_830;
        let days = at / 86_400 + 40_587;
        let t = (1u64 << 31 | (days as u64) << 14 | 1 << 11 | 8 << 6) << 16 | 30 << 10;
        let params = [&[0xc5, 6][..], &t.to_be_bytes()[2..]].concat();
        let mut p = Pad::new();
        for g in picture(1, &png(5), &params) {
            for u in units(&g, MOT, 48, true) {
                assert_eq!(p.unit(&u, at - 5), Changed::default());
            }
        }
        assert_eq!(p.tick(at - 1), Changed::default());
        assert!(p.tick(at).slide);
        assert!(!p.tick(at + 1).slide);
    }

    #[test]
    fn garbage_is_only_garbage() {
        let mut x = 0x9e37_79b9u32;
        let mut p = Pad::new();
        for _ in 0..200_000 {
            let mut next = || {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x
            };
            let n = next() as usize % 80;
            let mut u: Vec<u8> = (0..n).map(|_| next() as u8).collect();
            if n > 2 {
                u[0] = 0x80;
                u[1] = (next() as usize % (n + 2)) as u8;
            }
            p.unit(&u, 0);
        }
        assert!(p.objects.len() <= OBJECTS);
    }
}
