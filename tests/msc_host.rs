// SPDX-License-Identifier: MIT
//! kit/msc.rs on this computer, against a fake drive on the wire: a model of Bulk-Only Transport and the SCSI
//! commands a read-only host needs, over any byte buffer, after fm1-usb-stick's tests/fake_stick.c (MIT). First the
//! protocol alone (its test_msc.c), then a FAT image through msc::BLOCKS into a fat::Volume (its test_stick.c).
//! See tests/msc_test.py.
//!
//! "proto": the protocol checks on a pattern image. "fat" image folder name out: mounts the image, lists folder
//! (8.3 path, A/B), reads name (8.3) to out, prints the counters.
use kit::fat::{Named, Volume, until_zero};
use kit::msc::{self, BLOCK, CBW_LEN, CSW_LEN, Transport};
use std::io::Write;
use std::sync::Mutex;

struct Fake {
    medium: Vec<u8>,
    tag: u32,
    cb: [u8; 16],
    stage: u8, // 0 data owed, 1 CSW owed, 2 idle
    csw: [u8; CSW_LEN],
    data: Vec<u8>,
    fail_next_in: bool,
    fail_next_csw: bool,
    /// READ(10)s to answer with one block only and a residue, status 0: a drive that sends less than asked.
    short_reads: u32,
    commands: u32,
    resets: u32,
    data_sectors: u32,
}

static FAKE: Mutex<Fake> = Mutex::new(Fake {
    medium: Vec::new(),
    tag: 0,
    cb: [0; 16],
    stage: 2,
    csw: [0; CSW_LEN],
    data: Vec::new(),
    fail_next_in: false,
    fail_next_csw: false,
    short_reads: 0,
    commands: 0,
    resets: 0,
    data_sectors: 0,
});

fn le32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

impl Fake {
    fn sectors(&self) -> u32 {
        (self.medium.len() / BLOCK) as u32
    }

    /// The data phase is always owed before the CSW: the order comes from whether there is data, never assumed.
    fn csw(&mut self, status: u8) {
        self.csw_residue(status, 0)
    }

    fn csw_residue(&mut self, status: u8, residue: u32) {
        self.csw[..4].copy_from_slice(&0x5342_5355u32.to_le_bytes());
        self.csw[4..8].copy_from_slice(&self.tag.to_le_bytes());
        self.csw[8..12].copy_from_slice(&residue.to_le_bytes());
        self.csw[12] = status;
        self.stage = if self.data.is_empty() { 1 } else { 0 };
    }
}

fn out(p: &[u8]) -> bool {
    let mut f = FAKE.lock().unwrap();
    if p.len() != CBW_LEN || le32(p) != 0x4342_5355 {
        return false;
    }
    f.commands += 1;
    f.tag = le32(&p[4..]);
    f.cb.copy_from_slice(&p[15..31]);
    f.data.clear();
    match f.cb[0] {
        0x00 => {
            let fail = std::mem::take(&mut f.fail_next_csw);
            f.csw(u8::from(fail));
        }
        0x12 => {
            let mut d = vec![0u8; 36];
            d[4] = 31;
            d[8..16].copy_from_slice(b"FM1     ");
            d[16..32].copy_from_slice(b"TEST DRIVE      ");
            d[32..36].copy_from_slice(b"1.0 ");
            f.data = d;
            f.csw(0);
        }
        0x25 => {
            let mut d = (f.sectors() - 1).to_be_bytes().to_vec();
            d.extend_from_slice(&512u32.to_be_bytes());
            f.data = d;
            f.csw(0);
        }
        0x28 => {
            let lba = u32::from_be_bytes([f.cb[2], f.cb[3], f.cb[4], f.cb[5]]);
            let n = u32::from(f.cb[7]) << 8 | u32::from(f.cb[8]);
            if n == 0 || lba + n > f.sectors() || n > 64 {
                f.csw(1);
            } else {
                let (a, b) = (lba as usize * BLOCK, (lba + n) as usize * BLOCK);
                f.data = f.medium[a..b].to_vec();
                f.data_sectors += n;
                if f.short_reads > 0 && n > 1 {
                    f.short_reads -= 1;
                    f.data.truncate(BLOCK);
                    let residue = (n - 1) * BLOCK as u32;
                    f.csw_residue(0, residue);
                } else {
                    f.csw(0);
                }
            }
        }
        _ => f.csw(1),
    }
    true
}

fn inp(buf: &mut [u8]) -> Option<usize> {
    let mut f = FAKE.lock().unwrap();
    if std::mem::take(&mut f.fail_next_in) {
        return None;
    }
    if f.stage == 0 && !f.data.is_empty() {
        let n = buf.len().min(f.data.len());
        buf[..n].copy_from_slice(&f.data[..n]);
        f.data.clear();
        f.stage = 1;
        return Some(n);
    }
    if f.stage != 1 {
        return None; // nothing owed: a stall, as the wire would do
    }
    buf[..CSW_LEN].copy_from_slice(&f.csw);
    f.stage = 2;
    Some(CSW_LEN)
}

fn reset() {
    FAKE.lock().unwrap().resets += 1;
}

static WIRE: Transport = Transport { bulk_out: out, bulk_in: inp, reset_recovery: reset };

