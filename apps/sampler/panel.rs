// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Leo Kuroshita (@kurogedelic), Hügelton Instruments
// Copyright (C) 2026 Kerem Kilic (Ellic Studio)
// Copyright (C) 2026 Charles Vestal
//! The keys, the buttons, their lights and the knobs, a column at each tick, so that a turn is counted while the card is
//! written or the screen drawn. The pins, the maps and the knobs' decoding are felucca-bsp's (boards/fm1/fm1_input.h,
//! and boards/smk37/fm1_input.h of its pull request 30; MPL-2.0).
//!
//! The SMK-37 has no SEL, HOME or SAVE: FX, < and > stand in for them. Its keys have no lights. This hasn't run on one.
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed};
#[cfg(target_arch = "pi32v2")]
use kit::hw::{Reg, gpio};
#[cfg(target_arch = "pi32v2")]
use kit::keys::{FM_COLUMNS, SMK_ROWS};
use kit::keys::{FM_MAP, PIANO, SMK_COLUMNS, SMK_KEYS};

/// Buttons and piano keys, as bits: the ids of kit::keys::FM_MAP, for the SMK-37 too.
pub const OCT_DOWN: u64 = 1 << 0;
pub const OCT_UP: u64 = 1 << 1;
pub const SEL: u64 = 1 << 3;
pub const HOME: u64 = 1 << 8;
pub const SAVE: u64 = 1 << 9;
pub const SEQ: u64 = 1 << 11;
pub const PLAY: u64 = 1 << 12;
pub const REC: u64 = 1 << 13;
/// The 27 keys both have, F3 to G5.
const FIRST_KEY: u32 = 14;
const F3: u64 = 1 << FIRST_KEY;
const G5: u64 = F3 << (PIANO - 1);
pub const PIANO_KEYS: u64 = 2 * G5 - F3;
/// The SMK-37's lowest and highest.
const C3: u64 = 2 * G5;
const C6: u64 = 2 * C3;
const IDS: usize = (FIRST_KEY + PIANO) as usize + 2;

static SMK: AtomicBool = AtomicBool::new(false);

/// Which board it is, before anything else here.
pub fn board(smk: bool) {
    SMK.store(smk, Relaxed);
}

pub fn smk() -> bool {
    SMK.load(Relaxed)
}

/// The keyboard's lowest and highest keys.
pub fn low_key() -> u64 {
    if smk() { C3 } else { F3 }
}

pub fn high_key() -> u64 {
    if smk() { C6 } else { G5 }
}

/// The piano keys in a set, F3 the lowest bit.
pub fn piano(set: u64) -> u32 {
    (set >> FIRST_KEY) as u32
}

pub const KNOBS: usize = 4;
/// Knobs 1 to 4: the columns of A and B, and their row.
const WIRES: [(usize, usize, u32); KNOBS] = [(8, 9, 1), (8, 9, 0), (6, 7, 0), (4, 5, 0)];
/// The SMK-37's K1 to K4: the columns of A and B, in row 7.
const SMK_WIRES: [(usize, usize, u32); KNOBS] = [(9, 10, 7), (3, 4, 7), (1, 2, 7), (11, 12, 7)];
/// The SMK-37's buttons: which it is, its column << 4 | row, and its light's group << 4 | line.
const SMK_BUTTONS: [(u64, u8, u8); 8] = [
    (OCT_DOWN, 0x66, 0x0d),
    (OCT_UP, 0x36, 0x1d),
    (SEL, 0x85, 0x18),  // FX
    (HOME, 0x96, 0x00), // <
    (SAVE, 0x56, 0x10), // >
    (SEQ, 0x35, 0x1a),
    (PLAY, 0x16, 0x1c),
    (REC, 0x46, 0x1b),
];
/// Its lowest and highest keys' second contacts.
const SMK_ENDS: [(u64, u8); 2] = [(C3, 0x52), (C6, 0xe4)];
/// Frames open in a row for a release.
const RELEASE: u8 = 8;

/// One knob's quadrature: clicks come out on the rest state, with a lost transition or two forgiven.
#[derive(Clone, Copy)]
pub struct Knob {
    last: u8,
    rest: u8,
    sub: i8,
}

