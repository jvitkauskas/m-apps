// SPDX-License-Identifier: MIT
//! The list on the screen, stations or countries or genres, and the reader of what radio-browser.info answers: JSON,
//! a byte at a time, of which only what's shown and played is kept.
use crate::http::Text;
use crate::words::Line;

const POOL: usize = 6144;
const MOST: usize = 256;
/// The longest address kept in a list: one in 200 is longer, and is left out.
pub const ADDRESS: usize = 255;
const NAME: usize = 40;
const PLACE: usize = 24;
/// How many stations are asked for at a time.
pub const ASKED: u32 = 60;

pub struct Item<'a> {
    pub name: &'a [u8],
    /// A station's address; a country's code; a genre's tag.
    pub url: &'a [u8],
    /// A station's country.
    pub place: &'a [u8],
    pub kbps: u32,
}

/// The items one after the other: the lengths of the name, the address and the country, kbps / 8, then the three.
pub struct List {
    pool: [u8; POOL],
    used: usize,
    at: [u16; MOST],
    pub count: usize,
    /// There are more stations, from this one on.
    pub more: Option<u32>,
}

impl List {
    pub const fn new() -> List {
        List { pool: [0; POOL], used: 0, at: [0; MOST], count: 0, more: None }
    }

    pub fn clear(&mut self) {
        (self.used, self.count, self.more) = (0, 0, None);
    }

    /// False if there's no room.
    pub fn add(&mut self, i: &Item) -> bool {
        let name = &i.name[..i.name.len().min(NAME)];
        let place = &i.place[..i.place.len().min(PLACE)];
        let n = 4 + name.len() + i.url.len() + place.len();
        if self.count == MOST || self.used + n > POOL || i.url.len() > ADDRESS {
            return false;
        }
        self.at[self.count] = self.used as u16;
        let head = [name.len() as u8, i.url.len() as u8, place.len() as u8, (i.kbps / 8).min(255) as u8];
        for part in [&head[..], name, i.url, place] {
            self.pool[self.used..self.used + part.len()].copy_from_slice(part);
            self.used += part.len();
        }
        self.count += 1;
        true
    }

    pub fn get(&self, i: usize) -> Option<Item<'_>> {
        let at = usize::from(*self.at[..self.count].get(i)?);
        let b = &self.pool[at..];
        let [n, u, p] = [0, 1, 2].map(|k| usize::from(b[k]));
        let (name, b2) = b[4..].split_at(n);
        let (url, b2) = b2.split_at(u);
        Some(Item { name, url, place: &b2[..p], kbps: u32::from(b[3]) * 8 })
    }

    /// By name, whatever the case.
    pub fn sort(&mut self) {
        let name = |pool: &[u8; POOL], at: u16, k: usize| {
            let at = usize::from(at);
            if k < usize::from(pool[at]) { pool[at + 4 + k].to_ascii_lowercase() } else { 0 }
        };
        for i in 1..self.count {
            let mut j = i;
            while j > 0 {
                let (a, b) = (self.at[j - 1], self.at[j]);
                let differ = (0..NAME).map(|k| (name(&self.pool, a, k), name(&self.pool, b, k))).find(|(x, y)| x != y);
                if differ.is_none_or(|(x, y)| x < y) {
                    break;
                }
                self.at.swap(j - 1, j);
                j -= 1;
            }
        }
    }
}

/// Short names for those the server has in full.
const COUNTRIES: [(&[u8; 2], &str); 16] = [
    (b"US", "United States"), (b"GB", "United Kingdom"), (b"RU", "Russia"), (b"KR", "South Korea"), (b"KP", "North Korea"),
    (b"VE", "Venezuela"), (b"TZ", "Tanzania"), (b"MK", "North Macedonia"), (b"LA", "Laos"), (b"CD", "DR Congo"),
    (b"IR", "Iran"), (b"SY", "Syria"), (b"MD", "Moldova"), (b"BO", "Bolivia"), (b"PS", "Palestine"),
    (b"TW", "Taiwan"),
];

