// SPDX-License-Identifier: MIT
//! What Files shows, in the launcher's look: a [`Model`] of the screen, and [`Look`], which draws what changed of it, a
//! strip at a time.
use crate::store::Kind;
use crate::text::{BOLD, CODE, HEIGHT, MOST_ROWS, Row, Style};
use kit::canvas::{self, BAR_Y, BLUE, Canvas, DIM, FAINT, Face, GREEN, Hooks, INK, LINE, N, ORANGE, PAPER, RED, TRACK, WHITE, rgb, text_w};
use kit::textentry;

const NI: i32 = N as i32;
const TEAL: u16 = rgb(46, 160, 140);
const PURPLE: u16 = rgb(120, 96, 210);
const FOLDER: u16 = rgb(84, 150, 232);
const SONG: u16 = rgb(232, 90, 84);
const GREY: u16 = rgb(170, 180, 194);

pub const LIST_ROWS: usize = 5;
pub const PEAKS: usize = 64;
const ROW_Y: i32 = 38;
const ROW_STEP: i32 = 32;

/// A line of text made here.
#[derive(Clone, Copy, PartialEq)]
pub struct Line {
    n: u8,
    b: [u8; 64],
}

impl Line {
    pub const EMPTY: Line = Line { n: 0, b: [0; 64] };

    pub fn of(s: &str) -> Line {
        Line::EMPTY.put(s)
    }

    pub fn put(self, s: &str) -> Line {
        self.bytes(s.as_bytes())
    }

    pub fn bytes(mut self, s: &[u8]) -> Line {
        for &c in s {
            if usize::from(self.n) < self.b.len() {
                self.b[usize::from(self.n)] = c;
                self.n += 1;
            }
        }
        self
    }

    /// A name of the card's, in the characters the font has.
    pub fn name(self, s: &str) -> Line {
        let mut plain = [0u8; 64];
        let n = crate::text::plain_name(s, &mut plain);
        self.bytes(&plain[..n])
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

    pub fn two(self, v: u32) -> Line {
        let l = if v < 10 { self.put("0") } else { self };
        l.number(v)
    }

    /// Minutes and seconds.
    pub fn time(self, s: u32) -> Line {
        self.number(s / 60).put(":").two(s % 60)
    }

    pub fn size(self, kb: u32) -> Line {
        const UNITS: [&str; 2] = [" MB", " GB"];
        if kb < 1024 {
            return self.number(kb).put(" KB");
        }
        let (mut v, mut unit) = (kb, 0);
        while v >= 1024 * 1024 && unit == 0 {
            v /= 1024;
            unit = 1;
        }
        let tenths = v % 1024 * 10 / 1024;
        self.number(v / 1024).put(".").number(tenths).put(UNITS[unit])
    }

    /// "1 file", "2 files".
    pub fn many(self, n: u32, what: &str) -> Line {
        self.number(n).put(" ").put(what).put(if n == 1 { "" } else { "s" })
    }

    pub fn text(&self) -> &[u8] {
        &self.b[..usize::from(self.n)]
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Of(Kind),
    New,
    Here,
}

#[derive(Clone, Copy, PartialEq)]
pub struct ListRow {
    pub icon: Icon,
    pub name: Line,
    pub detail: Line,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    /// Only a few words in the middle: `name` and `info`.
    Message,
    List,
    File,
    Reader,
    Typing,
    Work,
}

/// All that's on the screen.
#[derive(Clone, PartialEq)]
pub struct Model {
    pub board: u32,
    pub page: Page,
    pub title: Line,
    pub right: Line,
    /// The list's rows, and the one marked.
    pub rows: [Option<ListRow>; LIST_ROWS],
    pub marked: usize,
    pub up: bool,
    pub down: bool,
    /// A file's page, and the words of a message, of typing, of work and of an empty list.
    pub kind: Kind,
    pub name: Line,
    pub info: Line,
    pub info2: Line,
    /// A sound's shape, if it's one that plays, and how much of it has played: out of PEAKS.
    pub peaks: Option<[u8; PEAKS]>,
    pub played: u32,
    pub buttons: [&'static str; 6],
    pub button: usize,
    /// Under the buttons, where the second row of them would be.
    pub why: Line,
    /// How far a hold to confirm, or work, has got.
    pub percent: u32,
    /// Typing.
    pub layer: u32,
    pub held: u32,
    pub cursor: bool,
    /// The reader's.
    pub text: [Row; MOST_ROWS],
    pub lines: usize,
    pub bar: Line,
    pub bar_colour: u16,
    pub keys: Line,
}

impl Model {
    pub const fn new(board: u32) -> Model {
        Model {
            board,
            page: Page::Message,
            title: Line::EMPTY,
            right: Line::EMPTY,
            rows: [None; LIST_ROWS],
            marked: 0,
            up: false,
            down: false,
            kind: Kind::Other,
            name: Line::EMPTY,
            info: Line::EMPTY,
            info2: Line::EMPTY,
            peaks: None,
            played: 0,
            buttons: [""; 6],
            button: 0,
            why: Line::EMPTY,
            percent: 0,
            layer: 0,
            held: 0,
            cursor: false,
            text: [Row::EMPTY; MOST_ROWS],
            lines: 0,
            bar: Line::EMPTY,
            bar_colour: DIM,
            keys: Line::EMPTY,
        }
    }
}

fn small<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, s: &[u8], colour: u16) -> i32 {
    c.text(x, y, Face::Small, s, colour, 8)
}

fn small_right<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, s: &[u8], colour: u16) {
    small(c, x - text_w(Face::Small, s, 8), y, s, colour);
}

fn cut<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, w: i32, face: Face, s: &[u8], colour: u16) {
    let mut room = [0u8; 64];
    let s = canvas::fit(face, s, w, &mut room);
    c.text(x, y, face, s, colour, 8);
}