impl Knob {
    pub const fn new() -> Knob {
        Knob { last: 0xff, rest: 0, sub: 0 }
    }

    /// The state now, 0 to 3: how many clicks it finished, clockwise positive.
    pub fn step(&mut self, now: u8) -> i32 {
        if self.last == 0xff {
            (self.last, self.rest) = (now, now);
        }
        if now == self.last {
            return 0;
        }
        let i = self.last << 2 | now;
        self.last = now;
        self.sub += if 0x4182u32 >> i & 1 != 0 {
            1
        } else if 0x2814u32 >> i & 1 != 0 {
            -1
        } else {
            2 * self.sub.signum()
        };
        if self.sub.abs() > 100 {
            self.sub = 0;
        }
        if now != self.rest {
            return 0;
        }
        let n = i32::from(self.sub);
        self.sub = 0;
        if n.abs() >= 2 { n.signum() * ((n.abs() + 2) / 4) } else { 0 }
    }
}

/// The tick's own.
pub struct Panel {
    column: usize,
    raw: [u8; SMK_COLUMNS],
    knobs: [Knob; KNOBS],
    open: [u8; IDS],
    held: u64,
    /// The SMK-37's lights are in two groups, a frame each.
    group: usize,
    phy: u32,
}

/// A set that the tick and the main loop share, in halves.
struct Shared([AtomicU32; 2]);

impl Shared {
    const fn new() -> Shared {
        Shared([const { AtomicU32::new(0) }; 2])
    }

    fn get(&self) -> u64 {
        u64::from(self.0[1].load(Relaxed)) << 32 | u64::from(self.0[0].load(Relaxed))
    }

    fn set(&self, v: u64) {
        self.0[0].store(v as u32, Relaxed);
        self.0[1].store((v >> 32) as u32, Relaxed);
    }
}

/// The buttons lit, and those that glow.
static LIT: Shared = Shared::new();
static GLOW: Shared = Shared::new();
static PRESSED: Shared = Shared::new();
static HELD: Shared = Shared::new();
static TURNS: [AtomicI32; KNOBS] = [const { AtomicI32::new(0) }; KNOBS];

/// The buttons pressed since the last call.
pub fn pressed() -> u64 {
    kit::tick::alone(|| {
        let p = PRESSED.get();
        PRESSED.set(0);
        p
    })
}

/// The buttons down now.
pub fn held() -> u64 {
    kit::tick::alone(|| HELD.get())
}

/// Lights some buttons, and lets others glow: the ones that do something now.
pub fn lights(lit: u64, glow: u64) {
    kit::tick::alone(|| {
        LIT.set(lit);
        GLOW.set(glow);
    });
}

/// PLAY's green light, where there's no button: its column, and its row as in rows(). The one at its button is red.
const GREEN: (usize, u32) = (8, 1 << 1);

/// The rows of the lights of `set` in a column, as bits: PA5 is bit 1, and PA8 bit 4.
pub fn rows(set: u64, column: usize) -> u32 {
    let mut rows = if set & PLAY != 0 && column == GREEN.0 { GREEN.1 } else { 0 };
    let set = set & !PLAY;
    for (i, ids) in FM_MAP.iter().enumerate() {
        // Past the ids there's no button.
        if set >> (ids[column] & 63) & 1 != 0 {
            rows |= 2 << i;
        }
    }
    rows
}

/// The SMK-37's column c and the lights of `lit` in a group, as its four 74HC595s have them: all low when chosen or lit.
/// Bits 3 to 5 choose what its converter reads, and stay high.
pub fn smk_word(c: usize, group: usize, lit: u64) -> u32 {
    let mut word = !(if c < 8 { 0x0100_0000 << c } else { 0x0001_0000 << (c - 8) });
    for (button, _, light) in SMK_BUTTONS {
        if lit & button != 0 && usize::from(light >> 4) == group {
            word &= !(1 << (light & 15));
        }
    }
    word
}

/// What's down in a frame of the SMK-37's rows.
pub fn smk_down(raw: &[u8; SMK_COLUMNS]) -> u64 {
    let closed = |at: u8| raw[usize::from(at >> 4)] >> (at & 15) & 1 != 0;
    let buttons = SMK_BUTTONS.into_iter().map(|(button, at, _)| (button, at));
    let keys = SMK_KEYS.into_iter().enumerate().map(|(k, at)| (F3 << k, at));
    buttons.chain(keys).chain(SMK_ENDS).filter(|&(_, at)| closed(at)).fold(0, |down, (m, _)| down | m)
}