fn country(code: &[u8], name: &[u8]) -> Line {
    if let Some((_, short)) = COUNTRIES.iter().find(|(c, _)| code == &c[..]) {
        return Line::of(short);
    }
    Line::theirs(name.strip_prefix(b"The ").unwrap_or(name))
}

/// A station's name, or its server's when the name can't be shown.
fn station(name: &[u8], url: &[u8]) -> Line {
    // Some have marks round the name, to come first in a list.
    let l = Line::theirs(name);
    if l.readable() {
        let from = l.text().iter().position(|c| c.is_ascii_alphanumeric()).unwrap_or(0);
        let end = l.text().iter().rposition(|c| !matches!(c, b'_' | b' ' | b'-' | b'|' | b'*')).map_or(from, |i| i + 1);
        return Line::EMPTY.bytes(&l.text()[from..end.max(from)]);
    }
    crate::http::split(url).map_or(Line::EMPTY, |u| Line::EMPTY.bytes(u.host))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reads {
    Stations,
    Countries,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Got {
    More,
    Done,
    Failed(&'static str),
}

#[derive(Clone, Copy, PartialEq)]
enum At {
    /// In the answer's head.
    Status,
    Head,
    /// Between things, in a string, after its \, in a \u's digits, in a number or a word.
    Between,
    String,
    Escape,
    Digits(u8),
    Word,
}

/// Reads one answer into a List.
pub struct Reader {
    at: At,
    reads: Reads,
    /// Of the head: the characters in this line.
    line: u32,
    status: Text<16>,
    depth: u8,
    key: Text<14>,
    value: Text<{ ADDRESS + 1 }>,
    /// The next string is a value; and the one read is cut.
    is_value: bool,
    cut: bool,
    digits: u32,
    // The object being read.
    name: Text<{ 3 * NAME }>,
    url: Text<ADDRESS>,
    place: Text<64>,
    code: [u8; 2],
    kbps: u32,
    bad: bool,
    /// How many objects there were, and where in the whole list the first is.
    seen: u32,
    from: u32,
}

impl Reader {
    pub const fn new() -> Reader {
        Reader {
            at: At::Status, reads: Reads::Stations, line: 0, status: Text::new(), depth: 0, key: Text::new(),
            value: Text::new(), is_value: false, cut: false, digits: 0, name: Text::new(), url: Text::new(),
            place: Text::new(), code: [0; 2], kbps: 0, bad: false, seen: 0, from: 0,
        }
    }

    /// The list is the answer's from now on.
    pub fn start(&mut self, reads: Reads, from: u32, list: &mut List) {
        (self.at, self.reads, self.line, self.depth, self.seen, self.from) = (At::Status, reads, 0, 0, 0, from);
        self.status.clear();
        self.object();
        list.clear();
    }

    fn object(&mut self) {
        self.name.clear();
        self.url.clear();
        self.place.clear();
        self.key.clear();
        (self.code, self.kbps, self.bad, self.is_value) = ([0; 2], 0, false, false);
    }

    fn value(&mut self) {
        let v = self.value.bytes();
        match self.key.bytes() {
            b"name" => _ = self.name.set(v),
            b"url_resolved" => {
                self.bad |= self.cut || crate::http::split(v).is_none();
                self.url.set(v);
            }
            b"country" => _ = self.place.set(v),
            b"countrycode" | b"iso_3166_1" => {
                if let Ok(c) = v.try_into() {
                    self.code = c;
                }
            }
            b"bitrate" => {
                let n = v.iter().filter(|c| c.is_ascii_digit()).take(7).fold(0, |n, c| n * 10 + u32::from(c - b'0'));
                self.kbps = if n > 1000 { n / 1000 } else { n };
            }
            b"hls" => self.bad |= v != b"0",
            b"codec" => self.bad |= v != b"MP3",
            _ => {}
        }
        self.key.clear();
        self.is_value = false;
    }

    /// The object is whole: false if the list has no room for it.
    fn whole(&mut self, list: &mut List) -> bool {
        let place = country(&self.code, self.place.bytes());
        let ok = match self.reads {
            Reads::Countries => {
                let name = country(&self.code, self.name.bytes());
                self.code[0] == 0 || list.add(&Item { name: name.text(), url: &self.code, place: b"", kbps: 0 })
            }
            Reads::Stations => {
                let url = self.url.bytes();
                // The same address is there again and again, mostly one after the other.
                let again = (0..list.count).rev().take(8).any(|i| list.get(i).is_some_and(|o| o.url == url));
                let name = station(self.name.bytes(), url);
                self.bad || again || url.is_empty()
                    || list.add(&Item { name: name.text(), url, place: place.text(), kbps: self.kbps })
            }
        };
        self.object();
        ok
    }

    pub fn feed(&mut self, c: u8, list: &mut List) -> Got {
        match self.at {
            At::Status | At::Head => {
                if c == b'\n' {
                    if self.at == At::Status {
                        let s = self.status.bytes();
                        if !s.starts_with(b"HTTP/") || s.get(8..12) != Some(b" 200") {
                            return Got::Failed("The list isn't there now");
                        }
                    }
                    self.at = if self.line == 0 { At::Between } else { At::Head };
                    self.line = 0;
                } else if c != b'\r' {
                    self.line += 1;
                    if self.at == At::Status {
                        self.status.add(&[c]);
                    }
                }
            }
            At::Between => return self.between(c, list),
            At::Word => {
                if matches!(c, b',' | b'}' | b']' | b' ' | b'\n') {
                    self.at = At::Between;
                    self.value();
                    return self.between(c, list);
                }
                self.keep(&[c]);
            }
            At::String => match c {
                b'\\' => self.at = At::Escape,
                b'"' => {
                    self.at = At::Between;
                    if self.is_value {
                        self.value();
                    } else {
                        // (a key too long is cut, and is none that's wanted)
                        self.key.set(self.value.bytes());
                    }
                }
                _ => self.keep(&[c]),
            },
            At::Escape => {
                self.at = At::String;
                match c {
                    b'u' => (self.at, self.digits) = (At::Digits(4), 0),
                    b'n' | b't' | b'r' | b'b' | b'f' => self.keep(b" "),
                    _ => self.keep(&[c]),
                }
            }
            At::Digits(n) => {
                self.digits = self.digits << 4 | char::from(c).to_digit(16).unwrap_or(0);
                self.at = if n == 1 { At::String } else { At::Digits(n - 1) };
                if n == 1 {
                    let mut b = [0u8; 4];
                    let t = char::from_u32(self.digits).unwrap_or('?').encode_utf8(&mut b);
                    self.keep(t.as_bytes());
                }
            }
        }
        Got::More
    }

    fn keep(&mut self, b: &[u8]) {
        self.cut |= !self.value.add(b);
    }

    fn between(&mut self, c: u8, list: &mut List) -> Got {
        match c {
            b'[' | b'{' => {
                self.depth = self.depth.saturating_add(1);
                if self.depth == 2 {
                    self.object();
                }
            }
            b']' | b'}' => {
                if self.depth == 2 {
                    if !self.whole(list) {
                        list.more = Some(self.from + self.seen);
                        return Got::Done;
                    }
                    self.seen += 1;
                }
                self.depth = self.depth.saturating_sub(1);
                if self.depth == 0 {
                    if self.reads == Reads::Countries {
                        list.sort();
                    } else if self.seen >= ASKED {
                        list.more = Some(self.from + self.seen);
                    }
                    return Got::Done;
                }
            }
            b':' => self.is_value = true,
            b',' => self.is_value = false,
            b' ' | b'\n' | b'\r' | b'\t' => {}
            _ => {
                if self.depth == 0 {
                    return Got::Failed("The list can't be read");
                }
                self.value.clear();
                self.cut = false;
                self.at = At::String;
                if c != b'"' {
                    self.at = At::Word;
                    self.keep(&[c]);
                }
            }
        }
        Got::More
    }
}
