// SPDX-License-Identifier: MIT
//! The take on the card, and the WAV it's saved as. Recording goes to /samples/TAKE.TMP: the room for a header, then
//! 16-bit stereo, so that a take kept whole only needs its header and a new name.
use crate::take::{Edit, FRAME, HEADER, Overview, header};
use kit::fat::files::{Fail, Files};

const FOLDER: &str = "/samples";
const TAKE: &str = "/samples/TAKE.TMP";
/// The frames copied at a time, and in a sector.
const COPY: usize = 4096;
const IN_SECTOR: usize = 128;
/// Kept free, for the folder.
const SPARE_KB: u32 = 256;
/// Looked for free in a row, so that a take isn't in pieces all over the card.
const STRETCH_KB: u32 = 64 * 1024;
/// A WAV's sizes are 32 bits, and not every reader takes the last one.
const MOST_KB: u32 = 2_000_000;

pub type Done<T> = Result<T, Fail>;

pub struct Store {
    pub files: Files,
    buffer: [u32; COPY + IN_SECTOR],
}

/// The most characters in a name, before its ".WAV".
pub const LONGEST: usize = 20;
const END: &[u8] = b".WAV";
const NAME: usize = LONGEST + END.len();

/// A file's name, "SMP001.WAV".
#[derive(Clone, Copy, PartialEq)]
pub struct Name {
    b: [u8; NAME],
    n: usize,
}

impl Name {
    /// The file for a name that was typed, or None when there's nothing in it. FAT has no spaces or dots at an end.
    pub fn typed(text: &[u8]) -> Option<Name> {
        let text = text.trim_ascii();
        let n = text.iter().rposition(|&c| c != b'.' && c != b' ')? + 1;
        let mut b = [0; NAME];
        b.get_mut(..n)?.copy_from_slice(&text[..n]);
        b.get_mut(n..n + END.len())?.copy_from_slice(END);
        Some(Name { b, n: n + END.len() })
    }

    fn of(n: u32) -> Name {
        let mut b = [0; NAME];
        b[..10].copy_from_slice(b"SMP000.WAV");
        for (i, d) in [100, 10, 1].into_iter().enumerate() {
            b[3 + i] += (n / d % 10) as u8;
        }
        Name { b, n: 10 }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.b[..self.n]
    }

    /// Without its ".WAV".
    pub fn stem(&self) -> &[u8] {
        &self.b[..self.n - END.len()]
    }

    /// The number in a name of the sampler's own.
    fn number(name: &[u8]) -> Option<u32> {
        if name.len() != 10 || !name[..3].eq_ignore_ascii_case(b"SMP") || !name[6..].eq_ignore_ascii_case(END) {
            return None;
        }
        name[3..6].iter().try_fold(0, |n, &d| d.is_ascii_digit().then(|| 10 * n + u32::from(d - b'0')))
    }
}

const IN: &[u8] = b"/samples/";

/// Where a file is.
pub struct Path {
    b: [u8; IN.len() + NAME],
    n: usize,
}

impl Path {
    pub fn of(name: &Name) -> Path {
        let mut b = [0; IN.len() + NAME];
        b[..IN.len()].copy_from_slice(IN);
        b[IN.len()..].copy_from_slice(&name.b);
        Path { b, n: IN.len() + name.n }
    }

    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n]).unwrap_or("")
    }
}

/// Frames as the bytes they are: both of this CPU's and WAV's are little-endian.
fn bytes(frames: &[u32]) -> &[u8] {
    // Safety: any u32 is four bytes.
    unsafe { core::slice::from_raw_parts(frames.as_ptr().cast(), 4 * frames.len()) }
}

fn bytes_mut(frames: &mut [u32]) -> &mut [u8] {
    // Safety: any four bytes are a u32.
    unsafe { core::slice::from_raw_parts_mut(frames.as_mut_ptr().cast(), 4 * frames.len()) }
}

fn gone(r: Done<()>) -> Done<()> {
    if r == Err(Fail::NotFound) { Ok(()) } else { r }
}

impl Store {
    pub const fn new() -> Store {
        Store { files: Files::new(), buffer: [0; COPY + IN_SECTOR] }
    }

    /// The folder, without a take left in it. The most frames there's room to record.
    pub fn ready(&mut self) -> Done<u32> {
        match self.files.create(FOLDER, true) {
            Ok(()) | Err(Fail::Exists) => {}
            Err(e) => return Err(e),
        }
        gone(self.files.remove(TAKE))?;
        let _ = self.files.seek_stretch(STRETCH_KB);
        let (_, free) = self.files.space()?;
        Ok(free.saturating_sub(SPARE_KB).min(MOST_KB) * (1024 / FRAME))
    }

