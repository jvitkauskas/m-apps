// SPDX-License-Identifier: MIT
//! What can't wait, done by the tick: USB's packets into the ring, the ring to the speaker, the panel. The main loop
//! only takes what's in the ring to the card, or puts what's to be heard in it, and may be late by as much as the
//! ring holds.
use crate::panel::Panel;
use crate::take::{left, loud, right};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::{Acquire, Relaxed, Release}};
use kit::Global;
use kit::audio::{Audio, HALF_FRAMES};
use kit::usb_audio::UsbAudio;

/// The panel's a column a tick, so the knobs are read 900 times a second, as LOOM-8's are: at 360, quick turns were
/// lost. USB and the speaker have every other tick.
pub const TICK_HZ: u32 = 10_000;
/// Frames: 0.74 s, and a power of two.
pub const RING: u32 = 32768;
const MASK: u32 = RING - 1;
const HALF: u32 = HALF_FRAMES as u32;
/// How far behind USB the speaker plays: two halves, so that neither the host's clock nor a late packet shows.
const BEHIND: u32 = 2 * HALF;

#[repr(C, align(4))]
struct Ring(UnsafeCell<[u32; RING as usize]>);
// Safety: one core. The side that writes a frame moves an index past it only after, and nobody reads it before.
unsafe impl Sync for Ring {}
static RING_FRAMES: Ring = Ring(UnsafeCell::new([0; RING as usize]));

fn at(i: u32) -> *mut u32 {
    // Safety: the mask keeps it inside.
    unsafe { RING_FRAMES.0.get().cast::<u32>().add((i & MASK) as usize) }
}

/// What the ring is for now.
#[derive(Clone, Copy, PartialEq)]
#[repr(u32)]
pub enum Use {
    /// What comes in is heard, and forgotten.
    Listen = 0,
    /// It's heard, and kept until the main loop has taken it.
    Record = 1,
    /// What the main loop puts in is heard, and what comes in is dropped.
    Play = 2,
}

static USE: AtomicU32 = AtomicU32::new(0);
/// The frames ever written to the ring, taken to the card and played. Each wraps round.
static WRITTEN: AtomicU32 = AtomicU32::new(0);
static TAKEN: AtomicU32 = AtomicU32::new(0);
static PLAYED: AtomicU32 = AtomicU32::new(0);
/// The speaker has begun on what's in the ring.
static PRIMED: AtomicBool = AtomicBool::new(false);
/// Nothing more is coming to be played.
static ENDED: AtomicBool = AtomicBool::new(false);
static LOST: AtomicU32 = AtomicU32::new(0);
static PEAK: AtomicU32 = AtomicU32::new(0);
static GAIN: AtomicU32 = AtomicU32::new(0);
static TICKS: AtomicU32 = AtomicU32::new(0);
static STATE: AtomicU32 = AtomicU32::new(0);

struct Tick {
    usb: Option<&'static mut UsbAudio>,
    audio: Option<Audio>,
    filling: Filling,
    panel: Panel,
}
static TICK: Global<Tick> = Global::new(Tick { usb: None, audio: None, filling: Filling::new(), panel: Panel::new() });

/// A packet from USB.
fn incoming(frames: &[u32]) {
    let mode = USE.load(Acquire);
    if mode == Use::Play as u32 {
        return;
    }
    let n = frames.len() as u32;
    let w = WRITTEN.load(Relaxed);
    if mode == Use::Record as u32 && w.wrapping_sub(TAKEN.load(Acquire)) + n > RING {
        LOST.store(LOST.load(Relaxed) + n, Relaxed);
        return;
    }
    let mut most = PEAK.load(Relaxed);
    for (i, &f) in frames.iter().enumerate() {
        // Safety: free, as above, or nobody's, while listening.
        unsafe { at(w.wrapping_add(i as u32)).write(f) };
        most = most.max(loud(f));
    }
    PEAK.store(most, Relaxed);
    WRITTEN.store(w.wrapping_add(n), Release);
    #[cfg(sampler_test)]
    if mode == Use::Record as u32 {
        watch::kept(w.wrapping_add(n).wrapping_sub(TAKEN.load(Relaxed)));
    }
}

/// How many of the ring's frames the next half takes, and whether to begin or stop. While listening, a frame left out or
/// played twice now and then keeps the computer's clock and this one's together.
#[derive(Debug, PartialEq)]
pub struct Plan {
    pub skip: u32,
    pub take: u32,
    pub primed: bool,
}

