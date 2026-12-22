// SPDX-License-Identifier: MIT
//! SAMPLER_TEST=1 builds a sampler that works its own buttons and knobs and says in the log what came of it, with nobody
//! there. The speaker gets silence, whatever the VOL knob is at. It records tools/sampler_signal.py's sound, whose
//! frames are numbered, so a frame lost, doubled or changed on the way is found. The files it saves, it removes.
use crate::look::State;
use crate::store::Name;
use crate::{Sampler, engine, panel};
use kit::hw::Reg;
use kit::log;

const TIMER_CON: Reg = Reg::at::<0x10800>();
const TIMER_COUNT: Reg = Reg::at::<0x10804>();
const TIMER_PERIOD: Reg = Reg::at::<0x10808>();
const TICKS_PER_US: u32 = 24;
const NO_SOUND_MS: u32 = 90_000;
const LONGEST_MS: u32 = 240_000;

pub fn clock() -> u32 {
    TIMER_COUNT.read()
}

pub fn clock_start() {
    TIMER_CON.write(0);
    TIMER_PERIOD.write(u32::MAX);
    TIMER_COUNT.write(0);
    TIMER_CON.write(2 << 2 | 1 | 1 << 14);
}

/// A frame's number: left is it, and right the same with every other bit turned.
fn number(f: u32) -> Option<u32> {
    let n = f & 0xffff;
    (f >> 16 == n ^ 0x5555).then_some(n)
}

fn yes(b: bool) -> &'static str {
    if b { "yes" } else { "NO" }
}

/// Frames that should be numbered one after another.
#[derive(Default)]
struct Row {
    first: Option<u32>,
    last: u32,
    frames: u32,
    breaks: u32,
    bad: u32,
    /// The first and the last bad one, and what the first was.
    bad_at: (u32, u32, u32),
    broke_at: u32,
}

impl Row {
    fn add(&mut self, frames: &[u32]) {
        for &f in frames {
            self.frames += 1;
            let Some(n) = number(f) else {
                if self.bad == 0 {
                    (self.bad_at.0, self.bad_at.2) = (self.frames - 1, f);
                }
                self.bad += 1;
                self.bad_at.1 = self.frames - 1;
                continue;
            };
            if self.first.is_none() {
                self.first = Some(n);
            } else if n != (self.last + 1) & 0xffff {
                if self.breaks == 0 {
                    self.broke_at = self.frames - 1;
                }
                self.breaks += 1;
            }
            self.last = n;
        }
    }

    fn say(&self, what: &str) {
        log!(what, ": ", self.frames, " frames, ", self.breaks, " breaks, ", self.bad, " bad");
        if self.breaks != 0 {
            log!("  the first break at ", self.broke_at);
        }
        if self.bad != 0 {
            log!("  bad from ", self.bad_at.0, " to ", self.bad_at.1, ": ", log::Hex(self.bad_at.2, 8));
        }
    }
}

/// What the pictures took, in the clock's ticks: those that had something to send.
pub struct Times {
    began: u32,
    sent: u32,
    sending: u32,
    all: u32,
    pictures: u32,
    pub slowest: u32,
}

impl Times {
    pub const fn new() -> Times {
        Times { began: 0, sent: 0, sending: 0, all: 0, pictures: 0, slowest: 0 }
    }

    pub fn sending(&mut self) {
        self.began = clock();
    }

    pub fn sent(&mut self) {
        self.sent += clock().wrapping_sub(self.began);
    }

    pub fn picture(&mut self, began: u32) {
        if self.sent != 0 {
            let took = clock().wrapping_sub(began);
            (self.sending, self.all, self.pictures) = (self.sending + self.sent, self.all + took, self.pictures + 1);
            self.slowest = self.slowest.max(took);
            self.sent = 0;
        }
    }

    /// The pictures since the last call, and on average, and at most, their microseconds: drawing and sending both, and
    /// sending alone. As a line of text, as it's for the card: started by a firmware, the log can't be read.
    fn line(&mut self, what: &[u8], to: &mut Text) {
        let n = self.pictures.max(1) * TICKS_PER_US;
        for b in what {
            to.byte(*b);
        }
        for v in [self.pictures, self.all / n, self.slowest / TICKS_PER_US, self.sending / n] {
            to.byte(b' ');
            to.number(v);
        }
        to.byte(b'\n');
        *self = Times::new();
    }
}

struct Text {
    b: [u8; 256],
    n: usize,
}

impl Text {
    fn byte(&mut self, b: u8) {
        if self.n < self.b.len() {
            self.b[self.n] = b;
            self.n += 1;
        }
    }

    fn number(&mut self, v: u32) {
        if v >= 10 {
            self.number(v / 10);
        }
        self.byte(b'0' + (v % 10) as u8);
    }
}