fn icon<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, icon: Icon) {
    if icon == Icon::Of(Kind::Folder) {
        c.shape(x + 1, y + 2, 10, 6, 2, FOLDER, 16, 1);
        c.shape(x + 1, y + 5, 20, 14, 3, FOLDER, 16, 1);
        return;
    }
    let colour = match icon {
        Icon::New => BLUE,
        Icon::Here => GREEN,
        Icon::Of(Kind::Sound) => TEAL,
        Icon::Of(Kind::Song) => SONG,
        Icon::Of(Kind::Text) => PURPLE,
        Icon::Of(_) => GREY,
    };
    c.shape(x, y, 22, 22, 6, colour, 16, 1);
    match icon {
        Icon::New => {
            c.fill(x + 10, y + 5, 2, 12, WHITE);
            c.fill(x + 5, y + 10, 12, 2, WHITE);
        }
        // An arrow down onto a line.
        Icon::Here => {
            c.fill(x + 10, y + 4, 2, 7, WHITE);
            for i in 0..4 {
                c.fill(x + 7 + i, y + 9 + i, 8 - 2 * i, 1, WHITE);
            }
            c.fill(x + 5, y + 16, 12, 2, WHITE);
        }
        Icon::Of(Kind::Sound) => {
            for (i, h) in [4, 10, 14, 8, 12, 4].into_iter().enumerate() {
                c.fill(x + 3 + i as i32 * 3, y + 11 - h / 2, 2, h, WHITE);
            }
        }
        Icon::Of(Kind::Song) => {
            c.fill(x + 12, y + 5, 2, 10, WHITE);
            c.fill(x + 12, y + 5, 5, 3, WHITE);
            c.shape(x + 7, y + 12, 7, 5, 2, WHITE, 16, 1);
        }
        Icon::Of(Kind::Text) => {
            for (i, w) in [12, 12, 7].into_iter().enumerate() {
                c.fill(x + 5, y + 6 + i as i32 * 4, w, 2, WHITE);
            }
        }
        Icon::Of(_) => c.shape(x + 6, y + 4, 10, 14, 2, WHITE, 16, 1),
    }
}

fn chevron<const H: usize>(c: &mut Canvas<H>, y: i32, up: bool) {
    for i in 0..4 {
        let w = if up { 1 + 2 * i } else { 7 - 2 * i };
        c.fill(NI / 2 - w / 2, y + i, w, 1, FAINT);
    }
}

