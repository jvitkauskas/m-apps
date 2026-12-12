// SPDX-License-Identifier: MPL-2.0
//! The SMB server's files on a FAT card: c/share_fs.c (FatFs) by path. No std: the same file runs on the FM-1.

use crate::smb::{status::*, Fs, Stat, Status};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SfStat {
    size: u32,
    date: u16,
    time: u16,
    dir: u8,
}

unsafe extern "C" {
    fn sf_stat(path: *const u8, st: *mut SfStat) -> i32;
    fn sf_list(path: *const u8, index: u32, name: *mut u8, cap: u32, st: *mut SfStat) -> i32;
    fn sf_read(path: *const u8, off: u32, to: *mut u8, n: u32, got: *mut u32) -> i32;
    fn sf_write(path: *const u8, off: u32, from: *const u8, n: u32) -> i32;
    fn sf_create(path: *const u8, dir: i32) -> i32;
    fn sf_truncate(path: *const u8, size: u32) -> i32;
    fn sf_remove(path: *const u8) -> i32;
    fn sf_rename(from: *const u8, to: *const u8) -> i32;
    fn sf_space(total_kb: *mut u32, free_kb: *mut u32) -> i32;
    fn sf_flush() -> i32;
}

/// FatFs's FRESULT as an NTSTATUS.
fn status(r: i32) -> Status {
    match r {
        4 => OBJECT_NAME_NOT_FOUND,       // FR_NO_FILE
        5 => OBJECT_PATH_NOT_FOUND,       // FR_NO_PATH
        6 => OBJECT_NAME_INVALID,         // FR_INVALID_NAME
        7 => ACCESS_DENIED,               // FR_DENIED (a full folder, a read-only file)
        8 => OBJECT_NAME_COLLISION,       // FR_EXIST
        10 => ACCESS_DENIED,              // FR_WRITE_PROTECTED
        11 => OBJECT_NAME_INVALID,       // FR_INVALID_DRIVE (a ":" in a name: FatFs takes it for a drive)
        _ => ACCESS_DENIED,               // the card failed: FR_DISK_ERR, FR_INT_ERR, FR_NOT_READY ...
    }
}

fn done(r: i32) -> Result<(), Status> {
    if r == 0 { Ok(()) } else { Err(status(r)) }
}

/// A path with its zero, for C.
struct CPath([u8; 304]);

impl CPath {
    fn new(p: &str) -> Result<CPath, Status> {
        let b = p.as_bytes();
        if b.len() >= 304 {
            return Err(OBJECT_NAME_INVALID);
        }
        let mut c = CPath([0; 304]);
        c.0[..b.len()].copy_from_slice(b);
        Ok(c)
    }
    fn ptr(&self) -> *const u8 {
        self.0.as_ptr()
    }
}

/// a * b, out of line: an inlined 64-bit multiply among loads can corrupt a register on the AC79 (felucca-bsp
/// docs/CPU.md).
#[inline(never)]
fn mul64(a: u64, b: u64) -> u64 {
    a.wrapping_mul(b)
}

/// Days of y-m-d from a fixed day (the proleptic Gregorian calendar, years from March).
fn civil(y: u32, m: u32, d: u32) -> u32 {
    let (yy, mm) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    yy * 365 + yy / 4 - yy / 100 + yy / 400 + (153 * mm + 2) / 5 + d - 1
}

/// A FAT date and time as a FILETIME (100 ns since 1601), 0 for none.
pub(crate) fn filetime(date: u16, time: u16) -> u64 {
    if date == 0 {
        return 0;
    }
    let y = 1980 + u32::from(date >> 9);
    let m = u32::from((date >> 5) & 15).clamp(1, 12);
    let d = u32::from(date & 31).max(1);
    let days = civil(y, m, d) - civil(1601, 1, 1);
    let secs = u64::from(time >> 11) * 3600 + u64::from((time >> 5) & 63) * 60 + u64::from(time & 31) * 2;
    mul64(mul64(u64::from(days), 86400) + secs, 10_000_000)
}

