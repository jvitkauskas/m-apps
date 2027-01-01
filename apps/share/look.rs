// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! What Card Share shows, in the launcher's look: the SD card, waves, and a laptop, after USB Disk's, with the address to
//! type in a panel below.
//!
//! There's no room for a picture of the whole screen, as the network's buffers need it, so what changed is drawn again a
//! strip at a time (kit::canvas's `piece`): `scene` draws all of it, and `Look` says which parts are new. It only draws,
//! so it also draws on a computer (tests/share_look_host.rs).
#[path = "art.rs"]
mod art;

use crate::network;
use crate::wifilist::until_zero;
use kit::canvas::{BLUE, Canvas, DIM, Face, Hooks, INK, LINE, N, ORANGE, RED, TRACK, dark, fit, rgb, text_w, tone};

/// The strip's rows: its 15 KB are outside the app's slot.
pub const ROWS: usize = 32;
pub type Strip = Canvas<ROWS>;

const W: i32 = N as i32;

// Where things go.
const TOP_Y: i32 = 12;
const CARD_X: i32 = 16;
const CARD_Y: i32 = 44;
const WAVES_X: i32 = 78;
const WAVES_Y: i32 = CARD_Y + 9;
const LAPTOP_X: i32 = 124;
const LAPTOP_Y: i32 = CARD_Y - 1;
/// The laptop's screen.
const LCD_X: i32 = LAPTOP_X + 14;
const LCD_Y: i32 = LAPTOP_Y + 4;
const LCD_W: i32 = 72;
const LCD_H: i32 = 48;
const BAR_X: i32 = LCD_X + LCD_W / 2 - 20;
const BAR_Y: i32 = LCD_Y + LCD_H / 2 + 12;
const PANEL_X: i32 = 12;
const PANEL_Y: i32 = 118;
const PANEL_W: i32 = 216;
const PANEL_H: i32 = 74;
const WORDS_X: i32 = PANEL_X + 14;
const WORDS_W: i32 = PANEL_W - 28;
/// How long each step of what moves lasts.
const STEP_MS: u32 = 150;
/// Less than this in KB/s isn't shown as copying: a computer asks now and then whether the drive is still there.
const QUIET_KBS: u32 = 2;

/// The laptop's screen, in its picture. It's dark in Dark.
const SCREEN: u16 = rgb(236, 243, 251);

/// A picture as runs of one colour, a row at a time: `runs` is (length, colour) pairs, `rows` where each row's start.
pub struct Runs {
    w: i32,
    h: i32,
    rows: &'static [u16],
    runs: &'static [u8],
    /// Each colour, and its alpha out of 15.
    colours: &'static [(u16, u8)],
}

