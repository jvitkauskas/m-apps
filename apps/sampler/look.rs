// SPDX-License-Identifier: MIT
//! What the sampler shows. The top line, the sound, where it goes, the knobs and the keys are always in the same
//! places; the piano takes the knobs' place while a name is typed. It's in the launcher's colours, or in those of the
//! firmware that opened it.
//!
//! What changed is drawn again a strip at a time, as there's no room for a picture of the whole screen beside the ring:
//! `scene` draws all of it, and `Look` says which parts are new. It only draws, so it also draws on a computer
//! (tests/sampler_host.rs).
use crate::take::{COLUMNS, Detail, Edit, Overview, RATE, View, height, share};
use crate::fonts::{FONT_L, FONT_S};
use kit::canvas::{self, Canvas, GREEN, Hooks, N, mix, rgb};
use kit::font::{FONT_B, FONT_XS, Font};
use kit::keys;
use kit::textentry::{NOTHING, char_for};

pub const ROWS: usize = 32;
pub type Strip = Canvas<ROWS>;

const W: i32 = N as i32;
const TOP_H: i32 = 24;
/// The line under the top one, by its capitals' middle, as all the text is placed.
const HEAD: i32 = 35;
const BODY_Y: i32 = 46;
const BODY_H: i32 = 96;
const WAVE_X: i32 = (W - COLUMNS as i32) / 2;
const WAVE_TOP: i32 = 56;
const WAVE_H: i32 = 74;
const WAVE_MID: i32 = WAVE_TOP + WAVE_H / 2;
const WAVE_MOST: u32 = WAVE_H as u32 / 2 - 3;
/// What part of the take is shown, when it isn't all of it.
const PART_Y: i32 = 135;
const PART_LEAST: i32 = 6;
const SAY: i32 = 81;
const METER_Y: i32 = 110;
const METER_H: i32 = 14;
const SEGMENTS: i32 = 32;
const ROUTE: i32 = 149;
const LOW_Y: i32 = 157;
const LOW_H: i32 = 49;
const CELL_W: i32 = W / 4;
const BAR_W: i32 = 44;
const HINTS_Y: i32 = 208;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Starting,
    Ready,
    Recording,
    Edit,
    /// The name is typed.
    Naming,
    Saving,
    /// What went wrong, for good.
    Failed(&'static str),
}

#[derive(Clone, Copy)]
pub struct Model<'a> {
    /// The SMK-37, whose buttons have other names.
    pub smk: bool,
    pub state: State,
    pub connected: bool,
    pub streaming: bool,
    /// The loudest just now, 0 to 32768.
    pub level: u32,
    pub overview: &'a Overview,
    pub edit: Edit,
    pub view: View,
    pub detail: &'a Detail,
    /// Where it's being played, in frames.
    pub playing: Option<u32>,
    pub looping: bool,
    pub percent: u32,
    /// The most frames a recording has room for.
    pub room: u32,
    /// The file just saved.
    pub saved: &'a [u8],
    /// A firmware opened it (call.rs), and what it said of the place that asked: "T3", "EDIT" and "slice".
    pub called: bool,
    pub tag: &'a [u8],
    pub page: &'a [u8],
    pub purpose: &'a [u8],
    /// The name as it's typed, whether it's still the one it was given, and what the piano types: its layer, and the
    /// keys held.
    pub name: &'a [u8],
    pub given: bool,
    pub piano: (u32, u32),
    /// What to say, such as an error.
    pub warning: &'static str,
}

/// A line of text made here, cut at its room.
#[derive(Clone, Copy, PartialEq)]
struct Line {
    b: [u8; 40],
    n: usize,
}

impl Line {
    const fn new() -> Line {
        Line { b: [0; 40], n: 0 }
    }

    fn of(s: &[u8]) -> Line {
        Line::new().put(s)
    }

