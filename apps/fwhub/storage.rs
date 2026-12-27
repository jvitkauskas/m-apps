// SPDX-License-Identifier: MIT
//! SD transactions use named .TMP files for recovery. Publish firmware only after hash and read-back checks.
use crate::{
    json::{Input, Result},
    model::{self, Entry, RECORD, text},
    sha256::Sha256,
};
use kit::fat::{ATTR_ARCHIVE, Entry as File, Named, Volume};
pub const RAW_LIMIT: u32 = 8 * 1024 * 1024;
pub const CATALOG_NAME: &[u8; 11] = b"CATALOG DAT";
pub const RAW_NAME: &[u8; 11] = b"RAW     TMP";
pub const GET_NAME: &[u8; 11] = b"GET     TMP";
pub const IDX_NAME: &[u8; 11] = b"INDEX   TMP";
pub struct Store {
    pub volume: Volume,
    pub folder: u32,
    pub slots: u32,
    pub clock: u32,
    pub checked: u32,
    pub clock_ok: bool,
}
impl Store {
    pub const fn new() -> Self {
        Self {
            volume: Volume::new(),
            folder: 0,
            slots: 0,
            clock: 0,
            checked: 0,
            clock_ok: false,
        }
    }
    pub fn open(&mut self, sectors: u32) -> Result<()> {
        self.clock_ok = true;
        self.volume.mount(sectors)?;
        let mut dir = self.volume.root();
        for name in [b"MBOOT      ", b"APPS       ", b"FWHUB      "] {
            self.volume.make_folder(&mut dir, name)?;
        }
        self.folder = dir;
        let mut dir = self.volume.root();
        for name in [b"MBOOT      ", b"SLOTS      ", b"FM1        "] {
            self.volume.make_folder(&mut dir, name)?;
        }
        self.slots = dir;
        for name in [
            RAW_NAME,
            GET_NAME,
            IDX_NAME,
            b"STATE   TMP",
            b"FAVS    TMP",
            b"META    TMP",
        ] {
            self.remove_if(name)?;
        }
        if let Some(f) = self.volume.find(self.folder, b"STATE   DAT")? {
            self.clock_ok = false;
            let mut b = [0; 512];
            if f.size == 512
                && self.volume.read(&f, 0, &mut b)
                && &b[..8] == b"FWHSTATE"
                && model::crc32(&b[..508])
                    == u32::from_le_bytes(b[508..512].try_into().map_err(|_| "STATE")?)
            {
                self.clock_ok = true;
                self.clock = u32::from_le_bytes(b[8..12].try_into().map_err(|_| "STATE")?);
                self.checked = u32::from_le_bytes(b[12..16].try_into().map_err(|_| "STATE")?);
            }
        }
        self.volume.commit()
    }
    pub fn remove_if(&mut self, name: &[u8; 11]) -> Result<()> {
        if self.volume.find(self.folder, name)?.is_some() {
            self.volume.remove(self.folder, name)?;
        }
        Ok(())
    }
    pub fn stage(&mut self, name: &[u8; 11], capacity: u32) -> Result<Stage> {
        self.remove_if(name)?;
        let start = self.volume.reserve(capacity)?;
        if let Err(e) = self
            .volume
            .add(self.folder, name, ATTR_ARCHIVE, start, capacity)
        {
            let _ = self.volume.release(start);
            return Err(e);
        }
        self.volume.commit()?;
        Ok(Stage {
            start,
            capacity,
            size: 0,
            fill: 0,
            block: [0; 512],
            sha: Sha256::new(),
            name: *name,
        })
    }
    pub fn finish(&mut self, s: &mut Stage) -> Result<File> {
        s.flush(&mut self.volume)?;
        self.volume.swap(self.folder, &s.name, s.start, s.size)?;
        self.volume.commit()?;
        self.volume
            .find(self.folder, &s.name)?
            .ok_or("STAGING FILE MISSING")
    }
    pub fn publish(&mut self, s: &Stage, name: &[u8; 11]) -> Result<()> {
        self.volume.unlink_alias(self.folder, &s.name)?;
        if self.volume.find(self.folder, name)?.is_some() {
            self.volume.swap(self.folder, name, s.start, s.size)?;
        } else {
            self.volume
                .add(self.folder, name, ATTR_ARCHIVE, s.start, s.size)?;
        }
        self.volume.commit()
    }
    pub fn save_clock(&mut self, clock: u32, checked: u32) -> Result<()> {
        let mut b = [0; 512];
        b[..8].copy_from_slice(b"FWHSTATE");
        b[8..12].copy_from_slice(&clock.to_le_bytes());
        b[12..16].copy_from_slice(&checked.to_le_bytes());
        let crc = model::crc32(&b[..508]);
        b[508..].copy_from_slice(&crc.to_le_bytes());
        let mut s = self.stage(b"STATE   TMP", 512)?;
        s.push(&mut self.volume, &b)?;
        self.finish(&mut s)?;
        self.publish(&s, b"STATE   DAT")?;
        self.clock = clock;
        self.checked = checked;
        Ok(())
    }
    pub fn record(&mut self, file: &File, index: usize) -> Result<Entry> {
        let mut b = [0; RECORD];
        let off = (index * RECORD) as u32;
        if off + RECORD as u32 > file.size || !self.volume.read(file, off, &mut b) {
            return Err("CATALOG READ ERROR");
        }
        Entry::decode(&b)
    }
    pub fn catalogue(&mut self) -> Result<Option<File>> {
        self.volume.find(self.folder, CATALOG_NAME)
    }
    pub fn slot_files(&mut self, out: &mut [Named]) -> Result<(usize, bool)> {
        self.volume.list_named(self.slots, b"FWS", out)
    }
    pub fn slots_used(&mut self) -> Result<usize> {
        let mut files = [File::default(); 40];
        let (slots, more) = self.volume.list(self.slots, b"SLT", &mut files)?;
        if more {
            return Ok(40);
        }
        let (fw, more) = self.volume.list(self.slots, b"FWS", &mut files)?;
        Ok(if more { 40 } else { slots + fw })
    }
    pub fn available_alias(&mut self) -> Result<[u8; 8]> {
        for i in 1..10000000 {
            let mut name = *b"H0000000";
            let mut n = i;
            for b in name[1..].iter_mut().rev() {
                *b = b'0' + (n % 10) as u8;
                n /= 10;
            }
            let f = full(&name, b"FWS");
            let m = full(&name, b"MET");
            if self.volume.find(self.slots, &f)?.is_none()
                && self.volume.find(self.folder, &m)?.is_none()
            {
                return Ok(name);
            }
        }
        Err("NO PACKAGE NAMES")
    }
    /// Delete only this package version. Detach/free it before removing metadata;
    /// a cut may leave orphan metadata or clusters, never another damaged file.
    pub fn delete_package(&mut self, alias: &[u8; 8]) -> Result<()> {
        let name = full(alias, b"FWS");
        if self.volume.find(self.slots, &name)?.is_none() {
            return Err("SAVED FILE NOT FOUND");
        }
        // An interrupted install can still need this file, including on another unit.
        let mut states = [File::default(); 40];
        let (count, more) = self.volume.list(self.slots, b"DAT", &mut states)?;
        if more {
            return Err("TOO MANY SLOT STATES. OPEN SLOTS");
        }
        let mut block = [0u8; 512];
        for state in &states[..count] {
            if state.size != 512 {
                return Err("SLOT STATE DAMAGED. OPEN SLOTS");
            }
            if !self.volume.read(state, 0, &mut block) {
                return Err("SLOT STATE READ ERROR");
            }
            if &block[..4] != b"MSLT"
                || block[4] != 2
                || kit::mboot::formats::crc16(0, &block[..26])
                    != u16::from_le_bytes([block[26], block[27]])
            {
                return Err("SLOT STATE DAMAGED. OPEN SLOTS");
            }
            if &block[16..24] == alias {
                return Err("FILE NEEDED BY STOPPED INSTALL");
            }
        }
        self.volume.remove(self.slots, &name)?;
        self.volume.commit()?;
        let meta = full(alias, b"MET");
        if self.volume.find(self.folder, &meta)?.is_some() {
            self.volume.remove(self.folder, &meta)?;
        }
        self.volume.commit()
    }
    pub fn metadata(&mut self, short: &[u8; 8]) -> Result<Option<Entry>> {
        let Some(f) = self.volume.find(self.folder, &full(short, b"MET"))? else {
            return Ok(None);
        };
        if f.size != RECORD as u32 {
            return Ok(None);
        }
        match self.record(&f, 0) {
            Ok(e) => Ok(Some(e)),
            Err("DAMAGED RECORD") => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn publish_package(&mut self, s: &Stage, e: &Entry, short: &[u8; 8]) -> Result<()> {
        // Metadata first; a cut here leaves no installable .fwsc. Startup/library scanning ignores orphan metadata.
        let mut meta = self.stage(b"META    TMP", RECORD as u32)?;
        meta.push(&mut self.volume, &e.encode())?;
        self.finish(&mut meta)?;
        self.verify(&meta, None)?;
        self.publish(&meta, &full(short, b"MET"))?;
        let mut long = [0; 64];
        let n = filename(e, &mut long);
        self.volume.unlink_alias(self.folder, &s.name)?;
        self.volume.add_named(
            self.slots,
            &full(short, b"FWS"),
            &long[..n],
            ATTR_ARCHIVE,
            s.start,
            s.size,
        )?;
        self.volume.commit()
    }
    pub fn verify(&mut self, s: &Stage, expected: Option<&[u8; 32]>) -> Result<()> {
        let expected = expected.copied().unwrap_or_else(|| s.sha.clone().finish());
        if s.sha.clone().finish() != expected {
            return Err("HASH MISMATCH");
        }
        let f = File {
            name: [0; 8],
            start: s.start,
            size: s.size,
        };
        let mut hash = Sha256::new();
        let mut b = [0; 512];
        let mut off = 0;
        while off < s.size {
            let n = (s.size - off).min(512) as usize;
            if !self.volume.read(&f, off, &mut b[..n]) {
                return Err("SD READ ERROR");
            }
            hash.update(&b[..n]);
            off += n as u32;
            kit::app::feed();
        }
        if hash.finish() != expected {
            return Err("SD VERIFY FAILED");
        }
        Ok(())
    }
}
pub fn full(short: &[u8; 8], ext: &[u8; 3]) -> [u8; 11] {
    let mut n = [0; 11];
    n[..8].copy_from_slice(short);
    n[8..].copy_from_slice(ext);
    n
}
pub fn filename(e: &Entry, out: &mut [u8; 64]) -> usize {
    let mut n = 0;
    for src in [
        text(&e.name).get(..20).unwrap_or(text(&e.name)),
        text(&e.version).get(..10).unwrap_or(text(&e.version)),
    ] {
        for &c in src {
            out[n] = if c.is_ascii_alphanumeric() || b"-_.".contains(&c) {
                c
            } else {
                b'_'
            };
            n += 1;
        }
        out[n] = b'-';
        n += 1;
    }
    for &b in &e.sha[..4] {
        for v in [b >> 4, b & 15] {
            out[n] = b"0123456789abcdef"[v as usize];
            n += 1;
        }
    }
    out[n..n + 5].copy_from_slice(b".fwsc");
    n + 5
}
pub struct Stage {
    pub start: u32,
    pub capacity: u32,
    pub size: u32,
    fill: usize,
    block: [u8; 512],
    pub sha: Sha256,
    pub name: [u8; 11],
}
impl Stage {
    pub fn push(&mut self, v: &mut Volume, mut b: &[u8]) -> Result<()> {
        if b.len() > self.capacity.saturating_sub(self.size) as usize {
            return Err("DOWNLOAD TOO LARGE");
        }
        self.sha.update(b);
        while !b.is_empty() {
            let n = b.len().min(512 - self.fill);
            self.block[self.fill..self.fill + n].copy_from_slice(&b[..n]);
            self.fill += n;
            self.size += n as u32;
            b = &b[n..];
            if self.fill == 512 {
                if !v.write(self.start, self.size - 512, &self.block) {
                    return Err("SD WRITE ERROR");
                }
                self.fill = 0;
                kit::app::feed();
            }
        }
        Ok(())
    }
    fn flush(&mut self, v: &mut Volume) -> Result<()> {
        if self.fill != 0 {
            self.block[self.fill..].fill(0);
            if !v.write(self.start, self.size - self.fill as u32, &self.block) {
                return Err("SD WRITE ERROR");
            }
            self.fill = 0;
        }
        Ok(())
    }
}
pub struct Reader<'a> {
    pub volume: &'a mut Volume,
    file: File,
    off: u32,
    block: [u8; 512],
    at: usize,
    n: usize,
}
impl<'a> Reader<'a> {
    pub fn new(volume: &'a mut Volume, file: File) -> Self {
        Self {
            volume,
            file,
            off: 0,
            block: [0; 512],
            at: 0,
            n: 0,
        }
    }
}
impl Input for Reader<'_> {
    fn byte(&mut self) -> Result<Option<u8>> {
        if self.at == self.n {
            if self.off >= self.file.size {
                return Ok(None);
            }
            self.n = (self.file.size - self.off).min(512) as usize;
            if !self
                .volume
                .read(&self.file, self.off, &mut self.block[..self.n])
            {
                return Err("SD READ ERROR");
            }
            self.off += self.n as u32;
            self.at = 0;
            kit::app::feed();
        }
        let b = self.block[self.at];
        self.at += 1;
        Ok(Some(b))
    }
}