impl Runs {
    /// In its own colours, or all in one.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn draw<const H: usize>(&self, c: &mut Canvas<H>, x: i32, y: i32, tint: Option<u16>) {
        let tint = tint.map(tone);
        for (r, ends) in self.rows.windows(2).enumerate() {
            let mut px = x;
            for run in self.runs[2 * usize::from(ends[0])..2 * usize::from(ends[1])].chunks_exact(2) {
                let (mut colour, alpha) = self.colours[usize::from(run[1])];
                if colour == SCREEN && dark() {
                    colour = rgb(16, 22, 32);
                }
                let n = i32::from(run[0]);
                if alpha != 0 {
                    for i in px..px + n {
                        c.blend(i, y + r as i32, tint.unwrap_or(colour), (u32::from(alpha) * 17 + 8) >> 4);
                    }
                }
                px += n;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Starting,
    NoCard,
    NotFat,
    NoNetworks,
    Joining,
    Failed,
    /// It didn't join, and tries again soon.
    Again,
    Serving,
    Leaving,
}

/// What there is to show.
#[derive(Clone, Copy)]
pub struct Model {
    pub state: State,
    /// 2 is the SMK-37, whose keys have other names.
    pub board: u32,
    pub ssid: [u8; 33],
    /// How far joining has got: network's STEP_*.
    pub step: u8,
    /// Why it didn't join.
    pub why: &'static str,
    pub ip: u32,
    /// Computers' connections open now.
    pub clients: u32,
    /// Lately, in KB/s.
    pub read_kbs: u32,
    pub write_kbs: u32,
    /// Since it started.
    pub read_kb: u32,
    pub written_kb: u32,
}

impl Model {
    pub const fn new(board: u32) -> Model {
        Model {
            state: State::Starting, board, ssid: [0; 33], step: 0, why: "", ip: 0, clients: 0, read_kbs: 0, write_kbs: 0,
            read_kb: 0, written_kb: 0,
        }
    }

    fn connected(&self) -> bool {
        self.state == State::Serving && self.clients != 0
    }

    /// 1 while the computer reads, -1 while it writes.
    fn flow(&self) -> i32 {
        if !self.connected() || self.read_kbs.max(self.write_kbs) < QUIET_KBS {
            0
        } else if self.read_kbs > self.write_kbs {
            1
        } else {
            -1
        }
    }

    fn failed(&self) -> bool {
        matches!(self.state, State::NoCard | State::NotFat | State::NoNetworks | State::Failed | State::Again)
    }
}

/// A line of text made here, cut at its room.
#[derive(Clone, Copy, PartialEq)]
struct Line {
    b: [u8; 48],
    n: usize,
}

impl Line {
    const fn new() -> Line {
        Line { b: [0; 48], n: 0 }
    }

    fn put(mut self, s: &[u8]) -> Line {
        let k = s.len().min(self.b.len() - self.n);
        self.b[self.n..self.n + k].copy_from_slice(&s[..k]);
        self.n += k;
        self
    }

    fn number(self, mut v: u32) -> Line {
        let (mut tmp, mut k) = ([0u8; 10], 10);
        loop {
            k -= 1;
            tmp[k] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.put(&tmp[k..])
    }

    fn ip(self, ip: u32) -> Line {
        let part = |i: u32| ip >> (8 * i) & 255;
        self.number(part(3)).put(b".").number(part(2)).put(b".").number(part(1)).put(b".").number(part(0))
    }

    /// KB, MB, or GB with a tenth.
    fn size(self, kb: u32) -> Line {
        if kb < 1024 {
            return self.number(kb).put(b" KB");
        }
        let mb = kb / 1024;
        if mb < 1024 {
            return self.number(mb).put(b" MB");
        }
        self.number(mb / 1024).put(&[b'.', b'0' + (mb % 1024 * 10 / 1024) as u8]).put(b" GB")
    }

    fn text(&self) -> &[u8] {
        &self.b[..self.n]
    }
}

/// What the laptop's screen shows.
#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Dim,
    Folder,
    Cross,
}

/// What's on the screen, part by part, so that only the parts that changed are drawn again.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    network: Line,
    waves: [u16; 4],
    sign: Sign,
    /// Where the piece running along the bar under the folder is, and its colour.
    bar: Option<(i32, u16)>,
    title: Line,
    title_colour: u16,
    speed: Line,
    speed_colour: u16,
    lines: [Line; 2],
    note: &'static [u8],
    leave: &'static [u8],
}

fn shown(m: &Model, phase: u32) -> Shown {
    let flow = m.flow();
    let colour = if flow > 0 { BLUE } else { ORANGE };
    let ssid = Line::new().put(kit::plain::name(until_zero(&m.ssid), &mut [0; 64]));
    let say = |s: &[u8]| Line::new().put(s);
    let mut waves = [LINE; 4];
    if m.state == State::Joining {
        // One more for each step done.
        waves[..(usize::from(m.step) + 1).min(4)].fill(BLUE);
    } else if flow != 0 {
        // Away from the card while it's read, towards it while it's written.
        let at = (phase % 4) as usize;
        waves[if flow > 0 { at } else { 3 - at }] = colour;
    } else if m.connected() {
        waves = [BLUE; 4];
    }
    let (title, lines) = match m.state {
        State::Starting => (say(b"Starting"), [say(b"Getting the card ready"), say(b"")]),
        State::NoCard => (say(b"No card found"), [say(b"Check the card,"), say(b"then start Card Share again")]),
        State::NotFat => (say(b"Can't read the card"), [say(b"It has to be FAT32."), say(b"Formatting it erases it")]),
        State::NoNetworks => {
            (say(b"No WiFi network"), [say(b"Add one with the WiFi app,"), say(b"then start Card Share again")])
        }
        State::Joining => (
            say(b"Joining"),
            [
                ssid,
                say(match m.step {
                    network::STEP_RADIO => b"Starting the radio",
                    network::STEP_FINDING => b"Looking for the network",
                    network::STEP_KEY => b"Making the key",
                    network::STEP_JOINING => b"Joining the network",
                    _ => b"Getting an address",
                }),
            ],
        ),
        State::Failed | State::Again => (say(b"Couldn't join"), [ssid, say(m.why.as_bytes())]),
        State::Serving if m.clients == 0 => (
            say(b"smb://fm-1.local"),
            [say(b"or smb://").ip(m.ip), say(b"Finder: Go > Connect to Server")],
        ),
        State::Serving => (
            say(if flow > 0 {
                b"Reading"
            } else if flow < 0 {
                b"Writing"
            } else {
                b"Connected"
            }),
            [
                say(b"fm-1.local or ").ip(m.ip),
                Line::new().size(m.read_kb).put(b" read, ").size(m.written_kb).put(b" written"),
            ],
        ),
        State::Leaving => (say(b"Leaving"), [say(b"Back to the menu"), say(b"")]),
    };
    let leave: &[u8] = if m.board == 2 { b"SEQ REC EXIT" } else { b"HOME EXIT" };
    Shown {
        network: if m.state == State::Serving { ssid } else { Line::new() },
        waves,
        sign: if m.failed() {
            Sign::Cross
        } else if m.connected() {
            Sign::Folder
        } else {
            Sign::Dim
        },
        bar: if flow != 0 { Some(((phase % 5) as i32 * 7, colour)) } else { None },
        title,
        title_colour: if m.failed() {
            RED
        } else if m.state == State::Serving && m.clients == 0 {
            BLUE
        } else {
            INK
        },
        speed: if flow != 0 { Line::new().number(m.read_kbs.max(m.write_kbs)).put(b" KB/s") } else { Line::new() },
        speed_colour: colour,
        lines,
        note: match m.state {
            State::Serving if m.clients == 0 => b"Connect as Guest",
            State::Serving => b"Eject before leaving",
            State::Again => b"Trying again",
            _ => b"",
        },
        // Only while it's listened to.
        leave: if matches!(m.state, State::Serving | State::Again) { leave } else { b"" },
    }
}

fn cut<const H: usize>(c: &mut Canvas<H>, x: i32, y: i32, w: i32, s: &Line, colour: u16, right: bool) {
    let mut room = [0u8; 64];
    let t = fit(Face::Small, s.text(), w, &mut room);
    let x = if right { x + w - text_w(Face::Small, t, 8) } else { x };
    c.text(x, y, Face::Small, t, colour, 8);
}

/// All of the screen, of which the canvas keeps what it's drawing.
fn scene<const H: usize>(c: &mut Canvas<H>, s: &Shown) {
    c.clear(0, 0, W, W);
    c.text(16, TOP_Y, Face::Big, b"Card Share", INK, 8);
    cut(c, 116, TOP_Y + 3, W - 116 - 14, &s.network, DIM, true);

    art::SD_CARD.draw(c, CARD_X, CARD_Y, None);
    for (wave, colour) in [&art::WAVE_0, &art::WAVE_1, &art::WAVE_2, &art::WAVE_3].into_iter().zip(s.waves) {
        wave.draw(c, WAVES_X, WAVES_Y, Some(colour));
    }
    art::LAPTOP.draw(c, LAPTOP_X, LAPTOP_Y, None);
    let (sign, up) = match s.sign {
        Sign::Dim => (&art::FOLDER_DIM, 4),
        Sign::Folder => (&art::FOLDER, 4),
        Sign::Cross => (&art::CROSS, 0),
    };
    sign.draw(c, LCD_X + (LCD_W - sign.w) / 2, LCD_Y + (LCD_H - sign.h) / 2 - up, None);
    if let Some((at, colour)) = s.bar {
        c.shape(BAR_X, BAR_Y, 40, 4, 2, TRACK, 16, 1);
        c.shape(BAR_X + at, BAR_Y, 12, 4, 2, colour, 16, 1);
    }

    c.card(PANEL_X, PANEL_Y, PANEL_W, PANEL_H, 12, false);
    c.text(WORDS_X, PANEL_Y + 8, Face::Big, s.title.text(), s.title_colour, 8);
    let speed = s.speed.text();
    c.text(WORDS_X + WORDS_W - text_w(Face::Big, speed, 8), PANEL_Y + 8, Face::Big, speed, s.speed_colour, 8);
    cut(c, WORDS_X, PANEL_Y + 32, WORDS_W, &s.lines[0], INK, false);
    cut(c, WORDS_X, PANEL_Y + 50, WORDS_W, &s.lines[1], DIM, false);

    c.draw_bar(s.note, DIM, s.leave);
}

/// What's on the screen, and what moves on it.
pub struct Look {
    last: Option<Shown>,
    phase: u32,
    ms: u32,
}

impl Look {
    pub const fn new() -> Look {
        Look { last: None, phase: 0, ms: 0 }
    }

