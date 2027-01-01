// SPDX-License-Identifier: MIT
//! USB Mass Storage Class, Bulk-Only Transport: the protocol half of reading a USB drive, as [`fat::Blocks`] for a
//! [`fat::Volume`]. It never touches a USB register: a [`Transport`] gives the bulk IN and OUT pipes (the chip's host
//! endpoints on the unit, a fake drive in the tests), which is what makes the drive's whole storage stack testable
//! on this computer. Read-only: READ(10), READ CAPACITY(10), INQUIRY, TEST UNIT READY. One LUN. 512-byte blocks.
//!
//! A port of `msc.c` from fm1-usb-stick (mlcmgmt, MIT), kept to its shape: one command runner with the spec's
//! reset-recovery, the probe, and the read.
//!
//! Copyright (c) 2026 Midlife Crisis Management (msc.c, fm1-usb-stick). MIT License; see LICENSES/MIT.txt.
//!
//! Wire formats (USB MSC BOT 1.0): CBW 31 bytes `USBC` tag(4) data_len(4) flags(1) lun(1) cb_len(1) cb[16];
//! CSW 13 bytes `USBS` tag(4) residue(4) status(1); little-endian.
use crate::fat::{self, Blocks};
use crate::Global;

pub const CBW_LEN: usize = 31;
pub const CSW_LEN: usize = 13;
pub const BLOCK: usize = 512;
/// Sectors per READ(10) at most: 32 KB, what a drive answers in one go without a scatter list.
pub const RUN: usize = 64;

const CBW_SIG: u32 = 0x4342_5355; // 'USBC'
const CSW_SIG: u32 = 0x5342_5355; // 'USBS'
const CBW_FLAG_IN: u8 = 0x80;

const SC_TEST_UNIT_READY: u8 = 0x00;
const SC_INQUIRY: u8 = 0x12;
const SC_READ_CAPACITY10: u8 = 0x25;
const SC_READ10: u8 = 0x28;

/// The bulk pipes to the drive. `bulk_in` fills as much of the buffer as the device sends (a short packet ends a
/// transfer) and says how much, or None on a stall or timeout. `reset_recovery` is BOT's Bulk-Only Mass Storage
/// Reset then both endpoints' halts cleared: the spec's step before a failed transfer is tried again.
pub struct Transport {
    pub bulk_out: fn(&[u8]) -> bool,
    pub bulk_in: fn(&mut [u8]) -> Option<usize>,
    pub reset_recovery: fn(),
}

/// A drive: its transport, the command tag, and what the probe found.
pub struct Device {
    transport: Option<&'static Transport>,
    tag: u32,
    lun: u8,
    /// Blocks on the drive, from READ CAPACITY; 0 before a probe.
    pub blocks: u32,
    /// Counters, for the screen and the tests.
    pub ok: u32,
    pub failed: u32,
    pub recovered: u32,
    /// Data phases that came up short with a good status (each is retried once; a second one fails the command).
    pub short: u32,
}

static DRIVE: Global<Device> =
    Global::new(Device { transport: None, tag: 0, lun: 0, blocks: 0, ok: 0, failed: 0, recovered: 0, short: 0 });

/// The one drive. Safety: one thread, and each function here takes it once.
fn drive() -> &'static mut Device {
    unsafe { DRIVE.get() }
}

fn put32(p: &mut [u8], v: u32) {
    p[..4].copy_from_slice(&v.to_le_bytes());
}