/// The SMK-37's rows, as bits 0 to 7, from what ports A and H read: low is closed.
pub fn smk_rows(a: u32, h: u32) -> u8 {
    !(a >> 2 & 1 | a >> 4 & 0xe | a >> 5 & 0x10 | h >> 1 & 0x20 | h >> 2 & 0xc0) as u8
}

/// Clicks since the last call, clockwise positive.
pub fn turned(knob: usize) -> i32 {
    kit::tick::alone(|| {
        let n = TURNS[knob].load(Relaxed);
        TURNS[knob].store(0, Relaxed);
        n
    })
}

/// For the test build: a button pressed and a knob turned, as if by hand, and what the unit's own were.
#[cfg(sampler_test)]
static HARDWARE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

#[cfg(sampler_test)]
pub fn inject(button: u64) {
    kit::tick::alone(|| PRESSED.set(PRESSED.get() | button));
}

#[cfg(sampler_test)]
pub fn turn(knob: usize, clicks: i32) {
    kit::tick::alone(|| TURNS[knob].store(TURNS[knob].load(Relaxed) + clicks, Relaxed));
}

#[cfg(sampler_test)]
pub fn hardware() -> (u32, u32) {
    (HARDWARE[0].load(Relaxed), HARDWARE[1].load(Relaxed))
}

impl Panel {
    /// All zeros but the knobs, which are known at the first frame.
    pub const fn new() -> Panel {
        // Held to start with, so that what opened the app isn't a press.
        Panel { column: 0, raw: [0; SMK_COLUMNS], knobs: [Knob::new(); KNOBS], open: [0; IDS], held: u64::MAX, group: 0, phy: 0 }
    }

    /// The rows as inputs with pull-ups. After board_init(), which has the rest.
    #[cfg(target_arch = "pi32v2")]
    pub fn start(&mut self) {
        if smk() {
            for (port, pin) in SMK_ROWS {
                kit::platform::gpio_input(port, pin, true, false);
            }
            self.phy = PHY.read();
            PHY.write(COMMONS);
            smk_shift(u32::MAX);
            latch();
            return;
        }
        for pin in [0, 5, 6, 7, 8] {
            kit::platform::gpio_input(0, pin, true, false);
        }
        for (port, pin) in LINES {
            gpio(port, 0x18).set(1 << pin);
            gpio(port, 0x1c).set(1 << pin);
        }
        shift(0);
        latch();
    }

    /// The lights off, and what drives them as it was.
    #[cfg(target_arch = "pi32v2")]
    pub fn stop(&mut self) {
        if smk() {
            PHY.write(COMMONS);
            smk_shift(u32::MAX);
            latch();
            PHY.write(self.phy);
        } else {
            lines(0);
        }
    }

    /// As tick(), on the SMK-37. The rows of column c are read with column c - 1 latched, as its stock firmware does.
    /// A group's lights are lit for a whole frame of 16 ticks in every other one, and a glowing one for a tick of it.
    #[cfg(target_arch = "pi32v2")]
    fn smk_tick(&mut self) {
        let c = self.column;
        self.raw[c] = smk_rows(gpio(0, 4).read(), gpio(7, 4).read());
        let lit = LIT.get() | if c == 0 { GLOW.get() } else { 0 };
        if c == 0 {
            // Dark while the word changes, so that one group's lights don't show in the other.
            PHY.write(COMMONS);
            self.group ^= 1;
        }
        smk_shift(smk_word(c, self.group, lit));
        latch();
        if c == 0 {
            PHY.write(COMMONS & !(1 << (17 + self.group)));
        }
        self.column = (c + 1) % SMK_COLUMNS;
        if self.column == 0 {
            self.frame();
        }
    }

