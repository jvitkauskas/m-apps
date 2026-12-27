// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! What a station's server is asked and answers: its address, the request, the answer's head, and the song titles a
//! station puts among its sound (ICY metadata). After the Radio firmware's net/radio_net.c (the same author).

/// The longest address: longer than any in a list, as a station may send us on to one with a ticket in it.
pub const URL_MAX: usize = 560;
pub const HOST_MAX: usize = 100;

/// Bytes kept, up to a size.
pub struct Text<const N: usize> {
    b: [u8; N],
    n: usize,
}

impl<const N: usize> Text<N> {
    pub const fn new() -> Text<N> {
        Text { b: [0; N], n: 0 }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.b[..self.n]
    }
    pub fn clear(&mut self) {
        self.n = 0;
    }
    /// False if it's cut short.
    pub fn add(&mut self, more: &[u8]) -> bool {
        let n = more.len().min(N - self.n);
        self.b[self.n..self.n + n].copy_from_slice(&more[..n]);
        self.n += n;
        n == more.len()
    }
    pub fn set(&mut self, to: &[u8]) -> bool {
        self.clear();
        self.add(to)
    }
}

pub struct Url<'a> {
    pub secure: bool,
    pub host: &'a [u8],
    pub port: u16,
    pub path: &'a [u8],
}

pub fn split(url: &[u8]) -> Option<Url<'_>> {
    let (secure, rest) = if starts(url, b"https://") {
        (true, &url[8..])
    } else if starts(url, b"http://") {
        (false, &url[7..])
    } else {
        return None;
    };
    let end = rest.iter().position(|&c| matches!(c, b'/' | b'?' | b'#')).unwrap_or(rest.len());
    let (at, path) = rest.split_at(end);
    let path = &path[..path.iter().position(|&c| c == b'#').unwrap_or(path.len())];
    // Nothing that would end the request's line early.
    if url.iter().any(|&c| c <= b' ' || c == 127) {
        return None;
    }
    let (host, port) = match at.iter().position(|&c| c == b':') {
        Some(i) => {
            let digits = &at[i + 1..];
            if digits.is_empty() || digits.len() > 5 || !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let v = digits.iter().fold(0u32, |v, c| v * 10 + u32::from(c - b'0'));
            (&at[..i], u16::try_from(v).ok().filter(|&p| p != 0)?)
        }
        None => (at, if secure { 443 } else { 80 }),
    };
    (!host.is_empty() && host.len() <= HOST_MAX).then_some(Url { secure, host, port, path })
}

/// Where a redirect from `url` leads, into to: false if it's too long.
pub fn redirect(url: &Url, location: &[u8], to: &mut Text<URL_MAX>) -> bool {
    to.clear();
    if starts(location, b"http://") || starts(location, b"https://") {
        return to.add(location);
    }
    let scheme: &[u8] = if url.secure { b"https:" } else { b"http:" };
    if location.starts_with(b"//") {
        return to.add(scheme) && to.add(location);
    }
    // On the same server: from its root, or beside the last path.
    let mut port = [0u8; 6];
    let ok = to.add(scheme) && to.add(b"//") && to.add(url.host) && to.add(port_text(url.port, &mut port));
    if location.starts_with(b"/") {
        return ok && to.add(location);
    }
    let path = &url.path[..url.path.iter().position(|&c| c == b'?').unwrap_or(url.path.len())];
    let folder = path.iter().rposition(|&c| c == b'/').map_or(&b"/"[..], |i| &path[..=i]);
    ok && to.add(folder) && to.add(location)
}

