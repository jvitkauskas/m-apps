// SPDX-License-Identifier: MIT
//! A test of USB host mode: waits for a USB drive on the port (powered OTG cable), enumerates it, probes it as a
//! mass-storage device, mounts its FAT32 volume and lists the root: folders, WAVs and MP3s. Every step goes to the
//! log and the screen. Any key ends it. Pulling the drive out starts over.
#![no_std]
use kit::board::{board_init, board_keys, board_restore};
use kit::display::line;
use kit::fat::{Entry, Named, Volume, until_zero};
use kit::log::hex;
use kit::platform::hal_delay_us;
use kit::{Global, app, log, msc, usb_host};

const WHITE: u16 = 0xffff;
const GREEN: u16 = 0x07e0;
const YELLOW: u16 = 0xffe0;
const RED: u16 = 0xf800;
const HEX: &[u8; 16] = b"0123456789abcdef";

static VOLUME: Global<Volume> = Global::new(Volume::new());

kit::app!(main);

fn step(what: &str, v: u32) {
    log!("  ", what, " ", v);
}

fn clear(from: u32) {
    for row in from..15 {
        line(row, WHITE, b"");
    }
}

/// A number on the screen, in decimal, into `out`'s end.
fn put_number(out: &mut [u8], mut v: u32) {
    let mut i = out.len();
    loop {
        i -= 1;
        out[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 || i == 0 {
            break;
        }
    }
}

fn keys() -> bool {
    board_keys() != 0
}

/// One drive: from the line going steady to the listing. Err: what to show.
fn session() -> Result<(), &'static [u8]> {
    let s = match usb_host::connect(step) {
        Ok(s) => s,
        Err(f) => {
            log!("connect failed: ", match f {
                usb_host::Fail::Nothing => "nothing on the line",
                usb_host::Fail::LowSpeed => "a low-speed device",
                usb_host::Fail::Silent => "no answer",
                usb_host::Fail::Failed { .. } => "a request failed",
                usb_host::Fail::NotMassStorage => "not a mass-storage device",
                usb_host::Fail::HubEmpty => "a hub with nothing on it",
            });
            if let usb_host::Fail::Failed { step, code } = f {
                log!("  step ", u32::from(step), " code ", code);
            }
            if f == usb_host::Fail::NotMassStorage {
                let c = usb_host::last_config();
                log!("  configuration descriptor, ", c.len(), " bytes:");
                for chunk in c.chunks(16) {
                    let mut text = [b' '; 48];
                    for (i, &b) in chunk.iter().enumerate() {
                        text[3 * i] = HEX[usize::from(b >> 4)];
                        text[3 * i + 1] = HEX[usize::from(b & 15)];
                    }
                    log!("  ", &text[..3 * chunk.len()]);
                }
            }
            return Err(match f {
                usb_host::Fail::LowSpeed => b"LOW SPEED DEVICE",
                usb_host::Fail::Silent => b"NO ANSWER",
                usb_host::Fail::NotMassStorage => b"NOT MASS STORAGE",
                usb_host::Fail::HubEmpty => b"NOTHING ON THE HUB",
                _ => b"ENUMERATION FAILED",
            });
        }
    };
    log!("device ", hex(u32::from(s.vendor)), ":", hex(u32::from(s.product)), " address ", u32::from(s.address), " mps0 ",
        u32::from(s.mps0), " in ", u32::from(s.in_ep), " out ", u32::from(s.out_ep), " interface ", u32::from(s.interface));
    line(2, GREEN, b"DEVICE FOUND");
    let Some(blocks) = msc::probe(&usb_host::TRANSPORT, 0) else {
        log!("msc probe failed; ok ", msc::device().ok, " failed ", msc::device().failed, " recovered ", msc::device().recovered,
            if usb_host::lost() { ", session lost" } else { "" });
        return Err(b"MSC PROBE FAILED");
    };
    let mut inq = [0u8; 36];
    if msc::device_mut().inquiry(&mut inq) {
        log!("inquiry ", &inq[8..32]);
        let mut row = *b"                    ";
        row[..16].copy_from_slice(&inq[16..32]);
        line(3, WHITE, &row);
    }
    let mb = blocks / 2048;
    log!("blocks ", blocks, " = ", mb, " MB");
    let mut row = *b"        MB          ";
    put_number(&mut row[..6], mb);
    line(4, WHITE, &row);
    // Safety: one reference, in this function.
    let v = unsafe { VOLUME.get() };
    if let Err(e) = v.mount_on(&msc::BLOCKS, blocks) {
        log!("mount failed: ", e, "; msc ok ", msc::device().ok, " failed ", msc::device().failed);
        return Err(b"NOT FAT32");
    }
    line(5, GREEN, b"FAT32 MOUNTED");
    let root = v.root();
    let mut folders = [Entry::default(); 32];
    let (nf, more_f) = v.list_folders(root, &mut folders).map_err(|_| &b"ROOT READ FAILED"[..])?;
    log!(nf, " folders in the root", if more_f { " (more)" } else { "" });
    let mut shown = 6;
    for f in &folders[..nf] {
        log!("  /", until_zero(&f.name));
        if shown < 14 {
            let mut row = *b"/                   ";
            let name = until_zero(&f.name);
            row[1..1 + name.len().min(19)].copy_from_slice(&name[..name.len().min(19)]);
            line(shown, YELLOW, &row);
            shown += 1;
        }
    }
    let mut named = [Named::empty(); 32];
    for ext in [b"WAV", b"MP3"] {
        let (n, more) = v.list_named(root, ext, &mut named).map_err(|_| &b"ROOT READ FAILED"[..])?;
        log!(n, " ", ext, " files in the root", if more { " (more)" } else { "" });
        for e in &named[..n] {
            log!("  ", e.name(), " ", e.file.size);
            if shown < 14 {
                let mut row = *b"                    ";
                let name = e.name();
                row[..name.len().min(20)].copy_from_slice(&name[..name.len().min(20)]);
                line(shown, WHITE, &row);
                shown += 1;
            }
        }
        if n > 0 {
            // the first file's first sector, as a read of data: its first bytes to the log
            let e = named[0].file;
            let mut head = [0u8; 16];
            let want = head.len().min(e.size as usize);
            if want > 0 && v.read(&e, 0, &mut head[..want]) {
                log!("  first bytes of ", until_zero(&e.name), ": ", &head[..want.min(4)], " ", hex(u32::from_le_bytes([head[4], head[5], head[6], head[7]])));
            } else {
                log!("  read of ", until_zero(&e.name), " failed");
            }
        }
    }
    log!("msc ok ", msc::device().ok, " failed ", msc::device().failed, " recovered ", msc::device().recovered);
    line(14, GREEN, b"OK  ANY KEY: BACK");
    Ok(())
}