    /// Reads the column chosen at the last tick, and chooses the next. A lit button's light is on from one tick to the
    /// next, once every 11, and a glowing one's only while the next column is shifted in, as fm1_input.h does it.
    #[cfg(target_arch = "pi32v2")]
    pub fn tick(&mut self) {
        if smk() {
            return self.smk_tick();
        }
        lines(0);
        kit::platform::settle(8);
        let a = gpio(0, 4).read();
        lines(rows(LIT.get() | GLOW.get(), self.column));
        self.raw[self.column] = (!(a & 1 | a >> 4 & 0x1e) & 0x1f) as u8;
        self.column += 1;
        let whole = self.column == FM_COLUMNS;
        if whole {
            self.column = 0;
        }
        shift(self.column);
        lines(0);
        latch();
        lines(rows(LIT.get(), self.column));
        if whole {
            self.frame();
        }
    }

    fn frame(&mut self) {
        let mut down = if smk() { smk_down(&self.raw) } else { 0 };
        for (i, ids) in FM_MAP.iter().enumerate().filter(|_| !smk()) {
            for (raw, &id) in self.raw.iter().zip(ids) {
                if raw >> (i + 1) & 1 != 0 && usize::from(id) < IDS {
                    down |= 1u64 << id;
                }
            }
        }
        for (id, open) in self.open.iter_mut().enumerate() {
            let m = 1u64 << id;
            if down & m != 0 {
                *open = 0;
                if self.held & m == 0 {
                    self.held |= m;
                    #[cfg(sampler_test)]
                    {
                        HARDWARE[0].store(HARDWARE[0].load(Relaxed) + 1, Relaxed);
                        HARDWARE[1].store(HARDWARE[1].load(Relaxed) | m as u32, Relaxed);
                    }
                    PRESSED.set(PRESSED.get() | m);
                }
            } else if self.held & m != 0 {
                *open += 1;
                if *open >= RELEASE {
                    *open = 0;
                    self.held &= !m;
                }
            }
        }
        HELD.set(self.held);
        for ((knob, (a, b, row)), turns) in self.knobs.iter_mut().zip(if smk() { SMK_WIRES } else { WIRES }).zip(&TURNS) {
            let n = knob.step((self.raw[a] >> row & 1) << 1 | self.raw[b] >> row & 1);
            if n != 0 {
                turns.store(turns.load(Relaxed) + n, Relaxed);
            }
        }
    }
}

/// The lights' lines: rows PA5 to PA8's.
#[cfg(target_arch = "pi32v2")]
const LINES: [(u32, u32); 4] = [(0, 9), (0, 10), (7, 6), (7, 9)];

#[cfg(target_arch = "pi32v2")]
fn lines(rows: u32) {
    for (i, (port, pin)) in LINES.into_iter().enumerate() {
        if rows >> (i + 1) & 1 != 0 { gpio(port, 0).set(1 << pin) } else { gpio(port, 0).clear(1 << pin) }
    }
}

/// The SMK-37's lights: a group's common is low when it's on, bit 17 or 18. The rest makes the second USB port's pins
/// plain ones.
#[cfg(target_arch = "pi32v2")]
const PHY: Reg = Reg::at::<0x16a0c>();
#[cfg(target_arch = "pi32v2")]
const COMMONS: u32 = 0x1000f | 3 << 17;

/// A word into the SMK-37's four 74HC595s, the low byte first.
#[cfg(target_arch = "pi32v2")]
fn smk_shift(word: u32) {
    let out = gpio(0, 0);
    let word = word.swap_bytes();
    for i in (0..32).rev() {
        if word >> i & 1 != 0 { out.set(1 << 4) } else { out.clear(1 << 4) }
        out.set(1 << 3);
        out.clear(1 << 3);
    }
}

/// A column low, into the two 74HC595s (PA4 data, PA3 clock). Their outputs change at latch() (PA1).
#[cfg(target_arch = "pi32v2")]
fn shift(p: usize) {
    let word = 0xffffu32 ^ 1 << p ^ if p < 2 { 1 << (11 + p) } else { 0 };
    let out = gpio(0, 0);
    for i in (0..16).rev() {
        // A read and a write for each edge: with writes alone the edges are too short for the 595s.
        if word >> i & 1 != 0 { out.set(1 << 4) } else { out.clear(1 << 4) }
        out.set(1 << 3);
        out.clear(1 << 3);
    }
}

#[cfg(target_arch = "pi32v2")]
fn latch() {
    let out = gpio(0, 0);
    out.set(1 << 1);
    out.clear(1 << 1);
}