fn get32(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

impl Device {
    /// Runs one command: the CBW, the IN data phase if `data` is some, the CSW; on a transport error or a lost CSW,
    /// one reset-recovery and one more try, as the spec has it. A failed CSW status is final.
    fn run_in(&mut self, cdb: &[u8], mut data: Option<&mut [u8]>) -> bool {
        let Some(x) = self.transport else { return false };
        let len = data.as_ref().map_or(0, |d| d.len() as u32);
        for attempt in 0..2 {
            self.tag = self.tag.wrapping_add(1);
            let tag = self.tag;
            let mut cbw = [0u8; CBW_LEN];
            put32(&mut cbw, CBW_SIG);
            put32(&mut cbw[4..], tag);
            put32(&mut cbw[8..], len);
            cbw[12] = if len > 0 || matches!(cdb[0], SC_INQUIRY | SC_READ_CAPACITY10 | SC_READ10) { CBW_FLAG_IN } else { 0 };
            cbw[13] = self.lun;
            cbw[14] = cdb.len() as u8;
            cbw[15..15 + cdb.len()].copy_from_slice(cdb);

            let recover = |s: &mut Device| {
                if attempt == 0 {
                    (x.reset_recovery)();
                    s.recovered += 1;
                    true
                } else {
                    s.failed += 1;
                    false
                }
            };
            if !(x.bulk_out)(&cbw) {
                if recover(self) {
                    continue;
                }
                return false;
            }
            let mut got = 0;
            if let Some(d) = data.as_deref_mut()
                && len > 0
            {
                match (x.bulk_in)(d) {
                    Some(n) => got = n as u32,
                    None => {
                        if recover(self) {
                            continue;
                        }
                        return false;
                    }
                }
            }
            let mut csw = [0u8; CSW_LEN];
            // A CSW that never arrives, or arrives for another tag: the transfer is over, so reset-recover once.
            if (x.bulk_in)(&mut csw) != Some(CSW_LEN) || get32(&csw) != CSW_SIG || get32(&csw[4..]) != tag {
                if recover(self) {
                    continue;
                }
                return false;
            }
            if csw[12] != 0 {
                self.failed += 1;
                return false;
            }
            // A short data phase, or a residue in the CSW, with a good status: the drive sent less than was asked.
            // For a read that is a transfer gone wrong (the buffer would keep old bytes past `got`), so it is tried
            // once more and then fails. INQUIRY may be short by design (older drives send 32 bytes); its tail is zeroed.
            if got < len || get32(&csw[8..]) != 0 {
                if cdb[0] == SC_INQUIRY
                    && let Some(d) = data.as_deref_mut()
                {
                    d[got as usize..].fill(0);
                } else {
                    self.short += 1;
                    if recover(self) {
                        continue;
                    }
                    return false;
                }
            }
            self.ok += 1;
            return true;
        }
        self.failed += 1;
        false
    }

    /// TEST UNIT READY: whether the drive answers.
    pub fn run_tur(&mut self) -> bool {
        self.run_in(&[SC_TEST_UNIT_READY, 0, 0, 0, 0, 0], None)
    }

    /// INQUIRY: 36 bytes, vendor at 8, product at 16, revision at 32, ASCII.
    pub fn inquiry(&mut self, out: &mut [u8; 36]) -> bool {
        self.run_in(&[SC_INQUIRY, 0, 0, 0, 36, 0], Some(out))
    }

    /// Reads `count` blocks from `lba`, `count * 512` bytes.
    pub fn read(&mut self, lba: u32, count: u16, buf: &mut [u8]) -> bool {
        if count == 0 {
            return true;
        }
        if buf.len() != count as usize * BLOCK || (self.blocks != 0 && lba as u64 + count as u64 > self.blocks as u64) {
            return false;
        }
        let [l3, l2, l1, l0] = lba.to_be_bytes();
        let [c1, c0] = count.to_be_bytes();
        self.run_in(&[SC_READ10, 0, l3, l2, l1, l0, 0, c1, c0, 0], Some(buf))
    }
}

/// Probes the drive on this transport: TEST UNIT READY (twice if need be: a drive still starting fails the first),
/// READ CAPACITY. Only 512-byte blocks are taken. Ok: how many blocks it has.
pub fn probe(transport: &'static Transport, lun: u8) -> Option<u32> {
    let s = drive();
    *s = Device { transport: Some(transport), tag: 0, lun, blocks: 0, ok: 0, failed: 0, recovered: 0, short: 0 };
    let tur = [SC_TEST_UNIT_READY, 0, 0, 0, 0, 0];
    if !s.run_in(&tur, None) && !s.run_in(&tur, None) {
        return None;
    }
    let mut cap = [0u8; 8];
    if !s.run_in(&[SC_READ_CAPACITY10, 0, 0, 0, 0, 0, 0, 0, 0, 0], Some(&mut cap)) {
        return None;
    }
    let last = u32::from_be_bytes([cap[0], cap[1], cap[2], cap[3]]);
    let size = u32::from_be_bytes([cap[4], cap[5], cap[6], cap[7]]);
    if size != BLOCK as u32 || last == u32::MAX {
        return None;
    }
    s.blocks = last + 1;
    Some(s.blocks)
}

/// The probed drive, for its counters.
pub fn device() -> &'static Device {
    drive()
}

/// The probed drive, for its commands: inquiry, a read outside a volume.
pub fn device_mut() -> &'static mut Device {
    drive()
}

fn read(sector: u32, data: &mut [u8; BLOCK]) -> bool {
    drive().read(sector, 1, data)
}

/// The drive is read-only here.
fn write(_sector: u32, _data: &[u8; BLOCK]) -> bool {
    false
}

/// A run of sectors as READ(10)s of up to [`RUN`] sectors: one USB command each instead of one per sector.
fn read_run(_b: &Blocks, sector: u32, to: &mut [u8], _sectors: u32) -> bool {
    let s = drive();
    let mut at = sector;
    for chunk in to.chunks_mut(RUN * BLOCK) {
        let n = chunk.len() / BLOCK;
        if !s.read(at, n as u16, chunk) {
            return false;
        }
        at += n as u32;
    }
    true
}

/// The probed drive as a volume's sectors: `Volume::mount_on(&msc::BLOCKS, msc::probe(..)?)`.
pub static BLOCKS: Blocks = Blocks { read, write, read_run, write_run: fat::plain_write_run };