fn list<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    for (i, row) in m.rows.iter().enumerate() {
        let Some(row) = row else { continue };
        let y = ROW_Y + i as i32 * ROW_STEP;
        c.card(8, y, 224, 28, 9, i == m.marked);
        icon(c, 14, y + 3, row.icon);
        let detail = row.detail.text();
        cut(c, 44, y + 7, 172 - text_w(Face::Small, detail, 8), Face::Small, row.name.text(), INK);
        small_right(c, 224, y + 7, detail, DIM);
    }
    if m.rows[0].is_none() {
        small(c, 16, 60, m.info.text(), DIM);
    }
    if m.up {
        chevron(c, ROW_Y - 5, true);
    }
    if m.down {
        chevron(c, BAR_Y - 5, false);
    }
}

const BUTTON_Y: i32 = 142;

fn button_place(i: usize) -> (i32, i32) {
    (12 + (i % 3) as i32 * 73, BUTTON_Y + (i / 3) as i32 * 28)
}

fn button<const H: usize>(c: &mut Canvas<H>, m: &Model, i: usize) {
    let (s, on, w) = (m.buttons[i], i == m.button, 70);
    if s.is_empty() {
        return;
    }
    let (x, y) = button_place(i);
    let fill = if s == "Delete" { RED } else { BLUE };
    c.shape(x, y, w, 24, 12, if on { fill } else { LINE }, if on { 16 } else { 8 }, 1);
    if !on {
        c.shape(x + 1, y + 1, w - 2, 22, 11, PAPER, 16, 1);
    }
    if on && m.percent != 0 {
        c.shape(x, y, w * m.percent.min(100) as i32 / 100, 24, 12, WHITE, 7, 1);
    }
    small(c, x + (w - text_w(Face::Small, s.as_bytes(), 8)) / 2, y + 5, s.as_bytes(), if on { WHITE } else { INK });
}

const WAVE_X: i32 = 24;
const WAVE_Y: i32 = 70;
const WAVE_H: i32 = 42;

fn file<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.card(12, 38, NI - 24, 96, 14, false);
    icon(c, 22, 46, Icon::Of(m.kind));
    cut(c, 52, 47, 168, Face::Big, m.name.text(), INK);
    if let Some(peaks) = &m.peaks {
        let middle = WAVE_Y + WAVE_H / 2;
        for (i, &p) in peaks.iter().enumerate() {
            let h = (i32::from(p) * (WAVE_H - 4) / 255).max(2);
            let colour = if (i as u32) < m.played { TEAL } else { rgb(190, 204, 218) };
            c.fill(WAVE_X + i as i32 * 3, middle - h / 2, 2, h, colour);
        }
    } else if m.kind == Kind::Song {
        c.shape(WAVE_X, 88, 192, 8, 4, TRACK, 16, 1);
        if m.played != 0 {
            c.shape(WAVE_X, 88, (m.played * 192 / PEAKS as u32).clamp(8, 192) as i32, 8, 4, SONG, 16, 1);
        }
    }
    small(c, WAVE_X, 113, m.info.text(), DIM);
    small_right(c, 216, 113, m.info2.text(), DIM);
    for i in 0..m.buttons.len() {
        button(c, m, i);
    }
    let why = m.why.text();
    small(c, (NI - text_w(Face::Small, why, 8)) / 2, BUTTON_Y + 33, why, DIM);
}

