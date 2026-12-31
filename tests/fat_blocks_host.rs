// SPDX-License-Identifier: MIT
//! kit/fat.rs on a second device beside the card: a "drive" image read through its own fat::Blocks (one sector at
//! a time, as a USB drive's reads will be), while the card simulator holds another image. See tests/fat_blocks_test.py.
//!
//! card image, drive image, folder path on the drive (A/B/C, 8.3 names) or -, file name on the drive to read (8.3)
//! or -, out file. Prints the drive folder's listing, then the card root's, and writes the file's bytes to out.
use kit::fat::{Blocks, Entry, Named, Volume, plain_read_run, plain_write_run, until_zero};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

static DRIVE: Mutex<Option<File>> = Mutex::new(None);
static DRIVE_READS: AtomicU32 = AtomicU32::new(0);

fn drive_read(sector: u32, data: &mut [u8; 512]) -> bool {
    DRIVE_READS.fetch_add(1, Ordering::Relaxed);
    let mut g = DRIVE.lock().unwrap();
    let f = g.as_mut().unwrap();
    f.seek(SeekFrom::Start(sector as u64 * 512)).is_ok() && f.read_exact(data).is_ok()
}

/// The drive is read-only here: a write is a bug.
fn drive_write(_sector: u32, _data: &[u8; 512]) -> bool {
    eprintln!("a write to the drive");
    std::process::abort();
}

static DRIVE_BLOCKS: Blocks = Blocks { read: drive_read, write: drive_write, read_run: plain_read_run, write_run: plain_write_run };

fn short_name(s: &str) -> [u8; 11] {
    let mut n = [b' '; 11];
    let (base, ext) = s.split_once('.').unwrap_or((s, ""));
    for (i, b) in base.bytes().take(8).enumerate() { n[i] = b.to_ascii_uppercase(); }
    for (i, b) in ext.bytes().take(3).enumerate() { n[8 + i] = b.to_ascii_uppercase(); }
    n
}

fn list(v: &mut Volume, cluster: u32, ext: &[u8; 3], what: &str) {
    let mut named = [Named::empty(); 64];
    let (n, more) = v.list_named(cluster, ext, &mut named).unwrap();
    println!("{what}: {n} files{}", if more { " (more)" } else { "" });
    for e in &named[..n] {
        println!("  {} {}", String::from_utf8_lossy(e.name()), e.file.size);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let a = |i: usize| args.get(i).map_or("", String::as_str);
    let card_image = std::fs::read(a(1)).unwrap();
    let card_sectors = (card_image.len() / 512) as u32;
    kit::card::attach(card_image.leak());
    let drive_file = File::open(a(2)).unwrap();
    let drive_sectors = (drive_file.metadata().unwrap().len() / 512) as u32;
    *DRIVE.lock().unwrap() = Some(drive_file);

    let mut card = Box::new(Volume::new());
    card.mount(card_sectors).unwrap();
    let mut drive = Box::new(Volume::new());
    drive.mount_on(&DRIVE_BLOCKS, drive_sectors).unwrap();

    let mut cluster = drive.root();
    if a(3) != "-" {
        for part in a(3).split('/') {
            drive.folder(&mut cluster, &short_name(part), "NO FOLDER").unwrap();
        }
    }
    list(&mut drive, cluster, b"WAV", "drive");
    let card_root = card.root();
    list(&mut card, card_root, b"TXT", "card");

    if a(4) != "-" {
        let e: Entry = drive.find(cluster, &short_name(a(4))).unwrap().expect("file on the drive");
        let mut bytes = vec![0u8; e.size as usize];
        assert!(drive.read(&e, 0, &mut bytes), "read");
        File::create(a(5)).unwrap().write_all(&bytes).unwrap();
        println!("read {} bytes of {}", e.size, String::from_utf8_lossy(until_zero(&e.name)));
    }
    println!("drive sector reads: {}", DRIVE_READS.load(Ordering::Relaxed));
}