pub fn plan(waiting: u32, primed: bool, live: bool, ended: bool) -> Plan {
    if !live {
        let go = primed || ended || waiting >= BEHIND;
        return Plan { skip: 0, take: if go { waiting.min(HALF) } else { 0 }, primed: go && waiting != 0 };
    }
    if !primed {
        // It starts as close to now as BEHIND says, whatever was there before.
        return if waiting >= BEHIND {
            Plan { skip: waiting - BEHIND, take: HALF, primed: true }
        } else {
            Plan { skip: 0, take: 0, primed: false }
        };
    }
    if waiting < HALF {
        // It stopped coming: the last of it, then silence.
        return Plan { skip: 0, take: waiting, primed: false };
    }
    if waiting > 2 * BEHIND {
        return Plan { skip: waiting - BEHIND, take: HALF, primed: true };
    }
    let take = if waiting > BEHIND + HALF / 2 {
        HALF + 1
    } else if waiting < BEHIND - HALF / 2 {
        HALF - 1
    } else {
        HALF
    };
    Plan { skip: 0, take, primed: true }
}

/// A half being filled for the speaker.
struct Filling {
    on: bool,
    /// Its first frame in the ring, how many come from there, and how many are done.
    from: u32,
    n: usize,
    done: usize,
    last: [i32; 2],
}

/// The frames filled at a tick. All of a half at once took a millisecond, and USB's next packet was missed.
const PART: usize = 96;

impl Filling {
    const fn new() -> Filling {
        Filling { on: false, from: 0, n: 0, done: 0, last: [0, 0] }
    }

    /// Fills some more of the half: true when it's full.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn go_on(&mut self, half: &mut [i32]) -> bool {
        if !self.on {
            let live = USE.load(Relaxed) != Use::Play as u32;
            let p = PLAYED.load(Relaxed);
            let plan = plan(WRITTEN.load(Acquire).wrapping_sub(p), PRIMED.load(Relaxed), live, ENDED.load(Acquire));
            self.from = p.wrapping_add(plan.skip);
            self.n = (plan.take as usize).min(HALF_FRAMES);
            (self.done, self.on, self.last) = (0, true, [0, 0]);
            #[cfg(sampler_test)]
            watch::begun(self.n, !live && PRIMED.load(Relaxed) && !ENDED.load(Relaxed));
            // Taken now, so that what the main loop does meanwhile isn't undone. The ring is far longer than what
            // waits, so they aren't written over before they're read.
            PLAYED.store(self.from.wrapping_add(plan.take), Release);
            PRIMED.store(plan.primed, Relaxed);
        }
        // The test build is silent, whatever the knob is at.
        let gain = if cfg!(sampler_test) { 0 } else { GAIN.load(Relaxed) as i32 };
        let end = (self.done + PART).min(HALF_FRAMES);
        for (i, out) in (self.done..end).zip(half[2 * self.done..2 * end].as_chunks_mut::<2>().0) {
            *out = if i < self.n {
                // Safety: written, as above.
                let f = unsafe { at(self.from.wrapping_add(i as u32)).read() };
                #[cfg(sampler_test)]
                watch::frame(f);
                self.last = [left(f) * gain, right(f) * gain];
                self.last
            } else if self.n == HALF_FRAMES - 1 {
                self.last
            } else {
                [0, 0]
            };
        }
        self.done = end;
        self.on = end < HALF_FRAMES;
        !self.on
    }
}

fn tick() {
    #[cfg(sampler_test)]
    let began = crate::selftest::clock();
    let n = TICKS.load(Relaxed).wrapping_add(1);
    TICKS.store(n, Relaxed);
    // Safety: only the tick, once it's started, and it isn't interrupted by itself.
    let t = unsafe { TICK.get() };
    let turn = n & 1 == 0;
    if let Some(usb) = &mut t.usb
        && turn
    {
        usb.poll(&mut incoming);
        STATE.store(u32::from(usb.configured()) | u32::from(usb.streaming()) << 1, Relaxed);
    }
    if let Some(audio) = &mut t.audio
        && !turn
        && let Some(which) = audio.free_half()
    {
        if t.filling.go_on(audio.half(which)) {
            audio.filled();
            #[cfg(sampler_test)]
            watch::half();
        }
    }
    #[cfg(target_arch = "pi32v2")]
    t.panel.tick();
    #[cfg(sampler_test)]
    watch::tick(began);
}