fn reader<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.fill(0, 0, NI, BAR_Y, if canvas::dark() { 0 } else { WHITE });
    let mut y = 8;
    for row in &m.text[..m.lines] {
        let (mut x, h, face) = (12 + row.style.indent(), row.style.height(), row.style.face());
        match row.style {
            Style::Bullet => c.shape(15, y + 5, 5, 5, 2, BLUE, 16, 1),
            Style::Quote => c.fill(13, y, 3, h, LINE),
            Style::Code => c.fill(10, y - 1, 212, h + 1, if canvas::dark() { rgb(32, 38, 48) } else { rgb(236, 241, 247) }),
            Style::Rule => c.fill(12, y + h / 2 - 1, 206, 1, LINE),
            _ => {}
        }
        let plain = match row.style {
            Style::Heading => BLUE,
            Style::Code => PURPLE,
            Style::Quote => DIM,
            _ => INK,
        };
        // A run of the same kind at a time.
        let (text, mut from) = (row.text(), 0);
        while from < text.len() {
            let mark = row.marks[from];
            let n = row.marks[from..text.len()].iter().take_while(|&&k| k == mark).count();
            let colour = if mark & CODE != 0 { PURPLE } else { plain };
            let part = &text[from..from + n];
            if mark & BOLD != 0 && face == Face::Small {
                small(c, x + 1, y, part, colour);
            }
            x = c.text(x, y, face, part, colour, 8);
            from += n;
        }
        y += h;
    }
    c.shape(231, 8, 4, HEIGHT, 2, TRACK, 16, 1);
    c.shape(231, 8 + (HEIGHT - 30) * m.percent.min(100) as i32 / 100, 4, 30, 2, BLUE, 16, 1);
}

fn typing<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.card(12, 40, NI - 24, 40, 12, true);
    // The end of the text, if it's longer than the field.
    let mut shown = m.name.text();
    while !shown.is_empty() && text_w(Face::Big, shown, 8) > NI - 24 - 30 {
        shown = &shown[1..];
    }
    let end = if shown.is_empty() { 26 } else { c.text(26, 50, Face::Big, shown, INK, 8) };
    if m.cursor {
        c.fill(end + 1, 50, 2, 19, BLUE);
    }
    const LAYERS: [&[u8]; 3] = [b"abc", b"ABC", b"123 &()"];
    small(c, 16, 88, LAYERS[m.layer.min(2) as usize], if m.layer != 0 { BLUE } else { DIM });
    small_right(c, NI - 16, 88, b"Hold OCT- for ABC, OCT+ for 123", FAINT);
    textentry::draw_piano(c, 110, m.layer, m.held);
    small(c, 16, 160, b"The keys type. The last one deletes.", DIM);
}

const WORK_Y: i32 = 122;

fn work<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.card(12, 64, NI - 24, 84, 14, false);
    cut(c, 28, 76, NI - 56, Face::Big, m.name.text(), INK);
    cut(c, 28, 97, NI - 56, Face::Small, m.info.text(), DIM);
    c.shape(28, WORK_Y, NI - 56, 8, 4, TRACK, 16, 1);
    let w = (NI - 56) * m.percent.min(100) as i32 / 100;
    if w >= 8 {
        c.shape(28, WORK_Y, w, 8, 4, BLUE, 16, 1);
    }
}

fn scene<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.clear(0, 0, NI, NI);
    if m.page != Page::Reader {
        let right = text_w(Face::Small, m.right.text(), 8);
        cut(c, 16, 10, NI - 44 - right, Face::Big, m.title.text(), INK);
        small_right(c, NI - 16, 14, m.right.text(), DIM);
    }
    match m.page {
        Page::Message => {
            c.card(12, 64, NI - 24, 84, 14, false);
            cut(c, 28, 84, NI - 56, Face::Big, m.name.text(), INK);
            cut(c, 28, 107, NI - 56, Face::Small, m.info.text(), DIM);
        }
        Page::List => list(c, m),
        Page::File => file(c, m),
        Page::Reader => reader(c, m),
        Page::Typing => typing(c, m),
        Page::Work => work(c, m),
    }
    c.draw_bar(m.bar.text(), m.bar_colour, m.keys.text());
}

pub struct Look {
    /// What's on the screen, or None before the first drawing.
    last: Option<Model>,
}

impl Look {
    pub const fn new() -> Look {
        Look { last: None }
    }