fn main(_lsb_mhz: u32) -> i32 {
    let board = app::board();
    log!("USB host probe on board ", board);
    if board == 0 {
        return 1;
    }
    board_init(board == 2);
    let screen = kit::display::init(board);
    clear(0);
    line(0, GREEN, b"USB HOST PROBE");
    line(1, WHITE, b"PLUG A USB DRIVE IN");
    line(14, YELLOW, b"ANY KEY: BACK");
    while keys() {
        hal_delay_us(1000);
    }
    usb_host::start();
    log!("host mode on; waiting for the line");
    let mut steady = 0u32;
    let mut was_on = false;
    'outer: loop {
        if keys() {
            break;
        }
        hal_delay_us(20_000);
        app::feed();
        let on = usb_host::line();
        if !on {
            if was_on {
                log!("line off");
                clear(1);
                line(1, WHITE, b"PLUG A USB DRIVE IN");
            }
            was_on = false;
            steady = 0;
            continue;
        }
        was_on = true;
        steady += 1;
        // 500 ms of a steady line before the bus reset: drives can start slowly
        if steady < 25 {
            continue;
        }
        log!("line on; connecting");
        clear(1);
        line(1, WHITE, b"CONNECTING");
        match session() {
            Ok(()) => {}
            Err(what) => line(2, RED, what),
        }
        // until the drive goes, or a key
        loop {
            if keys() {
                break 'outer;
            }
            hal_delay_us(20_000);
            app::feed();
            if !usb_host::line() {
                log!("line off");
                clear(1);
                line(1, WHITE, b"PLUG A USB DRIVE IN");
                was_on = false;
                steady = 0;
                break;
            }
        }
    }
    usb_host::stop();
    log!("host mode off");
    let _ = screen;
    board_restore();
    0
}