/// For the test build (selftest.rs): what the tick saw.
#[cfg(sampler_test)]
pub mod watch {
    use super::*;
    static SHORT: AtomicU32 = AtomicU32::new(0);
    static JUMPS: AtomicU32 = AtomicU32::new(0);
    static LAST: AtomicU32 = AtomicU32::new(0);
    static MOST: AtomicU32 = AtomicU32::new(0);
    static SLOWEST: AtomicU32 = AtomicU32::new(0);
    static BUSY: AtomicU32 = AtomicU32::new(0);
    static SINCE: AtomicU32 = AtomicU32::new(0);

    /// The halves, and when the first and the last were filled.
    static HALVES: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

    pub fn half() {
        let now = crate::selftest::clock();
        if HALVES[0].load(Relaxed) == 0 {
            HALVES[1].store(now, Relaxed);
        }
        HALVES[2].store(now, Relaxed);
        add(&HALVES[0], 1);
    }

    /// The speaker's rate, in tenths of Hz, by the 24 MHz clock.
    pub fn rate() -> u32 {
        let [n, first, last] = [0, 1, 2].map(|i| HALVES[i].load(Relaxed));
        let ms_100 = last.wrapping_sub(first) / 240;
        // 10 * frames / seconds, where a second is 100,000 of these.
        let frames = n.saturating_sub(1) * HALF_FRAMES as u32;
        let (whole, rest) = (frames / ms_100.max(1), frames % ms_100.max(1));
        whole * 1_000_000 + (rest * 1000 / (ms_100 / 1000).max(1))
    }

    fn add(to: &AtomicU32, n: u32) {
        to.store(to.load(Relaxed).wrapping_add(n), Relaxed);
    }

    /// A half gets n frames: more were wanted, if `playing`.
    pub fn begun(n: usize, playing: bool) {
        if playing && n < HALF_FRAMES {
            add(&SHORT, 1);
        }
    }

    /// Each frame heard should follow the last.
    pub fn frame(f: u32) {
        if f & 0xffff != (LAST.load(Relaxed) + 1) & 0xffff {
            add(&JUMPS, 1);
        }
        LAST.store(f & 0xffff, Relaxed);
    }

    pub fn kept(n: u32) {
        MOST.store(MOST.load(Relaxed).max(n), Relaxed);
    }

    pub fn tick(began: u32) {
        let took = crate::selftest::clock().wrapping_sub(began);
        SLOWEST.store(SLOWEST.load(Relaxed).max(took), Relaxed);
        add(&BUSY, took);
    }

    pub struct Heard {
        pub short: u32,
        pub jumps: u32,
    }

    /// Halves that ran short and frames that didn't follow the one before, since the last call.
    pub fn take() -> Heard {
        kit::tick::alone(|| {
            let h = Heard { short: SHORT.load(Relaxed), jumps: JUMPS.load(Relaxed) };
            SHORT.store(0, Relaxed);
            JUMPS.store(0, Relaxed);
            h
        })
    }

    /// The most the ring held while recording, the slowest tick, and the ticks' share of the time in percent, since the
    /// last call. Ticks of the clock: it wraps after 179 s.
    pub fn load() -> (u32, u32, u32) {
        kit::tick::alone(|| {
            let now = crate::selftest::clock();
            let all = now.wrapping_sub(SINCE.load(Relaxed));
            let r = (MOST.load(Relaxed), SLOWEST.load(Relaxed), BUSY.load(Relaxed) / (all / 100).max(1));
            SINCE.store(now, Relaxed);
            for a in [&MOST, &SLOWEST, &BUSY] {
                a.store(0, Relaxed);
            }
            r
        })
    }
}

// ---- the main loop's side ----

/// Sound, USB and the panel, and the tick that keeps them going.
#[cfg(target_arch = "pi32v2")]
pub fn start() {
    // Safety: the tick hasn't started, and this is the only claim.
    let t = unsafe { TICK.get() };
    let usb = unsafe { kit::usb_audio::claim() };
    usb.start(crate::panel::smk());
    t.usb = Some(usb);
    t.audio = kit::audio::start();
    t.panel.start();
    kit::tick::start(TICK_HZ, tick);
}