fn port_text(port: u16, b: &mut [u8; 6]) -> &[u8] {
    let (mut v, mut at) = (port, 6);
    while v != 0 {
        at -= 1;
        b[at] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    at -= 1;
    b[at] = b':';
    &b[at..]
}

pub type Request = Text<{ URL_MAX + HOST_MAX + 128 }>;

/// The request for a stream. HTTP/1.0, so that no server sends it in chunks.
pub fn request(url: &Url, to: &mut Request) -> bool {
    to.clear();
    let mut port = [0u8; 6];
    to.add(b"GET ")
        && (url.path.starts_with(b"/") || to.add(b"/"))
        && to.add(url.path)
        && to.add(b" HTTP/1.0\r\nHost: ")
        && to.add(url.host)
        && (url.port == if url.secure { 443 } else { 80 } || to.add(port_text(url.port, &mut port)))
        && to.add(b"\r\nUser-Agent: m-apps-radio/0.1\r\nIcy-MetaData: 1\r\nAccept: */*\r\nConnection: close\r\n\r\n")
}

fn starts(s: &[u8], with: &[u8]) -> bool {
    s.len() >= with.len() && s[..with.len()].eq_ignore_ascii_case(with)
}

fn has(s: &[u8], word: &[u8]) -> bool {
    s.windows(word.len()).any(|w| w.eq_ignore_ascii_case(word))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Answer {
    More,
    /// The sound follows.
    Sound,
    /// Look at `line`: Head::location().
    Elsewhere,
    Failed(&'static str),
}

/// The answer's head, read a byte at a time.
pub struct Head {
    line: Text<{ URL_MAX + 16 }>,
    place: Text<URL_MAX>,
    pub name: Text<40>,
    status: u32,
    read: u32,
    /// The bytes of sound between titles, 0 for none.
    pub every: u32,
    bad: Option<&'static str>,
}

/// A head longer than this isn't one.
const HEAD_MOST: u32 = 16 * 1024;

impl Head {
    pub const fn new() -> Head {
        Head { line: Text::new(), place: Text::new(), name: Text::new(), status: 0, read: 0, every: 0, bad: None }
    }

    pub fn clear(&mut self) {
        self.line.clear();
        self.place.clear();
        self.name.clear();
        (self.status, self.read, self.every, self.bad) = (0, 0, 0, None);
    }

    pub fn location(&self) -> &[u8] {
        self.place.bytes()
    }

    #[allow(dead_code)] // (tests/radio_host.rs)
    pub fn status(&self) -> u32 {
        self.status
    }

    pub fn feed(&mut self, c: u8) -> Answer {
        self.read += 1;
        if self.read > HEAD_MOST {
            return Answer::Failed("Not a station");
        }
        match c {
            b'\r' => return Answer::More,
            b'\n' => {}
            _ => {
                self.line.add(&[c]); // (a line too long is cut: none that matters is)
                return Answer::More;
            }
        }
        let r = self.whole_line();
        self.line.clear();
        r
    }

    fn whole_line(&mut self) -> Answer {
        let line = self.line.bytes();
        if self.status == 0 {
            // "HTTP/1.x 200 OK" or "ICY 200 OK"
            if !starts(line, b"HTTP/") && !starts(line, b"ICY ") {
                return Answer::Failed("Not a station");
            }
            let at = line.iter().position(|&c| c == b' ').unwrap_or(line.len());
            self.status = number(&line[at..]);
            return if self.status == 0 { Answer::Failed("Not a station") } else { Answer::More };
        }
        if line.is_empty() {
            return match self.status {
                200 => self.bad.map_or(Answer::Sound, Answer::Failed),
                300..=399 if !self.place.bytes().is_empty() => Answer::Elsewhere,
                404 | 410 => Answer::Failed("Station offline"),
                _ => Answer::Failed("The server refused"),
            };
        }
        let Some(colon) = line.iter().position(|&c| c == b':') else { return Answer::More };
        let (key, value) = (&line[..colon], line[colon + 1..].trim_ascii());
        if key.eq_ignore_ascii_case(b"location") {
            if !self.place.set(value) {
                return Answer::Failed("Address too long");
            }
        } else if key.eq_ignore_ascii_case(b"icy-name") {
            self.name.set(value);
        } else if key.eq_ignore_ascii_case(b"icy-metaint") {
            self.every = number(value);
        } else if key.eq_ignore_ascii_case(b"transfer-encoding") && has(value, b"chunked") {
            self.bad = Some("Can't play its format");
        } else if key.eq_ignore_ascii_case(b"content-type") {
            for kind in [&b"aac"[..], b"mp4", b"mpegurl", b"ogg", b"html", b"scpls"] {
                if has(value, kind) {
                    self.bad = Some("Can't play its format");
                }
            }
        }
        Answer::More
    }
}

fn number(s: &[u8]) -> u32 {
    s.trim_ascii_start().iter().take_while(|c| c.is_ascii_digit()).take(9).fold(0, |v, c| v * 10 + u32::from(c - b'0'))
}

/// A station's titles, taken out of its sound: after every `every` bytes, a length (in 16s), and that much text.
pub struct Titles {
    every: u32,
    sound_left: u32,
    text_left: u32,
    text: Text<200>,
    pub title: Text<100>,
    /// Counts up as the title is given.
    pub given: u32,
}

impl Titles {
    pub const fn new() -> Titles {
        Titles { every: 0, sound_left: 0, text_left: 0, text: Text::new(), title: Text::new(), given: 0 }
    }

    pub fn start(&mut self, every: u32) {
        (self.every, self.sound_left, self.text_left) = (every, every, 0);
        self.text.clear();
        self.title.clear();
        self.given = self.given.wrapping_add(1);
    }

    /// The sound in b, moved together at its start: how much.
    pub fn sound(&mut self, b: &mut [u8]) -> usize {
        if self.every == 0 {
            return b.len();
        }
        let (mut from, mut to) = (0, 0);
        while from < b.len() {
            if self.text_left != 0 {
                let n = (self.text_left as usize).min(b.len() - from);
                self.text.add(&b[from..from + n]);
                self.text_left -= n as u32;
                from += n;
                if self.text_left == 0 {
                    self.whole();
                }
            } else if self.sound_left == 0 {
                self.text_left = u32::from(b[from]) * 16;
                self.text.clear();
                self.sound_left = self.every;
                from += 1;
            } else {
                let n = (self.sound_left as usize).min(b.len() - from);
                b.copy_within(from..from + n, to);
                self.sound_left -= n as u32;
                from += n;
                to += n;
            }
        }
        to
    }

    /// StreamTitle='Artist - Song';StreamUrl='...';
    fn whole(&mut self) {
        const KEY: &[u8] = b"StreamTitle='";
        let t = self.text.bytes();
        let Some(at) = t.windows(KEY.len()).position(|w| w == KEY) else { return };
        let t = &t[at + KEY.len()..];
        // A title can have a quote in it, so it ends at the quote and semicolon.
        let end = t.windows(2).position(|w| w == b"';").or_else(|| t.iter().position(|&c| c == 0)).unwrap_or(t.len());
        self.title.set(&t[..end]);
        self.given = self.given.wrapping_add(1);
    }
}