    /// Marks what differs from what's on the screen.
    fn mark<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model) {
        let last = match &self.last {
            Some(l) if l.page == m.page => l,
            _ => {
                c.forget();
                c.mark(0, 0, NI, NI);
                return;
            }
        };
        if (last.bar, last.bar_colour, last.keys) != (m.bar, m.bar_colour, m.keys) {
            c.mark(0, BAR_Y, NI, NI - BAR_Y);
        }
        if (last.title, last.right) != (m.title, m.right) {
            c.mark(0, 0, NI, ROW_Y - 6);
        }
        match m.page {
            Page::List => {
                for i in 0..LIST_ROWS {
                    let marked = |m: &Model| m.marked == i;
                    if last.rows[i] != m.rows[i] || marked(last) != marked(m) {
                        c.mark(0, ROW_Y - 6 + i as i32 * ROW_STEP, NI, ROW_STEP + 6);
                    }
                }
                if last.info != m.info {
                    c.mark(0, 56, NI, 24);
                }
                if (last.up, last.down) != (m.up, m.down) {
                    c.mark(NI / 2 - 8, ROW_Y - 6, 16, 8);
                    c.mark(NI / 2 - 8, BAR_Y - 6, 16, 6);
                }
            }
            Page::File => {
                if (last.kind, last.name) != (m.kind, m.name) {
                    c.mark(12, 38, NI - 24, 32);
                }
                if last.peaks != m.peaks {
                    c.mark(WAVE_X, WAVE_Y, 192, WAVE_H);
                } else if last.played != m.played {
                    // Only what's played since.
                    let (a, b) = (last.played.min(m.played) as i32, last.played.max(m.played) as i32);
                    let from = if m.kind == Kind::Song { (a * 3 - 6).max(0) } else { a * 3 };
                    c.mark(WAVE_X + from, WAVE_Y, (b * 3 + 6).min(192) - from, WAVE_H);
                }
                if (last.info, last.info2) != (m.info, m.info2) {
                    c.mark(WAVE_X - 4, 112, 200, 18);
                }
                if last.why != m.why {
                    c.mark(0, BUTTON_Y + 28, NI, 24);
                }
                for i in 0..m.buttons.len() {
                    let of = |m: &Model| (m.buttons[i], m.button == i, if m.button == i { m.percent } else { 0 });
                    if of(last) != of(m) {
                        let (x, y) = button_place(i);
                        c.mark(x - 1, y - 1, 72, 26);
                    }
                }
            }
            Page::Reader => {
                if last.lines != m.lines || last.text[..m.lines] != m.text[..m.lines] {
                    c.mark(0, 0, NI, BAR_Y);
                } else if last.percent != m.percent {
                    c.mark(228, 0, 12, BAR_Y);
                }
            }
            Page::Typing => {
                if (last.name, last.cursor) != (m.name, m.cursor) {
                    c.mark(12, 40, NI - 24, 40);
                }
                if (last.layer, last.held) != (m.layer, m.held) {
                    c.mark(0, 84, NI, 74);
                }
            }
            Page::Work | Page::Message => {
                if (last.name, last.info) != (m.name, m.info) {
                    c.mark(12, 64, NI - 24, WORK_Y - 66);
                }
                if last.percent != m.percent {
                    c.mark(26, WORK_Y - 2, NI - 52, 12);
                }
            }
        }
    }

    /// Draws what changed into a picture of the screen: for the tests.
    #[cfg(not(target_arch = "pi32v2"))]
    pub fn pieces<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model, to: &mut [u16]) {
        self.mark(c, m);
        self.last = Some(m.clone());
        while let Some(p) = c.piece(&mut |c| scene(c, m)) {
            for (i, b) in p.pixels.chunks_exact(2).enumerate() {
                let (x, y) = (p.x as usize + i % p.w as usize, p.y as usize + i / p.w as usize);
                to[y * N + x] = u16::from_be_bytes([b[0], b[1]]);
            }
        }
    }

    /// Draws and sends what changed.
    pub fn update<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model, hooks: &mut impl Hooks) {
        if self.last.as_ref() != Some(m) {
            self.mark(c, m);
            self.last = Some(m.clone());
        }
        c.render(&mut |c| scene(c, m), hooks);
    }
}

pub const NOTE_BAD: u16 = RED;
pub const NOTE_GOOD: u16 = GREEN;
pub const NOTE_CARE: u16 = ORANGE;
