// SPDX-License-Identifier: MPL-2.0
// Copyright (C) 2026 Charles Vestal
//! The sound's way out, and the panel, in a tick, as the Sampler has them (apps/sampler/engine.rs): a ring that the main
//! loop fills with decoded sound, and may be late by as much as it holds. The recorder takes the same sound from it.
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use kit::audio::{Audio, Halves};
use kit::panel::Panel;
use kit::Global;

/// In stereo frames: a power of two.
pub const RING: u32 = 4096;
/// The DMA's halves are 6.5 ms, as the tick fills them, so that the ring can have the room.
const HALF_FRAMES: usize = 288;
static HALVES: Halves<{ 2 * HALF_FRAMES }> = Halves::new();
const MASK: u32 = RING - 1;
/// Samples are 16-bit; the DAC takes 24. 4096 is full volume, and exactly this shift.
const SHIFT: u32 = 12 - 7;
pub const FULL: u32 = 4096;
/// The most the volume moves in a frame, so that turning it doesn't click.
const GLIDE: i32 = 4;
/// The frames filled at a tick, so that the panel's lights stay steady.
const PART: usize = 96;
#[cfg(target_arch = "pi32v2")]
const TICK_HZ: u32 = 10_000;

struct Ring(UnsafeCell<[u32; RING as usize]>);
// Safety: a frame is written by the main loop alone, before HEAD goes past it, and read after that by the tick (up to
// TAIL) and by the main loop (up to KEPT); it's written again only once both have gone past.
unsafe impl Sync for Ring {}
static FRAMES: Ring = Ring(UnsafeCell::new([0; RING as usize]));

/// Counting up for ever: put by the main loop, played by the tick, taken by the recorder.
static HEAD: AtomicU32 = AtomicU32::new(0);
static TAIL: AtomicU32 = AtomicU32::new(0);
static KEPT: AtomicU32 = AtomicU32::new(0);
static KEEPING: AtomicBool = AtomicBool::new(false);
static MUTED: AtomicBool = AtomicBool::new(true);
static VOLUME: AtomicU32 = AtomicU32::new(0);
/// Halves that weren't filled whole while something played.
static SHORT: AtomicU32 = AtomicU32::new(0);

fn at(i: u32) -> *mut u32 {
    // Safety: masked, so inside.
    unsafe { FRAMES.0.get().cast::<u32>().add((i & MASK) as usize) }
}

/// What's still to be heard.
pub fn level() -> u32 {
    HEAD.load(Relaxed).wrapping_sub(TAIL.load(Acquire))
}

/// How many frames can be put.
pub fn room() -> u32 {
    let kept = if KEEPING.load(Relaxed) { HEAD.load(Relaxed).wrapping_sub(KEPT.load(Relaxed)) } else { 0 };
    RING - level().max(kept)
}

/// Puts a frame, if there's room() for it.
#[inline]
pub fn put(left: i32, right: i32) {
    let h = HEAD.load(Relaxed);
    // Safety: free, by room().
    unsafe { at(h).write(left as u16 as u32 | (right as u16 as u32) << 16) };
    HEAD.store(h.wrapping_add(1), Release);
}

/// Nothing more to be heard of what's there.
pub fn clear() {
    kit::tick::alone(|| TAIL.store(HEAD.load(Relaxed), Release));
}

pub fn mute(on: bool) {
    MUTED.store(on, Release);
}

pub fn muted() -> bool {
    MUTED.load(Relaxed)
}

/// 0 to FULL.
pub fn volume(v: u32) {
    VOLUME.store(v.min(FULL), Relaxed);
}

pub fn short_halves() -> u32 {
    SHORT.load(Relaxed)
}

/// The frames in a sector of a WAV.
const SECTOR: u32 = 128;

/// Keeps what's put from now on, or up to 3 ms ago, until it's taken; or no longer. From a whole sector of the ring, so
/// that it goes to the card straight from there.
pub fn keep(on: bool) {
    KEPT.store(HEAD.load(Relaxed) & !(SECTOR - 1), Relaxed);
    KEEPING.store(on, Relaxed);
}

/// What's kept and not yet taken, up to `most` frames in one piece, once there are `least`.
pub fn kept(least: u32, most: u32) -> Option<&'static [u32]> {
    let k = KEPT.load(Relaxed);
    let n = HEAD.load(Relaxed).wrapping_sub(k);
    if !KEEPING.load(Relaxed) || n < least.max(1) {
        return None;
    }
    let n = n.min(most).min(RING - (k & MASK));
    // Whole sectors, but for the last of it.
    let n = if least >= SECTOR { n & !(SECTOR - 1) } else { n };
    // Safety: written, and not again until took().
    Some(unsafe { core::slice::from_raw_parts(at(k), n as usize) })
}