    /// What's new since the last call, ms ago, marked to be drawn.
    fn mark<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model, ms: u32) -> Shown {
        self.ms += ms;
        self.phase = self.phase.wrapping_add(self.ms / STEP_MS);
        self.ms %= STEP_MS;
        let new = shown(m, self.phase);
        match &self.last {
            None => {
                c.forget();
                c.mark(0, 0, W, W);
            }
            Some(old) => {
                if new.network != old.network {
                    c.mark(116, TOP_Y, W - 116, 24);
                }
                if new.waves != old.waves {
                    c.mark(WAVES_X, WAVES_Y, art::WAVE_0.w, art::WAVE_0.h);
                }
                if new.sign != old.sign {
                    c.mark(LCD_X, LCD_Y, LCD_W, LCD_H);
                } else if new.bar != old.bar {
                    c.mark(BAR_X - 1, BAR_Y - 1, 42, 6);
                }
                if (new.title, new.title_colour, new.speed) != (old.title, old.title_colour, old.speed) {
                    c.mark(WORDS_X - 2, PANEL_Y + 6, WORDS_W + 4, 24);
                }
                for (i, y) in [32, 50].into_iter().enumerate() {
                    if new.lines[i] != old.lines[i] {
                        c.mark(WORDS_X - 2, PANEL_Y + y, WORDS_W + 4, 18);
                    }
                }
                if (new.note, new.leave) != (old.note, old.leave) {
                    c.mark(96, kit::canvas::BAR_Y + 1, W - 96, W - kit::canvas::BAR_Y - 1);
                }
            }
        }
        self.last = Some(new);
        new
    }

    /// Draws what changed, ms after the last call, and sends it, up to the canvas's budget; what's left goes next time.
    /// The hooks go round each sending, as the card shares the screen's bus.
    pub fn update<const H: usize>(&mut self, c: &mut Canvas<H>, m: &Model, ms: u32, hooks: &mut impl Hooks) {
        let new = self.mark(c, m, ms);
        c.render(&mut |c| scene(c, &new), hooks);
    }

    /// As update, giving each piece to `to` instead of the screen: the tests' way to see it.
    #[cfg(not(target_arch = "pi32v2"))]
    pub fn pieces<const H: usize>(
        &mut self,
        c: &mut Canvas<H>,
        m: &Model,
        ms: u32,
        to: &mut dyn FnMut(kit::canvas::Piece<'_>),
    ) {
        let new = self.mark(c, m, ms);
        while let Some(p) = c.piece(&mut |c| scene(c, &new)) {
            to(p);
        }
    }
}
