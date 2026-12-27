// SPDX-License-Identifier: MIT
//! Short lines of text for the screen, in the characters its font has.
use crate::text::plain;

pub const LINE: usize = 47;

#[derive(Clone, Copy, PartialEq)]
pub struct Line {
    n: u8,
    b: [u8; LINE],
}

impl Line {
    pub const EMPTY: Line = Line { n: 0, b: [0; LINE] };

    pub fn of(s: &str) -> Line {
        Line::EMPTY.put(s)
    }

    pub fn put(self, s: &str) -> Line {
        self.bytes(s.as_bytes())
    }

    pub fn bytes(mut self, s: &[u8]) -> Line {
        for &c in s {
            if usize::from(self.n) < LINE {
                self.b[usize::from(self.n)] = c;
                self.n += 1;
            }
        }
        self
    }

    pub fn number(self, mut v: u32) -> Line {
        let (mut b, mut at) = ([0u8; 10], 10);
        loop {
            at -= 1;
            b[at] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                return self.bytes(&b[at..]);
            }
        }
    }

    /// Minutes and seconds.
    pub fn time(self, s: u32) -> Line {
        let l = self.number(s / 60).put(":");
        if s % 60 < 10 { l.put("0") } else { l }.number(s % 60)
    }

    /// What a station or a server wrote: UTF-8, or Latin-1 where it isn't, with its spaces made one.
    pub fn theirs(raw: &[u8]) -> Line {
        let (mut l, mut i, mut space) = (Line::EMPTY, 0, false);
        while i < raw.len() {
            let n = match raw[i] {
                0xc0..0xe0 => 2,
                0xe0..0xf0 => 3,
                0xf0.. => 4,
                _ => 1,
            };
            let whole = raw.get(i..i + n).and_then(|b| core::str::from_utf8(b).ok()).and_then(|t| t.chars().next());
            i += if whole.is_some() { n } else { 1 };
            let c = whole.unwrap_or(char::from(raw[i - 1]));
            let c = if c < ' ' || c == '\u{7f}' { b' ' } else { plain(c) };
            if c == b' ' {
                space = l.n != 0;
                continue;
            }
            if space {
                l = l.put(" ");
                space = false;
            }
            l = l.bytes(&[c]);
        }
        l
    }

    /// Whether there's something in it to read: a name in another alphabet is all question marks here.
    pub fn readable(&self) -> bool {
        let (letters, lost) = self.text().iter().fold((0, 0), |(a, b), &c| {
            (a + u32::from(c.is_ascii_alphanumeric()), b + u32::from(c == b'?'))
        });
        letters >= 2 && letters >= lost
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// It's ASCII, all of it.
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.text()).unwrap_or("")
    }

    pub fn text(&self) -> &[u8] {
        &self.b[..usize::from(self.n)]
    }
}
