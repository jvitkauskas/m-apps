// SPDX-License-Identifier: MIT
//! Records what's heard to a WAV in /samples, where the Sampler keeps its own: 16-bit stereo at 44.1 kHz, straight from
//! the sound's ring as it plays. It's /samples/RADIO.TMP until it's whole.
use crate::out;
use crate::words::Line;
use kit::fat::files::{Fail, Files};

const FOLDER: &str = "/samples";
const TAKE: &str = "/samples/RADIO.TMP";
/// The header takes a sector, so that the sound is written by whole ones.
const HEADER: usize = 512;
const RATE: u32 = 44100;
const FRAME: u32 = 4;
/// Written at a time: 4 KB, up to 8.
const LEAST: u32 = 1024;
const MOST: u32 = 2048;
/// Kept free on the card, and the longest WAV (its sizes are 32 bits, and not every reader takes the last one).
const SPARE_KB: u32 = 1024;
const MOST_KB: u32 = 2_000_000;

/// Looked for free in a row: over six minutes.
const STRETCH_KB: u32 = 64 * 1024;

/// Finds where the takes go. The first time reads much of the FAT, so main.rs does it before there's sound.
pub fn find_room(files: &mut Files) {
    let _ = files.seek_stretch(STRETCH_KB);
}

pub type Done<T> = Result<T, Fail>;

pub struct Recorder {
    pub on: bool,
    frames: u32,
    most: u32,
}

/// As the Sampler's: what a player skips fills the sector.
fn header(bytes: u32) -> [u8; HEADER] {
    let mut h = [0u8; HEADER];
    let mut put = |at: usize, v: u32| h[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(4, HEADER as u32 - 8 + bytes);
    put(16, 16);
    put(20, 1 | 2 << 16);
    put(24, RATE);
    put(28, RATE * FRAME);
    put(32, FRAME | 16 << 16);
    put(40, HEADER as u32 - 44 - 8);
    put(HEADER - 4, bytes);
    h[..4].copy_from_slice(b"RIFF");
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[36..40].copy_from_slice(b"JUNK");
    h[HEADER - 8..HEADER - 4].copy_from_slice(b"data");
    h
}

const NAME: &[u8] = b"RAD000.WAV";

/// The number in one of these names.
fn number(name: &[u8]) -> Option<u32> {
    if name.len() != NAME.len() || !name[..3].eq_ignore_ascii_case(b"RAD") || !name[6..].eq_ignore_ascii_case(b".WAV") {
        return None;
    }
    name[3..6].iter().try_fold(0, |n, &d| d.is_ascii_digit().then(|| 10 * n + u32::from(d - b'0')))
}

impl Recorder {
    pub const fn new() -> Recorder {
        Recorder { on: false, frames: 0, most: 0 }
    }

    pub fn seconds(&self) -> u32 {
        self.frames / RATE
    }

    pub fn start(&mut self, files: &mut Files) -> Done<()> {
        match files.create(FOLDER, true) {
            Ok(()) | Err(Fail::Exists) => {}
            Err(e) => return Err(e),
        }
        match files.remove(TAKE) {
            Ok(()) | Err(Fail::NotFound) => {}
            Err(e) => return Err(e),
        }
        let (_, free) = files.space()?;
        self.most = free.saturating_sub(SPARE_KB).min(MOST_KB) * (1024 / FRAME);
        if self.most < RATE {
            return Err(Fail::Full);
        }
        files.create(TAKE, false)?;
        find_room(files);
        files.write(TAKE, 0, &header(0))?;
        self.frames = 0;
        self.on = true;
        out::keep(true);
        Ok(())
    }

    /// Whether there's enough to write.
    pub fn waiting(&self) -> bool {
        self.on && out::kept(LEAST, MOST).is_some()
    }

    /// Writes some of what's been put in the ring. False when the card has no more room.
    pub fn turn(&mut self, files: &mut Files, least: u32) -> Done<bool> {
        if let Some(frames) = out::kept(least, MOST) {
            let n = frames.len() as u32;
            // Safety: any u32 is four bytes; both this CPU's and a WAV's are little-endian.
            let bytes = unsafe { core::slice::from_raw_parts(frames.as_ptr().cast::<u8>(), 4 * frames.len()) };
            files.write(TAKE, HEADER as u32 + self.frames * FRAME, bytes)?;
            out::took(n);
            self.frames += n;
        }
        Ok(self.frames + MOST < self.most)
    }

    /// Writes the rest and gives it its name.
    pub fn stop(&mut self, files: &mut Files) -> Done<Line> {
        let r = self.finish(files);
        self.on = false;
        out::keep(false);
        r
    }

    fn finish(&mut self, files: &mut Files) -> Done<Line> {
        while out::kept(1, MOST).is_some() {
            self.turn(files, 1)?;
        }
        files.write(TAKE, 0, &header(self.frames * FRAME))?;
        files.flush()?;
        let (mut most, mut i, mut name) = (0, 0, [0u8; 64]);
        while let Some((n, _)) = files.list(FOLDER, i, &mut name)? {
            most = most.max(number(&name[..n]).unwrap_or(0));
            i += 1;
        }
        let mut path = *b"/samples/RAD000.WAV";
        // The next after all there are, or from 999 the first that's free.
        let tries = if most < 999 { most + 1..=most + 1 } else { 1..=999 };
        for n in tries {
            for (k, d) in [100, 10, 1].into_iter().enumerate() {
                path[12 + k] = b'0' + (n / d % 10) as u8;
            }
            match files.rename(TAKE, core::str::from_utf8(&path).unwrap_or("")) {
                Ok(()) => {
                    files.flush()?;
                    return Ok(Line::EMPTY.bytes(&path[9..]));
                }
                Err(Fail::Exists) => {}
                Err(e) => return Err(e),
            }
        }
        Err(Fail::Exists)
    }
}
