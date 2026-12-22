// SPDX-License-Identifier: MIT
//! A recording: its overview for the screen, what of it is chosen, and the WAV file it becomes.

pub const RATE: u32 = 44100;
/// A frame's bytes in the take: 16-bit stereo.
pub const FRAME: u32 = 4;
/// The WAV's header, a whole sector, so that the sound starts on one and goes to the card straight from the ring.
pub const HEADER: usize = 512;
/// 24 s before two become one: 32 KB.
const BINS: usize = 16384;
/// The columns the sound is shown in.
pub const COLUMNS: usize = 200;
const FIRST_BIN: u32 = 64;

pub fn left(f: u32) -> i32 {
    i32::from(f as i16)
}

pub fn right(f: u32) -> i32 {
    i32::from((f >> 16) as i16)
}

/// The louder side of a frame, 0 to 32768.
pub fn loud(f: u32) -> u32 {
    left(f).unsigned_abs().max(right(f).unsigned_abs())
}

/// The loudest of each stretch of the take. When it's full, two stretches become one, so any length fits.
pub struct Overview {
    bins: [u16; BINS],
    per_bin: u32,
    pub frames: u32,
}

impl Overview {
    pub const fn new() -> Overview {
        Overview { bins: [0; BINS], per_bin: 0, frames: 0 }
    }

    pub fn clear(&mut self) {
        self.bins.fill(0);
        self.per_bin = FIRST_BIN;
        self.frames = 0;
    }

    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn add(&mut self, mut frames: &[u32]) {
        while !frames.is_empty() {
            if self.frames == BINS as u32 * self.per_bin {
                for i in 0..BINS / 2 {
                    self.bins[i] = self.bins[2 * i].max(self.bins[2 * i + 1]);
                }
                self.bins[BINS / 2..].fill(0);
                self.per_bin *= 2;
            }
            let n = (self.per_bin - self.frames % self.per_bin).min(frames.len() as u32);
            let (now, rest) = frames.split_at(n as usize);
            let most = now.iter().fold(0, |m, &f| m.max(loud(f)));
            let bin = &mut self.bins[(self.frames / self.per_bin) as usize];
            *bin = (*bin).max(most as u16);
            self.frames += n;
            frames = rest;
        }
    }

    /// The loudest from one frame up to another, by whole stretches.
    pub fn peak(&self, from: u32, to: u32) -> u32 {
        let to = to.min(self.frames);
        if from >= to || self.per_bin == 0 {
            return 0;
        }
        let bins = &self.bins[(from / self.per_bin) as usize..=((to - 1) / self.per_bin) as usize];
        u32::from(bins.iter().copied().max().unwrap_or(0))
    }
}

/// a * b / c without a 64-bit multiply, for b no more than c, and c up to 0xffff.
pub fn share(a: u32, b: u32, c: u32) -> u32 {
    a / c * b + a % c * b / c
}

/// What a knob's clicks count for, `ms` after its last ones: more when it's turned quickly, as LOOM-8 does it.
pub fn quicker(clicks: i32, ms: u32) -> i32 {
    clicks
        * match ms / clicks.unsigned_abs().max(1) {
            0..15 => 6,
            15..30 => 4,
            30..60 => 2,
            _ => 1,
        }
}

/// How high a loudness is shown, both 0 to 32768: its square root, so that what's quiet can be seen. A quarter is half
/// as high.
pub fn height(loudness: u32) -> u32 {
    (loudness.min(32768) << 15).isqrt()
}

/// What of the take is kept, and how.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Edit {
    pub start: u32,
    pub end: u32,
    pub mono: bool,
    pub normalize: bool,
}

/// The shortest there can be left, 5 ms.
const LEAST: u32 = RATE / 200;

impl Edit {
    pub fn whole(frames: u32) -> Edit {
        Edit { start: 0, end: frames, mono: false, normalize: false }
    }

    pub fn frames(&self) -> u32 {
        self.end - self.start
    }