    fn put(mut self, s: &[u8]) -> Line {
        let k = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + k].copy_from_slice(&s[..k]);
        self.n += k;
        self
    }

    fn number(self, v: u32) -> Line {
        let line = if v >= 10 { self.number(v / 10) } else { self };
        line.put(&[b'0' + (v % 10) as u8])
    }

    /// Minutes and seconds, with `places` of a second's parts.
    fn time(self, frames: u32, places: u32) -> Line {
        let s = frames / RATE;
        let mut line = self.number(s / 60).put(&[b':', b'0' + (s % 60 / 10) as u8, b'0' + (s % 10) as u8]);
        let mut rest = frames % RATE;
        for i in 0..places {
            if i == 0 {
                line = line.put(b".");
            }
            rest *= 10;
            line = line.put(&[b'0' + (rest / RATE) as u8]);
            rest %= RATE;
        }
        line
    }

    fn text(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

/// The colours. A firmware gives its own as `look=`, nine numbers in hex: RGB565, in this order.
#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    bg: u16,
    panel: u16,
    panel2: u16,
    line: u16,
    faint: u16,
    dim: u16,
    text: u16,
    rec: u16,
    ink: u16,
}

/// The launcher's. Its background is canvas::back's, which this is near.
const LAUNCHER: Theme = Theme {
    bg: rgb(240, 243, 248),
    panel: canvas::WHITE,
    panel2: rgb(214, 224, 236),
    line: canvas::LINE,
    faint: canvas::FAINT,
    dim: canvas::DIM,
    text: canvas::INK,
    rec: canvas::RED,
    ink: canvas::BLUE,
};

/// The launcher's in Dark.
const DARK: Theme = Theme {
    bg: 0,
    panel: rgb(24, 28, 36),
    panel2: rgb(48, 56, 68),
    line: rgb(54, 64, 80),
    faint: rgb(122, 134, 148),
    dim: rgb(164, 176, 192),
    text: rgb(230, 236, 244),
    rec: rgb(240, 96, 88),
    ink: rgb(76, 154, 240),
};

impl Theme {
    /// None unless all nine are there.
    fn read(s: &[u8]) -> Option<Theme> {
        let mut c = [0u16; 9];
        let mut n = 0;
        for word in s.split(|&b| b == b' ') {
            if word.is_empty() || word.len() > 4 || n == c.len() {
                return None;
            }
            for &b in word {
                c[n] = c[n] << 4 | (b as char).to_digit(16)? as u16;
            }
            n += 1;
        }
        let [bg, panel, panel2, line, faint, dim, text, rec, ink] = c;
        (n == c.len()).then_some(Theme { bg, panel, panel2, line, faint, dim, text, rec, ink })
    }
}

