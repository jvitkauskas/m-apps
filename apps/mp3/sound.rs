// SPDX-License-Identifier: MIT
//! Decoded sound in a ring, and the DMA's half buffers filled from it, with the FM-1's VOL knob: for MP3 Player and
//! Files.
use kit::audio::{Audio, HALF_FRAMES};
use kit::pot;

/// Samples are 16-bit; the DAC takes 24.
const SAMPLE_SHIFT: u32 = 7;
/// The frames a change of volume takes: a power of two, within a half.
const GLIDE: usize = 1024;
const _: () = assert!(GLIDE.is_power_of_two() && GLIDE <= HALF_FRAMES);
/// The ring, in stereo frames: a power of two.
pub const RING: u32 = 8192;

/// The ring and the sound it goes to.
pub struct Sound {
    pub audio: Option<Audio>,
    /// Written at head, read at tail, both counting up for ever.
    pub ring: &'static mut [[i16; 2]; RING as usize],
    pub head: u32,
    pub tail: u32,
    /// Muted while paused. Primed once a half's worth has come after a clear, so the gap while a track starts isn't
    /// counted as running short.
    pub muted: bool,
    pub primed: bool,
    pub short_halves: u32,
    /// The volume from the VOL knob, 0 to 4096 (as it was). None where there's no knob to read: the SMK-37.
    pub gain: Option<i32>,
}

impl Sound {
    pub fn level(&self) -> u32 {
        self.head.wrapping_sub(self.tail)
    }

    pub fn clear(&mut self) {
        self.tail = self.head;
        self.primed = false;
    }

    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn put(&mut self, left: i32, right: i32) {
        self.ring[(self.head % RING) as usize] = [left as i16, right as i16];
        self.head = self.head.wrapping_add(1);
    }

    /// Fills a free half buffer, if there is one, from the ring; or with silence while paused or stopped. A ring that
    /// runs short is counted while playing, and the rest of that half is silent.
    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    pub fn pump(&mut self, playing: bool) {
        if self.gain.is_some() {
            pot::poll();
        }
        let level = self.level() as usize;
        let Some(audio) = self.audio.as_mut() else {
            return;
        };
        let Some(which) = audio.free_half() else {
            return;
        };
        let mut n = if self.muted { 0 } else { level };
        if n >= HALF_FRAMES {
            n = HALF_FRAMES;
            self.primed = true;
        } else if !self.muted && self.primed && playing {
            self.short_halves += 1;
        }
        // The knob squared, as ears hear loudness, and off at the bottom. It moves from the last half's volume to
        // this one's across the half, so turning it doesn't click. Both are worked out without dividing: the compiler
        // makes a division by a constant a 64-bit multiply, and inline among the ring's 16-bit loads one of those can
        // corrupt registers on this CPU (felucca-bsp's docs/CPU.md).
        let from = self.gain.unwrap_or(4096);
        let to = match (self.gain, pot::value()) {
            (Some(_), Some(v)) => {
                let v = (i32::from(v) - 8).max(0);
                ((v * v * 262) >> 16).min(4096)
            }
            _ => from,
        };
        if self.gain.is_some() {
            self.gain = Some(to);
        }
        let half = audio.half(which);
        let (sound, silence) = half.split_at_mut(2 * n);
        for (i, frame) in sound.chunks_exact_mut(2).enumerate() {
            let [left, right] = self.ring[(self.tail % RING) as usize];
            // There in 1024 of the half's frames, then steady. 4096 is exactly << SAMPLE_SHIFT.
            let g = if from == to { from } else { from + (((to - from) * i.min(GLIDE) as i32) >> GLIDE.ilog2()) };
            frame[0] = (i32::from(left) * g) >> (12 - SAMPLE_SHIFT);
            frame[1] = (i32::from(right) * g) >> (12 - SAMPLE_SHIFT);
            self.tail = self.tail.wrapping_add(1);
        }
        silence.fill(0);
        audio.filled();
    }
}