    /// Moves the start or the end by a column of what's shown a click.
    pub fn trim(&mut self, end: bool, clicks: i32, view: &View, frames: u32) {
        let by = clicks.unsigned_abs().min(COLUMNS as u32) * (view.frames / COLUMNS as u32).max(1);
        let least = LEAST.min(frames);
        if end {
            self.end = if clicks < 0 { self.end.saturating_sub(by) } else { self.end.saturating_add(by) };
            self.end = self.end.clamp(self.start + least.min(frames - self.start), frames);
        } else {
            self.start = if clicks < 0 { self.start.saturating_sub(by) } else { self.start.saturating_add(by) };
            self.start = self.start.min(self.end.saturating_sub(least));
        }
    }

    /// The gain, in 1/4096ths: up to 64 times, to just under full. No frame up to the peak goes over 32 bits.
    pub fn gain(&self, peak: u32) -> i32 {
        if !self.normalize || peak == 0 { 4096 } else { (32000 * 4096 / peak).min(64 * 4096) as i32 }
    }

    /// The bytes of sound in the file.
    pub fn bytes(&self) -> u32 {
        self.frames() * if self.mono { 2 } else { 4 }
    }

    /// Turns the take's frames into the file's bytes, over themselves: how many there are.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn convert(&self, frames: &mut [u32], gain: i32) -> usize {
        let n = frames.len();
        let scaled = |v: i32| (v * gain >> 12).clamp(-32768, 32767) as u32 & 0xffff;
        if !self.mono {
            if gain != 4096 {
                for f in frames.iter_mut() {
                    *f = scaled(left(*f)) | scaled(right(*f)) << 16;
                }
            }
            return n * 4;
        }
        for i in 0..n {
            let v = scaled((left(frames[i]) + right(frames[i])) >> 1);
            let word = &mut frames[i / 2];
            *word = if i & 1 == 0 { v } else { *word & 0xffff | v << 16 };
        }
        n * 2
    }

    /// Turns the take's frames into what saving them would sound like.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn preview(&self, frames: &mut [u32], gain: i32) {
        for f in frames {
            let (mut l, mut r) = (left(*f), right(*f));
            if self.mono {
                l = (l + r) >> 1;
                r = l;
            }
            let scaled = |v: i32| (v * gain >> 12).clamp(-32768, 32767) as u32 & 0xffff;
            *f = scaled(l) | scaled(r) << 16;
        }
    }
}

/// What's being played.
#[derive(Clone, Copy)]
pub struct Playing {
    /// The next frame for the ring.
    pub at: u32,
    /// Where it began, or the start once it has gone round.
    pub from: u32,
    pub round: bool,
}

impl Playing {
    /// The frame that's heard now, with this many still waiting in the ring.
    pub fn heard(&self, e: &Edit, waiting: u32) -> u32 {
        let done = self.at.saturating_sub(self.from);
        if waiting <= done {
            return self.at - waiting;
        }
        // Still in the last time round.
        if self.round { e.end - (waiting - done) % e.frames() } else { self.from }
    }
}

/// The part of the take that's shown: all of it, or half, or a quarter, around the start or the end, whichever was
/// moved last.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    pub from: u32,
    pub frames: u32,
    zoom: u32,
    end: bool,
}

impl View {
    pub fn whole(frames: u32) -> View {
        View { from: 0, frames, zoom: 0, end: false }
    }

    /// How many times closer than all of it.
    pub fn times(&self) -> u32 {
        1 << self.zoom
    }

    /// Closer or further by a half a click, down to a frame a column, with the end being moved in the middle.
    pub fn zoom(&mut self, clicks: i32, e: &Edit, total: u32) {
        let most = (total / COLUMNS as u32).max(1).ilog2();
        self.zoom = self.zoom.saturating_add_signed(clicks).min(most);
        self.frames = total >> self.zoom;
        let at = if self.end { e.end } else { e.start };
        self.from = at.saturating_sub(self.frames / 2).min(total - self.frames);
    }

    /// The start or the end was moved: it stays in sight, an eighth from the edges.
    pub fn follow(&mut self, end: bool, e: &Edit, total: u32) {
        self.end = end;
        let at = if end { e.end } else { e.start };
        let edge = self.frames / 8;
        if at < self.from + edge {
            self.from = at.saturating_sub(edge);
        } else if at > self.from + self.frames - edge {
            self.from = at + edge - self.frames;
        }
        self.from = self.from.min(total - self.frames);
    }