fn stat_of(s: &SfStat, id: u64) -> Stat {
    Stat { dir: s.dir != 0, size: u64::from(s.size), time: filetime(s.date, s.time), id }
}

/// A path's number for the client (FileId / IndexNumber): FNV-1a of it, as FAT has no inode numbers.
fn id_of(path: &str, leaf: &str) -> u64 {
    let mut h: u32 = 0x811c_9dc5;
    for &c in path.as_bytes().iter().chain(b"/").chain(leaf.as_bytes()) {
        h = (h ^ u32::from(c.to_ascii_lowercase())).wrapping_mul(0x0100_0193);
    }
    u64::from(h) | 1 << 32
}

/// The card, mounted (sf_mount) by whoever runs the server.
pub struct CardFs;

impl Fs for CardFs {
    fn stat(&mut self, path: &str) -> Result<Stat, Status> {
        let p = CPath::new(path)?;
        let mut s = SfStat::default();
        done(unsafe { sf_stat(p.ptr(), &mut s) })?;
        Ok(stat_of(&s, id_of(path, "")))
    }

    fn list(&mut self, path: &str, cursor: &mut u32, each: &mut dyn FnMut(&str, &Stat) -> bool) -> Result<(), Status> {
        let p = CPath::new(path)?;
        let mut name = [0u8; 260];
        loop {
            let mut s = SfStat::default();
            let r = unsafe { sf_list(p.ptr(), *cursor, name.as_mut_ptr(), name.len() as u32, &mut s) };
            if r == -1 {
                return Ok(());
            }
            done(r)?;
            let n = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let Ok(leaf) = core::str::from_utf8(&name[..n]) else {
                *cursor += 1; // (a name that isn't UTF-8: left out)
                continue;
            };
            if !each(leaf, &stat_of(&s, id_of(path, leaf))) {
                return Ok(());
            }
            *cursor += 1;
        }
    }

    fn read(&mut self, path: &str, offset: u64, to: &mut [u8]) -> Result<usize, Status> {
        let p = CPath::new(path)?;
        if offset > u64::from(u32::MAX) {
            return Ok(0);
        }
        let mut got = 0;
        done(unsafe { sf_read(p.ptr(), offset as u32, to.as_mut_ptr(), to.len() as u32, &mut got) })?;
        Ok(got as usize)
    }

    fn write(&mut self, path: &str, offset: u64, from: &[u8]) -> Result<(), Status> {
        let p = CPath::new(path)?;
        if offset + from.len() as u64 > u64::from(u32::MAX) {
            return Err(DISK_FULL);
        }
        match unsafe { sf_write(p.ptr(), offset as u32, from.as_ptr(), from.len() as u32) } {
            7 => Err(DISK_FULL),
            r => done(r),
        }
    }

    fn create(&mut self, path: &str, dir: bool) -> Result<(), Status> {
        let p = CPath::new(path)?;
        done(unsafe { sf_create(p.ptr(), dir as i32) })
    }

    fn truncate(&mut self, path: &str, size: u64) -> Result<(), Status> {
        let p = CPath::new(path)?;
        if size > u64::from(u32::MAX) {
            return Err(DISK_FULL);
        }
        match unsafe { sf_truncate(p.ptr(), size as u32) } {
            7 => Err(DISK_FULL),
            r => done(r),
        }
    }

    fn remove(&mut self, path: &str) -> Result<(), Status> {
        let p = CPath::new(path)?;
        match unsafe { sf_remove(p.ptr()) } {
            7 => Err(DIRECTORY_NOT_EMPTY),
            r => done(r),
        }
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), Status> {
        let (a, b) = (CPath::new(from)?, CPath::new(to)?);
        done(unsafe { sf_rename(a.ptr(), b.ptr()) })
    }

    fn space(&mut self) -> (u64, u64) {
        let (mut total, mut free) = (0, 0);
        if unsafe { sf_space(&mut total, &mut free) } != 0 {
            return (0, 0);
        }
        (mul64(u64::from(total), 1024), mul64(u64::from(free), 1024))
    }

    fn flush(&mut self) {
        unsafe { sf_flush() };
    }
}