pub fn took(n: u32) {
    KEPT.store(KEPT.load(Relaxed).wrapping_add(n), Relaxed);
}

/// A half being filled.
struct Filling {
    on: bool,
    from: u32,
    n: usize,
    done: usize,
    volume: i32,
}

impl Filling {
    const fn new() -> Filling {
        Filling { on: false, from: 0, n: 0, done: 0, volume: 0 }
    }

    /// Fills some more of it: true when it's full.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn go_on(&mut self, half: &mut [i32]) -> bool {
        if !self.on {
            self.from = TAIL.load(Relaxed);
            let level = HEAD.load(Acquire).wrapping_sub(self.from) as usize;
            self.n = if MUTED.load(Acquire) { 0 } else { level.min(HALF_FRAMES) };
            if !MUTED.load(Relaxed) && self.n < HALF_FRAMES {
                SHORT.store(SHORT.load(Relaxed) + 1, Relaxed);
            }
            (self.on, self.done) = (true, 0);
        }
        let to = VOLUME.load(Relaxed) as i32;
        let end = (self.done + PART).min(HALF_FRAMES);
        for (i, frame) in (self.done..end).zip(half[2 * self.done..2 * end].as_chunks_mut::<2>().0) {
            *frame = if i < self.n {
                self.volume += (to - self.volume).clamp(-GLIDE, GLIDE);
                // Safety: put, and not again until TAIL is past it.
                let f = unsafe { at(self.from.wrapping_add(i as u32)).read() };
                [(i32::from(f as i16) * self.volume) >> SHIFT, (i32::from((f >> 16) as i16) * self.volume) >> SHIFT]
            } else {
                [0, 0]
            };
        }
        self.done = end;
        self.on = end < HALF_FRAMES;
        if !self.on {
            // (unless clear() came in between, which went further)
            let tail = self.from.wrapping_add(self.n as u32);
            if tail.wrapping_sub(TAIL.load(Relaxed)) as i32 > 0 {
                TAIL.store(tail, Release);
            }
        }
        !self.on
    }
}

struct Tick {
    audio: Option<Audio<{ 2 * HALF_FRAMES }>>,
    filling: Filling,
    #[cfg_attr(not(target_arch = "pi32v2"), allow(dead_code))]
    panel: Panel,
    turn: bool,
}

static TICK: Global<Tick> = Global::new(Tick { audio: None, filling: Filling::new(), panel: Panel::new(), turn: false });

#[cfg_attr(not(target_arch = "pi32v2"), allow(dead_code))]
fn tick() {
    // Safety: only the tick, once it's started, and it isn't interrupted by itself.
    let t = unsafe { TICK.get() };
    t.turn = !t.turn;
    if let Some(audio) = &mut t.audio
        && t.turn
        && let Some(which) = audio.free_half()
    {
        if t.filling.go_on(audio.half(which)) {
            audio.filled();
        }
    }
    #[cfg(target_arch = "pi32v2")]
    t.panel.tick();
}

/// The sound and the panel, silent and dark. After board_init(). It takes 12 ms, after which what's held is known.
#[cfg(target_arch = "pi32v2")]
pub fn start(smk: bool) {
    kit::panel::board(smk);
    // Safety: the tick hasn't started.
    let t = unsafe { TICK.get() };
    t.audio = kit::audio::start_with(&HALVES);
    t.panel.start();
    kit::tick::start(TICK_HZ, tick);
    kit::platform::hal_delay_us(12_000);
    kit::panel::pressed(); // (what opened this)
}

/// Silence, no lights and no more ticks. Before board_restore().
#[cfg(target_arch = "pi32v2")]
pub fn stop() {
    mute(true);
    // Both halves silent, so that the DAC isn't left holding a sample.
    kit::platform::hal_delay_us(30_000);
    kit::tick::stop();
    // Safety: the tick has stopped.
    let t = unsafe { TICK.get() };
    t.panel.stop();
    drop(t.audio.take());
}

/// For the tests: what would be heard, taken.
#[cfg(not(target_arch = "pi32v2"))]
#[allow(dead_code)]
pub fn heard(to: &mut Vec<i16>) {
    while level() != 0 {
        let t = TAIL.load(Relaxed);
        let f = unsafe { at(t).read() };
        to.extend([f as i16, (f >> 16) as i16]);
        TAIL.store(t.wrapping_add(1), Relaxed);
    }
}
