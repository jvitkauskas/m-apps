// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Leo Kuroshita (@kurogedelic), Hügelton Instruments
// Copyright (C) 2026 Kerem Kilic (Ellic Studio)
// Copyright (C) 2026 Charles Vestal
//! The keys, the buttons, their lights and the knobs, a column at each tick, so that a light is steady and a turn is
//! counted while the card is written or the screen drawn. An app with a tick of its own calls Panel::tick() from it, as
//! the sampler does. Any other calls start(), and has board_keys() and light_keys() in place of `crate::board`'s keys. The pins, the maps and the knobs' decoding are felucca-bsp's (boards/fm1/fm1_input.h,
//! and boards/smk37/fm1_input.h of its pull request 30; MPL-2.0).
//!
//! The SMK-37 has no SEL, HOME or SAVE: FX, < and > stand in for them. Its keys have no lights. This hasn't run on one.
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed};
#[cfg(target_arch = "pi32v2")]
use crate::hw::{Reg, gpio};
#[cfg(target_arch = "pi32v2")]
use crate::keys::{FM_COLUMNS, SMK_ROWS};
use crate::board::{KEY_NEXT, KEY_PREV, KEY_RECOVERY, KEY_SELECT};
use crate::keys::{FM_MAP, PIANO, SMK_COLUMNS, SMK_KEYS};

/// Buttons and piano keys, as bits: the ids of crate::keys::FM_MAP, for the SMK-37 too.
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

/// F3, the first of the piano keys that `kit::keys` counts.
pub const fn low_piano() -> u64 {
    F3
}

/// The piano keys in a set, F3 the lowest bit.
pub fn piano(set: u64) -> u32 {
    (set >> FIRST_KEY) as u32
}

pub const KNOBS: usize = 4;
/// The SELECT knob, after knobs 1 to 4. The SMK-37 has none.
pub const SELECT: usize = KNOBS;
const ALL_KNOBS: usize = KNOBS + 1;
/// Knobs 1 to 4, then SELECT: the columns of A and B, and their row.
const WIRES: [(usize, usize, u32); ALL_KNOBS] = [(8, 9, 1), (8, 9, 0), (6, 7, 0), (4, 5, 0), (0, 1, 0)];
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
    knobs: [Knob; ALL_KNOBS],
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
static TURNS: [AtomicI32; ALL_KNOBS] = [const { AtomicI32::new(0) }; ALL_KNOBS];

/// The buttons pressed since the last call.
pub fn pressed() -> u64 {
    crate::tick::alone(|| {
        let p = PRESSED.get();
        PRESSED.set(0);
        p
    })
}

/// The buttons down now.
pub fn held() -> u64 {
    crate::tick::alone(|| HELD.get())
}

/// Lights some buttons, and lets others glow: the ones that do something now.
pub fn lights(lit: u64, glow: u64) {
    crate::tick::alone(|| {
        LIT.set(lit);
        GLOW.set(glow);
    });
}

/// What goes back, in every app: HOME, or SEQ REC on the SMK-37, which has no HOME.
pub fn back() -> u64 {
    if smk() { REC } else { HOME }
}

/// Which button each of `kit::board`'s keys is. KEY_RECOVERY is what goes back, REC only on the SMK-37.
fn board_buttons() -> [(u32, u64); 4] {
    let (prev, next) = prev_next();
    [(KEY_PREV, prev), (KEY_NEXT, next), (KEY_SELECT, PLAY), (KEY_RECOVERY, back())]
}

/// The buttons of a set of `kit::board`'s keys.
pub fn buttons(keys: u32) -> u64 {
    board_buttons().into_iter().filter(|&(key, _)| keys & key != 0).fold(0, |set, (_, button)| set | button)
}

/// For `kit::board::board_keys()`, which can't be called while the tick reads the keys.
pub fn board_keys() -> u32 {
    let held = held();
    board_buttons().into_iter().filter(|&(_, button)| held & button != 0).fold(0, |keys, (key, _)| keys | key)
}

/// Those of `kit::board`'s keys pressed since the last call, however short the press was.
pub fn board_pressed() -> u32 {
    let new = pressed();
    board_buttons().into_iter().filter(|&(_, button)| new & button != 0).fold(0, |keys, (key, _)| keys | key)
}

/// As `kit::keys::scan()`, which can't be called while the tick reads the keys. A click of SELECT is PREV or NEXT
/// pressed.
pub fn scan(k: &mut crate::keys::Keys) {
    let (down, new) = (held(), pressed());
    (k.piano, k.buttons) = as_keys(down);
    (k.piano_pressed, k.buttons_pressed) = as_keys(new);
    k.buttons_pressed |= match turned_once(SELECT) {
        0 => 0,
        1.. => crate::keys::NEXT,
        _ => crate::keys::PREV,
    };
}

/// A set's piano keys and buttons, as `kit::keys::Keys` has them.
pub fn as_keys(set: u64) -> (u32, u32) {
    use crate::keys;
    let (prev, next) = prev_next();
    let named = [
        (prev, keys::PREV), (next, keys::NEXT), (OCT_DOWN, keys::OCT_DOWN), (OCT_UP, keys::OCT_UP), (PLAY, keys::PLAY),
        (REC, keys::REC), (back(), keys::BACK),
    ];
    let buttons = named.into_iter().filter(|&(button, _)| set & button != 0).fold(0, |all, (_, key)| all | key);
    (piano(set & PIANO_KEYS), buttons)
}