const RESULTS: &str = "/MBOOT/SMPTEST.TXT";

pub struct Script {
    results: Text,
    at: u32,
    due: u32,
    began: u32,
    last: u32,
    slowest: u32,
    first: u32,
    kept: (u32, u32),
    names: [Option<Name>; 2],
}

impl Script {
    pub const fn new() -> Script {
        Script { results: Text { b: [0; 256], n: 0 }, at: 0, due: 0, began: 0, last: 0, slowest: 0, first: 0, kept: (0, 0), names: [None; 2] }
    }

    fn heard(&mut self, s: &mut Sampler, what: &str) {
        let h = engine::watch::take();
        log!(what, ": short ", h.short, ", jumps ", h.jumps, ", slowest step ", self.slowest / TICKS_PER_US,
            " us, slowest picture ", core::mem::take(&mut s.screen.card.times.slowest) / TICKS_PER_US, " us");
        self.slowest = 0;
    }

    fn check_take(&mut self, s: &mut Sampler, what: &str) {
        let mut row = Row::default();
        while row.frames < s.overview.frames {
            match s.store.read(row.frames, 4096) {
                Ok(f) if !f.is_empty() => row.add(f),
                _ => {
                    log!(what, ": can't be read");
                    break;
                }
            }
        }
        self.first = row.first.unwrap_or(0);
        row.say(what);
    }

    /// The next thing, if it's time.
    pub fn step(&mut self, s: &mut Sampler) {
        if s.state == State::Naming {
            // Kept, or typed when a firmware asked: "ab", and again after it while that name is taken. Then saved.
            let keys = panel::PIANO_KEYS & panel::PIANO_KEYS.wrapping_neg() * 0b11;
            panel::inject(if s.call.is_some() && (s.naming.given || !s.warning.is_empty()) { keys } else { panel::SAVE });
            return;
        }
        let (now, clock) = (engine::ms(), clock());
        if self.last != 0 {
            self.slowest = self.slowest.max(clock.wrapping_sub(self.last));
        }
        self.last = clock;
        if now > LONGEST_MS && self.at < 100 && s.call.is_none() {
            log!("took too long, at ", self.at);
            self.at = 100;
        }
        if self.at == 0 {
            if engine::streaming() && s.screen.level != 0 {
                log!("sound after ", now, " ms");
                (self.at, self.due, self.began) = (1, now + 1500, now);
            } else if now > NO_SOUND_MS {
                log!("no sound came");
                self.at = 100;
            }
            return;
        }
        if now < self.due {
            return;
        }
        let wait = if s.call.is_some() { self.called(s) } else { self.act(s) };
        self.at += 1;
        self.due = engine::ms() + wait;
        // What the checks took isn't the app's.
        self.last = 0;
    }

    /// Opened by a firmware: a take of three seconds, trimmed and saved, which goes back there. The file stays.
    fn called(&mut self, s: &mut Sampler) -> u32 {
        match self.at {
            1 => {
                self.heard(s, "listening");
                panel::inject(panel::REC);
                3000
            }
            // Stopped, recorded over, and stopped again.
            2 | 4 => {
                panel::inject(panel::REC);
                1000
            }
            3 => {
                log!("first take: ", s.overview.frames, " frames");
                panel::inject(panel::REC);
                2000
            }
            5 => {
                self.heard(s, "recording over it");
                self.check_take(s, "take");
                let _ = engine::watch::load();
                let _ = s.screen.card.times.line(b"", &mut Text { b: [0; 256], n: 0 });
                300
            }
            // The start, slowly; both, quickly; the same close up; and normalizing.
            6..=125 => {
                let i = self.at - 6;
                match i {
                    0..40 => panel::turn(0, if i < 20 { 1 } else { -1 }),
                    40..80 => panel::turn(i as usize & 1, if i < 60 { 3 } else { -3 }),
                    80 => panel::turn(2, 5),
                    81..110 => panel::turn(0, 2),
                    _ => panel::inject(panel::SEL),
                }
                let name: &[u8] = match i {
                    39 => b"slow",
                    79 => b"quick",
                    109 => b"close",
                    119 => b"normalize",
                    _ => b"",
                };
                if !name.is_empty() {
                    s.screen.card.times.line(name, &mut self.results);
                }
                if i < 40 { 70 } else { 25 }
            }
            126 => {
                let (_, slowest, share) = engine::watch::load();
                for (what, v) in [
                    (&b"tick us "[..], slowest / TICKS_PER_US),
                    (b"share ", share),
                    (b"rate x10 ", engine::watch::rate()),
                ] {
                    what.iter().for_each(|b| self.results.byte(*b));
                    self.results.number(v);
                    self.results.byte(b'\n');
                }
                let _ = s.store.files.remove(RESULTS);
                let _ = s.store.files.create(RESULTS, false);
                let _ = s.store.files.write(RESULTS, 0, &self.results.b[..self.results.n]);
                let _ = s.store.files.flush();
                log!("saving ", s.edit.start, " to ", s.edit.end);
                panel::inject(panel::SAVE);
                5000
            }
            _ => {
                self.at = 126;
                panel::inject(panel::HOME);
                1000
            }
        }
    }

