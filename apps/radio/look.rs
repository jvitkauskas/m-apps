// SPDX-License-Identifier: MIT
//! What Radio shows, in the launcher's look: a [`Model`] of the screen, and [`Look`], which draws what changed of it, a
//! strip at a time.
use crate::words::Line;
use kit::canvas::{self, BAR_Y, BLUE, Canvas, DIM, FAINT, Face, GREEN, Hooks, INK, LINE, N, ORANGE, RED, WHITE, rgb, text_w};
use kit::textentry;

const NI: i32 = N as i32;
const HEART: u16 = rgb(232, 90, 84);
const TEAL: u16 = rgb(46, 160, 140);
const PURPLE: u16 = rgb(120, 96, 210);
const GOLD: u16 = rgb(240, 170, 40);
const GREY: u16 = rgb(110, 130, 156);

pub const LIST_ROWS: usize = 5;
const ROW_Y: i32 = 38;
const ROW_STEP: i32 = 32;
const CARD: (i32, i32, i32, i32) = (12, 38, NI - 24, 148);
const STATE_Y: i32 = 148;

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Heart,
    Clock,
    Popular,
    Globe,
    Genre,
    Find,
    Station,
    Playing,
    More,
}

#[derive(Clone, Copy, PartialEq)]
pub struct ListRow {
    pub icon: Icon,
    pub name: Line,
    pub detail: Line,
    pub favorite: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    /// Only a few words in the middle: `name` and `info`.
    Message,
    List,
    Typing,
    Player,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Quiet,
    Playing,
    Busy,
    Bad,
    Recording,
}

/// All that's on the screen.
#[derive(Clone, PartialEq)]
pub struct Model {
    pub page: Page,
    pub title: Line,
    pub right: Line,
    /// The list's rows, and the one marked.
    pub rows: [Option<ListRow>; LIST_ROWS],
    pub marked: usize,
    pub up: bool,
    pub down: bool,
    /// The station, the words of a message or an empty list, or what's typed; and what's under it.
    pub name: Line,
    pub info: Line,
    pub favorite: bool,
    /// The song and who by.
    pub song: Line,
    pub artist: Line,
    pub state: Line,
    pub tone: Tone,
    pub hint: Line,
    /// Typing.
    pub layer: u32,
    pub held: u32,
    pub cursor: bool,
    pub bar: Line,
    pub bar_colour: u16,
    pub keys: Line,
}

impl Model {
    pub const fn new() -> Model {
        Model {
            page: Page::Message, title: Line::EMPTY, right: Line::EMPTY, rows: [None; LIST_ROWS], marked: 0, up: false,
            down: false, name: Line::EMPTY, info: Line::EMPTY, favorite: false, song: Line::EMPTY, artist: Line::EMPTY,
            state: Line::EMPTY, tone: Tone::Quiet, hint: Line::EMPTY, layer: 0, held: 0, cursor: false,
            bar: Line::EMPTY, bar_colour: DIM, keys: Line::EMPTY,
        }
    }
}

fn small<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, s: &[u8], colour: u16) {
    c.text(x, y, Face::Small, s, colour, 8);
}

fn small_right<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, s: &[u8], colour: u16) {
    small(c, x - text_w(Face::Small, s, 8), y, s, colour);
}

fn cut<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, w: i32, face: Face, s: &[u8], colour: u16) {
    let mut room = [0u8; 64];
    let s = canvas::fit(face, s, w, &mut room);
    c.text(x, y, face, s, colour, 8);
}

fn heart<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, colour: u16) {
    c.shape(x, y, 7, 7, 3, colour, 16, 1);
    c.shape(x + 5, y, 7, 7, 3, colour, 16, 1);
    for i in 0..6 {
        c.fill(x + i, y + 4 + i, 12 - 2 * i, 1, colour);
    }
}