    /// Where a column starts.
    pub fn at(&self, column: usize) -> u32 {
        self.from + share(self.frames, column as u32, COLUMNS as u32)
    }

    /// The column a frame is in: -1 before what's shown, and COLUMNS + 1 after it.
    pub fn column(&self, at: u32) -> i32 {
        if at < self.from {
            return -1;
        }
        let at = at - self.from;
        if at > self.frames {
            return COLUMNS as i32 + 1;
        }
        // share() takes no more than 16 bits of what it divides by, so both are cut to that.
        let cut = (32 - self.frames.leading_zeros()).saturating_sub(16);
        share(COLUMNS as u32, at >> cut, (self.frames >> cut).max(1)) as i32
    }
}

/// The columns' loudest from the take itself, for when they're narrower than the overview's stretches. It's read from
/// the card a piece at a time.
pub struct Detail {
    view: Option<View>,
    /// The next frame to be read, from the view's start.
    at: u32,
    column: usize,
    columns: [u16; COLUMNS],
}

impl Detail {
    pub const fn new() -> Detail {
        Detail { view: None, at: 0, column: 0, columns: [0; COLUMNS] }
    }

    pub fn clear(&mut self) {
        self.view = None;
    }

    /// What's to be read next for this view: where, and how many frames at most. None if there's nothing.
    pub fn wants(&mut self, v: &View, o: &Overview) -> Option<(u32, u32)> {
        if v.frames == 0 || v.frames / COLUMNS as u32 >= o.per_bin {
            return None;
        }
        let same = self.view.is_some_and(|old| (old.from, old.frames) == (v.from, v.frames));
        if !same {
            (self.view, self.at, self.column) = (Some(*v), 0, 0);
            self.columns.fill(0);
        }
        (self.at < v.frames).then_some((v.from + self.at, v.frames - self.at))
    }

    /// The next frames of it.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn add(&mut self, mut frames: &[u32]) {
        let Some(v) = self.view else { return };
        while !frames.is_empty() && self.column < COLUMNS {
            let end = v.at(self.column + 1) - v.from;
            let n = (end.saturating_sub(self.at) as usize).min(frames.len());
            let (now, rest) = frames.split_at(n);
            let most = now.iter().fold(0, |m, &f| m.max(loud(f)));
            self.columns[self.column] = self.columns[self.column].max(most as u16);
            self.at += n as u32;
            if self.at >= end {
                self.column += 1;
            }
            frames = rest;
        }
    }

    /// The columns, once all of this view is read.
    pub fn columns(&self, v: &View) -> Option<&[u16; COLUMNS]> {
        let whole = self.view.is_some_and(|d| (d.from, d.frames) == (v.from, v.frames)) && self.at >= v.frames;
        whole.then_some(&self.columns)
    }
}

fn put(to: &mut [u8], at: usize, v: u32) {
    to[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

/// A WAV's header for `bytes` of sound. A JUNK chunk fills the sector.
pub fn header(channels: u32, bytes: u32) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    h[..4].copy_from_slice(b"RIFF");
    put(&mut h, 4, HEADER as u32 - 8 + bytes);
    h[8..16].copy_from_slice(b"WAVEfmt ");
    put(&mut h, 16, 16);
    put(&mut h, 20, 1 | channels << 16);
    put(&mut h, 24, RATE);
    put(&mut h, 28, RATE * channels * 2);
    put(&mut h, 32, channels * 2 | 16 << 16);
    h[36..40].copy_from_slice(b"JUNK");
    put(&mut h, 40, HEADER as u32 - 44 - 8);
    h[HEADER - 8..HEADER - 4].copy_from_slice(b"data");
    put(&mut h, HEADER - 4, bytes);
    h
}

#[cfg(not(target_arch = "pi32v2"))]
pub mod check {
    pub fn copy(o: &super::Overview) -> super::Overview {
        super::Overview { ..*o }
    }
    /// As if it were this long.
    pub fn stretch(o: &mut super::Overview, frames: u32) {
        while o.per_bin * (super::BINS as u32) < frames {
            o.per_bin *= 2;
        }
        o.frames = frames;
    }
}
