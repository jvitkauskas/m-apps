// SPDX-License-Identifier: MIT
//! Plays a WAV or an MP3 file, polled: MP3 Player's decoder and its ring ([`Sound`]), filled from the card a little at a
//! time.
use crate::minimp3::{FrameInfo, MAX_SAMPLES_PER_FRAME, Mp3Dec, mp3dec_decode_frame, mp3dec_init};
use crate::sound::{RING, Sound};
use crate::store::Path;
use crate::wav::Wave;
use kit::Aligned;
use kit::audio::{HALF_FRAMES, RATE_DEN, RATE_NUM};
use kit::fat::files::{Fail, Files};

pub const CHUNK: usize = 4096;
pub const INPUT: usize = 16 * 1024;
/// The most frames one turn can put in the ring.
const MOST_PER_TURN: u32 = 3200;
/// A WAV's frames in one turn: at 4 kHz each makes 11.
const WAV_FRAMES: u32 = 256;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
    Off,
    On,
    Paused,
    /// All of it has been read, and the ring plays out.
    Last,
}

pub struct Player {
    pub sound: Sound,
    decoder: &'static mut Mp3Dec,
    pcm: &'static mut [i16; MAX_SAMPLES_PER_FRAME],
    chunk: &'static mut Aligned<CHUNK>,
    input: &'static mut [u8; INPUT],
    pub state: State,
    path: Path,
    wave: Option<Wave>,
    have: usize,
    offset: u32,
    /// Where the sound is in the file: an MP3's comes after its tag, which can have a picture in it. Known from its first
    /// frame on.
    from: u32,
    end: u32,
    size: u32,
    hz: u32,
    /// In 1/65536ths of a frame, from the rate the DAC really runs at. 0: as it is.
    step: u32,
    position: u32,
    last: (i32, i32),
    /// Frames of the file put in the ring.
    done: u32,
    pub total: u32,
    pub kbps: u32,
}

impl Player {
    pub fn new(
        sound: Sound,
        decoder: &'static mut Mp3Dec,
        pcm: &'static mut [i16; MAX_SAMPLES_PER_FRAME],
        chunk: &'static mut Aligned<CHUNK>,
        input: &'static mut [u8; INPUT],
    ) -> Player {
        Player {
            sound,
            decoder,
            pcm,
            chunk,
            input,
            state: State::Off,
            path: Path::ROOT,
            wave: None,
            have: 0,
            offset: 0,
            from: 0,
            end: 0,
            size: 0,
            hz: 0,
            step: 0,
            position: 0,
            last: (0, 0),
            done: 0,
            total: 0,
            kbps: 0,
        }
    }

    /// Nothing is heard of a sound until there's a whole half of it, or all of it: a few frames and then silence would
    /// be a click.
    pub fn pump(&mut self) {
        let filling = self.state == State::On && !self.sound.primed && self.sound.level() < HALF_FRAMES as u32;
        self.sound.muted = filling || self.state == State::Paused;
        self.sound.pump(self.state == State::On);
    }

    fn rate(&mut self, hz: u32) {
        self.hz = hz;
        self.step = if hz == 44100 { 0 } else { ((u64::from(hz) * u64::from(RATE_DEN) << 16) / u64::from(RATE_NUM)) as u32 };
    }

    /// From its start: a WAV, or an MP3 if `wave` is None.
    pub fn start(&mut self, files: &mut Files, path: &Path, wave: Option<Wave>) -> Result<(), Fail> {
        self.stop();
        self.size = files.info(path.text())?.size;
        (self.path, self.wave) = (*path, wave);
        (self.have, self.offset, self.end) = wave.map_or((0, 0, self.size), |w| (0, w.at, w.at + w.bytes));
        self.from = self.offset;
        (self.position, self.last, self.done, self.total, self.kbps, self.hz) = (0, (0, 0), 0, 0, 0, 0);
        self.decoder.clear();
        mp3dec_init(self.decoder);
        if let Some(w) = wave {
            self.rate(w.rate);
            self.total = w.seconds();
        }
        self.sound.clear();
        self.sound.short_halves = 0;
        self.state = State::On;
        Ok(())
    }

    pub fn toggle(&mut self) {
        self.state = match self.state {
            State::On | State::Last => State::Paused,
            State::Paused => State::On,
            State::Off => State::Off,
        };
    }

    /// Leaves both halves silent, as the DMA goes on playing them. The sound output runs for as long as the app does:
    /// starting it clicks, and what's played in about the first second after isn't heard.
    pub fn stop(&mut self) {
        if self.state != State::Off && self.sound.audio.is_some() {
            self.sound.muted = true;
            for _ in 0..2 {
                while self.sound.audio.as_mut().is_some_and(|a| a.free_half().is_none()) {}
                self.sound.pump(false);
            }
        }
        self.sound.clear();
        self.state = State::Off;
    }

    /// What's heard now, in seconds: what's waiting in the ring hasn't been yet.
    pub fn seconds(&self) -> u32 {
        if self.hz == 0 { 0 } else { (self.done / self.hz).saturating_sub(self.sound.level() / 44100) }
    }