/// A key, and what it does.
#[derive(Clone, Copy, PartialEq)]
struct Hint(&'static [u8], Line);
type Hints = [[Option<Hint>; 3]; 2];

#[derive(Clone, Copy, PartialEq)]
enum Body {
    /// One or two lines, and a meter: how much of it is lit, and what that is.
    Say([Line; 2], Option<(i32, &'static [u8], Line)>),
    Wave {
        /// The columns of the start and the end, which can be out of sight; None while recording.
        kept: Option<(i32, i32)>,
        part: Option<(i32, i32)>,
        cursor: Option<i32>,
    },
    /// The name typed, whether it's still the one it was given, and how long it is.
    Name(Line, bool, Line),
}

#[derive(Clone, Copy, PartialEq)]
enum Low {
    /// What knobs 1 to 4 are at, and where on their bars: from and to, in pixels, none when they do nothing.
    Knobs([Line; 4], [(i32, i32); 4]),
    /// What the piano types: its layer, and the keys held.
    Piano(u32, u32),
}

#[derive(Clone, Copy, PartialEq)]
struct Shown {
    /// The place that asked, "T3", and its page, if it said.
    tag: Line,
    page: Line,
    title: &'static [u8],
    right: Line,
    recording: bool,
    connected: bool,
    head: Line,
    note: Line,
    warned: bool,
    wave: [u8; COLUMNS],
    body: Body,
    route: [Line; 3],
    low: Low,
    hints: Hints,
}

/// A place in the take: "1.224 s", and minutes from one on.
fn at(frames: u32) -> Line {
    if frames >= 60 * RATE {
        return Line::new().time(frames, 1);
    }
    let ms = share(1000, frames % RATE, RATE);
    let digit = |by: u32| b'0' + (ms / by % 10) as u8;
    Line::new().number(frames / RATE).put(&[b'.', digit(100), digit(10), digit(1)]).put(b" s")
}

fn left(frames: u32) -> Line {
    let s = frames / RATE;
    let line = Line::new();
    let line = match s {
        3600.. => line.number(s / 3600).put(b" h ").number(s % 3600 / 60).put(b" min"),
        60.. => line.number(s / 60).put(b" min"),
        _ => line.number(s).put(b" s"),
    };
    line.put(b" left")
}

/// A level, 1 to 32768, under full, in dB: how many times it goes up by 1 dB to be full.
fn db(level: u32) -> Line {
    let (mut v, mut n) = (level.clamp(1, 32768) << 4, 0);
    while v < 30900 << 4 && n < 60 {
        v += v * 125 >> 10;
        n += 1;
    }
    match n {
        0 => Line::of(b"0 dB"),
        n => Line::of(b"-").number(n).put(b" dB"),
    }
}

fn shown(m: &Model) -> Shown {
    let frames = m.overview.frames;
    let edit = m.state == State::Edit;
    let view = if edit { m.view } else { View::whole(frames) };
    let mut wave = [0; COLUMNS];
    if edit || m.state == State::Recording && frames != 0 {
        let detail = if edit { m.detail.columns(&view) } else { None };
        // As it'll be saved.
        let gain = if edit { m.edit.gain(m.overview.peak(m.edit.start, m.edit.end)) as u32 } else { 4096 };
        for (i, h) in wave.iter_mut().enumerate() {
            let most = match detail {
                Some(d) => u32::from(d[i]),
                None => m.overview.peak(view.at(i), view.at(i + 1).max(view.at(i) + 1)),
            };
            *h = (height(most * (gain >> 4) >> 8) * WAVE_MOST >> 15) as u8;
        }
    }
    let (tag, sound) = (Line::of(cut(&FONT_B, m.tag, 40)), m.purpose);
    let one = |s: &[u8]| [Line::of(s), Line::new()];
    let level = || {
        let lit = share(SEGMENTS as u32, height(m.level), 32768) as i32;
        Some((lit, &b"level"[..], if lit == 0 { Line::of(b"-") } else { db(m.level) }))
    };
    let body = match m.state {
        State::Starting => Body::Say(one(b"Starting"), None),
        State::Failed(why) => Body::Say(one(why.as_bytes()), None),
        State::Ready if !m.connected => Body::Say(one(b"Connect a device"), level()),
        State::Ready if !m.streaming => {
            let name: &[u8] = if m.smk { b"SMK-37" } else { b"FM-1" };
            Body::Say([Line::of(b"Choose \"").put(name).put(b" Sampler\""), Line::of(b"as your output device")], level())
        }
        State::Ready => Body::Say(one(b"Press REC to record"), level()),
        State::Recording if frames == 0 || !m.streaming => Body::Say(one(b"Play something to record"), level()),
        State::Recording => Body::Wave { kept: None, part: None, cursor: None },
        State::Edit => Body::Wave {
            kept: Some((view.column(m.edit.start), view.column(m.edit.end))),
            part: (view.frames < frames).then(|| {
                let whole = View::whole(frames);
                let from = whole.column(view.from).min(COLUMNS as i32 - PART_LEAST);
                (from, (whole.column(view.from + view.frames) - from).max(PART_LEAST))
            }),
            cursor: m.playing.map(|p| view.column(p)).filter(|c| (0..=COLUMNS as i32).contains(c)),
        },
        State::Naming => Body::Name(Line::of(m.name), m.given, Line::new().number(m.name.len() as u32).put(b" of 20")),
        State::Saving => {
            let percent = m.percent.min(100);
            let lit = share(SEGMENTS as u32, percent, 100) as i32;
            Body::Say([Line::of(b"Saving"), Line::of(m.name)], Some((lit, b"to the card", Line::new().number(percent).put(b" %"))))
        }
    };
    let ready = m.state == State::Ready;
    let (head, note) = match m.state {
        State::Ready if !m.saved.is_empty() => (Line::of(b"Saved ").put(m.saved), Line::of(b"in /samples")),
        State::Recording => (Line::of(sound), left(m.room.saturating_sub(frames))),
        State::Edit => (Line::of(sound), match (m.edit.normalize, m.looping) {
            (true, true) => Line::of(b"normalized, loop"),
            (true, false) => Line::of(b"normalized"),
            (false, true) => Line::of(b"loop"),
            _ => Line::new(),
        }),
        State::Naming => (Line::of(b"save as"), Line::of(b"in /samples")),
        _ => (Line::of(sound), Line::of(if ready { b"new sample" } else { b"" })),
    };
    let head = if head.n == 0 { Line::of(b"sample") } else { head };
    let low = match m.state {
        State::Naming => Low::Piano(m.piano.0, m.piano.1),
        State::Edit => {
            // Both small enough for share().
            let along = |v: u32, of: u32| {
                let by = (32 - of.leading_zeros()).saturating_sub(16);
                share(BAR_W as u32, v >> by, (of >> by).max(1)) as i32
            };
            let most = (frames / COLUMNS as u32).max(1).ilog2();
            Low::Knobs(
                [at(m.edit.start), at(m.edit.end), Line::of(b"x").number(m.view.times()),
                 Line::of(if m.edit.mono { b"mono" } else { b"stereo" })],
                [(0, along(m.edit.start, frames)), (0, along(m.edit.end, frames)), (0, along(m.view.times().ilog2(), most)),
                 if m.edit.mono { (0, BAR_W / 2) } else { (BAR_W / 2, BAR_W) }],
            )
        }
        _ => Low::Knobs([Line::of(b"-"); 4], [(0, 0); 4]),
    };
    let (home, save, sel): (&[u8], &[u8], &[u8]) = if m.smk { (b"<", b">", b"FX") } else { (b"HOME", b"SAVE", b"SEL") };
    let hint = |key: &'static [u8], what: &[u8]| Some(Hint(key, Line::of(what)));
    let leave = Some(Hint(home, Line::of(if m.called { b"back" } else { b"leave" })));
    let hints = match m.state {
        State::Ready if m.streaming => [[hint(b"REC", b"record"), None, None], [leave, None, None]],
        State::Ready | State::Failed(_) => [[leave, None, None], [None; 3]],
        State::Recording => [[hint(b"REC", b"stop"), None, None], [None; 3]],
        State::Edit => [
            [hint(b"PLAY", if m.playing.is_some() { b"stop" } else { b"listen" }), hint(sel, b"normalize"), hint(b"SEQ", b"loop")],
            [hint(b"REC", b"again"), hint(save, b"save"), hint(home, b"back")],
        ],
        State::Naming => [
            [hint(b"OCT-", b"capitals"), hint(b"OCT+", b"digits"), None],
            [hint(save, b"save"), hint(home, b"back"), None],
        ],
        _ => [[None; 3]; 2],
    };
    let from = if tag.n == 0 { Line::of(sound) } else { tag.put(b" ").put(sound) };
    let made = if m.state == State::Naming || m.state == State::Saving { Line::of(m.name) } else { Line::of(b"new") };
    Shown {
        tag,
        page: Line::of(cut(&FONT_XS, m.page, 50)),
        title: match m.state {
            State::Recording => b"Recording",
            State::Naming => b"Name",
            _ => b"Sampler",
        },
        right: match m.state {
            State::Recording => Line::new().time(frames, 1),
            State::Edit | State::Naming | State::Saving => Line::new().time(m.edit.frames(), 2),
            State::Ready if m.connected => Line::of(b"USB"),
            State::Ready => Line::of(b"no USB"),
            _ => Line::new(),
        },
        recording: m.state == State::Recording,
        connected: ready && m.connected,
        head: if m.warning.is_empty() { head } else { Line::of(m.warning.as_bytes()) },
        note: if m.warning.is_empty() { note } else { Line::new() },
        warned: !m.warning.is_empty(),
        wave,
        body,
        route: [from, Line::of(b"sample"), made],
        low,
        hints,
    }
}

fn width(f: &Font, s: &[u8]) -> i32 {
    s.iter().map(|&c| i32::from(f.adv[f.glyph(c)])).sum()
}

/// Text cut to fit w.
fn cut<'a>(f: &Font, s: &'a [u8], w: i32) -> &'a [u8] {
    let mut n = s.len();
    while n > 0 && width(f, &s[..n]) > w {
        n -= 1;
    }
    &s[..n]
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Middle,
    Right,
}

/// Text with its capitals' middle at y.
fn text<const H: usize>(c: &mut Canvas<H>, f: &Font, side: Side, x: i32, y: i32, s: &[u8], colour: u16) -> i32 {
    let capital = &f.data[usize::from(f.off[f.glyph(b'H')])..];
    let top = y - i32::from(capital[1]) - i32::from(capital[2]) / 2;
    let w = width(f, s);
    let x = match side {
        Side::Left => x,
        Side::Middle => x - w / 2,
        Side::Right => x - w,
    };
    c.text_in(f, x, top, s, colour, 8);
    w
}

/// An outlined box, as LOOM-8 draws keys.
fn outline<const H: usize>(c: &mut Canvas<H>, (x, y, w, h): (i32, i32, i32, i32), r: i32, colour: u16, inside: u16) {
    c.shape(x, y, w, h, r, colour, 16, 1);
    c.shape(x + 1, y + 1, w - 2, h - 2, r - 1, inside, 16, 1);
}

fn top<const H: usize>(c: &mut Canvas<H>, s: &Shown, t: &Theme) {
    let mut x = 10;
    if s.tag.n != 0 {
        let w = (width(&FONT_B, s.tag.text()) + 8).max(24);
        c.shape(x, 4, w, 15, 7, t.ink, 16, 1);
        text(c, &FONT_B, Side::Middle, x + w / 2, 12, s.tag.text(), t.bg);
        x += w + 4;
    }
    if s.page.n != 0 {
        let w = width(&FONT_XS, s.page.text()) + 9;
        outline(c, (x, 4, w, 15), 3, t.dim, t.bg);
        text(c, &FONT_XS, Side::Middle, x + w / 2, 12, s.page.text(), t.dim);
        x += w + 6;
    }
    text(c, &FONT_B, Side::Left, x, 12, s.title, t.text);
    let w = text(c, if s.recording { &FONT_B } else { &FONT_S }, Side::Right, W - 4, 12, s.right.text(), t.text);
    if s.recording {
        c.shape(W - 4 - w - 14, 7, 9, 9, 4, t.rec, 16, 1);
    } else if s.connected {
        c.shape(W - 4 - w - 11, 8, 7, 7, 3, GREEN, 16, 1);
    }
}

fn body<const H: usize>(c: &mut Canvas<H>, s: &Shown, t: &Theme) {
    match &s.body {
        Body::Say([one, two], meter) => {
            if two.n == 0 {
                text(c, &FONT_B, Side::Middle, W / 2, SAY, cut(&FONT_B, one.text(), W - 8), t.text);
            } else {
                text(c, &FONT_B, Side::Middle, W / 2, SAY - 9, one.text(), t.text);
                text(c, &FONT_B, Side::Middle, W / 2, SAY + 9, two.text(), t.text);
            }
            let Some((lit, what, much)) = meter else { return };
            for i in 0..SEGMENTS {
                let colour = if i >= *lit { t.panel2 } else if i >= SEGMENTS - 2 && *what == b"level" { t.rec } else { t.ink };
                c.fill(WAVE_X + 4 + i * 6, METER_Y, 4, METER_H, colour);
            }
            text(c, &FONT_XS, Side::Left, WAVE_X + 4, METER_Y + 24, what, t.dim);
            text(c, &FONT_XS, Side::Right, W - WAVE_X - 6, METER_Y + 24, much.text(), t.text);
        }
        Body::Wave { kept, part, cursor } => {
            let columns = COLUMNS as i32;
            let (from, to) = kept.unwrap_or((0, columns));
            if kept.is_some() {
                let (a, b) = (from.clamp(0, columns), to.clamp(0, columns));
                c.fill(WAVE_X + a, WAVE_TOP, b - a, WAVE_H, mix(t.bg, t.ink, 5, 16));
            }
            for (i, &h) in s.wave.iter().enumerate() {
                let (i, h) = (i as i32, i32::from(h));
                let colour = match kept {
                    None => t.rec,
                    Some(_) if (from..to).contains(&i) => t.ink,
                    _ => t.faint,
                };
                c.fill(WAVE_X + i, WAVE_MID - h, 1, 2 * h + 1, colour);
            }
            if kept.is_some() {
                for x in [from, to - 1] {
                    if (0..columns).contains(&x) {
                        c.fill(WAVE_X + x, WAVE_TOP, 1, WAVE_H, t.text);
                        c.shape(WAVE_X + x - 2, WAVE_TOP - 4, 5, 5, 2, t.text, 16, 1);
                    }
                }
            }
            if let Some((x, w)) = part {
                c.fill(WAVE_X, PART_Y, columns, 3, t.panel2);
                c.fill(WAVE_X + x, PART_Y, *w, 3, t.dim);
            }
            if let Some(x) = cursor {
                c.fill(WAVE_X + (*x).min(columns - 2), WAVE_TOP, 2, WAVE_H, t.text);
            }
        }
        Body::Name(name, given, long) => {
            let name = name.text();
            let f = if width(&FONT_L, name) <= COLUMNS as i32 { &FONT_L } else { &FONT_B };
            let w = width(f, name);
            // The name it was given is marked, as what's typed takes its place.
            if *given {
                c.shape((W - w) / 2 - 7, 55, w + 14, 34, 5, t.panel2, 16, 1);
            }
            text(c, f, Side::Middle, W / 2, 72, name, t.text);
            if !*given {
                c.fill((W + w) / 2 + 2, 58, 2, 28, t.ink);
            }
            c.fill(WAVE_X, 96, COLUMNS as i32, 1, t.line);
            let hint: &[u8] = if *given { b"Type a name, or keep this one" } else { b"< to delete" };
            text(c, &FONT_S, Side::Middle, W / 2, 112, hint, t.dim);
            text(c, &FONT_XS, Side::Left, WAVE_X, 134, long.text(), t.dim);
        }
    }
}

fn route<const H: usize>(c: &mut Canvas<H>, s: &Shown, t: &Theme) {
    let mut x = W - 5;
    let mut after = false;
    for part in s.route.iter().rev().filter(|p| p.n != 0) {
        if after {
            text(c, &FONT_XS, Side::Middle, x - 6, ROUTE, b">", t.dim);
            x -= 12;
        }
        x -= text(c, &FONT_XS, Side::Right, x, ROUTE, part.text(), t.text);
        after = true;
    }
    c.fill(8, ROUTE, x - 14, 1, t.line);
}

fn low<const H: usize>(c: &mut Canvas<H>, s: &Shown, t: &Theme) {
    match &s.low {
        Low::Knobs(values, bars) => {
            c.shape(4, LOW_Y + 1, W - 8, LOW_H - 2, 5, t.panel, 16, 1);
            for (i, name) in [&b"start"[..], b"end", b"zoom", b"sound"].into_iter().enumerate() {
                let x = CELL_W * i as i32;
                if i != 0 {
                    c.fill(x, LOW_Y + 9, 1, 26, t.panel2);
                }
                let mid = x + CELL_W / 2;
                text(c, &FONT_XS, Side::Middle, mid, LOW_Y + 8, name, t.dim);
                let value = values[i].text();
                let f = if width(&FONT_B, value) <= CELL_W - 6 { &FONT_B } else { &FONT_XS };
                text(c, f, Side::Middle, mid, LOW_Y + 26, value, t.text);
                let (from, to) = bars[i];
                c.shape(mid - BAR_W / 2, LOW_Y + 40, BAR_W, 5, 2, t.panel2, 16, 1);
                if values[i].text() != b"-" {
                    let from = from.min(BAR_W - 5);
                    c.shape(mid - BAR_W / 2 + from, LOW_Y + 40, (to - from).max(5), 5, 2, t.ink, 16, 1);
                }
            }
        }
        Low::Piano(layer, held) => piano(c, *layer, *held, t),
    }
}

fn piano<const H: usize>(c: &mut Canvas<H>, layer: u32, held: u32, t: &Theme) {
    // From F.
    const BLACK: [bool; 12] = [false, true, false, true, false, true, false, false, true, false, true, false];
    // The black keys are the darker ones, on a light background too.
    let green = |c: u16| c >> 5 & 63;
    let light = green(t.bg) > green(t.text);
    let (blacks, on_black) = if light { (t.text, t.bg) } else { (t.panel, t.text) };
    let (naturals, on_white) = if light { (t.panel, t.text) } else { (t.dim, t.bg) };
    for black in [false, true] {
        let mut whites = 0;
        for k in 0..keys::PIANO {
            let is_black = BLACK[(k % 12) as usize];
            let x = 8 + whites * 14;
            whites += i32::from(!is_black);
            if is_black != black {
                continue;
            }
            let lit = held >> k & 1 != 0;
            let label = [match char_for(k, layer) {
                0 if black => b' ',
                0 => b'<',
                NOTHING => b' ',
                ch => ch,
            }];
            if black {
                c.shape(x - 7, LOW_Y + 1, 14, 29, 2, t.bg, 16, 1);
                c.shape(x - 6, LOW_Y + 1, 12, 28, 2, if lit { t.ink } else { blacks }, 16, 1);
                text(c, &FONT_XS, Side::Middle, x, LOW_Y + 20, &label, if lit { t.bg } else { on_black });
            } else {
                c.shape(x, LOW_Y + 1, 13, LOW_H - 2, 2, if lit { t.ink } else { naturals }, 16, 1);
                text(c, &FONT_XS, Side::Middle, x + 6, LOW_Y + 39, &label, if lit { t.bg } else { on_white });
            }
        }
    }
}

fn hints<const H: usize>(c: &mut Canvas<H>, s: &Shown, t: &Theme) {
    for (row, y) in s.hints.iter().zip([216, 232]) {
        let mut x = 6;
        for Hint(key, what) in row.iter().flatten() {
            let w = width(&FONT_XS, key) + 9;
            outline(c, (x, y - 7, w, 14), 3, t.text, t.bg);
            text(c, &FONT_XS, Side::Left, x + 5, y, key, t.text);
            x += w + 3;
            x += text(c, &FONT_S, Side::Left, x, y, what.text(), t.text) + 7;
        }
    }
}

/// All of the screen, of which the canvas keeps what it's drawing.
fn scene<const H: usize>(c: &mut Canvas<H>, s: &Shown, t: &Theme) {
    if *t == LAUNCHER {
        c.clear(0, 0, W, W);
    } else {
        c.fill(0, 0, W, W, t.bg);
    }
    top(c, s, t);
    let w = text(c, &FONT_S, Side::Right, W - 10, HEAD, s.note.text(), t.dim);
    let head = cut(&FONT_B, s.head.text(), W - 26 - w);
    text(c, &FONT_B, Side::Left, 10, HEAD, head, if s.warned { t.rec } else { t.text });
    body(c, s, t);
    route(c, s, t);
    low(c, s, t);
    hints(c, s, t);
}

/// What's on the screen.
pub struct Look {
    last: Option<Shown>,
    theme: Theme,
}

impl Look {
    pub const fn new() -> Look {
        Look { last: None, theme: LAUNCHER }
    }

    /// Takes on the theme the launcher said.
    pub fn themed(&mut self) {
        if canvas::dark() {
            (self.theme, self.last) = (DARK, None);
        }
    }

    /// Takes on a firmware's colours, if they're nine as Theme has them: those very ones, whatever the launcher said.
    pub fn dress(&mut self, look: &[u8]) {
        if let Some(theme) = Theme::read(look) {
            canvas::set_dark(false);
            (self.theme, self.last) = (theme, None);
        }
    }

    /// What's new since the last call, marked to be drawn.
    fn mark<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model) -> Shown {
        let new = shown(m);
        match &self.last {
            None => {
                c.forget();
                c.mark(0, 0, W, W);
            }
            Some(old) => {
                if (new.tag, new.page, new.title) != (old.tag, old.page, old.title) {
                    c.mark(0, 0, W, TOP_H);
                } else if (new.right, new.recording, new.connected) != (old.right, old.recording, old.connected) {
                    c.mark(W / 2 + 30, 0, W / 2 - 30, TOP_H);
                }
                if (new.head, new.note, new.warned) != (old.head, old.note, old.warned) {
                    c.mark(0, TOP_H, W, BODY_Y - TOP_H);
                }
                mark_body(c, &new, old);
                if new.route != old.route {
                    c.mark(0, BODY_Y + BODY_H, W, LOW_Y - BODY_Y - BODY_H);
                }
                match (&new.low, &old.low) {
                    (Low::Knobs(a, p), Low::Knobs(b, q)) => {
                        for i in (0..4).filter(|&i| (a[i], p[i]) != (b[i], q[i])) {
                            c.mark(CELL_W * i as i32 + 2, LOW_Y + 16, CELL_W - 4, LOW_H - 18);
                        }
                    }
                    (a, b) if a == b => {}
                    _ => c.mark(0, LOW_Y, W, LOW_H),
                }
                if new.hints != old.hints {
                    c.mark(0, HINTS_Y, W, W - HINTS_Y);
                }
            }
        }
        self.last = Some(new);
        new
    }

    /// Draws what changed and sends it, up to the canvas's budget; what's left goes next time.
    pub fn update<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model, hooks: &mut impl Hooks) {
        let (new, theme) = (self.mark(c, m), self.theme);
        c.render(&mut |c| scene(c, &new, &theme), hooks);
    }

    /// As update, giving each piece to `to` instead of the screen: the tests' way to see it.
    #[cfg(not(target_arch = "pi32v2"))]
    pub fn pieces<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model, to: &mut dyn FnMut(kit::canvas::Piece<'_>)) {
        let (new, theme) = (self.mark(c, m), self.theme);
        while let Some(p) = c.piece(&mut |c| scene(c, &new, &theme)) {
            to(p);
        }
    }
}