    pub fn begin(&mut self) -> Done<()> {
        self.files.create(TAKE, false)?;
        self.files.write(TAKE, 0, &[0; HEADER])
    }

    /// The take's next frames, after `at` of them.
    pub fn append(&mut self, at: u32, frames: &[u32]) -> Done<()> {
        self.files.write(TAKE, HEADER as u32 + at * FRAME, bytes(frames))
    }

    pub fn recorded(&mut self) -> Done<()> {
        Ok(self.files.flush()?)
    }

    /// Up to `most` frames of the take from `at`, no more than a copy's. From any frame, by whole sectors.
    pub fn read(&mut self, at: u32, most: u32) -> Done<&mut [u32]> {
        let skip = at as usize % IN_SECTOR;
        let n = (most as usize).min(COPY);
        let whole = (skip + n).next_multiple_of(IN_SECTOR).min(self.buffer.len());
        let from = HEADER as u32 + (at - skip as u32) * FRAME;
        let got = self.files.read(TAKE, from, bytes_mut(&mut self.buffer[..whole]))? / FRAME as usize;
        let end = (skip + n).min(got).max(skip);
        Ok(&mut self.buffer[skip..end])
    }

    /// The name it has if none is typed: the first number after all there are.
    pub fn next(&mut self) -> Done<Name> {
        let (mut most, mut i, mut name) = (0, 0, [0u8; 64]);
        while let Some((n, _)) = self.files.list(FOLDER, i, &mut name)? {
            most = most.max(Name::number(&name[..n]).unwrap_or(0));
            i += 1;
        }
        if most < 999 {
            return Ok(Name::of(most + 1));
        }
        for n in 1..=999 {
            let name = Name::of(n);
            if self.files.info(Path::of(&name).text()).err() == Some(Fail::NotFound) {
                return Ok(name);
            }
        }
        Err(Fail::Full)
    }

    /// Makes the WAV, and the take is gone. If it can't, as when the name is another file's, the take is still there.
    /// `progress` gets the percent done.
    pub fn save(
        &mut self,
        name: &Name,
        e: &Edit,
        overview: &Overview,
        progress: &mut impl FnMut(u32),
    ) -> Done<()> {
        let path = Path::of(name);
        match self.files.info(path.text()) {
            Err(Fail::NotFound) => {}
            Err(e) => return Err(e),
            Ok(_) => return Err(Fail::Exists),
        }
        let gain = e.gain(overview.peak(e.start, e.end));
        let head = header(if e.mono { 1 } else { 2 }, e.bytes());
        if e.start == 0 && e.end == overview.frames && !e.mono && gain == 4096 {
            self.files.write(TAKE, 0, &head)?;
            self.files.flush()?;
            self.files.rename(TAKE, path.text())?;
            return Ok(());
        }
        let made = self.copy(e, gain, path.text(), &head, progress);
        if made.is_err() {
            let _ = self.files.remove(path.text());
            return made;
        }
        // The WAV is whole. A take left behind goes at the next ready().
        let _ = self.files.remove(TAKE);
        Ok(())
    }

    /// For the test build: a saved file's frames after its header, and its size.
    #[cfg(sampler_test)]
    pub fn saved(&mut self, name: &Option<Name>, each: &mut impl FnMut(&[u32])) -> u32 {
        let Some(name) = name else { return 0 };
        let path = Path::of(name);
        let mut at = HEADER as u32;
        while let Ok(n) = self.files.read(path.text(), at, bytes_mut(&mut self.buffer[..COPY])) {
            each(&self.buffer[..n / 4]);
            at += n as u32;
            if n < 4 * COPY {
                break;
            }
        }
        at
    }

    #[cfg(sampler_test)]
    pub fn remove(&mut self, name: &Name) -> bool {
        self.files.remove(Path::of(name).text()).is_ok()
    }

    fn copy(
        &mut self,
        e: &Edit,
        gain: i32,
        to: &str,
        head: &[u8],
        progress: &mut impl FnMut(u32),
    ) -> Done<()> {
        self.files.create(to, false)?;
        self.files.write(to, 0, head)?;
        let (mut at, mut out) = (e.start, HEADER as u32);
        while at < e.end {
            let frames = self.read(at, e.end - at)?;
            let n = frames.len();
            if n == 0 {
                return Err(Fail::Card(kit::fat::READ_ERROR));
            }
            let size = e.convert(frames, gain);
            let skip = at as usize % IN_SECTOR;
            self.files.write(to, out, &bytes(&self.buffer[skip..skip + n])[..size])?;
            at += n as u32;
            out += size as u32;
            progress((at - e.start) / (e.frames() / 100).max(1));
        }
        Ok(self.files.flush()?)
    }
}