/// What moves through a list: OCT- and OCT+, or the SMK-37's < and >, which have the ids of HOME and SAVE.
pub fn prev_next() -> (u64, u64) {
    if smk() { (HOME, SAVE) } else { (OCT_DOWN, OCT_UP) }
}

/// As lights(), with `kit::board`'s keys.
pub fn light_keys(lit: u32, glow: u32) {
    lights(buttons(lit), buttons(glow));
}

/// Does something with the lights off and no interrupts, for what writes flash or tunes the radio. No key works
/// meanwhile, and one held through it isn't a press after it.
#[cfg(target_arch = "pi32v2")]
pub fn dark<T>(f: impl FnOnce() -> T) -> T {
    stop();
    let r = f();
    start(smk());
    r
}

/// The panel of an app without a tick of its own.
#[cfg(target_arch = "pi32v2")]
static OWN: crate::Global<Panel> = crate::Global::new(Panel::new());

/// The panel, with a tick for it alone. After board_init(). A key counts as held until it's seen open, so what opened
/// the app isn't a press. It takes 12 ms, after which what's held is known. The app's app.mk gives the tick room: `<name>_EXCEPTION_STACK := 0x800`.
#[cfg(target_arch = "pi32v2")]
pub fn start(on_smk: bool) {
    board(on_smk);
    for (shared, v) in [(&LIT, 0), (&GLOW, 0), (&PRESSED, 0), (&HELD, u64::MAX)] {
        shared.set(v);
    }
    TURNS.iter().for_each(|t| t.store(0, Relaxed));
    // Safety: the tick isn't running.
    let own = unsafe { OWN.get() };
    *own = Panel::new();
    own.start();
    // As the sampler's, so that a glow is as bright everywhere.
    crate::tick::start(10_000, || {
        // Safety: only the tick has it, until it's stopped.
        unsafe { OWN.get() }.tick()
    });
    crate::platform::hal_delay_us(12_000);
}

/// The lights off and the interrupts as they were. Before board_restore().
#[cfg(target_arch = "pi32v2")]
pub fn stop() {
    crate::tick::stop();
    // Safety: the tick has stopped.
    unsafe { OWN.get() }.stop();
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
    crate::tick::alone(|| {
        let n = TURNS[knob].load(Relaxed);
        TURNS[knob].store(0, Relaxed);
        n
    })
}

/// One click of those since the last call: -1, 0 or 1. A few of the rest wait for the next calls, so that a list that
/// takes a while to draw doesn't go on moving long after the knob has stopped.
pub fn turned_once(knob: usize) -> i32 {
    crate::tick::alone(|| {
        let n = TURNS[knob].load(Relaxed);
        TURNS[knob].store((n - n.signum()).clamp(-2, 2), Relaxed);
        n.signum()
    })
}

/// Where SELECT has moved a list's cursor, from `at`, with `last` the last place. It stops at the ends.
pub fn scrolled(at: u32, last: u32) -> u32 {
    at.saturating_add_signed(turned(SELECT)).min(last)
}

/// For the sampler's test build: a button pressed and a knob turned, as if by hand, and what the unit's own were.
static HARDWARE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

pub fn inject(button: u64) {
    crate::tick::alone(|| PRESSED.set(PRESSED.get() | button));
}

pub fn turn(knob: usize, clicks: i32) {
    crate::tick::alone(|| TURNS[knob].store(TURNS[knob].load(Relaxed) + clicks, Relaxed));
}

pub fn hardware() -> (u32, u32) {
    (HARDWARE[0].load(Relaxed), HARDWARE[1].load(Relaxed))
}

impl Panel {
    /// All zeros but the knobs, which are known at the first frame.
    pub const fn new() -> Panel {
        // Held to start with, so that what opened the app isn't a press.
        Panel { column: 0, raw: [0; SMK_COLUMNS], knobs: [Knob::new(); ALL_KNOBS], open: [0; IDS], held: u64::MAX, group: 0, phy: 0 }
    }

    /// The rows as inputs with pull-ups. After board_init(), which has the rest.
    #[cfg(target_arch = "pi32v2")]
    pub fn start(&mut self) {
        if smk() {
            for (port, pin) in SMK_ROWS {
                crate::platform::gpio_input(port, pin, true, false);
            }
            self.phy = PHY.read();
            PHY.write(COMMONS);
            smk_shift(u32::MAX);
            latch();
            return;
        }
        for pin in [0, 5, 6, 7, 8] {
            crate::platform::gpio_input(0, pin, true, false);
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
        crate::platform::settle(8);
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
                    HARDWARE[0].store(HARDWARE[0].load(Relaxed) + 1, Relaxed);
                    HARDWARE[1].store(HARDWARE[1].load(Relaxed) | m as u32, Relaxed);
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
        let wires: &[(usize, usize, u32)] = if smk() { &SMK_WIRES } else { &WIRES };
        for ((knob, &(a, b, row)), turns) in self.knobs.iter_mut().zip(wires).zip(&TURNS) {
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
