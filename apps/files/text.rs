// SPDX-License-Identifier: MIT
//! Reading a text or a Markdown file: its lines wrapped to the screen, from any place in it, with only the part around
//! that place in memory, so a file can be any length. A place is a paragraph's offset in the file and a line of it.
use kit::canvas::{Face, text_w};

/// The width lines are wrapped to, and the height they fill.
pub const WIDTH: i32 = 206;
pub const HEIGHT: i32 = 184;
pub const MOST_ROWS: usize = 24;
pub const ROW_BYTES: usize = 80;
/// The longest paragraph laid out as one. A longer one is cut into these.
const PARAGRAPH: usize = 2048;

pub const BOLD: u8 = 1;
pub const CODE: u8 = 2;

/// The nearest the font has: it's ASCII.
pub fn plain(c: char) -> u8 {
    const LATIN: &[u8; 64] = b"AAAAAAACEEEEIIIIDNOOOOOxOUUUUYTsaaaaaaaceeeeiiiidnooooo/ouuuuyty";
    match c {
        ' '..='~' => c as u8,
        '\u{a0}' | '\u{2000}'..='\u{200a}' => b' ',
        '\u{c0}'..='\u{ff}' => LATIN[c as usize - 0xc0],
        '\u{2010}'..='\u{2015}' | '\u{2212}' => b'-',
        '\u{2018}' | '\u{2019}' | '\u{b4}' => b'\'',
        '\u{201c}' | '\u{201d}' | '\u{ab}' | '\u{bb}' => b'"',
        '\u{2022}' | '\u{b7}' => b'*',
        '\u{2026}' => b'.',
        _ => b'?',
    }
}

/// The character at the start of these bytes, which may not be UTF-8, and its length.
fn first(s: &[u8]) -> (char, usize) {
    let n = match s[0] {
        0..0x80 => return (s[0] as char, 1),
        0xc0..0xe0 => 2,
        0xe0..0xf0 => 3,
        0xf0.. => 4,
        _ => 1,
    };
    let c = s.get(..n).and_then(|b| core::str::from_utf8(b).ok()).and_then(|t| t.chars().next());
    c.map_or(('\u{fffd}', 1), |c| (c, n))
}

/// A UTF-8 name in the font's characters: how many.
pub fn plain_name(name: &str, out: &mut [u8]) -> usize {
    let mut n = 0;
    for (to, c) in out.iter_mut().zip(name.chars()) {
        *to = plain(c);
        n += 1;
    }
    n
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Body,
    Title,
    Heading,
    /// A list's item, and the lines after its first.
    Bullet,
    Under,
    Quote,
    Code,
    Rule,
    Blank,
}

impl Style {
    pub fn face(self) -> Face {
        if matches!(self, Style::Title | Style::Heading) { Face::Big } else { Face::Small }
    }

    pub fn height(self) -> i32 {
        match self {
            Style::Title => 25,
            Style::Heading => 23,
            Style::Blank => 8,
            Style::Rule => 12,
            _ => 16,
        }
    }

    pub fn indent(self) -> i32 {
        match self {
            Style::Bullet | Style::Under => 14,
            Style::Quote => 10,
            Style::Code => 6,
            _ => 0,
        }
    }
}

/// A place in the file: a paragraph, a line of it, and whether it's in a block of code.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Place {
    pub at: u32,
    pub line: u32,
    pub code: bool,
}

/// A line on the screen.
#[derive(Clone, Copy, PartialEq)]
pub struct Row {
    pub style: Style,
    pub n: u8,
    pub text: [u8; ROW_BYTES],
    pub marks: [u8; ROW_BYTES],
    pub place: Place,
}

impl Row {
    pub const EMPTY: Row =
        Row { style: Style::Body, n: 0, text: [0; ROW_BYTES], marks: [0; ROW_BYTES], place: Place { at: 0, line: 0, code: false } };

    pub fn text(&self) -> &[u8] {
        &self.text[..usize::from(self.n)]
    }
}

fn paragraph_end(text: &[u8], start: usize) -> usize {
    let rest = &text[start..text.len().min(start + PARAGRAPH)];
    if let Some(n) = rest.iter().position(|&c| c == b'\n') {
        return start + n + 1;
    }
    if rest.len() < PARAGRAPH {
        return text.len();
    }
    // Too long: cut after a space, or before a character starts.
    let cut = rest.iter().rposition(|&c| c == b' ').map(|n| n + 1);
    start + cut.or_else(|| rest.iter().rposition(|&c| c & 0xc0 != 0x80)).filter(|&n| n > 0).unwrap_or(rest.len())
}