fn icon<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, icon: Icon) {
    let colour = match icon {
        Icon::Heart => HEART,
        Icon::Clock => ORANGE,
        Icon::Popular => GOLD,
        Icon::Globe | Icon::More => BLUE,
        Icon::Genre => PURPLE,
        Icon::Find => TEAL,
        Icon::Station => GREY,
        Icon::Playing => GREEN,
    };
    c.shape(x, y, 22, 22, 6, colour, 16, 1);
    match icon {
        Icon::Heart => heart(c, x + 5, y + 6, WHITE),
        Icon::Clock => {
            c.shape(x + 4, y + 4, 14, 14, 7, WHITE, 16, 1);
            c.fill(x + 10, y + 7, 2, 5, colour);
            c.fill(x + 10, y + 10, 5, 2, colour);
        }
        Icon::Popular => {
            for (i, h) in [5, 9, 13].into_iter().enumerate() {
                c.fill(x + 4 + i as i32 * 5, y + 17 - h, 4, h, WHITE);
            }
        }
        Icon::Globe => {
            c.shape(x + 4, y + 4, 14, 14, 7, WHITE, 16, 1);
            c.shape(x + 8, y + 4, 6, 14, 3, colour, 16, 1);
            c.shape(x + 9, y + 4, 4, 14, 2, WHITE, 16, 1);
            c.fill(x + 4, y + 10, 14, 1, colour);
        }
        Icon::Genre => {
            c.fill(x + 10, y + 4, 2, 12, WHITE);
            c.fill(x + 12, y + 4, 5, 3, WHITE);
            c.shape(x + 5, y + 12, 7, 6, 3, WHITE, 16, 1);
        }
        Icon::Find => {
            c.shape(x + 4, y + 4, 11, 11, 5, WHITE, 16, 1);
            c.shape(x + 6, y + 6, 7, 7, 3, colour, 16, 1);
            for i in 0..5 {
                c.fill(x + 12 + i, y + 12 + i, 2, 2, WHITE);
            }
        }
        Icon::Station | Icon::Playing => {
            for (i, h) in [4, 8, 12].into_iter().enumerate() {
                c.fill(x + 6 + i as i32 * 4, y + 11 - h / 2, 2, h, WHITE);
            }
        }
        Icon::More => {
            for i in 0..3 {
                c.shape(x + 4 + i * 5, y + 9, 4, 4, 2, WHITE, 16, 1);
            }
        }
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
        let mut right = 224 - text_w(Face::Small, detail, 8);
        small(c, right, y + 7, detail, DIM);
        if !detail.is_empty() {
            right -= 6;
        }
        if row.favorite {
            right -= 12;
            heart(c, right, y + 8, HEART);
            right -= 6;
        }
        cut(c, 44, y + 7, right - 44, Face::Small, row.name.text(), INK);
    }
    if m.rows[0].is_none() {
        cut(c, 16, 60, NI - 32, Face::Small, m.name.text(), INK);
        cut(c, 16, 80, NI - 32, Face::Small, m.info.text(), DIM);
    }
    if m.up {
        chevron(c, ROW_Y - 5, true);
    }
    if m.down {
        chevron(c, BAR_Y - 5, false);
    }
}

fn player<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.card(CARD.0, CARD.1, CARD.2, CARD.3, 14, false);
    cut(c, 26, 50, 168, Face::Big, m.name.text(), INK);
    heart(c, 202, 54, if m.favorite { HEART } else { LINE });
    cut(c, 26, 72, 188, Face::Small, m.info.text(), DIM);
    c.fill(26, 94, 188, 1, LINE);
    cut(c, 26, 104, 188, Face::Big, m.song.text(), INK);
    cut(c, 26, 125, 188, Face::Small, m.artist.text(), INK);
    let colour = match m.tone {
        Tone::Quiet => DIM,
        Tone::Playing => GREEN,
        Tone::Busy => ORANGE,
        Tone::Bad | Tone::Recording => RED,
    };
    if m.tone == Tone::Playing {
        for (i, h) in [6, 12, 9, 14].into_iter().enumerate() {
            c.fill(26 + i as i32 * 4, STATE_Y + 18 - h, 3, h, colour);
        }
    } else {
        c.shape(26, STATE_Y + 6, 12, 12, if m.tone == Tone::Recording { 6 } else { 3 }, colour, 16, 1);
    }
    let hint = m.hint.text();
    let w = text_w(Face::Small, hint, 8);
    cut(c, 48, STATE_Y + 5, 214 - 48 - w - 4, Face::Small, m.state.text(), colour);
    small(c, 214 - w, STATE_Y + 5, hint, FAINT);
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

fn scene<const H: usize>(c: &mut Canvas<H>, m: &Model) {
    c.clear(0, 0, NI, NI);
    let right = text_w(Face::Small, m.right.text(), 8);
    cut(c, 16, 10, NI - 44 - right, Face::Big, m.title.text(), INK);
    small_right(c, NI - 16, 14, m.right.text(), DIM);
    match m.page {
        Page::Message => {
            c.card(12, 64, NI - 24, 84, 14, false);
            cut(c, 28, 84, NI - 56, Face::Big, m.name.text(), INK);
            cut(c, 28, 107, NI - 56, Face::Small, m.info.text(), DIM);
        }
        Page::List => list(c, m),
        Page::Player => player(c, m),
        Page::Typing => typing(c, m),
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
        let words = (last.name, last.info) != (m.name, m.info);
        match m.page {
            Page::Message => {
                if words {
                    c.mark(12, 64, NI - 24, 84);
                }
            }
            Page::List => {
                for i in 0..LIST_ROWS {
                    let marked = |m: &Model| m.marked == i && m.rows[i].is_some();
                    if last.rows[i] != m.rows[i] || marked(last) != marked(m) {
                        c.mark(0, ROW_Y - 6 + i as i32 * ROW_STEP, NI, ROW_STEP + 6);
                    }
                }
                if words && (last.rows[0].is_none() || m.rows[0].is_none()) {
                    c.mark(0, 56, NI, 44);
                }
                if (last.up, last.down) != (m.up, m.down) {
                    c.mark(NI / 2 - 8, ROW_Y - 6, 16, 8);
                    c.mark(NI / 2 - 8, BAR_Y - 6, 16, 6);
                }
            }
            Page::Player => {
                if words || last.favorite != m.favorite {
                    c.mark(20, 48, 200, 44);
                }
                if (last.song, last.artist) != (m.song, m.artist) {
                    c.mark(20, 98, 200, 46);
                }
                if (last.state, last.tone, last.hint) != (m.state, m.tone, m.hint) {
                    c.mark(20, STATE_Y, 200, 24);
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
        }
    }

    /// Draws what changed into a picture of the screen: for the tests.
    #[cfg(not(target_arch = "pi32v2"))]
    #[allow(dead_code)]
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