fn proto() {
    const NSEC: u32 = 64;
    let mut image = vec![0u8; NSEC as usize * BLOCK];
    image[510] = 0x55;
    image[511] = 0xAA;
    for s in 1..NSEC as usize {
        for i in 0..BLOCK {
            image[s * BLOCK + i] = (s + i) as u8;
        }
    }
    FAKE.lock().unwrap().medium = image.clone();
    // 1. probe: TUR, READ CAPACITY
    assert_eq!(msc::probe(&WIRE, 0), Some(NSEC), "probe");
    // 2. INQUIRY carries the product string
    let mut inq = [0u8; 36];
    assert!(msc::device_mut().inquiry(&mut inq));
    assert_eq!(&inq[16..27], b"TEST DRIVE ");
    // 3. sector 0, where a partition scan looks
    let mut sec0 = [0u8; BLOCK];
    assert!((msc::BLOCKS.read)(0, &mut sec0));
    assert!(sec0[510] == 0x55 && sec0[511] == 0xAA);
    // 4. a run of sectors matches the medium exactly, in one command
    let before = FAKE.lock().unwrap().commands;
    let mut three = vec![0u8; 3 * BLOCK];
    assert!((msc::BLOCKS.read_run)(&msc::BLOCKS, 5, &mut three, NSEC));
    assert_eq!(three, image[5 * BLOCK..8 * BLOCK]);
    assert_eq!(FAKE.lock().unwrap().commands, before + 1, "one READ(10) for the run");
    // 5. past the end is refused before it reaches the wire
    let before = FAKE.lock().unwrap().commands;
    assert!(!msc::device_mut().read(NSEC - 1, 2, &mut three[..2 * BLOCK]));
    assert_eq!(FAKE.lock().unwrap().commands, before);
    // 6. one transport stall is survived by reset recovery, and counted
    let (rec, res) = (msc::device().recovered, FAKE.lock().unwrap().resets);
    FAKE.lock().unwrap().fail_next_in = true;
    assert!((msc::BLOCKS.read)(7, &mut sec0));
    assert_eq!(&sec0[..], &image[7 * BLOCK..8 * BLOCK]);
    assert_eq!(msc::device().recovered, rec + 1);
    assert_eq!(FAKE.lock().unwrap().resets, res + 1);
    // 7. a failed CSW is final: no retry, counted as failed
    let (fail, cmds) = (msc::device().failed, FAKE.lock().unwrap().commands);
    FAKE.lock().unwrap().fail_next_csw = true;
    assert!(!msc::device_mut().run_tur());
    assert_eq!(msc::device().failed, fail + 1);
    assert_eq!(FAKE.lock().unwrap().commands, cmds + 1);
    // 8. a write never reaches the wire
    assert!(!(msc::BLOCKS.write)(3, &sec0));
    // 9. a short data phase with a good status (1 block of a 2-block read, residue 512) is not a success: tried once
    //    more; when the drive is short again the read fails, and the buffer is not reported as read
    let mut two = vec![0xEEu8; 2 * BLOCK];
    let (short, fail) = (msc::device().short, msc::device().failed);
    FAKE.lock().unwrap().short_reads = 2;
    assert!(!msc::device_mut().read(10, 2, &mut two), "short twice: the read fails");
    assert_eq!(msc::device().short, short + 2);
    assert_eq!(msc::device().failed, fail + 1);
    assert_eq!(FAKE.lock().unwrap().short_reads, 0);
    // 10. short once, full on the retry: the read succeeds and the data is right
    let ok = msc::device().ok;
    FAKE.lock().unwrap().short_reads = 1;
    assert!(msc::device_mut().read(10, 2, &mut two), "short once: retried and read");
    assert_eq!(two, image[10 * BLOCK..12 * BLOCK]);
    assert_eq!(msc::device().ok, ok + 1);
    assert_eq!(msc::device().short, short + 3);
    println!("proto OK: {} commands", FAKE.lock().unwrap().commands);
}

fn short_name(s: &str) -> [u8; 11] {
    let mut n = [b' '; 11];
    let (base, ext) = s.split_once('.').unwrap_or((s, ""));
    for (i, b) in base.bytes().take(8).enumerate() {
        n[i] = b.to_ascii_uppercase();
    }
    for (i, b) in ext.bytes().take(3).enumerate() {
        n[8 + i] = b.to_ascii_uppercase();
    }
    n
}

fn fat(image: &str, folder: &str, name: &str, out_path: &str) {
    FAKE.lock().unwrap().medium = std::fs::read(image).unwrap();
    let sectors = msc::probe(&WIRE, 0).expect("probe");
    let mut v = Box::new(Volume::new());
    v.mount_on(&msc::BLOCKS, sectors).unwrap();
    let mut cluster = v.root();
    if folder != "-" {
        for part in folder.split('/') {
            v.folder(&mut cluster, &short_name(part), "NO FOLDER").unwrap();
        }
    }
    let mut named = [Named::empty(); 64];
    let (n, _) = v.list_named(cluster, b"WAV", &mut named).unwrap();
    println!("drive: {n} files");
    for e in &named[..n] {
        println!("  {} {}", String::from_utf8_lossy(e.name()), e.file.size);
    }
    if name != "-" {
        let e = v.find(cluster, &short_name(name)).unwrap().expect("file on the drive");
        let mut bytes = vec![0u8; e.size as usize];
        assert!(v.read(&e, 0, &mut bytes), "read");
        std::fs::File::create(out_path).unwrap().write_all(&bytes).unwrap();
        println!("read {} bytes of {}", e.size, String::from_utf8_lossy(until_zero(&e.name)));
    }
    let f = FAKE.lock().unwrap();
    let d = msc::device();
    println!("commands {} sectors {} ok {} failed {} recovered {}", f.commands, f.data_sectors, d.ok, d.failed, d.recovered);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let a = |i: usize| args.get(i).map_or("", String::as_str);
    match a(1) {
        "proto" => proto(),
        "fat" => fat(a(2), a(3), a(4), a(5)),
        _ => panic!("proto | fat image folder name out"),
    }
}