fn fence(line: &[u8]) -> bool {
    line.trim_ascii_start().starts_with(b"```")
}

/// What kind of paragraph it is, and what its mark takes at the start.
fn style(line: &[u8], markdown: bool, code: bool) -> (Style, usize) {
    let trimmed = line.trim_ascii();
    if code {
        return (Style::Code, 0);
    }
    if trimmed.is_empty() {
        return (Style::Blank, line.len());
    }
    if !markdown {
        return (Style::Body, 0);
    }
    let lead = line.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let hashes = line[lead..].iter().take_while(|&&c| c == b'#').count();
    if (1..=6).contains(&hashes) && line.get(lead + hashes) == Some(&b' ') {
        return (if hashes == 1 { Style::Title } else { Style::Heading }, lead + hashes + 1);
    }
    if trimmed.len() >= 3 && b"-*_".contains(&trimmed[0]) && trimmed.iter().all(|&c| c == trimmed[0] || c == b' ') {
        return (Style::Rule, line.len());
    }
    if b"-*+".contains(&line[lead]) && line.get(lead + 1) == Some(&b' ') {
        return (Style::Bullet, lead + 2);
    }
    if line[lead] == b'>' {
        return (Style::Quote, lead + 1 + usize::from(line.get(lead + 1) == Some(&b' ')));
    }
    (Style::Body, lead)
}

/// Whether a star or a line between these is Markdown's, at the edge of a word, rather than one in the text.
fn emphasis(before: Option<u8>, after: Option<u8>) -> bool {
    let word = |c: Option<u8>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    word(before) != word(after)
}

struct Wrap<'a> {
    row: Row,
    width: i32,
    emit: &'a mut dyn FnMut(&Row),
}

impl Wrap<'_> {
    fn out(&mut self, n: usize) {
        let kept = self.row.n;
        self.row.n = n as u8;
        (self.emit)(&self.row);
        self.row.n = kept;
        self.row.place.line += 1;
        if self.row.style == Style::Bullet {
            self.row.style = Style::Under;
        }
    }

    fn put(&mut self, c: u8, mark: u8) {
        let face = self.row.style.face();
        let most = WIDTH - self.row.style.indent();
        let w = text_w(face, &[c], 8);
        let n = usize::from(self.row.n);
        if self.width + w > most || n == ROW_BYTES {
            // At the last space or, in a word longer than the line, here.
            let space = self.row.text[..n].iter().rposition(|&c| c == b' ').filter(|&s| s > 0 && c != b' ');
            let (end, next) = space.map_or((n, n), |s| (s, s + 1));
            self.out(end);
            self.row.text.copy_within(next..n, 0);
            self.row.marks.copy_within(next..n, 0);
            self.row.n = (n - next) as u8;
            self.width = text_w(face, self.row.text(), 8);
            if c == b' ' {
                return;
            }
        }
        let n = usize::from(self.row.n);
        (self.row.text[n], self.row.marks[n]) = (c, mark);
        self.row.n += 1;
        self.width += w;
    }
}

/// A paragraph's lines, each to `emit`. Nothing for the line that starts or ends a block of code.
fn lay(line: &[u8], markdown: bool, place: Place, emit: &mut dyn FnMut(&Row)) {
    if markdown && fence(line) {
        return;
    }
    let (style, skip) = style(line, markdown, place.code);
    let mut row = Row { style, ..Row::EMPTY };
    row.place = Place { line: 0, ..place };
    let mut w = Wrap { row, width: 0, emit };
    let s = &line[skip..];
    let inline = markdown && style != Style::Code;
    let mut mark = 0;
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let (c, n) = first(rest);
        i += n;
        match c {
            '\r' | '\n' | '\u{feff}' => {}
            '\t' => {
                w.put(b' ', mark);
                w.put(b' ', mark);
            }
            '\\' if inline && rest.get(1).is_some_and(u8::is_ascii_punctuation) => {
                w.put(rest[1], mark);
                i += 1;
            }
            '`' if inline => mark ^= CODE,
            _ if mark & CODE != 0 => w.put(plain(c), mark),
            '*' | '_' if inline && rest.get(1) == Some(&rest[0]) => {
                mark ^= BOLD;
                i += 1;
            }
            '*' | '_' if inline && emphasis(i.checked_sub(2).map(|k| s[k]), rest.get(1).copied()) => {}
            // A link or a picture: only its words.
            '!' if inline && rest.get(1) == Some(&b'[') => {}
            '[' if inline && rest.windows(2).any(|p| p == b"](") => {}
            ']' if inline && rest.get(1) == Some(&b'(') => {
                i += rest[1..].iter().position(|&c| c == b')').map_or(1, |n| n + 1);
            }
            _ => w.put(plain(c), mark),
        }
    }
    let n = usize::from(w.row.n);
    if n > 0 || w.row.place.line == 0 {
        w.out(n);
    }
}

