// SPDX-License-Identifier: MIT
//! Plays a station: MP3 Player's decoder, from what the network brings into the sound's ring (out.rs).
use crate::minimp3::{FrameInfo, MAX_SAMPLES_PER_FRAME, Mp3Dec, mp3dec_decode_frame, mp3dec_init};
use crate::out;
use kit::audio::{RATE_DEN, RATE_NUM};

pub const INPUT: usize = 4 * 1024;
/// The decoder is asked only with this much, two of the longest frames and a header: with less, it takes a frame it
/// hasn't all of for noise, and skips it.
const FRAMES: usize = 2 * 1441 + 4;
/// The most frames one turn can put in the ring: MPEG 2.5's 576 at 8 kHz.
const MOST_PER_TURN: u32 = 3200;

pub struct Player {
    decoder: &'static mut Mp3Dec,
    pcm: &'static mut [i16; MAX_SAMPLES_PER_FRAME],
    input: &'static mut [u8; INPUT],
    have: usize,
    hz: u32,
    /// In 1/65536ths of a frame, from the rate the DAC really runs at. 0: as it is.
    step: u32,
    position: u32,
    last: (i32, i32),
    pub kbps: u32,
    /// What a turn puts in the ring, at the most.
    most: u32,
    /// Frames of sound put in the ring, and bytes skipped as no part of any.
    pub done: u32,
    pub skipped: u32,
}

impl Player {
    pub fn new(
        decoder: &'static mut Mp3Dec,
        pcm: &'static mut [i16; MAX_SAMPLES_PER_FRAME],
        input: &'static mut [u8; INPUT],
    ) -> Player {
        Player {
            decoder, pcm, input, have: 0, hz: 0, step: 0, position: 0, last: (0, 0), kbps: 0, done: 0, skipped: 0,
            most: MOST_PER_TURN,
        }
    }

    /// Ready for another station.
    pub fn clear(&mut self) {
        (self.have, self.hz, self.step, self.position, self.last) = (0, 0, 0, 0, (0, 0));
        (self.kbps, self.done, self.skipped) = (0, 0, 0);
        self.decoder.clear();
        mp3dec_init(self.decoder);
        self.most = MOST_PER_TURN;
        out::clear();
    }

    #[cfg_attr(not(radio_log), allow(dead_code))]
    pub fn hz(&self) -> u32 {
        self.hz
    }

    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn put(&mut self, left: i32, right: i32) {
        if self.step == 0 {
            out::put(left, right);
            return;
        }
        let (l, r) = self.last;
        // Linear, from the last frame to this one.
        while self.position < 65536 {
            // The difference can take 17 bits, so this gives up one to keep the product in 32.
            let t = (self.position >> 1) as i32;
            out::put(l + (((left - l) * t) >> 15), r + (((right - r) * t) >> 15));
            self.position += self.step;
        }
        self.position -= 65536;
        self.last = (left, right);
    }

    /// A turn: takes what has come from read(), and puts a frame's sound in the ring, if there's room and enough of it.
    /// False if there wasn't.
    pub fn turn(&mut self, read: &mut dyn FnMut(&mut [u8]) -> usize) -> bool {
        if out::room() < self.most {
            return false;
        }
        if self.have < FRAMES {
            self.have += read(&mut self.input[self.have..]);
        }
        if self.have < FRAMES {
            return false;
        }
        let mut info = FrameInfo::default();
        let decoded = mp3dec_decode_frame(self.decoder, &self.input[..self.have], Some(&mut *self.pcm), &mut info) as usize;
        let used = (info.frame_bytes as usize).min(self.have);
        if decoded == 0 {
            // Noise, or a first frame that needs one from before the station was joined.
            self.skipped = self.skipped.wrapping_add(used as u32);
        }
        if info.hz != 0 && info.hz as u32 != self.hz {
            let hz = info.hz as u32;
            self.hz = hz;
            self.step = if hz == 44100 { 0 } else { step(hz) };
            // MPEG 1's frames are 1152, and those below 32 kHz 576.
            let frames = if hz >= 32000 { 1153u32 } else { 577 };
            self.most = if self.step == 0 { 1152 } else { (frames << 16) / self.step + 2 };
        }
        self.input.copy_within(used..self.have, 0);
        self.have -= used;
        let stereo = info.channels == 2;
        // (at a change of rate there may be too little room, once: that frame is left out)
        let fits = out::room() >= self.most;
        for i in 0..if fits { decoded } else { 0 } {
            let (l, r) = if stereo { (2 * i, 2 * i + 1) } else { (i, i) };
            self.put(i32::from(self.pcm[l]), i32::from(self.pcm[r]));
        }
        self.done = self.done.wrapping_add(decoded as u32);
        if decoded != 0 {
            self.kbps = info.bitrate_kbps as u32;
        }
        true
    }
}

/// Out of line: a 64-bit multiply among loads can corrupt a register (felucca-bsp's docs/CPU.md).
#[inline(never)]
fn step(hz: u32) -> u32 {
    ((u64::from(hz) * u64::from(RATE_DEN) << 16) / u64::from(RATE_NUM)) as u32
}
