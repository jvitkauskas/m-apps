// SPDX-License-Identifier: MIT
//! apps/share/cardfs.rs and c/share_fs.c (FatFs) on a computer, on card images made by mkfs.fat: what the SMB server
//! asks of the card, as macOS's Finder asks it (long names, writes growing a file, a rename over a file, a name's case
//! changed), and the errors it has to tell apart (not found, exists, a folder not empty, the card full).
//!
//!   share_card_host CARD.img FULL.img
//! CARD.img: a FAT32 volume; FULL.img: a small one, to fill. tests/share_card_test.py checks both with fsck.fat after.
#[allow(dead_code)]
#[path = "../apps/share/smb.rs"]
mod smb;
#[allow(dead_code)]
#[path = "../apps/share/cardfs.rs"]
mod cardfs;

use cardfs::CardFs;
use smb::status::*;
use smb::{Fs, Stat};
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};

static FAILED: AtomicBool = AtomicBool::new(false);

macro_rules! check {
    ($x:expr) => {
        if !($x) {
            println!("{}:{}: {}", file!(), line!(), stringify!($x));
            FAILED.store(true, Ordering::Relaxed);
        }
    };
}

unsafe extern "C" {
    fn share_disk_open(path: *const u8) -> i32;
    fn sf_mount() -> i32;
    fn sf_unmount();
}

fn mount(image: &str) -> bool {
    let p = CString::new(image).unwrap_or_default();
    unsafe { share_disk_open(p.as_ptr().cast()) == 0 && sf_mount() == 0 }
}

fn names(fs: &mut CardFs, path: &str) -> Vec<(String, Stat)> {
    let mut v = Vec::new();
    let mut cursor = 0;
    check!(fs.list(path, &mut cursor, &mut |n, s| {
        v.push((n.to_string(), *s));
        true
    }).is_ok());
    v
}

fn pattern(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u32).wrapping_mul(2654435761).wrapping_shr(13) as u8 ^ seed).collect()
}

fn read_all(fs: &mut CardFs, path: &str) -> Vec<u8> {
    let mut v = Vec::new();
    let mut buf = [0u8; 5000];
    loop {
        match fs.read(path, v.len() as u64, &mut buf) {
            Ok(0) => return v,
            Ok(n) => v.extend_from_slice(&buf[..n]),
            Err(_) => {
                check!(false);
                return v;
            }
        }
    }
}