    /// Does step `at`: how long until the next.
    fn act(&mut self, s: &mut Sampler) -> u32 {
        match self.at {
            1 => {
                self.heard(s, "listening");
                panel::inject(panel::REC);
                12_000
            }
            2 => {
                panel::inject(panel::REC);
                1000
            }
            3 => {
                let (most, isr, share) = engine::watch::load();
                log!("ring ", most, " of ", engine::RING, ", tick at most ", isr / TICKS_PER_US, " us, ", share, " % of the time");
                self.heard(s, "recording");
                self.check_take(s, "take 1");
                200
            }
            4 => {
                let _ = engine::watch::take();
                panel::inject(panel::low_key());
                3000
            }
            5 => {
                self.heard(s, "low key");
                panel::inject(panel::SEQ);
                panel::turn(2, 3);
                300
            }
            // Trimming and zooming while it plays.
            6..=25 => {
                panel::turn(usize::from(self.at % 2 == 1), if self.at % 2 == 1 { -3 } else { 3 });
                if self.at % 5 == 0 {
                    panel::turn(2, 1);
                }
                60
            }
            26 => {
                self.heard(s, "trimming");
                panel::inject(panel::high_key());
                4000
            }
            27 => {
                self.heard(s, "high key, looping");
                panel::turn(2, 20);
                1000
            }
            28 => {
                log!("zoom ", s.view.times(), "x, close up ", if s.detail.columns(&s.view).is_some() { "drawn" } else { "MISSING" });
                self.heard(s, "zoomed");
                panel::turn(2, -20);
                // A loop as short as there can be.
                panel::turn(1, -16);
                200
            }
            29..=60 => {
                panel::turn(1, -16);
                20
            }
            61 => {
                let _ = engine::watch::take();
                log!("loop of ", s.edit.frames(), " frames");
                panel::inject(panel::low_key());
                2000
            }
            62 => {
                self.heard(s, "short loop");
                // Back out to something to save, from an odd frame.
                panel::turn(1, 16);
                300
            }
            63 => {
                panel::inject(panel::PLAY);
                300
            }
            64 => {
                self.kept = (s.edit.start, s.edit.end);
                log!("stopped: ", yes(s.playing.is_none()), ", saving ", s.edit.start, " to ", s.edit.end);
                panel::inject(panel::SAVE);
                500
            }
            65 => {
                self.names[0] = s.saved;
                let mut row = Row::default();
                let size = s.store.saved(&s.saved, &mut |f| row.add(f));
                row.say("file 1");
                let (start, end) = self.kept;
                let right = size == 512 + 4 * (end - start) && row.first == Some((self.first + start) & 0xffff);
                log!("file 1: ", size, " bytes, ", if right { "as chosen" } else { "NOT AS CHOSEN" });
                panel::inject(panel::REC);
                60_000
            }
            66 => {
                panel::inject(panel::REC);
                1000
            }
            67 => {
                let (most, isr, share) = engine::watch::load();
                log!("ring ", most, ", tick at most ", isr / TICKS_PER_US, " us, ", share, " %");
                self.heard(s, "recording a minute");
                self.check_take(s, "take 2");
                panel::inject(panel::SEL);
                panel::turn(3, -1);
                200
            }
            68 => {
                self.kept = (s.edit.start, s.edit.end);
                log!("mono: ", yes(s.edit.mono), ", full level: ", yes(s.edit.normalize));
                panel::inject(panel::SAVE);
                500
            }
            69 => {
                self.names[1] = s.saved;
                let size = s.store.saved(&s.saved, &mut |_| ());
                let right = size == 512 + 2 * (self.kept.1 - self.kept.0);
                log!("file 2: ", size, " bytes, ", if right { "right" } else { "WRONG" });
                self.heard(s, "saving");
                100
            }
            70 | 100 => {
                for name in self.names.iter_mut().filter_map(Option::take) {
                    log!("removing ", name.bytes(), if s.store.remove(&name) { "" } else { ": FAILED" });
                }
                let (n, which) = panel::hardware();
                log!("the unit's own keys: ", n, " presses, ", log::Hex(which, 4), ", warning: ", s.warning);
                self.at = 100;
                if s.state == State::Recording {
                    panel::inject(panel::REC);
                }
                500
            }
            _ => {
                panel::inject(panel::HOME);
                1000
            }
        }
    }
}