    /// How much of the file has been heard, out of `of`.
    pub fn played(&self, of: u32) -> u32 {
        if self.hz == 0 {
            return 0;
        }
        let read = self.offset.saturating_sub(self.from).saturating_sub(self.have as u32);
        let mut length = self.end.saturating_sub(self.from);
        // The ring's part, for a WAV: a short one is all read before it's heard.
        let waiting = self.wave.map_or(0, |w| {
            let frames = self.sound.level();
            (if self.step == 0 { frames } else { frames / 16 * (self.step / 256) / 256 * 16 }) * w.frame()
        });
        let mut heard = read.saturating_sub(waiting);
        while length > u32::MAX / of {
            length /= 2;
            heard /= 2;
        }
        if length == 0 { 0 } else { (heard * of / length).min(of) }
    }

    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn put(&mut self, left: i32, right: i32) {
        if self.step == 0 {
            self.sound.put(left, right);
            return;
        }
        let (l, r) = self.last;
        // Linear, from the last frame to this one.
        while self.position < 65536 {
            // The difference can take 17 bits, so this gives up one to keep the product in 32.
            let t = (self.position >> 1) as i32;
            self.sound.put(l + (((left - l) * t) >> 15), r + (((right - r) * t) >> 15));
            self.position += self.step;
        }
        self.position -= 65536;
        self.last = (left, right);
    }

    /// Reads on until there's enough for a turn.
    fn read(&mut self, files: &mut Files) -> Result<(), Fail> {
        while self.have < INPUT - CHUNK && self.offset < self.end {
            // Whole sectors go straight from the card, so only the first read is short.
            let n = (CHUNK - self.offset as usize % 512).min((self.end - self.offset) as usize);
            let got = files.read(self.path.text(), self.offset, &mut self.chunk.0[..n])?;
            if got == 0 {
                self.end = self.offset;
                break;
            }
            self.input[self.have..self.have + got].copy_from_slice(&self.chunk.0[..got]);
            self.have += got;
            self.offset += got as u32;
            self.pump();
        }
        Ok(())
    }

    fn used(&mut self, n: usize) {
        self.input.copy_within(n..self.have, 0);
        self.have -= n;
    }

    /// A turn: reads and puts sound in the ring, if there's room for it. False once there's nothing to do for now.
    pub fn turn(&mut self, files: &mut Files) -> Result<bool, Fail> {
        self.pump();
        if self.state == State::Last && self.sound.level() == 0 {
            self.stop();
            return Ok(false);
        }
        if self.state != State::On || RING - self.sound.level() < MOST_PER_TURN {
            return Ok(false);
        }
        self.read(files)?;
        let ended = match self.wave {
            Some(w) => self.turn_wave(&w),
            None => self.turn_mp3(),
        };
        if ended {
            self.state = State::Last;
        }
        self.pump();
        Ok(true)
    }

    #[cfg_attr(target_arch = "pi32v2", optimize(speed))]
    fn turn_wave(&mut self, w: &Wave) -> bool {
        let frame = w.frame() as usize;
        let n = (self.have / frame).min(WAV_FRAMES as usize);
        for i in 0..n {
            let (left, right) = w.both(&self.input[i * frame..][..frame]);
            self.put(left, right);
        }
        self.done += n as u32;
        self.used(n * frame);
        n == 0
    }

    fn turn_mp3(&mut self) -> bool {
        // With no frame found, as in a tag bigger than input, it only sets frame_bytes.
        let mut info = FrameInfo::default();
        let decoded = mp3dec_decode_frame(self.decoder, &self.input[..self.have], Some(&mut *self.pcm), &mut info) as u32;
        self.pump();
        if info.frame_bytes == 0 {
            return true;
        }
        if self.hz == 0 && info.hz != 0 {
            self.rate(info.hz as u32);
            self.from = self.offset - self.have as u32 + info.frame_offset as u32;
            let kbps = info.bitrate_kbps as u32;
            let frame = &self.input[info.frame_offset as usize..info.frame_bytes as usize];
            let said = frames_said(frame);
            self.total = if said != 0 {
                said.wrapping_mul(if decoded != 0 { decoded } else { 1152 }) / self.hz
            } else if kbps != 0 {
                (self.size - self.offset + self.have as u32) / (kbps * 125)
            } else {
                0
            };
        }
        self.used(info.frame_bytes as usize);
        let stereo = info.channels == 2;
        for i in 0..decoded as usize {
            let (l, r) = if stereo { (2 * i, 2 * i + 1) } else { (i, i) };
            self.put(i32::from(self.pcm[l]), i32::from(self.pcm[r]));
        }
        self.done = self.done.wrapping_add(decoded);
        if decoded != 0 {
            self.kbps = info.bitrate_kbps as u32;
        }
        false
    }
}

/// A VBR file says its frame count in its first frame.
fn frames_said(frame: &[u8]) -> u32 {
    for at in [36, 21, 13] {
        if at + 12 > frame.len() || (&frame[at..at + 4] != b"Xing" && &frame[at..at + 4] != b"Info") {
            continue;
        }
        if frame[at + 7] & 1 != 0 {
            return u32::from_be_bytes([frame[at + 8], frame[at + 9], frame[at + 10], frame[at + 11]]);
        }
    }
    0
}