fn mark_body<const H: usize>(c: &mut Canvas<H>, new: &Shown, old: &Shown) {
    match (&new.body, &old.body) {
        (Body::Say(a, Some(p)), Body::Say(b, Some(q))) if p.1 == q.1 => {
            if a != b {
                c.mark(0, BODY_Y, W, METER_Y - BODY_Y);
            }
            if p != q {
                c.mark(WAVE_X, METER_Y, COLUMNS as i32, METER_H);
                c.mark(W / 2, METER_Y + METER_H, W / 2, BODY_Y + BODY_H - METER_Y - METER_H);
            }
        }
        (Body::Wave { kept: a, part: p, cursor: x }, Body::Wave { kept: b, part: q, cursor: y }) if a.is_some() == b.is_some() => {
            // What a column looks like: how high, whether it's kept, and whether it's where that starts or ends.
            let column = |s: &Shown, kept: &Option<(i32, i32)>, i: usize| {
                let (x, (from, to)) = (i as i32, kept.unwrap_or((0, COLUMNS as i32)));
                (s.wave[i], (from..to).contains(&x), x == from || x == to - 1)
            };
            // From the first column that's new to the last, and the ends' round tops.
            let mut is_new = (0..COLUMNS).filter(|&i| column(new, a, i) != column(old, b, i));
            if let Some(first) = is_new.next() {
                let last = is_new.next_back().unwrap_or(first);
                c.mark(WAVE_X + first as i32 - 4, WAVE_TOP - 6, (last - first) as i32 + 9, WAVE_H + 6);
            }
            if p != q {
                c.mark(WAVE_X, PART_Y, COLUMNS as i32, 3);
            }
            if x != y {
                for x in [x, y].into_iter().flatten() {
                    c.mark(WAVE_X + (*x).min(COLUMNS as i32 - 2), WAVE_TOP, 2, WAVE_H);
                }
            }
        }
        (a, b) if a == b => {}
        _ => c.mark(0, BODY_Y, W, BODY_H),
    }
}
