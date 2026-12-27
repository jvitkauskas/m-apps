// SPDX-License-Identifier: MIT
//! /RADIO.TXT, the favorites: a station a line, its address, a space, and its name. It's the owner's to edit on a
//! computer too, so lines that aren't stations stay as they are.
use crate::http::split;
use crate::list::{ADDRESS, Item, List};
use crate::words::Line;
use kit::fat::files::{Fail, Files};

pub const FILE: &str = "/RADIO.TXT";
const COPY: &str = "/RADIO.TMP";
pub const MOST: usize = 64;
const HEAD: &[u8] = b"# Radio's favorites: a station a line, its address (http or https, MP3), then its name.\r\n";
/// The longest line read; a longer one is no station.
const LINE: usize = ADDRESS + 80;

type Done<T> = Result<T, Fail>;

fn hash(url: &[u8]) -> u32 {
    url.iter().fold(0x811c_9dc5, |h, &c| (h ^ u32::from(c)).wrapping_mul(0x0100_0193))
}

/// Which stations are favorites, to mark them.
pub struct Favorites {
    of: [u32; MOST],
    pub count: usize,
}

/// A line's address and name, if it's a station.
fn station(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let line = line.trim_ascii();
    let end = line.iter().position(|&c| c == b' ' || c == b'\t').unwrap_or(line.len());
    let (url, name) = line.split_at(end);
    (url.len() <= ADDRESS && split(url).is_some()).then_some((url, name.trim_ascii()))
}

/// Each line of a file with where it starts and ends, its line feed too.
fn lines(files: &mut Files, path: &str, each: &mut dyn FnMut(&mut Files, &[u8], u32, u32) -> Done<()>) -> Done<()> {
    let (mut line, mut n, mut cut) = ([0u8; LINE], 0, false);
    let (mut b, mut at, mut start) = ([0u8; 256], 0, 0);
    loop {
        let got = files.read(path, at, &mut b)?;
        for (i, &c) in b[..got].iter().enumerate() {
            if c != b'\n' {
                if n < LINE {
                    line[n] = c;
                    n += 1;
                } else {
                    cut = true;
                }
                continue;
            }
            let end = at + i as u32 + 1;
            each(files, if cut { &[] } else { &line[..n] }, start, end)?;
            (start, n, cut) = (end, 0, false);
        }
        at += got as u32;
        if got < b.len() {
            return if start < at { each(files, if cut { &[] } else { &line[..n] }, start, at) } else { Ok(()) };
        }
    }
}

fn missing(r: Done<()>) -> Done<()> {
    if r == Err(Fail::NotFound) { Ok(()) } else { r }
}

impl Favorites {
    pub const fn new() -> Favorites {
        Favorites { of: [0; MOST], count: 0 }
    }

    pub fn has(&self, url: &[u8]) -> bool {
        self.of[..self.count].contains(&hash(url))
    }

    /// Reads the file, into the list too if there's one to fill.
    pub fn read(&mut self, files: &mut Files, mut list: Option<&mut List>) -> Done<()> {
        // A change the power went in: before the old file went, or after.
        match files.info(FILE) {
            Ok(_) => missing(files.remove(COPY))?,
            Err(Fail::NotFound) => missing(files.rename(COPY, FILE))?,
            Err(e) => return Err(e),
        }
        self.count = 0;
        if let Some(l) = &mut list {
            l.clear();
        }
        missing(lines(files, FILE, &mut |_, line, _, _| {
            if let Some((url, name)) = station(line)
                && self.count < MOST
            {
                let name = Line::theirs(name);
                let name = if name.is_empty() { Line::EMPTY.bytes(split(url).map_or(url, |u| u.host)) } else { name };
                let fits = list.as_mut().is_none_or(|l| l.add(&Item { name: name.text(), url, place: b"", kbps: 0 }));
                if fits {
                    self.of[self.count] = hash(url);
                    self.count += 1;
                }
            }
            Ok(())
        }))
    }

    /// Puts a station at the end. Fail::Full when there are as many as there may be.
    pub fn add(&mut self, files: &mut Files, url: &[u8], name: &[u8]) -> Done<()> {
        if self.count == MOST {
            return Err(Fail::Full);
        }
        let mut size = match files.info(FILE) {
            Ok(i) => i.size,
            Err(Fail::NotFound) => {
                files.create(FILE, false)?;
                files.write(FILE, 0, HEAD)?;
                HEAD.len() as u32
            }
            Err(e) => return Err(e),
        };
        let mut last = [b'\n'];
        if size != 0 {
            files.read(FILE, size - 1, &mut last)?;
        }
        // In one write, so that a line is there or isn't.
        let (mut line, mut n) = ([0u8; LINE + 8], 0);
        for part in [if last[0] == b'\n' { &b""[..] } else { b"\r\n" }, url, b" ", name, b"\r\n"] {
            let Some(to) = line.get_mut(n..n + part.len()) else { return Err(Fail::BadName) };
            to.copy_from_slice(part);
            n += part.len();
        }
        files.write(FILE, size, &line[..n])?;
        size += n as u32;
        debug_assert!(files.info(FILE).is_ok_and(|i| i.size == size));
        files.flush()?;
        self.of[self.count] = hash(url);
        self.count += 1;
        Ok(())
    }

    /// Takes a station's lines out, by a copy without them.
    pub fn remove(&mut self, files: &mut Files, url: &[u8]) -> Done<()> {
        missing(files.remove(COPY))?;
        files.create(COPY, false)?;
        let mut size = 0;
        lines(files, FILE, &mut |files, line, start, end| {
            if station(line).is_some_and(|(u, _)| u == url) {
                return Ok(());
            }
            let (mut at, mut b) = (start, [0u8; 256]);
            while at < end {
                let n = (end - at).min(b.len() as u32) as usize;
                files.read(FILE, at, &mut b[..n])?;
                files.write(COPY, size, &b[..n])?;
                (at, size) = (at + n as u32, size + n as u32);
            }
            Ok(())
        })?;
        files.flush()?;
        files.remove(FILE)?;
        files.rename(COPY, FILE)?;
        files.flush()?;
        self.read(files, None)
    }
}