/// A file being read, with the part of it in `text` that starts at `base`. `markdown`: shown as such.
pub struct Reader<'a> {
    pub text: &'a [u8],
    pub base: u32,
    pub markdown: bool,
}

/// What's kept in memory before a place and after it, for the lines around it.
pub const BEFORE: u32 = 6 * 1024;
pub const AFTER: u32 = 8 * 1024;

impl Reader<'_> {
    fn local(&self, at: u32) -> usize {
        (at.saturating_sub(self.base) as usize).min(self.text.len())
    }

    /// The lines from a place, as many as fit, and whether the file's end is among them.
    pub fn page(&self, from: Place, rows: &mut [Row; MOST_ROWS]) -> (usize, bool) {
        let (mut n, mut y, mut place) = (0, 0, Place { line: 0, ..from });
        let mut full = false;
        loop {
            let start = self.local(place.at);
            if start >= self.text.len() {
                return (n, !full);
            }
            let end = paragraph_end(self.text, start);
            let line = &self.text[start..end];
            let skip = if place.at == from.at { from.line } else { 0 };
            lay(line, self.markdown, place, &mut |row| {
                if row.place.line < skip || full {
                    return;
                }
                if n == MOST_ROWS || y + row.style.height() > HEIGHT {
                    full = true;
                    return;
                }
                rows[n] = *row;
                n += 1;
                y += row.style.height();
            });
            if full {
                return (n, false);
            }
            place = Place { at: self.base + end as u32, line: 0, code: place.code ^ (self.markdown && fence(line)) };
        }
    }

    /// The line before a place, or None at the file's start.
    pub fn before(&self, from: Place) -> Option<Place> {
        if from.line > 0 {
            return Some(Place { line: from.line - 1, ..from });
        }
        let mut at = self.local(from.at);
        let mut code = from.code;
        while at > 0 {
            let back = &self.text[at.saturating_sub(PARAGRAPH)..at - 1];
            let start = back.iter().rposition(|&c| c == b'\n').map_or(at - 1 - back.len(), |n| at - back.len() + n);
            let line = &self.text[start..at];
            code ^= self.markdown && fence(line);
            let place = Place { at: self.base + start as u32, line: 0, code };
            let mut last = None;
            lay(line, self.markdown, place, &mut |row| last = Some(row.place));
            if last.is_some() {
                return last;
            }
            at = start;
        }
        None
    }

    /// The place this many lines on (or back), without leaving the last page half empty.
    pub fn moved(&self, mut from: Place, by: i32, rows: &mut [Row; MOST_ROWS]) -> Place {
        for _ in 0..by.abs() {
            if by < 0 {
                let Some(p) = self.before(from) else { break };
                from = p;
            } else {
                let (n, end) = self.page(from, rows);
                if end || n < 2 {
                    break;
                }
                from = rows[1].place;
            }
        }
        from
    }

    /// A page on or back, keeping a line of the last.
    pub fn paged(&self, from: Place, forward: bool, rows: &mut [Row; MOST_ROWS]) -> Place {
        let (n, end) = self.page(from, rows);
        if forward {
            if end || n < 2 {
                return from;
            }
            return self.moved(from, n as i32 - 1, rows);
        }
        let mut to = from;
        while let Some(p) = self.before(to) {
            let (n, _) = self.page(p, rows);
            if !rows[..n].iter().any(|r| r.place == from) {
                break;
            }
            to = p;
        }
        to
    }
}