fn card(image: &str) {
    check!(mount(image));
    let mut fs = CardFs;
    let (total, free) = fs.space();
    check!(total > 60 << 20 && free > 0 && free <= total);
    check!(fs.stat("").is_ok_and(|s| s.dir));
    check!(fs.stat("nothing.wav") .err() == Some(OBJECT_NAME_NOT_FOUND));
    check!(fs.stat("no/such.wav").err() == Some(OBJECT_PATH_NOT_FOUND));

    // Folders, and a long name with spaces, as samples come.
    check!(fs.create("Samples", true).is_ok());
    check!(fs.create("Samples/Drums", true).is_ok());
    check!(fs.create("Samples", true).err() == Some(OBJECT_NAME_COLLISION));
    let long = "Samples/Drums/CL_HH_03 open hat (long name).wav";
    check!(fs.create(long, false).is_ok());
    check!(fs.create(long, false).err() == Some(OBJECT_NAME_COLLISION));

    // Written in pieces of SMB's 16 KB, out of order once, then read back.
    let data = pattern(200_000, 1);
    for at in (16384..data.len()).step_by(16384).chain([0]) {
        let end = (at + 16384).min(data.len());
        check!(fs.write(long, at as u64, &data[at..end]).is_ok());
    }
    check!(fs.stat(long).is_ok_and(|s| !s.dir && s.size == data.len() as u64 && s.time != 0));
    check!(read_all(&mut fs, long) == data);
    // A read past the end is 0 bytes; a write past the end grows the file.
    let mut b = [0u8; 10];
    check!(fs.read(long, 300_000, &mut b) == Ok(0));
    check!(fs.write("Samples/gap.bin", 0, b"").is_err()); // (not made yet)
    check!(fs.create("Samples/gap.bin", false).is_ok());
    check!(fs.write("Samples/gap.bin", 5000, b"end").is_ok());
    check!(fs.stat("Samples/gap.bin").is_ok_and(|s| s.size == 5003));
    // Truncated: shorter, then longer.
    check!(fs.truncate("Samples/gap.bin", 100).is_ok());
    check!(fs.stat("Samples/gap.bin").is_ok_and(|s| s.size == 100));
    check!(fs.truncate("Samples/gap.bin", 9000).is_ok());
    check!(fs.stat("Samples/gap.bin").is_ok_and(|s| s.size == 9000));

    // Finder's save: a temporary file, then the old one removed and the new one renamed into its place.
    let new = pattern(30_000, 2);
    check!(fs.create("Samples/Drums/.crswap", false).is_ok());
    check!(fs.write("Samples/Drums/.crswap", 0, &new).is_ok());
    check!(fs.rename("Samples/Drums/.crswap", long).err() == Some(OBJECT_NAME_COLLISION));
    check!(fs.remove(long).is_ok());
    check!(fs.rename("Samples/Drums/.crswap", long).is_ok());
    check!(read_all(&mut fs, long) == new);
    // A name's case changed; moved to another folder.
    check!(fs.rename("Samples/gap.bin", "Samples/GAP.bin").is_ok());
    check!(names(&mut fs, "Samples").iter().any(|(n, _)| n == "GAP.bin"));
    check!(fs.rename("Samples/GAP.bin", "Samples/Drums/gap.bin").is_ok());
    check!(fs.stat("Samples/GAP.bin").err() == Some(OBJECT_NAME_NOT_FOUND));

    // A listing: every entry once, in a fixed order, picked up where it stopped.
    for i in 0..40 {
        check!(fs.create(&format!("Samples/Drums/kick {i:02} with a long name.wav"), false).is_ok());
    }
    let all = names(&mut fs, "Samples/Drums");
    check!(all.len() == 42);
    let mut cursor = 0;
    let mut first = Vec::new();
    check!(fs.list("Samples/Drums", &mut cursor, &mut |n, _| {
        first.push(n.to_string());
        first.len() < 10
    }).is_ok());
    check!(cursor == 9);
    let mut rest = Vec::new();
    check!(fs.list("Samples/Drums", &mut cursor, &mut |n, _| {
        rest.push(n.to_string());
        true
    }).is_ok());
    first.truncate(9);
    first.extend(rest);
    check!(first == all.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>());
    check!(all.iter().all(|(_, s)| s.id != 0) && all.iter().map(|(_, s)| s.id).collect::<std::collections::HashSet<_>>().len() == 42);

    // A folder with files in it isn't removed; empty, it is.
    check!(fs.remove("Samples/Drums").err() == Some(DIRECTORY_NOT_EMPTY));
    check!(fs.create("Empty", true).is_ok());
    check!(fs.remove("Empty").is_ok());
    // Names FAT refuses.
    check!(fs.create("bad:name.wav", false).err() == Some(OBJECT_NAME_INVALID));
    check!(fs.create("Samples/what?.wav", false).err() == Some(OBJECT_NAME_INVALID));
    // A path longer than any FAT path.
    let deep = "x/".repeat(160);
    check!(fs.stat(&deep).is_err());
    fs.flush();
    unsafe { sf_unmount() };

    // Mounted again: all of it is there.
    check!(mount(image));
    check!(read_all(&mut fs, long) == new);
    check!(names(&mut fs, "Samples/Drums").len() == 42);
    check!(fs.stat("Samples/Drums/gap.bin").is_ok_and(|s| s.size == 9000));
    unsafe { sf_unmount() };
}

fn full(image: &str) {
    check!(mount(image));
    let mut fs = CardFs;
    let (_, free) = fs.space();
    check!(free > 0);
    // Written until the card is full: the error says so, and what fitted reads back.
    check!(fs.create("big.bin", false).is_ok());
    let chunk = pattern(16384, 3);
    let mut at = 0u64;
    let r = loop {
        match fs.write("big.bin", at, &chunk) {
            Ok(()) => at += chunk.len() as u64,
            Err(e) => break e,
        }
        if at > free + (1 << 20) {
            break 0;
        }
    };
    check!(r == DISK_FULL);
    check!(fs.space().1 < 16384);
    // Growing it by truncate fails the same way.
    check!(fs.truncate("big.bin", free + (1 << 20)).err() == Some(DISK_FULL));
    // Removing it gives the room back.
    check!(fs.remove("big.bin").is_ok());
    check!(fs.space().1 == free);
    // A file made after, with the card nearly full: fine.
    check!(fs.create("small.txt", false).is_ok() && fs.write("small.txt", 0, b"hello").is_ok());
    fs.flush();
    unsafe { sf_unmount() };
}

/// FAT dates and times as Windows' FILETIMEs: the share's clock for every file.
fn filetimes() {
    check!(cardfs::filetime(1 << 5 | 1, 0) == 119_600_064_000_000_000);
    let date = (46 << 9 | 12 << 5 | 11) as u16;
    let time = (14 << 11 | 30 << 5 | 5) as u16;
    check!(cardfs::filetime(date, time) == 134_414_730_100_000_000);
    check!(cardfs::filetime(0, 0) == 0);
    // A date FAT never writes (month 0, day 0): a real day, not a panic.
    check!(cardfs::filetime(0xFFFF, 0xFFFF) > 0);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("share_card_host CARD.img FULL.img");
        std::process::exit(2);
    }
    filetimes();
    card(&args[1]);
    full(&args[2]);
    if FAILED.load(Ordering::Relaxed) {
        std::process::exit(1);
    }
    println!("share card OK");
}