/// Silence, off the bus, and no more ticks.
#[cfg(target_arch = "pi32v2")]
pub fn stop() {
    kit::tick::stop();
    // Safety: the tick has stopped.
    let t = unsafe { TICK.get() };
    if let Some(usb) = &mut t.usb {
        usb.stop();
    }
    t.panel.stop();
    drop(t.audio.take());
}

pub fn ms() -> u32 {
    TICKS.load(Relaxed) / (TICK_HZ / 1000)
}

/// A computer or a phone has set it up.
pub fn connected() -> bool {
    STATE.load(Relaxed) & 1 != 0
}

/// It has the stream open.
pub fn streaming() -> bool {
    STATE.load(Relaxed) & 2 != 0
}

/// The loudest since the last call, 0 to 32768.
pub fn peak() -> u32 {
    kit::tick::alone(|| {
        let p = PEAK.load(Relaxed);
        PEAK.store(0, Relaxed);
        p
    })
}

/// 0 to 256.
pub fn gain(g: u32) {
    GAIN.store(g.min(256), Relaxed);
}

pub fn lost() -> u32 {
    LOST.load(Relaxed)
}

/// Keeps what comes in from now, or up to 3 ms ago: from a whole sector of the ring, so that it goes to the card
/// straight from there.
pub fn record() {
    LOST.store(0, Relaxed);
    TAKEN.store(WRITTEN.load(Acquire) & !127, Relaxed);
    USE.store(Use::Record as u32, Release);
}

/// What's recorded and not yet taken: up to `most` frames in one piece, or none unless `least` wait. Call taken() when
/// done with them.
pub fn recorded(least: u32, most: u32) -> &'static [u32] {
    let r = TAKEN.load(Relaxed);
    let n = WRITTEN.load(Acquire).wrapping_sub(r);
    if n < least || n == 0 {
        return &[];
    }
    let n = n.min(most).min(RING - (r & MASK));
    // Safety: written, and kept until taken().
    unsafe { core::slice::from_raw_parts(at(r), n as usize) }
}

pub fn taken(n: u32) {
    TAKEN.store(TAKEN.load(Relaxed).wrapping_add(n), Release);
}

/// Stops keeping what comes in: what's in the ring still waits to be taken.
pub fn hold() {
    USE.store(Use::Play as u32, Release);
    ENDED.store(true, Release);
}

/// Back to hearing what comes in.
pub fn listen() {
    PRIMED.store(false, Relaxed);
    PLAYED.store(WRITTEN.load(Relaxed), Relaxed);
    USE.store(Use::Listen as u32, Release);
}

/// The ring is the main loop's to fill, with put().
pub fn play() {
    USE.store(Use::Play as u32, Release);
    ENDED.store(true, Release);
    PRIMED.store(false, Relaxed);
    PLAYED.store(WRITTEN.load(Relaxed), Release);
    ENDED.store(false, Release);
}

/// Frames to be heard, if there's room for them all.
pub fn put(frames: &[u32]) -> bool {
    let w = WRITTEN.load(Relaxed);
    if w.wrapping_sub(PLAYED.load(Acquire)) + frames.len() as u32 > RING {
        return false;
    }
    for (i, &f) in frames.iter().enumerate() {
        // Safety: played already.
        unsafe { at(w.wrapping_add(i as u32)).write(f) };
    }
    WRITTEN.store(w.wrapping_add(frames.len() as u32), Release);
    true
}

/// That was the last of it.
pub fn end() {
    ENDED.store(true, Release);
}

/// How many frames wait to be heard.
pub fn waiting() -> u32 {
    WRITTEN.load(Relaxed).wrapping_sub(PLAYED.load(Acquire))
}

/// For the tests on this computer: a packet in, and a half out.
#[cfg(not(target_arch = "pi32v2"))]
pub mod check {
    pub fn packet(frames: &[u32]) {
        super::incoming(frames)
    }
    pub fn half(out: &mut [i32]) {
        let mut f = super::Filling::new();
        while !f.go_on(out) {}
    }
    pub fn tick() {
        super::tick()
    }
    pub fn written() -> u32 {
        super::WRITTEN.load(super::Relaxed)
    }
    /// How many frames wait to be taken.
    pub fn kept() -> u32 {
        written().wrapping_sub(super::TAKEN.load(super::Relaxed))
    }
}
